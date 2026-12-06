# Cubecast GraphRAG — 12-Phase Implementation Plan

Normative design: `design/graphrag/graphrag_system_design.md` (§§0–44).
This plan orders the build only; it changes no design decisions.

## Global test policy (applies to all 12 phases)

- **Mock LLM only.** All LLM-path tests use an in-repo `MockLLMBackend`
  implementing `agentstream::backends::LLMBackend` (`complete` returns a
  canned `BackendResponse`; `stream_complete` returns 1–3 canned
  `BackendChunk`s + terminal usage). No network, no env keys, no
  `BackendFactory::openai_*` in tests.
- **Default-disabled preserved.** Every phase asserts
  `LlmConnection::disabled().is_enabled() == false` and that LLM-backed
  adapters return `Error::Unavailable` / deterministic fallback when
  `backend: None`.
- **Live testing deferred.** No live model calls, no key/base-URL wiring,
  no cost/latency benchmarking against real providers.
- **Evals deferred.** §31 (evaluation subsystem: scenarios, oracle,
  corpora, failure classification, capability registry) and §32
  (benchmark/dataset adapters: KQA Pro, CFQ, GrailQA, LC-QuAD, QALD,
  WatDiv, LUBM, SP2Bench, BSBM, GraphRAG-Bench, STaRK, HotpotQA, 2Wiki,
  MuSiQue) are **not implemented** in this plan. Phases record the
  provenance/run fields evals will need, but build no scenario compiler,
  no oracle comparison, no benchmark import. A future plan covers live
  testing + evals.
- **Deterministic core first.** Retrieval, ranking, traversal, inference,
  rendering, templates, and verification must pass with `LlmConnection`
  disabled before any `llm`-feature test is added.

## Phase 1 — Contextual execution + identity foundation (§§3–4)

**Build:** `cubecast::context` (DataPoint, Environment, ContextFrame,
ResolvedContext, merge semantics inherit/add/replace/exclude/clear),
`cubecast::org` (Workspace, Application, Project as peers +
`ContextualAssociation`), namespace `cc:` under
`https://cubecast.dev/ontology/`.
**Design refs:** §§3, 4, 2.3 (`Context` command family), 40.
**Acceptance:** resolve scope to dataset/graphs/selection with no ambient
global graph; `use` changes environment only, never ownership.
**Mock-LLM tests:** none (no LLM surface). Unit tests for merge
precedence, association validation, `Command::Context` round-trip.

## Phase 2 — RDF substrate + dataset layout + resource operations (§§5–6, 30)

**Build:** reserved named graphs (`GraphKind` additive), multi-graph
routing, `RdfStore`/`OxigraphStore` reuse, in-memory + persistent modes,
backup/optimize/validate, §30 CRUD/import/export.
**Design refs:** §§5, 6, 30, 2.2, 35 (Oxigraph+RocksDB).
**Acceptance:** existing `Rdf/Ontology/Taxonomy` families unchanged;
GraphKind additions only; transactions + federation intact.
**Mock-LLM tests:** none. Storage round-trip, graph routing, SPARQL
query/update tests.

## Phase 3 — Sources, ingestion, documents, segmentation (§§7–9)

**Build:** `cubecast::source` (registry, sync, ingestion records, items),
`cubecast::docs` (Document, Representation, content-addressed artifacts
on top of `document`/`mineru`), segments (page/section/chunk/row/function
addressability) with source→item→document→segment provenance.
**Design refs:** §§7, 8, 9, 2.3 (`Source` family), 29 (partial: ingestion
records).
**Acceptance:** heterogeneous loads preserve provenance; re-sync creates
new artifacts, never silent overwrite.
**Mock-LLM tests:** none. Filesystem source sync, segment addressing,
provenance chain tests.

## Phase 4 — Extraction + vocabulary + taxonomy (§§10–12)

**Build:** typed `Transformation` extract/normalize (candidate-only, no
auto-commit), term discovery + resolution (synonym handling, no
destructive merges), taxonomy inference producing SKOS proposals
(`Concept`/`ConceptScheme` via `SkosManager`), DAG/cycle checks.
**Design refs:** §§10, 11, 12, 2.2 (classify/skos reuse).
**Acceptance:** extraction output inspectable + validated pre-commit;
taxonomy proposals reviewable before commit.
**Mock-LLM tests:** none for logic; LLM-assisted extractor hooks are
stubbed behind `AgentStreamLanguageModel` returning `Unavailable` when
disabled — assert fallback to rule/dictionary extractors. No mock
completion content asserted yet.

