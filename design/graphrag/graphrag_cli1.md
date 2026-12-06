# Cubecast — Contextual Graph Data & GraphRAG System

## 1. Purpose

Cubecast is a reusable graph data management, transformation, knowledge extraction, and GraphRAG execution system.

It provides a common interface for:

- Managing RDF resources, datasets, and named graphs.
- Loading data from heterogeneous sources.
- Converting and extracting structured information.
- Building and maintaining knowledge graphs.
- Defining and executing data-processing pipelines.
- Performing contextual GraphRAG queries.
- Defining abstract systems and binding them to implementations.
- Tracking provenance, lineage, execution state, and contextual history.

Cubecast is consumed by MetaMind and other applications through its CLI, APIs, and abstract interfaces.

Its central abstraction is **Contextual Execution**.

Every action operates against an effective context assembled from:

1. **Environment:** ambient data points describing the current execution environment.
2. **Call stack:** nested execution frames, each containing contextual data points.
3. **Action context:** optional context supplied to an individual operation.
4. **System context:** defaults and requirements contributed by the selected system or application integration.

The effective context determines which resources are visible, how queries are interpreted, and where new resources are created.

## 2. Architecture

Cubecast has five primary layers.

| Layer | Responsibility |
|---|---|
| Context model | Data points, environment, call stack, contextual references |
| Context resolver | Resolve scope, inheritance, permissions, and destinations |
| Graph data | RDF resources, datasets, named graphs, ontologies, and indexes |
| Data processing | Ingestion, conversion, extraction, normalization, pipelines |
| Query and execution | GraphRAG, systems, runs, artifacts, provenance, lineage |

The CLI exposes these capabilities through a compact command named `cgraph`.

```text
cgraph
 ├── env        Environment and ambient data points
 ├── context    Context resolution and stack management
 ├── workspace  Workspace references
 ├── app        Application references
 ├── project    Project references
 ├── source     Data source management
 ├── data       RDF resources and datasets
 ├── query      Contextual GraphRAG
 ├── run        Transformations and pipelines
 └── system     Abstract system definitions
```

The CLI is only one interface to Cubecast. The same contextual execution model must be available through its programmatic API.

## 3. Independent organizational dimensions

Workspace, application, and project are independent contextual dimensions.

They are not hierarchical, and none is required to contain another.

### Workspace

An organizational or operational scope.

Examples:
- A company.
- A research group.
- A development environment.
- A personal knowledge space.
- A shared data domain.

### Application

An application or software system consuming or producing graph data.

Examples:
- MetaMind.
- Basenote.
- Atellix.
- AquaDEX.
- An external GraphRAG application.

### Project

A specific body of work or subject area.

Examples:
- CRM.
- VoIP.
- GraphRAG.
- Authentication architecture.
- Knowledge extraction.

A project can span multiple applications. An application can work with multiple projects. A workspace can contain or reference resources associated with many applications and projects.

These relationships are associations, not containment.

### Contextual association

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

A contextual scope may contain any combination of these references.

For example:

```yaml
workspace: mm://workspaces/acme
application: mm://applications/metamind
project: mm://projects/graphrag
dataset: mm://datasets/research
```

Another application can reference the same project and dataset under a different workspace context, subject to permissions.

### RDF representation

These concepts are independent RDF resources.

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

The association can be represented as a resource so that it can have its own metadata, permissions, provenance, validity period, and other contextual data points.

Cubecast should not infer ownership or containment from the mere presence of multiple contextual references.

## 4. Data points

Data points are the universal primitive for contextual information.

A data point is a typed assertion consisting of a key, value, and optional contextual metadata.

```text
DataPoint {
    id
    key
    value
    datatype
    context_uri
    provenance
    confidence
}
```

Values may be:

- Literals.
- Typed values.
- Resource URIs.
- References to other data points.
- Structured values.

Examples:

```yaml
workspace: mm://workspaces/acme
application: mm://applications/metamind
project: mm://projects/graphrag
dataset: mm://datasets/research
graph: urn:graph:research-knowledge
source: file:///research
ontology: mm://ontologies/research
```

Data points should be representable as RDF statements, with contextual metadata represented through named graphs, reification, or RDF-star-style annotations where appropriate.

RDF remains the authoritative semantic substrate. Data points are not a competing storage model.

## 5. Environment

The environment is a persistent set of data points describing the current execution environment.

It supplies ambient defaults to commands and API operations.

Example:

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

CLI:

