//! Configuration for storage, logging, namespaces, and limits.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::document::{ExtractionMode, TextFormat};
use crate::error::{Error, Result};
use crate::id::Id;
use crate::namespace::NamespaceRegistry;

/// Where the RDF store lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageBackend {
    /// An in-memory store, discarded when the process exits.
    #[default]
    Memory,
    /// A persistent RocksDB database directory named by `path`.
    Persistent,
}

/// Storage settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Backing store.
    #[serde(default)]
    pub backend: StorageBackend,
    /// Database directory, required for [`StorageBackend::Persistent`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Open the database without write access.
    #[serde(default)]
    pub read_only: bool,
    /// RocksDB `max_open_files`; `None` keeps the engine default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_open_files: Option<u32>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            backend: StorageBackend::Memory,
            path: None,
            read_only: false,
            max_open_files: None,
        }
    }
}

impl StorageConfig {
    /// Returns the database directory, or an error when a persistent store has
    /// no path configured.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for an incomplete persistent configuration.
    pub fn database_path(&self) -> Result<Option<&Path>> {
        match self.backend {
            StorageBackend::Memory => Ok(None),
            StorageBackend::Persistent => {
                self.path.as_deref().map(Some).ok_or_else(|| Error::Config {
                    detail: "storage.backend = \"persistent\" requires storage.path".to_owned(),
                })
            }
        }
    }
}

/// Logging settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// `tracing` environment filter (e.g. `info,ontology_rdf=debug`).
    #[serde(default = "default_log_filter")]
    pub filter: String,
    /// Emit one JSON object per event.
    #[serde(default)]
    pub json: bool,
}

/// When the RDF/XML graph registry is synchronised into the main store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphsSync {
    /// Parse and persist the registry while the process starts.
    #[default]
    OnStartup,
    /// Use whatever the main store already holds; sync only on demand.
    Manual,
}

/// How an update that touches more than one store is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    /// Reject the update before writing anything.
    #[default]
    Strict,
    /// Execute one group per store, without cross-store rollback.
    Split,
}

fn default_graphs_root() -> PathBuf {
    PathBuf::from("./data/graphs")
}

/// Multi-graph backend settings.
///
/// When the section is absent or `enabled = false`, the process runs in
/// single-store mode and behaves exactly as before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphsConfig {
    /// Turns the registry and satellite stores on.
    #[serde(default)]
    pub enabled: bool,
    /// RDF/XML root configuration; required when `enabled` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<PathBuf>,
    /// Parent directory for satellite stores.
    #[serde(default = "default_graphs_root")]
    pub root: PathBuf,
    /// Startup synchronisation behaviour.
    #[serde(default)]
    pub sync: GraphsSync,
    /// Cross-store update policy.
    #[serde(default)]
    pub update_policy: UpdatePolicy,
}

impl Default for GraphsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            registry: None,
            root: default_graphs_root(),
            sync: GraphsSync::OnStartup,
            update_policy: UpdatePolicy::Strict,
        }
    }
}

impl GraphsConfig {
    /// Returns whether the registry section is active.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
}

fn default_registry_artifact_dir() -> PathBuf {
    PathBuf::from("./data/registry")
}

fn default_max_source_bytes() -> u64 {
    50 * 1024 * 1024
}

fn default_max_sync_bytes() -> u64 {
    4 * 1024 * 1024
}

fn default_public_base_url() -> String {
    "http://127.0.0.1:8080".to_owned()
}

fn default_project_base_iri() -> String {
    "urn:onto:project:".to_owned()
}

