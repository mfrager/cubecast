# Query, Pipeline, Runs (Phase 10 — §§21, 22, 25, 26, 28, 29)

The execution core: a routed question becomes a stage DAG, the DAG runs as a
typed pipeline with checkpoints and artifact caching, and the drafted answer
is verified before anything commits. Partial text is never an answer.

Sources: `crates/ontology-core/src/{query,pipeline,run}.rs`,
`crates/ontology-application/src/{query,pipeline}_service.rs`;
tests: `tests/tests/phase10_query.rs` (12), `phase10_projects.rs`.

## Query plans (`core::query`)

- `QueryRequest` (id, text, constraints: graphs/limit/intent) → routed
  strategy → `QueryPlan`: ordered `QueryStage`s (`Lookup`, `Traverse`,
  `Global`, `Compare`, `Reason`) with operator names, fan-in `depends_on`,
  and per-stage evidence caps. `plan_query` + `QueryPlan::validate()`;
  the request `limit` is reconciled with the stage budget in `cap_stages`.
- `QueryCommand`: `Plan` (no execution), `Run { request, options }`,
  `Get { run_id }`, `List { limit, offset }` (bounded pages, see
  [hardening.md](hardening.md)), `Cancel`, `Resume`.
- `QueryOptions`: policy/budget/format overrides plus transport-safe
  `model`/`temperature` overrides (validated, never credentials).
- `QueryService::{route, plan, run, run_streaming, resume, explain}`:
  `run_inner` routes → abstains early on zero budget / out-of-scope /
  router-`Abstain` / stage-budget overflow → submits a
  `PipelineDefinition::for_query_plan` → records scope, `strategy` version
  and predicted cost on the run → returns the verified answer and the
  decision-training outcome.

## Pipelines (`core::pipeline`, `PipelineService`)

- `PipelineDefinition` (validated step DAG) with steps
  `Retrieve { operator, max_evidence }` → `Rank` → `Reason` →
  `Organize` → `Fuse` → `Render { format, max_tokens }` → `Generate` →
  `Verify`. Query assembly/render/generate/verify form the fixed run tail;
  question text is seeded as the `query` artifact (`StepOp::QUERY_KEY`).
- `resume_inner` executes steps with `Running`/`Completed`/`Skipped`/
  `Failed`/`Cancelled` checkpoints, caches typed `Artifact`s by key, and
  reuses them on resume; cancellation is observed between steps (the
  in-flight step finishes, later steps do not start). A resumed run clears
  stale cancel flags first (a stranded-`Cancelled` resume-path bug was
  fixed here).
- `PipelineCommand`: `Run`, `Submit` (store pending), `Get`,
  `List { limit, offset }`, `Cancel`, `Resume`.

## Runs (`core::run`)

`RunRecord` is immutable history: id (`urn:onto:run:<seq>`), kind
(Query/Pipeline), name, status, definition, checkpoints, artifacts, plus the
lineage evals will need — `scope` (effective scoped graphs), `versions`
(pipeline-definition, routed strategy, …), token `usage`, `latency_ms`,
`cost`, terminal `error`, timestamps. `RunStore` is the shared in-process
registry (records, checkpoints, artifact cache, cancel flags);
`ApplicationService::runs()` exposes it. Pipeline completion records
latency and the definition version; query success records scope, cost, and
the strategy version on every path, including abstentions.

## Verification + abstention (`verify`, `AnswerPolicy`)

`verify` checks every citation resolves to a stable evidence ID, the draft
cites no recorded contradiction, and the evidence meets the policy minimum.
Failures become `Abstention`s with empty text — the draft is never returned
unverified. `VerifiedAnswer` carries answer, citations, evidence IDs in
render order, usage, verification report (`checked`, citation count,
unresolved citations, coverage, verdict), and the optional abstention.

`AbstentionReason`: `Ambiguous`, `InsufficientEvidence`, `Contradictory`,
`OutOfScope`, `BudgetExceeded`. Structural triggers only (router abstain,
missing scoped graphs, zero evidence budget, stage overflow, empty/uncited
drafts, unresolved citations, cited contradictions) — no guessing, no model
judgment. `AnswerPolicy` (`require_citations`, `allow_abstention`, …) and
`[query]` budgets (`max_evidence`, `max_tokens`, `max_stages`) bound work
without relaxing correctness.

## Test coverage (Phase 10 suite)

`phase10_query.rs` (12/12): end-to-end query DAG on hand fixtures via mock
stream (plan → retrieve → assemble → render → generate_stream → verify);
abstention cases (ambiguous, out-of-scope, zero-evidence-budget →
`BudgetExceeded`); lineage assertions (scope/versions/latency/cost on
success and abstention paths); resume/cancel; list counts.