```bash
cgraph env show
cgraph env set workspace acme
cgraph env set application metamind
cgraph env set project graphrag
cgraph env set dataset research
cgraph env unset project
```

Environment configuration may be loaded from files, application integrations, project configuration, or the current session.

The runtime must distinguish mutable environment state from the immutable environment snapshot captured by an execution.

## 6. Call stack

The call stack provides nested contextual execution.

Each frame contains a collection of data points and can inherit context from its parent.

Example:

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

Frame structure:

```text
ContextFrame {
    id
    parent_id
    name
    data_points[]
    created_at
    lifetime
}
```

Frames should be immutable execution snapshots or versioned when modified.

Nested operations can add frames without repeating all inherited context.

CLI:

```bash
cgraph context show
cgraph context resolve
cgraph context push project:graphrag
cgraph context push task:ingestion
cgraph context pop

cgraph stack show
cgraph stack inspect 2
```

The stack is not an organizational hierarchy. It is an execution history and inheritance mechanism.

## 7. Action context and resolution

Every action accepts optional context.

Example:

```bash
cgraph data list \
  --workspace acme \
  --application metamind \
  --project graphrag \
  --dataset research
```

URI-based shorthand:

```bash
cgraph data list \
  --context @acme/metamind/graphrag/research
```

Semantic context:

```bash
cgraph data list \
  --context uri:mm://domains/security
```

The shorthand is only a human-friendly reference. The canonical representation is a set of contextual resource URIs and data points, not a required hierarchy.

### Resolution precedence

Resolve each dimension independently:

1. Explicit action arguments.
2. Current call-stack frame.
3. Parent call-stack frames.
4. Environment.
5. System defaults.

Support five contextual operations:

| Operation | Meaning |
|---|---|
| Inherit | Use the nearest inherited value |
| Add | Add another data point or scope |
| Replace | Replace an inherited value |
| Exclude | Explicitly exclude a scope or resource |
| Clear | Stop inheriting a dimension |

Context dimensions merge independently. Specifying a different dataset must not discard the inherited application, workspace, or project.

The context resolver produces:

```text
ResolvedContext {
    data_points[]
    workspace_refs[]
    application_refs[]
    project_refs[]
    source_refs[]
    dataset_refs[]
    graph_refs[]
    context_uris[]
    ontology_refs[]
    selections[]
    permissions[]
    read_scope
    write_scope
}
```

The result is the authoritative scope supplied to every operation.

## 8. Data model and lifecycle

Cubecast manages the entire lifecycle from external data to queryable knowledge.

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

### Core resource types

| Resource | Responsibility |
|---|---|
| Source | External data origin |
| Ingestion | Collection or synchronization attempt |
| Item | Collected source object |
| Document | Logical content object |
| Representation | Converted content format |
| Segment | Page, section, chunk, row, function, etc. |
| Extraction | Structured extraction result |
| Knowledge | Normalized entities, relationships, claims, facts |
| Index | Searchable projection |
| Dataset | Logical collection of resources |
| Run | Execution record |
| Artifact | Output of an operation |

These resources are independently addressable and have explicit relationships.

### Sources

Supported source categories include:

- Local filesystems.
- HTTP and HTTPS.
- APIs.
- Databases.
- Object storage.
- Message streams.
- Other datasets and RDF graphs.

### Representations

Documents may have multiple representations:

- Markdown.
- Plain text.
- HTML.
- JSON.
- XML.
- AST.
- OCR output.
- Transcripts.
- Tables.

A representation is an independently addressable artifact. Conversion must not silently overwrite the original source or document.

### Segmentation

Segments preserve document hierarchy and source locations.

A segment may represent a page, section, paragraph, table, code function, or semantic chunk.

Segments retain references to their parent document or representation and source offsets where available.

### Extraction

Extraction produces candidate structured information:

- Entities.
- Relationships.
- Claims.
- Events.
- Attributes.
- Metadata.

Extraction output is not automatically authoritative knowledge.

### Knowledge processing

The knowledge layer handles:

- Normalization.
- Ontology mapping.
- Entity resolution.
- Validation.
- Deduplication.
- Confidence assignment.
- Contradiction detection.
- Provenance preservation.
- Commit to RDF graphs.

Candidate extractions should be inspectable and validated before being committed to authoritative knowledge graphs.

## 9. Transformations and pipelines

Transformations are typed operations with explicit input and output contracts.

```text
Transformation {
    id
    inputs[]
    outputs[]
    parameters
    capabilities[]
    implementation
}
```

