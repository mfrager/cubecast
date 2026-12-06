# Cubecast GraphRAG — Full System Design

## 0. About this document

### 0.1 Scope

This document is the authoritative system design for the complete GraphRAG
capability integrated within Cubecast. It consolidates:

- `graphrag_cli1.md` — contextual graph data, execution, and the `cgraph`
  surface;
- `graphrag_composer1.md` — a compact, composable multi-architecture RAG
  framework (`rag-core` style);
- `graphrag_composer2.md` — knowledge engineering: vocabulary, taxonomy,
  OWL construction, alignment, and instance engineering;
- `graphrag_composer3.md` — the co-evolution loop: scenario generation,
  query capabilities, exact evaluation, and failure-driven improvement;
- `graphrag_composer4.md` — benchmark and dataset integration;
- `graphrag_mini1.md` / `graphrag_mini2.md` — decision models and small
  language models for GraphRAG.

It describes **what the system is, what it contains, how its parts relate,
what data it manages, what operations it supports, and what guarantees it
provides**. It does not prescribe build order, milestones, or rollout.

### 0.2 Audience

- Cubecast engine contributors extending `cubecast`, `ontology-*` crates,
  commands, storage, and transports.
- Application integrators (MetaMind, Basenote, Atellix, AquaDEX, external
  GraphRAG consumers) binding abstract systems to concrete infrastructure.
- Ontology and knowledge engineers authoring vocabularies, taxonomies,
  OWL ontologies, mappings, pipelines, and retrieval policies.
- Evaluators and auditors verifying answers, evidence, provenance,
  and semantic correctness.

### 0.3 Design authority

Where this document and an earlier exploratory note disagree, this document
governs. Earlier notes remain useful rationale but are not normative.

### 0.4 Terminology

- **Cubecast**: the embeddable RDF/OWL/SKOS ontology engine and shared
  application service. GraphRAG is a subsystem of Cubecast, not a fork.
- **Contextual execution**: every operation runs against an effective context
  assembled from environment, call stack, action arguments, and system
  defaults.
- **RDF substrate**: Oxigraph-backed quads in reserved named graphs.
  Authoritative for knowledge, schema, taxonomy, provenance, and execution
  history.
- **Evidence**: a retrieved item with stable identity, content, score,
  provenance, and derivation. The universal retrieval output.
- **System**: an abstract, Markdown-authored capability definition. A
  **binding** connects it to concrete transformations, stores, indexes,
  and models.
- **Run**: an immutable execution record with inputs, outputs, context
  snapshots, provenance, and status.
- **Scenario**: an executable semantic test case with ontology, dataset,
  entailment profile, queries, expected answers, and evidence contracts.
- **agentstream**: the sole LLM interface (`~/Scripts/agentstream`, crate
  `agentstream` v2.0.0). Provides `LLMBackend`, `BackendRequest` /
  `BackendResponse`, `AgentStream` / `AgentConfig`, `BackendFactory`, and
  message/tool/event-log types. No other LLM client is used.
- **LlmConnection**: a struct holding one optional `Arc<dyn LLMBackend>`
  plus model/defaults and an `LlmOrigin` flag (`Disabled` by default,
  `Internal` when cubecast builds the backend from its own `[llm]` config,
  `External` when the library consumer injects the backend). The flag
  records origin only; enabled-vs-disabled is `backend.is_some()`.

### 0.5 Non-goals declared explicitly

The system does not:

- Replace Oxigraph, RocksDB, SPARQL 1.1, OWL 2, SKOS, SHACL, or PROV-O with
  proprietary equivalents. It uses them and adds typed Rust abstractions.
- Impose one GraphRAG algorithm. It provides a registry of composable
  retrieval, ranking, organization, reasoning, rendering, and generation
  operators that reproduce many architectures.
- Require a large language model for retrieval, ranking, traversal,
  inference, fusion, rendering, or verification. LLMs are optional adapters
  at constrained boundaries, and every LLM call goes through agentstream.
  Cubecast never adds a second LLM client beside agentstream.
- Infer ownership or containment from co-occurring contextual references.
  Workspace, application, and project are independent dimensions.
- Silently overwrite sources, documents, or authoritative knowledge.
  Conversion creates new artifacts; commitment is explicit and validated.
- Generate its own answer key. Expected answers come from independent
  reference semantics, pinned datasets, or human audit.

---

## 1. Goals and principles

### 1.1 Goals

1. Provide one contextual interface for managing RDF resources, datasets,
   named graphs, ontologies, and indexes.
2. Load data from heterogeneous sources without losing provenance.
3. Convert and extract structured information through typed, inspectable
   transformations.
4. Build and maintain queryable knowledge graphs with explicit ontology,
   validation, and lifecycle.
5. Define and execute declarative data-processing pipelines with lineage.
6. Execute contextual GraphRAG queries with verifiable evidence.
7. Define abstract systems once and bind them to many implementations.
8. Track provenance, lineage, execution state, and contextual history for
   every operation.
9. Remain embeddable: the same execution path serves library, HTTP, CLI,
   and MCP consumers.
10. Support exact evaluation: every semantic claim is checkable against
    explicit entailment, dataset snapshot, and evidence contract.

### 1.2 Principles

1. **Context first.** Every read and write resolves to concrete datasets,
   graphs, selections, and permissions before touching storage.
2. **Independent organizational dimensions.** Workspace, application, and
   project are peers associated through `ContextualAssociation` resources,
   not parent-child containers.
3. **RDF authoritative.** Organizational resources, semantic contexts, and
   knowledge are RDF. Data points are a contextual primitive, not a
   competing store.
4. **Data points universal.** Environment, stack frames, action arguments,
   and system defaults all express context as typed `DataPoint` values.
5. **Composable context.** Environment, stack, and action context merge per
   dimension with inherit / add / replace / exclude / clear semantics.
6. **Explicit scope.** Reads and writes resolve to datasets, named graphs,
   and saved selections. No ambient global graph.
7. **Typed artifacts.** Transformations declare input and output contracts.
   Pipelines type-check.
8. **Separate extraction from knowledge.** Candidate output is inspectable
   and validated before authoritative commit.
9. **Immutable execution history.** Runs preserve effective context, inputs,
   versions, and outputs.
10. **Composable systems.** Abstract interfaces are independent of stores,
    vector indexes, and model providers. The only model-provider interface
    is agentstream (`LLMBackend`, crate `agentstream` v2.0.0); swapping
    providers means swapping the injected agentstream backend, never the
    GraphRAG traits. GraphRAG defines no `CompletionRequest`, no
    `Embedder`, and no `LanguageModel` trait of its own: embeddings reuse
    `ontology-embedding::EmbeddingProvider`, completions go through the
    single `AgentStreamLanguageModel` adapter below.
11. **Incremental execution.** Completed artifacts and stages are reusable
    when inputs and versions are unchanged.
12. **Minimal surface.** Contextual references provide flexibility without
    a large command vocabulary.
13. **Consumer independence.** Cubecast does not depend on MetaMind or any
    agent framework.
14. **Evidence identity stable.** Citations point to immutable records, not
    rendered text.
15. **Scores typed by meaning.** Similarity, relevance, propagation,
    confidence, prize, and cost are not interchangeable.
16. **Provenance survives every stage.** Derived facts name their supports,
    rules, and inference.
17. **Rendering independent.** The same evidence renders as Turtle, JSON,
    tables, trees, summaries, or chunk text without re-retrieval.
18. **LLM optional at every stage.** Complete retrieval and reasoning runs
    with no LLM calls. `LlmConnection::disabled()` is the default; setting
    origin `Internal` (from `[llm]`) or `External` (injected backend) only
    adds optional adapters, never required calls.
19. **Exactness includes abstention.** Ambiguous or unsupported questions
    abstain rather than guess.
20. **Never self-certify.** The system under test never generates its own
    answer key.

---

## 2. Position within Cubecast

### 2.1 Facade and features

GraphRAG lives inside the existing `cubecast` facade as new feature-gated
modules alongside `storage`, `owl`, `skos`, `classify`, `embedding`,
`inference`, `import`, `registry`, `project`, `document`, and `mineru`.

New logical modules:

| Module | Responsibility |
|---|---|
| `cubecast::context` | Data points, environment, call stack, resolution |
| `cubecast::org` | Workspace, application, project, associations |
| `cubecast::source` | Source registry, ingestion records, items |
| `cubecast::docs` | Documents, representations, segments (extends `document`) |
| `cubecast::vocab` | Term discovery, resolution, vocabulary lifecycle |
| `cubecast::taxonomy_build` | Taxonomy inference and merging (builds on `skos`) |
| `cubecast::ontology_build` | Ontology IR, induction, validation, alignment (builds on `owl`) |
| `cubecast::instances` | Entity resolution, normalization, lifecycle (builds on `application::InstanceService`) |
| `cubecast::index` | Index projections: vector, lexical, graph, community, tree |
| `cubecast::retrieval` | Retriever, ranker, organizer, reasoner, renderer, generator traits and built-in operators |
| `cubecast::decision` | Routers, classifiers, small-model adapters |
| `cubecast::query` | Query resources, planning, DAG execution, evidence assembly |
| `cubecast::pipeline` | Transformations, pipelines, DAG runtime, scheduling |
| `cubecast::system` | Abstract system definitions, bindings, capability declarations |
| `cubecast::run` | Runs, artifacts, lineage, history, diff |
| `cubecast::eval` | Scenarios, oracles, corpora, failure classification |

Feature gating follows existing conventions:

```toml
cubecast = { path = "crates/cubecast" }
cubecast = { path = "crates/cubecast", default-features = false, features = ["storage", "owl", "skos"] }
cubecast = { path = "crates/cubecast", features = ["http"] }
```

GraphRAG features are additive. `application` pulls the full GraphRAG
stack because `Cubecast::execute` must dispatch every command family.
Lean builds select only `storage`, `owl`, `skos`, `context`, `retrieval`,
or other subsets. Transports (`http`, `mcp`) remain optional and contain
no domain logic.

LLM access is a separate additive feature `llm` that depends on the
`agentstream` crate (`~/Scripts/agentstream`, v2.0.0, path + version
pinned in `cubecast/Cargo.toml`; `Internal` construction requires the
agentstream `openai-backend` cargo feature, tool use requires its tool
types, event-log types are referenced by id only and never duplicated
into runs). Without `llm`, all GraphRAG traits compile and run
deterministically with `LlmConnection::disabled()`. With `llm`, cubecast
holds one `LlmConnection` struct (optional `Arc<dyn LLMBackend>` +
model/defaults + `LlmOrigin` flag): built from `[llm]` config or injected
by the library consumer (see 18.9 and 34.4). No feature ever introduces a
non-agentstream LLM client, and GraphRAG defines no parallel
`Embedder` / `LanguageModel` traits.

### 2.2 Reuse of existing subsystems

- **Storage**: `RdfStore` / `OxigraphStore`, quads, SPARQL query/update,
  transactions, bulk load, serialization, backups. No second database.
- **Graphs**: `GraphBackend`, single-store and registry modes, routing by
  graph and namespace, `SERVICE <oxigraph://…>` federation.
- **OWL**: `OwlManager`, classes, properties, restrictions, versions,
  validation. GraphRAG adds an Ontology IR that compiles to these types.
- **SKOS**: `SkosManager`, canonical broader-only storage, derived narrower,
  search, tree, move, merge, validation. GraphRAG adds discovery and
  inference that produces `Concept` / `ConceptScheme` proposals.
- **Classification**: `MatchingClassifier`, strategies, thresholds,
  persistence, review. GraphRAG reuses it for term-to-concept and
  instance-to-concept assignment.
- **Embeddings**: `EmbeddingProvider`, `VectorIndex`, hashing provider,
  in-process index, RDF-persisted metadata. GraphRAG adds chunk, relation,
  community, and tree embeddings behind the same traits.
- **Inference**: `RuleInferenceEngine`, preview vs apply, `ApplyPolicy`.
  GraphRAG adds OWL/RDFS entailment profiles, Datalog-style rules,
  logical-form execution, and temporal/provenance reasoning behind a
  unified `Reasoner`.
- **Import / registry / project**: external ontology handling, immutable
  releases, project tracking. GraphRAG adds benchmark adapters and scenario
  corpora without duplicating release mechanics.
- **Document / MinerU**: artefact parsing, RDF mapping, content-addressed
  runs. GraphRAG adds representation and segment layers on top.
- **Application service**: `ApplicationService::execute(Command)` remains
  the single dispatch path. HTTP, CLI, and MCP translate to `Command`.
- **LLM**: no cubecast-native LLM client and no cubecast-native
  `Embedder` / `LanguageModel` traits. The `llm` feature re-exports
  agentstream neutral types verbatim (`LLMBackend`, `BackendRequest` /
  `BackendResponse` / `BackendChunk`, `AgentConfig` / `AgentStream` /
  `AgentResponse`, `BackendFactory`, message / `Tool` / event-log types)
  and exposes exactly one adapter (`AgentStreamLanguageModel`, see
  18.8). Embeddings reuse `ontology-embedding::EmbeddingProvider`.
  Provider specifics (OpenAI-compatible backend, base URL, key, timeout)
  live only inside the agentstream backend instance.
- **Jobs**: `JobManager` executes long ingestion, embedding, inference,
  indexing, and evaluation workloads asynchronously.

### 2.3 Command-model extension

GraphRAG extends `ontology-core::command::Command` with new families that
follow the existing `{"family": "...", "command": {"action": "..."}}`
convention and return existing or new `CommandResult` variants.

Planned families (names stable; actions exhaustive in the API reference):

- `Context` — environment get/set, stack push/pop/inspect, resolution
  explanation, workspace/application/project association management.
- `Source` — source CRUD, sync, inspection, ingestion records.
- `Knowledge` — vocabulary, taxonomy proposals, ontology proposals,
  instance lifecycle, relationship lifecycle, validation, commit.
- `Index` — projection builds, updates, inspection, invalidation.
- `Retrieval` — operator registry inspection, single-operator execution,
  fusion inspection.
- `Query` — GraphRAG query plan/run/results/evidence/explain, saved
  queries, query history.
- `Pipeline` — transformation registry, pipeline definitions, run
  control (status, logs, resume, cancel).
- `System` — abstract system list/inspect/validate/use, binding
  management.
- `Eval` — scenario inspection, oracle comparison, corpus queries
  (read-oriented; mutation remains governed).

`CommandResult` gains:

- `ContextResult` — resolved context, environment snapshot, stack
  snapshot.
- `EvidenceResult` — typed `EvidenceSet` with provenance.
- `PlanResult` — query plan with operator DAG, budgets, and scope.
- `VerificationResult` — answer plus evidence, derivation, and checks.

All commands and results remain serde-typed so HTTP, CLI, MCP, and embedded
callers share semantics. List operations return `CollectionResult` with
`items`, `count`, `limit`, `offset`. Mutations return `OperationReport`
with `operation`, `affected`, and optional `message`.

### 2.4 Backward compatibility

- Existing `Rdf`, `Ontology`, `Taxonomy`, `External`, `Semantic`, `Job`,
  `Document`, `Registry`, and `Project` families are unchanged.
