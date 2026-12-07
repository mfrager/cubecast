//! Shared command and result model.
//!
//! Interfaces translate their transport-specific input into these commands and
//! render the results back. Phase 1 introduced the RDF family, and Phase 2 adds
//! the OWL, SKOS taxonomy, and external ontology families. Semantic and job
//! families are added by their phases.

use serde::{Deserialize, Serialize};

use crate::context::{
    ContextFrame, ContextOp, DataPoint, Environment, FrameLifetime, ResolvedContext,
};
use crate::document::{ExtractionOutput, ExtractionRequest};
use crate::evidence::EvidenceSet;
use crate::external::{ClassMapping, ImportRequest, MappingQuery, MappingReport, PropertyMapping};
use crate::id::Id;
use crate::job::{JobRequest, JobStatus};
use crate::model::{
    GraphName, InstancePatch, InstanceQuery, NewInstance, QueryResult, StatementId, StatementInput,
    Term,
};
use crate::ontology_build::{MappingRelation, OntologyIr};
use crate::org::ContextualAssociation;
use crate::owl::{
    ClassQuery, GraphScope, Ontology, OwlClass, OwlProperty, PropertyQuery, ValidationReport,
};
use crate::project::{NewProject, ProjectResult, TaskEvent, WorkKind};
use crate::registry::{IngestRequest, RegistryResult};
use crate::semantic::{
    ApplyPolicy, Classification, ClassificationOptions, EmbeddingRecord, InferenceOptions,
    InferencePreview, InferenceReport, VectorFilter, VectorMatch,
};
use crate::skos::{
    Concept, ConceptCollection, ConceptScheme, SkosRelation, TaxonomyQuery, TaxonomyReport,
};
use crate::source::{SourceKind, SyncPolicy};

/// A command accepted by [`crate::rdf::OntologyService`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "family", content = "command", rename_all = "camelCase")]
pub enum Command {
    /// RDF dataset, instance, and statement operations.
    Rdf(RdfCommand),
    /// OWL schema and ontology operations.
    Ontology(OntologyCommand),
    /// SKOS scheme, concept, and taxonomy operations.
    Taxonomy(TaxonomyCommand),
    /// External ontology import and mapping operations.
    External(ExternalCommand),
    /// Classification, embedding, inference, and enrichment operations.
    Semantic(SemanticCommand),
    /// Background job submission and monitoring.
    Job(JobCommand),
    /// Document extraction through MinerU.
    Document(DocumentCommand),
    /// Semantic registry operations.
    Registry(RegistryCommand),
    /// Project-management operations.
    Project(ProjectCommand),
    /// Source registry, sync, ingestion records, and derived artifacts.
    Source(SourceCommand),
    /// Contextual execution: environment, stack, resolution, org associations.
    Context(ContextCommand),
    /// Knowledge maintenance: ontology proposals, alignment, resolution.
    Knowledge(KnowledgeCommand),
    /// Index projections: rebuild, inspect, invalidate.
    Index(IndexCommand),
    /// Retrieval operators: catalogue inspection, execution, fusion.
    Retrieval(RetrievalCommand),
    /// Query runs: plan the stage DAG, execute it, verify the answer.
    Query(QueryCommand),
    /// Pipelines: typed step DAGs with checkpoints, resume, and artifacts.
    Pipeline(PipelineCommand),
}

/// Document extraction operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum DocumentCommand {
    /// Extracts one document.
    Extract(ExtractionRequest),
    /// Loads the latest stored extraction for a document id.
    Get {
        /// `urn:sha256:<hex>` document identifier.
        id: String,
    },
}

fn default_registry_page() -> usize {
    crate::registry::DEFAULT_PAGE_SIZE
}