## Phase 5 — Ontology IR, alignment, instances, maintenance (§§13–15)

**Build:** `cubecast::ontology_build` (Ontology IR → `OwlManager` types,
SHACL/consistency/competency checks, versioned proposals),
alignment (exact-only to Schema.org/PROV-O/FOAF, close matches kept
distinct), `cubecast::instances` (entity resolution, normalization,
relationship lifecycle on `InstanceService`), knowledge maintenance
(validated commit, no silent overwrite).
**Design refs:** §§13, 14, 15, 2.3 (`Knowledge` family).
**Acceptance:** proposal/validate/commit cycle enforced;
`require_validation_before_commit` honored.
**Mock-LLM tests:** none for semantics. LLM-assisted
builder paths present but disabled-gated; assert `Unavailable` without
backend.

## Phase 6 — Evidence model + seven traits + supporting capabilities (§§17–18, sans LLM enablement)

**Build:** `EvidenceSet/Evidence/EvidenceContent/EvidenceRelation`,
`ScoreKind`, stable-ID citations (never rendered-text hashes);
all **seven** primary traits with exact signatures —
`KnowledgeStore` (+ `RdfStoreExt`), `Retriever`, `Ranker`, `Reasoner`,
`Organizer`, `ContextRenderer`, `Generator` (unary stub; streaming lands
in Phase 8); supporting `Tokenizer` (local counting), `GraphView`,
`GraphAlgorithm`. Explicitly **no** `Embedder`/`LanguageModel` traits:
re-export `EmbeddingProvider` for vectors.
**Design refs:** §§17, 18.1–18.7, 18.8 (trait-negation rule), 40.
**Acceptance:** crate compiles with and without `llm` feature; RDF adapter
preserves statement IDs/provenance through `GraphView`.
**Mock-LLM tests:** none (adapter not yet wired). Deterministic
evidence-merge/score-typing tests.

## Phase 7 — Indexes, operators catalog, ranking/organizing/fusion (§§16, 19, 23)

**Build:** `cubecast::index` (vector via `VectorIndex`, lexical built-in,
graph, community, tree projections; invalidation), operator registry
(vector, SPARQL, traversal, PPR, PCST, community, tree, hybrid) with
declared inputs/outputs/preconditions/cost; fusion (reciprocal-rank
default), typed-score preservation (never overwrite raw signals).
**Design refs:** §§16, 19, 23, 2.3 (`Index`, `Retrieval` families).
**Acceptance:** same evidence renders many ways without re-retrieval;
index rebuilds deterministic.
**Mock-LLM tests:** none. Recall/precision on hand-built micro-graphs,
fusion determinism tests. (Hand-built fixtures only — not §31 corpora.)

## Phase 8 — LLM connection, adapter, streaming Generator (§§18.8–18.9, 25.3, 33)

**Build:** `llm` cargo feature (pinned `agentstream` v2.0.0; `Internal`
needs `openai-backend` feature); `LlmOrigin { Disabled, Internal,
External }` + `LlmConnection { backend: Option<Arc<dyn LLMBackend>>,
model, max_tokens, temperature, origin }` with `disabled()` /
`is_enabled()`; `AgentStreamLanguageModel { connection }` with
`complete` / `stream_complete` / `fresh_conversation`;
`Generator::generate` defined as collect(`generate_stream`);
`GenerationStream` over `BackendChunk`; `BackendRequest` construction
(`stream:true`, `output_schema`+checksum, `tools`); abort propagation;
`[llm]` config (`enabled=false` default); builders
`with_llm_backend` / `with_llm_defaults`.
**Design refs:** §§18.7–18.9, 25.3, 33, 34.4.
**Acceptance:** disabled default (no env read, no network); `External`
overrides `[llm]`; fresh `AgentStream` per turn, never shared; secrets by
handle only.
**Mock-LLM tests (first LLM tests in plan):** `MockLLMBackend` asserts
request shape (`model/system/max_tokens/output_schema/tools/stream`),
yields 2 chunks, verifies `generate == collect(generate_stream)`,
abort-drops-call, deterministic-template stream shape (single delta +
end), and `usage` recording. No live backend.

## Phase 9 — Decision layer + reasoners (deterministic-first) (§§20, 24)

