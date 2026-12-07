# Foundation — Context to Generation (Phases 1–8)

The substrate the later phases execute on. Everything below runs with
`LlmConnection::disabled()`; the LLM connection (Phase 8) is the only part
that introduces a backend handle, and it defaults to absent.

Sources: `crates/ontology-core/src/{context,org,source,docs,transform,
vocab,taxonomy_build,ontology_build,evidence,retrieval,operators,index,
llm}.rs`, `crates/ontology-application/src/{context,source,vocabulary,
taxonomy_build,knowledge,index,retrieval}_service.rs`,
`crates/ontology-application/src/{instance,resolution,llm_hook}.rs`.

## 1. Contextual execution + identity (Phase 1)

- **Data points** (`core::context::DataPoint`/`DataValue`): the universal
  contextual primitive — key, literal/typed/resource/ref/structured value,
  optional datatype, context URI, provenance (which layer contributed it),
  confidence. Representable as RDF; not a parallel store.
- **Layers merged per dimension**: explicit action ops → call-stack frames
  (nearest first) → environment → system defaults, with
  inherit/add/replace/exclude/clear semantics (`ContextOp`/`MergeOp`).
  Dimensions merge independently; touching `dataset` never drops
  `workspace`/`application`/`project` unless cleared.
- **Resolved context** (`ResolvedContext`): effective data points plus
  workspace/application/project/source/dataset/graph/context/ontology refs,
  saved selections, evaluated permissions, and concrete `ReadScope`/
  `WriteScope`. Reads and writes resolve to datasets/graphs/selections —
  there is no ambient global graph. `ContextService` additionally prepends
  service-level `[context]` defaults at the lowest precedence.
- **Identity** (`core::org`): Workspace, Application, Project are
  independent peers (never nested), linked by `ContextualAssociation`
  resources under the `cc:` namespace
  (`https://cubecast.dev/ontology/`). `tenant_graph(tenant, kind)` yields
  `urn:onto:tenant:<tenant>:<kind>` for isolated deployments.
- Commands: `Context` family (env/stack/resolve/association management).

## 2. RDF substrate + dataset layout (Phase 2)

- Reserved graphs stay additive (`GraphKind`): system schema/taxonomy/
  external, asserted/inferred/classification/provenance data graphs, plus
  GraphRAG graphs for context, sources, proposals, index metadata, queries,
  pipelines, systems, runs, and eval placeholders. Single-store and
  multi-graph registry modes with graph/namespace routing, strict/split
  update policies, and read-only handles (`GraphReadOnly`).
- `StorageConfig`: memory or persistent RocksDB (`max_open_files` tunable,
  `read_only` opens). `OxigraphStore`: in-memory/open/`open_with_max_open`
  files/`open_read_only`/`open_with(config)`, plus `flush`, `optimize`,
  `validate`, `backup`, bulk load. Blocking filesystem sync runs on
  pool-gated threads (see [hardening.md](hardening.md)).

## 3. Sources, documents, segments (Phase 3)

- `Source` registry (`SourceKind::Filesystem/Http/Api/Database/ObjectStore/
  Stream/Dataset/Graph`, `SyncPolicy`), ingestion records (status,
  items, errors, context snapshot), collected `Item`s.
- `Document` → `Representation` (markdown/text/html/json/…) → `Segment`
  (page/section/paragraph/table/row/figure/code-unit/transcript-turn/
  semantic-chunk) with parent links, ordinals, offsets, and
  source→item→document→representation→segment provenance. Sync creates new
  artifacts; re-sync re-references unchanged bytes, never silently
  overwrites. Filesystem sync is the implemented collector; other kinds
  return `Unsupported`.
- `SourceService` owns six `RwLock` registries; `SourceSync` executes on
  the blocking pool via `Arc<SourceService>`.

## 4. Extraction, vocabulary, taxonomy (Phase 4)

- **Extraction** (`core::transform`): typed candidate-only transformations
  (extract/normalize) with `ExtractionStatus`
  (Proposed/Normalized/Validated/Committed/Rejected). Candidates live in
  proposal graphs until validated and explicitly committed.
- **Vocabulary** (`core::vocab`): `TermDefinition` (canonical label, label
  kinds, variants, definitions, category, frequency, confidence, evidence);
  `TermRelation` (exact/near synonym, broader/narrower, related, acronym,
  translation, homonym). Near-synonyms never auto-merge; destructive merges
  are rejected.
- **Taxonomy** (`core::taxonomy_build`): `TaxonomyEdge`
  (child/parent/confidence/evidence) proposals compiled to
  `skos:Concept`/`ConceptScheme` candidates with DAG/cycle checks, entering
  SKOS governance before commit.

## 5. Ontology IR, alignment, instances, maintenance (Phase 5)

- **Ontology IR** (`core::ontology_build`): `OntologyIr` (terms, classes,
  properties, axioms, mappings) independent of RDF serialization, with
  `ClassExpression`/`RestrictionKind`/`OntologyAxiom` covering OWL 2 DL
  expressivity; versioned proposals gated by SHACL/consistency/competency
  questions.