/// Semantic registry settings.
///
/// The section is optional; defaults keep local ingestion available. Remote
/// access is always opt-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryConfig {
    /// Directory for content-addressed source and distribution artifacts.
    #[serde(default = "default_registry_artifact_dir")]
    pub artifact_dir: PathBuf,
    /// Maximum local or remote source size.
    #[serde(default = "default_max_source_bytes")]
    pub max_source_bytes: u64,
    /// Maximum multipart upload size.
    #[serde(default = "default_max_source_bytes")]
    pub max_upload_bytes: u64,
    /// Sources above this size use the background job path.
    #[serde(default = "default_max_sync_bytes")]
    pub max_sync_bytes: u64,
    /// Allow HTTP(S) source retrieval.
    #[serde(default)]
    pub allow_remote: bool,
    /// Exact host names allowed for remote retrieval; `*` opts into all hosts.
    #[serde(default)]
    pub remote_hosts: Vec<String>,
    /// Require every import to resolve before publication.
    #[serde(default)]
    pub require_resolved_imports: bool,
    /// Base URL used to render human-facing download links.
    #[serde(default = "default_public_base_url")]
    pub public_base_url: String,
}

impl Default for RegistryConfig {
    fn default() -> Self {
        Self {
            artifact_dir: default_registry_artifact_dir(),
            max_source_bytes: default_max_source_bytes(),
            max_upload_bytes: default_max_source_bytes(),
            max_sync_bytes: default_max_sync_bytes(),
            allow_remote: false,
            remote_hosts: Vec::new(),
            require_resolved_imports: false,
            public_base_url: default_public_base_url(),
        }
    }
}

/// Knowledge maintenance settings (Phase 5: design §15).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeConfig {
    /// Commits require a validated proposal (or accepted mapping).
    /// Disable only for bootstrapping; production stays enabled.
    #[serde(default = "default_require_validation")]
    pub require_validation_before_commit: bool,
}

fn default_require_validation() -> bool {
    true
}

impl Default for KnowledgeConfig {
    fn default() -> Self {
        Self {
            require_validation_before_commit: true,
        }
    }
}

/// Project-management settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// Absolute IRI prefix for generated project and work identifiers.
    #[serde(default = "default_project_base_iri")]
    pub base_iri: String,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            base_iri: default_project_base_iri(),
        }
    }
}

fn default_extraction_dir() -> PathBuf {
    PathBuf::from("./data/extractions")
}

fn default_shim_path() -> PathBuf {
    PathBuf::from("./python")
}

fn default_extraction_backend() -> String {
    "pipeline".to_owned()
}

fn default_extraction_tier() -> String {
    "default".to_owned()
}

fn default_max_input_bytes() -> u64 {
    200 * 1024 * 1024
}

fn default_extraction_concurrency() -> usize {
    1
}

fn default_extraction_timeout() -> u64 {
    900
}

fn default_max_text_bytes() -> usize {
    5 * 1024 * 1024
}

/// Document extraction settings.
///
/// When the section is absent or `enabled = false`, the process carries no
/// extractor and document commands report the capability as unsupported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionConfig {
    /// Turns the MinerU extractor on.
    #[serde(default)]
    pub enabled: bool,
    /// Extraction mode used when a request does not override it.
    #[serde(default)]
    pub mode: ExtractionMode,
    /// Text format used when a request does not override it.
    #[serde(default)]
    pub text_format: TextFormat,
    /// Root directory for content-addressed runs.
    #[serde(default = "default_extraction_dir")]
    pub output_dir: PathBuf,
    /// Directory containing the `onto_mineru` Python shim.
    #[serde(default = "default_shim_path")]
    pub shim_path: PathBuf,
    /// Virtual environment holding MinerU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venv: Option<PathBuf>,
    /// MinerU backend (`pipeline`, `vlm`, …).
    #[serde(default = "default_extraction_backend")]
    pub backend: String,
    /// MinerU model tier.
    #[serde(default = "default_extraction_tier")]
    pub tier: String,
    /// Local MinerU model directory; downloading is opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_source: Option<PathBuf>,
    /// Largest accepted source file.
    #[serde(default = "default_max_input_bytes")]
    pub max_input_bytes: u64,
    /// Maximum concurrent MinerU parses.
    #[serde(default = "default_extraction_concurrency")]
    pub max_concurrency: usize,
    /// Soft timeout communicated to the shim.
    #[serde(default = "default_extraction_timeout")]
    pub timeout_seconds: u64,
    /// Keep raw MinerU intermediates after a successful run.
    #[serde(default)]
    pub keep_intermediates: bool,
    /// Cap on text returned inline by interfaces.
    #[serde(default = "default_max_text_bytes")]
    pub max_text_bytes: usize,
}

