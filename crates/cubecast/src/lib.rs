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
