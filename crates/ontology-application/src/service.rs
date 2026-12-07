//! The shared application service used by every interface.

use std::sync::{Arc, RwLock};

use ontology_classify::ClassificationService;
use ontology_core::command::{
    CollectionResult, Command, CommandResult, ContextCommand, DocumentCommand, ExternalCommand,
    IndexCommand, JobCommand, KnowledgeCommand, OntologyCommand, OperationReport, PipelineCommand,
    ProjectCommand, QueryCommand, RdfCommand, RegistryCommand, ResourceResult, RetrievalCommand,
    SemanticCommand, SourceCommand, TaxonomyCommand,
};
use ontology_core::config::{
    Config, ContextConfig, IndexConfig, KnowledgeConfig, LlmConfig, ProjectConfig, QueryConfig,
    RegistryConfig, RetrievalConfig, SystemConfig,
};
use ontology_core::decision::ResourceBudget;
use ontology_core::error::{Error, Result};
use ontology_core::external::ExternalOntologyRegistry;
use ontology_core::id::Id;
use ontology_core::llm::{LLMBackend, LlmConnection};
use ontology_core::model::{GraphName, QuadPattern};
use ontology_core::namespace::NamespaceRegistry;
use ontology_core::owl::OntologyManager;
use ontology_core::query::AnswerPolicy;
use ontology_core::rdf::{OntologyService, RdfStore};
use ontology_core::registry_graph::{is_protected_registry_graph, REGISTRY_NAMESPACE};
use ontology_core::run::RunStore;
use ontology_core::semantic::{EmbeddingProvider, InferenceEngine, VectorIndex};
use ontology_core::skos::TaxonomyManager;
use ontology_core::system::{System, SystemBinding, SystemRegistry};
use ontology_document::DocumentService;
use ontology_embedding::{EmbeddingService, HashingEmbeddingProvider, InMemoryVectorIndex};
use ontology_import::ExternalOntologyManager;
use ontology_inference::RuleInferenceEngine;
use ontology_mineru::MinerUExtractor;
use ontology_owl::OwlManager;
use ontology_project::ProjectService;
use ontology_registry::RegistryService;
use ontology_skos::SkosManager;
use serde::Serialize;

use crate::context_service::ContextService;
use crate::decision_service::DecisionService;
use crate::extraction_service::ExtractionService;
use crate::index_service::IndexService;
use crate::instance::InstanceService;
use crate::jobs::{JobContext, JobManager};
use crate::knowledge_service::KnowledgeService;
use crate::pipeline_service::PipelineService;
use crate::query_service::QueryService;
use crate::reasoning_service::ReasoningService;
use crate::retrieval_service::RetrievalService;
use crate::source_service::SourceService;
use crate::taxonomy_build_service::TaxonomyBuildService;
use crate::vocabulary_service::VocabularyService;

/// Default number of background jobs that may run at once.
const JOB_CONCURRENCY: usize = 4;

/// Default cap on query plan stages; `[query].max_stages` overrides it.
const DEFAULT_QUERY_MAX_STAGES: usize = 8;

/// Orchestrates commands against the RDF store.
///
/// HTTP, CLI, and MCP translate their input into [`Command`] values and render
/// [`CommandResult`] values; they hold no business logic of their own.
///
/// Storage operations run through the engine-independent [`RdfStore`] trait, so
/// interfaces and the transport layer never depend on Oxigraph directly.
pub struct ApplicationService {
    store: Arc<dyn RdfStore>,
    instances: InstanceService,
    owl: Arc<OwlManager>,
    skos: Arc<SkosManager>,
    external: Arc<ExternalOntologyManager>,
    classify: Arc<ClassificationService>,
    embedding: Arc<EmbeddingService>,
    inference: Arc<RuleInferenceEngine>,
    jobs: JobManager,
    namespaces: NamespaceRegistry,
    documents: Arc<RwLock<Option<Arc<DocumentService>>>>,
    registry: Option<Arc<RegistryService>>,
    project: Option<Arc<ProjectService>>,
    context: ContextService,
    // Shared so blocking filesystem sync can move onto pool threads.
    sources: std::sync::Arc<SourceService>,
    extractions: ExtractionService,
    vocabulary: VocabularyService,
    taxonomy_build: TaxonomyBuildService,
    knowledge: KnowledgeService,
    index: Arc<IndexService>,
    retrieval: RetrievalService,
    llm: LlmConnection,
    decisions: DecisionService,
    reasoning: ReasoningService,
    runs: RunStore,
    systems: SystemRegistry,
    query_policy: AnswerPolicy,
    query_budget: ResourceBudget,
    query_max_stages: usize,
    /// Cap applied to run-list pages (`limits.max_page_size`; design §38).
    page_limit: usize,
    /// Permits bounding blocking worker threads (design §35).
    blocking: std::sync::Arc<tokio::sync::Semaphore>,
    /// Optional JSONL audit sink: every command is appended with its outcome
    /// (design §§36-37). Failures to write are logged, never fatal.
    audit_log: Option<std::path::PathBuf>,
}

