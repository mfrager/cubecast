//! Cubecast: an embeddable RDF/OWL/SKOS ontology engine.
//!
//! `cubecast` is the library entry point to the ontology management system.
//! Add it to a Rust program to store RDF, manage OWL classes and properties,
//! build SKOS taxonomies, classify instances, run inference, and dispatch the
//! same commands the HTTP API, CLI, and MCP server use.
//!
//! The engine is layered, and each layer is usable on its own:
//!
//! * [`core`] — domain model, identifiers, namespaces, configuration, errors,
//!   and the `RdfStore`/`OntologyService` traits. Always available.
//! * [`rdf`] — the Oxigraph storage adapter: quads, SPARQL, transactions,
//!   parsing, serialization, and backups.
//! * [`datacatalog`] — RDF data catalogs: local catalog files, host and
//!   object-storage references, external resource mappings, and policy-checked
//!   resource resolution.
//! * [`graph`] — the multi-graph backend: catalog, query routing, and
//!   store administration over one or more stores.
//! * [`owl`], [`skos`] — schema and taxonomy management, persisted as RDF.
//! * [`classify`], [`embedding`], [`inference`] — matching, vectors, and
//!   enrichment.
//! * [`import`], [`registry`], [`project`] — external ontologies, immutable
//!   releases, and semantic asset production.
//! * [`document`], [`mineru`] — MinerU artifacts, extraction, and RDF mapping.
//! * [`application`] — the shared [`ApplicationService`](application::ApplicationService)
//!   that turns [`Command`](core::Command) values into results.
//! * [`http`], [`mcp`] — optional embedded transports.
//!
//! # Quick start
//!
//! ```no_run
//! # #[cfg(feature = "application")]
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use cubecast::core::command::{Command, RdfCommand};
//! use cubecast::Cubecast;
//!
//! let engine = Cubecast::in_memory()?;
//! let result = engine
//!     .execute(Command::Rdf(RdfCommand::Query {
//!         sparql: "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 10".to_owned(),
//!     }))
//!     .await?;
//! println!("{result:?}");
//! # Ok(())
//! # }
//! # fn main() {}
//! ```
//!
//! Open a persistent store instead with [`Cubecast::open`], or wire the full
//! configuration (multi-graph registry, semantic registry, projects, document
//! extraction) with [`Cubecast::from_config`]. To bring your own storage,
//! implement [`core::rdf::RdfStore`] and use [`Cubecast::from_store`].
//!
//! # Features
//!
//! | Feature | Default | Enables |
//! |---|---|---|
//! | `application` | yes | [`application`] and [`Cubecast`]; every subsystem below |
//! | `storage` | via `application` | [`rdf`] |
//! | `datacatalog` | via `application` | [`datacatalog`] |
//! | `graph` | via `application` | [`graph`] |
//! | `owl` | via `application` | [`owl`] |
//! | `skos` | via `application` | [`skos`] |
//! | `classify` | via `application` | [`classify`] |
//! | `embedding` | via `application` | [`embedding`] |
//! | `inference` | via `application` | [`inference`] |
//! | `import` | via `application` | [`import`] |
//! | `registry` | via `application` | [`registry`] |
//! | `project` | via `application` | [`project`] |
//! | `document` | via `application` | [`document`] |
//! | `mineru` | via `application` | [`mineru`] |
//! | `http` | no | [`http`]: Axum router and server |
//! | `mcp` | no | [`mcp`]: MCP server |
//! | `python` | no | MinerU's PyO3 adapter (links libpython) |
//!
//! Lean builds use `default-features = false` plus the layers they need:
//!
//! ```toml
//! cubecast = { version = "0.1", default-features = false, features = ["storage", "owl", "skos"] }
//! ```
//!
//! # Storage engine
//!
//! Storage is Oxigraph, linked against the system RocksDB through `pkg-config`.
//! Building therefore requires RocksDB development files, libclang for
//! `bindgen`, and a C++20 compiler. In-memory stores avoid RocksDB at runtime
//! but still link the engine.

#![warn(missing_docs)]

