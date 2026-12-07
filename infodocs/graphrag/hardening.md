# Hardening — Storage/Perf, Security, Observability, Errors (Phase 12 — §§35–38)

The release gate for the plan: the full suite stays green with
`LlmConnection` disabled **and** with the mock backend, zero network calls
in CI, all LLM tests on canned responses, and no §31/32 code paths.
Each item below is a concrete, tested delta — not a policy statement.

Sources: `crates/ontology-core/src/{error,page,secret,query,run}.rs`,
`crates/ontology-application/src/{service,pipeline_service,query_service}.rs`,
`crates/ontology-api/src/{error,openapi,router,state,server}.rs`,
`crates/ontology-mcp/src/server.rs`, `crates/cubecast/src/engine.rs`;
tests: `tests/tests/phase12_hardening.rs` (12).

## Errors and limits (§38)

- **`Error::BudgetExceeded { budget, detail }`** (`Error::
  budget_exceeded(budget, detail)`): execution budgets (stages, evidence,
  tokens, requests). Distinct from `Error::Limit`, which guards payload
  sizes. `QueryService::plan` returns it when the plan needs more stages
  than `max_stages` (run paths keep answering with `AbstentionReason::
  BudgetExceeded` + lineage instead of erroring). HTTP maps it to **429**
  with kind `budget_exceeded` (MCP kind added too); the existing rate
  limiter already emits 429 + `Retry-After`.
- **Bounded pagination** (`core::page`): `paginate(total, limit, offset,
  max_page_size)` — default limit 100 (`DEFAULT_PAGE_LIMIT`), clamp to the
  `limits.max_page_size` cap, offsets past the end yield empty pages; zero
  caps rejected. `page_items` slices materialized rows and returns the
  applied window. `Query/PipelineCommand::List { limit, offset }` page
  through it; `CollectionResult` echoes applied `limit`/`offset` so capping
  is explicit, never silent. CLI (`--limit/--offset`, defaults 100/0), HTTP
  (`?limit=&offset=`), and MCP patterns updated.

## Storage and performance (§35)

- **Per-step timing**: `Checkpoint.latency_ms` (completed + failed steps;
  skipped/cancelled carry none), measured around `run_step` in
  `resume_inner`. Run-level `latency_ms`/`cost` already existed; stages now
  attribute their share for router training and `explain`.
- **Blocking isolation**: `BlockingPool` semaphore sized from
  `limits.max_blocking_tasks` (`with_limits_config`, replacing the
  previously unenforced setting); `ApplicationService::spawn_blocking`
  gates blocking closures (concurrency-cap test included). Filesystem
  source sync moved onto pool threads (`Arc<SourceService>`), so directory
  walks and file reads never block async workers; at most
  `max_blocking_tasks` syncs run at once.
- Run-list pages are capped by the same `limits.max_page_size`
  (`with_page_limit` on both runner services, default from
  `LimitsConfig`).

## Security (§36)

- **Secret handles** (`core::secret::SecretRef`): names the env var, never
  the value; `Debug`/`Display` redact; `resolve()` reads the environment
  only at backend-construction time and errors (without leaking) when
  unset. `LlmConfig::secret_ref()` defaults to `OPENAI_API_KEY`.
  `LlmConnection`'s `Debug` already redacts the backend to `"handle"`.
  Tests assert runs, audit logs, and connection debug output carry usage
  but never key material.
- **Service-level audit**: every `Command` is appended as one JSONL object
  (timestamp, family, action, outcome, error) when a sink is set — one hook
  in `OntologyService::execute` covering HTTP, CLI, and MCP uniformly.
  Failures to write are logged, never fatal. Opt-in via
  `Cubecast::with_audit_log` / `ApplicationService::with_audit_log` /
  `ONTO_AUDIT_LOG`. MCP keeps its own per-tool audit with the same
  outcome vocabulary (`ok` / `denied:` / `dry_run` / `invalid:`).
- Destructive/external gating stays where it was built: MCP `Policy`
  (read-only default, separate destructive/external switches, inline
  `confirm`), registry write-graph guards (`GraphReadOnly` on protected
  release/provenance graphs). HTTP/CLI destructive confirm gates and
  principal-carrying permission evaluation are deferred follow-ups (the
  resolved-context `permissions` vector is still populated by later work).

## Observability (§37)

- **`query explain`**: `QueryService::explain(run_id)` builds
  `QueryExplanation` purely from the stored run — status, scope, pinned
  versions, per-stage step/status/latency/detail, evidence IDs (from the
  committed answer, falling back to the evidence artifact), verification
  report, abstention, answer text. Explaining never touches the store, an
  index, or a model. Served at `GET /api/v1/query/runs/{id}/explain`
  (unknown runs → 404, non-query runs → 400/validation) and via
  `ApplicationService::explain_query`.
- **GraphRAG metrics**: `queryRuns`, `queryAbstentions`, `pipelineRuns`
  alongside existing `requests`/`errors` on `GET /api/v1/system/metrics`,
  recorded in the run, stream, and pipeline-submit handlers without
  changing the endpoint shape for existing consumers.
- `tracing` with filter + JSON mode (unchanged); OpenAPI + CLI
  `--output json|yaml|table` for automation (unchanged).

## Mock-only gate (acceptance)

`phase12_hardening.rs` (12/12, all hermetic): disabled-by-default with a
poisoned environment (no env read, no network); `BudgetExceeded` shape vs
size limits + the plan-over-budget path; pagination defaults/caps/empty
pages + service-level cap enforcement; explain content (stages with
latency, evidence IDs, verification, answer, no abstention) and rejections;
service audit JSONL (success + error outcomes, no secrets); HTTP explain +
counters through oneshot; blocking-pool concurrency bound; filesystem sync
off the async worker; secret-free runs/audit/Debug.

Full workspace: **EXIT 0, 80 suites** (including phase9/10/11/12);
`cargo fmt --check` clean; clippy reports no warnings in new code.

## Deferred follow-ups (explicitly not in this phase)

- Per-operator recall/precision tracking and benchmark adapters (§§31–32).
- Router training on accumulated `DecisionRecord`s.
- Trusted-mode principal evaluation and transport-level confirm gates for
  destructive HTTP/CLI actions.
- Live-model smoke tests, key provisioning, real cost/latency baselines.