- Reserved graphs in `GraphKind` are additive only.
- `Cubecast::in_memory`, `open`, `from_config`, and `from_store` retain
  signatures. GraphRAG configuration sections default to disabled or empty.
  LLM injection is purely additive via `with_llm_backend(backend, model)`
  / `with_llm_defaults(max_tokens, temperature)` builders (see 34.4);
  existing constructors default to `LlmConnection::disabled()`.
- Namespace built-ins are unchanged; GraphRAG adds `cc:` for Cubecast
  contextual resources under `https://cubecast.dev/ontology/`.

---

## 3. Contextual execution

### 3.1 Overview

Every operation receives a `ResolvedContext`. Resolution merges four
layers:

1. **Environment**: persistent ambient data points.
2. **Call stack**: nested execution frames, each with data points.
3. **Action context**: per-operation arguments (`--workspace`, `--dataset`,
   `--context`, etc.).
4. **System defaults**: requirements contributed by the selected abstract
   system or application integration.

The resolved context determines visible datasets, graphs, ontologies,
indexes, permissions, and write destinations.

### 3.2 Data points

A data point is the universal contextual primitive:

```rust
pub struct DataPoint {
    pub id: DataPointId,
    pub key: String,
    pub value: DataValue,
    pub datatype: Option<String>,
    pub context_uri: Option<String>,
    pub provenance: Option<ProvenanceRef>,
    pub confidence: Option<f32>,
}

pub enum DataValue {
    Literal(String),
    Typed { value: String, datatype: String },
    Resource(String),
    DataPointRef(DataPointId),
    Structured(serde_json::Value),
}
```

Examples:

```yaml
workspace: mm://workspaces/acme
application: mm://applications/metamind
project: mm://projects/graphrag
dataset: mm://datasets/research
graph: urn:graph:research-knowledge
source: file:///research
ontology: mm://ontologies/research
machine: blanc
user: local-user
```

Data points are representable as RDF statements. Contextual metadata uses
named graphs, reification, or RDF-star-style annotations where appropriate.
RDF remains the semantic substrate; data points are not a parallel store.

Each data point carries:

- Stable identity independent of rendering.
- Key namespace (e.g., `workspace`, `dataset`, `ontology`, `machine`).
- Value with datatype or resource form.
- Optional context URI scoping its validity.
- Optional provenance (source, run, derivation).
- Optional confidence for inferred or extracted context.

### 3.3 Environment

The environment is a persistent set of ambient data points. It supplies
defaults to commands and API operations.

```yaml
environment:
  workspace: mm://workspaces/acme
  application: mm://applications/metamind
  project: mm://projects/graphrag
  dataset: mm://datasets/research
  ontology: mm://ontologies/research
  machine: blanc
  user: local-user
```

Behavior:

- Stored per consumer identity (local CLI profile, HTTP principal, MCP
  session) and loadable from files, application integrations, project
  configuration, or session.
- Mutable through `env set` / `env unset`; immutable snapshot captured by
  each run.
- Never implicitly creates organizational resources. Setting
  `workspace acme` references `mm://workspaces/acme`; creation is explicit.
- Distinguishes mutable live environment from frozen execution snapshot.
  Runs cite the snapshot.

CLI:

```bash
cgraph env show
cgraph env set workspace acme
cgraph env set application metamind
cgraph env set project graphrag
cgraph env set dataset research
cgraph env unset project
```

Programmatic access mirrors CLI through `Context` commands. Transports
expose environment per authenticated principal, never globally mutable
without permission.

### 3.4 Call stack

The call stack provides nested contextual execution. Each frame holds data
points and inherits from its parent.

```text
Environment
  workspace = acme
  application = metamind

Stack
  [0] application:metamind
      application = metamind
      ontology = research

  [1] project:graphrag
      project = graphrag
      dataset = research

  [2] task:ingestion
      source = ./research
      operation = ingest

  [3] operation:extract
      input = document:123
      output_graph = research-entities
```

Frame model:

```rust
pub struct ContextFrame {
    pub id: FrameId,
    pub parent: Option<FrameId>,
    pub name: String,
    pub data_points: Vec<DataPoint>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub lifetime: FrameLifetime,
}

pub enum FrameLifetime {
    Ephemeral,
    Session,
    Pinned,
}
```

Semantics:

- Frames are immutable execution snapshots or versioned when modified.
- Nested operations push frames without repeating inherited context.
- Pipeline stages, query sub-operations, and ingestion steps each establish
  frames.
- The stack is execution history and inheritance, not organizational
  hierarchy.

CLI:

```bash
cgraph context show
cgraph context resolve
cgraph context push project:graphrag
cgraph context pop
cgraph stack show
cgraph stack inspect 2
```

### 3.5 Action context and resolution

Every action accepts optional context:

```bash
cgraph data list \
  --workspace acme \
  --application metamind \
  --project graphrag \
  --dataset research
```

URI shorthand:

```bash
cgraph data list \
  --context @acme/metamind/graphrag/research
```

Semantic context:

```bash
cgraph data list \
  --context uri:mm://domains/security
```

The shorthand is human convenience. Canonical form is a set of resource
URIs and data points, not a required hierarchy.

#### 3.5.1 Precedence

Each dimension resolves independently:

1. Explicit action arguments.
2. Current call-stack frame.
3. Parent call-stack frames (nearest first).
4. Environment.
5. System defaults.

#### 3.5.2 Contextual operations

| Operation | Meaning |
|---|---|
| Inherit | Use nearest inherited value |
| Add | Add another data point or scope |
| Replace | Replace inherited value |
| Exclude | Explicitly exclude a scope or resource |
| Clear | Stop inheriting a dimension |

Dimensions merge independently. Specifying a different dataset never
discards inherited application, workspace, or project unless explicitly
cleared or excluded.

#### 3.5.3 Resolved context

```rust
pub struct ResolvedContext {
    pub data_points: Vec<DataPoint>,
    pub workspace_refs: Vec<String>,
    pub application_refs: Vec<String>,
    pub project_refs: Vec<String>,
    pub source_refs: Vec<String>,
    pub dataset_refs: Vec<String>,
    pub graph_refs: Vec<String>,
    pub context_uris: Vec<String>,
    pub ontology_refs: Vec<String>,
    pub selections: Vec<SelectionRef>,
    pub permissions: Vec<Permission>,
    pub read_scope: ReadScope,
    pub write_scope: WriteScope,
}
```

The resolver produces:

- Effective data points with provenance (which layer contributed each).
- Workspace / application / project / source / dataset / graph / context /
  ontology references.
- Saved selections (named triple patterns, SPARQL fragments, URI prefixes,
  dataset memberships).
- Permissions evaluated for the principal.
- Concrete `read_scope` (datasets, graphs, indexes visible) and
  `write_scope` (destination dataset, graphs, indexes).

All reads and writes respect resolved scope. Unexplained scope expansion
is an error, not a fallback.

---

## 4. Identity, namespaces, and organizational dimensions

### 4.1 Independent dimensions

Workspace, application, and project are independent contextual dimensions.
None contains another.

- **Workspace**: organizational or operational scope. Examples: a company,
  research group, development environment, personal knowledge space, shared
  data domain.
- **Application**: software system consuming or producing graph data.
  Examples: MetaMind, Basenote, Atellix, AquaDEX, external GraphRAG apps.
- **Project**: body of work or subject area. Examples: CRM, VoIP, GraphRAG,
  authentication architecture, knowledge extraction.

A project can span applications. An application can work with many
projects. A workspace can reference resources from many applications and
projects. These are associations, not containment.

### 4.2 Contextual association

```text
Workspace ───────────────┐
                         │
Application ─────────────┼── Contextual Resource Scope
                         │
Project ─────────────────┤
                         │
Dataset ─────────────────┤
                         │
Source ──────────────────┤
                         │
Context URI ─────────────┘
```

A scope may contain any combination of references:

```yaml
workspace: mm://workspaces/acme
application: mm://applications/metamind
project: mm://projects/graphrag
dataset: mm://datasets/research
```

Another application can reference the same project and dataset under a
different workspace, subject to permissions.

### 4.3 RDF representation

Organizational concepts are independent RDF resources:

```turtle
@prefix cc: <https://cubecast.dev/ontology/> .
@prefix ex: <https://example.org/> .

ex:workspace-acme
    a cc:Workspace .

ex:application-metamind
    a cc:Application .

ex:project-graphrag
    a cc:Project .

ex:dataset-research
    a cc:Dataset .

ex:research-context
    a cc:Context .

ex:association-1
    a cc:ContextualAssociation ;
    cc:workspace ex:workspace-acme ;
    cc:application ex:application-metamind ;
    cc:project ex:project-graphrag ;
    cc:dataset ex:dataset-research ;
    cc:context ex:research-context .
```

The association is itself a resource with metadata, permissions,
provenance, and validity period. Cubecast never infers ownership from mere
co-presence of references.

Core ontology (`cc:`):

- `cc:Workspace`, `cc:Application`, `cc:Project`, `cc:Dataset`,
  `cc:Source`, `cc:Context`, `cc:ContextualAssociation`.
- `cc:DataPoint`, `cc:Environment`, `cc:ContextFrame`,
  `cc:ResolvedContext` (execution snapshots, not live state).
- `cc:Source`, `cc:Ingestion`, `cc:Item`, `cc:Document`,
  `cc:Representation`, `cc:Segment`, `cc:Extraction`, `cc:Knowledge`,
  `cc:Index`, `cc:Run`, `cc:Artifact`, `cc:System`, `cc:Query`.
- Association predicates: `cc:workspace`, `cc:application`, `cc:project`,
  `cc:dataset`, `cc:source`, `cc:graph`, `cc:context`, `cc:ontology`.

### 4.4 Identifiers

- RDF URIs are canonical identity for graph resources.
- `Id` remains validated absolute IRI.
- Human names (`acme`, `metamind`, `graphrag`, `research`) resolve through
  the namespace registry and contextual lookup; they never replace URIs in
  storage.
- `mm://` URIs in examples are consumer-facing references resolved to
  `https://` or `urn:` identities by the owning integration. Cubecast
  stores resolved absolute IRIs.
- Statement identity uses the existing deterministic hash of the quad's
  canonical form, plus graph and provenance. Identical lexical triples in
  different graphs or with different provenance are distinct evidence.

---

## 5. RDF substrate and dataset layout

### 5.1 Reserved graphs

GraphRAG adds reserved graphs alongside existing `GraphKind` values. All
knowledge, schema, taxonomy, provenance, and execution data remain plain
RDF in named graphs; there is no second database.

Existing:

- `urn:onto:system:schema` — internal OWL schema.
- `urn:onto:system:taxonomy` — SKOS schemes, concepts, collections.
- `urn:onto:system:external` — external ontology metadata and mappings.
- `urn:onto:data:asserted` — instance statements (default for new
  instances).
- `urn:onto:data:inferred` — applied inference.
- `urn:onto:data:classification` — classification records.
- `urn:onto:data:provenance` — sources and derivation metadata.

GraphRAG additions (conceptual; IRIs finalized in the ontology):

- Contextual resources: workspaces, applications, projects, associations,
  environments, frames, resolved snapshots.
- Source and ingestion records, items, documents, representations,
  segments.
- Vocabulary terms, taxonomy proposals, ontology proposals, mappings.
- Candidate extractions (quarantined from authoritative knowledge).
- Index metadata and projection descriptors (vectors remain in dedicated
  indexes; only metadata in RDF).
- Queries, plans, evidence sets, verification reports.
- Pipelines, transformations, systems, bindings.
- Runs, artifacts, lineage edges.
- Scenarios, corpora, evaluation reports.

Single-store and multi-graph backends both apply. In registry mode,
routing is by graph and namespace; satellites hold partitioned datasets
while the main store holds the catalog in `urn:onto:system:graphs`.

### 5.2 Quad discipline

- Asserted facts live in dataset-scoped knowledge graphs, never the
  default graph.
- Candidate extractions live in proposal graphs until validated and
  committed.
- Inferred facts live in `Inferred` or dataset-scoped inference graphs,
  never mixed silently with asserted facts.
- Provenance lives in provenance graphs linked by statement ID, source,
  run, and derivation.
- SPARQL must use `GRAPH <…> { … }` or `FROM` to address managed data.
  The default graph is unnamed and not authoritative knowledge.
- Transactions (`RdfTransaction`) group multi-quad commits. Dropping
  without commit rolls back. Cross-store updates follow the configured
  `UpdatePolicy` (`Strict` rejects spanning writes; `Split` executes per
  store without cross-store rollback).

### 5.3 Federation

- `query_with_services` / `update_with_services` support local
  `SERVICE <oxigraph://…>` federation to satellites in-process.
- Remote SPARQL federation is explicit and permission-gated, never
  implicit.

---

## 6. Data model and lifecycle

### 6.1 Lifecycle

```text
Source
  ↓
Ingestion
  ↓
Item
  ↓
Document
  ↓
Representation
  ↓
Segment
  ↓
Extraction
  ↓
Knowledge
  ↓
Index
  ↓
Retrieval
```

Each stage is independently addressable with explicit relationships. No
stage silently overwrites its input.

### 6.2 Core resource types

| Resource | Responsibility |
|---|---|
| Source | External data origin |
| Ingestion | Collection or synchronization attempt |
| Item | Collected source object |
| Document | Logical content object |
| Representation | Converted content format |
| Segment | Page, section, chunk, row, function, etc. |
| Extraction | Structured extraction result (candidate) |
| Knowledge | Normalized entities, relationships, claims, facts |
| Index | Searchable projection |
| Dataset | Logical collection of resources |
| Run | Execution record |
| Artifact | Output of an operation |
| Query | Contextual GraphRAG query resource |
| System | Abstract capability definition |

### 6.3 Datasets

A dataset is a logical collection of resources, not a physical directory.
It references:

- Member graphs.
- Member resources by URI prefix, type, or saved selection.
- Owning and permitted contextual associations.
- Ontology and index bindings.
- Provenance and version.

Datasets are associated with workspaces, applications, projects, sources,
and semantic contexts through `ContextualAssociation`, never by nesting.

---

## 7. Sources and ingestion

### 7.1 Source categories

- Local filesystems.
- HTTP and HTTPS.
- APIs.
- Databases (through explicit `SqlExecutor`-style host adapters; no SQL
  driver bundled).
- Object storage (reference-only adapters; no cloud client bundled).
- Message streams.
- Other datasets and RDF graphs.

### 7.2 Source model

```rust
pub struct Source {
    pub id: String,
    pub kind: SourceKind,
    pub locator: String,
    pub credentials_ref: Option<String>,
    pub sync_policy: SyncPolicy,
    pub datasets: Vec<String>,
    pub context: Vec<DataPoint>,
}

pub enum SourceKind {
    Filesystem,
    Http,
    Api,
    Database,
    ObjectStore,
    Stream,
    Dataset,
    Graph,
}

pub enum SyncPolicy {
    Manual,
    OnDemand,
    Scheduled { cron: String },
}
```

