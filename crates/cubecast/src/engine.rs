//! High-level engine type for embedding Cubecast in another program.

use std::path::PathBuf;
use std::sync::Arc;

use crate::application::ApplicationService;
use crate::core::command::{Command, CommandResult};
use crate::core::config::{Config, StorageBackend, StorageConfig};
use crate::core::error::Result;
use crate::core::rdf::{OntologyService, RdfStore};
use crate::graph::GraphBackend;

/// An open ontology engine: a store plus the shared application service.
///
/// ```no_run
/// use cubecast::Cubecast;
///
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let engine = Cubecast::open("./data")?;
/// let namespaces = engine.service().namespaces();
/// # let _ = namespaces;
/// # Ok(())
/// # }
/// ```
///
/// Constructors that open storage also seed the internal OWL schema, so
/// [`service`](Self::service) is immediately usable. [`Cubecast::from_store`]
/// skips the schema bootstrap for callers that manage their own store.
pub struct Cubecast {
    backend: Option<GraphBackend>,
    service: ApplicationService,
}

impl Cubecast {
    /// Opens a fresh in-memory engine.
    ///
    /// Nothing is written to disk and the internal schema is seeded.
    ///
    /// # Errors
    ///
    /// Returns a storage error when the engine cannot initialise.
    pub fn in_memory() -> Result<Self> {
        let backend = GraphBackend::single(&StorageConfig::default())?;
        let service = ApplicationService::new(backend.rdf_store());
        Ok(Self {
            backend: Some(backend),
            service,
        })
    }

    /// Opens (creating if necessary) a persistent store at `path`.
    ///
    /// The internal schema is seeded before the service is returned.
    ///
    /// # Errors
    ///
    /// Returns a configuration or storage error when the directory cannot be
    /// opened, for example because another writer holds the lock.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let storage = StorageConfig {
            backend: StorageBackend::Persistent,
            path: Some(path.into()),
            ..StorageConfig::default()
        };
        let backend = GraphBackend::single(&storage)?;
        let service = ApplicationService::new(backend.rdf_store());
        Ok(Self {
            backend: Some(backend),
            service,
        })
    }

    /// Opens the engine described by a complete [`Config`].
    ///
    /// This mirrors the HTTP server bootstrap: multi-graph routing when
    /// `graphs.enabled` is set, the namespace registry, the semantic registry
    /// and project layer, and MinerU extraction when configured.
    ///
    /// # Errors
    ///
    /// Propagates configuration validation, storage, and service setup errors.
    pub fn from_config(config: &Config) -> Result<Self> {
        let backend = GraphBackend::from_config(config)?;
        let service = ApplicationService::new(backend.rdf_store())
            .with_namespaces(config.namespace_registry()?)
            .with_semantic_layer(config)?
            .with_configured_documents(config)?
            .with_knowledge_config(&config.knowledge)
            .with_limits_config(&config.limits)
            .with_query_config(&config.query)
            .with_context_config(&config.context)
            .with_index_config(&config.index)
            .with_retrieval_config(&config.retrieval)
            .with_llm_config(&config.llm)?
            .with_system_config(&config.system)?;
        Ok(Self {
            backend: Some(backend),
            service,
        })
    }

    /// Wraps an existing store, for callers that provide their own backend.
    ///
    /// No schema bootstrap runs here; call
    /// [`OxigraphStore::bootstrap_schema`](crate::rdf::OxigraphStore::bootstrap_schema)
    /// first when using the bundled storage.
    #[must_use]
    pub fn from_store(store: Arc<dyn RdfStore>) -> Self {
        Self {
            backend: None,
            service: ApplicationService::new(store),
        }
    }

    /// Returns the shared application service.
    #[must_use]
    pub fn service(&self) -> &ApplicationService {
        &self.service
    }

    /// Returns the underlying store.
    #[must_use]
    pub fn store(&self) -> &Arc<dyn RdfStore> {
        self.service.store()
    }

    /// Injects a consumer-owned agentstream backend (origin `External`).
    ///
    /// Overrides any `[llm]` config; the consumer retains keys, base URLs,
    /// timeouts, and backend lifecycle. Passing a mock `LLMBackend` impl gives
    /// hermetic tests with no network.
    #[must_use]
    pub fn with_llm_backend(
        mut self,
        backend: Arc<dyn agentstream::backends::LLMBackend>,
        model: impl Into<String>,
    ) -> Self {
        self.service = self.service.with_llm_backend(backend, model);
        self
    }

    /// Overrides the default token budget and temperature for LLM calls.
    #[must_use]
    pub fn with_llm_defaults(mut self, max_tokens: u32, temperature: f32) -> Self {
        self.service = self.service.with_llm_defaults(max_tokens, temperature);
        self
    }

    /// Sets the JSONL audit sink: every command is appended with its outcome.
    ///
    /// Audit failures are logged but never fail the request.
    #[must_use]
    pub fn with_audit_log(mut self, path: impl Into<PathBuf>) -> Self {
        self.service = self.service.with_audit_log(path);
        self
    }

    /// Returns the graph backend when the engine opened its own storage.
    #[must_use]
    pub fn backend(&self) -> Option<&GraphBackend> {
        self.backend.as_ref()
    }

    /// Executes one command and returns its result.
    ///
    /// Commands are the same values the HTTP API, CLI, and MCP server use, so
    /// every interface shares one code path.
    ///
    /// # Errors
    ///
    /// Propagates domain errors from the command.
    pub async fn execute(&self, command: Command) -> Result<CommandResult> {
        self.service.execute(command).await
    }
}
