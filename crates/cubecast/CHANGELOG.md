# Changelog

All notable changes to the `cubecast` crate are documented here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0]

First release of the embeddable facade. The workspace already contained the
`ontology-*` crates; this release publishes them as one library.

### Added

- `cubecast` crate with a feature-gated module per subsystem: `core`, `rdf`,
  `graph`, `owl`, `skos`, `classify`, `embedding`, `inference`, `import`,
  `registry`, `project`, `document`, `mineru`, `application`, plus optional
  `http` and `mcp` transports.
- `Cubecast` engine type with `in_memory`, `open`, `from_config`, and
  `from_store` constructors, `service`/`store`/`backend` accessors, and
  `execute(Command)`.
- `application` feature (default) that pulls in every subsystem and the shared
  `ApplicationService`.
- `datacatalog` feature exposing RDF catalog files, filesystem and S3-reference
  storage adapters, external resource mappings with dynamic lookup, and a
  policy evaluator that checks resource resolution and mappings by default.
- `prelude` with the common command, config, error, trait, and storage names.
- Minimal lean builds via `default-features = false` plus individual layers.
- Crate documentation, README, and this feature reference; integration tests for
  the in-memory engine and caller-supplied stores.