A source is an independent RDF resource with its own permissions,
provenance, validity, and contextual associations.

### 7.3 Ingestion

An ingestion is one collection or synchronization attempt against a source.
It records:

- Source reference and locator snapshot.
- Started / completed timestamps.
- Status (succeeded, partial, failed, cancelled).
- Collected item references.
- Errors and retry metadata.
- Context snapshot (environment + stack + action).

Items are collected source objects (files, rows, messages, pages) before
interpretation as documents. Ingestion never parses semantics; it
preserves bytes, locators, hashes, and source offsets.

CLI:

```bash
cgraph source list
cgraph source create --kind filesystem --locator ./research
cgraph source inspect mm://sources/research
cgraph source sync mm://sources/research
cgraph source delete mm://sources/research
```

---

## 8. Documents and representations

### 8.1 Document

A document is a logical content object derived from one or more items.
Examples: a paper, email, CRM record, web page, transcript, codebase file.

```rust
pub struct Document {
    pub id: String,
    pub items: Vec<String>,
    pub representations: Vec<String>,
    pub datasets: Vec<String>,
    pub provenance: Vec<ProvenanceRef>,
}
```

Documents are stable even when representations change. Re-parsing creates
new representations, never mutates the document's identity.

### 8.2 Representation

A representation is one converted content format for a document, as an
independently addressable artifact:

- Markdown.
- Plain text.
- HTML.
- JSON.
- XML.
- AST.
- OCR output.
- Transcripts.
- Tables.

Behavior:

- Conversion never silently overwrites source or document.
- Each representation cites its producing transformation, version, and
  run.
- Content-addressed where possible (`urn:sha256:<hex>` style) with
  MinerU-style caching by content identity.
- RDF mapping (DoCO, BIBO, Schema.org, PROV-O) links representations to
  knowledge without embedding knowledge in the representation.

The existing `document` / `mineru` stack provides artefact parsing and
extraction; GraphRAG adds the representation registry and segment linkage.

---

## 9. Segmentation

### 9.1 Segment model

Segments preserve document hierarchy and source locations. A segment may
represent a page, section, paragraph, table, code function, or semantic
chunk.

```rust
pub struct Segment {
    pub id: String,
    pub document: String,
    pub representation: String,
    pub kind: SegmentKind,
    pub parent: Option<String>,
    pub ordinal: u64,
    pub offsets: Option<ByteRange>,
    pub text: Option<String>,
    pub embedding_ref: Option<String>,
}

pub enum SegmentKind {
    Page,
    Section,
    Paragraph,
    Table,
    Row,
    Figure,
    CodeUnit,
    TranscriptTurn,
    SemanticChunk,
}
```

Each segment retains:

- Parent document and representation.
- Hierarchical parent (section → paragraph, file → function).
- Source offsets where available.
- Token and character counts.
- Provenance chain to ingestion and source.

### 9.2 Chunking

Chunking is a typed transformation, not an implicit splitter. Strategies
include fixed-size, hierarchical, semantic, code-aware, and
table-aware chunkers. Chunker identity, version, parameters, and run are
recorded per segment. Re-chunking creates new segments; old segments
remain for lineage.

---

## 10. Extraction

### 10.1 Candidate principle

Extraction produces candidate structured information:

- Entities.
- Relationships.
- Claims.
- Events.
- Attributes.
- Metadata.

Extraction output is not automatically authoritative knowledge. Candidates
live in proposal graphs, are inspectable, and require normalization,
resolution, validation, and explicit commit.

### 10.2 Extraction record

```rust
pub struct Extraction {
    pub id: String,
    pub segments: Vec<String>,
    pub transformer: String,
    pub transformer_version: String,
    pub entities: Vec<ExtractedEntity>,
    pub relations: Vec<ExtractedRelation>,
    pub claims: Vec<ExtractedClaim>,
    pub confidence: f32,
    pub status: ExtractionStatus,
}

pub enum ExtractionStatus {
    Proposed,
    Normalized,
    Validated,
    Committed,
    Rejected,
}
```

Each extracted fact cites segments, representations, documents, source,
transformer, and run. Confidence is preserved, never collapsed into a
bare triple.

### 10.3 Extraction techniques

The framework supports composable extractors behind one trait; no single
prompt is mandatory:

| Technique | Discovers | LLM required |
|---|---|---|
| Statistical term extraction | Frequent domain phrases | No |
| POS / noun-phrase extraction | Candidate concepts | No |
| NER | Named entity types and mentions | Depends on model |
| TF-IDF / C-value | Domain terminology | No |
| Embedding clustering | Semantically similar terms | No, once embeddings exist |
| Co-occurrence | Related concepts | No |
| Dependency parsing | Candidate relations | No |
| Predicate extraction | Relationship types | Usually |
| Definition extraction | Concept definitions | Often |
| Contextual disambiguation | Homonym senses | Sometimes |

Co-occurrence is stored as observed association with provenance, never as
an `owl:ObjectProperty` fact. Dependency parses propose relations; the
ontology determines legal predicates and validation.

---

## 11. Vocabulary discovery and resolution

### 11.1 Vocabulary layer

Four distinct layers are maintained, never collapsed:

| Layer | Contents | Example |
|---|---|---|
| Vocabulary | Terms and lexical variants | Customer, client, account |
| Ontology | Classes, properties, axioms | Customer subclass of Person |
| Instances | Real-world entities and facts | Acme is a customer |
| Evidence | Observations and provenance | CRM record, email, document |

The term `Customer` can exist simultaneously as a discovered lexical term,
a proposed class, an accepted OWL class, and a classification applied to
instances. Those are different states.

### 11.2 Term model

```rust
pub struct TermDefinition {
    pub id: String,
    pub canonical_label: String,
    pub labels: Vec<Label>,
    pub variants: Vec<String>,
    pub definitions: Vec<String>,
    pub semantic_type: Option<TermCategory>,
    pub frequency: u64,
    pub confidence: f32,
    pub evidence: Vec<EvidenceRef>,
}

pub struct Label {
    pub value: String,
    pub language: Option<String>,
    pub kind: LabelKind,
}

pub enum LabelKind {
    Preferred,
    Alternative,
    Abbreviation,
    Synonym,
    FormerName,
}

pub enum TermCategory {
    EntityType,
    RelationshipType,
    Attribute,
    EventType,
    Process,
    Role,
    Measurement,
    AbstractConcept,
    Unknown,
}
```

### 11.3 Discovery pipeline

1. **Input extraction**: noun phrases, named entities, abbreviations,
   technical expressions, predicates, recurring phrases.
2. **Normalization**: lemmatization, case normalization, language
   detection, acronym expansion, spelling normalization.
3. **Candidate aggregation**: lexical matches, contextual embeddings,
   co-occurrence, source metadata.
4. **Concept disambiguation**: homonyms, synonyms, related concepts,
   instances vs generic terms.
5. **Canonical vocabulary**: stable concept IDs preserving all variants
   and evidence.

Multiple discoverers combine through a `VocabularyMerger`. Term
extraction and concept identification remain separate: one surface form
(`Apple`) may map to multiple concepts; one concept may have many surface
forms.

### 11.4 Term resolution

```rust
pub enum TermRelation {
    ExactSynonym,
    NearSynonym,
    BroaderThan,
    NarrowerThan,
    RelatedTo,
    AcronymOf,
    TranslationOf,
    HomonymOf,
}
```

Resolution methods include exact normalized matching, synonym dictionaries,
WordNet synsets, embedding similarity, contextual similarity, existing
ontology lookup, and LLM disambiguation. `NearSynonym` never auto-merges
into `ExactSynonym`. In CRM, `Account` and `Customer` may overlap without
being identical; destructive merges are rejected.

---

## 12. Taxonomy construction

### 12.1 Taxonomy vs ontology

Taxonomy (`is-a` hierarchy):

```text
Manufacturer is-a Organization
```

Ontology (hierarchy plus properties, constraints, formal relations):

```text
Manufacturer is-a Organization
Manufacturer manufactures some Product
Product manufactured_by some Manufacturer
Manufacturer has headquarters some Location
```

The taxonomy builder produces candidate hierarchies; it does not generate
the full ontology.

It must not confuse `is-a` with `part-of`, `has-role`, `related-to`,
`causes`, or `participates-in`.

### 12.2 Inference sources

| Method | Example |
|---|---|
| Lexical hierarchy | Vehicle → Motor vehicle |
| Definition analysis | A manufacturer is an organization that manufactures products |
| Distributional similarity | Similar contextual usage |
| Relation extraction | X is a type of Y |
| Existing ontologies | WordNet, schema.org, DOLCE |

Distributional inclusion is primary non-LLM evidence: if contexts of
`Manufacturer` are largely covered by contexts of `Organization`, that
supports narrower-than. Hypernym patterns (`X is a type of Y`, `Y includes
several types of X`) provide candidates.

### 12.3 Builder model

```rust
pub struct TaxonomyEdge {
    pub child: String,
    pub parent: String,
    pub confidence: f32,
    pub evidence: Vec<EvidenceRef>,
}
```

Builders include lexical, statistical, embedding-hierarchical-clustering,
definition-based, LLM-assisted, and a merger that resolves conflicting
parents and detects cycles. Taxonomies may be DAGs: multiple inheritance
is legitimate (e.g., `MedicalDeviceManufacturer` as both `Manufacturer`
and `HealthcareIndustryOrganization`).

Proposals compile to `skos:Concept` / `skos:ConceptScheme` candidates and
enter SKOS governance before commitment.

---

## 13. Ontology construction

### 13.1 Ontology IR

An intermediate Ontology IR independent of OWL serialization allows
building, validation, comparison, and modification before RDF commit.

```rust
pub struct OntologyIr {
    pub id: String,
    pub version: String,
    pub terms: Vec<TermDefinition>,
    pub classes: Vec<ClassDefinition>,
    pub properties: Vec<PropertyDefinition>,
    pub axioms: Vec<OntologyAxiom>,
    pub mappings: Vec<OntologyMapping>,
}

pub struct ClassDefinition {
    pub id: String,
    pub labels: Vec<Label>,
    pub parents: Vec<String>,
    pub descriptions: Vec<String>,
}

pub struct PropertyDefinition {
    pub id: String,
    pub kind: PropertyKind,
    pub domain: Vec<String>,
    pub range: Vec<String>,
    pub characteristics: Vec<PropertyCharacteristic>,
}

pub enum PropertyKind { Object, Datatype, Annotation }

pub enum PropertyCharacteristic {
    Functional, InverseFunctional, Transitive, Symmetric,
    Asymmetric, Reflexive, Irreflexive,
}

pub enum ClassExpression {
    Named(String),
    Intersection(Vec<ClassExpression>),
    Union(Vec<ClassExpression>),
    Complement(Box<ClassExpression>),
    Restriction { property: String, kind: RestrictionKind },
}

pub enum RestrictionKind {
    SomeValuesFrom(Box<ClassExpression>),
    AllValuesFrom(Box<ClassExpression>),
    HasValue(RdfValue),
    MinCardinality(u32),
    MaxCardinality(u32),
    ExactCardinality(u32),
}

pub enum OntologyAxiom {
    SubClassOf(ClassExpression, ClassExpression),
    EquivalentClasses(Vec<ClassExpression>),
    DisjointClasses(Vec<ClassExpression>),
    SubPropertyOf(String, String),
    EquivalentProperties(Vec<String>),
    InverseProperties(String, String),
    Domain(String, ClassExpression),
    Range(String, ClassExpression),
    PropertyCharacteristic(String, PropertyCharacteristic),
    SameIndividual(Vec<String>),
    DifferentIndividuals(Vec<String>),
}
```

The IR preserves OWL 2 DL expressivity (property chains, qualified
cardinality, keys, datatype definitions, annotation axioms, negative
property assertions) even when automatic builders initially cover a
subset.

### 13.2 Induction process

Consumes canonical vocabulary, taxonomies, relationship candidates,
definitions, existing mappings, domain constraints, and competency
questions. Produces versioned ontology IR serialized to OWL/RDF.

- **Candidate classes**: entity types, events, roles, processes, abstract
  concepts.
- **Candidate properties**: subject-predicate-object patterns; object vs
  datatype determination.
- **Domain/range inference**: observed instances and evidence as hypotheses,
  not proofs. Multiple domains/ranges permitted; OWL conjunction semantics
  documented, not hidden.
- **Axiom construction**: subclass, equivalence, disjointness, cardinality,
  restrictions, characteristics.
- **Formal validation**: consistency, satisfiability, SHACL, competency
  questions.
- **Versioned proposal**: immutable candidate for approval or controlled
  deployment.

OWL expresses logical semantics; SHACL expresses data-quality
requirements. Observed cardinality never auto-converts to OWL cardinality
(e.g., one observed email does not imply max-one).

Example SHACL (separate from OWL axioms):

```turtle
:OrganizationShape
    a sh:NodeShape ;
    sh:targetClass :Organization ;
    sh:property [
        sh:path :legalName ;
        sh:datatype xsd:string ;
        sh:minCount 1 ;
    ] .
```

### 13.3 Competency questions

Every generated ontology ships executable competency questions:

- Which companies manufacture products?
- Which people manage projects?
- Which customers purchased a product?
- Which employees belong to multiple departments?
- Which projects are delayed?

Translated to SPARQL or the internal query-operation IR. If the ontology
cannot express or answer its competency questions, construction is
incomplete. This deterministically tests GraphRAG utility, not just OWL
validity.

### 13.4 Alignment

Alignment is independent of induction and prefers reuse over invention.
Sources include DOLCE, Gist, FIBO, Schema.org, PROV-O, SKOS, FOAF,
OWL-Time, QUDT, plus local repositories, snapshots, versioned packages,
SPARQL endpoints, label indexes, and lookup services.

```rust
pub struct OntologyMapping {
    pub source: String,
    pub target: String,
    pub relation: MappingRelation,
    pub confidence: f32,
    pub evidence: Vec<EvidenceRef>,
    pub status: MappingStatus,
}

pub enum MappingRelation {
    EquivalentClass, SubClassOf, SuperClassOf,
    EquivalentProperty, SubPropertyOf,
    ExactMatch, CloseMatch, RelatedMatch,
}

pub enum MappingStatus { Candidate, Accepted, Rejected, Deprecated }
```

RDF mapping:

| Mapping | Representation |
|---|---|
| Equivalent classes | `owl:equivalentClass` |
| Equivalent properties | `owl:equivalentProperty` |
| Subclass | `rdfs:subClassOf` |
| Subproperty | `rdfs:subPropertyOf` |
| Exact lexical match | `skos:exactMatch` |
| Close lexical match | `skos:closeMatch` |
| Related | `skos:relatedMatch` |

`skos:exactMatch` is not `owl:equivalentClass`. Alignment combines exact
URI/label, synonym/lexical, definition similarity, structural similarity,
domain/range compatibility, instance overlap, embedding similarity, and
LLM disambiguation. Structure gates acceptance: high embedding similarity
with incompatible parents or restrictions does not map.

### 13.5 Governance

