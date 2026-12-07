//! Shared foundation for the ontology management system.
//!
//! This crate holds everything the other crates need without pulling in the
//! storage engine: identifiers, the application-level RDF data model, the
//! namespace registry, graph naming conventions, configuration, errors, and
//! the capability traits (`RdfStore`, `RdfTransaction`, `OntologyService`)
//! that every interface and implementation is written against.
//!
//! Oxigraph types never appear here. The storage adapter in `ontology-rdf`
//! translates between this model and OxRDF, so the domain stays independent of
//! the RDF engine.
//!
//! Serialization convention: all JSON uses snake_case field names and tagged
//! enums (`{"term": "iri", "value": "..."}`) so interfaces can share payloads.

pub mod command;
pub mod config;
pub mod context;
pub mod dataset;
pub mod decision;
pub mod docs;
pub mod document;
pub mod error;
pub mod evidence;
pub mod external;
pub mod format;
pub mod graph;
pub mod id;
pub mod index;
pub mod job;
pub mod llm;
pub mod model;
pub mod namespace;
pub mod ontology_build;
pub mod operators;
pub mod org;
pub mod owl;
pub mod page;
pub mod pipeline;
pub mod project;
pub mod query;
pub mod rdf;
pub mod reasoning;
pub mod registry;
pub mod registry_graph;
pub mod retrieval;
pub mod run;
pub mod secret;
pub mod semantic;
pub mod skos;
pub mod source;
pub mod system;
pub mod taxonomy_build;
pub mod tracing;
pub mod transform;
pub mod vocab;