impl ApplicationService {
    /// Wraps a store with the built-in namespace registry.
    #[must_use]
    pub fn new(store: Arc<dyn RdfStore>) -> Self {
        let owl = Arc::new(OwlManager::new(Arc::clone(&store)));
        let skos = Arc::new(SkosManager::new(Arc::clone(&store)));
        let external = Arc::new(ExternalOntologyManager::new(Arc::clone(&store)));
        let provider: Arc<dyn EmbeddingProvider> = Arc::new(HashingEmbeddingProvider::new(128));
        let index: Arc<dyn VectorIndex> = Arc::new(InMemoryVectorIndex::new());
        let ontology: Arc<dyn OntologyManager> = owl.clone();
        let taxonomy: Arc<dyn TaxonomyManager> = skos.clone();
        let registry: Arc<dyn ExternalOntologyRegistry> = external.clone();
        let embedding = Arc::new(EmbeddingService::new(
            Arc::clone(&store),
            Arc::clone(&provider),
            Arc::clone(&index),
        ));
        let classify = Arc::new(
            ClassificationService::new(Arc::clone(&store), Arc::clone(&taxonomy))
                .with_embedding_provider(Arc::clone(&provider)),
        );
        let inference = Arc::new(
            RuleInferenceEngine::new(Arc::clone(&store), ontology, taxonomy)
                .with_external(registry),
        );
        let documents = Arc::new(RwLock::new(None));
        let jobs = JobManager::new(
            Arc::new(JobContext {
                classify: Arc::clone(&classify),
                embedding: Arc::clone(&embedding),
                inference: Arc::clone(&inference),
                store: Arc::clone(&store),
                external: Arc::clone(&external),
                documents: Arc::clone(&documents),
            }),
            crate::service::JOB_CONCURRENCY,
        );
        let knowledge = KnowledgeService::new(Arc::clone(&store), Arc::clone(&owl));
        let index_service = Arc::new(IndexService::new(
            Arc::clone(&store),
            Arc::clone(&provider),
            Arc::clone(&index),
        ));
        let retrieval = RetrievalService::new(Arc::clone(&store), Arc::clone(&index_service));
        Self {
            instances: InstanceService::new(Arc::clone(&store)),
            owl,
            skos,
            external,
            classify,
            embedding,
            inference,
            jobs,
            store,
            namespaces: NamespaceRegistry::with_builtins(),
            documents,
            registry: None,
            project: None,
            context: ContextService::new(),
            sources: std::sync::Arc::new(SourceService::new()),
            extractions: ExtractionService::new(),
            vocabulary: VocabularyService::new(),
            taxonomy_build: TaxonomyBuildService::new(),
            knowledge,
            index: index_service,
            retrieval,
            llm: LlmConnection::disabled(),
            decisions: DecisionService::new(),
            reasoning: ReasoningService::new(),
            runs: RunStore::new(),
            systems: SystemRegistry::new(),
            query_policy: AnswerPolicy::default(),
            query_budget: ResourceBudget::default(),
            query_max_stages: DEFAULT_QUERY_MAX_STAGES,
            page_limit: ontology_core::config::LimitsConfig::default().max_page_size,
            blocking: std::sync::Arc::new(tokio::sync::Semaphore::new(
                ontology_core::config::LimitsConfig::default().max_blocking_tasks,
            )),
            audit_log: None,
        }
    }

    /// Returns the active LLM connection (disabled by default).
    #[must_use]
    pub fn llm(&self) -> &LlmConnection {
        &self.llm
    }

    /// Returns the single LLM adapter bound to the active connection.
    ///
    /// The adapter is cloned per operation; a fresh `AgentStream` is opened
    /// per LLM turn and never shared across runs or stages.
    #[must_use]
    pub fn llm_hook(&self) -> crate::llm_hook::AgentStreamLanguageModel {
        crate::llm_hook::AgentStreamLanguageModel::new(self.llm.clone())
    }

    /// Injects a consumer-owned agentstream backend (origin `External`).
    ///
    /// Overrides any `[llm]` config. The consumer retains keys, base URLs,
    /// timeouts, and backend lifecycle; cubecast only clones the `Arc`.
    #[must_use]
    pub fn with_llm_backend(
        mut self,
        backend: Arc<dyn LLMBackend>,
        model: impl Into<String>,
    ) -> Self {
        let max_tokens = self.llm.max_tokens;
        let temperature = self.llm.temperature;
        self.llm = LlmConnection::external(backend, model, max_tokens, temperature);
        self.reasoning.set_llm(self.llm.clone());
        self
    }

    /// Overrides the default token budget and temperature for LLM calls.
    #[must_use]
    pub fn with_llm_defaults(mut self, max_tokens: u32, temperature: f32) -> Self {
        self.llm = self
            .llm
            .clone()
            .with_max_tokens(max_tokens)
            .with_temperature(temperature);
        self.reasoning.set_llm(self.llm.clone());
        self
    }

    /// Applies the `[llm]` section (origin `Internal` when enabled).
    ///
    /// Disabled (the default) reads no env and touches no network.
    ///
    /// # Errors
    ///
    /// Propagates [`LlmConnection::from_llm_config`] failures.
    pub fn with_llm_config(mut self, config: &LlmConfig) -> Result<Self> {
        self.llm = LlmConnection::from_llm_config(config)?;
        self.reasoning.set_llm(self.llm.clone());
        Ok(self)
    }

    /// Returns the decision service (router + recorded outcomes).
    #[must_use]
    pub fn decisions(&self) -> &DecisionService {
        &self.decisions
    }

    /// Applies the `[decision]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for an unknown router name.
    pub fn with_decision_config(
        mut self,
        config: &ontology_core::config::DecisionConfig,
    ) -> Result<Self> {
        self.decisions = DecisionService::new().with_config(config)?;
        Ok(self)
    }

    /// Returns the profile-gated reasoning service.
    #[must_use]
    pub fn reasoning(&self) -> &ReasoningService {
        &self.reasoning
    }

    /// Attaches the semantic registry using the configured artifact directory.
    pub fn with_registry_config(mut self, config: &RegistryConfig) -> Result<Self> {
        self.registry = Some(Arc::new(RegistryService::new(
            Arc::clone(&self.store),
            config.clone(),
        )?));
        Ok(self)
    }

    /// Attaches the project layer. A registry must already be configured.
    pub fn with_project_config(mut self, config: &ProjectConfig) -> Result<Self> {
        let registry = self.registry.clone().ok_or_else(|| Error::Config {
            detail: "project layer requires the registry to be configured first".to_owned(),
        })?;
        self.project = Some(Arc::new(ProjectService::new(
            Arc::clone(&self.store),
            config.clone(),
            registry,
        )));
        Ok(self)
    }

    /// Attaches both registry and project services from configuration.
    pub fn with_semantic_layer(mut self, config: &Config) -> Result<Self> {
        self = self.with_registry_config(&config.registry)?;
        self.with_project_config(&config.project)
    }

    /// Returns the registry service when configured.
    #[must_use]
    pub fn registry(&self) -> Option<&Arc<RegistryService>> {
        self.registry.as_ref()
    }

    /// Returns the project service when configured.
    #[must_use]
    pub fn project(&self) -> Option<&Arc<ProjectService>> {
        self.project.as_ref()
    }

    /// Replaces the namespace registry.
    #[must_use]
    pub fn with_namespaces(mut self, namespaces: NamespaceRegistry) -> Self {
        self.namespaces = namespaces;
        self
    }

    /// Attaches a document extraction service.
    #[must_use]
    pub fn with_documents(self, documents: Arc<DocumentService>) -> Self {
        if let Ok(mut slot) = self.documents.write() {
            *slot = Some(documents);
        }
        self
    }