impl Default for ExtractionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: ExtractionMode::Both,
            text_format: TextFormat::Markdown,
            output_dir: default_extraction_dir(),
            shim_path: default_shim_path(),
            venv: None,
            backend: default_extraction_backend(),
            tier: default_extraction_tier(),
            model_source: None,
            max_input_bytes: default_max_input_bytes(),
            max_concurrency: default_extraction_concurrency(),
            timeout_seconds: default_extraction_timeout(),
            keep_intermediates: false,
            max_text_bytes: default_max_text_bytes(),
        }
    }
}

fn default_log_filter() -> String {
    "info".to_owned()
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            filter: default_log_filter(),
            json: false,
        }
    }
}

/// Operational limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitsConfig {
    /// Upper bound on concurrent blocking storage tasks (used from Phase 4).
    #[serde(default = "default_blocking_tasks")]
    pub max_blocking_tasks: usize,
    /// Upper bound on a single page of results.
    #[serde(default = "default_page_size")]
    pub max_page_size: usize,
}

fn default_blocking_tasks() -> usize {
    8
}

fn default_page_size() -> usize {
    1_000
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_blocking_tasks: default_blocking_tasks(),
            max_page_size: default_page_size(),
        }
    }
}

/// Optional internal agentstream connection (Phase 8: design §§18.9, 33).
///
/// Disabled by default: `enabled = false` (or an absent section) means
/// `LlmConnection { backend: None, origin: Disabled }` — no env is read, no
/// network runs, and LLM adapters fall back. `enabled = true` builds
/// `BackendFactory::openai_from_env` / `openai_config` from these fields with
/// origin `Internal`. Secrets stay out of the file: `api_key_env` names the
/// environment variable holding the key (default `OPENAI_API_KEY`); an absent
/// key means construction fails instead of reading anything else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmConfig {
    /// Turns the Internal backend construction on.
    #[serde(default)]
    pub enabled: bool,
    /// Model identifier sent as `BackendRequest.model`.
    #[serde(default = "default_llm_model")]
    pub model: String,
    /// Default token budget.
    #[serde(default = "default_llm_max_tokens")]
    pub max_tokens: u32,
    /// Default sampling temperature.
    #[serde(default = "default_llm_temperature")]
    pub temperature: f32,
    /// Backend timeout in seconds.
    #[serde(default = "default_llm_timeout_secs")]
    pub timeout_secs: u64,
    /// Provider base URL; unset means the provider default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Env var holding the API key; unset defaults to `OPENAI_API_KEY`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
}

fn default_llm_model() -> String {
    "gpt-4o-mini".to_owned()
}

fn default_llm_max_tokens() -> u32 {
    1024
}

fn default_llm_temperature() -> f32 {
    0.7
}

fn default_llm_timeout_secs() -> u64 {
    120
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model: default_llm_model(),
            max_tokens: default_llm_max_tokens(),
            temperature: default_llm_temperature(),
            timeout_secs: default_llm_timeout_secs(),
            base_url: None,
            api_key_env: None,
        }
    }
}

impl LlmConfig {
    /// Returns the secret handle for the configured API key variable.
    ///
    /// The handle names the variable only; the value is resolved at backend
    /// construction time and never stored. Defaults to `OPENAI_API_KEY`
    /// when `api_key_env` is unset.
    #[must_use]
    pub fn secret_ref(&self) -> crate::secret::SecretRef {
        crate::secret::SecretRef::new(
            self.api_key_env
                .clone()
                .unwrap_or_else(|| "OPENAI_API_KEY".to_owned()),
        )
    }
}