- Proposals versioned immutably; acceptance explicit per mapping and axiom.
- SHACL plus consistency/satisfiability checks gate commit.
- Competency questions gate usefulness.
- Versions recorded through existing ontology-version mechanics; diffs
  inspectable via lineage.

---

## 14. Instance and relationship engineering

### 14.1 Instance model

```rust
pub struct InstanceView {
    pub id: String,
    pub types: Vec<String>,
    pub properties: Vec<InstanceProperty>,
    pub provenance: Vec<EvidenceRef>,
    pub status: InstanceStatus,
}

pub enum InstanceStatus { Active, Deprecated, Merged, Deleted }
```

Identity is stable independent of labels:

```text
Instance ID: entity:company:1234
Type: Organization, Manufacturer
Properties:
  legalName = "Acme Corporation"
  headquarters = entity:location:5678
  manufactures = entity:product:9876
```

References remain typed relationships, never embedded strings. Existing
`NewInstance`, `InstancePatch`, `InstanceQuery`, `Relationship`, and CRUD
commands are reused.

### 14.2 Relationship model

Relationships are first-class, not mere attributes:

```text
Alice works_for Acme
  start_date = 2023-01-01
  employment_type = full_time
  source = CRM
  confidence = 0.98
```

RDF uses qualified relationship nodes, RDF-star-style annotations, or
statement/provenance graphs. Export to plain triples never silently drops
qualifiers; it either preserves them structurally or reports the loss.

### 14.3 Entity resolution and deduplication

An independent resolver determines whether surface variants co-refer:

```text
Acme Corporation / ACME Corp. / Acme / Acme Inc.
```

Outcomes:

- `Existing { id, confidence }`
- `New { proposed_id }`
- `Ambiguous { candidates }`
- `NeedsReview { reason }`

Signals include normalized labels, synonyms, embeddings, structural
compatibility, temporal overlap, source reliability, and instance overlap.
Ambiguous merges never auto-commit; they produce review tasks with
evidence.

### 14.4 Knowledge processing

- **Normalization**: case, units, dates, identifiers, language tags.
- **Ontology mapping**: candidate predicates to declared OWL properties
  with domain/range checks.
- **Validation**: SHACL, OWL consistency, custom rules.
- **Deduplication**: deterministic keys plus probabilistic resolution.
- **Confidence assignment**: per-fact scores with derivation.
- **Contradiction detection**: conflicting assertions quarantined with
  policy (see §15), never silently overwritten.
- **Provenance preservation**: source, segment, extraction, run, axiom.
- **Commit**: validated candidates move from proposal graphs to
  authoritative graphs transactionally.

---

## 15. Knowledge maintenance

### 15.1 Temporal knowledge

Facts carry valid time and observation time where known:

- A fact true in 2024 but not 2025 retains both versions with time bounds.
- Queries specify temporal constraints; answers interpret them explicitly.
- Newer facts do not delete older facts; they supersede for applicable
  windows with lineage.

### 15.2 Contradictions

Conflicting source assertions are first-class:

- Stored with provenance, confidence, and observation time.
- Resolution follows explicit policy (prefer newer, prefer authoritative
  source, require human review, preserve both as disputed).
- Queries either filter by policy or surface the conflict with evidence.
  Confident single answers over unresolved contradictions fail verification.

### 15.3 Confidence and uncertainty

- Every candidate and derived fact carries confidence and derivation.
- Confidence propagates through inference with declared combinators, never
  hidden averaging.
- Low-confidence facts remain queryable with thresholds; they are not
  silently promoted.

### 15.4 Retirement

- `Deprecated`, `Merged`, `Deleted` states preserve history.
- Merges link successor identities; deletes retain tombstones with reason,
  run, and provenance.
- History and diff (`data lineage`, `data history`, `data diff`) reconstruct
  any prior version from immutable runs.

---

## 16. Indexing projections

### 16.1 Principle

The ontology and instance database are canonical. Each GraphRAG algorithm
gets specialized projections and indexes derived from that canonical
knowledge, without requiring re-extraction to experiment with retrieval.

One document set can produce:

- Original chunks.
- RDF triples.
- Entity and relation embeddings.
- Provenance records.
- Community summaries.
- RAPTOR-style hierarchies.

### 16.2 Indexer abstraction

```rust
pub trait Indexer: Send + Sync {
    async fn index(&self, input: IndexInput, ctx: &IndexContext) -> Result<IndexOutput>;
    async fn update(&self, change: IndexChange, ctx: &IndexContext) -> Result<IndexOutput>;
    async fn delete(&self, id: &str, ctx: &IndexContext) -> Result<()>;
}
```

Index operations include entity/relation extraction, embedding generation,
community construction, hierarchical clustering, graph construction, chunk
linking, and ontology alignment. Implementations declare which structures
they support; no indexer implements every object type.

### 16.3 Projection catalog

| Projection | Serves | Contents |
|---|---|---|
| Vector (chunks, entities, relations) | Semantic search | Embeddings + stable IDs |
| Lexical (BM25 / trigram) | Keyword search | Token indexes + labels/notations |
| RDF / SPARQL | Exact graph queries | Quads + entailment closures |
| Graph adjacency | Traversal, PPR, shortest path | Compact adjacency + weights |
| Community | Global summarization | Leiden communities + summaries |
| Tree / hierarchy | RAPTOR-style retrieval | Recursive clusters + summaries |
| Chunk graph | KG²RAG-style expansion | Chunk nodes + entity links |
| Passage link | HippoRAG-style association | Passages + entity edges |
| Temporal | Time-windowed queries | Valid/observation indexes |
| Provenance | Support tracing | Derivation edges |

Vector storage is pluggable (`EmbeddingProvider` + `VectorIndex`);
RDF remains in Oxigraph. Only metadata lives in RDF; vectors never
serialize as literals.

### 16.4 Incremental maintenance

- Content-addressed inputs; unchanged artifacts reused.
- Dependency invalidation: ontology change invalidates dependent
  projections explicitly, not globally.
- Checkpoints and partial completion for long builds.
- Background jobs for `embedBatch`, `rdfImport`/`rdfExport`,
  `externalImport`/`externalSync`, and projection rebuilds.

---

## 17. Universal evidence model

### 17.1 Why not Graph-as-universal

RAG operates on RDF graphs, property graphs, chunk collections, trees,
communities, tables, logical expressions, and connected subgraphs.
Forcing all into triples loses structure. The framework uses a common
evidence model with typed structural payloads.

### 17.2 Core types

```rust
pub type Score = f32;
pub type TokenCount = u32;

pub struct QueryRequest {
    pub id: String,
    pub text: String,
    pub constraints: QueryConstraints,
    pub intent: Option<QueryIntent>,
}

pub enum QueryIntent {
    Local, MultiHop, Global, Analytical, Logical, Comparative, Exploratory,
}

pub struct Candidate {
    pub id: String,
    pub score: Score,
    pub kind: CandidateKind,
    pub source: Option<String>,
}

pub enum CandidateKind {
    Node, Edge, Chunk, Document, Community, TreeNode, Record, LogicalFact,
}
```

### 17.3 Evidence set

```rust
pub struct EvidenceSet {
    pub items: Vec<Evidence>,
    pub relations: Vec<EvidenceRelation>,
    pub metadata: Metadata,
}

pub struct Evidence {
    pub id: String,
    pub content: EvidenceContent,
    pub score: Option<Score>,
    pub provenance: Vec<Provenance>,
    pub metadata: Metadata,
}

pub enum EvidenceContent {
    Text(String),
    Triple(RdfTriple),
    Record(serde_json::Value),
    TreeNode(TreeNodeView),
    LogicalForm(LogicalForm),
    Summary(String),
}

pub struct EvidenceRelation {
    pub source: String,
    pub target: String,
    pub relation: RelationKind,
}

pub enum RelationKind {
    Supports, DerivedFrom, ConnectedTo, Contains, Summarizes, Contradicts,
}

pub struct Provenance {
    pub source_id: String,
    pub document_uri: Option<String>,
    pub location: Option<String>,
    pub derived_from: Vec<String>,
}
```

- `Triple` preserves RDF semantics including graph and statement ID when
  the source is RDF.
- `TreeNode` preserves hierarchy when the source is RAPTOR-like.
- `EvidenceRelation` relates retrieved items; it does not replace the
  knowledge graph.
- Identity is an immutable ID pointing to record, triple, document, or
  tree node. Never a hash of rendered text: identical lexical triples with
  different provenance or graphs are distinct.
- Scores retain kind and provenance; fusion never overwrites raw signals.

```rust
pub enum ScoreKind {
    Similarity, Relevance, Propagation, Confidence, Prize, Cost,
}
```

---

## 18. Abstract component interfaces

Seven primary traits: `KnowledgeStore`, `Retriever`, `Ranker`,
`Reasoner`, `Organizer`, `ContextRenderer`, `Generator` (18.1-18.7).
Everything else in 18.8 is a supporting capability or the single
agentstream adapter — not a second family of model traits.

### 18.1 KnowledgeStore

```rust
pub trait KnowledgeStore: Send + Sync {
    async fn get(&self, id: &str) -> Result<Option<KnowledgeObject>>;
    async fn query(&self, query: StoreQuery) -> Result<Vec<KnowledgeObject>>;
    async fn put(&self, objects: Vec<KnowledgeObject>) -> Result<()>;
}

pub enum KnowledgeObject {
    Node(NodeView), Edge(EdgeView), Chunk(ChunkView),
    Document(DocumentView), Community(CommunityView),
    TreeNode(TreeNodeView), Record(serde_json::Value), Fact(FactView),
}
```

Capability declarations state which object types a store supports. RDF
stores additionally expose:

```rust
pub trait RdfStoreExt: KnowledgeStore {
    async fn triples(&self, pattern: TriplePattern, limit: usize) -> Result<Vec<RdfTriple>>;
    async fn sparql(&self, query: &str) -> Result<QueryResult>;
}
```

This keeps SPARQL/RDF specifics out of the general interface. Cubecast's
`RdfStore` remains the authoritative storage trait; adapters bridge it.

### 18.2 Retriever

```rust
pub trait Retriever: Send + Sync {
    async fn retrieve(&self, query: &QueryRequest, ctx: &RetrievalContext) -> Result<EvidenceSet>;
}
```

Returns evidence, never a finished prompt. Implementations include vector,
RDF/SPARQL, traversal, PPR, PCST, community, tree, and hybrid retrieval.

### 18.3 Ranker

```rust
pub trait Ranker: Send + Sync {
    async fn rank(&self, query: &QueryRequest, evidence: EvidenceSet, ctx: &RetrievalContext) -> Result<EvidenceSet>;
}
```

Vector similarity, cross-encoder, PPR propagation, BM25, learned scorer,
rule-based, fusion. PPR may serve as retriever or ranker; the framework
allows either.

### 18.4 Reasoner

```rust
pub trait Reasoner: Send + Sync {
    async fn reason(&self, query: &QueryRequest, evidence: EvidenceSet, ctx: &ReasoningContext) -> Result<ReasoningOutput>;
}

pub struct ReasoningOutput {
    pub evidence: EvidenceSet,
    pub derived_facts: Vec<FactView>,
    pub unresolved: Vec<LogicalForm>,
    pub explanations: Vec<Explanation>,
}
```

RDF/OWL entailment, Datalog, description logic, rule engines, SQL,
logical-form execution, temporal reasoning, LLM-assisted reasoning.
Derived facts name supports and rules.

### 18.5 Organizer

```rust
pub trait Organizer: Send + Sync {
    async fn organize(&self, query: &QueryRequest, evidence: EvidenceSet, ctx: &RetrievalContext) -> Result<EvidenceSet>;
}
```

PCST extraction, connected components, community grouping, RAPTOR
selection, chunk ordering, path construction. Ranking decides relevance;
organization decides coherence. Individually high-scoring nodes may not
form a coherent answer; G-Retriever motivates the split.

### 18.6 ContextRenderer

Transforms structured evidence into LLM-ready form. First-class, never
buried in retrieval.

```rust
pub trait ContextRenderer: Send + Sync {
    async fn render(&self, evidence: &EvidenceSet, ctx: &RenderContext) -> Result<RenderedContext>;
}

pub struct RenderedContext {
    pub content: String,
    pub token_count: TokenCount,
    pub citations: Vec<Citation>,
    pub evidence_ids: Vec<String>,
}
```

RDF, labeled-edge, JSON, table, tree, community, chunk, and logical
renderers. Same evidence renders many ways without re-retrieval, enabling
evaluation of input formats.

### 18.7 Generator (unary + streaming)

```rust
pub trait Generator: Send + Sync {
    async fn generate(&self, query: &QueryRequest, context: &RenderedContext, ctx: &GenerationContext) -> Result<GenerationOutput>;
    async fn generate_stream(&self, query: &QueryRequest, context: &RenderedContext, ctx: &GenerationContext)
        -> Result<GenerationStream>;
}

pub struct GenerationOutput {
    pub answer: String,
    pub citations: Vec<Citation>,
    pub usage: TokenUsage,
    pub metadata: Metadata,
}

// Streaming path is mandatory, not optional. `generate` is defined as
// collect(`generate_stream`) plus verification; transports that need
// tokens-early (HTTP SSE, MCP streaming, CLI `--stream`) call
// `generate_stream` directly over the same budgets and citations.
pub struct GenerationStream {
    pub chunks: std::pin::Pin<Box<dyn tokio_stream::Stream<Item = Result<agentstream::backends::BackendChunk>> + Send>>,
    pub citations: Vec<Citation>,
    pub evidence_ids: Vec<String>,
}
```

Normal LLM generation, structured JSON, constrained decoding, and
deterministic answers. Deterministic generation (templates over verified
bindings) requires no model and its `generate_stream` yields one final
`BackendChunk`-shaped text delta followed by end-of-stream so callers
never branch on LLM-vs-template.

Streaming rules:

- Unary = collect stream. The adapter builds one `BackendRequest` from
  `RenderedContext` + `GenerationContext` (model, system prompt id,
  `max_tokens`, `temperature`, `output_schema` for JSON, `tools` for
  tool use, `stream = true`) and calls
  `LLMBackend::stream_complete(request, abort)`. Each yielded
  `BackendChunk { delta, thinking_delta, tool_call_delta, usage_so_far }`
  is forwarded; the final accumulated text + `tool_calls` +
  `parsed_data` + `usage` become `GenerationOutput`.
- Conversational turns use a fresh `AgentStream` per call
  (`AgentStream::new(AgentConfig::new(model, max_tokens), backend)` +
  `send_streaming(..)`); single-shot structured calls use
  `backend.stream_complete(..)` directly. `AgentStream` history is never
  shared across runs or stages.
- Cancellation and budgets flow through agentstream's abort signal:
  `GenerationContext` carries run/stage ids, token budget, timeout, and
  an abort handle; dropping the stream drops the LLM call; partial text
  is never committed as an answer without verification (see 26).
- `usage` (tokens/cost/latency from the terminal `BackendChunk` /
  `BackendResponse::usage`) is recorded on the run; secrets never are.

### 18.8 Supporting capabilities (agentstream verbatim, no parallel traits)