/// Semantic registry operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RegistryCommand {
    /// Creates a catalog.
    CreateCatalog {
        /// Catalog title.
        title: String,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Retrieves a catalog.
    GetCatalog {
        /// Catalog IRI.
        id: Id,
    },
    /// Lists catalogs.
    ListCatalogs,
    /// Registers an asset family.
    RegisterAsset {
        /// Owning catalog; defaults to the default catalog.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog: Option<Id>,
        /// Ontology or vocabulary IRI.
        asset_iri: Id,
        /// Optional title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Declared namespace.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
    },
    /// Retrieves an asset by key or IRI.
    GetAsset {
        /// Asset key or family IRI.
        key: String,
    },
    /// Lists assets.
    ListAssets {
        /// Restrict to a catalog.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog: Option<Id>,
    },
    /// Ingests a source into a candidate.
    Ingest(IngestRequest),
    /// Retrieves a candidate.
    GetCandidate {
        /// Candidate IRI.
        id: Id,
    },
    /// Lists candidates.
    ListCandidates {
        /// Restrict to an asset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset: Option<Id>,
    },
    /// Recomputes analysis for a candidate.
    Analyze {
        /// Candidate IRI.
        candidate: Id,
    },
    /// Runs structural validation.
    Validate {
        /// Candidate IRI.
        candidate: Id,
        /// Profile to validate against.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<Id>,
    },
    /// Publishes a candidate.
    Publish {
        /// Candidate IRI.
        candidate: Id,
        /// Release channel; defaults to `stable`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
    },
    /// Lists releases.
    ListReleases {
        /// Restrict to an asset key or family IRI.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset: Option<String>,
    },
    /// Retrieves a release by key or IRI.
    GetRelease {
        /// Release key or version IRI.
        key: String,
    },
    /// Searches release terms.
    ReleaseTerms {
        /// Release key or version IRI.
        release: String,
        /// Optional text filter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        /// Maximum results.
        #[serde(default = "default_registry_page")]
        limit: usize,
        /// Results to skip.
        #[serde(default)]
        offset: usize,
    },
    /// Retrieves one term by key.
    GetTerm {
        /// Release key or version IRI.
        release: String,
        /// Term key or term IRI.
        term: String,
    },
    /// Lists release imports.
    ReleaseImports {
        /// Release key or version IRI.
        release: String,
    },
    /// Returns release statistics.
    ReleaseStatistics {
        /// Release key or version IRI.
        release: String,
    },
    /// Compares two releases.
    Diff {
        /// Left release key or IRI.
        left: String,
        /// Right release key or IRI.
        right: String,
    },
    /// Searches catalogs, terms, namespaces, and dependencies.
    Search {
        /// Search text.
        query: String,
        /// Result category.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        /// Maximum results.
        #[serde(default = "default_registry_page")]
        limit: usize,
        /// Results to skip.
        #[serde(default)]
        offset: usize,
    },
    /// Archives a release and optionally points the family at a successor.
    ArchiveRelease {
        /// Release key or version IRI.
        key: String,
        /// Successor release key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        successor: Option<String>,
    },
    /// Lists validation reports for a release.
    ListReports {
        /// Release key or version IRI.
        release: String,
    },
    /// Creates a profile.
    CreateProfile {
        /// Profile IRI.
        id: Id,
        /// Title.
        title: String,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Lists profiles.
    ListProfiles,
}

/// Project-management operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum ProjectCommand {
    /// Creates a project.
    Create(NewProject),
    /// Retrieves a project.
    Get {
        /// Project IRI.
        project: Id,
    },
    /// Lists projects.
    List,
    /// Updates project metadata.
    Update {
        /// Project IRI.
        project: Id,
        /// Optional replacement title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// Optional replacement description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Optional owner.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
    },
    /// Adds a goal.
    AddGoal {
        /// Project IRI.
        project: Id,
        /// Goal title.
        title: String,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Lists goals.
    ListGoals {
        /// Project IRI.
        project: Id,
    },
    /// Adds a requirement.
    AddRequirement {
        /// Project IRI.
        project: Id,
        /// Requirement title.
        title: String,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Requirement kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
    /// Lists requirements.
    ListRequirements {
        /// Project IRI.
        project: Id,
    },
    /// Adds a work package, task, or milestone.
    AddWork {
        /// Project IRI.
        project: Id,
        /// Optional parent work item.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<Id>,
        /// Work kind.
        kind: WorkKind,
        /// Title.
        title: String,
        /// Optional description.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Optional assignee.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee: Option<String>,
        /// Optional due date.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due: Option<chrono::DateTime<chrono::Utc>>,
    },
    /// Lists work items.
    ListWork {
        /// Project IRI.
        project: Id,
    },
    /// Transitions a work item.
    Transition {
        /// Work item IRI.
        work: Id,
        /// Requested transition.
        event: TaskEvent,
    },
    /// Assigns a work item.
    Assign {
        /// Work item IRI.
        work: Id,
        /// Assignee.
        assignee: String,
    },
    /// Adds a deliverable.
    AddDeliverable {
        /// Project IRI.
        project: Id,
        /// Title.
        title: String,
        /// Deliverable kinds.
        #[serde(default)]
        kinds: Vec<String>,
        /// Target asset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset: Option<Id>,
        /// Target release.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release: Option<Id>,
        /// Acceptance criteria.
        #[serde(default)]
        acceptance_criteria: Vec<String>,
    },
    /// Lists deliverables.
    ListDeliverables {
        /// Project IRI.
        project: Id,
    },
    /// Links a deliverable to a published release.
    LinkDeliverable {
        /// Deliverable IRI.
        deliverable: Id,
        /// Release IRI or key.
        release: String,
    },
    /// Accepts a deliverable against registry evidence.
    Accept {
        /// Deliverable IRI.
        deliverable: Id,
        /// Additional evidence label or IRI.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence: Option<String>,
        /// Additional acceptance criterion satisfied by the caller.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        criterion: Option<String>,
    },
    /// Records a project snapshot.
    Snapshot {
        /// Project IRI.
        project: Id,
    },
    /// Returns a project overview.
    Overview {
        /// Project IRI.
        project: Id,
    },
    /// Returns a due-date timeline.
    Timeline {
        /// Project IRI.
        project: Id,
    },
    /// Returns work dependency edges.
    Dependencies {
        /// Project IRI.
        project: Id,
    },
}

/// RDF operations available in Phase 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RdfCommand {
    /// Creates a new instance.
    CreateInstance(NewInstance),
    /// Retrieves one instance.
    GetInstance {
        /// Instance IRI.
        id: Id,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
    /// Lists instances.
    ListInstances(InstanceQuery),
    /// Applies a partial update.
    UpdateInstance {
        /// Instance IRI.
        id: Id,
        /// Changes to apply.
        patch: InstancePatch,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
        /// Optional provenance source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// Deletes an instance and all of its statements.
    DeleteInstance {
        /// Instance IRI.
        id: Id,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
    /// Lists an instance's statements.
    ListStatements {
        /// Instance IRI.
        id: Id,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
    /// Adds statements to an instance in one batch.
    AddStatements {
        /// Instance IRI.
        id: Id,
        /// Statements to add.
        statements: Vec<StatementInput>,
        /// Target graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
        /// Optional provenance source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// Deletes statements from an instance in one batch.
    DeleteStatements {
        /// Instance IRI.
        id: Id,
        /// Statement identifiers.
        statement_ids: Vec<StatementId>,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
    /// Lists incoming and outgoing relationships.
    GetRelationships {
        /// Resource IRI.
        id: Id,
    },
    /// Evaluates a SPARQL query.
    Query {
        /// SPARQL query text.
        sparql: String,
    },
    /// Evaluates a SPARQL update.
    Update {
        /// SPARQL update text.
        sparql: String,
    },
    /// Lists named graphs.
    ListGraphs,
    /// Parses RDF into the store from an inline document.
    Import {
        /// RDF syntax name.
        format: String,
        /// Document text.
        data: String,
        /// Optional target graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
    /// Serializes the dataset or one graph.
    Export {
        /// RDF syntax name.
        format: String,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
    /// Removes every quad in a graph.
    ClearGraph {
        /// Graph to clear.
        graph: GraphName,
    },
}

/// OWL schema operations available in Phase 2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum OntologyCommand {
    /// Creates a class.
    CreateClass(OwlClass),
    /// Retrieves a class.
    GetClass {
        /// Class IRI.
        id: Id,
    },
    /// Lists classes.
    ListClasses(ClassQuery),
    /// Replaces a class definition.
    UpdateClass(OwlClass),
    /// Deletes a class definition.
    DeleteClass {
        /// Class IRI.
        id: Id,
    },
    /// Creates a property.
    CreateProperty(OwlProperty),
    /// Retrieves a property.
    GetProperty {
        /// Property IRI.
        id: Id,
    },
    /// Lists properties.
    ListProperties(PropertyQuery),
    /// Replaces a property definition.
    UpdateProperty(OwlProperty),
    /// Deletes a property definition.
    DeleteProperty {
        /// Property IRI.
        id: Id,
    },
    /// Returns the subclass hierarchy around a class.
    ClassHierarchy {
        /// Class IRI.
        id: Id,
    },
    /// Validates a schema scope.
    Validate {
        /// Scope to validate.
        scope: GraphScope,
    },
    /// Registers an ontology.
    CreateOntology(Ontology),
    /// Retrieves an ontology.
    GetOntology {
        /// Ontology IRI.
        id: Id,
    },
    /// Deletes an ontology and its recorded versions.
    DeleteOntology {
        /// Ontology IRI.
        id: Id,
    },
    /// Lists registered ontologies.
    ListOntologies,
    /// Replaces an ontology definition and records a version.
    UpdateOntology(Ontology),
    /// Lists recorded versions of an ontology.
    OntologyVersions {
        /// Ontology IRI.
        id: Id,
    },
    /// Lists properties applicable to a class.
    ApplicableProperties {
        /// Class IRI.
        class: Id,
    },
    /// Lists classes whose restrictions reference the given properties.
    ApplicableClasses {
        /// Property IRIs.
        properties: Vec<Id>,
    },
}

/// SKOS taxonomy operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum TaxonomyCommand {
    /// Creates a scheme and records its initial version.
    CreateScheme(ConceptScheme),
    /// Retrieves a scheme.
    GetScheme {
        /// Scheme IRI.
        id: Id,
    },
    /// Lists schemes.
    ListSchemes,
    /// Replaces a scheme definition and records a version.
    UpdateScheme(ConceptScheme),
    /// Deletes a scheme definition.
    DeleteScheme {
        /// Scheme IRI.
        id: Id,
    },
    /// Lists recorded versions of a scheme.
    SchemeVersions {
        /// Scheme IRI.
        id: Id,
    },
    /// Creates a concept.
    CreateConcept(Concept),
    /// Retrieves a concept.
    GetConcept {
        /// Concept IRI.
        id: Id,
    },
    /// Lists concepts.
    ListConcepts(TaxonomyQuery),
    /// Replaces a concept definition.
    UpdateConcept(Concept),
    /// Deletes a concept.
    DeleteConcept {
        /// Concept IRI.
        id: Id,
    },
    /// Searches labels and notations.
    SearchConcepts {
        /// Search text.
        query: String,
        /// Restrict to a scheme.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheme: Option<Id>,
    },
    /// Adds a relation.
    AddRelation {
        /// Source concept.
        source: Id,
        /// Relation kind.
        relation: SkosRelation,
        /// Target concept.
        target: Id,
    },
    /// Removes a relation.
    RemoveRelation {
        /// Source concept.
        source: Id,
        /// Relation kind.
        relation: SkosRelation,
        /// Target concept.
        target: Id,
    },
    /// Lists relations involving a concept.
    ListRelations {
        /// Concept IRI.
        id: Id,
    },
    /// Returns transitive narrower concepts.
    Descendants {
        /// Concept IRI.
        id: Id,
    },
    /// Returns transitive broader concepts.
    Ancestors {
        /// Concept IRI.
        id: Id,
    },
    /// Builds a scheme tree.
    ConceptTree {
        /// Scheme IRI.
        scheme: Id,
    },
    /// Moves a concept under a new parent and/or scheme.
    MoveConcept {
        /// Concept IRI.
        id: Id,
        /// New parent, when changing it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        broader: Option<Id>,
        /// New scheme, when changing it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheme: Option<Id>,
    },
    /// Merges one scheme into another.
    MergeSchemes {
        /// Scheme to merge from.
        source: Id,
        /// Scheme to merge into.
        target: Id,
    },
    /// Validates a scheme or the whole taxonomy store.
    ValidateTaxonomy {
        /// Scheme to validate.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheme: Option<Id>,
    },
    /// Creates a concept collection.
    CreateCollection(ConceptCollection),
    /// Retrieves a collection.
    GetCollection {
        /// Collection IRI.
        id: Id,
    },
    /// Lists collections.
    ListCollections {
        /// Restrict to a scheme.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheme: Option<Id>,
    },
    /// Deletes a collection.
    DeleteCollection {
        /// Collection IRI.
        id: Id,
    },
}

/// External ontology registry and mapping operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum ExternalCommand {
    /// Imports an ontology document.
    Import(ImportRequest),
    /// Retrieves a registry entry.
    Get {
        /// Ontology IRI.
        id: Id,
    },
    /// Lists registry entries.
    List,
    /// Re-imports an ontology from its recorded source.
    Sync {
        /// Ontology IRI.
        id: Id,
    },
    /// Removes an ontology and its statements.
    Delete {
        /// Ontology IRI.
        id: Id,
    },
    /// Records a class mapping.
    MapClass(ClassMapping),
    /// Records a property mapping.
    MapProperty(PropertyMapping),
    /// Lists class mappings.
    ListClassMappings(MappingQuery),
    /// Lists property mappings.
    ListPropertyMappings(MappingQuery),
    /// Validates the mapping registry.
    ValidateMappings,
}

/// Semantic engine operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum SemanticCommand {
    /// Classifies one instance.
    Classify {
        /// Instance IRI.
        instance: Id,
        /// Classification options.
        options: ClassificationOptions,
    },
    /// Classifies several instances.
    ClassifyBatch {
        /// Instance IRIs.
        instances: Vec<Id>,
        /// Classification options.
        options: ClassificationOptions,
    },
    /// Lists stored classifications for an instance.
    ListClassifications {
        /// Instance IRI.
        instance: Id,
    },
    /// Records a manual classification override.
    OverrideClassification {
        /// Instance IRI.
        instance: Id,
        /// Concept IRI.
        concept: Id,
        /// Confidence in `0.0..=1.0`.
        confidence: f64,
    },
    /// Approves or rejects a classification.
    ReviewClassification {
        /// Classification record IRI.
        classification: Id,
        /// Whether to approve it.
        approved: bool,
    },
    /// Recomputes and replaces automatic classifications.
    Reclassify {
        /// Instance IRI.
        instance: Id,
        /// Classification options.
        options: ClassificationOptions,
    },
    /// Generates attribute and aggregate embeddings.
    GenerateEmbeddings {
        /// Instance IRI.
        instance: Id,
        /// Attributes to embed; empty means all literals.
        #[serde(default)]
        attributes: Vec<Id>,
    },
    /// Searches for instances similar to one instance.
    SearchSimilar {
        /// Instance IRI.
        instance: Id,
        /// Maximum results.
        limit: usize,
        /// Optional metadata filter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<VectorFilter>,
    },
    /// Lists stored embedding metadata for an instance.
    ListEmbeddings {
        /// Instance IRI.
        instance: Id,
    },
    /// Deletes stored embeddings for an instance.
    DeleteEmbeddings {
        /// Instance IRI.
        instance: Id,
    },
    /// Previews inferred classes and properties.
    PreviewInference {
        /// Instance IRI.
        instance: Id,
        /// Inference options.
        options: InferenceOptions,
    },
    /// Applies inferred statements under a policy.
    ApplyInference {
        /// Instance IRI.
        instance: Id,
        /// Inference options.
        options: InferenceOptions,
        /// Application policy.
        policy: ApplyPolicy,
    },
    /// Explains inferred classes and properties.
    ExplainInference {
        /// Instance IRI.
        instance: Id,
        /// Inference options.
        options: InferenceOptions,
    },
}

/// Contextual execution operations (Phase 1: design §§3-4).
///
/// Environment and stack are per-consumer mutable state; `Use` changes the
/// corresponding environment data point only and never establishes
/// ownership or hierarchy between workspace/application/project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum ContextCommand {
    /// Shows the whole environment.
    EnvShow,
    /// Gets one environment dimension.
    EnvGet {
        /// Dimension key.
        key: String,
    },
    /// Sets one environment dimension (literal value; never creates resources).
    EnvSet {
        /// Dimension key.
        key: String,
        /// Literal value.
        value: String,
    },
    /// Removes one environment dimension.
    EnvUnset {
        /// Dimension key.
        key: String,
    },
    /// Shows the call stack (shallowest first).
    StackShow,
    /// Pushes a frame.
    StackPush {
        /// Frame name.
        name: String,
        /// Points contributed by the frame.
        #[serde(default)]
        data_points: Vec<DataPoint>,
        /// Frame lifetime; defaults to ephemeral.
        #[serde(default)]
        lifetime: Option<FrameLifetime>,
    },
    /// Pops the top frame.
    StackPop,
    /// Inspects one frame by index (0 = shallowest).
    StackInspect {
        /// Frame index.
        index: usize,
    },
    /// Resolves effective scope with per-dimension precedence.
    Resolve {
        /// Explicit action-layer ops (highest precedence).
        #[serde(default)]
        ops: Vec<ContextOp>,
        /// System defaults (lowest precedence).
        #[serde(default)]
        defaults: Vec<DataPoint>,
    },
    /// Creates a workspace reference.
    WorkspaceCreate {
        /// Resource IRI.
        id: Id,
        /// Human title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Gets a workspace reference.
    WorkspaceGet {
        /// Resource IRI.
        id: Id,
    },
    /// Lists workspace references.
    WorkspaceList,
    /// Uses a workspace: sets the `workspace` environment data point.
    WorkspaceUse {
        /// Resource IRI.
        id: Id,
    },
    /// Creates an application reference.
    ApplicationCreate {
        /// Resource IRI.
        id: Id,
        /// Human title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Gets an application reference.
    ApplicationGet {
        /// Resource IRI.
        id: Id,
    },
    /// Lists application references.
    ApplicationList,
    /// Uses an application: sets the `application` environment data point.
    ApplicationUse {
        /// Resource IRI.
        id: Id,
    },
    /// Creates a project reference.
    ProjectCreate {
        /// Resource IRI.
        id: Id,
    },
    /// Gets a project reference.
    ProjectGet {
        /// Resource IRI.
        id: Id,
    },
    /// Lists project references.
    ProjectList,
    /// Uses a project: sets the `project` environment data point.
    ProjectUse {
        /// Resource IRI.
        id: Id,
    },
    /// Creates (and validates) a contextual association.
    AssociationCreate(ContextualAssociation),
    /// Validates a contextual association without storing it.
    AssociationValidate(ContextualAssociation),
}

/// Result of a [`ContextCommand`]: resolved scope and/or state snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextResult {
    /// Effective scope, when the command resolves (e.g. `resolve`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<ResolvedContext>,
    /// Environment snapshot, when relevant (`envShow`, `envSet`, `use`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Environment>,
    /// Stack snapshot, when relevant (`stackShow`, `stackPush`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<Vec<ContextFrame>>,
    /// Human-readable detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Source registry, sync, ingestion records, and derived artifacts (Phase 3:
/// design §§7-9). Sync and derivation create new records; nothing is
/// silently overwritten. Results reuse the shared `Resource` / `Collection` /
/// `Report` variants: no new result type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum SourceCommand {
    /// Registers a source.
    SourceCreate {
        /// Source IRI; generated when omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Id>,
        /// Origin category.
        kind: SourceKind,
        /// Locator (path, URL, connection label, …).
        locator: String,
        /// Opaque secret handle; never a raw credential.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credentials_ref: Option<String>,
        /// Sync policy; defaults to manual.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sync_policy: Option<SyncPolicy>,
        /// Datasets this source feeds.
        #[serde(default)]
        datasets: Vec<Id>,
    },
    /// Inspects a source.
    SourceGet {
        /// Source IRI.
        id: Id,
    },
    /// Lists sources.
    SourceList,
    /// Removes a source registration (collected records are retained).
    SourceDelete {
        /// Source IRI.
        id: Id,
    },
    /// Runs one sync attempt; creates a new ingestion record.
    SourceSync {
        /// Source IRI.
        id: Id,
    },
    /// Inspects an ingestion record.
    IngestionGet {
        /// Ingestion IRI.
        id: Id,
    },
    /// Lists ingestion records, optionally for one source.
    IngestionList {
        /// Restrict to a source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Id>,
    },
    /// Inspects a collected item.
    ItemGet {
        /// Item IRI.
        id: Id,
    },
    /// Lists items, optionally for one source or ingestion.
    ItemList {
        /// Restrict to a source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Id>,
        /// Restrict to an ingestion.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ingestion: Option<Id>,
    },
    /// Inspects a derived document.
    DocumentGet {
        /// Document IRI.
        id: Id,
    },
    /// Lists derived documents.
    DocumentList,
    /// Lists segments, optionally for one document.
    SegmentList {
        /// Restrict to a document.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        document: Option<Id>,
    },
}

/// Knowledge maintenance: ontology proposals, alignment mappings, entity
/// resolution, and relationship lifecycle (Phase 5: design §§13-15).
///
/// The proposal/validate/commit cycle is enforced: commits require a
/// validated proposal, mappings accept only exact relations, and no command
/// silently overwrites authoritative state. Results reuse the shared
/// `Resource` / `Collection` / `Report` variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum KnowledgeCommand {
    /// Proposes an ontology IR for review (status `Proposed`).
    OntologyPropose {
        /// Candidate intermediate representation.
        ir: OntologyIr,
        /// Competency questions shipping with the build.
        #[serde(default)]
        competency: Vec<crate::ontology_build::CompetencyQuestion>,
    },
    /// Inspects an ontology proposal.
    OntologyGet {
        /// Proposal IRI.
        id: Id,
    },
    /// Lists ontology proposals.
    OntologyProposalList,
    /// Validates a proposal (structural checks + competency smoke).
    OntologyValidate {
        /// Proposal IRI.
        id: Id,
    },
    /// Commits a validated proposal to the schema store.
    OntologyCommit {
        /// Proposal IRI.
        id: Id,
    },
    /// Proposes an alignment mapping (status `Candidate`).
    MappingPropose {
        /// Local term/class/property IRI.
        source: Id,
        /// External target IRI.
        target: Id,
        /// Mapping relation.
        relation: MappingRelation,
        /// Confidence in `0.0..=1.0`.
        confidence: f32,
        /// Supporting evidence IRIs.
        #[serde(default)]
        evidence: Vec<Id>,
    },
    /// Lists alignment mappings.
    MappingList,
    /// Accepts a candidate mapping (exact relations only).
    MappingAccept {
        /// Mapping IRI.
        id: Id,
    },
    /// Rejects a candidate mapping.
    MappingReject {
        /// Mapping IRI.
        id: Id,
    },
    /// Proposes an alignment for `label` against well-known vocabularies
    /// (Schema.org, PROV-O, FOAF): exact matches only, close kept distinct.
    AlignLabel {
        /// Surface form to align.
        label: String,
        /// Local IRI the alignment is for.
        local: Id,
    },
    /// Resolves a surface form against candidate instances (no mutation).
    InstanceResolve {
        /// Surface form.
        label: String,
        /// Candidate instance IRIs.
        #[serde(default)]
        candidates: Vec<Id>,
    },
    /// Retires relationship statements explicitly (reported, never silent).
    RelationshipRetire {
        /// Subject IRI.
        subject: Id,
        /// Predicate IRI.
        predicate: Id,
        /// Object term; when omitted, all values of the predicate retire.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<Term>,
        /// Restrict to a graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph: Option<GraphName>,
    },
}

/// Index projection operations (Phase 7: design §16).
///
/// Projections are derived, deterministic, and invalidated by dependency:
/// rebuilding the same kind over the same scope replaces its descriptor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum IndexCommand {
    /// Builds (or rebuilds) one projection from the current store contents.
    Rebuild {
        /// Projection to build.
        projection: crate::index::ProjectionKind,
        /// Restrict to one graph; default is every graph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_graph: Option<Id>,
    },
    /// Inspects one projection descriptor.
    Get {
        /// Projection IRI.
        id: Id,
    },
    /// Lists projection descriptors.
    List,
    /// Marks a projection and its transitive dependents stale.
    Invalidate {
        /// Projection IRI.
        id: Id,
    },
}

/// Per-run query options: feature overrides, budgets, and output shape.
///
/// Transports carry model, budget, and temperature overrides only: options
/// never hold credentials, bearer tokens, or key material of any kind.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueryOptions {
    /// Question features for routing; defaults are derived from the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<crate::decision::QuestionFeatures>,
    /// Execution budgets; defaults come from the `[query]` section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<crate::decision::ResourceBudget>,
    /// Rendered context shape; defaults to RDF triples with citations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<crate::retrieval::RenderFormat>,
    /// Answer policy overrides; defaults come from the `[query]` section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<crate::query::AnswerPolicy>,
    /// Model identifier for this run; defaults to the connection model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Sampling temperature for this run; defaults to the connection value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

/// Query run operations (Phase 10: design §§21-22, 26).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum QueryCommand {
    /// Plans the retrieval stage DAG without executing it.
    Plan {
        /// Question to answer.
        request: crate::evidence::QueryRequest,
        /// Feature overrides for routing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        features: Option<crate::decision::QuestionFeatures>,
    },
    /// Plans, executes, and verifies one question end to end.
    Run {
        /// Question to answer.
        request: crate::evidence::QueryRequest,
        /// Per-run options.
        #[serde(default)]
        options: QueryOptions,
    },
    /// Inspects one query run record.
    Get {
        /// Run identifier.
        run_id: Id,
    },
    /// Lists query run records, oldest first (Phase 12: bounded pages —
    /// `limit` defaults to 100 and clamps to `limits.max_page_size`).
    List {
        /// Page size; defaults to 100, clamped to `limits.max_page_size`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        /// Rows to skip.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<usize>,
    },
    /// Requests cancellation of a pending or running query run.
    Cancel {
        /// Run identifier.
        run_id: Id,
    },
    /// Resumes a cancelled or failed query run from cached artifacts.
    Resume {
        /// Run identifier.
        run_id: Id,
    },
}

/// Pipeline operations (Phase 10: design §§28-29).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum PipelineCommand {
    /// Executes a definition to completion, returning the run record.
    Run {
        /// Validated step DAG to execute.
        definition: crate::pipeline::PipelineDefinition,
        /// Question seeding the run (stored as the `query` artifact).
        query: crate::evidence::QueryRequest,
    },
    /// Stores a definition as a pending run without starting it.
    Submit {
        /// Validated step DAG to execute later.
        definition: crate::pipeline::PipelineDefinition,
        /// Question seeding the run (stored as the `query` artifact).
        query: crate::evidence::QueryRequest,
    },
    /// Inspects one pipeline run record.
    Get {
        /// Run identifier.
        run_id: Id,
    },
    /// Lists pipeline run records, oldest first (Phase 12: bounded pages —
    /// `limit` defaults to 100 and clamps to `limits.max_page_size`).
    List {
        /// Page size; defaults to 100, clamped to `limits.max_page_size`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        /// Rows to skip.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<usize>,
    },
    /// Requests cancellation of a pending or running pipeline run.
    Cancel {
        /// Run identifier.
        run_id: Id,
    },
    /// Resumes a pending, cancelled, or failed run from cached artifacts.
    Resume {
        /// Run identifier.
        run_id: Id,
    },
}

/// Retrieval operations (Phase 7: design §§19, 23).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RetrievalCommand {
    /// Lists the operator catalogue with declared IO, preconditions, and cost.
    OperatorList,
    /// Inspects one operator declaration.
    OperatorGet {
        /// Operator name (e.g. `"ppr"`).
        name: String,
    },
    /// Executes one operator and returns evidence.
    Retrieve(RetrievalRequest),
    /// Fuses several branches, preserving raw branch signals.
    Fuse(FusionRequest),
    /// Renders an evidence set without re-retrieval.
    Render(RenderRequest),
}