**Build:** `cubecast::decision` (rule-based router, then
trees/logistic-regression adapters; `DecisionContext` features;
`RetrievalDecision` enum incl. `Abstain`); reasoners (subclass/subproperty,
domain/range, Datalog/DL, logical-form, temporal, provenance tracing);
LLM-assisted reasoner as disabled-gated adapter with validated output.
**Design refs:** §§20, 24.
**Acceptance:** invalid answers never win on speed (correctness gate
`Valid(a)`); decision + outcome recorded per run for future router
training (training itself deferred).
**Mock-LLM tests:** router selects valid strategy on fixtures using mock
scores only; LLM-reasoner path tested via `MockLLMBackend` canned
derivation + schema-validation failure case. No live model, no learned
weights from external data.

## Phase 10 — Pipeline DAG, runs, assembly/rendering, verification (§§22, 25, 26, 28, 29)

**Build:** `cubecast::pipeline` (typed I/O, fan-out/fan-in, checkpoints,
resume/cancel, artifact caching), `cubecast::query` plan/run DAG,
`cubecast::run` (immutable runs: effective context, inputs, versions,
outputs, token/latency/cost, derivation), assembly (merge by ID, rerank,
expand, filter, cite) + renderers (RDF/labeled-edge/JSON/table/tree/
community/chunk/logical), verification + abstention
(`Ambiguous/InsufficientEvidence/Contradictory/OutOfScope/BudgetExceeded`).
**Design refs:** §§21, 22, 25, 26, 28, 29, 2.3 (`Query`, `Pipeline`).
**Acceptance:** partial text never commits unverified; citations resolve
to immutable IDs; budgets bound work without relaxing correctness.
**Mock-LLM tests:** end-to-end query DAG on hand fixtures via mock
stream (plan → retrieve → assemble → render → generate_stream →
verify); abstention cases; resume/cancel. No eval harness.

## Phase 11 — Systems, bindings, config, transports (§§27, 33, 34)

**Build:** `cubecast::system` (Markdown-authored systems, `SystemBinding`
with model-role → `LlmConnection` resolution gated on `is_enabled()`);
full `[storage/context/knowledge/index/retrieval/decision/llm/query/
system]` config with validation; CLI `cgraph` tree, HTTP thin translators
+ `POST /api/v1/commands` + jobs, MCP gated tools (`confirm`/`dry_run`,
JSONL audit), library (`Cubecast::service()` accessors,
`from_store` custom stores/rankers/renderers/generators).
**Design refs:** §§27, 33, 34.
**Acceptance:** transports carry model/budget/temperature overrides only —
never raw keys; HTTP/MCP/CLI share `Command` semantics.
**Mock-LLM tests:** transport-level streaming test (CLI `--stream` /
HTTP SSE) against `MockLLMBackend`; MCP `dry_run` + confirm gates; mock
`LLMBackend` injection via `with_llm_backend` in library tests.

## Phase 12 — Hardening: storage/perf, security, observability, errors (§§35–38) + mock-only gate

**Build:** RocksDB tuning, read-only handles, satellite stores,
Tokio blocking isolation, per-operator latency/cost tracking in runs;
permissions per resolved context, multi-tenancy isolation, secret-handle
discipline; tracing/metrics/audit; error taxonomy + limit/abstention
behavior (§38).
**Design refs:** §§35, 36, 37, 38.
**Acceptance (release gate for this plan):** full suite green with
`LlmConnection` disabled **and** with mock backend; zero network calls in
CI (deny egress in mock-test profile); all LLM tests use canned
`BackendResponse/BackendChunk`; no §31/§32 code paths required.
**Explicitly out of scope (future plan):** live-model smoke tests,
key provisioning, real cost/latency baselines, scenario compiler, oracle
comparison, benchmark imports, capability-maturity promotion,
adversarial/regression corpus admission.

## Phase → design-section map

| Phase | Design sections |
|---|---|
| 1 | §§3, 4 |
| 2 | §§5, 6, 30 |
| 3 | §§7, 8, 9 |
| 4 | §§10, 11, 12 |
| 5 | §§13, 14, 15 |
| 6 | §§17, 18.1–18.8 (traits) |
| 7 | §§16, 19, 23 |
| 8 | §§18.7–18.9, 25.3, 33 (`[llm]`), 34.4 |
| 9 | §§20, 24 |
| 10 | §§21, 22, 25, 26, 28, 29 |
| 11 | §§27, 33, 34 |
| 12 | §§35, 36, 37, 38 (+39 illustrations as doc checks) |
| deferred | §§31, 32 (future live-testing + eval plan) |