All language-model traffic goes through the `agentstream` crate
(`~/Scripts/agentstream`, `agentstream` v2.0.0, pinned). Cubecast defines
no `CompletionRequest` / `Completion`, no `Embedder`, no `LanguageModel`
trait of its own, and depends on no provider SDK:

- Embeddings reuse `ontology-embedding::EmbeddingProvider::embed`
  (`&[String] -> Vec<Vec<f32>>`) and `VectorIndex`. GraphRAG adds chunk,
  relation, community, and tree embedding *inputs* behind the same
  traits, never a new `Embedder` trait.
- Completions go through exactly one adapter type below. Components that
  need a model hold `AgentStreamLanguageModel`, never a provider SDK
  type and never a second trait object.
- agentstream vocabulary is reused verbatim, not wrapped:
  `BackendRequest { messages, model, system, max_tokens, temperature,
  stream, output_schema, output_schema_name, output_schema_checksum,
  tools }` -> `BackendResponse { text, finish_reason, usage, thinking,
  tool_calls, parsed_data }`, streamed as `BackendChunk` deltas;
  `AgentConfig::new(model, max_tokens).with_temperature(..)` carries
  per-call defaults; `BackendFactory::openai_from_env(120)` /
  `openai_explicit(..)` / `openai_config(..)` build the standard backend;
  message / context / `Tool` / event-log types are used as-is.
- agentstream event log is a transport detail, not the run record: the
  authoritative history is the cubecast `Run` (see 29). Adapters may keep
  agentstream's per-call log for debugging but must reference it by id;
  they never duplicate run provenance into it or vice versa.

```rust
// Sole LLM adapter. `connection` is cloned from `Cubecast`; `None`
// backend inside it means LLM-disabled (see 18.9).
#[derive(Clone)]
pub struct AgentStreamLanguageModel {
    pub connection: LlmConnection,
}

impl AgentStreamLanguageModel {
    pub async fn complete(&self, request: agentstream::backends::BackendRequest,
        abort: &agentstream::backends::AbortSignal) -> Result<agentstream::backends::BackendResponse>;
    pub async fn stream_complete(&self, request: agentstream::backends::BackendRequest,
        abort: &agentstream::backends::AbortSignal)
        -> Result<std::pin::Pin<Box<dyn tokio_stream::Stream<Item = Result<agentstream::backends::BackendChunk>> + Send>>>;
    pub fn fresh_conversation(&self, max_tokens: u32) -> Result<agentstream::AgentStream>;
}

pub trait Tokenizer: Send + Sync {
    fn count(&self, text: &str) -> TokenCount;
}
// Local token counting only (budget enforcement before any LLM call).
// Never an LLM call itself; provider-exact counts come from
// `BackendResponse::usage` after the fact.

pub trait GraphView: Send + Sync {
    fn nodes(&self) -> Box<dyn Iterator<Item = NodeView> + '_>;
    fn edges(&self, node: &str) -> Box<dyn Iterator<Item = EdgeView> + '_>;
}

pub trait GraphAlgorithm: Send + Sync {
    async fn execute(&self, graph: &dyn GraphView, seeds: &[Candidate], config: &AlgorithmConfig) -> Result<Vec<Candidate>>;
}
```

No per-model-family traits. Providers are agentstream backends behind
`Arc<dyn LLMBackend>`. Algorithms operate on `GraphView`, not concrete
databases; an RDF adapter exposes Oxigraph through `GraphView` while
preserving statement IDs and provenance.

### 18.9 LlmConnection: one struct + origin flag

One struct owns every LLM decision — no payload-carrying enum. It lives
beside `Cubecast` / `ApplicationService` under the `llm` feature and is
disabled unless the operator or embedding program opts in.

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LlmOrigin { Disabled, Internal, External }
// Origin only: where the handle came from. Never matched for behavior
// except diagnostics and precedence (`External` overrides `[llm]`).

#[derive(Clone)]
pub struct LlmConnection {
    pub backend: Option<std::sync::Arc<dyn agentstream::backends::LLMBackend>>,
    pub model: String,
    pub max_tokens: u32,
    pub temperature: f32,
    pub origin: LlmOrigin,
}

impl LlmConnection {
    pub fn disabled() -> Self;
    pub fn is_enabled(&self) -> bool { self.backend.is_some() }
}
// `is_enabled()` (i.e. `backend.is_some()`) is the only behavior gate.
// `origin` is metadata: `Internal` means built by cubecast from `[llm]`
// via `BackendFactory`; `External` means injected via `with_llm_backend`.
```

Rules:

- Default is `LlmConnection::disabled()` (`backend: None`,
  `origin: Disabled`). All LLM-backed adapters
  (`AgentStreamLanguageModel`, LLM-assisted `Reasoner`, LLM `Generator`,
  LLM-assisted builders, LLM-as-judge scorers) return `Error::Unavailable`
  / fall back to deterministic behavior when `!is_enabled()`. No env var
  is read, no network call is made, no key is required.
- Optional internal connection: enabled only by explicit `[llm]` config
  (`enabled = true`, `model`, credentials by handle/env). Construction uses
  `BackendFactory::openai_from_env`, `openai_explicit`, or `openai_config`.
  The resolved backend plus model/defaults become an `LlmConnection`
  with `origin: Internal`, cloned into every per-operation
  `AgentStreamLanguageModel`.
- Consumer-injected instance: the embedding program builds any
  `Arc<dyn LLMBackend>` (OpenAI-compatible, mock, custom `LLMBackend`
  impl, DSPy/logging wrappers) and passes it with
  `Cubecast::with_llm_backend(backend, model)` plus optional
  `Cubecast::with_llm_defaults(max_tokens, temperature)`. This stores an
  `LlmConnection` with `origin: External` and overrides any `[llm]`
  config. The consumer retains ownership of keys, base URLs, timeouts,
  and backend lifecycle; cubecast only clones the `Arc`.
- No global singleton. The struct lives on `Cubecast` /
  `ApplicationService` and is cloned per `Command` execution, per DAG
  stage, and per run. Forked runs share the `Arc`, never a mutable
  `AgentStream`: each LLM turn constructs a short-lived `AgentStream`
  (`AgentStream::new(AgentConfig::new(model, max_tokens), backend.clone())`
  + `set_system(..)` + `send(..)` / `send_messages(..)` /
  `send_streaming(..)`) or calls `backend.complete` /
  `backend.stream_complete(BackendRequest { stream, .. }, abort)` directly.
- Structured output always sets `output_schema` (+ name/checksum) on
  `BackendRequest` and reads `parsed_data`; free-text verbalization uses
  plain `messages` + `system`. Tool use passes `agentstream::tools::Tool`
  definitions and reads `tool_calls`. Streaming sets `stream: true` and
  consumes `BackendChunk`s (see 18.7).
- Budgets and provenance: every LLM call carries model id, token budget,
  temperature, system prompt id, and run/stage ids into the run record;
  `BackendResponse::usage` / terminal-chunk usage (tokens/cost/latency)
  is recorded. Secrets (API keys, base URLs) are referenced by handle
  only and never written to runs, artifacts, logs, or evidence.
- Transports (CLI/HTTP/MCP) never accept raw keys. They accept model,
  budget, and temperature overrides within the active connection; key/base-URL
  provisioning stays in server config or the injected handle.

---

## 19. Retrieval operators catalog

Each operator declares inputs, outputs, preconditions, cost, and
determinism. Small decision models select among them; deterministic code
executes them.

### 19.1 Lookup and lexical

- **ExactLookup**: identifier or IRI resolution. Deterministic, cheapest.
- **TypeLookup**: instances of a class with taxonomy expansion.
- **LexicalSearch**: BM25 / trigram over labels, notations, chunk text.
- **EntityVectorSearch**: embedding nearest-neighbors over entities.
- **ChunkVectorSearch**: embedding search over segments.
- **HybridSeedSearch**: weighted fusion of lexical + vector seeds.

### 19.2 RDF and symbolic

- **DirectTripleLookup**: single triple pattern against RDF store.
- **SparqlRetriever**: arbitrary SPARQL 1.1 with graph scoping.
- **LabelResolution**: URI/label mapping with synonym and language handling.
- **OntologyAwareExpansion**: subclass, subproperty, domain/range, inverse,
  and equivalence expansion under an entailment profile.
- **LogicalFormExecutor**: executes `LogicalForm` (conjunction,
  disjunction, negation, existential, triple patterns, comparisons,
  aggregates) without LLM reasoning over text.

```rust
pub enum LogicalForm {
    And(Vec<LogicalForm>),
    Or(Vec<LogicalForm>),
    Not(Box<LogicalForm>),
    Exists { variable: String, condition: Box<LogicalForm> },
    TriplePattern(TriplePattern),
    Compare { left: Box<LogicalForm>, op: CompareOp, right: Box<LogicalForm> },
}
```

### 19.3 Graph traversal

- **NeighborhoodExpansion (BFS)**: `(s, *, *)` general entity information.
- **MetaPathWalk**: `(s, p, *)` typed relation traversal.
- **ShortestPath / TopKShortestPath**: `(s, *, o)` relationship discovery.
- **ConstrainedShortestPath**: `(s, p, o)` verification under constraints.
- **BoundedMultiHop**: configurable depth, direction, predicate allowlists,
  cycle handling, dead-end detection.
- **PPR (Personalized PageRank)**: associative propagation from seeds;
  supports weighted/directed graphs; HippoRAG-style passage integration as
  configuration, not fork.
- **PCST (Prize-Collecting Steiner Tree)**: compact relevant subgraph
  selection from node prizes and edge costs.

```rust
pub struct PprConfig {
    pub damping: f32,
    pub max_iterations: usize,
    pub tolerance: f32,
    pub top_k: usize,
}

pub struct PcstConfig {
    pub node_prize_weight: f32,
    pub edge_cost_weight: f32,
    pub max_nodes: usize,
    pub max_edges: usize,
}
```

### 19.4 Community, hierarchy, and document structures

- **CommunityRetriever / CommunitySummaryRetriever**: Leiden-style
  communities and precomputed summaries for global questions.
- **MapReduceOrganizer**: community-level map-reduce synthesis boundaries.
- **TreeRetriever / TreeOrganizer**: RAPTOR-style recursive cluster search
  and context organization.
- **ChunkGraphExpansion**: KG²RAG-style graph-guided chunk expansion;
  final context is original document evidence.
- **PassageRanker**: HippoRAG-style passage scoring from graph signals.

### 19.5 Specialized

- **TemporalQuery**: valid-time / observation-time filtering and
  supersession logic.
- **ProvenanceQuery**: support tracing, derivation chains, source filtering.
- **ContradictionQuery**: conflicting assertion surfacing with policy.
- **AggregationExecutor**: counts, groupings, comparisons over bindings
  with exact multiset semantics where SPARQL requires bags.
- **FusionRetriever**: weighted-score, reciprocal-rank, or max-score
  combination across branches with preserved raw signals.

```rust
pub struct FusionConfig {
    pub strategies: Vec<WeightedRetriever>,
    pub method: FusionMethod,
}

pub enum FusionMethod { WeightedScore, ReciprocalRank, MaxScore }
```

### 19.6 Operator selection guidance (taxonomy)

PolyG-style triple-shape taxonomy plus composition:

- `(s, *, *)` → neighborhood expansion.
- `(s, p, *)` → meta-path walks.
- `(s, *, o)` → top-k shortest paths.
- `(s, p, o)` → constrained shortest paths.
- `COMPOSED` → DAG of operators.
- `UNKNOWN` → abstain or hybrid with explicit uncertainty.

EA-GraphRAG-style routing precedes traversal: simple questions go to
vector/SQL/SPARQL; relational to traversal; multi-hop to planner; global
to community/hierarchy; uncertain to hybrid.

---

## 20. Decision layer

### 20.1 Model kinds

| Model | Responsibility | Example |
|---|---|---|
| Decision model | Choose next operation | PolyG-style classifier, EA-GraphRAG router |
| Retrieval model | Identify relevant regions | GSR-style relation-sequence predictor, GLM-RAG scorer |
| Extraction model | Convert text to typed facts | RAGU-style compact extractor, dependency parser |
| Language model | Interpret or verbalize | Compact instruct model, larger fallback |

The first three are narrow, trainable, and exactly evaluable. They do not
mimic general LLM reasoning.

### 20.2 Decisions as finite choices

```rust
pub enum RetrievalDecision {
    ExactLookup,
    LexicalSearch,
    SemanticSearch,
    DirectTripleLookup,
    TypeExpansion,
    ConstrainedTraversal,
    ShortestPath,
    Ppr,
    Pcst,
    CommunitySearch,
    HierarchicalSearch,
    TemporalQuery,
    ProvenanceQuery,
    Hybrid,
    Decompose,
    Abstain,
}
```

Training labels derive automatically: run all candidate strategies over
synthetic scenarios, measure recall, precision, latency, cost, and
validity, then label the best valid strategy. Invalid answers never win
for being fast.

Cost-sensitive objective with correctness gate:

```text
J(a) = λ1·E(a) + λ2·P(a) + λ3·C(a) + λ4·L(a)
Valid(a) = 1 iff semantic requirements satisfied, else 0
```

Baselines before learned models: rule-based policy, then gradient-boosted
trees / logistic regression on contextual features, then compact neural
classifiers (100–300M), then specialized relation/path predictors.

### 20.3 Contextual decision context

Decisions use question plus graph, ontology, index, and budget features,
not text alone:

```rust
pub struct DecisionContext {
    pub question_features: QuestionFeatures,
    pub ontology_features: OntologyFeatures,
    pub graph_features: GraphFeatures,
    pub index_features: IndexFeatures,
    pub budget: ResourceBudget,
}

pub struct QuestionFeatures {
    pub entity_count: u16,
    pub predicate_specificity: f32,
    pub expected_answer_type: AnswerType,
    pub hop_complexity: f32,
    pub has_comparison: bool,
    pub has_aggregation: bool,
    pub has_temporal_constraint: bool,
    pub requires_explanation: bool,
    pub ambiguity_score: f32,
}

pub struct GraphFeatures {
    pub estimated_degree: f32,
    pub relevant_class_count: u32,
    pub estimated_path_count: u64,
    pub graph_density: f32,
    pub component_count: u32,
    pub available_relation_types: u32,
}

pub struct Decision {
    pub strategy: RetrievalDecision,
    pub confidence: f32,
    pub expected_cost: f32,
    pub fallback: Option<RetrievalDecision>,
}
```

Decision context and outcome are recorded per run, creating training data
for the next router version.

### 20.4 Hierarchical decisions

Three stages, each independently testable:

1. **Query understanding**: small classifier / compact encoder for intent,
   entities, expected type, complexity, constraints.
2. **Strategy decision**: tree, boosting, or small network selecting
   algorithms and decomposition.
3. **Deterministic execution**: Rust operators, SPARQL, graph algorithms.
4. **Evidence verification**: independent validators and semantic oracle.
5. **Optional verbalization**: small LLM, larger only when needed.

A second decision follows retrieval: complete / expand / disambiguate /
decompose / abstain. This yields iterative retrieval without an autonomous
agent.

```text
Initial query → Decision → Traversal → Evidence assessment
  → Complete → Verify
  → Incomplete → Expand
  → Ambiguous → Resolve entities
  → Complex → Decompose
  → Unsupported → Abstain
