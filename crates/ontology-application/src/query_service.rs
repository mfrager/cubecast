//! End-to-end GraphRAG query runs (Phase 10: design §§21-22, 25-26).
//!
//! [`QueryService`] routes a question through the decision layer, plans the
//! retrieval stage DAG, executes it as a [`PipelineDefinition`] via
//! [`PipelineService`](crate::pipeline_service::PipelineService), and
//! verifies the streamed draft before committing it as a [`VerifiedAnswer`].
//! Partial generation text is never an answer: the `verify` pipeline step
//! runs first, and failures become [`Abstention`]s with empty text.
//!
//! Abstention triggers, all structural (no guessing, no model judgment):
//!
//! * router `Abstain` with high ambiguity → [`Ambiguous`](AbstentionReason::Ambiguous);
//! * router `Abstain` otherwise → [`InsufficientEvidence`](AbstentionReason::InsufficientEvidence);
//! * scoped graphs missing from the store → [`OutOfScope`](AbstentionReason::OutOfScope);
//! * zero evidence budget or more stages than `max_stages` →
//!   [`BudgetExceeded`](AbstentionReason::BudgetExceeded);
//! * empty or uncited drafts, unresolved citations, cited contradictions →
//!   [`InsufficientEvidence`](AbstentionReason::InsufficientEvidence) or
//!   [`Contradictory`](AbstentionReason::Contradictory) via [`verify`](query::verify).
//!
//! Wall-clock timeouts are recorded on budgets but not enforced here:
//! every step is a bounded deterministic operation or a single LLM turn,
//! and transports (Phase 11) own cancellation deadlines.

use std::sync::Arc;
use std::time::Instant;

use ontology_core::command::{CommandResult, QueryCommand};
use ontology_core::decision::{
    Decision, DecisionContext, DecisionOutcome, GraphFeatures, IndexFeatures, OntologyFeatures,
    QuestionFeatures, ResourceBudget,
};
use ontology_core::error::{Error, Result};
use ontology_core::evidence::EvidenceSet;
use ontology_core::evidence::{QueryRequest, TokenUsage};
use ontology_core::llm::LlmConnection;
use ontology_core::model::GraphName;
use ontology_core::pipeline::{PipelineDefinition, StepOp};
use ontology_core::query::{
    self, AbstentionReason, AnswerPolicy, ExplainedStage, QueryExplanation, QueryPlan,
    VerifiedAnswer,
};
use ontology_core::rdf::RdfStore;
use ontology_core::retrieval::RenderFormat;
use ontology_core::run::{Artifact, ArtifactKind, RunKind, RunRecord, RunStatus, RunStore};

use crate::decision_service::DecisionService;
use crate::pipeline_service::{run_collection, PipelineService};
use crate::reasoning_service::ReasoningService;
use crate::retrieval_service::RetrievalService;

/// Borrowed execution handles plus query policy for one query call.
pub struct QueryService<'a> {
    retrieval: &'a RetrievalService,
    reasoning: &'a ReasoningService,
    decisions: &'a DecisionService,
    store: &'a Arc<dyn RdfStore>,
    llm: &'a LlmConnection,
    runs: &'a RunStore,
    policy: AnswerPolicy,
    budget: ResourceBudget,
    max_stages: usize,
    page_limit: usize,
}

impl<'a> QueryService<'a> {
    /// Borrows the execution handles, the shared run registry, and the
    /// effective query policy, budgets, and stage cap.
    pub fn new(
        retrieval: &'a RetrievalService,
        reasoning: &'a ReasoningService,
        decisions: &'a DecisionService,
        store: &'a Arc<dyn RdfStore>,
        llm: &'a LlmConnection,
        runs: &'a RunStore,
        policy: AnswerPolicy,
        budget: ResourceBudget,
        max_stages: usize,
    ) -> Self {
        Self {
            retrieval,
            reasoning,
            decisions,
            store,
            llm,
            runs,
            policy,
            budget,
            max_stages,
            page_limit: ontology_core::config::LimitsConfig::default().max_page_size,
        }
    }

    /// Caps `List` pages at `max_page_size` (Phase 12: design §38).
    #[must_use]
    pub fn with_page_limit(mut self, page_limit: usize) -> Self {
        self.page_limit = page_limit.max(1);
        self
    }