pub use ontology_core as core;
/// Contextual execution (Phase 1: design §§3-4): data points, environment,
/// call stack, and scope resolution. Always available; no LLM surface.
pub use ontology_core::context;
/// Decision layer (Phase 9: design §20): finite strategy choices, feature
/// contexts, validity gate, rule-based and linear routers.
pub use ontology_core::decision;
/// Documents, representations, and segments (Phase 3: design §§8-9).
pub use ontology_core::docs;
/// Universal evidence model (Phase 6: design §17): stable-ID evidence,
/// typed scores, citations.
pub use ontology_core::evidence;
/// Index projections (Phase 7: design §16): vector, lexical, graph,
/// community, and tree views over canonical knowledge.
pub use ontology_core::index;
/// LLM connection + streaming generation (Phase 8: design §§18.7–18.9,
/// 25.3): `LlmConnection`/`LlmOrigin`, agentstream passthrough, request
/// builder, mock backend. Disabled by default; no `Embedder`/`LanguageModel`
/// traits by design.
pub use ontology_core::llm;
/// Ontology proposals, mappings, and validation (Phase 5: design §§13-15).
pub use ontology_core::ontology_build;
/// Retrieval operator catalogue, fusion, and graph algorithms (Phase 7:
/// design §§19, 23).
pub use ontology_core::operators;
/// Organizational dimensions (Phase 1: design §4): workspace, application,
/// project peers plus contextual associations under `cc:`.
pub use ontology_core::org;
/// Typed pipelines with fan-out/fan-in, checkpoints, and artifact caching
/// (Phase 10: design §28): step DAGs executed by the application service
/// with resume from cached artifacts.
pub use ontology_core::pipeline;
/// Query plans, answer verification, and abstention (Phase 10: design
/// §§21-22, 26): stage DAGs routed from decisions, verified answers, and
/// structural refusals instead of guesses.
pub use ontology_core::query;
/// Deterministic-first reasoners (Phase 9: design §24): entailment
/// profiles, RDFS/Datalog/logical-form/temporal/provenance reasoners, and
/// the disabled-gated LLM-assisted reasoner.
pub use ontology_core::reasoning;
/// Seven primary GraphRAG traits and supporting capabilities (Phase 6:
/// design §18): knowledge store, retriever, ranker, reasoner, organizer,
/// renderer, generator plus tokenizer, graph view, and graph algorithms.
/// No `Embedder`/`LanguageModel` traits by design; vectors reuse
/// [`core::EmbeddingProvider`](ontology_core::semantic::EmbeddingProvider).
pub use ontology_core::retrieval;
/// Immutable run records with checkpoints, artifacts, and lineage
/// (Phase 10: design §29): the inspectable trace of every pipeline and
/// query execution.
pub use ontology_core::run;
/// Sources, ingestions, and items (Phase 3: design §7).
pub use ontology_core::source;
/// Abstract systems and provider bindings (Phase 11: design §27):
/// Markdown-authored capability definitions, `SystemBinding`s, and
/// model-role resolution against the active `LlmConnection`.
pub use ontology_core::system;
/// Taxonomy inference and SKOS proposal compilation (Phase 4: design §12).
pub use ontology_core::taxonomy_build;
/// Typed transformations and candidate extractions (Phase 4: design §10).
pub use ontology_core::transform;
/// Vocabulary discovery and resolution (Phase 4: design §11).
pub use ontology_core::vocab;

#[cfg(feature = "storage")]
pub use ontology_rdf as rdf;

#[cfg(feature = "datacatalog")]
pub use ontology_datacatalog as datacatalog;

#[cfg(feature = "graph")]
pub use ontology_graph as graph;

#[cfg(feature = "owl")]
pub use ontology_owl as owl;

#[cfg(feature = "skos")]
pub use ontology_skos as skos;

#[cfg(feature = "classify")]
pub use ontology_classify as classify;

#[cfg(feature = "embedding")]
pub use ontology_embedding as embedding;

#[cfg(feature = "inference")]
pub use ontology_inference as inference;

#[cfg(feature = "import")]
pub use ontology_import as import;

#[cfg(feature = "registry")]
pub use ontology_registry as registry;

#[cfg(feature = "project")]
pub use ontology_project as project;

#[cfg(feature = "document")]
pub use ontology_document as document;

#[cfg(feature = "mineru")]
pub use ontology_mineru as mineru;

#[cfg(feature = "application")]
pub use ontology_application as application;

#[cfg(feature = "http")]
pub use ontology_api as http;

#[cfg(feature = "mcp")]
pub use ontology_mcp as mcp;

#[cfg(feature = "application")]
mod engine;

#[cfg(feature = "application")]
pub use engine::Cubecast;

pub mod prelude;