```

### 20.5 No-LLM retrieval paths

GRIEVER-style hybrid index (passages + graph, partial-triple retrieval,
synonym expansion, iterative expansion, aggressive filtering) and
GraphRAG-Zero-style geometric graph-guided retrieval run with no online
LLM calls at sub-second latency. FastGraphRAG-style NLP extraction
(NLTK/spaCy noun phrases, co-occurrence) is a baseline, stored as observed
association, not semantic fact.

---

## 21. Contextual GraphRAG queries

### 21.1 Query as resource

```rust
pub struct GraphRagQuery {
    pub id: String,
    pub text: String,
    pub resolved_context: ResolvedContext,
    pub intent: Option<QueryIntent>,
    pub constraints: QueryConstraints,
    pub retrieval_policy: RetrievalPolicy,
    pub output_policy: OutputPolicy,
    pub environment_snapshot: EnvironmentSnapshot,
    pub call_stack_snapshot: Vec<ContextFrame>,
}

pub struct QueryConstraints {
    pub max_tokens: Option<u32>,
    pub max_results: Option<usize>,
    pub languages: Vec<String>,
    pub filters: Vec<Filter>,
}

pub struct RetrievalPolicy {
    pub strategies: Vec<RetrievalDecision>,
    pub fusion: FusionConfig,
    pub budgets: ResourceBudget,
    pub entailment: EntailmentProfile,
}

pub struct OutputPolicy {
    pub renderers: Vec<String>,
    pub require_citations: bool,
    pub allow_abstention: bool,
}
```

A query preserves question, scope, configuration, constraints, and history.
Re-running with saved snapshots reproduces scope.

### 21.2 Execution flow

```text
Question
  ↓
Context resolution
  ↓
Query analysis and decomposition
  ↓
Retrieval planning
  ├── Vector retrieval
  ├── Full-text retrieval
  ├── Entity retrieval
  ├── RDF pattern retrieval
  ├── Graph traversal
  └── Community retrieval
  ↓
Result merging
  ↓
Reranking
  ↓
Context expansion
  ↓
Evidence filtering
  ↓
Context assembly
  ↓
Optional generation
```

The engine operates against the resolved RDF dataset and graph scope.
Every result preserves source, document/segment, entity/relationship,
dataset/graph, provenance, confidence, and query context.

### 21.3 Query capability ladder

Each capability has explicit inputs, outputs, semantics, preconditions,
postconditions, and tests. Higher levels compose lower ones.

| Level | Capability | Example |
|---|---|---|
| 0 | Exact lookup | What is Acme's identifier? |
| 1 | Type lookup | Which entities are manufacturers? |
| 2 | Direct relation | What does Acme manufacture? |
| 3 | Filtered query | Which products after 2024? |
| 4 | Taxonomy expansion | Which organizations manufacture products? |
| 5 | Multi-hop traversal | Which customers use products made by Acme? |
| 6 | Conjunctive reasoning | Which manufacturers supply products used by customers in Europe? |
| 7 | Aggregation | How many customers per manufacturer? |
| 8 | Temporal reasoning | Which manufacturer supplied when the contract was active? |
| 9 | Provenance reasoning | Which sources support this answer? |
| 10 | Contradiction handling | Which claims about the supplier conflict? |
| 11 | Ontology-aware inference | Which relationships follow but are not asserted? |
| 12 | Complex GraphRAG | Explain the supplier network with supporting paths. |

Level completion requires families of cases: multiple paths, cycles,
dead ends, duplicate edges, missing intermediates, high-degree nodes,
ambiguity, and noise — not one exemplar.

### 21.4 CLI examples

```bash
cgraph query "Which CRM workflows depend on customer identity?"
cgraph query "Find identity dependencies" --application basenote --project voip
cgraph query "Find shared identity resources" --workspace acme
cgraph query "Find payment-related entities" --context uri:mm://domains/payments

cgraph query plan "Explain the payment architecture"
cgraph query run "Explain the payment architecture"
cgraph query results <query-id>
cgraph query evidence <query-id>
cgraph query explain <query-id>
```

`plan` exposes scope, strategies, constraints, and anticipated sources
before execution. `explain` exposes derivation, evidence, and verification.

---

## 22. Execution pipeline and DAG runtime

### 22.1 Stages

```rust
pub enum Stage {
    Retrieve(RetrieverId),
    Rank(RankerId),
    Organize(OrganizerId),
    Reason(ReasonerId),
    Render(RendererId),
    Generate(GeneratorId),
}
```

Typed stage I/O:

```rust
pub enum StageInput {
    Query(QueryRequest),
    Evidence(EvidenceSet),
    Rendered(RenderedContext),
    Reasoning(ReasoningOutput),
}

pub enum StageOutput {
    Evidence(EvidenceSet),
    Reasoning(ReasoningOutput),
    Rendered(RenderedContext),
    Generated(GenerationOutput),
}
```

The orchestrator validates component I/O compatibility.

### 22.2 DAG execution

Linear pipelines cannot express parallel retrieval with fusion. The
runtime is a directed acyclic graph:

```rust
pub struct RagPlan {
    pub nodes: Vec<PlanNode>,
    pub outputs: Vec<NodeId>,
}

pub struct PlanNode {
    pub id: NodeId,
    pub component: ComponentId,
    pub inputs: Vec<NodeId>,
    pub config: serde_json::Value,
}
```

Example DAG:

```text
Query planner → Vector search ─┐
              → SPARQL ─────────┼→ Fusion → PCST/rerank → Reasoning → Render → LLM
              → PPR ────────────┘
              → BM25 ───────────┘
```

The orchestrator:

- Validates graph and component I/O types.
- Detects cycles.
- Executes independent nodes concurrently.
- Passes outputs to dependents.
- Enforces resource and token budgets.
- Preserves evidence identity across branches.
- Supports cancellation and partial failures.
- Remains deterministic in semantics even with nondeterministic LLMs.

Example compositions ( TrustGraph, HippoRAG 2, KAG, LightRAG, Microsoft
GraphRAG, G-Retriever, KG²RAG, RAPTOR ) are configurations of these
operators, not separate traits. Integration crates hold configurations and
algorithm parameters, not forks of data layers.

### 22.3 Ingestion pipeline

```rust
pub trait Transform<I, O>: Send + Sync {
    async fn execute(&self, input: I, ctx: &IndexContext) -> Result<O>;
}
```

Conceptual indexing flow:

```text
Document → Chunking → Extraction → Normalization
  → Embedding / KG construction / Hierarchical clustering / Community detection
  → Index persistence
```

Transformations are typed with explicit input/output contracts:

```text
pdf.extract, html.to_markdown, document.segment, text.extract_entities,
knowledge.normalize, knowledge.resolve, rdf.validate, vector.index
```

Pipelines support typed I/O, fan-out/fan-in, context inheritance and
overrides, resource bindings, conditional execution, checkpoints,
incremental processing, retry/failure handling, artifact caching,
dependency invalidation, partial completion, provenance, and lineage.
Each stage may push a call-stack frame narrowing scope.

Example dataflow:

```text
Ingest → Convert (Markdown, Metadata) → Segment → Extract
(Entities, Relationships, Claims) → Normalize → Resolve → Validate
→ Commit (Entity graph, Relationship graph, Claim graph)
```

---

## 23. Ranking, organizing, and fusion

- Ranking is independently composable from retrieval.
- Organization (coherence) is independent from ranking (relevance).
- Fusion preserves raw scores and their kinds; combined scores are new
  values with derivation, never overwrites.
- Cross-encoder edge selection may run per hop, not only after full
  expansion.
- PCST, connected components, community grouping, tree selection, chunk
  ordering, and path construction are organizers.
- Budget-aware fusion: latency, token, and cost budgets influence strategy
  weights, never validity.

---

## 24. Reasoning

### 24.1 Entailment profiles

Every query and scenario declares an entailment profile:

```rust
pub struct EntailmentProfile {
    pub rdfs: bool,
    pub owl_profile: OwlProfile,
    pub rules: Vec<String>,
    pub temporal: bool,
    pub provenance_aware: bool,
}

pub enum OwlProfile { None, RDFS, OWL2_RL, OWL2_QL, OWL2_EL, OWL2_DL }
```

Reference semantics come from a trusted SPARQL engine, separate OWL
reasoner for the chosen profile, deterministic temporal/provenance
reference, and direct graph algorithms. The system under test and the
oracle never share a planner; shared bugs would hide.

### 24.2 Reasoners

- Subclass, subproperty, domain, range, mapping, classification, rule
  entailments (existing preview/apply split preserved).
- Datalog and description-logic rules.
- Logical-form execution over bindings.
- Temporal reasoning over valid/observation time.
- Provenance-aware derivation tracing.
- LLM-assisted reasoning only as optional agentstream adapter with validated
  output: `AgentStreamLanguageModel` holding an `LlmConnection`; disabled
  (`backend: None`) by default, `Error::Unavailable` when not enabled.
  Embeddings for retrieval stay on `EmbeddingProvider`, never on the LLM
  adapter.

Derived facts identify asserted supports, axioms, and rules. Explanations
are structured, not prose-only.

---

## 25. Context assembly, rendering, and generation

### 25.1 Assembly

Merging, reranking, expansion, filtering, and assembly produce a cited
`EvidenceSet` before any language generation:

- Merge branch outputs by stable ID.
- Rerank with typed scores.
- Expand context (neighbors, hierarchies, communities) under budget.
- Filter by constraints, entailment, temporal windows, provenance policy.
- Assemble with citations and token accounting.

### 25.2 Rendering

Same evidence renders as RDF/Turtle, human-readable triples, JSON,
tables, trees, community summaries, chunk text, or logical rules without
re-retrieval. Renderers include RDF, labeled-edge (URI/label mapping with
provenance), JSON, table, tree, community, chunk, and logical renderers.
TrustGraph-style edge selection and label mapping live here.

`RenderedContext` carries content, token count, citations, and evidence
IDs. Token budgets enforced before generation.

### 25.3 Generation (agentstream-backed, streaming-first)

- LLM generation, when enabled, is `Generator::generate_stream` over
  agentstream: one `BackendRequest` built from the `RenderedContext`
  (`model`, system prompt id, `max_tokens`, `temperature`,
  `output_schema` for JSON, `tools` for tool use, `stream: true`) sent
  via `LLMBackend::stream_complete(request, abort)` or a fresh
  `AgentStream::send_streaming(..)` per turn. `generate` collects the
  same stream; transports (HTTP SSE, MCP streaming, CLI `--stream`)
  forward `BackendChunk` deltas directly. Shared history is never reused.
- Deterministic templates over verified bindings where possible (no model).
- Structured JSON and constrained decoding where schemas required.
- Compact instruct models for constrained verbalization; larger models only
  as fallback with explicit policy.
- Every generated claim cites evidence; citations resolve to immutable IDs.
- Usage (tokens, cost, latency from the terminal chunk) recorded per run.

---

## 26. Verification and abstention

### 26.1 Verified answers

```rust
pub struct VerifiedAnswer {
    pub answer: StructuredAnswer,
    pub evidence: Vec<EvidenceItem>,
    pub derivation: Option<DerivationTrace>,
    pub verification: VerificationReport,
}

pub struct EvidenceItem {
    pub fact_id: String,
    pub source_id: String,
    pub role: EvidenceRole,
}
```

For inferred relationships, derivation names asserted facts, axioms,
rules, and conclusions. The evaluator checks answer plus derivation, not
answer alone.

### 26.2 Answer comparison

| Answer type | Correctness test |
|---|---|
| Boolean | Exact equality |
| Entity set | Exact set equality |
| Count | Exact integer equality |
| SPARQL bindings | Exact multiset equality (bags where required), DISTINCT respected |
| Graph | Expected node/edge/attribute equality |
| Paths | Exact direction and predicate semantics |
| Temporal | Correct valid/observation interpretation |
| Provenance | Every required support present and valid |
| Explanation | Each claim individually supported |
| Abstention | Correctly abstains when ambiguous or unanswerable |

SPARQL bag semantics preserved; blank-node handling explicit; literal
comparison exact.

### 26.3 Abstention

Correct outputs include sets, qualified answers, explicit ambiguity, or
abstention. Confident singletons over ambiguous data fail. `Abstention`
carries reason (`Ambiguous`, `InsufficientEvidence`, `Contradictory`,
`OutOfScope`, `BudgetExceeded`).

---

## 27. Systems and bindings

### 27.1 Abstract systems

A system defines capabilities, operations, dependencies, and contextual
requirements — not implementation. Authored in Markdown, independent of
workspaces, applications, and projects, reusable across consumers.

Example:

```markdown
# System: Engineering GraphRAG

## Context
- workspace: optional
- application: optional
- project: optional
- dataset: required
- ontology: optional

## Inputs
- query
- context
- dataset
- retrieval policy

## Operations
- retrieve
- traverse
- expand
- rerank
- assemble

## Outputs
- resources
- evidence
- answer

## Capabilities
- vector retrieval
- full-text retrieval
- RDF queries
- graph traversal
```

Systems expose `list`, `inspect`, `validate`, `use`. `validate` checks
capability declarations, required contexts, and binding completeness.
`use` sets system defaults for resolution; it does not create hierarchy.

### 27.2 Bindings (providers)

A binding connects an abstract system to concrete transformations,
stores, indexes, and services, allowing one definition to use many RDF
stores, vector indexes, and retrieval engines.

```rust
pub struct SystemBinding {
    pub system: String,
    pub retrievers: Vec<String>,
    pub rankers: Vec<String>,
    pub organizers: Vec<String>,
    pub reasoners: Vec<String>,
    pub renderers: Vec<String>,
    pub generators: Vec<String>,
    pub stores: Vec<String>,
    pub indexes: Vec<String>,
    pub models: Vec<ModelRef>,
}
```

Bindings declare versions, budgets, permissions, and fallback policies.
Swapping a vector backend or LLM provider never changes the abstract
system. The LLM side of a binding is a model reference resolved against
the active `LlmConnection`: the abstract system names a model role, the
binding supplies `model` + budgets/temperature/schema, and execution
supplies the backend from the `LlmConnection` (enabled via `[llm]` with
origin `Internal`, or injected with origin `External`). Code gates on
`is_enabled()`; the flag records provenance only.

---

## 28. Transformations and pipelines

### 28.1 Transformation model

```rust
pub struct Transformation {
    pub id: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub parameters: serde_json::Value,
    pub capabilities: Vec<String>,
    pub implementation: String,
}
```

Typed input/output contracts enable static validation. Implementations
are versioned; runs cite versions.

### 28.2 Pipeline model

Declarative dataflow graphs with:

- Typed inputs/outputs.
- Fan-out/fan-in.
- Context inheritance and overrides.
- Resource bindings.
- Conditional execution.
- Checkpoints.
- Incremental processing.
- Retry and failure handling.
- Artifact caching.
- Dependency invalidation.
- Partial completion.
- Provenance and lineage.

CLI:

```bash
cgraph run transform <name>
cgraph run extract <target>
cgraph run normalize <target>
cgraph run resolve <target>
cgraph run validate <target>
cgraph run pipeline <name>
cgraph run status <run-id>
cgraph run logs <run-id>
cgraph run resume <run-id>
cgraph run cancel <run-id>
```

---

## 29. Runs, artifacts, provenance, lineage

### 29.1 Run record

```rust
pub struct Run {
    pub id: String,
    pub operation: String,
    pub system: Option<String>,
    pub resolved_context: ResolvedContext,
    pub environment_snapshot: EnvironmentSnapshot,
    pub call_stack_snapshot: Vec<ContextFrame>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub parameters: serde_json::Value,
    pub status: RunStatus,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub provenance: Vec<ProvenanceRef>,
    pub errors: Vec<RunError>,
}
```

The runtime maintains input/output artifacts, resource versions,
transformation versions, context snapshots, dependencies, logs,
validation results, failures, provenance, and lineage.

### 29.2 Artifacts

Typed outputs with stable IDs, hashes, producing run, and version.
Cached by content identity and invalidated by dependency change.
Reproduced from saved snapshots.

### 29.3 Lineage operations

```bash
cgraph run inspect <run-id>
cgraph run inputs <run-id>
cgraph run outputs <run-id>
cgraph run logs <run-id>

