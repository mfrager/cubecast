# Systems, Config, Transports (Phase 11 — §§27, 33, 34)

Phase 11 makes query/pipeline invocation, system definitions, and tuning
reachable outside the library — as library surface and thin translators —
without leaking credentials. Systems add no new `Command` family (like
`LlmConnection` itself, they are configuration, not operations).

Sources: `crates/ontology-core/src/system.rs`,
`crates/ontology-application/src/service.rs`,
`crates/ontology-api/src/{router,openapi,state,server}.rs`,
`crates/ontology-cli/src/{cli,client,main}.rs`,
`crates/ontology-mcp/src/{server,policy,dispatch}.rs`,
`crates/cubecast/src/engine.rs`; tests: `tests/tests/phase11_system.rs`
(11), `crates/cubecast/tests/library.rs` (3), `crates/ontology-cli` unit
tests (8 + SSE buffer reassembly).

## Systems (`core::system`, `cubecast::system`)

- `System::parse_markdown`: `# System: <name>` plus `## Context`,
  `## Inputs`, `## Operations`, `## Outputs`, `## Capabilities`; context
  entries are `- key: required|optional`; unknown sections are rejected.
- `System::validate` is spec-gated; `SystemBinding::validate` checks the
  binding shape; `SystemBinding::resolve_model(role, connection)` returns
  the bound model **only when the connection `is_enabled()`** — disabled
  stays disabled.
- `SystemRegistry`: `register` / `bind` / `list` / `inspect` /
  `validate_system` / `use_system` / `active` / `binding`.
- `ApplicationService::{systems, register_system, register_binding,
  use_system}`; `Cubecast::from_config` wires `[system]` (`default_system`,
  resolved at startup, unknown names rejected).

## Config surface (all validated in `Config::validate`)

| Section | Keys | Wiring |
| --- | --- | --- |
| `[context]` | `defaults` map (dimension → value) | Lowest-precedence `Resolve` defaults via `DataPoint::literal` |
| `[index]` | `tree_fanout` (≥ 2) | `IndexService` rebuild fan-out |
| `[retrieval]` | `default_operator` (known operator), `max_evidence`, `seed_limit` | `RetrievalService` empty-operator default and caps |
| `[system]` | `default_system` | Startup active-system default |
| `[decision]` | `router`, `allow_llm_router` | Router selection |
| `[query]` | `require_citations`, `allow_abstention`, `max_evidence`, `max_tokens`, `max_stages` | `AnswerPolicy` + budgets |
| `[llm]` | `enabled`, `model`, `max_tokens`, `temperature`, `timeout_secs`, `base_url`, `api_key_env` | `LlmConnection::from_llm_config` |

`Cubecast::from_config` applies every section (storage, namespaces,
semantic layer, documents, knowledge, limits, query, context, index,
retrieval, LLM, systems).

## HTTP (`ontology-api`)

Thin translators over `ApplicationService::execute` (`AppState` holds the
shared service, optional bearer key, rate limiter, metrics):

- `POST /api/v1/query`, `/query/plan`, `/query/run`; `GET /api/v1/query/
  runs[?limit=&offset=]`, `/runs/{id}`, `/runs/{id}/explain`,
  `POST .../cancel`, `.../resume`.
- `POST /api/v1/query/stream`: SSE — `delta` frames for display, then a
  terminal `answer` (verified) or `error` event. The collected answer still
  goes through `verify` before commit.
- `POST /api/v1/pipelines[/run|/submit]`, pipeline run CRUD, `GET
  /api/v1/system/metrics` (requests/errors + GraphRAG counters).
- Validation → 400, parse → 422, `BudgetExceeded` → 429 (`budget_exceeded`),
  auth failures → 401/403. OpenAPI documents 123 paths / 161 operations
  with a count-and-name regression test.

## CLI (`ontology-cli`, `cgraph`)

`query {plan, run [--stream, --model, --temperature, --format,
--max-evidence], get, list [--limit/--offset], cancel, resume}` and
`pipeline {run, submit, get, list [--limit/--offset], cancel, resume}`.
`--stream` dispatches `Action::QueryStream` through
`Connection::stream_query` with a split-chunk-safe `SseBuffer` frame
parser (multi-byte safe, multi-frame-per-chunk safe; unit-tested).

## MCP (`ontology-mcp`)

Six tools (`rdf`, `ontology`, `semantic`, `registry`, `project`, `jobs`)
accept full `Command` JSON — Query/Pipeline/System commands flow through
the same authorize → dry-run → execute → audit path as everything else.
`Policy` (read-only default; `ONTO_MCP_ACCESS`,
`ONTO_MCP_ALLOW_DESTRUCTIVE`, `ONTO_MCP_ALLOW_EXTERNAL`, result/byte caps)
authorizes; `confirm: true` gates destructive actions; `dry_run` returns
the would-be command without executing; every call appends JSONL audit
(tool, action, target, command, outcome).

## Library (`cubecast`)

`Cubecast::in_memory/open/from_config/from_store`, `execute()`,
`service()` accessors (`runs()`, `decisions()`, `llm()`, `systems()`,
`explain_query()`), `with_llm_backend` (consumer-injected mock or real
backend, origin `External`), `with_llm_defaults`, `with_audit_log`.
`cubecast/tests/library.rs` proves a consumer-injected `MockLLMBackend`
answers end to end (seed via `RdfCommand`, `QueryCommand::Run`, assert
answer + run/decision records) with no env keys.

## Test coverage (Phase 11 suite)

`phase11_system.rs` (11/11): SSE mock stream through oneshot
(delta frames + terminal verified answer); query/pipeline translators +
400 on bad temperature; MCP confirm/dry-run gates + JSONL audit; full
config parse/validate + 5 rejection cases; `from_config` unknown-system
rejection; system register/bind/use/resolve incl. disabled gate;
CLI parsing; no-credentials serialization; context-default precedence.