/// One single-operator retrieval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalRequest {
    /// Operator name (one of [`crate::operators::OperatorKind`]'s names).
    pub operator: String,
    /// Question text, or SPARQL text for the `sparql` operator.
    pub text: String,
    /// Maximum evidence items wanted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// One fusion request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusionRequest {
    /// Branches to fuse.
    pub branches: Vec<crate::operators::FusionBranch>,
    /// Fusion method; defaults to reciprocal rank.
    #[serde(default)]
    pub method: crate::operators::FusionMethod,
    /// Reciprocal-rank constant.
    #[serde(default = "crate::operators::default_rrf_k")]
    pub k: f32,
    /// Per-branch weights.
    #[serde(default)]
    pub weights: Vec<crate::operators::WeightedRetriever>,
}

impl FusionRequest {
    /// Returns the equivalent fusion configuration.
    #[must_use]
    pub fn config(&self) -> crate::operators::FusionConfig {
        crate::operators::FusionConfig {
            strategies: self.weights.clone(),
            method: self.method,
            k: self.k,
        }
    }
}

/// One render request over an evidence set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderRequest {
    /// Evidence to render; nothing is re-retrieved.
    pub evidence: EvidenceSet,
    /// Output shape.
    #[serde(default)]
    pub format: crate::retrieval::RenderFormat,
}