cgraph data lineage <uri>
cgraph data history <uri>
cgraph data diff <uri-a> <uri-b>
```

`lineage` traces derivation; `history` lists versions; `diff`
compares resource states. Previous queries and pipelines reproduce from
snapshots.

---

## 30. RDF data and resource operations

RDF resources are authoritative knowledge. CRUD covers nodes, entities,
relationships, claims, facts, ontology terms, named graphs, dataset
memberships, and contextual metadata.

CLI:

```bash
cgraph data list
cgraph data get <uri>
cgraph data create <type>
cgraph data update <uri>
cgraph data delete <uri>

cgraph data import <source>
cgraph data export <selection>

cgraph data graph list
cgraph data graph inspect <uri>
cgraph data graph import <source>
cgraph data graph export <uri>
```

Selection supports triple patterns, SPARQL, URI prefixes, dataset
membership, contextual filters, and saved selections. All operations
respect resolved permissions and destinations.

---

## 31. Evaluation subsystem

### 31.1 Knowledge scenarios

The central unit is an executable specification, not a file plus question:

```rust
pub struct KnowledgeScenario {
    pub id: String,
    pub version: String,
    pub ontology: OntologySnapshot,
    pub dataset: DatasetSnapshot,
    pub entailment: EntailmentProfile,
    pub queries: Vec<QueryCase>,
    pub generator_config: GeneratorConfig,
    pub expected_invariants: Vec<Invariant>,
    pub complexity: ComplexityProfile,
}

pub struct QueryCase {
    pub id: String,
    pub question: String,
    pub interpretation: QueryInterpretation,
    pub expected: ExpectedAnswer,
    pub evidence_contract: EvidenceContract,
    pub required_capabilities: Vec<CapabilityId>,
    pub difficulty: Difficulty,
}

pub enum ExpectedAnswer {
    Boolean(bool),
    Count(u64),
    Entities(Vec<String>),
    Bindings(Vec<Binding>),
    Graph(ExpectedSubgraph),
    Paths(Vec<ExpectedPath>),
    Aggregate(AggregateResult),
    Explanation(StructuredExplanation),
    Abstention(AbstentionReason),
}
```

Example: Acme manufactures Widget A; Widget A used by Customer X;
Customer X belongs to Organization Y; Acme is Manufacturer; Manufacturer
subclass of Organization. Question "Which organizations manufacture
products used by Customer X?" expects Acme with subclass axiom plus source
facts. The system under test never generates its key.

### 31.2 Generator layers

Vocabulary → ontology → instance → fact (asserted, derived, temporal,
conflicting, uncertain) → provenance → scenario combinations. Each layer
deterministic by seed with reproducibility manifest.

Generator operators: `SubclassChain`, `MultipleInheritance`,
`InverseRelation`, `PropertyChain`, `EquivalentClasses`,
`DisjointClasses`, `Cardinality`, `Identity`, `TemporalChange`,
`ContradictoryObservation`, `ProvenanceChain`, `AmbiguousLabel`,
`SparseGraph`, `HubGraph`, `NoisyGraph`. Negative examples mandatory
(non-manufacturers, unassociated products, near-duplicate names,
time-bounded facts, non-implied relationships).

Complexity profile controls entities, triples, ontology depth/width, hop
depth, ambiguity, provenance depth, temporal versions, noise, and
contradictions while preserving answer semantics unless deliberately
changed.

### 31.3 Evaluation oracle

Independent layers:

- Trusted SPARQL engine for supported semantics.
- Separate OWL reasoner per profile.
- Deterministic temporal/provenance reference.
- Direct graph algorithms for traversal/path questions.

Compares system output to reference bindings; checks evidence structure,
derivation, entailment, completeness, ambiguity handling.

### 31.4 Corpus families

- **Golden**: hand-authored lookups, inheritance, inverses, multi-hop,
  temporal, provenance, ambiguity, contradictions.
- **Generated property**: hundreds/thousands of seeded datasets checking
  invariants (irrelevant triples, aliases, serialization order,
  duplicates, subclass additions).
- **Metamorphic**: controlled transformations with specified result deltas
  (irrelevant entities, renames, equivalence, subclasses, inverse
  reversal, provenance splits, temporal updates, contradictions,
  reordering, source splits).
- **Differential**: same query across independent engines (custom engine,
  Oxigraph/SPARQL reference, alternate SPARQL, OWL reasoner, traversal)
  where semantics overlap.
- **Adversarial**: near-identical names, label polysemy, cycles,
  high-degree nodes, long chains, misleading documents, mistyped facts,
  conflicting dates, low-confidence supports, nonexistent intermediates.
- **Regression**: every defect becomes minimal dataset + question + exact
  answer + violated invariant + reproducer + fix confirmation, with test
  amplification to neighboring cases.

Ground truth carries status (`OriginalGoldUnverified`,
`SnapshotVerified`, `QueryVerified`, `EvidenceVerified`,
`ManuallyAudited`). Unverified keys never enter the trusted corpus.
A 2025 NeurIPS finding of ~57% factual correctness across sampled KG-RAG
datasets is treated as policy: audit against pinned snapshot and formal
semantics before admission.

### 31.5 Failure classification

```rust
pub enum FailureClass {
    DataGeneration,
    OntologyModeling,
    EntityResolution,
    QueryInterpretation,
    QueryPlanning,
    RetrievalRecall,
    GraphTraversal,
    LogicalInference,
    TemporalReasoning,
    Provenance,
    AnswerConstruction,
    Verification,
    Performance,
}
```

Each failure links component, test, violated requirement, minimal
counterexample, fix, and regression test. Fixes validate against old,
new, adversarial, and performance gates before promotion.

### 31.6 Capability registry

```rust
pub struct Capability {
    pub id: String,
    pub prerequisites: Vec<String>,
    pub semantics: SemanticContract,
    pub test_suites: Vec<String>,
    pub maturity: CapabilityMaturity,
}

pub enum CapabilityMaturity {
    Experimental, PartiallyVerified, Verified, PerformanceQualified,
}
```

Each capability pairs generator requirements (what scenarios must produce)
with query-system requirements (what must answer correctly). Maturity
reflects evidence, not aspiration.

---

## 32. Benchmark and dataset integration

### 32.1 Source families

- **Formal KGQA** (compositional reasoning, generalization): KQA Pro
  (KoPL + SPARQL), CFQ (compositional splits), GrailQA (IID /
  compositional / zero-shot), LC-QuAD 2.0 (paraphrases, DBpedia/Wikidata),
  QALD-10 (curated multilingual), plus WebQSP, ComplexWebQuestions,
  GraphQuestions, MetaQA, Mintaka, QALD-9-Plus as secondary.
- **RDF generation / SPARQL** (scale, structure): WatDiv (data + query
  generators, selectivity), LUBM (OWL + repeatable generator), SP2Bench
  (DBLP-like joins/optionals), BSBM (e-commerce CRUD/updates/BI).
- **GraphRAG end-to-end** (retrieval + synthesis): GraphRAG-Bench (fact,
  reasoning, summarization, generation; novel + medical), Microsoft
  GraphRAG sets (HotpotQA, podcast thematic summarization), STaRK
  (structured + textual hybrid), HotpotQA (sentence-level supports),
  2WikiMultiHopQA (reasoning paths), MuSiQue (compositional multi-hop).

Formal sets evaluate exact query/answer correctness; RDF benchmarks
evaluate generation, semantics, and performance; STaRK evaluates
structured/textual constraint satisfaction; HotpotQA evaluates answer +
supporting facts; GraphRAG-Bench evaluates pipeline behavior and synthesis
quality. Metrics are never conflated.

### 32.2 Scenario compiler

One canonical import pipeline, not per-benchmark adapters feeding the
engine directly:

```text
External sources (KGQA / RDF / GraphRAG / multi-hop)
  → Benchmark adapters (normalize IDs, schemas, questions, answers, evidence, snapshots)
  → Canonical KnowledgeScenario IR (RDF, ontology, question, expected answer, derivation, evidence contract)
  → Co-evolution corpus (golden, generated, metamorphic, regression)
```

```rust
pub trait BenchmarkAdapter: Send + Sync {
    async fn import(&self, source: BenchmarkSource, config: ImportConfig) -> Result<ImportedBenchmark>;
    async fn compile_scenario(&self, item: ImportedItem) -> Result<KnowledgeScenario>;
    async fn validate_ground_truth(&self, scenario: &KnowledgeScenario, reference: &ReferenceEnvironment) -> Result<GroundTruthReport>;
}
```

Three conversion levels:

- **A — Direct**: KQA Pro, CFQ, GrailQA, LC-QuAD, QALD. Preserve IDs,
  SPARQL, execute against pinned reference, save result, convert query to
  internal operation IR.
- **B — Evidence graph**: HotpotQA, 2Wiki, MuSiQue, Microsoft sets. Import
  documents, extract canonical entities, link provenance, preserve corpus
  and annotations, generate graph as additional representation.
- **C — Corpus synthesis**: GraphRAG-Bench, STaRK, podcast data. Build RDF
  entities/relationships + provenance from documents, generate vector
  indexes, preserve relevance labels, add SPARQL-executable subquestions
  where possible.

Original corpora and annotations are always preserved; graphs are additive
representations.

---

## 33. Configuration

`Config` gains GraphRAG sections; every section optional with usable
defaults. Example:

```toml
[storage]
backend = "persistent"
path = "./data/ontology"

[context]
environment_file = "./config/environment.toml"
stack_max_depth = 64

[knowledge]
proposal_graph_prefix = "urn:graph:proposal:"
require_validation_before_commit = true

[index]
vector_backend = "in-process"
lexical_backend = "built-in"

[retrieval]
default_fusion = "reciprocal-rank"
max_evidence_items = 200
default_token_budget = 8000

[decision]
router = "rule-based"
allow_llm_router = false

# Optional internal agentstream connection. Disabled by default.
# `enabled = false` (or absent) means LlmConnection { backend: None,
# origin: Disabled }: no env read, no network, LLM adapters fall back.
# `enabled = true` builds BackendFactory::openai_from_env/openai_config
# from these fields with origin Internal.
[llm]
enabled = false
model = "gpt-4o-mini"
max_tokens = 1024
temperature = 0.7
timeout_secs = 120
# base_url unset means provider default; api_key unset means read
# OPENAI_API_KEY / OPENAI_BASE_URL / OPENAI_MODEL at construction time.

[query]
require_citations = true
allow_abstention = true

[system]
directory = "./systems"
active_systems = ["engineering-graphrag"]

[eval]
corpus_dir = "./eval/corpus"
require_snapshot_verification = true
```

Validation rejects unknown operator references, missing graphs, invalid
IRIs, zero limits, and paths escaping roots. Environment overrides
(`ONTO_STORAGE_PATH`, `ONTO_LOG`) retain existing behavior; GraphRAG adds
scoped overrides (e.g., active system, dataset) through action context,
never global mutation.

---

## 34. Transports: CLI, HTTP, MCP, library

### 34.1 CLI (`cgraph`)

```text
cgraph
 ├── env        Environment and ambient data points
 ├── context    Resolution and stack management
 ├── workspace  Workspace references
 ├── app        Application references
 ├── project    Project references
 ├── source     Data source management
 ├── data       RDF resources and datasets
 ├── query      Contextual GraphRAG
 ├── run        Transformations and pipelines
 └── system     Abstract system definitions
```

Common flags on every applicable command:

```bash
--workspace <uri-or-name>
--application <uri-or-name>
--project <uri-or-name>
--dataset <uri-or-name>
--graph <uri-or-name>
--source <uri-or-name>
--context <uri>
--system <name>
--dry-run
--explain
--output json
--format table
```

Reference:

```bash
cgraph env show
cgraph env set <key> <value>
cgraph env unset <key>

cgraph context show
cgraph context resolve
cgraph context push <reference>
cgraph context pop
cgraph stack show
cgraph stack inspect <frame>

cgraph workspace list|create|inspect|use
cgraph app list|create|inspect|use
cgraph project list|create|inspect|use

cgraph source list|create|inspect|sync|delete

cgraph data list|get|create|update|delete
cgraph data import|export
cgraph data graph list|inspect|import|export

cgraph run transform <name>
cgraph run extract <target>
cgraph run normalize <target>
cgraph run resolve <target>
cgraph run validate <target>

cgraph run pipeline <name>
cgraph run status <run-id>
cgraph run logs <run-id>
cgraph run resume <run-id>
cgraph run cancel <run-id>

cgraph query plan <question>
cgraph query run <question>
cgraph query results <query-id>
cgraph query evidence <query-id>
cgraph query explain <query-id>

cgraph system list
cgraph system inspect <name>
cgraph system validate <name>
cgraph system use <name>
```

`use` changes the environment data point; it never invents ownership.
`--dry-run` prints the resolved command without executing.
`--explain` prints resolved scope, plan, and budgets.

### 34.2 HTTP

Every CLI action maps to a `Command`; HTTP endpoints are thin translators.
Existing routes remain; GraphRAG adds resource-oriented routes for context,
sources, knowledge, indexes, queries, pipelines, systems, and evaluation
plus `POST /api/v1/commands` for identifier-sensitive automation. Long
workloads use `POST /api/v1/jobs` (`classifyBatch`, `reclassifyBatch`,
`embedBatch`, `inferBatch`, `rdfImport`, `rdfExport`, `externalImport`,
`externalSync`, plus GraphRAG index and evaluation jobs) with
get/list/results/cancel/retry. OpenAPI documents every action and payload.
Auth (`Authorization: Bearer`), rate limits, and metrics retain existing
semantics.

### 34.3 MCP

The MCP server exposes the same commands through a small tool set with
read-only defaults, explicit write/destructive/external gates, `confirm`
for destructive calls, `dry_run` for translation without execution, and
JSONL audit logging. GraphRAG tools follow the same safety model: query,
plan, and evidence tools are read-scoped; commit, binding, and evaluation
mutations require elevated access and confirmation. No MCP tool bypasses
resolved permissions.

### 34.4 Library

```rust
use cubecast::core::command::{Command, RdfCommand};
use cubecast::Cubecast;