/// Complete application configuration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Storage settings.
    #[serde(default)]
    pub storage: StorageConfig,
    /// Logging settings.
    #[serde(default)]
    pub logging: LoggingConfig,
    /// Additional or overriding namespace prefixes.
    #[serde(default)]
    pub namespaces: BTreeMap<String, String>,
    /// Multi-graph registry settings.
    #[serde(default)]
    pub graphs: GraphsConfig,
    /// Semantic registry settings.
    #[serde(default)]
    pub registry: RegistryConfig,
    /// Project-management settings.
    #[serde(default)]
    pub project: ProjectConfig,
    /// Operational limits.
    #[serde(default)]
    pub limits: LimitsConfig,
    /// Document extraction settings.
    #[serde(default)]
    pub extraction: ExtractionConfig,
    /// Knowledge maintenance settings.
    #[serde(default)]
    pub knowledge: KnowledgeConfig,
    /// Optional agentstream connection settings.
    #[serde(default)]
    pub llm: LlmConfig,
    /// Decision layer settings.
    #[serde(default)]
    pub decision: DecisionConfig,
    /// Query run settings (Phase 10: design §§21-22).
    #[serde(default)]
    pub query: QueryConfig,
    /// Contextual resolution settings (Phase 11: design §§3-4).
    #[serde(default)]
    pub context: ContextConfig,
    /// Index projection settings (Phase 11: design §16).
    #[serde(default)]
    pub index: IndexConfig,
    /// Retrieval operator settings (Phase 11: design §19).
    #[serde(default)]
    pub retrieval: RetrievalConfig,
    /// Abstract system settings (Phase 11: design §27).
    #[serde(default)]
    pub system: SystemConfig,
}

/// Query run settings (Phase 10: design §§21-22).
///
/// Budgets bound work; they never relax verification. Answers always carry
/// citations when evidence supports them, and the pipeline abstains instead
/// of guessing when it cannot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryConfig {
    /// Refuse answers without citations.
    #[serde(default = "default_query_require_citations")]
    pub require_citations: bool,
    /// Refuse with a reason instead of guessing.
    #[serde(default = "default_query_allow_abstention")]
    pub allow_abstention: bool,
    /// Maximum evidence items assembled per run.
    #[serde(default = "default_query_max_evidence")]
    pub max_evidence: usize,
    /// Maximum tokens rendered or generated per run.
    #[serde(default = "default_query_max_tokens")]
    pub max_tokens: u32,
    /// Maximum retrieval stages per plan.
    #[serde(default = "default_query_max_stages")]
    pub max_stages: usize,
}

fn default_query_require_citations() -> bool {
    true
}

fn default_query_allow_abstention() -> bool {
    true
}

fn default_query_max_evidence() -> usize {
    200
}

fn default_query_max_tokens() -> u32 {
    8_000
}

fn default_query_max_stages() -> usize {
    8
}

impl Default for QueryConfig {
    fn default() -> Self {
        Self {
            require_citations: default_query_require_citations(),
            allow_abstention: default_query_allow_abstention(),
            max_evidence: default_query_max_evidence(),
            max_tokens: default_query_max_tokens(),
            max_stages: default_query_max_stages(),
        }
    }
}

/// Contextual resolution settings (Phase 11: design §§3-4).
///
/// `defaults` supplies service-level scope dimensions, applied at the
/// lowest precedence in `ContextCommand::Resolve` (under per-request defaults); keys are dimension names such as `dataset` or `workspace`.
/// (under the environment, the stack, and action ops).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextConfig {
    /// Lowest-precedence resolution defaults by dimension key.
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
}

/// Index projection settings (Phase 11: design §16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexConfig {
    /// Tree projection fanout used when rebuilding the tree index.
    #[serde(default = "default_tree_fanout")]
    pub tree_fanout: usize,
}

fn default_tree_fanout() -> usize {
    4
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            tree_fanout: default_tree_fanout(),
        }
    }
}