/// Background job operations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum JobCommand {
    /// Submits a job.
    Submit(JobRequest),
    /// Retrieves a job's status.
    Get {
        /// Job identifier.
        id: Id,
    },
    /// Lists jobs.
    List,
    /// Retrieves a job's result.
    Results {
        /// Job identifier.
        id: Id,
    },
    /// Requests cancellation.
    Cancel {
        /// Job identifier.
        id: Id,
    },
    /// Re-enqueues a failed or cancelled job.
    Retry {
        /// Job identifier.
        id: Id,
    },
}

/// A single resource returned by a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceResult {
    /// Resource IRI.
    pub id: String,
    /// Resource kind (e.g. `"instance"`).
    pub kind: String,
    /// Serialized resource.
    pub resource: serde_json::Value,
}

/// A page of resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionResult {
    /// Serialized items.
    pub items: Vec<serde_json::Value>,
    /// Number of items in this page.
    pub count: usize,
    /// Requested page size.
    pub limit: usize,
    /// Requested offset.
    pub offset: usize,
}

/// The outcome of a mutating operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationReport {
    /// Operation name.
    pub operation: String,
    /// Number of affected quads or statements.
    pub affected: usize,
    /// Human-readable detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Result of executing a [`Command`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(into = "CommandResultRepr", from = "CommandResultRepr")]
