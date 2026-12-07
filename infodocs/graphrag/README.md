# GraphRAG Integration — Implementation Report

This directory reports what was actually built for the Cubecast GraphRAG
integration: the deterministic retrieval-to-answer stack, the decision and
reasoning layer, the query/pipeline runtime with immutable runs, the system
abstraction with all four transports, and the Phase 12 release hardening. It
documents the implemented system, not the design proposal. For the normative
design, see `design/graphrag/graphrag_system_design.md` (§§0–44); for the
build order, see `design/graphrag/graphrag_implementation_plan.md`
(12 phases).

## What the integration is

GraphRAG lives inside the existing `cubecast` facade as additive,
feature-gated modules. It adds no second database (Oxigraph/RocksDB remains
the only store behind `RdfStore`), no second LLM client (agentstream is the
sole model interface), and no required model: retrieval, ranking, traversal,
inference, fusion, rendering, and verification all run with
`LlmConnection::disabled()`. The LLM is an optional adapter at constrained
boundaries — one draft per run, always verified before commit.

End to end, a question flows through one path regardless of transport:

```
question + context
  -> DecisionService          (route: rule-based / linear router, validity gate)
  -> QueryService::plan       (operator stage DAG + budgets)
  -> PipelineService          (typed steps, checkpoints, artifact cache, resume/cancel)
  -> RetrievalService         (operators, fusion, rank, organize)
  -> ReasoningService         (RDFS/OWL 2 RL/Datalog/logical-form/temporal/provenance)
  -> render + generate_stream (TemplateGenerator, or LLM draft via agentstream)
  -> verify                   (citations resolve, no contradiction wins)
  -> VerifiedAnswer | Abstention (with reason, never a guess)
```

Every run is recorded as an immutable `RunRecord` (inputs, scope, versions,
evidence, usage, latency, cost, derivation) that later phases — and future
evaluation work — can replay and audit.

## Module map

| Layer | Crates / modules | Documented in |
| --- | --- | --- |
| Context, identity, sources, documents, extraction, vocabulary, taxonomy, ontology IR, instances | `ontology-core::{context, org, source, docs, transform, vocab, taxonomy_build, ontology_build}`, `ontology-application::{context, source, vocabulary, taxonomy_build, knowledge, ...}_service` | [foundation.md](foundation.md) |
| Evidence model + seven GraphRAG traits, operators, index projections | `ontology-core::{evidence, retrieval, operators, index}`, `ontology-application::{retrieval, index}_service` | [foundation.md](foundation.md) |
| LLM connection + streaming generation | `ontology-core::llm`, `ontology-application::llm_hook` | [foundation.md](foundation.md) |
| Decision layer + reasoners | `ontology-core::{decision, reasoning}`, `ontology-application::{decision, reasoning}_service` | [decision-reasoning.md](decision-reasoning.md) |
| Query plans, pipelines, runs, rendering, verification | `ontology-core::{query, pipeline, run}`, `ontology-application::{query, pipeline}_service` | [query-pipeline-runs.md](query-pipeline-runs.md) |
| Systems, bindings, config surface, HTTP/SSE, CLI, MCP, library | `ontology-core::system`, `ontology-api`, `ontology-cli`, `ontology-mcp`, `cubecast::Cubecast` | [systems-transports.md](systems-transports.md) |
| Errors, pagination, audit, secrets, blocking isolation, metrics, explain | `ontology-core::{error, page, secret}`, services, transports | [hardening.md](hardening.md) |

The `cubecast` facade re-exports every GraphRAG module (`context`,
`decision`, `docs`, `evidence`, `index`, `llm`, `ontology_build`,
`operators`, `org`, `pipeline`, `query`, `reasoning`, `retrieval`, `run`,
`source`, `system`, `taxonomy_build`, `transform`, `vocab`) and the engine
`Cubecast::{in_memory, open, from_config, from_store, execute, service,
with_llm_backend, with_llm_defaults, with_audit_log}`.

## Transports share one semantics

HTTP, CLI, MCP, and the Rust library all translate into `Command` and render
`CommandResult`. No transport holds domain logic:

| Transport | Query / pipeline surface |
| --- | --- |
| Library | `Cubecast::execute(Command::Query(..) / Command::Pipeline(..))`, `service().explain_query()`, `service().runs()` |
| HTTP | `POST /api/v1/query/{plan,run,stream}`, `GET /api/v1/query/runs[/{id}[/explain][/cancel][/resume]]`, `POST /api/v1/pipelines/{run,submit}`, pipeline run CRUD, `GET /api/v1/system/metrics` |
| CLI | `cgraph query {plan,run [--stream],get,list,cancel,resume}`, `cgraph pipeline {run,submit,get,list,cancel,resume}` |
| MCP | six tools (`rdf`, `ontology`, `semantic`, `registry`, `project`, `jobs`) accepting full `Command` JSON, with read-only default, confirm/dry-run gates, and JSONL audit |

## Configuration surface (all sections)

`[storage] [logging] [graphs] [registry] [project] [limits] [extraction]
[knowledge] [llm] [decision] [query] [context] [index] [retrieval]
[system]`. Full validation lives in `Config::validate()`; per-area details
are in the phase files below.

## Global test policy (enforced)

- **Mock LLM only.** LLM-path tests use the in-repo `MockLLMBackend`
  (`complete` returns a canned `BackendResponse`; `stream_complete` yields
  1–3 canned `BackendChunk`s + terminal usage). No network, no env keys, no
  `BackendFactory::openai_*` in tests.
- **Default-disabled preserved.** Every phase asserts
  `LlmConnection::disabled().is_enabled() == false`; LLM adapters return
  `Error::Unavailable` or deterministic fallback when `backend: None`.
- **Live testing deferred; evals deferred.** No live model calls, no
  benchmark/dataset imports (§§31–32 not implemented). Phases record the
  provenance/run fields evals will need (scope, versions, usage, latency,
  cost, derivation).
- **Deterministic core first.** Retrieval, ranking, traversal, inference,
  rendering, templates, and verification pass with `LlmConnection` disabled
  before any `llm`-feature test.

## Reading guide

- Start here, then [foundation.md](foundation.md) for the substrate
  (context → evidence → operators → LLM connection).
- [decision-reasoning.md](decision-reasoning.md) for routing and inference.
- [query-pipeline-runs.md](query-pipeline-runs.md) for the execution core.
- [systems-transports.md](systems-transports.md) for systems, config, and
  every transport.
- [hardening.md](hardening.md) for the release gate: errors, pagination,
  audit, secrets, isolation, observability.

## Known limitations (explicitly out of scope)

- §§31–32 (evaluation scenarios, oracles, corpora, benchmark imports) are not
  implemented; a future plan covers live testing + evals.
- No live-model smoke tests, key provisioning, or real cost/latency baselines.
- Router training is deferred: `DecisionRecord`s accumulate training rows,
  but no learning runs in-repo.
- Single-process run registry and vector index; jobs do not survive restart.
- The built-in embedding provider is a deterministic hashing baseline.
- External ontology resolution accepts local paths and `file://`; HTTP(S)
  fetching is not implemented.