- **Alignment**: `OntologyMapping` (source/target/relation/confidence/
  evidence/status); `skos:exactMatch` is never conflated with
  `owl:equivalentClass`; exact-only matching to Schema.org/PROV-O/FOAF,
  close matches stay distinct.
- **Instances** (`InstanceService`, `core::resolution`): `NewInstance`,
  patches, `InstanceQuery`, relationship lifecycle, entity resolution
  (`Existing`/`New`/`Ambiguous`/`NeedsReview`) — ambiguous merges produce
  review tasks, never auto-commit. `KnowledgeConfig::
  require_validation_before_commit` (default true) gates the commit path.

## 6. Evidence model + seven traits (Phase 6)

- **Evidence** (`core::evidence`): `EvidenceSet`/`Evidence`/
  `EvidenceContent`/`EvidenceRelation`, stable-ID citations (never
  rendered-text hashes), `QueryRequest`/`QueryConstraints`/`QueryIntent`,
  `Provenance`, `Citation`, `TokenUsage`.
- **Typed scores** (`ScoreKind`): Similarity, Relevance, Propagation,
  Confidence, Prize, Cost. Raw signals are preserved through fusion and
  ranking — never overwritten or cross-compared.
- **Traits** (`core::retrieval`, no `Embedder`/`LanguageModel` by design):
  `KnowledgeStore` (+ `RdfStoreExt`), `Retriever`, `Ranker`, `Reasoner`,
  `Organizer`, `ContextRenderer`, `Generator` (defined as
  `collect(generate_stream)`), plus `Tokenizer` (`CountingTokenizer`),
  `GraphView` (`RdfGraphView`), `GraphAlgorithm`. Built-ins: `ScoreRanker`,
  `IdentityOrganizer`, `TripleRenderer`/`FormatRenderer`
  (RDF/labeled-edge/JSON/table/tree/community/chunk/logical),
  `TemplateGenerator`, `NeighborhoodExpansion`; stores
  `InMemoryKnowledgeStore`/`RdfKnowledgeStore` (statement IDs and provenance
  survive `GraphView` mapping).
- Tests: `tests/tests/phase6_evidence.rs` (10), `phase6_e2e.rs`.

## 7. Indexes + operator catalog (Phase 7)

- **Projections** (`core::index`, `IndexService`): vector (via
  `VectorIndex`), lexical (built-in), graph, community, tree (RAPTOR-style,
  `tree_fanout` from `[index]`), with rebuild-determinism and dependency
  invalidation. The same evidence renders many ways without re-retrieval.
- **Operators** (`core::operators`, `RetrievalService`): eight kinds —
  `vector`, `sparql`, `traversal`, `ppr`, `pcst`, `community`, `tree`,
  `hybrid` — each declaring inputs/outputs/preconditions/cost
  (`OperatorKind::parse`, `OperatorDescriptor` registry); reciprocal-rank
  fusion preserving raw branch signals. `RetrievalService` is configured by
  `[retrieval]` (`default_operator`, `max_evidence`, `seed_limit`).
- Tests: `tests/tests/phase7_index.rs` (12), `phase7_multigraph.rs`.

## 8. LLM connection + streaming generation (Phase 8)

- **One struct** (`core::llm::LlmConnection`): optional
  `Arc<dyn LLMBackend>` + model/max_tokens/temperature + `LlmOrigin`
  (`Disabled` default, `Internal` from `[llm]`, `External` injected).
  Behavior gates only on `is_enabled()` (`backend.is_some()`); the flag is
  provenance metadata. `Debug` redacts the backend to `"handle"`.
- `disabled()` reads no env and touches no network; `from_llm_config`
  builds `Internal` via `BackendFactory` only when `enabled = true`
  (without the `llm` cargo feature it returns `Unavailable`).
  `require_backend()` returns `Error::Unavailable` when disabled.
- `backend_request()` always sets `stream: true`; structured calls attach
  `output_schema` + name + sha256 checksum, tool calls attach `tools`.
  `Generator::generate` is defined as `collect(generate_stream)`;
  `GenerationStream::collect_with` taps chunks (used by SSE/CLI `--stream`)
  while the collected answer still flows through `verify` before commit.
- Aborts propagate; per-call `AgentStream` instances are fresh per turn,
  never shared. `[llm]` (`enabled=false` default, model/max_tokens/
  temperature/timeout_secs/base_url/`api_key_env`) never stores key
  material — `secret_ref()` yields a `SecretRef` handle (see
  [hardening.md](hardening.md)).
- Transports carry model/budget/temperature overrides only, never
  credentials (`QueryOptions.model/temperature`, validated in
  `QueryService::run_inner`).
- Tests: `tests/tests/phase8_llm.rs` (11: request shape, 2-chunk streams,
  `generate == collect(generate_stream)`, abort-drops-call, deterministic
  template stream, usage recording), `phase8_extraction.rs`.