    /// Dispatches one [`QueryCommand`].
    ///
    /// # Errors
    ///
    /// Rejects unknown runs and resume requests for runs without answers;
    /// propagates step failures after recording them on the run. Abstentions
    /// are answers, not errors.
    pub async fn execute(&self, command: QueryCommand) -> Result<CommandResult> {
        match command {
            QueryCommand::Plan { request, features } => {
                let plan = self.plan(&request, features.as_ref())?;
                Ok(CommandResult::QueryPlan(plan))
            }
            QueryCommand::Run { request, options } => {
                let answer = self.run(&request, options).await?;
                Ok(CommandResult::Answer(answer))
            }
            QueryCommand::Get { run_id } => Ok(CommandResult::Run(self.runs.get(&run_id)?)),
            QueryCommand::List { limit, offset } => {
                let records: Vec<RunRecord> = self
                    .runs
                    .list()?
                    .into_iter()
                    .filter(|record| record.kind == RunKind::Query)
                    .collect();
                let page =
                    ontology_core::page::paginate(records.len(), limit, offset, self.page_limit)?;
                run_collection(records, page)
            }
            QueryCommand::Cancel { run_id } => {
                Ok(CommandResult::Run(self.runs.request_cancel(&run_id)?))
            }
            QueryCommand::Resume { run_id } => {
                let answer = self.resume(&run_id).await?;
                Ok(CommandResult::Answer(answer))
            }
        }
    }

    /// Routes the question and builds the retrieval stage DAG without
    /// executing it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] when the router abstains and
    /// [`Error::BudgetExceeded`] when the plan exceeds the stage budget.
    pub fn plan(
        &self,
        request: &QueryRequest,
        features: Option<&QuestionFeatures>,
    ) -> Result<QueryPlan> {
        let (decision, ctx) = self.route(request, features, &self.budget);
        if decision.strategy == ontology_core::decision::RetrievalDecision::Abstain {
            let (reason, message) = abstain_for_router(&ctx);
            return Err(Error::validation(format!(
                "query abstains ({}): {message}",
                reason.as_str()
            )));
        }
        let mut plan = query::plan_query(request, &decision, &ctx)?;
        self.cap_stages(&mut plan, request)?;
        if plan.stages.len() > self.max_stages {
            return Err(Error::budget_exceeded(
                "max_stages",
                format!(
                    "plan needs {} stages but the budget allows {}",
                    plan.stages.len(),
                    self.max_stages
                ),
            ));
        }
        Ok(plan)
    }

    /// Explains a stored query run without re-running it (Phase 12: design
    /// §37).
    ///
    /// Surfaces the resolved scope, pinned versions, executed definition
    /// steps with per-stage timing, evidence IDs, the verification report,
    /// and the abstention reason when the run refused — everything built
    /// purely from the stored [`RunRecord`], so explaining never touches
    /// the store, an index, or a model.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for unknown runs and
    /// [`Error::validation`] for non-query runs.
    pub fn explain(&self, run_id: &ontology_core::id::Id) -> Result<QueryExplanation> {
        let record = self.runs.get(run_id)?;
        if record.kind != RunKind::Query {
            return Err(Error::validation(format!(
                "run {} is not a query run",
                run_id.as_str()
            )));
        }
        let stages = record
            .checkpoints
            .iter()
            .map(|checkpoint| ExplainedStage {
                step_id: checkpoint.step_id.clone(),
                status: format!("{:?}", checkpoint.status).to_lowercase(),
                latency_ms: checkpoint.latency_ms,
                detail: checkpoint.detail.clone(),
            })
            .collect::<Vec<_>>();
        let mut explanation = QueryExplanation {
            run_id: record.id.to_string(),
            status: format!("{:?}", record.status).to_lowercase(),
            scope: record.scope.clone(),
            versions: record.versions.clone(),
            stages,
            usage: record.usage.clone(),
            latency_ms: record.latency_ms,
            cost: record.cost,
            evidence_ids: Vec::new(),
            verification: None,
            abstention: None,
            answer: String::new(),
        };
        // Prefer the committed answer artifact: it carries the rendered
        // evidence order, the verification report, and the abstention.
        if let Ok(artifact) = self.runs.artifact(run_id, "answer") {
            if let Ok(answer) = serde_json::from_value::<VerifiedAnswer>(artifact.payload.clone()) {
                explanation.evidence_ids = answer.evidence_ids.clone();
                explanation.verification = Some(answer.verification.clone());
                explanation.abstention = answer.abstention.clone();
                explanation.answer = answer.answer.clone();
                return Ok(explanation);
            }
        }
        // Fall back to the assembled evidence when no answer committed yet.
        if let Ok(artifact) = self.runs.artifact(run_id, "evidence") {
            if let Ok(evidence) = serde_json::from_value::<EvidenceSet>(artifact.payload.clone()) {
                explanation.evidence_ids =
                    evidence.items.iter().map(|item| item.id.clone()).collect();
            }
        }
        Ok(explanation)
    }