    /// Attaches MinerU extraction when `[extraction].enabled` is set.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when extraction is enabled in a build without
    /// the `python` feature, or when the adapter configuration is invalid.
    pub fn with_configured_documents(self, config: &Config) -> Result<Self> {
        if !config.extraction.enabled {
            return Ok(self);
        }
        if !ontology_mineru::python_enabled() {
            return Err(Error::Config {
                detail: "extraction.enabled requires ontology-mineru built with \
                         `--features python` and a venv containing MinerU"
                    .to_owned(),
            });
        }
        let extractor = Arc::new(MinerUExtractor::from_config(&config.extraction)?);
        let service = Arc::new(
            DocumentService::new(extractor, config.extraction.clone())?
                .with_rdf(Arc::clone(&self.store)),
        );
        Ok(self.with_documents(service))
    }

    /// Returns the document extraction service, when configured.
    #[must_use]
    pub fn documents(&self) -> Option<Arc<DocumentService>> {
        self.documents.read().ok().and_then(|slot| slot.clone())
    }

    /// Returns the namespace registry.
    #[must_use]
    pub fn namespaces(&self) -> &NamespaceRegistry {
        &self.namespaces
    }

    /// Resolves a prefixed name or absolute IRI.
    ///
    /// # Errors
    ///
    /// Propagates resolution failures.
    pub fn resolve(&self, name: &str) -> Result<Id> {
        self.namespaces.resolve(name)
    }

    /// Returns the instance service.
    #[must_use]
    pub fn instances(&self) -> &InstanceService {
        &self.instances
    }

    /// Returns the OWL schema manager.
    #[must_use]
    pub fn owl(&self) -> &OwlManager {
        self.owl.as_ref()
    }

    /// Returns the SKOS taxonomy manager.
    #[must_use]
    pub fn skos(&self) -> &SkosManager {
        self.skos.as_ref()
    }

    /// Returns the external ontology registry.
    #[must_use]
    pub fn external(&self) -> &ExternalOntologyManager {
        self.external.as_ref()
    }

    /// Returns the classification engine.
    #[must_use]
    pub fn classify(&self) -> &ClassificationService {
        self.classify.as_ref()
    }

    /// Returns the embedding service.
    #[must_use]
    pub fn embedding(&self) -> &EmbeddingService {
        self.embedding.as_ref()
    }

    /// Returns the inference engine.
    #[must_use]
    pub fn inference(&self) -> &RuleInferenceEngine {
        self.inference.as_ref()
    }

    /// Returns the job manager.
    #[must_use]
    pub fn jobs(&self) -> &JobManager {
        &self.jobs
    }

    /// Returns the source registry and sync service.
    #[must_use]
    pub fn sources(&self) -> &SourceService {
        self.sources.as_ref()
    }

    fn handle_source(&self, command: SourceCommand) -> Result<CommandResult> {
        self.sources.execute(command)
    }

    /// Runs blocking filesystem sync on a pool-gated thread (Phase 12: §35).
    ///
    /// Directory walks and file reads never block async workers; at most
    /// `limits.max_blocking_tasks` syncs run at once.
    async fn handle_source_sync(&self, command: SourceCommand) -> Result<CommandResult> {
        let sources = std::sync::Arc::clone(&self.sources);
        self.spawn_blocking(move || sources.execute(command)).await
    }

    /// Returns the rule-based extraction service.
    #[must_use]
    pub fn extractions(&self) -> &ExtractionService {
        &self.extractions
    }

    /// Returns the vocabulary discovery service.
    #[must_use]
    pub fn vocabulary(&self) -> &VocabularyService {
        &self.vocabulary
    }

    /// Returns the taxonomy inference service.
    #[must_use]
    pub fn taxonomy_build(&self) -> &TaxonomyBuildService {
        &self.taxonomy_build
    }

    /// Applies knowledge maintenance settings.
    #[must_use]
    pub fn with_knowledge_config(mut self, config: &KnowledgeConfig) -> Self {
        self.knowledge
            .set_require_validation(config.require_validation_before_commit);
        self
    }

    /// Returns the knowledge maintenance service.
    #[must_use]
    pub fn knowledge(&self) -> &KnowledgeService {
        &self.knowledge
    }

    async fn handle_knowledge(&self, command: KnowledgeCommand) -> Result<CommandResult> {
        self.knowledge.execute(command).await
    }

    /// Returns the index projection service.
    #[must_use]
    pub fn index(&self) -> &IndexService {
        &self.index
    }

    async fn handle_index(&self, command: IndexCommand) -> Result<CommandResult> {
        self.index.execute(command).await
    }

    /// Returns the retrieval service.
    #[must_use]
    pub fn retrieval(&self) -> &RetrievalService {
        &self.retrieval
    }

    async fn handle_retrieval(&self, command: RetrievalCommand) -> Result<CommandResult> {
        self.retrieval.execute(command).await
    }

    /// Applies contextual resolution defaults (`[context]` lowest-precedence).
    #[must_use]
    pub fn with_context_config(mut self, config: &ContextConfig) -> Self {
        self.context.set_system_defaults(&config.defaults);
        self
    }

    /// Applies index projection settings.
    #[must_use]
    pub fn with_index_config(mut self, config: &IndexConfig) -> Self {
        self.index.set_tree_fanout(config.tree_fanout);
        self
    }

    /// Applies retrieval operator defaults.
    #[must_use]
    pub fn with_retrieval_config(mut self, config: &RetrievalConfig) -> Self {
        self.retrieval = self.retrieval.with_retrieval_config(config);
        self
    }

    /// Applies the active system default (`[system]`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the named system is not registered.
    pub fn with_system_config(mut self, config: &SystemConfig) -> Result<Self> {
        if let Some(name) = config.default_system.as_deref() {
            self.use_system(name)?;
        }
        Ok(self)
    }

    /// Applies operational limits (Phase 12: design §§35, 38).
    ///
    /// Sets the run-list page cap (`max_page_size`) and sizes the blocking
    /// worker pool (`max_blocking_tasks`). Filesystem sync and other
    /// blocking work run on pool-gated threads instead of async workers.
    #[must_use]
    pub fn with_limits_config(mut self, config: &ontology_core::config::LimitsConfig) -> Self {
        self.page_limit = config.max_page_size.max(1);
        self.blocking = std::sync::Arc::new(tokio::sync::Semaphore::new(
            config.max_blocking_tasks.max(1),
        ));
        self
    }

    /// Sets the JSONL audit sink: every command is appended with its outcome.
    ///
    /// Audit failures are logged but never fail the request.
    #[must_use]
    pub fn with_audit_log(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.audit_log = Some(path.into());
        self
    }