/// Retrieval operator settings (Phase 11: design §19).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalConfig {
    /// Operator used when a retrieve request names none (empty operator).
    #[serde(default = "default_retrieval_operator")]
    pub default_operator: String,
    /// Evidence cap for one operator call when the request sets no limit.
    #[serde(default = "default_retrieval_max_evidence")]
    pub max_evidence: usize,
    /// Lexical seeds drawn before graph operators run.
    #[serde(default = "default_retrieval_seed_limit")]
    pub seed_limit: usize,
}

fn default_retrieval_operator() -> String {
    "hybrid".to_owned()
}

fn default_retrieval_max_evidence() -> usize {
    10
}

fn default_retrieval_seed_limit() -> usize {
    3
}

impl Default for RetrievalConfig {
    fn default() -> Self {
        Self {
            default_operator: default_retrieval_operator(),
            max_evidence: default_retrieval_max_evidence(),
            seed_limit: default_retrieval_seed_limit(),
        }
    }
}

/// Abstract system settings (Phase 11: design §27).
///
/// Names the active system default applied at startup; the system must be
/// registered (e.g. from Markdown via `System::parse_markdown`) before the
/// default resolves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemConfig {
    /// Active system default applied at startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_system: Option<String>,
}

/// Decision layer settings (Phase 9: design §20).
///
/// The rule-based router runs first; the linear router is the
/// trees/logistic-regression adapter shape with hand-set default weights
/// (learning weights from external data is deferred). `allow_llm_router`
/// stays off: LLM-assisted reasoning is a disabled-gated adapter, never a
/// default path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionConfig {
    /// Router name: `"rule-based"` or `"linear"`.
    #[serde(default = "default_decision_router")]
    pub router: String,
    /// Whether LLM-assisted routing/reasoning may be selected.
    #[serde(default)]
    pub allow_llm_router: bool,
}

fn default_decision_router() -> String {
    "rule-based".to_owned()
}

impl Default for DecisionConfig {
    fn default() -> Self {
        Self {
            router: default_decision_router(),
            allow_llm_router: false,
        }
    }
}

impl Config {
    /// Parses configuration from a TOML document.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when the document is not valid TOML for this
    /// schema.
    pub fn from_toml_str(document: &str) -> Result<Self> {
        toml::from_str(document).map_err(|error| Error::Config {
            detail: error.to_string(),
        })
    }