Examples:

```text
pdf.extract
html.to_markdown
document.segment
text.extract_entities
knowledge.normalize
knowledge.resolve
rdf.validate
vector.index
```

A transformation consumes typed resources or artifacts and produces new artifacts or RDF changes.

### Pipelines

A pipeline is a declarative dataflow graph of transformations.

It supports:

- Typed inputs and outputs.
- Fan-out and fan-in.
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

Example:

```text
Ingest
  ├── Convert
  │     ├── Markdown
  │     └── Metadata
  │
  ├── Segment
  │
  ├── Extract
  │     ├── Entities
  │     ├── Relationships
  │     └── Claims
  │
  ├── Normalize
  ├── Resolve
  ├── Validate
  │
  └── Commit
        ├── Entity graph
        ├── Relationship graph
        └── Claim graph
```

Each pipeline stage may establish its own call-stack frame, adding contextual data points or narrowing its resource scope.

## 10. RDF data and resource operations

RDF resources are the authoritative knowledge representation.

Cubecast supports CRUD for:

- Nodes and entities.
- Relationships and predicates.
- Claims and facts.
- Ontology terms.
- Named graphs.
- Dataset memberships.
- Contextual metadata.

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

Resource selection should support:

- RDF triple patterns.
- SPARQL queries.
- URI prefixes.
- Dataset membership.
- Contextual filters.
- Saved selections.

All reads and writes must respect resolved context, permissions, destination graphs, and resource selections.

## 11. Contextual GraphRAG

GraphRAG queries are first-class contextual resources.

A query consists of the question plus its resolved scope, retrieval configuration, constraints, and execution history.

```text
Query {
    id
    text
    resolved_context
    intent
    constraints
    retrieval_policy
    output_policy
    environment_snapshot
    call_stack_snapshot
}
```

### Query execution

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

The retrieval engine operates against the resolved RDF dataset and graph scope.

Every result preserves:

- Source resource.
- Document and segment references.
- RDF entity and relationship references.
- Dataset and graph membership.
- Provenance.
- Confidence where applicable.
- Query context.

### Query examples

```bash
cgraph query "Which CRM workflows depend on customer identity?"
```

The query inherits the current environment and call stack.

Explicitly change the project:

```bash
cgraph query "Find identity dependencies" \
  --application basenote \
  --project voip
```

Search across a workspace:

```bash
cgraph query "Find shared identity resources" \
  --workspace acme
```

Search a semantic domain:

```bash
cgraph query "Find payment-related entities" \
  --context uri:mm://domains/payments
```

Separate planning from execution:

```bash
cgraph query plan "Explain the payment architecture"
cgraph query run "Explain the payment architecture"
cgraph query results <query-id>
cgraph query evidence <query-id>
cgraph query explain <query-id>
```

The query plan exposes resolved scope, selected retrieval strategies, constraints, and anticipated data sources before execution.

## 12. Systems and abstract interfaces

A system defines a collection of capabilities, operations, dependencies, and contextual requirements.

Systems are independent of workspaces, applications, and projects. They can be reused by multiple consumers.

An application can register or use several systems, while a system can serve multiple applications.

System definitions should be authored in Markdown and describe abstract interfaces rather than implementation details.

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

A provider or implementation binds the abstract interface to actual transformations, databases, models, and services.

This allows the same system definition to use different RDF stores, vector indexes, and retrieval engines.

## 13. Execution records, provenance, and lineage

Every operation creates a run record.

```text
Run {
    id
    operation
    system
    resolved_context
    environment_snapshot
    call_stack_snapshot
    inputs[]
    outputs[]
    parameters
    status
    started_at
    completed_at
    provenance[]
    errors[]
}
```

The runtime maintains:

- Input and output artifact references.
- Resource versions.
- Transformation versions.
- Context snapshots.
- Dependency relationships.
- Execution logs.
- Validation results.
- Failure information.
- Provenance and lineage.

CLI:

```bash
cgraph run inspect <run-id>
cgraph run inputs <run-id>
cgraph run outputs <run-id>
cgraph run logs <run-id>

cgraph data lineage <uri>
cgraph data history <uri>
cgraph data diff <uri-a> <uri-b>
```

A previous query or pipeline can be reproduced using its saved contextual and execution snapshots.

## 14. CLI reference

### Environment

```bash
cgraph env show
cgraph env set <key> <value>
cgraph env unset <key>
```

### Context and stack