    /// Runs blocking work on a pool-gated thread (Phase 12: design §35).
    ///
    /// At most `limits.max_blocking_tasks` blocking closures run at once;
    /// async workers are never blocked by filesystem or maintenance IO.
    pub async fn spawn_blocking<F, T>(&self, work: F) -> Result<T>
    where
        F: FnOnce() -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let _permit = self
            .blocking
            .acquire()
            .await
            .map_err(|_| Error::validation("blocking pool is closed"))?;
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|error| Error::Io {
                detail: format!("blocking task failed: {error}"),
            })?
    }

    /// Applies query run settings.
    #[must_use]
    pub fn with_query_config(mut self, config: &QueryConfig) -> Self {
        self.query_policy = AnswerPolicy {
            require_citations: config.require_citations,
            allow_abstention: config.allow_abstention,
            ..AnswerPolicy::default()
        };
        self.query_budget = ResourceBudget {
            max_evidence: config.max_evidence,
            max_tokens: config.max_tokens,
            ..ResourceBudget::default()
        };
        self.query_max_stages = config.max_stages;
        self
    }

    /// Returns the shared run registry (query and pipeline run records).
    #[must_use]
    pub fn runs(&self) -> &RunStore {
        &self.runs
    }

    /// Returns the abstract systems plus their bindings and active default.
    #[must_use]
    pub fn systems(&self) -> &SystemRegistry {
        &self.systems
    }

    /// Registers a Markdown-authored system after validating it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete system and
    /// [`Error::Conflict`] for a duplicate name.
    pub fn register_system(&mut self, system: System) -> Result<()> {
        self.systems.register(system)
    }

    /// Registers a provider binding after validating it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete binding and
    /// [`Error::Conflict`] for a duplicate system binding.
    pub fn register_binding(&mut self, binding: SystemBinding) -> Result<()> {
        self.systems.bind(binding)
    }

    /// Sets the active system default for resolution.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown system.
    pub fn use_system(&mut self, name: &str) -> Result<()> {
        self.systems.use_system(name)
    }

    /// Borrows the query runner for one command.
    fn query_service(&self) -> QueryService<'_> {
        QueryService::new(
            &self.retrieval,
            &self.reasoning,
            &self.decisions,
            &self.store,
            &self.llm,
            &self.runs,
            self.query_policy.clone(),
            self.query_budget.clone(),
            self.query_max_stages,
        )
        .with_page_limit(self.page_limit)
    }

    /// Borrows the pipeline runner for one command.
    fn pipeline_service(&self) -> PipelineService<'_> {
        PipelineService::new(
            &self.retrieval,
            &self.reasoning,
            &self.llm,
            &self.runs,
            self.query_policy.clone(),
        )
        .with_page_limit(self.page_limit)
    }

    /// Explains a stored query run without re-running it (Phase 12: §37).
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for unknown runs and
    /// [`Error::validation`] for non-query runs.
    pub fn explain_query(&self, run_id: &Id) -> Result<ontology_core::query::QueryExplanation> {
        self.query_service().explain(run_id)
    }

    async fn handle_query(&self, command: QueryCommand) -> Result<CommandResult> {
        self.query_service().execute(command).await
    }

    /// Runs one question end to end, forwarding generation deltas to `sink`.
    ///
    /// Transports use this for streaming (HTTP SSE, CLI `--stream`); the
    /// collected answer still flows through verification before commit.
    ///
    /// # Errors
    ///
    /// Same as [`QueryCommand::Run`]: propagates step failures; abstentions
    /// return [`AnswerPolicy`](ontology_core::query::AnswerPolicy)-shaped
    /// refusals, not errors.
    pub async fn query_run_streaming(
        &self,
        request: &ontology_core::evidence::QueryRequest,
        options: ontology_core::command::QueryOptions,
        sink: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<ontology_core::query::VerifiedAnswer> {
        self.query_service()
            .run_streaming(request, options, sink)
            .await
    }

    async fn handle_pipeline(&self, command: PipelineCommand) -> Result<CommandResult> {
        self.pipeline_service().execute(command).await
    }

    /// Returns the underlying store.
    #[must_use]
    pub fn store(&self) -> &Arc<dyn RdfStore> {
        &self.store
    }

    /// Returns the contextual execution state.
    #[must_use]
    pub fn context(&self) -> &ContextService {
        &self.context
    }

    fn handle_context(&self, command: ContextCommand) -> Result<CommandResult> {
        Ok(CommandResult::Context(self.context.execute(command)?))
    }

    fn handle(&self, command: RdfCommand) -> Result<CommandResult> {
        match command {
            RdfCommand::CreateInstance(new) => {
                let instance = self.instances.create_instance(new)?;
                Ok(CommandResult::Resource(Self::resource(
                    &instance.id,
                    "instance",
                    &instance,
                )?))
            }
            RdfCommand::GetInstance { id, graph } => {
                let instance = self.instances.get_instance(&id, graph.as_ref())?;
                Ok(CommandResult::Resource(Self::resource(
                    &instance.id,
                    "instance",
                    &instance,
                )?))
            }
            RdfCommand::ListInstances(query) => {
                let limit = query.limit;
                let offset = query.offset;
                let summaries = self.instances.list_instances(query)?;
                let items = summaries
                    .iter()
                    .map(|summary| serde_json::to_value(summary).map_err(Error::serialization))
                    .collect::<Result<Vec<_>>>()?;
                Ok(CommandResult::Collection(CollectionResult {
                    count: items.len(),
                    items,
                    limit,
                    offset,
                }))
            }
            RdfCommand::UpdateInstance {
                id,
                patch,
                graph,
                source,
            } => {
                let instance = self.instances.update_instance(
                    &id,
                    patch,
                    graph.as_ref(),
                    source.as_deref(),
                )?;
                Ok(CommandResult::Resource(Self::resource(
                    &instance.id,
                    "instance",
                    &instance,
                )?))
            }
            RdfCommand::DeleteInstance { id, graph } => {
                let affected = self.instances.delete_instance(&id, graph.as_ref())?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_instance".to_owned(),
                    affected,
                    message: None,
                }))
            }
            RdfCommand::ListStatements { id, graph } => {
                let statements = self.instances.statements(&id, graph.as_ref())?;
                let items = statements
                    .iter()
                    .map(|statement| serde_json::to_value(statement).map_err(Error::serialization))
                    .collect::<Result<Vec<_>>>()?;
                Ok(CommandResult::Collection(CollectionResult {
                    count: items.len(),
                    limit: items.len(),
                    offset: 0,
                    items,
                }))
            }
            RdfCommand::AddStatements {
                id,
                statements,
                graph,
                source,
            } => {
                let statements = self.instances.add_statements(
                    &id,
                    &statements,
                    graph.as_ref(),
                    source.as_deref(),
                )?;
                let items = statements
                    .iter()
                    .map(|statement| serde_json::to_value(statement).map_err(Error::serialization))
                    .collect::<Result<Vec<_>>>()?;
                Ok(CommandResult::Collection(CollectionResult {
                    count: items.len(),
                    limit: items.len(),
                    offset: 0,
                    items,
                }))
            }
            RdfCommand::DeleteStatements {
                id,
                statement_ids,
                graph,
            } => {
                let affected =
                    self.instances
                        .delete_statements(&id, &statement_ids, graph.as_ref())?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_statements".to_owned(),
                    affected,
                    message: None,
                }))
            }
            RdfCommand::GetRelationships { id } => {
                let relationships = self.instances.relationships(&id)?;
                let items = relationships
                    .iter()
                    .map(|relationship| {
                        serde_json::to_value(relationship).map_err(Error::serialization)
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(CommandResult::Collection(CollectionResult {
                    count: items.len(),
                    limit: items.len(),
                    offset: 0,
                    items,
                }))
            }
            RdfCommand::Query { sparql } => Ok(CommandResult::Query(self.store.query(&sparql)?)),
            RdfCommand::Update { sparql } => {
                guard_registry_update(&sparql)?;
                self.store.update(&sparql)?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "update".to_owned(),
                    affected: 0,
                    message: None,
                }))
            }
            RdfCommand::ListGraphs => {
                let graphs = self.store.graphs()?;
                let items = graphs
                    .iter()
                    .map(|graph| serde_json::to_value(graph).map_err(Error::serialization))
                    .collect::<Result<Vec<_>>>()?;
                Ok(CommandResult::Collection(CollectionResult {
                    count: items.len(),
                    limit: items.len(),
                    offset: 0,
                    items,
                }))
            }
            RdfCommand::ClearGraph { graph } => {
                guard_graph(&graph)?;
                let quads = self.store.get(QuadPattern::new().with_graph(graph))?;
                self.store.delete(&quads)?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "clear_graph".to_owned(),
                    affected: quads.len(),
                    message: None,
                }))
            }
            RdfCommand::Import {
                format,
                data,
                graph,
            } => {
                if let Some(graph) = graph.as_ref() {
                    guard_graph(graph)?;
                }
                let format = format.parse::<ontology_core::format::RdfFormat>()?;
                let inserted =
                    self.store
                        .load_from_slice(format, data.as_bytes(), None, graph.as_ref())?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "import".to_owned(),
                    affected: inserted as usize,
                    message: Some(format!("{inserted} quads parsed")),
                }))
            }
            RdfCommand::Export { format, graph } => {
                let format = format.parse::<ontology_core::format::RdfFormat>()?;
                let data = self.store.serialize(format, graph.as_ref())?;
                Ok(CommandResult::Export {
                    format: format.as_str().to_owned(),
                    data,
                })
            }
        }
    }

    async fn handle_registry(&self, command: RegistryCommand) -> Result<CommandResult> {
        let registry = self.registry.as_ref().ok_or_else(|| Error::Unsupported {
            operation: "registry is not configured".to_owned(),
        })?;
        Ok(CommandResult::Registry(registry.execute(&command).await?))
    }

    async fn handle_project(&self, command: ProjectCommand) -> Result<CommandResult> {
        let project = self.project.as_ref().ok_or_else(|| Error::Unsupported {
            operation: "project layer is not configured".to_owned(),
        })?;
        Ok(CommandResult::Project(project.execute(&command).await?))
    }

    async fn handle_document(&self, command: DocumentCommand) -> Result<CommandResult> {
        let documents = self.documents().ok_or_else(|| Error::Unsupported {
            operation: "document extraction is not configured".to_owned(),
        })?;
        match command {
            DocumentCommand::Extract(request) => {
                Ok(CommandResult::Document(documents.extract(request).await?))
            }
            DocumentCommand::Get { id } => Ok(CommandResult::Document(documents.get(&id).await?)),
        }
    }

    async fn handle_job(&self, command: JobCommand) -> Result<CommandResult> {
        match command {
            JobCommand::Submit(request) => Ok(CommandResult::Job(self.jobs.submit(request).await?)),
            JobCommand::Get { id } | JobCommand::Results { id } => {
                Ok(CommandResult::Job(self.jobs.get(&id).await?))
            }
            JobCommand::List => {
                let statuses = self.jobs.list().await?;
                let limit = statuses.len();
                Ok(CommandResult::Collection(Self::collection(
                    &statuses, limit, 0,
                )?))
            }
            JobCommand::Cancel { id } => Ok(CommandResult::Job(self.jobs.cancel(&id).await?)),
            JobCommand::Retry { id } => Ok(CommandResult::Job(self.jobs.retry(&id).await?)),
        }
    }

    async fn handle_ontology(&self, command: OntologyCommand) -> Result<CommandResult> {
        match command {
            OntologyCommand::CreateClass(class) => {
                let id = self.owl.create_class(class).await?;
                self.class_resource(&id).await
            }
            OntologyCommand::GetClass { id } => self.class_resource(&id).await,
            OntologyCommand::ListClasses(query) => {
                let limit = query.limit;
                let offset = query.offset;
                let classes = self.owl.list_classes(query).await?;
                Ok(CommandResult::Collection(Self::collection(
                    &classes, limit, offset,
                )?))
            }
            OntologyCommand::UpdateClass(class) => {
                let id = self.owl.update_class(class).await?;
                self.class_resource(&id).await
            }
            OntologyCommand::DeleteClass { id } => {
                let affected = self.owl.delete_class(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_class".to_owned(),
                    affected,
                    message: None,
                }))
            }
            OntologyCommand::CreateProperty(property) => {
                let id = self.owl.create_property(property).await?;
                self.property_resource(&id).await
            }
            OntologyCommand::GetProperty { id } => self.property_resource(&id).await,
            OntologyCommand::ListProperties(query) => {
                let limit = query.limit;
                let offset = query.offset;
                let properties = self.owl.list_properties(query).await?;
                Ok(CommandResult::Collection(Self::collection(
                    &properties,
                    limit,
                    offset,
                )?))
            }
            OntologyCommand::UpdateProperty(property) => {
                let id = self.owl.update_property(property).await?;
                self.property_resource(&id).await
            }
            OntologyCommand::DeleteProperty { id } => {
                let affected = self.owl.delete_property(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_property".to_owned(),
                    affected,
                    message: None,
                }))
            }
            OntologyCommand::ClassHierarchy { id } => {
                let hierarchy = self.owl.hierarchy(&id).await?;
                Ok(CommandResult::Resource(Self::resource(
                    &hierarchy.class,
                    "class_hierarchy",
                    &hierarchy,
                )?))
            }
            OntologyCommand::Validate { scope } => {
                Ok(CommandResult::Validation(self.owl.validate(scope).await?))
            }
            OntologyCommand::CreateOntology(ontology) => {
                let id = self.owl.create_ontology(ontology).await?;
                self.ontology_resource(&id).await
            }
            OntologyCommand::GetOntology { id } => self.ontology_resource(&id).await,
            OntologyCommand::ListOntologies => {
                let ontologies = self.owl.list_ontologies().await?;
                let limit = ontologies.len();
                Ok(CommandResult::Collection(Self::collection(
                    &ontologies,
                    limit,
                    0,
                )?))
            }
            OntologyCommand::UpdateOntology(ontology) => {
                let id = self.owl.update_ontology(ontology).await?;
                self.ontology_resource(&id).await
            }
            OntologyCommand::DeleteOntology { id } => {
                let affected = self.owl.delete_ontology(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_ontology".to_owned(),
                    affected,
                    message: None,
                }))
            }
            OntologyCommand::OntologyVersions { id } => {
                let versions = self.owl.ontology_versions(&id).await?;
                let limit = versions.len();
                Ok(CommandResult::Collection(Self::collection(
                    &versions, limit, 0,
                )?))
            }
            OntologyCommand::ApplicableProperties { class } => {
                let properties = self.owl.applicable_properties(&class).await?;
                let limit = properties.len();
                Ok(CommandResult::Collection(Self::collection(
                    &properties,
                    limit,
                    0,
                )?))
            }
            OntologyCommand::ApplicableClasses { properties } => {
                let classes = self.owl.applicable_classes(&properties).await?;
                let limit = classes.len();
                Ok(CommandResult::Collection(Self::collection(
                    &classes, limit, 0,
                )?))
            }
        }
    }

    async fn class_resource(&self, id: &Id) -> Result<CommandResult> {
        let class = self.owl.get_class(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &class.id,
            "owl_class",
            &class,
        )?))
    }

    async fn property_resource(&self, id: &Id) -> Result<CommandResult> {
        let property = self.owl.get_property(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &property.id,
            "owl_property",
            &property,
        )?))
    }

    async fn ontology_resource(&self, id: &Id) -> Result<CommandResult> {
        let ontology = self.owl.get_ontology(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &ontology.id,
            "ontology",
            &ontology,
        )?))
    }

    async fn handle_taxonomy(&self, command: TaxonomyCommand) -> Result<CommandResult> {
        match command {
            TaxonomyCommand::CreateScheme(scheme) => {
                let id = self.skos.create_scheme(scheme).await?;
                self.scheme_resource(&id).await
            }
            TaxonomyCommand::GetScheme { id } => self.scheme_resource(&id).await,
            TaxonomyCommand::ListSchemes => {
                let schemes = self.skos.list_schemes().await?;
                let limit = schemes.len();
                Ok(CommandResult::Collection(Self::collection(
                    &schemes, limit, 0,
                )?))
            }
            TaxonomyCommand::UpdateScheme(scheme) => {
                let id = self.skos.update_scheme(scheme).await?;
                self.scheme_resource(&id).await
            }
            TaxonomyCommand::DeleteScheme { id } => {
                let affected = self.skos.delete_scheme(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_scheme".to_owned(),
                    affected,
                    message: None,
                }))
            }
            TaxonomyCommand::SchemeVersions { id } => {
                let versions = self.skos.scheme_versions(&id).await?;
                let limit = versions.len();
                Ok(CommandResult::Collection(Self::collection(
                    &versions, limit, 0,
                )?))
            }
            TaxonomyCommand::CreateConcept(concept) => {
                let id = self.skos.create_concept(concept).await?;
                self.concept_resource(&id).await
            }
            TaxonomyCommand::GetConcept { id } => self.concept_resource(&id).await,
            TaxonomyCommand::ListConcepts(query) => {
                let limit = query.limit;
                let offset = query.offset;
                let concepts = self.skos.list_concepts(query).await?;
                Ok(CommandResult::Collection(Self::collection(
                    &concepts, limit, offset,
                )?))
            }
            TaxonomyCommand::UpdateConcept(concept) => {
                let id = self.skos.update_concept(concept).await?;
                self.concept_resource(&id).await
            }
            TaxonomyCommand::DeleteConcept { id } => {
                let affected = self.skos.delete_concept(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_concept".to_owned(),
                    affected,
                    message: None,
                }))
            }
            TaxonomyCommand::SearchConcepts { query, scheme } => {
                let matches = self.skos.search(&query, scheme.as_ref()).await?;
                let limit = matches.len();
                Ok(CommandResult::Collection(Self::collection(
                    &matches, limit, 0,
                )?))
            }
            TaxonomyCommand::AddRelation {
                source,
                relation,
                target,
            } => {
                self.skos.add_relation(&source, relation, &target).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "add_relation".to_owned(),
                    affected: 1,
                    message: None,
                }))
            }
            TaxonomyCommand::RemoveRelation {
                source,
                relation,
                target,
            } => {
                self.skos
                    .remove_relation(&source, relation, &target)
                    .await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "remove_relation".to_owned(),
                    affected: 1,
                    message: None,
                }))
            }
            TaxonomyCommand::ListRelations { id } => {
                let relations = self.skos.relations(&id).await?;
                let limit = relations.len();
                Ok(CommandResult::Collection(Self::collection(
                    &relations, limit, 0,
                )?))
            }
            TaxonomyCommand::Descendants { id } => {
                let concepts = self.skos.descendants(&id).await?;
                let limit = concepts.len();
                Ok(CommandResult::Collection(Self::collection(
                    &concepts, limit, 0,
                )?))
            }
            TaxonomyCommand::Ancestors { id } => {
                let concepts = self.skos.ancestors(&id).await?;
                let limit = concepts.len();
                Ok(CommandResult::Collection(Self::collection(
                    &concepts, limit, 0,
                )?))
            }
            TaxonomyCommand::ConceptTree { scheme } => {
                let trees = self.skos.tree(&scheme).await?;
                Ok(CommandResult::Resource(Self::resource(
                    &scheme,
                    "concept_tree",
                    &trees,
                )?))
            }
            TaxonomyCommand::MoveConcept {
                id,
                broader,
                scheme,
            } => {
                self.skos
                    .move_concept(&id, broader.as_ref(), scheme.as_ref())
                    .await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "move_concept".to_owned(),
                    affected: 1,
                    message: None,
                }))
            }
            TaxonomyCommand::MergeSchemes { source, target } => Ok(CommandResult::Taxonomy(
                self.skos.merge_schemes(&source, &target).await?,
            )),
            TaxonomyCommand::ValidateTaxonomy { scheme } => Ok(CommandResult::Taxonomy(
                self.skos.validate(scheme.as_ref()).await?,
            )),
            TaxonomyCommand::CreateCollection(collection) => {
                let id = self.skos.create_collection(collection).await?;
                self.collection_resource(&id).await
            }
            TaxonomyCommand::GetCollection { id } => self.collection_resource(&id).await,
            TaxonomyCommand::ListCollections { scheme } => {
                let collections = self.skos.list_collections(scheme.as_ref()).await?;
                let limit = collections.len();
                Ok(CommandResult::Collection(Self::collection(
                    &collections,
                    limit,
                    0,
                )?))
            }
            TaxonomyCommand::DeleteCollection { id } => {
                let affected = self.skos.delete_collection(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_collection".to_owned(),
                    affected,
                    message: None,
                }))
            }
        }
    }

    async fn handle_external(&self, command: ExternalCommand) -> Result<CommandResult> {
        match command {
            ExternalCommand::Import(request) => {
                let report = self.external.import(request).await?;
                Ok(CommandResult::Resource(Self::resource(
                    &report.ontology,
                    "import_report",
                    &report,
                )?))
            }
            ExternalCommand::Get { id } => self.external_resource(&id).await,
            ExternalCommand::List => {
                let ontologies = self.external.list().await?;
                let limit = ontologies.len();
                Ok(CommandResult::Collection(Self::collection(
                    &ontologies,
                    limit,
                    0,
                )?))
            }
            ExternalCommand::Sync { id } => {
                let report = self.external.sync(&id).await?;
                Ok(CommandResult::Resource(Self::resource(
                    &report.ontology,
                    "import_report",
                    &report,
                )?))
            }
            ExternalCommand::Delete { id } => {
                let affected = self.external.delete(&id).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_external_ontology".to_owned(),
                    affected,
                    message: None,
                }))
            }
            ExternalCommand::MapClass(mapping) => {
                let value = mapping.clone();
                let id = self.external.map_class(mapping).await?;
                Ok(CommandResult::Resource(Self::resource(
                    &id,
                    "class_mapping",
                    &value,
                )?))
            }
            ExternalCommand::MapProperty(mapping) => {
                let value = mapping.clone();
                let id = self.external.map_property(mapping).await?;
                Ok(CommandResult::Resource(Self::resource(
                    &id,
                    "property_mapping",
                    &value,
                )?))
            }
            ExternalCommand::ListClassMappings(query) => {
                let limit = query.limit;
                let offset = query.offset;
                let mappings = self.external.list_class_mappings(query).await?;
                Ok(CommandResult::Collection(Self::collection(
                    &mappings, limit, offset,
                )?))
            }
            ExternalCommand::ListPropertyMappings(query) => {
                let limit = query.limit;
                let offset = query.offset;
                let mappings = self.external.list_property_mappings(query).await?;
                Ok(CommandResult::Collection(Self::collection(
                    &mappings, limit, offset,
                )?))
            }
            ExternalCommand::ValidateMappings => Ok(CommandResult::Mapping(
                self.external.validate_mappings().await?,
            )),
        }
    }

    async fn scheme_resource(&self, id: &Id) -> Result<CommandResult> {
        let scheme = self.skos.get_scheme(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &scheme.id,
            "concept_scheme",
            &scheme,
        )?))
    }

    async fn concept_resource(&self, id: &Id) -> Result<CommandResult> {
        let concept = self.skos.get_concept(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &concept.id,
            "concept",
            &concept,
        )?))
    }

    async fn collection_resource(&self, id: &Id) -> Result<CommandResult> {
        let collection = self.skos.get_collection(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &collection.id,
            "concept_collection",
            &collection,
        )?))
    }

    async fn external_resource(&self, id: &Id) -> Result<CommandResult> {
        let ontology = self.external.get(id).await?;
        Ok(CommandResult::Resource(Self::resource(
            &ontology.id,
            "external_ontology",
            &ontology,
        )?))
    }

    async fn handle_semantic(&self, command: SemanticCommand) -> Result<CommandResult> {
        match command {
            SemanticCommand::Classify { instance, options } => Ok(CommandResult::Classifications(
                self.classify.classify(&instance, options).await?,
            )),
            SemanticCommand::ClassifyBatch { instances, options } => {
                let batch = self.classify.classify_batch(&instances, options).await?;
                Ok(CommandResult::Classifications(batch.classifications))
            }
            SemanticCommand::ListClassifications { instance } => Ok(
                CommandResult::Classifications(self.classify.list(&instance).await?),
            ),
            SemanticCommand::OverrideClassification {
                instance,
                concept,
                confidence,
            } => Ok(CommandResult::Classifications(vec![
                self.classify
                    .override_classification(&instance, &concept, confidence)
                    .await?,
            ])),
            SemanticCommand::ReviewClassification {
                classification,
                approved,
            } => Ok(CommandResult::Classifications(vec![
                self.classify.review(&classification, approved).await?,
            ])),
            SemanticCommand::Reclassify { instance, options } => Ok(
                CommandResult::Classifications(self.classify.reclassify(&instance, options).await?),
            ),
            SemanticCommand::GenerateEmbeddings {
                instance,
                attributes,
            } => Ok(CommandResult::Embeddings(
                self.embedding
                    .generate(&instance, &attributes, None)
                    .await?,
            )),
            SemanticCommand::SearchSimilar {
                instance,
                limit,
                filter,
            } => Ok(CommandResult::Similarity(
                self.embedding.search(&instance, limit, filter).await?,
            )),
            SemanticCommand::ListEmbeddings { instance } => Ok(CommandResult::Embeddings(
                self.embedding.list(&instance).await?,
            )),
            SemanticCommand::DeleteEmbeddings { instance } => {
                let affected = self.embedding.delete(&instance).await?;
                Ok(CommandResult::Report(OperationReport {
                    operation: "delete_embeddings".to_owned(),
                    affected,
                    message: None,
                }))
            }
            SemanticCommand::PreviewInference { instance, options } => Ok(CommandResult::Preview(
                self.inference.preview(&instance, options).await?,
            )),
            SemanticCommand::ApplyInference {
                instance,
                options,
                policy,
            } => Ok(CommandResult::Inference(
                self.inference.apply(&instance, policy, options).await?,
            )),
            SemanticCommand::ExplainInference { instance, options } => Ok(CommandResult::Preview(
                self.inference.preview(&instance, options).await?,
            )),
        }
    }

    fn collection<T: Serialize>(
        values: &[T],
        limit: usize,
        offset: usize,
    ) -> Result<CollectionResult> {
        let items = values
            .iter()
            .map(|value| serde_json::to_value(value).map_err(Error::serialization))
            .collect::<Result<Vec<_>>>()?;
        Ok(CollectionResult {
            count: items.len(),
            items,
            limit,
            offset,
        })
    }

    pub(crate) fn resource<T: Serialize>(id: &Id, kind: &str, value: &T) -> Result<ResourceResult> {
        Ok(ResourceResult {
            id: id.to_string(),
            kind: kind.to_owned(),
            resource: serde_json::to_value(value).map_err(Error::serialization)?,
        })
    }
}

