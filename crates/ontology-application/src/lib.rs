//! Application services: instance management, statement CRUD, provenance, and
//! the shared execution boundary used by HTTP, CLI, and MCP.
//!
//! The crate depends only on `ontology-core` and therefore never on a transport
//! or on Oxigraph itself.

pub mod context_service;
pub mod decision_service;
pub mod extraction_service;
pub mod index_service;
pub mod instance;
pub mod jobs;
pub mod knowledge_service;
pub mod llm_hook;
pub mod pipeline_service;
pub mod query_service;
pub mod reasoning_service;
pub mod resolution;
pub mod retrieval_service;
pub mod service;
pub mod source_service;
pub mod taxonomy_build_service;
pub mod vocabulary_service;

pub use context_service::ContextService;
pub use decision_service::{DecisionService, RouterKind};
pub use extraction_service::ExtractionService;
pub use index_service::IndexService;
pub use instance::InstanceService;
pub use jobs::{JobContext, JobManager};
pub use knowledge_service::KnowledgeService;
pub use llm_hook::AgentStreamLanguageModel;
pub use pipeline_service::PipelineService;
pub use query_service::QueryService;
pub use reasoning_service::ReasoningService;
pub use retrieval_service::RetrievalService;
pub use service::ApplicationService;
pub use source_service::SourceService;
pub use taxonomy_build_service::TaxonomyBuildService;
pub use vocabulary_service::VocabularyService;
