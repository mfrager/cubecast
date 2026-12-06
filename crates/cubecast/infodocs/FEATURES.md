# cubecast 0.1.0 — feature reference

Everything the crate exposes: features, modules, the engine type, configuration,
commands, storage, the schema/taxonomy/semantic layers, jobs, documents, the
registry, projects, transports, errors, and the limits of each piece. For a
short introduction see `README.md`; this file is the detailed inventory.

- [1. What the crate is](#1-what-the-crate-is)
- [2. Cargo features](#2-cargo-features)
- [3. Module map](#3-module-map)
- [4. Engine](#4-engine)
- [5. Configuration](#5-configuration)
- [6. Commands and results](#6-commands-and-results)
- [7. Storage and the RDF model](#7-storage-and-the-rdf-model)
- [8. Multi-graph backend](#8-multi-graph-backend)
- [9. OWL schema](#9-owl-schema)
- [10. SKOS taxonomy](#10-skos-taxonomy)
- [11. External ontologies](#11-external-ontologies)
- [12. Classification, embeddings, inference](#12-classification-embeddings-inference)
- [13. Jobs](#13-jobs)
- [14. Documents](#14-documents)
- [15. Semantic registry](#15-semantic-registry)
- [16. Projects](#16-projects)
- [17. Data catalog](#17-data-catalog)
- [18. Transports](#18-transports)
- [19. Prelude](#19-prelude)
- [20. Errors and panics](#20-errors-and-panics)
- [21. Invariants and limitations](#21-invariants-and-limitations)

---

## 1. What the crate is

`cubecast` is a facade over the workspace's `ontology-*` crates. It exposes one
crate name, one feature table, and one engine type instead of many package
names. It contains no domain logic of its own: every module is a re-export, and
`Cubecast` is a small constructor over `GraphBackend` and `ApplicationService`.

| Layer | Module | Independent of the rest? |
|---|---|---|
| Domain model, traits, config | `core` | yes (no storage dependency) |
| Oxigraph storage adapter | `rdf` | works directly on a store |
| Data catalogs | `datacatalog` | works on any `RdfStore`; own storage adapters |
| Multi-graph routing | `graph` | needs `storage` |
| OWL, SKOS | `owl`, `skos` | each needs only `core` + a store |
| External import, registry, projects | `import`, `registry`, `project` | `registry`/`project` need `storage` |
| Classification, embeddings, inference | `classify`, `embedding`, `inference` | trait-based, no engine types |
| Document extraction | `document`, `mineru` | `mineru` links Python only with `python` |
| Command dispatch | `application` | pulls every layer |
| Transports | `http`, `mcp` | optional, need `application` |

The `ontology-cli` crate is deliberately not re-exported: it is a remote client
binary, not part of the embeddable engine.

Facts that hold in every configuration:

- Storage is synchronous (RocksDB); async interfaces call it from blocking
  workers or from the current runtime.
- Every command family converges on `ApplicationService::execute`; HTTP, CLI,
  and MCP contain no domain logic.
- OWL schema, SKOS taxonomy, instances, provenance, and extracted documents are
  all plain RDF in reserved graphs; there is no second database.
- `core` uses no Oxigraph types, so custom storage only implements `RdfStore`.

---

## 2. Cargo features

| Feature | Default | Compiles in | Pulls in |
|---|---|---|---|
| `application` | **yes** | `application`, `Cubecast` | every feature below except transports |
| `storage` | via `application` | `rdf` | `ontology-rdf` (Oxigraph, RocksDB) |
| `datacatalog` | via `application` | `datacatalog` | `ontology-datacatalog` |
| `graph` | via `application` | `graph` | `ontology-graph`, `storage` |
| `owl` | via `application` | `owl` | `ontology-owl` |
| `skos` | via `application` | `skos` | `ontology-skos` |
| `classify` | via `application` | `classify` | `ontology-classify` |
| `embedding` | via `application` | `embedding` | `ontology-embedding` |
| `inference` | via `application` | `inference` | `ontology-inference` |
| `import` | via `application` | `import` | `ontology-import` |
| `registry` | via `application` | `registry` | `ontology-registry`, `storage` |
| `project` | via `application` | `project` | `ontology-project` |
| `document` | via `application` | `document` | `ontology-document` |
| `mineru` | via `application` | `mineru` | `ontology-mineru`, `document` |
| `http` | no | `http` | `ontology-api`, `application` |
| `mcp` | no | `mcp` | `ontology-mcp`, `application` |
| `python` | no | nothing on its own | `ontology-mineru/python` (links libpython) |

Always compiled: `core` (re-exported as `cubecast::core`) and `prelude`.

Notes:

- `graph` implies `storage`; `registry` implies `storage`; `application` implies
  everything and cannot be combined with "lean" expectations.
- `mineru` without `python` still compiles and exposes `MinerUExtractor`, which
  reports the capability as unsupported and explains how to enable it. Use
  `--features application,python` to turn extraction on.
- `python` activates the `ontology-mineru` dependency, but the `mineru` module
  itself is gated on the `mineru` feature.
- `http` and `mcp` depend on `application`, because they need
  `ApplicationService` or `OntologyCommand` dispatch.
- The `library` integration test is declared with
  `required-features = ["application"]`.

Typical configurations:

```toml
# Full engine
cubecast = { path = "crates/cubecast" }

# Store and manage schemas, no application service
cubecast = { path = "crates/cubecast", default-features = false,
             features = ["storage", "owl", "skos"] }

# Engine plus embedded HTTP server
cubecast = { path = "crates/cubecast", features = ["http"] }
```

---

## 3. Module map

| Module | Contents |
|---|---|
| `core` | `Command`/`CommandResult`, `Config`, `Error`/`Result`, `Id`, `NamespaceRegistry`, `RdfStore`/`RdfTransaction`/`OntologyService`, RDF model, `GraphKind`, OWL/SKOS/semantic/registry/project/document/job types |
| `core::command` | `Command` and the nine family enums; `ResourceResult`, `CollectionResult`, `OperationReport` |
| `core::model` | `Term`, `Literal`, `GraphName`, `Quad`, `QuadPattern`, `QueryResult`, `Instance`, `NewInstance`, `InstancePatch`, `InstanceQuery`, `Statement`, `StatementId`, `StatementInput`, `Relationship` |
| `core::rdf` | `RdfStore`, `RdfTransaction`, `OntologyService`, `load_instance` |
| `core::owl` | `OntologyManager` trait, `OwlClass`, `OwlProperty`, `Restriction`, `PropertyKind`, `PropertyCharacteristic`, `ClassQuery`, `PropertyQuery`, `ValidationReport`, `OntologyVersion` |
| `core::skos` | `TaxonomyManager` trait, `ConceptScheme`, `Concept`, `ConceptCollection`, `LocalizedText`, `SkosRelation`, `TaxonomyQuery`, `TaxonomyReport`, `SchemeVersion` |
| `core::semantic` | `ClassificationOptions`, `Classification`, `ClassificationStrategy`, `EmbeddingRecord`, `VectorRecord`, `VectorFilter`, `VectorMatch`, `InferenceOptions`, `InferencePreview`, `InferenceReport`, `ApplyPolicy`, `EmbeddingProvider`, `VectorIndex` |
| `core::external` | `ImportRequest`, `ExternalOntology`, `ClassMapping`, `PropertyMapping`, `MappingReport`, `ExternalOntologyRegistry` |
| `core::registry` | `IngestRequest`, `Catalog`, `Asset`, `ReleaseCandidate`, `Release`, `RegistryResult`, `TermSummary`, `DiffReport`, `Profile`, `DEFAULT_PAGE_SIZE` |
| `core::project` | `NewProject`, `Project`, `Goal`, `Requirement`, `WorkItem`, `WorkKind`, `TaskEvent`, `Deliverable`, `ProjectResult`, `ProjectSnapshot` |
| `core::document` | `ExtractionRequest`, `ExtractionMode`, `TextFormat`, `ExtractionOutput`, `StructuredDocument`, `DocumentExtractor`, `CacheIdentity` |
| `core::job` | `JobRequest`, `JobState`, `JobStatus` |
| `core::graph` | `GraphKind` and the reserved graph IRIs |
| `core::namespace` | Prefix constants and `NamespaceRegistry` |
| `core::config` | `Config` and every section type |
| `rdf` | `OxigraphStore`, `OxigraphTransaction`, `LocalFederation`, `RdfFormat`, `parse_quads` |
| `datacatalog` | `CatalogManager`, `CatalogDocument`, `LocalCatalogRepository`, `load_local`, `Entity`/`EntityNode`, the complete catalog model, `PolicyEvaluator`/`AccessRequest`/`AccessDecision`, `FilesystemAdapter`, `ObjectStoreAdapter`, `MappingService`, `SqlLookupProvider` |
| `graph` | `GraphBackend`, `GraphCatalog`, `GraphAdmin`, `MultiStore`, `CatalogSnapshot`, `StoreHandle`, `REGISTRY_GRAPH_IRI` |
| `owl` | `OwlManager` |
| `skos` | `SkosManager` |
| `classify` | `MatchingClassifier`, `ClassificationService` |
| `embedding` | `HashingEmbeddingProvider`, `InMemoryVectorIndex`, `EmbeddingService` |
| `inference` | `RuleInferenceEngine` |
| `import` | `ExternalOntologyManager` |
| `registry` | `RegistryService`, `RegistryRepository`, `ArtifactStore`, `FilesystemArtifactStore`, key/hash helpers |
| `project` | `ProjectService`, `ProjectRepository` |
| `document` | `DocumentService`, `detect_schema`, `parse_document`, `map_document`, `ArtefactStore` |
| `mineru` | `MinerUExtractor`, `python_enabled`, manifest types |
| `application` | `ApplicationService`, `InstanceService`, `JobManager`, `JobContext` |
| `http` | `router`, `serve`, `ServeOptions`, `AppState`, `ApiError` |
| `mcp` | `McpServer`, `Policy`, `AccessMode`, `Resolver`, `HttpService` |
| `prelude` | Common re-exports |

---

## 4. Engine

`cubecast::Cubecast` is available with `application`.

```rust
pub struct Cubecast {
    backend: Option<GraphBackend>,
    service: ApplicationService,
}
```

### 4.1 Constructors

| Constructor | Signature | Storage | Bootstrap |
|---|---|---|---|
| `in_memory` | `fn in_memory() -> Result<Self>` | `StorageConfig::default()` (memory) | internal OWL schema seeded |
| `open` | `fn open(path: impl Into<PathBuf>) -> Result<Self>` | persistent at `path` | internal OWL schema seeded |
| `from_config` | `fn from_config(config: &Config) -> Result<Self>` | as configured | schema, namespaces, registry, projects, extraction |
| `from_store` | `fn from_store(store: Arc<dyn RdfStore>) -> Self` | caller supplied | none |

`in_memory` and `open` both go through `GraphBackend::single`, which opens one
store and calls `OxigraphStore::bootstrap_schema` (idempotent: the second call
inserts nothing). They do not attach the semantic registry, project layer, or
document service, and they use the built-in namespaces only.

`from_config` calls `Config::validate`, then `GraphBackend::from_config`
(single-store or registry mode), then builds
`ApplicationService::new(backend.rdf_store())` with:

1. `with_namespaces(config.namespace_registry()?)`
2. `with_semantic_layer(config)?` — registry, then projects
3. `with_configured_documents(config)?` — only when `[extraction].enabled`

This is the same sequence as `ontology_api::serve`.

`from_store` wraps the store with no bootstrap; with the bundled storage, call
`OxigraphStore::bootstrap_schema` first.

### 4.2 Accessors and execution

| Method | Returns |
|---|---|
| `service()` | `&ApplicationService` |
| `store()` | `&Arc<dyn RdfStore>` |
| `backend()` | `Option<&GraphBackend>` (`None` for `from_store`) |
| `execute(Command)` | `Result<CommandResult>`, `async` |

`execute` delegates to `ApplicationService::execute`. `Cubecast` itself does not
implement `OntologyService`; take `engine.service()` (or wrap it in an `Arc`)
when an API requires `Arc<dyn OntologyService>`.

---

## 5. Configuration

`core::config::Config` is `Serialize + Deserialize + Default + PartialEq`.
Every section is `#[serde(default)]`, so an empty TOML document is
`Config::default()`.

| Section | Type | Default highlights |
|---|---|---|
| `storage` | `StorageConfig` | `backend = "memory"`, no path, read-write, engine default open-files |
| `logging` | `LoggingConfig` | filter `info`, text output |
| `namespaces` | `BTreeMap<String, String>` | empty (built-ins always present) |
| `graphs` | `GraphsConfig` | disabled, root `./data/graphs`, `sync = "startup"`, `update_policy = "strict"` |
| `registry` | `RegistryConfig` | artifact dir `./data/registry`, 50 MiB sources/uploads, 4 MiB sync, remote off, base URL `http://127.0.0.1:8080` |
| `project` | `ProjectConfig` | `base_iri = "urn:onto:project:"` |
| `limits` | `LimitsConfig` | 8 blocking tasks, page size 1000 |
| `extraction` | `ExtractionConfig` | disabled, mode `both`, format `markdown`, `./data/extractions`, shim `./python`, backend `pipeline`, tier `default`, 200 MiB input, concurrency 1, 900 s timeout, 5 MiB inline text |

### 5.1 Loading

| Method | Behaviour |
|---|---|
| `Config::from_toml_str(&str)` | parse TOML; errors are `Error::Config` |
| `Config::from_file(path)` | read and parse; errors are `Error::Config` |
| `Config::load(Option<&Path>)` | parse the file when it exists, else defaults, then `apply_env` |
| `apply_env()` | `ONTO_STORAGE_PATH` forces persistent storage; `ONTO_LOG` replaces the filter |
| `validate()` | all invariants below |
| `namespace_registry()` | built-ins plus `[namespaces]`, validated |
| `database_path()` | `None` for memory; error for persistent without a path |

`validate` checks, in order: storage path, `limits.max_blocking_tasks != 0`,
`limits.max_page_size != 0`, namespace validity, `graphs_config`,
`registry_config`, `project_config`, `extraction_config`.

`graphs_config` (only when `enabled`): requires `graphs.registry`, requires
persistent storage, and rejects `..` in `graphs.root`.

`registry_config`: non-empty `artifact_dir` without `..`, non-zero byte limits,
`max_sync_bytes <= max_source_bytes`, `allow_remote` requires `remote_hosts`,
host entries are non-empty and wildcard-free except a lone `*`, and
`public_base_url` is HTTP(S).

`extraction_config` (only when enabled): `shim_path`, optional `venv`, and
optional `model_source` must exist; `max_input_bytes`, `timeout_seconds`,
`max_text_bytes`, and `max_concurrency` must be non-zero.

### 5.2 Namespaces

`NamespaceRegistry::with_builtins` contains:

| Prefix | Namespace | Prefix | Namespace |
|---|---|---|---|
| `rdf` | `http://www.w3.org/1999/02/22-rdf-syntax-ns#` | `sh` | `http://www.w3.org/ns/shacl#` |
| `rdfs` | `http://www.w3.org/2000/01/rdf-schema#` | `dcat` | `http://www.w3.org/ns/dcat#` |
| `owl` | `http://www.w3.org/2002/07/owl#` | `adms` | `http://www.w3.org/ns/adms#` |
| `xsd` | `http://www.w3.org/2001/XMLSchema#` | `prof` | `http://www.w3.org/ns/prof#` |
| `skos` | `http://www.w3.org/2004/02/skos/core#` | `void` | `http://rdfs.org/ns/void#` |
| `dcterms` | `http://purl.org/dc/terms/` | `oreg` | `urn:onto:registry:` |
| `schema` | `https://schema.org/` | `pm` | `urn:onto:project:` |
| `foaf` | `http://xmlns.com/foaf/0.1/` | `onto` | `urn:onto:schema:` |
| `prov` | `http://www.w3.org/ns/prov#` | `system` | `urn:onto:system:` |
| | | `data` | `urn:onto:data:` |
| | | `ex` | `https://example.org/` |

API: `empty()`, `insert(prefix, namespace)`, `get(prefix)`, `prefixes()`,
`resolve("prefix:local")`, `shorten(&Id)`, `NamespaceRegistry::onto(local)`.
`insert` validates both the prefix syntax and the namespace IRI.

### 5.3 Reserved graphs

| `GraphKind` | IRI | Holds |
|---|---|---|
| `Schema` | `urn:onto:system:schema` | internal OWL schema |
| `Taxonomy` | `urn:onto:system:taxonomy` | SKOS schemes, concepts, collections |
| `External` | `urn:onto:system:external` | external ontology metadata and mappings |
| `Asserted` | `urn:onto:data:asserted` | instance statements (default for `NewInstance`) |
| `Inferred` | `urn:onto:data:inferred` | applied inference |
| `Classification` | `urn:onto:data:classification` | classification records |
| `Provenance` | `urn:onto:data:provenance` | sources and derivation metadata |

`urn:onto:system:graphs` holds the materialised multi-graph registry
(`REGISTRY_GRAPH_IRI`).

---

## 6. Commands and results

`Command` is an adjacently tagged enum with `family` and `command` keys:

```json
{"family":"rdf","command":{"action":"listGraphs"}}
```

| Family | Enum | Actions |
|---|---|---|
| `Rdf` | `RdfCommand` | `createInstance`, `getInstance`, `listInstances`, `updateInstance`, `deleteInstance`, `listStatements`, `addStatements`, `deleteStatements`, `getRelationships`, `query`, `update`, `listGraphs`, `import`, `export`, `clearGraph` |
| `Ontology` | `OntologyCommand` | `createClass`, `getClass`, `listClasses`, `updateClass`, `deleteClass`, `createProperty`, `getProperty`, `listProperties`, `updateProperty`, `deleteProperty`, `classHierarchy`, `validate`, `createOntology`, `getOntology`, `deleteOntology`, `listOntologies`, `updateOntology`, `ontologyVersions`, `applicableProperties`, `applicableClasses` |
| `Taxonomy` | `TaxonomyCommand` | `createScheme`, `getScheme`, `listSchemes`, `updateScheme`, `deleteScheme`, `schemeVersions`, `createConcept`, `getConcept`, `listConcepts`, `updateConcept`, `deleteConcept`, `searchConcepts`, `addRelation`, `removeRelation`, `listRelations`, `descendants`, `ancestors`, `conceptTree`, `moveConcept`, `mergeSchemes`, `validateTaxonomy`, `createCollection`, `getCollection`, `listCollections`, `deleteCollection` |
| `External` | `ExternalCommand` | `import`, `get`, `list`, `sync`, `delete`, `mapClass`, `mapProperty`, `listClassMappings`, `listPropertyMappings`, `validateMappings` |
| `Semantic` | `SemanticCommand` | `classify`, `classifyBatch`, `listClassifications`, `overrideClassification`, `reviewClassification`, `reclassify`, `generateEmbeddings`, `searchSimilar`, `listEmbeddings`, `deleteEmbeddings`, `previewInference`, `applyInference`, `explainInference` |
| `Job` | `JobCommand` | `submit`, `get`, `list`, `results`, `cancel`, `retry` |
| `Document` | `DocumentCommand` | `extract`, `get` |
| `Registry` | `RegistryCommand` | catalogs, assets, candidates, analysis/validation, publication, releases, terms, imports, statistics, diff, archive, reports, profiles, search |
| `Project` | `ProjectCommand` | `create`, `get`, `list`, `update`, goals, requirements, work items, transitions, assignment, deliverables, linking, acceptance, snapshot, overview, timeline, dependencies |

`CommandResult` serializes with a `type` tag:

| Variant | JSON `type` | Payload |
|---|---|---|
| `Resource` | `resource` | `id`, `kind`, `resource` |
| `Collection` | `collection` | `items`, `count`, `limit`, `offset` |
| `Query` | `query` | `resultType` = `solutions`/`boolean`/`graph` |
| `Report` | `report` | `operation`, `affected`, optional `message` |
| `Validation` | `validation` | OWL `ValidationReport` |
| `Taxonomy` | `taxonomy` | `TaxonomyReport` |
| `Mapping` | `mapping` | `MappingReport` |
| `Classifications` | `classifications` | `items` |
| `Embeddings` | `embeddings` | `items` |
| `Similarity` | `similarity` | `items` |
| `Preview` | `preview` | `InferencePreview` |
| `Inference` | `inference` | `InferenceReport` |
| `Export` | `export` | `format`, `data` |
| `Job` | `job` | `JobStatus` |
| `Document` | `document` | `ExtractionOutput` |
| `Registry` | `registry` | `RegistryResult` |
| `Project` | `project` | `ProjectResult` |

Dispatch notes:

- `Registry` commands without a configured registry return
  `Error::Unsupported { operation: "registry is not configured" }`; likewise
  projects and documents.
- `Job::submit` requires a Tokio runtime (`Handle::try_current`).
- `List*` commands return `CollectionResult`; single-resource commands return
  `ResourceResult` with the serialized resource.
- `Export` returns the document inline; jobs exist for large imports/exports.

---

## 7. Storage and the RDF model

### 7.1 Model types

| Type | Shape |
|---|---|
| `Id` | validated absolute IRI; `as_str`, `into_string`, `local_name`, `namespace` |
| `Term` | `Iri(Id)`, `BlankNode(String)`, `Literal(Literal)`; `iri`, `string`, `language_tagged`, `as_iri` |
| `Literal` | lexical value, datatype, optional language |
| `GraphName` | `Default`, `Iri(Id)`, `BlankNode(String)` |
| `Quad` | subject (IRI or blank node), predicate (`Id`), object (`Term`), graph |
| `QuadPattern` | optional subject/predicate/object/graph; `new`, `with_*`, `with_quad` |
| `QueryResult` | `Solutions { variables, rows }`, `Boolean(bool)`, `Graph(Vec<Quad>)`; `count()` |
| `Statement` | one quad plus its `StatementId`, kind, and provenance |
| `StatementId` | deterministic hash of the quad's canonical N-Triples form |
| `NewInstance` | `id`, `types`, `properties: BTreeMap<Id, Vec<Term>>`, optional `graph`, optional `source` |
| `InstancePatch` | optional replacement `types`; `properties` maps an `Id` to `Some(values)` (replace) or `None` (remove) |
| `InstanceQuery` | optional `graph` and `type_filter`, `limit` (default 100), `offset` |
| `Relationship` | `direction`, `predicate`, `other`, derived from the store |

Terms and results serialize with tags, for example
`{"term":"iri","value":"https://example.org/a"}`.

### 7.2 `RdfStore`

```rust
pub trait RdfStore: Send + Sync {
    fn get(&self, pattern: QuadPattern) -> Result<Vec<Quad>>;
    fn insert(&self, quads: &[Quad]) -> Result<()>;
    fn delete(&self, quads: &[Quad]) -> Result<()>;
    fn query(&self, sparql: &str) -> Result<QueryResult>;
    fn update(&self, sparql: &str) -> Result<()>;
    fn graphs(&self) -> Result<Vec<GraphName>>;
    // provided:
    fn load_from_slice(..) -> Result<u64>;    // Unsupported by default
    fn serialize(..) -> Result<String>;       // Unsupported by default
    fn transaction(&self) -> Result<Box<dyn RdfTransaction + '_>>; // Unsupported
    fn contains(&self, quad: &Quad) -> Result<bool>;
    fn len(&self) -> Result<usize>;
    fn is_empty(&self) -> Result<bool>;
}
```

`RdfTransaction` has `insert`, `delete`, and `commit(self: Box<Self>)`; dropping
an uncommitted transaction rolls back. Query semantics: the default graph is
the unnamed graph, and managed data is in named graphs, so SPARQL must use
`GRAPH <urn:onto:data:asserted> { ... }` (or `FROM`).

`load_instance(&dyn RdfStore, &Id, Option<&GraphName>)` reads one instance,
defaulting to `urn:onto:data:asserted`.

### 7.3 `OxigraphStore`

| Method | Purpose |
|---|---|
| `in_memory()` | throwaway store |
| `open(path)` / `open_with_max_open_files(path, n)` | persistent store |
| `open_read_only(path)` | read-only handle |
| `open_with(&StorageConfig)` | config-driven open |
| `inner()` | Oxigraph `Store` |
| `bootstrap_schema()` | load `system:schema` once; returns inserted count |
| `quad_count()`, `flush()`, `optimize()`, `validate()` | maintenance |
| `backup(path)` | on-disk backup |
| `load_from_reader`, `load_from_slice`, `bulk_load_from_slice` | parsing/loading |
| `dump_to_writer`, `dump_to_string`, `dump_graph_to_*` | serialization |
| `query_with_services`, `update_with_services` | local `SERVICE <oxigraph://…>` federation |

`RdfFormat`: `Turtle` (`turtle`), `NTriples` (`ntriples`), `NQuads` (`nquads`),
`TriG` (`trig`), `RdfXml` (`rdfxml`), `JsonLd` (`jsonld`), each with a short
name and media type. `parse_quads` parses into the core model.

---

## 8. Multi-graph backend

`GraphBackend` is the only type an interface needs.

| Member | Behaviour |
|---|---|
| `single(&StorageConfig)` | one store, no registry, schema bootstrapped |
| `from_config(&Config)` | validates; single mode when `graphs.enabled` is false; otherwise syncs the RDF/XML registry and opens satellites |
| `rdf_store()` | `Arc<dyn RdfStore>` for the application service (plain store in single mode, router in registry mode) |
| `admin()` / `administrator()` | `GraphAdmin` / `GraphAdminImpl` |
| `catalog()` | `GraphCatalog` snapshot API |
| `store()` | `MultiStore` router |
| `main()` | the main `StoreHandle` |

Registry mode:

- `graphs.registry` is an RDF/XML root configuration; it is validated and
  materialised into `urn:onto:system:graphs`.
- `graphs.root` holds satellite store directories; `..` is rejected.
- `GraphsSync::OnStartup` (default) syncs during `from_config`;
  `GraphsSync::Manual` requires a previously synced registry.
- `UpdatePolicy::Strict` rejects a write that spans stores before writing;
  `UpdatePolicy::Split` executes one group per store without cross-store
  rollback.
- Routing is by graph and namespace. `SERVICE <oxigraph://…>` clauses reach
  satellites in process.
- `CatalogSnapshot` is immutable: `StoreHandle`s carry identity, path, role,
  access, layout, generation, namespaces, health, and an optional store handle.

`GraphAdmin`/`GraphAdminImpl` expose registry sync, store registration and
validation (`StoreValidation`), health, and backups (`GraphBackupReport`).

---

## 9. OWL schema

`core::owl` defines the model and the `OntologyManager` trait; `owl::OwlManager`
implements it over `RdfStore` and persists to `urn:onto:system:schema`.

### 9.1 Types

`OwlClass { id, labels, comments, sub_class_of, equivalent_classes,
disjoint_with, restrictions, deprecated }` — labels and comments are
`BTreeMap<language, text>` (`""` = untagged). Builders: `new`, `with_label`,
`with_comment`, `with_superclass`, and equivalents for the remaining fields.

`OwlProperty { id, kind, labels, comments, sub_property_of,
equivalent_properties, domain, range, inverse_of, characteristics, deprecated }`.
`PropertyKind` is `Object`, `Datatype`, or `Annotation`.
`PropertyCharacteristic` covers `Functional`, `InverseFunctional`, `Transitive`,
`Symmetric`, `Asymmetric`, `Reflexive`, `Irreflexive` (`ALL` in that order).

`Restriction` (attached through `rdfs:subClassOf`): `SomeValuesFrom`,
`AllValuesFrom`, `HasValue`, `MinCardinality`, `MaxCardinality`, and
`ExactCardinality`, each with an optional filler class for qualified
cardinality.

`Ontology { id, labels, comments, version_info, version_iri, imports }`.

Queries: `ClassQuery { parent, label_contains, limit = 100, offset }`,
`PropertyQuery { kind, label_contains, limit = 100, offset }`.
`GraphScope::Schema` or `GraphScope::Graph(GraphName)` selects validation scope.

### 9.2 Manager API (all `async`)

`create_class`, `update_class`, `delete_class`, `get_class`, `list_classes`,
`create_property`, `update_property`, `delete_property`, `get_property`,
`list_properties`, `hierarchy`, `validate`, `create_ontology`, `get_ontology`,
`list_ontologies`, `update_ontology`, `delete_ontology`, `ontology_versions`,
`applicable_properties`, `applicable_classes`.

- `update_class`/`update_property` replace the stored definition.
- `delete_*` return the number of removed statements.
- `hierarchy(class)` returns the subclass hierarchy around one class.
- `validate(scope)` returns `ValidationReport { scope, checked_classes,
  checked_properties, issues }` with `is_valid()` and `errors()`.
- `update_ontology` records a version; `ontology_versions` lists them.
- `applicable_properties(class)` includes restrictions; `applicable_classes`
  finds classes whose restrictions mention the given properties.

`OwlManager::new(Arc<dyn RdfStore>)`.

---

## 10. SKOS taxonomy

`core::skos` defines the model and `TaxonomyManager`; `skos::SkosManager`
implements it over `RdfStore` and persists to `urn:onto:system:taxonomy`.

### 10.1 Types

`ConceptScheme { id, labels, definitions, top_concepts, version }` —
`BTreeMap<language, text>` for labels/definitions plus `hasTopConcept` values.

`Concept { id, scheme, pref_labels, alt_labels, hidden_labels, definitions,
notations, broader, narrower, related, deprecated }`.
`LocalizedText { value, language: Option<String> }`; `LocalizedText::new`
treats an empty language as untagged.

`ConceptCollection { id, scheme, labels, members }`.

`SkosRelation`: `Broader`, `Narrower`, `Related`, `ExactMatch`, `CloseMatch`,
`BroadMatch`, `NarrowMatch`, `RelatedMatch`.

`TaxonomyQuery { scheme, label_contains, limit = 100, offset }`.

### 10.2 Storage rule

Storage is canonical: only `skos:broader` edges and one direction of each
symmetric relation are written, and inverse readings (`narrower`) are derived
on load. A broader/narrower pair therefore cannot disagree.

### 10.3 Manager API (all `async`)

`create_scheme`, `update_scheme`, `delete_scheme`, `get_scheme`, `list_schemes`,
`scheme_versions`, `create_concept`, `update_concept`, `delete_concept`,
`get_concept`, `list_concepts`, `search`, `add_relation`, `remove_relation`,
`relations`, `descendants`, `ancestors`, `tree`, `move_concept`,
`merge_schemes`, `validate`, `create_collection`, `get_collection`,
`list_collections`, `delete_collection`.

- `create_concept` rejects a duplicate preferred label within one scheme.
- `add_relation` rejects cycles and unknown targets; `remove_relation`
  requires the source concept and deleting a missing edge is a no-op.
- `search` matches preferred, alternative, and hidden labels plus notations,
  optionally scoped to a scheme.
- `descendants`/`ancestors` are transitive; `tree` returns nested
  `ConceptTree` values for a scheme.
- `move_concept` changes the parent and/or scheme; `merge_schemes` reports what
  moved.
- `validate(Some(scheme))` scopes to one scheme; `None` validates the store.
  `TaxonomyReport { scheme, checked_concepts, issues }` has `is_valid()` and
  `errors()`.
- `update_scheme` records a version.

`SkosManager::new(Arc<dyn RdfStore>)`.

---

## 11. External ontologies

`import::ExternalOntologyManager` implements
`core::external::ExternalOntologyRegistry` over `RdfStore`. Documents keep their
original IRIs and live in a dedicated graph (override with `graph`); the
registry entry records source, format, version metadata, and counts.

`ImportRequest { source, ontology, format, graph }` — `source` is a path or URI;
`ontology` overrides `owl:Ontology` discovery; `format` defaults to inference
from the path.

Manager methods: `import`, `import_from_slice`, `sync`, `get`, `list`,
`delete`, `map_class`, `map_property`, `list_class_mappings`,
`list_property_mappings`, `validate_mappings`.

Mappings are validated records between an external term and an internal term.
`validate_mappings` checks that both sides are declared and returns
`MappingReport { checked, issues }` with `is_valid()`.

---

## 12. Classification, embeddings, inference

### 12.1 Classification

`ClassificationStrategy`: `Exact`, `Normalized`, `Token`, `Fuzzy`, `Rules`,
`Semantic`, `Hybrid`, `Manual`. `Hybrid` is a weighted combination of the
available strategies; `Manual` records overrides.

`ClassificationOptions`:

| Field | Default | Meaning |
|---|---|---|
| `scheme` | `None` | restrict candidates to one scheme |
| `strategies` | empty | empty ⇒ `[Hybrid]` |
| `threshold` | `0.5` | minimum confidence |
| `max_results` | `5` | per-instance cap |
| `attributes` | empty | attributes to match; empty ⇒ all literals |
| `language` | `None` | prefer one language |
| `include_ancestors` | `false` | also match broader concepts |
| `persist` | `true` | store classification records |
| `graph` | `None` | instance graph override |

`Classification { id, instance, concept, scheme, confidence, strategy,
matched_attributes, taxonomy_version, manual, status, classified_at,
explanation }`. `ReviewStatus` distinguishes automatic, approved, rejected, and
manual records; `Explanation` carries the summary, per-strategy evidence,
matched attributes, rules, inherited properties, mappings, validation notes, and
rejections.

`classify::MatchingClassifier` is pure matching logic;
`classify::ClassificationService` adds instance loading, persistence, and
reclassification. `ClassificationService::new(store, taxonomy)` plus
`with_embedding_provider` and `with_rules`.

### 12.2 Embeddings

`EmbeddingProvider` (async): `embed(&[String]) -> Vec<Embedding>`,
`dimensions()`, `model_id()`, `model_version()` (default `"1"`).
`VectorIndex` (async): `upsert`, `search(vector, limit, filter, metric)`,
`delete`.

Bundled implementations: `HashingEmbeddingProvider::new(dimensions)` — a
deterministic local hashing provider, panics on zero dimensions (use
`try_new`) — and `InMemoryVectorIndex`. `ApplicationService` uses 128
dimensions and an in-process index. Vectors live in the index; only metadata
(`EmbeddingRecord`, `model_id`, dimensions, text hash, timestamp) is written as
RDF.

`EmbeddingService::new(store, provider, index)` derives one embedding per
selected attribute and one aggregate embedding per instance.
`VectorFilter { instance, attribute, model_id }` narrows similarity search;
`SimilarityMetric` selects the distance.

### 12.3 Inference

`InferenceMethod`: `Subclass`, `Subproperty`, `Domain`, `Range`, `Mapping`,
`Classification`, `Rule`. The first four are formal OWL entailments
(`is_formal()`); the rest are heuristic.

`InferenceOptions` defaults: `include_external = true`,
`include_classification = true`, `include_inherited = true`, no rules, instance
graph from the command, target graph `None` (writes go to
`urn:onto:data:inferred`).

`RuleInferenceEngine::new(store, ontology, taxonomy)` with
`with_external(registry)`. It always previews before writing:

| Command | Behaviour |
|---|---|
| `PreviewInference` | computes classes, properties, statements, applicable terms, explanation; writes nothing |
| `ApplyInference` | writes only under the supplied `ApplyPolicy` |
| `ExplainInference` | returns the preview with reasons and rejections |

`ApplyPolicy`: `Suggest` (recommendations only), `Review` (requires approval),
`Automatic { threshold }` (apply at or above the threshold). Formal entailments
and heuristic recommendations are marked separately, so callers can filter.

---

## 13. Jobs

`JobManager` (in `application`) runs on the current Tokio runtime with a
semaphore of 4 workers. `submit` fails with `Unsupported` outside a runtime.

`JobRequest` kinds: `ClassifyBatch`, `EmbedBatch`, `InferBatch`,
`ReclassifyBatch`, `RdfImport`, `RdfExport`, `ExternalImport`, `ExternalSync`,
`DocumentExtract`.

`JobStatus { id, kind, state, progress, processed, total, attempts, message,
error, result, created_at, started_at, finished_at }`.
`JobState`: `Queued`, `Running`, `Completed`, `Failed`, `Cancelled`.

`submit`, `get` (also used by `Results`), `list` (creation order), `cancel`
(fails with `Conflict` once terminal), `retry` (re-enqueues from the stored
request). Job records are in-process: they do not survive a restart.

---

## 14. Documents

`document` handles MinerU artefacts without CPython:

- `detect_schema` / `parse_document` recognise `middle.json`, structured
  content, content lists, and legacy middle JSON.
- Normalisation produces `core::document::StructuredDocument`.
- `text` provides the continuous projection and Markdown-to-plain conversion.
- `ids` and `ArtefactStore` provide content-addressed run directories and the
  extraction cache (`CacheIdentity`).
- `map_document` / `write_document` map to RDF (DoCO, BIBO, Schema.org,
  PROV-O) as `DocumentMapping`.

`DocumentService::new(extractor, ExtractionConfig)` with `with_rdf(store)`
runs a `DocumentExtractor` on a blocking worker, validates the result against
the requested mode, caches by content identity, and persists the mapping.

`ExtractionRequest { source, mode, text_format, output_dir, force }`.
`ExtractionMode`: `Structured`, `Text`, `Both` (default).
`TextFormat`: `Markdown` (default), `Plain`.
`ExtractionOutput { document_id, run_id, mode, document?, text?, artefacts,
provenance, warnings }`; `validate()` rejects a mode/projection mismatch.

`mineru::MinerUExtractor::from_config(&ExtractionConfig)` embeds CPython,
imports the repository shim, and parses the produced artefacts. Without the
`python` feature, `python_enabled()` is false and extraction commands report
`Unsupported`; `ApplicationService::with_configured_documents` returns
`Error::Config` when extraction is enabled in such a build.

---

## 15. Semantic registry

`registry::RegistryService::new(store, RegistryConfig)` (and
`with_artifacts` for a custom `ArtifactStore`) manages content-addressed
artifacts under `registry.artifact_dir` and immutable release metadata.

Lifecycle: catalog → asset → ingest source (`IngestRequest { catalog, source,
data, asset_iri, version, format, title }`) → candidate → analyze → validate
against a profile → publish with a channel (default `stable`). Publishing
creates an immutable `Release`; the release records terms, imports, statistics,
and validation reports.

Operations include listing/getting catalogs, assets, candidates, releases,
release terms, terms, imports, statistics, diffs between releases, search over
catalogs/terms/namespaces/dependencies, archiving a release with an optional
successor, and profile creation.

Remote retrieval is opt-in: `allow_remote` plus an exact `remote_hosts`
allowlist (`*` means all). Size limits are enforced per source and upload, and
`max_sync_bytes` selects the background-job path. `require_resolved_imports`
blocks publication when an import is unresolved.
`RegistryService::download(release, format)` returns bytes and a filename for
interface layers.

`RegistryResult` mirrors the resource: `Catalog(s)`, `Asset(s)`,
`Candidate(s)`, `Release(s)`, terms, statistics, diff, reports, profiles, and
search results.

---

## 16. Projects

`project::ProjectService::new(store, ProjectConfig, registry)` requires a
`RegistryService`; `ApplicationService::with_semantic_layer` wires both.

Commands cover: create/get/list/update project; add/list goals; add/list
requirements; add/list work items (`WorkKind::WorkPackage`, `Task`,
`Milestone`, optionally parented, with assignee and due date); transition
(`Start`, `Block`, `Unblock`, `Complete`, `Cancel`); assign; add/list
deliverables (kinds, target asset/release, acceptance criteria); link a
deliverable to a published release; accept a deliverable against registry
evidence (optional extra evidence or criterion); snapshot; overview; timeline;
dependencies.

Generated identifiers use `project.base_iri`. Acceptance is evidence-backed:
the deliverable must link a released, non-archived release with a passing
validation report; an optional criterion must be one of the deliverable's own
acceptance criteria; extra evidence is recorded before the status becomes
`accepted`.

---

## 17. Data catalog

The `datacatalog` feature re-exports `ontology-datacatalog` as
`cubecast::datacatalog`. It has no command family and no HTTP/MCP surface; it
is used directly alongside the engine. `application` enables it.

### 17.1 Entities

The crate stores the design document's entity set as RDF in the same
`RdfStore` abstraction used by the rest of the workspace:

| Area | Types |
|---|---|
| Catalog | `Catalog`, `CatalogRevision`, `CatalogReference` |
| Identity | `User`, `Group`, `Organization`, `ServiceAccount` |
| Application | `Application`, `ApplicationInstance`, `ApplicationBinding` |
| Infrastructure | `Network`, `Host`, `Volume`, `StorageProvider` |
| Data | `Namespace`, `Dataset`, `Resource`, `Collection` |
| Storage | `StorageLocation`, `Replica`, `ReplicaState`, `ReplicaRole`, `StorageManifest` |
| Security | `AccessPolicy` (alias `Policy`), `Permission`, `Capability`, `Credential` |
| Versioning | `Version`, `ChangeSet`, `Snapshot` |
| Federation | `Federation`, `TrustRelationship`, `RemoteEndpoint` |
| Schema | `DataSchema`, `Shape`, `Vocabulary` |

Every type implements `Entity` and encodes through `EntityNode` into quads;
typed decoding is provided for catalog, reference, dataset, resource,
collection, replica, location, provider, namespace, organization, user, group,
application, policy, permission, and capability types. The vocabulary lives
under `urn:onto:catalog:<module>#`; see `datacatalog::vocab`.

### 17.2 Catalog files

`CatalogDocument::new(catalog)` builds a file with `add`, `add_node`, and
`add_reference`, then writes Turtle (`.ttl`) or TriG (`.trig`).
`LocalCatalogRepository::new(root_dir)` plus `load(root_file)`, or the
shortcut `load_local`, returns a `CatalogManager` and a `CatalogLoadReport`.
`load_into(store, root_file)` loads into an existing `RdfStore` for a
persistent manager.

Rules: the root file declares exactly one catalog (or one `kind = root`);
local references resolve relative to the declaring file, stay inside the root,
are canonicalized, and cannot form cycles; remote references (`s3://`,
`http(s)://`) are reported in `unresolved` and never fetched. Limits are 16
depth and 256 files, adjustable with `with_max_depth`/`with_max_files`.

### 17.3 Storage

`CatalogManager::resolve_resource` joins resource → replica → location →
provider → adapter. Register adapters with `register_adapter`. Resolution
first evaluates read access (see 17.5).

- `FilesystemAdapter` confines a canonical root, rejects `..`, rejects
  symlinks that escape, and supports `list`, `stat`, and `read`.
- `ObjectStoreAdapter` binds one bucket plus an optional prefix and resolves a
  root, a prefix, a full `s3://bucket/key`, or a relative key. It is
  reference-only: `stat`, `list`, and `read` return `Unsupported`. It performs
  no network I/O.
- Anything else implements `StorageAdapter`; `StorageRegistry` looks it up by
  provider IRI.

`combine_locator` joins a storage-location root and replica key; absolute
replica locators win.

### 17.4 Mappings

`ResourceMapping` targets one resource or a collection, derives a key by local
name, a property, or a constant, and describes an `ExternalSource` (SQL, HTTP,
object, filesystem, or custom). `MappingService` persists mappings in
`urn:onto:catalog:graph:mappings`, expands collections at lookup time, and
calls the provider registered for the source protocol.

`SqlLookupProvider` builds a `SELECT ... WHERE key = ? LIMIT n` statement from
validated identifiers (or a trusted query override with one `?`) and executes
it through a host `SqlExecutor`. No database driver is bundled.
`ObjectReferenceProvider` turns an object source into a URI record without I/O.
`lookup_resource` restricts a collection mapping to one member;
`lookup_collection` expands the whole collection. Every lookup checks read
access for each expanded resource before calling the provider.

### 17.5 Authorization

`PolicyEvaluator` is attached to every `CatalogManager` and enabled by default.
It evaluates `AccessPolicy` and `Permission` entities, groups and organizations
(including nested membership), application identity, explicit deny rules,
conditions, target ownership, and `Capability` delegations.

- `CatalogManager::resolve_resource` uses the manager's `set_principal` actor
  and requires `read`. `resolve_resource_for(AccessRequest)` takes an explicit
  principal, application, network, action, and attributes.
- Mapping lookups require read access to every target resource.
- Policies apply to the resource and its dataset, collection, and catalog
  ancestors. Dataset `hasPolicy` links and a catalog's `accessPolicy` are
  inherited too. Grants normally name `Permission` entities; when absent, the
  grant IRI's local name is the action. A policy without an effect defaults to
  allow, so design-style policies evaluate without extra triples.
- Deny wins over allow, ownership, and capabilities. Ownership of the dataset or
  owning catalog allows by default; disable it with
  `PolicyEvaluator::with_owner_access(false)`.
- Conditions are exact matches over `action`, `resource`, `principal`,
  `application`, `network`, and caller attributes. A missing attribute fails.
- Capabilities require a trusted issuer (`trust_issuer`), a non-empty signature
  reference, an unexpired timestamp, and subject/action/resource matches.
  Signatures are not cryptographically verified.
- A request with no principal is denied; a catalog with no matching allow is
  denied. `set_policy_evaluation(false)` disables enforcement for trusted
  offline inspection or when an outer layer authorizes callers.

### 17.6 Limitations

No S3 client, SQL driver, cryptographic signature verifier, federation
transport, or graph synchronization. Federation and change-set types are stored
representations. `load_local` returns an in-memory manager; use a persistent
`RdfStore` for durable catalogs. Typed decoding covers the management-critical
types; every other type remains available as an `EntityNode`.


## 18. Transports

### 18.1 HTTP (`http` feature)

`ontology_api::router(AppState)` returns an Axum `Router`;
`serve(ServeOptions)` validates the config, builds `GraphBackend` and
`ApplicationService` exactly like `Cubecast::from_config`, and runs the server.

`ServeOptions { config, bind, api_key, rate_limit_per_minute }`;
`ServeOptions::from_env(config)` reads `ONTO_BIND` (default
`127.0.0.1:8080`), `ONTO_API_KEY` (enables bearer auth), and
`ONTO_RATE_LIMIT` (requests per minute, invalid values ignored).

Routes are grouped per family (`/api/v1/rdf`, `/ontology`, `/taxonomy`,
`/external`, `/semantic`, `/instances`, `/jobs`, `/documents`, `/registry`,
`/projects`, plus `/system/status`, `/system/metrics`, `/config`, and a generic
`/commands`). Handlers only build `Command` values and render
`CommandResult`; `openapi` holds the schema.

### 18.2 MCP (`mcp` feature)

`McpServer::new(Arc<dyn OntologyService>, Policy, Resolver)` exposes six tools:
`rdf`, `ontology`, `semantic`, `jobs`, `registry`, `project`. Every action
becomes a `Command`.

`Policy` defaults: `access = ReadOnly`, `allow_destructive = false`,
`allow_external = false`, `max_results = 100`, `max_export_bytes = 2 MiB`, no
audit log. `Policy::from_env` reads `ONTO_MCP_ACCESS` (`read-only` /
`read-write`), `ONTO_MCP_ALLOW_DESTRUCTIVE=true`, `ONTO_MCP_ALLOW_EXTERNAL=true`,
`ONTO_MCP_MAX_RESULTS`, `ONTO_MCP_MAX_EXPORT_BYTES`, and
`ONTO_MCP_AUDIT_LOG`. Destructive calls additionally require `confirm: true`.

`HttpService` implements `OntologyService` over a remote HTTP API, so the MCP
server can front either a local engine or a running server
(`ONTO_MCP_SERVER`).

---

## 19. Prelude

`use cubecast::prelude::*;` re-exports:

- `Command`, `CommandResult`
- `Config`
- `Error`, `Result`
- `Id`
- `OntologyService`, `RdfStore`
- `ApplicationService` and `Cubecast` (with `application`)
- `OxigraphStore`, `RdfFormat` (with `storage`)

Not in the prelude: command family enums, model types, managers, registry and
project types, transport types. Import the module directly for those.

---

## 20. Errors and panics

### 20.1 `Error`

`core::error::Error` is a `thiserror` enum with variants for `InvalidIri`,
`UnknownPrefix`, `StoreOpen`, `Storage`, `Parse`, `Serialization`, `Query`,
`Update`, `NotFound`, `Conflict`, `AccessDenied`, `Validation`, `Invalid`,
`Config`, `Io`, `Unsupported`, `Extraction`, `Python`, `GraphRegistry`,
`GraphOpen`, `GraphReadOnly`, `GraphPartial`, `Registry`, `Project`, and
`Limit`.

Conventions:

- Invalid input is `Validation` or `Invalid`, with a message.
- Missing resources are `NotFound { kind, id }`.
- State conflicts (terminal job cancel, duplicate preferred label, cycles) are
  `Conflict` or `Validation`.
- A capability the build or configuration lacks is `Unsupported { operation }`.
- Storage failures keep their source and are not stringified.

`core::error::Result<T>` is `std::result::Result<T, Error>`.

### 20.2 Panics

`#![warn(missing_docs)]`; `unsafe_code` is forbidden workspace-wide. Documented
panics:

| Call | Panics when |
|---|---|
| `HashingEmbeddingProvider::new(0)` | dimensions zero; use `try_new` |
| `GraphKind::iri()` | an internal reserved-graph constant is not a valid IRI |
| `NamespaceRegistry::onto(local)` | `urn:onto:schema:` plus `local` is not a valid IRI |

Everything else returns `Result` or `Option`. `Id::new` validates rather than
panicking.

---

## 21. Invariants and limitations

**Invariants**

- The internal schema is seeded by every constructor that opens storage, and
  `bootstrap_schema` is idempotent.
- `from_config` is the same boot sequence as the HTTP server; `in_memory` and
  `open` are deliberately smaller.
- SKOS canonical storage: only `broader` and one direction of each symmetric
  relation are written; inverse readings are derived.
- Inference never writes during preview; application requires an explicit
  `ApplyPolicy`, and only `Automatic` applies without review.
- Classification with `persist = false` computes but stores nothing.
- Commands are transport-neutral values; no interface holds domain logic.
- Statements are identified by a deterministic hash of their canonical
  N-Triples form, so ids survive restarts.

**Deliberate limitations**

1. **No `Cubecast` on lean builds.** `default-features = false` without
   `application` removes `Cubecast` and `ApplicationService`; use the managers.
2. **`in_memory`/`open` do not read `Config`.** They take only a path, attach
   the built-in namespaces, and skip the registry/project/document layers.
   Use `from_config` for the full setup.
3. **`from_store` does not bootstrap.** A store without the internal schema
   will fail schema commands; call `bootstrap_schema` first.
4. **Storage is synchronous.** Async callers should keep heavy SPARQL or bulk
   loads off the executor; the application service already treats jobs as
   background work.
5. **Job records are in-process.** There is no persistence, restart recovery,
   or cross-process cancellation.
6. **Registry and project layers are optional.** Without them, their commands
   return `Unsupported` rather than silently succeeding.
7. **Remote retrieval is allowlist-only.** `allow_remote` without
   `remote_hosts` fails validation.
8. **Document extraction needs CPython.** Without the `python` feature the
   adapter compiles but reports unsupported; enabling extraction in config then
   fails fast.
9. **The semantic vector index is in-process.** `InMemoryVectorIndex` does not
   survive a restart; implement `VectorIndex` for durable similarity search.
10. **The default embedding provider is lexical.** `HashingEmbeddingProvider`
    is deterministic and dependency-free, not a trained model; replace it for
    semantic quality.
11. **Registry releases are immutable.** Corrections require a new candidate
    and release; `archive` only retires a release and points at a successor.
12. **No SPARQL pagination contract.** `Query` returns the full result; list
    commands paginate with `limit`/`offset`, and jobs cover large exports.
13. **MSRV 1.88** for the whole workspace, including consumers of `cubecast`.
14. **Licence MIT** (workspace-wide), version 0.1.0.