impl ApplicationService {
    /// Executes one RDF command. Exposed for interfaces that dispatch by family.
    ///
    /// # Errors
    ///
    /// Propagates domain errors.
    pub fn execute_rdf(&self, command: RdfCommand) -> Result<CommandResult> {
        self.handle(command)
    }

    /// Returns a graph name from a prefixed or absolute name.
    ///
    /// # Errors
    ///
    /// Propagates resolution failures.
    pub fn resolve_graph(&self, name: &str) -> Result<GraphName> {
        Ok(GraphName::Iri(self.namespaces.resolve(name)?))
    }
}

#[async_trait::async_trait]
impl OntologyService for ApplicationService {
    async fn execute(&self, command: Command) -> Result<CommandResult> {
        // Resolve the audit address before the match moves the command.
        let address = command_address(&command);
        let outcome = match command {
            Command::Rdf(command) => self.handle(command),
            Command::Ontology(command) => self.handle_ontology(command).await,
            Command::Taxonomy(command) => self.handle_taxonomy(command).await,
            Command::External(command) => self.handle_external(command).await,
            Command::Semantic(command) => self.handle_semantic(command).await,
            Command::Job(command) => self.handle_job(command).await,
            Command::Document(command) => self.handle_document(command).await,
            Command::Registry(command) => self.handle_registry(command).await,
            Command::Project(command) => self.handle_project(command).await,
            Command::Context(command) => self.handle_context(command),
            Command::Knowledge(command) => self.handle_knowledge(command).await,
            Command::Index(command) => self.handle_index(command).await,
            Command::Retrieval(command) => self.handle_retrieval(command).await,
            Command::Query(command) => self.handle_query(command).await,
            Command::Pipeline(command) => self.handle_pipeline(command).await,
            Command::Source(command) => {
                if matches!(command, SourceCommand::SourceSync { .. }) {
                    self.handle_source_sync(command).await
                } else {
                    self.handle_source(command)
                }
            }
        };
        // Service-level audit (Phase 12: design §§36-37): every command is
        // appended as one JSONL object with its outcome when a sink is set.
        // Transports share this path, so HTTP, CLI, and MCP are covered
        // uniformly. Failures to write are logged, never fatal.
        if let Some(path) = &self.audit_log {
            append_audit(path, &address, &outcome);
        }
        outcome
    }
}