    /// Plans, executes, verifies, and returns one answer (or abstention).
    ///
    /// # Errors
    ///
    /// Propagates step failures after recording them; abstentions return
    /// [`VerifiedAnswer`] with `abstention` set.
    pub async fn run(
        &self,
        request: &QueryRequest,
        options: ontology_core::command::QueryOptions,
    ) -> Result<VerifiedAnswer> {
        self.run_inner(request, options, None).await
    }

    /// Runs like [`run`](Self::run), forwarding every non-empty generation
    /// delta to `sink` as it streams so transports (HTTP SSE, CLI
    /// `--stream`) can emit partial text. The collected answer still flows
    /// through verification before anything is committed.
    ///
    /// # Errors
    ///
    /// Same as [`run`](Self::run).
    pub async fn run_streaming(
        &self,
        request: &QueryRequest,
        options: ontology_core::command::QueryOptions,
        sink: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<VerifiedAnswer> {
        self.run_inner(request, options, Some(sink)).await
    }

    /// Shared implementation of [`run`](Self::run) and
    /// [`run_streaming`](Self::run_streaming).
    async fn run_inner(
        &self,
        request: &QueryRequest,
        options: ontology_core::command::QueryOptions,
        sink: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> Result<VerifiedAnswer> {
        let started = Instant::now();
        let policy = options
            .policy
            .clone()
            .unwrap_or_else(|| self.policy.clone());
        let budget = options
            .budget
            .clone()
            .unwrap_or_else(|| self.budget.clone());
        let format = options.format.unwrap_or(RenderFormat::Rdf);
        // Transport overrides are model/budget/temperature only, never
        // credentials; reject degenerate values before planning.
        if let Some(temperature) = options.temperature {
            if !(temperature.is_finite() && temperature >= 0.0) {
                return Err(Error::validation(
                    "query temperature override must be a finite value >= 0.0",
                ));
            }
        }
        if let Some(model) = options.model.as_deref() {
            if model.trim().is_empty() {
                return Err(Error::validation(
                    "query model override must be non-empty when set",
                ));
            }
        }
        // Every run gets a record first, so even pre-execution abstentions
        // leave lineage for evaluation.
        if budget.max_evidence == 0 {
            return self
                .abstain(
                    request,
                    AbstentionReason::BudgetExceeded,
                    "refusing: the evidence budget is zero",
                    Vec::new(),
                    0.0,
                )
                .await;
        }
        if let Some(scope) = self.out_of_scope(request)? {
            return self
                .abstain(
                    request,
                    AbstentionReason::OutOfScope,
                    format!(
                        "refusing: scoped graph(s) {scope} not present in the store",
                        scope = scope.join(", ")
                    ),
                    Vec::new(),
                    0.0,
                )
                .await;
        }
        let (decision, ctx) = self.route(request, options.features.as_ref(), &budget);
        if decision.strategy == ontology_core::decision::RetrievalDecision::Abstain {
            let (reason, message) = abstain_for_router(&ctx);
            let answer = self
                .abstain(
                    request,
                    reason,
                    message,
                    Vec::new(),
                    f64::from(decision.expected_cost),
                )
                .await?;
            self.record_outcome(&decision, &answer, started);
            return Ok(answer);
        }
        let mut plan = query::plan_query(request, &decision, &ctx)?;
        self.cap_stages(&mut plan, request)?;
        if plan.stages.len() > self.max_stages {
            let answer = self
                .abstain(
                    request,
                    AbstentionReason::BudgetExceeded,
                    format!(
                        "refusing: plan needs {} stages but the budget allows {}",
                        plan.stages.len(),
                        self.max_stages
                    ),
                    Vec::new(),
                    f64::from(decision.expected_cost),
                )
                .await?;
            self.record_outcome(&decision, &answer, started);
            return Ok(answer);
        }
        let definition =
            PipelineDefinition::for_query_plan(&plan, format, budget.max_tokens.max(1));
        let mut pipeline =
            PipelineService::new(self.retrieval, self.reasoning, self.llm, self.runs, policy)
                .with_generation_overrides(options.model.clone(), options.temperature);
        if let Some(sink) = sink {
            pipeline = pipeline.with_chunk_sink(sink);
        }
        let record = pipeline.submit(definition, request, RunKind::Query)?;
        let record = pipeline.resume_inner(&record.id).await?;
        // Query-level lineage for evaluation: routed strategy version,
        // predicted cost, and the effective scoped graphs.
        let scope = self.effective_scope(request)?;
        let strategy = decision.strategy.as_str().to_owned();
        let cost = f64::from(decision.expected_cost);
        self.runs.update(&record.id, |record| {
            record.scope = scope;
            record.cost = Some(cost);
            record.versions.insert("strategy".to_owned(), strategy);
        })?;
        let answer = self.run_answer(&record.id)?;
        self.record_outcome(&decision, &answer, started);
        Ok(answer)
    }

    /// Resumes a stored query run and returns its verified answer.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for unknown runs or runs without a
    /// committed answer; returns [`Error::validation`] for non-query runs.
    pub async fn resume(&self, run_id: &ontology_core::id::Id) -> Result<VerifiedAnswer> {
        let record = self.runs.get(run_id)?;
        if record.kind != RunKind::Query {
            return Err(Error::validation(format!(
                "run {} is not a query run",
                run_id.as_str()
            )));
        }
        if record.status == RunStatus::Completed {
            return self.run_answer(run_id);
        }
        let pipeline = PipelineService::new(
            self.retrieval,
            self.reasoning,
            self.llm,
            self.runs,
            self.policy.clone(),
        );
        let record = pipeline.resume_inner(run_id).await?;
        let _ = record;
        self.run_answer(run_id)
    }

    /// Reads the committed `answer` artifact of a run.
    fn run_answer(&self, run_id: &ontology_core::id::Id) -> Result<VerifiedAnswer> {
        let artifact = self.runs.artifact(run_id, "answer")?;
        if artifact.kind != ArtifactKind::Answer {
            return Err(Error::validation(format!(
                "run {} has no committed answer",
                run_id.as_str()
            )));
        }
        serde_json::from_value(artifact.payload).map_err(Error::serialization)
    }

    /// Routes the question through the decision layer. Feature extraction
    /// from raw text is deferred; callers pass overrides via `features`.
    fn route(
        &self,
        _request: &QueryRequest,
        features: Option<&QuestionFeatures>,
        budget: &ResourceBudget,
    ) -> (Decision, DecisionContext) {
        let question = features.cloned().unwrap_or_default();
        let ctx = DecisionContext {
            question,
            ontology: OntologyFeatures::default(),
            graph: GraphFeatures::default(),
            index: IndexFeatures {
                has_vector: true,
                has_lexical: true,
                has_graph: true,
                has_community: false,
                has_tree: false,
            },
            budget: budget.clone(),
        };
        let decision = self.decisions.decide(&ctx);
        (decision, ctx)
    }

    /// Sequence number of the latest decision record, for outcome reporting.
    fn latest_decision_seq(&self) -> Option<u64> {
        self.decisions
            .records()
            .iter()
            .map(|record| record.seq)
            .max()
    }

    /// Completes the decision training row for this run: the route above
    /// pushed the newest record, so the latest sequence is this run's row
    /// unless a concurrent route interleaved (best effort then).
    fn record_outcome(&self, decision: &Decision, answer: &VerifiedAnswer, started: Instant) {
        let Some(seq) = self.latest_decision_seq() else {
            return;
        };
        let note = match &answer.abstention {
            Some(abstention) => format!("abstained: {}", abstention.reason.as_str()),
            None => "answer verified".to_owned(),
        };
        let _ = self.decisions.record_outcome(
            seq,
            DecisionOutcome {
                valid: !answer.is_abstention(),
                latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                cost: decision.expected_cost,
                note: Some(note),
            },
        );
    }

    /// Applies the request limit on top of the budgeted per-stage caps.
    fn cap_stages(&self, plan: &mut QueryPlan, request: &QueryRequest) -> Result<()> {
        let cap = request
            .constraints
            .limit
            .unwrap_or(usize::MAX)
            .min(self.budget.max_evidence.max(1));
        for stage in &mut plan.stages {
            stage.max_evidence = stage.max_evidence.min(cap).max(1);
        }
        plan.validate()
    }

    /// Names requested graphs missing from the store; `None` when the scope
    /// resolves (empty constraints or at least one graph present).
    fn out_of_scope(&self, request: &QueryRequest) -> Result<Option<Vec<String>>> {
        if request.constraints.graphs.is_empty() {
            return Ok(None);
        }
        let graphs = self.store.graphs()?;
        let present: Vec<String> = graphs
            .iter()
            .filter_map(|name| match name {
                GraphName::Iri(iri) => Some(iri.as_str().to_owned()),
                _ => None,
            })
            .collect();
        let missing: Vec<String> = request
            .constraints
            .graphs
            .iter()
            .filter(|wanted| !present.iter().any(|have| have == *wanted))
            .cloned()
            .collect();
        if missing.len() == request.constraints.graphs.len() {
            Ok(Some(missing))
        } else {
            Ok(None)
        }
    }

    /// Effective scoped graphs for lineage: the requested scope when set,
    /// otherwise every graph present in the store.
    fn effective_scope(&self, request: &QueryRequest) -> Result<Vec<String>> {
        let graphs = self.store.graphs()?;
        let present: Vec<String> = graphs
            .iter()
            .filter_map(|name| match name {
                GraphName::Iri(iri) => Some(iri.as_str().to_owned()),
                _ => None,
            })
            .collect();
        if request.constraints.graphs.is_empty() {
            return Ok(present);
        }
        Ok(request
            .constraints
            .graphs
            .iter()
            .filter(|wanted| present.iter().any(|have| have == *wanted))
            .cloned()
            .collect())
    }

    /// Commits an abstention as a completed run with lineage.
    async fn abstain(
        &self,
        request: &QueryRequest,
        reason: AbstentionReason,
        message: impl Into<String>,
        evidence_ids: Vec<String>,
        cost: f64,
    ) -> Result<VerifiedAnswer> {
        if !self.policy.allow_abstention {
            return Err(Error::Unavailable {
                operation: "no verifiable answer and answer-policy abstention is disabled"
                    .to_owned(),
            });
        }
        let id = self.runs.alloc_id()?;
        let mut record = RunRecord::new(id.clone(), RunKind::Query, &request.text);
        record.status = RunStatus::Completed;
        self.runs.insert(record)?;
        self.runs.put_artifact(
            &id,
            Artifact {
                key: StepOp::QUERY_KEY.to_owned(),
                kind: ArtifactKind::Query,
                payload: serde_json::to_value(request).map_err(Error::serialization)?,
                produced_by: None,
                at: chrono::Utc::now(),
            },
        )?;
        let answer =
            VerifiedAnswer::abstained(id.to_string(), &request.id, reason, message, evidence_ids);
        self.runs.put_artifact(
            &id,
            Artifact {
                key: "answer".to_owned(),
                kind: ArtifactKind::Answer,
                payload: serde_json::to_value(&answer).map_err(Error::serialization)?,
                produced_by: None,
                at: chrono::Utc::now(),
            },
        )?;
        // Abstention lineage: attempted scope, zero or predicted cost, and
        // a marker version so evaluations can separate refused runs.
        let scope = self.effective_scope(request)?;
        self.runs.update(&id, |record| {
            record.usage = TokenUsage::default();
            record.scope = scope;
            record.cost = Some(cost);
            let latency = chrono::Utc::now()
                .signed_duration_since(record.created_at)
                .num_milliseconds()
                .max(0);
            record.latency_ms = Some(latency as u64);
            record
                .versions
                .insert("path".to_owned(), "pre-generation-abstention".to_owned());
        })?;
        Ok(answer)
    }
}

/// Maps a router `Abstain` to its reason: ambiguity first, otherwise the
/// validity gate found no usable strategy.
fn abstain_for_router(ctx: &DecisionContext) -> (AbstentionReason, String) {
    if ctx.question.ambiguity_score >= 0.7 {
        (
            AbstentionReason::Ambiguous,
            "refusing: the question is ambiguous under the resolved scope".to_owned(),
        )
    } else {
        (
            AbstentionReason::InsufficientEvidence,
            "refusing: no valid retrieval strategy under the resolved scope".to_owned(),
        )
    }
}