pub enum CommandResult {
    /// A single resource.
    Resource(ResourceResult),
    /// A page of resources.
    Collection(CollectionResult),
    /// Query results.
    Query(QueryResult),
    /// A mutation report.
    Report(OperationReport),
    /// A schema validation report.
    Validation(ValidationReport),
    /// A taxonomy validation report.
    Taxonomy(TaxonomyReport),
    /// A mapping validation report.
    Mapping(MappingReport),
    /// Classification results.
    Classifications(Vec<Classification>),
    /// Embedding records.
    Embeddings(Vec<EmbeddingRecord>),
    /// Similarity search hits.
    Similarity(Vec<VectorMatch>),
    /// An inference preview or explanation.
    Preview(InferencePreview),
    /// An inference application report.
    Inference(InferenceReport),
    /// Serialized RDF.
    Export {
        /// RDF syntax name.
        format: String,
        /// Serialized document.
        data: String,
    },
    /// A background job status.
    Job(JobStatus),
    /// One document extraction result.
    Document(ExtractionOutput),
    /// A registry operation result.
    Registry(RegistryResult),
    /// A project operation result.
    Project(ProjectResult),
    /// A contextual execution result.
    Context(ContextResult),
    /// Retrieved evidence with stable IDs and typed scores (Phase 7).
    Evidence(EvidenceSet),
    /// A planned query stage DAG (Phase 10).
    QueryPlan(crate::query::QueryPlan),
    /// A verified answer or abstention (Phase 10).
    Answer(crate::query::VerifiedAnswer),
    /// A pipeline or query run record (Phase 10).
    Run(crate::run::RunRecord),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum CommandResultRepr {
    Resource(ResourceResult),
    Collection(CollectionResult),
    Query(QueryResult),
    Report(OperationReport),
    Validation(ValidationReport),
    Taxonomy(TaxonomyReport),
    Mapping(MappingReport),
    Classifications { items: Vec<Classification> },
    Embeddings { items: Vec<EmbeddingRecord> },
    Similarity { items: Vec<VectorMatch> },
    Preview(InferencePreview),
    Inference(InferenceReport),
    Export { format: String, data: String },
    Job(JobStatus),
    Document(ExtractionOutput),
    Registry(RegistryResult),
    Project(ProjectResult),
    Context(ContextResult),
    Evidence(EvidenceSet),
    QueryPlan(crate::query::QueryPlan),
    Answer(crate::query::VerifiedAnswer),
    Run(crate::run::RunRecord),
}

impl From<CommandResult> for CommandResultRepr {
    fn from(result: CommandResult) -> Self {
        match result {
            CommandResult::Resource(value) => Self::Resource(value),
            CommandResult::Collection(value) => Self::Collection(value),
            CommandResult::Query(value) => Self::Query(value),
            CommandResult::Report(value) => Self::Report(value),
            CommandResult::Validation(value) => Self::Validation(value),
            CommandResult::Taxonomy(value) => Self::Taxonomy(value),
            CommandResult::Mapping(value) => Self::Mapping(value),
            CommandResult::Classifications(items) => Self::Classifications { items },
            CommandResult::Embeddings(items) => Self::Embeddings { items },
            CommandResult::Similarity(items) => Self::Similarity { items },
            CommandResult::Preview(value) => Self::Preview(value),
            CommandResult::Inference(value) => Self::Inference(value),
            CommandResult::Export { format, data } => Self::Export { format, data },
            CommandResult::Job(value) => Self::Job(value),
            CommandResult::Document(value) => Self::Document(value),
            CommandResult::Registry(value) => Self::Registry(value),
            CommandResult::Project(value) => Self::Project(value),
            CommandResult::Context(value) => Self::Context(value),
            CommandResult::Evidence(value) => Self::Evidence(value),
            CommandResult::QueryPlan(value) => Self::QueryPlan(value),
            CommandResult::Answer(value) => Self::Answer(value),
            CommandResult::Run(value) => Self::Run(value),
        }
    }
}

impl From<CommandResultRepr> for CommandResult {
    fn from(result: CommandResultRepr) -> Self {
        match result {
            CommandResultRepr::Resource(value) => Self::Resource(value),
            CommandResultRepr::Collection(value) => Self::Collection(value),
            CommandResultRepr::Query(value) => Self::Query(value),
            CommandResultRepr::Report(value) => Self::Report(value),
            CommandResultRepr::Validation(value) => Self::Validation(value),
            CommandResultRepr::Taxonomy(value) => Self::Taxonomy(value),
            CommandResultRepr::Mapping(value) => Self::Mapping(value),
            CommandResultRepr::Classifications { items } => Self::Classifications(items),
            CommandResultRepr::Embeddings { items } => Self::Embeddings(items),
            CommandResultRepr::Similarity { items } => Self::Similarity(items),
            CommandResultRepr::Preview(value) => Self::Preview(value),
            CommandResultRepr::Inference(value) => Self::Inference(value),
            CommandResultRepr::Export { format, data } => Self::Export { format, data },
            CommandResultRepr::Job(value) => Self::Job(value),
            CommandResultRepr::Document(value) => Self::Document(value),
            CommandResultRepr::Registry(value) => Self::Registry(value),
            CommandResultRepr::Project(value) => Self::Project(value),
            CommandResultRepr::Context(value) => Self::Context(value),
            CommandResultRepr::Evidence(value) => Self::Evidence(value),
            CommandResultRepr::QueryPlan(value) => Self::QueryPlan(value),
            CommandResultRepr::Answer(value) => Self::Answer(value),
            CommandResultRepr::Run(value) => Self::Run(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::QueryResult;
    use serde_json::json;

    #[test]
    fn commands_have_family_and_action_tags() {
        let command = Command::Rdf(RdfCommand::ListGraphs);
        let value = serde_json::to_value(&command).expect("serialize command");
        assert_eq!(
            value,
            json!({ "family": "rdf", "command": { "action": "listGraphs" } })
        );
        assert_eq!(
            serde_json::from_value::<Command>(value).expect("round trip"),
            command
        );
    }

    #[test]
    fn command_results_use_the_type_tag() {
        let report = CommandResult::Report(OperationReport {
            operation: "delete_instance".to_owned(),
            affected: 3,
            message: Some("removed".to_owned()),
        });
        let value = serde_json::to_value(report).expect("serialize report");
        assert_eq!(value["type"], "report");
        assert_eq!(value["operation"], "delete_instance");
        assert_eq!(value["affected"], 3);

        let query = CommandResult::Query(QueryResult::Solutions {
            variables: vec!["s".to_owned()],
            rows: Vec::new(),
        });
        let value = serde_json::to_value(query).expect("serialize query");
        assert_eq!(value["type"], "query");
        assert_eq!(value["resultType"], "solutions");
        assert_eq!(value["variables"], json!(["s"]));
        assert_eq!(value["rows"], json!([]));

        let query = CommandResult::Query(QueryResult::Boolean(true));
        let value = serde_json::to_value(&query).expect("serialize boolean query");
        assert_eq!(
            value,
            json!({ "type": "query", "resultType": "boolean", "value": true })
        );
        assert_eq!(
            serde_json::from_value::<CommandResult>(value).expect("deserialize boolean query"),
            query
        );
    }

    #[test]
    fn list_results_use_an_items_field() {
        let result = CommandResult::Classifications(Vec::new());
        let value = serde_json::to_value(&result).expect("serialize classifications");
        assert_eq!(value, json!({ "type": "classifications", "items": [] }));
        assert_eq!(
            serde_json::from_value::<CommandResult>(value).expect("deserialize classifications"),
            result
        );
    }

    #[test]
    fn collections_report_page_metadata() {
        let collection = CollectionResult {
            items: vec![json!({ "id": "urn:example:a" })],
            count: 1,
            limit: 20,
            offset: 40,
        };
        let value = serde_json::to_value(CommandResult::Collection(collection))
            .expect("serialize collection");
        assert_eq!(value["type"], "collection");
        assert_eq!(value["count"], 1);
        assert_eq!(value["limit"], 20);
        assert_eq!(value["offset"], 40);
    }

    #[test]
    fn external_and_job_families_round_trip() {
        for command in [
            Command::External(ExternalCommand::List),
            Command::Job(JobCommand::List),
            Command::Taxonomy(TaxonomyCommand::ListSchemes),
        ] {
            let encoded = serde_json::to_string(&command).expect("encode");
            let decoded: Command = serde_json::from_str(&encoded).expect("decode");
            assert_eq!(decoded, command);
        }
    }

    #[test]
    fn job_requests_use_stable_kind_names() {
        let request = JobRequest::RdfExport {
            format: "turtle".to_owned(),
            graph: None,
        };
        let value = serde_json::to_value(request).expect("serialize job");
        assert_eq!(value["kind"], "rdfExport");
        assert_eq!(value["request"]["format"], "turtle");
    }
}