/// Best-effort JSONL audit append: logs but never fails the request.
fn append_audit(
    path: &std::path::Path,
    address: &(String, String),
    outcome: &Result<CommandResult>,
) {
    let (family, action) = address;
    let (status, error) = match outcome {
        Ok(_) => ("ok", None),
        Err(error) => ("error", Some(error.to_string())),
    };
    let record = serde_json::json!({
        "timestamp": chrono::Utc::now(),
        "family": family,
        "action": action,
        "outcome": status,
        "error": error,
    });
    let line = match serde_json::to_string(&record) {
        Ok(line) => line,
        Err(error) => {
            tracing::warn!(%error, "could not encode service audit record");
            return;
        }
    };
    let result = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(format!("{line}\n").as_bytes())
        });
    if let Err(error) = result {
        tracing::warn!(%error, path = %path.display(), "could not write service audit log");
    }
}

/// Extracts the `(family, action)` address of a command for audit records.
/// Falls back to `"unknown"` when the shape is unexpected; never fails.
fn command_address(command: &Command) -> (String, String) {
    let value = serde_json::to_value(command).unwrap_or(serde_json::Value::Null);
    let family = value
        .get("family")
        .and_then(|family| family.as_str())
        .unwrap_or("unknown")
        .to_owned();
    let action = value
        .get("command")
        .and_then(|command| command.get("action"))
        .and_then(|action| action.as_str())
        .unwrap_or("unknown")
        .to_owned();
    (family, action)
}

fn guard_graph(graph: &GraphName) -> Result<()> {
    if let GraphName::Iri(iri) = graph {
        if is_protected_registry_graph(iri) {
            return Err(Error::GraphReadOnly {
                graph: iri.to_string(),
                store: "registry metadata is managed by the registry service".to_owned(),
            });
        }
    }
    Ok(())
}

fn guard_registry_update(sparql: &str) -> Result<()> {
    let lower = sparql.to_ascii_lowercase();
    for prefix in [
        "urn:onto:registry:release:",
        "urn:onto:registry:analysis:",
        "urn:onto:registry:validation:",
    ] {
        if lower.contains(prefix) {
            return Err(Error::GraphReadOnly {
                graph: prefix.to_owned(),
                store: "registry release and report graphs are immutable".to_owned(),
            });
        }
    }
    if lower.contains("urn:onto:registry:provenance") || lower.contains(REGISTRY_NAMESPACE) {
        return Err(Error::GraphReadOnly {
            graph: REGISTRY_NAMESPACE.to_owned(),
            store: "registry metadata is managed by the registry service".to_owned(),
        });
    }
    Ok(())
}