    /// Reads configuration from a TOML file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when the file cannot be read or parsed.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let document = std::fs::read_to_string(path).map_err(|error| Error::Config {
            detail: format!("could not read {}: {error}", path.display()),
        })?;
        Self::from_toml_str(&document)
    }

    /// Loads configuration from `path` when it exists, otherwise defaults, and
    /// then applies environment overrides.
    ///
    /// Environment overrides:
    ///
    /// - `ONTO_STORAGE_PATH`: use a persistent store at this directory.
    /// - `ONTO_LOG`: `tracing` filter.
    ///
    /// # Errors
    ///
    /// Propagates read/parse failures from [`Config::from_file`].
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut config = match path {
            Some(path) if path.exists() => Self::from_file(path)?,
            _ => Self::default(),
        };
        config.apply_env();
        Ok(config)
    }

    /// Validates invariants that would otherwise fail later at runtime.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when a limit is zero or a persistent store has
    /// no path, and propagates namespace validation failures.
    pub fn validate(&self) -> Result<()> {
        self.storage.database_path()?;
        if self.limits.max_blocking_tasks == 0 {
            return Err(Error::Config {
                detail: "limits.max_blocking_tasks must be greater than zero".to_owned(),
            });
        }
        if self.limits.max_page_size == 0 {
            return Err(Error::Config {
                detail: "limits.max_page_size must be greater than zero".to_owned(),
            });
        }
        self.namespace_registry()?;
        self.graphs_config()?;
        self.registry_config()?;
        self.project_config()?;
        self.extraction_config()?;
        self.llm_config()?;
        self.decision_config()?;
        self.query_config()?;
        self.context_config()?;
        self.index_config()?;
        self.retrieval_config()?;
        self.system_config()?;
        Ok(())
    }

    /// Validates registry paths, limits, and remote-source policy.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when a path escapes its root, a size is zero,
    /// or remote access is enabled without an allowlist.
    pub fn registry_config(&self) -> Result<()> {
        let registry = &self.registry;
        if registry.artifact_dir.as_os_str().is_empty()
            || registry
                .artifact_dir
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return Err(Error::Config {
                detail: format!(
                    "registry.artifact_dir {} must be non-empty and must not contain `..`",
                    registry.artifact_dir.display()
                ),
            });
        }
        for (name, value) in [
            ("max_source_bytes", registry.max_source_bytes),
            ("max_upload_bytes", registry.max_upload_bytes),
            ("max_sync_bytes", registry.max_sync_bytes),
        ] {
            if value == 0 {
                return Err(Error::Config {
                    detail: format!("registry.{name} must be greater than zero"),
                });
            }
        }
        if registry.max_sync_bytes > registry.max_source_bytes {
            return Err(Error::Config {
                detail: "registry.max_sync_bytes must not exceed max_source_bytes".to_owned(),
            });
        }
        if registry.allow_remote && registry.remote_hosts.is_empty() {
            return Err(Error::Config {
                detail: "registry.allow_remote = true requires registry.remote_hosts".to_owned(),
            });
        }
        for host in &registry.remote_hosts {
            let host = host.trim();
            if host.is_empty() || (host != "*" && host.contains('*')) {
                return Err(Error::Config {
                    detail: format!("invalid registry.remote_hosts entry {host:?}"),
                });
            }
        }
        if !(registry.public_base_url.starts_with("http://")
            || registry.public_base_url.starts_with("https://"))
        {
            return Err(Error::Config {
                detail: "registry.public_base_url must be an HTTP(S) URL".to_owned(),
            });
        }
        Ok(())
    }

    /// Validates the project identifier prefix.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when the prefix is not an absolute IRI.
    pub fn project_config(&self) -> Result<()> {
        if Id::new(self.project.base_iri.as_str()).is_err() {
            return Err(Error::Config {
                detail: format!(
                    "project.base_iri {:?} must be an absolute IRI",
                    self.project.base_iri
                ),
            });
        }
        Ok(())
    }

    /// Validates the document extraction settings.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when extraction is enabled with an unusable
    /// shim, venv, or model directory, or with a zero limit.
    pub fn extraction_config(&self) -> Result<()> {
        let extraction = &self.extraction;
        if !extraction.enabled {
            return Ok(());
        }
        if !extraction.shim_path.exists() {
            return Err(Error::Config {
                detail: format!(
                    "extraction.shim_path {} does not exist",
                    extraction.shim_path.display()
                ),
            });
        }
        if let Some(venv) = &extraction.venv {
            if !venv.exists() {
                return Err(Error::Config {
                    detail: format!("extraction.venv {} does not exist", venv.display()),
                });
            }
        }
        if let Some(models) = &extraction.model_source {
            if !models.exists() {
                return Err(Error::Config {
                    detail: format!(
                        "extraction.model_source {} does not exist",
                        models.display()
                    ),
                });
            }
        }
        for (name, value) in [
            ("max_input_bytes", extraction.max_input_bytes),
            ("timeout_seconds", extraction.timeout_seconds),
            ("max_text_bytes", extraction.max_text_bytes as u64),
        ] {
            if value == 0 {
                return Err(Error::Config {
                    detail: format!("extraction.{name} must be greater than zero"),
                });
            }
        }
        if extraction.max_concurrency == 0 {
            return Err(Error::Config {
                detail: "extraction.max_concurrency must be greater than zero".to_owned(),
            });
        }
        Ok(())
    }

    /// Validates the multi-graph settings, which also depend on storage.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when the registry is enabled without a file,
    /// without persistent storage, or with a root directory that escapes the
    /// working tree.
    pub fn graphs_config(&self) -> Result<()> {
        if !self.graphs.enabled {
            return Ok(());
        }
        if self.graphs.registry.is_none() {
            return Err(Error::Config {
                detail: "graphs.enabled = true requires graphs.registry".to_owned(),
            });
        }
        if self.storage.backend != StorageBackend::Persistent {
            return Err(Error::Config {
                detail: "graphs.enabled = true requires storage.backend = \"persistent\""
                    .to_owned(),
            });
        }
        if self
            .graphs
            .root
            .components()
            .any(|component| component == Component::ParentDir)
        {
            return Err(Error::Config {
                detail: format!(
                    "graphs.root {} must not contain `..` components",
                    self.graphs.root.display()
                ),
            });
        }
        Ok(())
    }

    /// Validates the `[llm]` section.
    ///
    /// Disabled (the default) needs nothing. Enabled requires a model name
    /// and nonzero budgets; credential presence is checked at construction
    /// time (no env is read here, so validation stays side-effect free).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when an enabled section has empty or zero
    /// fields.
    pub fn llm_config(&self) -> Result<()> {
        let llm = &self.llm;
        if !llm.enabled {
            return Ok(());
        }
        if llm.model.trim().is_empty() {
            return Err(Error::Config {
                detail: "llm.enabled = true requires llm.model".to_owned(),
            });
        }
        if llm.max_tokens == 0 {
            return Err(Error::Config {
                detail: "llm.max_tokens must be greater than zero".to_owned(),
            });
        }
        if llm.timeout_secs == 0 {
            return Err(Error::Config {
                detail: "llm.timeout_secs must be greater than zero".to_owned(),
            });
        }
        if !(llm.temperature.is_finite() && llm.temperature >= 0.0) {
            return Err(Error::Config {
                detail: "llm.temperature must be a finite value >= 0.0".to_owned(),
            });
        }
        Ok(())
    }

    /// Validates the `[decision]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for an unknown router name.
    pub fn decision_config(&self) -> Result<()> {
        match self.decision.router.as_str() {
            "rule-based" | "linear" => Ok(()),
            other => Err(Error::Config {
                detail: format!(
                    "decision.router must be \"rule-based\" or \"linear\", got {other:?}"
                ),
            }),
        }
    }

    /// Validates the `[query]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when a query budget is zero.
    pub fn query_config(&self) -> Result<()> {
        let query = &self.query;
        for (name, value) in [
            ("max_evidence", query.max_evidence),
            ("max_stages", query.max_stages),
        ] {
            if value == 0 {
                return Err(Error::Config {
                    detail: format!("query.{name} must be greater than zero"),
                });
            }
        }
        if query.max_tokens == 0 {
            return Err(Error::Config {
                detail: "query.max_tokens must be greater than zero".to_owned(),
            });
        }
        Ok(())
    }

    /// Validates the `[context]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for empty dimension keys or values.
    pub fn context_config(&self) -> Result<()> {
        for (key, value) in &self.context.defaults {
            if key.trim().is_empty() || value.trim().is_empty() {
                return Err(Error::Config {
                    detail: "context.defaults keys and values must be non-empty".to_owned(),
                });
            }
        }
        Ok(())
    }

    /// Validates the `[index]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for a degenerate tree fanout.
    pub fn index_config(&self) -> Result<()> {
        if self.index.tree_fanout < 2 {
            return Err(Error::Config {
                detail: "index.tree_fanout must be at least 2".to_owned(),
            });
        }
        Ok(())
    }

    /// Validates the `[retrieval]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for an unknown default operator or a zero
    /// evidence or seed limit.
    pub fn retrieval_config(&self) -> Result<()> {
        if crate::operators::OperatorKind::parse(&self.retrieval.default_operator).is_none() {
            return Err(Error::Config {
                detail: format!(
                    "retrieval.default_operator must name a known operator, got {:?}",
                    self.retrieval.default_operator
                ),
            });
        }
        for (name, value) in [
            ("max_evidence", self.retrieval.max_evidence),
            ("seed_limit", self.retrieval.seed_limit),
        ] {
            if value == 0 {
                return Err(Error::Config {
                    detail: format!("retrieval.{name} must be greater than zero"),
                });
            }
        }
        Ok(())
    }

    /// Validates the `[system]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for an empty default system name. Whether
    /// the named system is registered is checked at startup, not here.
    pub fn system_config(&self) -> Result<()> {
        if self
            .system
            .default_system
            .as_deref()
            .is_some_and(|name| name.trim().is_empty())
        {
            return Err(Error::Config {
                detail: "system.default_system must be non-empty when set".to_owned(),
            });
        }
        Ok(())
    }

    /// Applies `ONTO_*` environment overrides in place.
    pub fn apply_env(&mut self) {
        if let Ok(path) = std::env::var("ONTO_STORAGE_PATH") {
            if !path.trim().is_empty() {
                self.storage.backend = StorageBackend::Persistent;
                self.storage.path = Some(PathBuf::from(path));
            }
        }
        if let Ok(filter) = std::env::var("ONTO_LOG") {
            if !filter.trim().is_empty() {
                self.logging.filter = filter;
            }
        }
    }

    /// Builds the namespace registry from the built-ins plus configured prefixes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] when a configured prefix or namespace is
    /// invalid.
    pub fn namespace_registry(&self) -> Result<NamespaceRegistry> {
        let mut registry = NamespaceRegistry::with_builtins();
        for (prefix, namespace) in &self.namespaces {
            registry.insert(prefix.clone(), namespace.clone())?;
        }
        Ok(registry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_full_document() {
        let config = Config::from_toml_str(
            r#"
[storage]
backend = "persistent"
path = "./data/ontology"
max_open_files = 512

[logging]
filter = "debug"
json = true

[namespaces]
acme = "https://acme.example/"

[limits]
max_blocking_tasks = 2
max_page_size = 50
"#,
        )
        .unwrap();

        assert_eq!(config.storage.backend, StorageBackend::Persistent);
        assert_eq!(
            config.storage.database_path().unwrap(),
            Some(Path::new("./data/ontology"))
        );
        assert_eq!(config.storage.max_open_files, Some(512));
        assert!(config.logging.json);
        assert_eq!(config.limits.max_page_size, 50);
        assert!(config.namespace_registry().unwrap().get("acme").is_some());
    }

    #[test]
    fn empty_document_uses_defaults() {
        let config = Config::from_toml_str("").unwrap();
        assert_eq!(config, Config::default());
        assert_eq!(config.storage.backend, StorageBackend::Memory);
        assert_eq!(config.logging.filter, "info");
    }

    #[test]
    fn missing_file_yields_defaults() {
        let config = Config::load(Some(Path::new("does-not-exist.toml"))).unwrap();
        assert_eq!(config.storage.backend, StorageBackend::Memory);
    }

    #[test]
    fn persistent_storage_requires_a_path() {
        let config = Config::from_toml_str("[storage]\nbackend = \"persistent\"\n").unwrap();
        assert!(matches!(
            config.storage.database_path(),
            Err(Error::Config { .. })
        ));
    }

    #[test]
    fn extraction_requires_an_installed_shim_when_enabled() {
        let config = Config::from_toml_str(
            "[extraction]\nenabled = true\nshim_path = \"/definitely/not/a/shim\"\n",
        )
        .unwrap();
        assert!(matches!(config.validate(), Err(Error::Config { .. })));
        assert!(Config::default().validate().is_ok());

        let config = Config::from_toml_str("[extraction]\ntimeout_seconds = 0\n").unwrap();
        assert!(
            config.validate().is_ok(),
            "disabled extraction is not validated"
        );
    }

    #[test]
    fn validate_rejects_zero_limits_and_bad_prefixes() {
        let config = Config::from_toml_str("[limits]\nmax_page_size = 0\n").unwrap();
        assert!(matches!(config.validate(), Err(Error::Config { .. })));

        let config =
            Config::from_toml_str("[namespaces]\n\"bad!prefix\" = \"https://example.org/\"\n")
                .unwrap();
        assert!(config.validate().is_err());
        assert!(Config::default().validate().is_ok());
    }
}
