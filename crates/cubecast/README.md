# cubecast

Embeddable RDF/OWL/SKOS ontology engine: storage, schema management, taxonomy,
classification, embeddings, inference, and one shared application service.

`cubecast` is the library entry point to the ontology management system. Add it
to a Rust program to store RDF, manage OWL classes and properties, build SKOS
taxonomies, classify instances, run inference, and dispatch the same commands
the HTTP API, CLI, and MCP server use. The binaries are in this workspace; the
library never depends on them.

- **Engine** — `Cubecast` opens in-memory or RocksDB-backed storage, seeds the
  internal schema, and exposes `ApplicationService` plus typed accessors.
- **Storage** — Oxigraph behind an engine-independent `RdfStore` trait: quads,
  SPARQL 1.1 query/update, transactions, bulk load, serialization, backups.
- **Graphs** — a single store or a multi-graph catalog with registered
  satellites, routing, and `SERVICE` federation.
- **Data catalog** — RDF catalog files with local sub-catalogs, host-directory
  and S3-reference storage adapters, and resource-to-external-source mappings
  with dynamic lookup. See [`datacatalog`](#data-catalog).
- **Schema and taxonomy** — OWL classes, properties, restrictions, versions;
  SKOS schemes, concepts, collections, relations, and validation.
- **Semantics** — exact-to-hybrid classification, pluggable embeddings, and
  preview-first inference by subclass, subproperty, domain, range, mapping,
  classification, or rule.
- **Production layers** — external ontology import, immutable registry releases,
  project tracking, and MinerU document extraction.
- **One command model** — every family is a `Command` variant, so embedding code,
  HTTP, and MCP share a single dispatch path.

## Install

```toml
[dependencies]
cubecast = "0.1"
```

The subsystem crates are not published yet, so depend on the workspace by path
or git for now (the facade re-exports all of them):

```toml
cubecast = { path = "crates/cubecast" }
```

The default feature set includes the application service and every subsystem.
To compile only the layers you use:

```toml
cubecast = { version = "0.1", default-features = false, features = ["storage", "owl", "skos"] }
```

Storage is Oxigraph linked against the system RocksDB through `pkg-config`.
Building therefore requires RocksDB development files, libclang for
`bindgen`, and a C++20 compiler. In-memory stores avoid RocksDB at runtime but
still link the engine.

## Features

| Feature | Default | Enables |
|---|---|---|
| `application` | yes | `application` module and `Cubecast`; pulls in every subsystem |
| `storage` | via `application` | `rdf`: `OxigraphStore`, `RdfFormat`, transactions, backups |
| `graph` | via `application` | `graph`: `GraphBackend`, multi-graph catalog and router |
| `datacatalog` | via `application` | `datacatalog`: catalog files, storage adapters, resource mappings, policy evaluation |
| `owl` | via `application` | `owl`: `OwlManager` |
| `skos` | via `application` | `skos`: `SkosManager` |
| `classify` | via `application` | `classify`: matching and classification records |
| `embedding` | via `application` | `embedding`: providers, vector index, service |
| `inference` | via `application` | `inference`: `RuleInferenceEngine` |
| `import` | via `application` | `import`: external ontology registry |
| `registry` | via `application` | `registry`: asset/release service |
| `project` | via `application` | `project`: project and work tracking |
| `document` | via `application` | `document`: MinerU artefacts, parsing, RDF mapping |
| `mineru` | via `application` | `mineru`: the PyO3 extractor adapter |
| `http` | no | `http`: Axum router and server |
| `mcp` | no | `mcp`: MCP server |
| `python` | no | links libpython for the MinerU adapter |

Always compiled: `core` (domain model, configuration, errors, traits) and
`prelude`. `application` enables every layer below it; `http` and `mcp` require
`application`; `graph` and `registry` require `storage`.

Lean builds are supported, for example
`--no-default-features --features storage,owl,skos`. The `Cubecast` type itself
is part of `application`; without it, use the individual managers directly.
`python` only has an effect when the `mineru` module is compiled.

## Quick start

```rust,no_run
use cubecast::core::command::{Command, RdfCommand};
use cubecast::Cubecast;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Cubecast::in_memory()?;

    engine
        .execute(Command::Rdf(RdfCommand::Update {
            sparql: concat!(
                "INSERT DATA { GRAPH <urn:onto:data:asserted> { ",
                "<https://example.org/alice> <http://xmlns.com/foaf/0.1/name> \"Alice\" } }"
            )
            .to_owned(),
        }))
        .await?;

    let result = engine
        .execute(Command::Rdf(RdfCommand::Query {
            sparql: "SELECT ?name WHERE { GRAPH <urn:onto:data:asserted> { \
                     <https://example.org/alice> <http://xmlns.com/foaf/0.1/name> ?name } }"
                .to_owned(),
        }))
        .await?;
    println!("{result:?}");
    Ok(())
}
```

`Query` sees the store as an RDF dataset: the default graph is the unnamed
graph, and managed data lives in named graphs such as `urn:onto:data:asserted`,
so query it through `GRAPH <...> { ... }`.

### Opening a store

| Constructor | Storage | Wires |
|---|---|---|
| `Cubecast::in_memory()` | throwaway Oxigraph store | schema bootstrap, built-in namespaces |
| `Cubecast::open(path)` | persistent RocksDB directory | schema bootstrap, built-in namespaces |
| `Cubecast::from_config(&Config)` | as configured | schema, namespaces, semantic registry, projects, MinerU extraction |
| `Cubecast::from_store(store)` | caller supplied | application service only; no schema bootstrap |

`from_config` mirrors the HTTP server bootstrap exactly and is the right entry
point when you rely on `[graphs]`, `[registry]`, `[project]`, or `[extraction]`.
`in_memory` and `open` use the built-in namespace table and do not attach the
registry or project services; add them on the service if you need them.

Accessors: `service() -> &ApplicationService`, `store() -> &Arc<dyn RdfStore>`,
and `backend() -> Option<&GraphBackend>` (present for every constructor except
`from_store`).

```rust,no_run
use cubecast::core::config::Config;
use cubecast::Cubecast;

# fn run() -> Result<(), Box<dyn std::error::Error>> {
let config = Config::from_file("config/ontology.toml")?;
let engine = Cubecast::from_config(&config)?;
# let _ = engine;
# Ok(())
# }
```

## Configuration

`Config` deserializes from TOML; every section is optional and defaults are
usable in memory.

```toml
[storage]
backend = "persistent"          # or "memory" (default)
path = "./data/ontology"
max_open_files = 512

[logging]
filter = "info"                 # tracing filter
json = false

[namespaces]
acme = "https://acme.example/"

[graphs]
enabled = false                 # multi-graph registry
# registry = "./config/graphs.xml"
# root = "./data/graphs"
# sync = "startup"              # or "manual"
# update_policy = "strict"      # or "split"

[registry]
artifact_dir = "./data/registry"
allow_remote = false

[project]
base_iri = "urn:onto:project:"

[limits]
max_blocking_tasks = 8
max_page_size = 1000

[extraction]
enabled = false                 # needs the `python` feature
output_dir = "./data/extractions"
```

`Config::from_file`, `from_toml_str`, and `load(Option<&Path>)` (missing file ⇒
defaults) read it. `validate()` checks persistent storage has a path, limits are
non-zero, namespaces resolve, registry paths do not escape their roots, remote
access has an allowlist, `project.base_iri` is absolute, and extraction points
at existing shim/venv/model directories when enabled.

Environment overrides applied by `load`:

| Variable | Effect |
|---|---|
| `ONTO_STORAGE_PATH` | switch to a persistent store at this directory |
| `ONTO_LOG` | replace the `tracing` filter |

The namespace registry always contains `rdf`, `rdfs`, `owl`, `xsd`, `skos`,
`dcterms`, `schema`, `foaf`, `prov`, `sh`, `dcat`, `adms`, `prof`, `void`,
`oreg`, `pm`, `onto`, `system`, `data`, and `ex`. `ApplicationService::resolve`
turns `prefix:local` into an absolute IRI.

## The command model

`cubecast::core::command::Command` is a tagged enum with nine families:

| Family | Prefix | Covers |
|---|---|---|
| `Rdf` | `ontology::RdfCommand` | instances, statements, SPARQL, graphs, import/export |
| `Ontology` | `OntologyCommand` | OWL classes, properties, ontologies, validation |
| `Taxonomy` | `TaxonomyCommand` | SKOS schemes, concepts, relations, collections |
| `External` | `ExternalCommand` | import, sync, delete, mappings |
| `Semantic` | `SemanticCommand` | classify, embeddings, inference |
| `Job` | `JobCommand` | submit, get, list, results, cancel, retry |
| `Document` | `DocumentCommand` | extract, get |
| `Registry` | `RegistryCommand` | catalogs, assets, candidates, releases |
| `Project` | `ProjectCommand` | goals, requirements, work, deliverables |

`execute` returns a `CommandResult`: `Resource`, `Collection`, `Query`,
`Report`, `Validation`, `Taxonomy`, `Mapping`, `Classifications`,
`Embeddings`, `Similarity`, `Preview`, `Inference`, `Export`, `Job`,
`Document`, `Registry`, or `Project`.

Commands and results are serde types, so the same values cross HTTP and MCP.
Commands serialize as `{"family":"rdf","command":{"action":"listGraphs"}}` and
results as `{"type":"report",...}`; see
[`infodocs/FEATURES.md`](infodocs/FEATURES.md) for every action and payload.

## Working with the service

`ApplicationService` owns the store and one manager per subsystem. HTTP, CLI,
and MCP are thin adapters over it.

```rust,no_run
use cubecast::core::command::{Command, OntologyCommand, RdfCommand};
use cubecast::core::id::Id;
use cubecast::core::model::{NewInstance, Term};
use cubecast::core::owl::OwlClass;
use cubecast::Cubecast;

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
let engine = Cubecast::in_memory()?;

let person = Id::new("https://example.org/Person")?;
engine
    .execute(Command::Ontology(OntologyCommand::CreateClass(
        OwlClass::new(person.clone())
            .with_label("en", "Person")
            .with_comment("en", "A human being."),
    )))
    .await?;

let alice = NewInstance::new(Id::new("https://example.org/alice")?)
    .with_type(person)
    .with_property(
        Id::new("http://xmlns.com/foaf/0.1/name")?,
        Term::string("Alice"),
    );
engine
    .execute(Command::Rdf(RdfCommand::CreateInstance(alice)))
    .await?;
# Ok(())
# }
```

Typed accessors on the service: `instances()`, `owl()`, `skos()`,
`external()`, `classify()`, `embedding()`, `inference()`, `jobs()`,
`namespaces()`, `store()`, and — when configured — `registry()`,
`project()`, `documents()`.

## Semantics

- **Classification** (`classify`): strategies `Exact`, `Normalized`, `Token`,
  `Fuzzy`, `Rules`, `Semantic`, `Hybrid`, `Manual`. Default options use
  `Hybrid`, threshold `0.5`, and at most 5 results, and persist the records.
  Review states, manual overrides, and explanations are part of the record.
- **Embeddings** (`embedding`): an `EmbeddingProvider` and `VectorIndex` trait.
  The default provider is a deterministic 128-dimension hashing provider and the
  index is in-process; only metadata is written to RDF.
- **Inference** (`inference`): subclass, subproperty, domain, range, mapping,
  classification, and rule entailments. `PreviewInference` never writes;
  `ApplyInference` writes in `Inferred` only under `ApplyPolicy` (`Suggest`,
  `Review`, or `Automatic { threshold }`).

## Data catalog

The `datacatalog` module is a separate RDF catalog layer, re-exported as
`cubecast::datacatalog`:

- `CatalogDocument` writes Turtle/TriG catalogs; `LocalCatalogRepository`
  (`load_local`) loads a top-level file and follows local sub-catalog
  references inside a root, rejecting traversal and reporting remote
  references instead of fetching them.
- `CatalogManager` stores the complete entity model (catalogs, organizations,
  applications, hosts, datasets, resources, collections, providers, replicas,
  policies, federation, schemas) as RDF and resolves a resource through its
  replicas and storage providers.
- `FilesystemAdapter` sandboxes host directories; `ObjectStoreAdapter`
  represents S3-style bucket roots and full object keys as reference-only
  resources. No cloud client or SQL driver is bundled.
- `MappingService` maps resources or whole collections to external sources and
  performs dynamic lookup through pluggable providers; `SqlLookupProvider`
  builds SQL and delegates execution to a host `SqlExecutor`.
- `PolicyEvaluator` evaluates catalog policies, permissions, identities,
  explicit denies, conditions, ownership, and delegated capabilities. Resource
  resolution and mapping lookups require a read decision by default;
  `set_policy_evaluation(false)` is the explicit trusted-mode switch.

It has no `Command` family or HTTP/MCP surface: it is a library layer used
directly alongside the engine. The guide is `crates/ontology-datacatalog/README.md`.

## Documents

`document` parses MinerU artefacts without CPython; `mineru` adds the extractor,
which requires the `python` feature and a venv containing MinerU. Extraction
caches runs by content identity under `extraction.output_dir`, returns the
structured and/or text projection, and maps the result to RDF (DoCO, BIBO,
Schema.org, PROV-O). Without the feature, extraction reports `Unsupported`.

## Transports

With `http`: `ontology_api::router(AppState)` builds the Axum router and
`serve(ServeOptions)` runs it. `ServeOptions::from_env` reads `ONTO_BIND`,
`ONTO_API_KEY`, and `ONTO_RATE_LIMIT`; every endpoint translates to a `Command`.

With `mcp`: `McpServer::new(service, Policy, Resolver)` exposes six tools —
`rdf`, `ontology`, `semantic`, `jobs`, `registry`, `project`. The default policy
is read-only; `ONTO_MCP_ACCESS=read-write`, `ONTO_MCP_ALLOW_DESTRUCTIVE=true`,
and `ONTO_MCP_ALLOW_EXTERNAL=true` widen it, and destructive calls still
require `confirm: true`.

## Development

```bash
cargo test -p cubecast
cargo test -p cubecast --no-default-features --features storage,owl,skos
cargo fmt -p cubecast -- --check
cargo clippy -p cubecast --all-targets
```

The integration tests in `tests/library.rs` require `application` and cover the
in-memory engine and a caller-supplied store.

The full reference — every feature, module, command, option, default, error, and
limitation — is in [`infodocs/FEATURES.md`](infodocs/FEATURES.md).

## MSRV

Rust 1.88, inherited from the workspace.

## Licence

MIT.