let engine = Cubecast::in_memory()?;
let result = engine.execute(Command::Rdf(RdfCommand::Query {
    sparql: "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 10".to_owned(),
})).await?;
```

GraphRAG consumers use `Cubecast::service()` accessors
(`instances()`, `owl()`, `skos()`, `classify()`, `embedding()`,
`inference()`, plus GraphRAG accessors) or dispatch new `Command`
families. Custom `RdfStore` implementations work via
`Cubecast::from_store`; custom retrievers, rankers, organizers,
reasoners, renderers, generators, embedders, and models plug in as trait
adapters without forking the engine.

LLM wiring is additive and agentstream-only (feature `llm`):

```rust
use std::sync::Arc;
use agentstream::backends::{BackendFactory, LLMBackend};
use cubecast::Cubecast;

// 1. No LLM (default): everything runs deterministically.
let engine = Cubecast::in_memory()?;

// 2. Optional internal connection: cubecast builds the backend from `[llm]`.
let engine = Cubecast::from_config(&config)?; // honors [llm].enabled

// 3. Consumer-injected agentstream instance (overrides `[llm]`):
let backend: Arc<dyn LLMBackend> = BackendFactory::openai_from_env(120)?;
let engine = Cubecast::in_memory()?.with_llm_backend(backend, "gpt-4o-mini");
// Optional per-call defaults:
// .with_llm_defaults(max_tokens, temperature)
```

`with_llm_backend` stores an `LlmConnection` with `origin: External`;
`from_config` with `[llm].enabled = true` stores one with
`origin: Internal`. Both clone the same `Arc<dyn LLMBackend>` handle into
per-operation `AgentStreamLanguageModel` instances; behavior gates only on
`is_enabled()`, never on the flag. The consumer owns keys, base URLs,
timeouts, and backend lifecycle. Passing a mock `LLMBackend` impl gives
hermetic tests with no network.

---

## 35. Storage, scaling, and performance

- Oxigraph + RocksDB via `pkg-config`, `libclang`, C++20 toolchain;
  in-memory and persistent modes; read-only handles; backups; optimize /
  flush / validate maintenance.
- Multi-graph registry with satellite stores, graph/namespace routing,
  strict/split update policies, health, and backup reports.
- Vector and lexical indexes pluggable (e.g., `lancedb` or custom
  backends); graph algorithms default to compact adjacency without
  heavyweight frameworks; `ndarray` where numeric work warrants it.
- Async execution on Tokio with `async-trait`; blocking storage isolated
  to workers under configured limits.
- Budgets everywhere: token counts, result limits, traversal depth,
  community fan-out, PPR iterations, PCST sizes, latency, cost. Budgets
  bound work; they never relax correctness.
- Incremental reuse: content-addressed artifacts, checkpoints, dependency
  invalidation, partial completion.
- Benchmarks for storage and MCP translation retained; GraphRAG adds
  retrieval-quality plus latency/cost tracking per operator and plan,
  recorded in runs for router training.

---

## 36. Security, permissions, and multi-tenancy

- Resolved context carries permissions evaluated per principal.
- Resource resolution and mapping lookups require read decisions by
  default; explicit trusted-mode switch only.
- Destructive operations (deletes, SPARQL Update, graph clears, binding
  changes, authoritative commits) require confirmation and elevated access
  across CLI, HTTP, and MCP.
- External imports gated separately from writes.
- Workspace/application/project scoping is permission-checked association,
  not filesystem-like nesting. Cross-workspace references allowed only
  with grant.
- Secrets (source credentials, model keys, agentstream API keys / base URLs)
  referenced by handle, never embedded in runs, artifacts, evidence, or logs.
  LLM usage (model, tokens, latency) is recorded; key material is not.
- Audit: every tool/command call loggable as JSONL with principal,
  resolved scope, inputs, and outcome.

---

## 37. Observability

- `tracing` with configurable filter and JSON mode throughout.
- Per-run logs, per-stage timing, per-operator recall/precision/latency /
  cost where measurable.
- `query explain` surfaces resolved scope, plan DAG, operator configs,
  budgets, evidence IDs, derivation, verification, and abstention reasons.
- Metrics endpoint retains request/error counts and limits; GraphRAG adds
  query, retrieval, and evaluation counters without breaking existing
  consumers.
- OpenAPI + CLI `--output json|yaml|table` for automation and inspection.

---

## 38. Errors, limits, and abstention behavior

- Domain errors via unified `Error` (`Config`, `Validation`, `Unsupported`,
  storage, permission, budget, resolution failures).
- List operations paginated (`limit` default 100, capped by
  `limits.max_page_size`); bulk mutations transactional or explicitly
  partial.
- Budgets exceeded → explicit `BudgetExceeded` with partial evidence where
  safe, never silent truncation.
- Ambiguous, contradictory, or out-of-scope queries → qualified answers or
  abstention with reason, not guesses.
- Invalid plans (cycles, type mismatches, unknown components, scope
  violations) rejected before execution with diagnostics.

---

## 39. End-to-end illustrations

### 39.1 Ingest to query

```bash
cgraph env set workspace acme
cgraph env set application metamind
cgraph env set project graphrag
cgraph env set dataset research

cgraph source create --kind filesystem --locator ./research
cgraph source sync mm://sources/research

cgraph run pipeline ingest-convert-segment-extract
cgraph run status <run-id>

cgraph data list --dataset research
cgraph query plan "Which organizations manufacture products used by Customer X?"
cgraph query run "Which organizations manufacture products used by Customer X?"
cgraph query evidence <query-id>
cgraph query explain <query-id>
```

Each step inherits environment and stack, pushes frames for task and
operation, resolves to dataset graphs, preserves provenance from source
through segments and extractions to committed knowledge and evidence.

### 39.2 Ontology evolution

1. Discover terms from research corpus; inspect candidates with evidence.
2. Resolve synonyms without destructive merges.
3. Infer taxonomy; review DAG and cycles.
4. Induce ontology IR; check SHACL, consistency, competency questions.
5. Align to Schema.org / PROV-O / FOAF where exact; keep close matches
   distinct.
6. Publish versioned proposal; validate; commit to schema graphs.
7. Rebuild affected projections; verify queries still satisfy contracts.

### 39.3 Multi-architecture retrieval without framework change

- TrustGraph: entity vector search → graph traversal → cross-encoder rank
  → labeled RDF render → generation, with per-hop edge selection.
- HippoRAG: seed search → PPR → passage rank → passage render →
  generation.
- KAG: hybrid retrieve → logical-form + graph reasoning → organize →
  structured render → generation.
- LightRAG: low-level + high-level + relation expansion → fusion rank →
  graph render → generation.
- Microsoft GraphRAG: community + summary retrieve → community rank →
  map-reduce organize → community render → generation.
- G-Retriever: candidate retrieve → PCST organize → graph-text render →
  generation.
- KG²RAG: seed chunks → graph expansion → chunk organize → original-text
  render → generation.
- RAPTOR: tree retrieve → tree rank → tree organize → tree render →
  generation.

Each is a DAG configuration over shared operators and evidence IR.

---

## 40. Foundational object model

```text
Organization
  Workspace
  Application
  Project
  ContextualAssociation

Context
  DataPoint
  Environment
  ContextFrame
  ResolvedContext

Data
  Source
  Ingestion
  Item
  Dataset
  Graph
  Document
  Representation
  Segment
  Extraction
  Knowledge
  Index

KnowledgeEngineering
  TermDefinition
  ResolvedTerm
  Taxonomy
  OntologyIr
  OntologyMapping
  InstanceView
  RelationshipView

Execution
  Transformation
  Pipeline
  RagPlan
  System
  SystemBinding
  Query
  Run
  Artifact

Retrieval
  KnowledgeStore
  Retriever
  Ranker
  Organizer
  Reasoner
  ContextRenderer
  Generator // unary + generate_stream over BackendChunk
  Tokenizer // local counting only
  GraphView
  GraphAlgorithm
  // No Embedder / LanguageModel traits: embeddings reuse
  // ontology-embedding::EmbeddingProvider; completions use the single
  // AgentStreamLanguageModel adapter (18.8) holding an LlmConnection
  // (optional backend + LlmOrigin flag).

Evaluation
  KnowledgeScenario
  QueryCase
  EvidenceContract
  Capability
  BenchmarkAdapter
```

All objects have stable identifiers and explicit relationships. RDF URIs
are canonical for graph resources. Native abstractions cover contextual
resolution, execution, and artifact management; storage, indexing,
retrieval, and transformation providers remain replaceable behind
interfaces.

---

## 41. Cubecast and its consumers

```text
              MetaMind
                 │
         Other Applications
                 │
       CLI / API / SDK / MCP
                 │
             Cubecast
                 │
       Contextual Execution
                 │
        ┌────────┴────────┐
        │                 │
    RDF Substrate    Execution Runtime
        │                 │
  Graphs / Datasets   Pipelines / Runs
        │                 │
  Ontologies / Data   Transformations
        │                 │
        └────────┬────────┘
                 │
       Retrieval and Indexing
```

Cubecast owns context resolution, RDF/dataset management, ingestion and
transformation, extraction and graph construction, pipeline execution,
GraphRAG execution, provenance, and lineage. Consumers own application
behavior, agents, interfaces, and business logic. MetaMind uses Cubecast
as graph knowledge and retrieval substrate without embedding data
management.

---

## 42. Central design decision

Cubecast is a **contextual graph execution system**, not a graph database
CLI, document ingestor, or single-algorithm retriever.

- Its central abstraction is Context.
- Its universal contextual primitive is DataPoint.
- Its authoritative knowledge substrate is RDF.
- Its execution model combines Environment, Call Stack, and Action Context
  into ResolvedContext for every operation.
- Workspace, Application, and Project are independent dimensions associated
  through resources, never hierarchical containers.
- Its retrieval model is a typed Evidence IR with composable operators and
  DAG execution.
- Its knowledge model separates vocabulary, ontology, instances, and
  evidence with explicit governance.
- Its decision model selects among deterministic operators with small,
  evaluable models; LLMs are optional and constrained.
- Its evaluation model guarantees correctness relative to declared
  ontology, entailment, snapshot, and answer contract — including
  abstention.

The same model governs creation, transformation, extraction, pipeline
execution, and GraphRAG retrieval, giving every consumer one reusable
interface for contextualized graph data and knowledge.

---

## 43. Glossary

| Term | Meaning |
|---|---|
| Abstention | Explicit refusal with reason when evidence is insufficient, ambiguous, or contradictory |
| Action context | Per-operation contextual arguments merged during resolution |
| Artifact | Typed, versioned output of a run with lineage |
| Association | `ContextualAssociation` linking workspace, application, project, dataset, source, context |
| Binding | Concrete provider set realizing an abstract system |
| Candidate | Proposed retrieval item before verification |
| Capability | Declared semantic ability with prerequisites, contract, tests, maturity |
| Claim | Asserted or extracted proposition with provenance |
| Community | Densely connected graph region with optional summary |
| Competency question | Executable question an ontology must answer |
| Data point | Typed contextual assertion (key, value, metadata) |
| Dataset | Logical collection of resources and graphs |
| Decision model | Small model selecting retrieval operations |
| Derivation | Asserted supports plus axioms/rules yielding a conclusion |
| Evidence | Retrieved item with identity, content, score, provenance |
| Evidence contract | Required supports and derivation for an answer |
| Entailment profile | RDFS/OWL/rules/temporal/provenance semantics in force |
| Extraction | Candidate structured output before commitment |
| Graph view | Abstract adjacency interface for algorithms |
| Index projection | Searchable derivative of canonical knowledge |
| Ingestion | One collection attempt against a source |
| Instance | Real-world entity with types and properties |
| Item | Collected source object before document interpretation |
| Knowledge | Normalized, validated, committed facts |
| Organizer | Coherence operation over evidence (PCST, communities, trees) |
| Ontology IR | Build-time ontology representation before OWL commit |
| Pipeline | Declarative dataflow graph of transformations |
| Provenance | Source, derivation, and history of a fact or artifact |
| Ranker | Relevance operation over evidence |
| Reasoner | Structured inference producing derived facts |
| LlmConnection | Struct with optional `Arc<dyn LLMBackend>` + model/defaults + `LlmOrigin` flag (`Disabled` default, `Internal` from `[llm]`, `External` injected); sole LLM path is agentstream |
| Renderer | Evidence-to-text conversion with citations |
| Representation | One format of a document as an artifact |
| Resolved context | Effective scope for an operation |
| Retrieval decision | Finite operator choice (lookup, traversal, PPR, PCST, etc.) |
| Run | Immutable execution record |
| Scenario | Executable semantic test case with oracle |
| Segment | Addressable document unit (page, section, chunk, row, function) |
| Source | External data origin |
| System | Abstract capability definition |
| Taxonomy | `is-a` hierarchy, distinct from full ontology |
| Transformation | Typed operation with input/output contracts |
| Verification | Independent check of answer, evidence, and derivation |

---

## 44. Normative references within the workspace

- `crates/cubecast` facade, `Cubecast` engine, `prelude`, feature table.
- `ontology-core`: `Command`/`CommandResult`, `Config`, `Id`,
  `NamespaceRegistry`, `RdfStore`/`RdfTransaction`/`OntologyService`,
  `GraphKind`, OWL/SKOS/semantic/registry/project/document/job types.
- `ontology-rdf`: Oxigraph adapter, quads, SPARQL, transactions, formats,
  federation, backups.
- `ontology-graph`: catalog, routing, administration over stores.
- `ontology-owl` / `ontology-skos`: schema and taxonomy persistence,
  validation, versions.
- `ontology-classify` / `ontology-embedding` / `ontology-inference`:
  matching, vectors, enrichment.
- `ontology-import` / `ontology-registry` / `ontology-project`:
  external ontologies, releases, work tracking.
- `ontology-document` / `ontology-mineru`: artefacts, extraction, RDF
  mapping.
- `ontology-application`: instance/statement/schema services, command
  dispatch, jobs.
- `ontology-api` / `ontology-cli` / `ontology-mcp`: transports with no
  domain logic.
- `agentstream` (`~/Scripts/agentstream`, crate `agentstream` v2.0.0) as the
  sole LLM interface: `LLMBackend`, `BackendRequest` / `BackendResponse` /
  `BackendChunk`, `AgentStream` / `AgentConfig` / `AgentResponse`,
  `BackendFactory` / `OpenAiBackend` / `OpenAiBackendConfig`, message /
  context / tool / event-log types.
- `design/graphrag/graphrag_cli1.md` for contextual execution and CLI
  shape; composer notes for operators, knowledge engineering,
  co-evolution, benchmarks; mini notes for decision and small-model
  strategy.