pub use command::{
    CollectionResult, Command, CommandResult, ContextCommand, ContextResult, ExternalCommand,
    FusionRequest, IndexCommand, JobCommand, KnowledgeCommand, OntologyCommand, OperationReport,
    ProjectCommand, RdfCommand, RegistryCommand, RenderRequest, ResourceResult, RetrievalCommand,
    RetrievalRequest, SemanticCommand, SourceCommand, TaxonomyCommand,
};
pub use config::{
    Config, ContextConfig, DecisionConfig, ExtractionConfig, GraphsConfig, GraphsSync, IndexConfig,
    KnowledgeConfig, LimitsConfig, LlmConfig, LoggingConfig, ProjectConfig, QueryConfig,
    RegistryConfig, RetrievalConfig, StorageBackend, StorageConfig, SystemConfig, UpdatePolicy,
};
pub use context::{
    ContextFrame, ContextOp, DataPoint, DataPointId, DataValue, Environment, FrameLifetime,
    MergeOp, Permission, ProvenanceRef, ReadScope, ResolvedContext, SelectionRef, WriteScope,
};
pub use dataset::Dataset;
pub use decision::{
    graph_features_from_evidence, is_valid, select_valid, select_valid_for, AnswerType, Decision,
    DecisionContext, DecisionOutcome, DecisionRecord, GraphFeatures, IndexFeatures, LinearRouter,
    OntologyFeatures, QuestionFeatures, ResourceBudget, RetrievalDecision, Router, RuleBasedRouter,
};
pub use docs::{
    document_id_for, ByteRange, ChunkRecord, Document, Representation, RepresentationKind, Segment,
    SegmentKind,
};
pub use document::CacheIdentity;
pub use document::{
    AssetRef, Author, Block, BlockKind, Caption, Citation, DocumentExtractor, DocumentMetadata,
    ExtractionContext, ExtractionMode, ExtractionOutput, ExtractionProvenance, ExtractionRequest,
    ExtractionWarning, Formula, FormulaType, Geometry, Line, ListBlock, Page, Reference,
    ResolvedWork, Section, Span, StructuredDocument, Table, TableCell, TableRow, TextFormat,
    TextOutput,
};
pub use error::{Error, Result};
/// Stable evidence citation (re-exported under an unambiguous name; the
/// document extractor's `Citation` keeps the short root name).
pub use evidence::Citation as EvidenceCitation;
pub use evidence::{
    Candidate, CandidateKind, ChunkView, CommunityView, CompareOp, DocumentView, EdgeView,
    Evidence, EvidenceContent, EvidenceRelation, EvidenceSet, FactView, LogicalForm, Metadata,
    NodeView, Provenance, QueryConstraints, QueryIntent, QueryRequest, RdfTriple, RelationKind,
    Score, ScoreKind, ScoredSignal, TokenCount, TokenUsage, TreeNodeView, TriplePatternRef,
};
pub use external::{
    ClassMapping, ExternalOntology, ExternalOntologyRegistry, ImportReport, ImportRequest,
    MappingIssue, MappingKind, MappingQuery, MappingReport, PropertyMapping,
};
pub use format::RdfFormat;
pub use graph::GraphKind;
pub use id::{Id, OperationId};
pub use index::{
    items_fingerprint, CommunityProjection, GraphEdge, GraphProjection, IndexDescriptor, IndexItem,
    IndexSnapshot, IndexStatus, LexicalHit, LexicalProjection, ProjectionCatalog, ProjectionKind,
    TreeProjection, VectorProjection,
};
pub use job::{JobRequest, JobState, JobStatus};
pub use llm::{
    AbortSignal, AgentConfig, AgentResponse, AgentStream, BackendChunk, BackendError,
    BackendFactory, BackendMessage, BackendRequest, BackendResponse, BackendUsage, LLMBackend,
    LlmConnection, LlmOrigin, LlmTool, MockLLMBackend, ToolCall,
};
pub use model::{
    GraphName, Instance, InstancePatch, InstanceQuery, InstanceSummary, Literal, NewInstance, Quad,
    QuadPattern, QueryResult, Relationship, RelationshipDirection, Resolution, Statement,
    StatementId, StatementInput, StatementKind, Term,
};
pub use namespace::NamespaceRegistry;
pub use ontology_build::{
    check_ontology_ir, into_owl, ClassDefinition, ClassExpression, CompetencyQuestion,
    MappingRelation, MappingStatus, OntologyAxiom, OntologyIr, OntologyMapping, OntologyProposal,
    PropertyDefinition, ProposalStatus,
};
pub use operators::{
    fuse, BoundedTraversal, CostClass, FusionBranch, FusionConfig, FusionMethod, IoKind,
    OperatorCost, OperatorDescriptor, OperatorIo, OperatorKind, OperatorRegistry, PcstConfig,
    PersonalizedPageRank, PprConfig, PrizeCollectingSteinerTree, WeightedRetriever,
};
pub use org::{
    Application as OrgApplication, ContextualAssociation, ProjectRef as OrgProject,
    Workspace as OrgWorkspace,
};
pub use owl::{
    ClassHierarchy, ClassQuery, GraphScope, Ontology, OntologyManager, OntologyVersion, OwlClass,
    OwlProperty, PropertyCharacteristic, PropertyKind, PropertyQuery, Restriction, Severity,
    ValidationIssue, ValidationReport,
};
pub use page::{page_items, paginate, Pagination, DEFAULT_PAGE_LIMIT};
pub use pipeline::{PipelineDefinition, PipelineStep, StepOp, StepOutput};
pub use project::{
    AssetSummary, Deliverable, DeliverableStatus, DependencyEdge, Goal, NewProject, Project,
    ProjectOverview, ProjectResult, ProjectSnapshot, ProjectStatus, ReleaseSummary, Requirement,
    SemanticAssetCatalog, TaskEvent, TimelineEntry, WorkItem, WorkKind, WorkStatus,
};
pub use query::{
    Abstention, AbstentionReason, AnswerPolicy, ExplainedStage, QueryExplanation, QueryPlan,
    QueryStage, StageKind, VerificationReport, VerificationVerdict, VerifiedAnswer,
};
pub use rdf::{OntologyService, RdfStore, RdfTransaction};
pub use reasoning::{
    is_domain_predicate, is_equivalent_class_predicate, is_equivalent_property_predicate,
    is_inverse_of_predicate, is_range_predicate, is_same_as_predicate, is_subclass_predicate,
    is_subproperty_predicate, is_type_predicate, Binding, CompositeReasoner, DatalogReasoner,
    DatalogRule, DomainRangeReasoner, EntailmentProfile, LlmReasoner, LogicalFormReasoner,
    OwlProfile, OwlReasoner, ProvenanceReasoner, SubclassReasoner, SubpropertyReasoner,
    TemporalReasoner, OWL_EQUIVALENT_CLASS, OWL_EQUIVALENT_PROPERTY, OWL_INVERSE_OF, OWL_SAME_AS,
    OWL_SYMMETRIC_PROPERTY, OWL_TRANSITIVE_PROPERTY, RDFS_DOMAIN, RDFS_RANGE, RDFS_SUBCLASS_OF,
    RDFS_SUBPROPERTY_OF, RDF_TYPE,
};
pub use registry::{
    ArtifactRef, Asset, Catalog, DiffReport, Distribution, ImportDependency, IngestRequest,
    Profile, RegistryResult, Release, ReleaseCandidate, ReleaseStatistics, SearchHit, SearchKind,
    SearchResult, TermSummary,
};
pub use registry_graph::{
    analysis_graph, catalog_graph, is_dynamic_main_graph, is_project_graph,
    is_protected_registry_graph, is_registry_graph, project_core_graph, project_deliverables_graph,
    project_events_graph, project_goals_graph, project_governance_graph, project_plans_graph,
    project_requirements_graph, project_resources_graph, project_work_graph, release_graph,
    staging_graph, validation_graph,
};
pub use retrieval::{
    evidence_from_object, AlgorithmConfig, ContextRenderer, CountingTokenizer, GenerationContext,
    GenerationOutput, GenerationStream, Generator, GraphAlgorithm, GraphView, IdentityOrganizer,
    InMemoryKnowledgeStore, KnowledgeObject, KnowledgeStore, NeighborhoodExpansion, Organizer,
    Ranker, RdfGraphView, RdfKnowledgeStore, RdfStoreExt, RdfTripleRow, Reasoner, ReasoningContext,
    ReasoningOutput, RenderContext, RenderFormat, RenderedContext, RetrievalContext, Retriever,
    ScoreRanker, StoreQuery, TemplateGenerator, Tokenizer, TriplePattern, TripleRenderer,
};
pub use run::{
    Artifact, ArtifactKind, Checkpoint, RunKind, RunRecord, RunStatus, RunStore, StepStatus,
};
pub use secret::SecretRef;
pub use semantic::{
    ApplyPolicy, AttributeMatch, Classification, ClassificationBatch, ClassificationOptions,
    ClassificationRule, ClassificationStrategy, Classifier, Embedding, EmbeddingProvider,
    EmbeddingRecord, Explanation, InferenceEngine, InferenceMethod, InferenceOptions,
    InferencePreview, InferenceReport, InferredClass, InferredProperty, InferredStatement,
    Rejection, ReviewStatus, RuleOperator, SimilarityMetric, VectorFilter, VectorIndex,
    VectorMatch, VectorRecord,
};
pub use skos::{
    Concept, ConceptCollection, ConceptMatch, ConceptRelation, ConceptScheme, ConceptTree,
    LabelKind, LocalizedText, SchemeVersion, SkosRelation, TaxonomyIssue, TaxonomyManager,
    TaxonomyQuery, TaxonomyReport,
};
pub use source::{Ingestion, IngestionStatus, Item, Source, SourceKind, SyncPolicy};
pub use system::{
    ContextRequirement, ModelRef, ResolvedModel, System, SystemBinding, SystemRegistry,
    KNOWN_CONTEXTS,
};
pub use taxonomy_build::{TaxonomyEdge, TaxonomyProposal};
pub use transform::{
    check_extraction, ExtractedClaim, ExtractedEntity, ExtractedRelation, Extraction,
    ExtractionStatus, TransformKind, Transformation,
};
pub use vocab::{
    normalize_label, resolve_label, Label, TermCategory, TermDefinition, TermLabelKind,
    TermRelation, TermResolution, VocabularyMerger,
};