```bash
cgraph context show
cgraph context resolve
cgraph context push <reference>
cgraph context pop
cgraph stack show
cgraph stack inspect <frame>
```

### Organizational references

```bash
cgraph workspace list|create|inspect|use
cgraph app list|create|inspect|use
cgraph project list|create|inspect|use
```

These commands manage independent resources and associations. `use` changes the corresponding environment data point; it does not establish ownership or hierarchy.

### Sources and data

```bash
cgraph source list|create|inspect|sync|delete

cgraph data list|get|create|update|delete
cgraph data import|export
cgraph data graph list|inspect|import|export
```

### Processing

```bash
cgraph run transform <name>
cgraph run extract <target>
cgraph run normalize <target>
cgraph run resolve <target>
cgraph run validate <target>
```

### Pipelines

```bash
cgraph run pipeline <name>
cgraph run status <run-id>
cgraph run logs <run-id>
cgraph run resume <run-id>
cgraph run cancel <run-id>
```

### GraphRAG

```bash
cgraph query plan <question>
cgraph query run <question>
cgraph query results <query-id>
cgraph query evidence <query-id>
cgraph query explain <query-id>
```

### Systems

```bash
cgraph system list
cgraph system inspect <name>
cgraph system validate <name>
cgraph system use <name>
```

### Common contextual arguments

Every applicable command accepts:

```bash
--workspace <uri-or-name>
--application <uri-or-name>
--project <uri-or-name>
--dataset <uri-or-name>
--graph <uri-or-name>
--source <uri-or-name>
--context <uri>
--system <name>
```

Common execution controls:

```bash
--dry-run
--explain
--output json
--format table
```

## 15. Implementation principles

1. **Context first:** every operation receives a resolved execution context.
2. **Independent organizational dimensions:** workspace, application, and project are peers, not parent-child objects.
3. **RDF authoritative:** organizational resources, semantic contexts, and knowledge are represented in RDF.
4. **Data points universal:** contextual facts use a consistent typed primitive.
5. **Composable context:** environment, stack, and action context are independently managed.
6. **Explicit scope:** reads and writes resolve to concrete datasets, named graphs, and resource selections.
7. **Typed artifacts:** transformations declare input and output contracts.
8. **Separate extraction from knowledge:** candidate output is normalized and validated before authoritative graph commitment.
9. **Immutable execution history:** runs preserve their effective context and inputs.
10. **Composable systems:** abstract interfaces are independent of their implementations.
11. **Incremental execution:** unchanged artifacts and completed stages can be safely reused.
12. **Minimal CLI:** contextual references provide flexibility without a large command vocabulary.
13. **Consumer independence:** Cubecast does not depend on MetaMind or any particular agent framework.

## 16. Foundational object model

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
  Dataset
  Graph
  Document
  Representation
  Segment
  Extraction
  Knowledge
  Index

Execution
  Transformation
  Pipeline
  System
  Query
  Run
  Artifact
```

All objects have stable identifiers and explicit relationships. RDF URIs are the canonical identity for graph resources.

The runtime requires native abstractions for contextual resolution, execution, and artifact management. RDF storage, indexing, retrieval, and transformation providers remain replaceable implementations behind abstract interfaces.

## 17. Cubecast and its consumers

Cubecast is the independent graph data and execution substrate.

MetaMind and other consumers use it through the same public interfaces.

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

Cubecast owns:

- Context resolution.
- RDF resource and dataset management.
- Data ingestion and transformation.
- Knowledge extraction and graph construction.
- Pipeline execution.
- GraphRAG query execution.
- Provenance and lineage.

Consumers own their application-specific behavior, agents, user interfaces, and business logic.

MetaMind can therefore use Cubecast as its graph knowledge and retrieval substrate without embedding Cubecast's data-management implementation into MetaMind.

## 18. Central design decision

Cubecast is a **contextual graph execution system**, not merely a graph database CLI or a document ingestion tool.

Its central abstraction is Context.

Its universal contextual primitive is DataPoint.

Its authoritative knowledge substrate is RDF.

Its execution model combines Environment, Call Stack, and Action Context to determine the effective scope of every operation.

Workspace, Application, and Project are independent contextual dimensions, associated with datasets, sources, graphs, and semantic contexts without imposing an organizational hierarchy.

The same model governs data creation, transformation, extraction, pipeline execution, and GraphRAG retrieval.

This gives MetaMind and other consumers one reusable interface for working with contextualized graph data and knowledge.
