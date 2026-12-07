//! Typed pipeline execution with checkpoints, resume, and artifact caching
//! (Phase 10: design §§28-29).
//!
//! [`PipelineService`] borrows the retrieval, reasoning, and LLM handles
//! per call and shares the [`RunStore`] with the application service,
//! so run records (and cancellation flags) survive across commands. Every
//! step checkpoints before and after execution; cached output artifacts make
//! resume skip completed work instead of re-running it. Cancellation is
//! observed between steps: the in-flight step finishes, later steps do not
//! start.
//!
//! The `generate` step never calls the model with zero evidence: an empty
//! rendered context yields an empty draft with no citations, and the
//! `verify` step then abstains instead of committing text.

use ontology_core::command::{CollectionResult, CommandResult, PipelineCommand};
use ontology_core::error::{Error, Result};
use ontology_core::evidence::{EvidenceSet, QueryRequest};
use ontology_core::id::Id;
use ontology_core::llm::LlmConnection;
use ontology_core::pipeline::{PipelineDefinition, PipelineStep, StepOp};
use ontology_core::query::{self, AnswerPolicy};
use ontology_core::retrieval::{
    ContextRenderer, FormatRenderer, GenerationContext, GenerationOutput, Generator,
    IdentityOrganizer, Organizer, Ranker, ReasoningContext, ReasoningOutput, RenderContext,
    RenderedContext, RetrievalContext, ScoreRanker, TemplateGenerator,
};
use ontology_core::run::{
    Artifact, ArtifactKind, Checkpoint, RunKind, RunRecord, RunStatus, RunStore, StepStatus,
};

use crate::llm_hook::AgentStreamLanguageModel;
use crate::reasoning_service::ReasoningService;
use crate::retrieval_service::RetrievalService;

/// Borrowed execution handles for one pipeline call.
pub struct PipelineService<'a> {
    retrieval: &'a RetrievalService,
    reasoning: &'a ReasoningService,
    llm: &'a LlmConnection,
    runs: &'a RunStore,
    policy: AnswerPolicy,
    model_override: Option<String>,
    temperature_override: Option<f32>,
    chunk_sink: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    page_limit: usize,
}

impl<'a> PipelineService<'a> {
    /// Borrows the execution handles and the shared run registry.
    pub fn new(
        retrieval: &'a RetrievalService,
        reasoning: &'a ReasoningService,
        llm: &'a LlmConnection,
        runs: &'a RunStore,
        policy: AnswerPolicy,
    ) -> Self {
        Self {
            retrieval,
            reasoning,
            llm,
            runs,
            policy,
            model_override: None,
            temperature_override: None,
            chunk_sink: None,
            page_limit: ontology_core::config::LimitsConfig::default().max_page_size,
        }
    }

    /// Caps `List` pages at `max_page_size` (Phase 12: design §38).
    #[must_use]
    pub fn with_page_limit(mut self, page_limit: usize) -> Self {
        self.page_limit = page_limit.max(1);
        self
    }

    /// Forwards every non-empty generation delta to `sink` while collecting.
    ///
    /// Transports use this for streaming (HTTP SSE, CLI `--stream`); the
    /// collected draft still goes through `verify` before anything commits.
    #[must_use]
    pub fn with_chunk_sink(mut self, sink: tokio::sync::mpsc::UnboundedSender<String>) -> Self {
        self.chunk_sink = Some(sink);
        self
    }

    /// Overrides the model and sampling temperature for `generate` steps.
    ///
    /// Mirrors the transport rule: model, budget, and temperature overrides
    /// only — never credentials. The backend still comes from the
    /// [`LlmConnection`].
    #[must_use]
    pub fn with_generation_overrides(
        mut self,
        model: Option<String>,
        temperature: Option<f32>,
    ) -> Self {
        self.model_override = model;
        self.temperature_override = temperature;
        self
    }

    /// Dispatches one [`PipelineCommand`].
    ///
    /// # Errors
    ///
    /// Rejects invalid definitions, unknown runs, and resume requests for
    /// runs without a stored definition; propagates step failures after
    /// recording them on the run.
    pub async fn execute(&self, command: PipelineCommand) -> Result<CommandResult> {
        match command {
            PipelineCommand::Run { definition, query } => {
                let record = self.submit(definition, &query, RunKind::Pipeline)?;
                let record = self.resume_inner(&record.id).await?;
                Ok(CommandResult::Run(record))
            }
            PipelineCommand::Submit { definition, query } => {
                let record = self.submit(definition, &query, RunKind::Pipeline)?;
                Ok(CommandResult::Run(record))
            }
            PipelineCommand::Get { run_id } => Ok(CommandResult::Run(self.runs.get(&run_id)?)),
            PipelineCommand::List { limit, offset } => {
                let records: Vec<RunRecord> = self
                    .runs
                    .list()?
                    .into_iter()
                    .filter(|record| record.kind == RunKind::Pipeline)
                    .collect();
                let page =
                    ontology_core::page::paginate(records.len(), limit, offset, self.page_limit)?;
                run_collection(records, page)
            }
            PipelineCommand::Cancel { run_id } => {
                Ok(CommandResult::Run(self.runs.request_cancel(&run_id)?))
            }
            PipelineCommand::Resume { run_id } => {
                let record = self.resume_inner(&run_id).await?;
                Ok(CommandResult::Run(record))
            }
        }
    }

    /// Validates the definition, seeds the `query` artifact, and stores a
    /// pending run record.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an invalid definition.
    pub fn submit(
        &self,
        definition: PipelineDefinition,
        query: &QueryRequest,
        kind: RunKind,
    ) -> Result<RunRecord> {
        definition.validate()?;
        let id = self.runs.alloc_id()?;
        let mut record = RunRecord::new(id.clone(), kind, &query.text);
        record.definition = Some(definition);
        self.runs.insert(record)?;
        self.runs.put_artifact(
            &id,
            Artifact {
                key: StepOp::QUERY_KEY.to_owned(),
                kind: ArtifactKind::Query,
                payload: serde_json::to_value(query).map_err(Error::serialization)?,
                produced_by: None,
                at: chrono::Utc::now(),
            },
        )?;
        self.runs.get(&id)
    }

    /// Runs a stored definition to completion, reusing cached artifacts.
    /// Completed runs return unchanged; running runs return as-is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for unknown runs or runs without a stored
    /// definition; propagates the first step failure after recording it.
    pub async fn resume_inner(&self, id: &Id) -> Result<RunRecord> {
        let record = self.runs.get(id)?;
        if record.status == RunStatus::Running {
            return Ok(record);
        }
        if record.status == RunStatus::Completed {
            // A no-op resume clears a stale cancellation flag so the
            // record reflects its status.
            self.runs.clear_cancel(id)?;
            return Ok(record);
        }
        let definition = record.definition.clone().ok_or_else(|| Error::NotFound {
            kind: "pipeline definition",
            id: id.to_string(),
        })?;
        definition.validate()?;
        // Clear the request that cancelled or failed the previous attempt;
        // without this the first step boundary would stop the resume.
        self.runs.clear_cancel(id)?;
        self.runs.update(id, |record| {
            record.status = RunStatus::Running;
            record.error = None;
        })?;
        let query = self.run_query(id)?;
        for step in &definition.steps {
            if self.runs.is_cancel_requested(id) {
                return self.cancel_remaining(id, &step.id).await;
            }
            if self.outputs_cached(id, step)? {
                self.runs.checkpoint(
                    id,
                    Checkpoint {
                        step_id: step.id.clone(),
                        status: StepStatus::Skipped,
                        artifacts: step
                            .outputs
                            .iter()
                            .map(|output| output.key.clone())
                            .collect(),
                        detail: Some(format!("{} outputs reused from cache", step.op.name())),
                        latency_ms: None,
                        at: chrono::Utc::now(),
                    },
                )?;
                continue;
            }
            self.runs.checkpoint(
                id,
                Checkpoint {
                    step_id: step.id.clone(),
                    status: StepStatus::Running,
                    artifacts: Vec::new(),
                    detail: None,
                    latency_ms: None,
                    at: chrono::Utc::now(),
                },
            )?;
            let step_started = std::time::Instant::now();
            match self.run_step(id, step, &query).await {
                Ok(artifacts) => {
                    let keys: Vec<String> =
                        artifacts.iter().map(|(key, _, _)| key.clone()).collect();
                    for (key, kind, payload) in artifacts {
                        if let ArtifactKind::Answer = kind {
                            // Verified answers also record their usage on the run.
                            if let Ok(answer) =
                                serde_json::from_value::<query::VerifiedAnswer>(payload.clone())
                            {
                                self.accumulate_usage(id, &answer.usage)?;
                            }
                        }
                        self.runs.put_artifact(
                            id,
                            Artifact {
                                key,
                                kind,
                                payload,
                                produced_by: Some(step.id.clone()),
                                at: chrono::Utc::now(),
                            },
                        )?;
                    }
                    let latency_ms =
                        u64::try_from(step_started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    self.runs.checkpoint(
                        id,
                        Checkpoint {
                            step_id: step.id.clone(),
                            status: StepStatus::Completed,
                            artifacts: keys,
                            detail: Some(step.op.name().to_owned()),
                            latency_ms: Some(latency_ms),
                            at: chrono::Utc::now(),
                        },
                    )?;
                }
                Err(error) => {
                    let message = error.to_string();
                    let latency_ms =
                        u64::try_from(step_started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    self.runs.checkpoint(
                        id,
                        Checkpoint {
                            step_id: step.id.clone(),
                            status: StepStatus::Failed,
                            artifacts: Vec::new(),
                            detail: Some(message.clone()),
                            latency_ms: Some(latency_ms),
                            at: chrono::Utc::now(),
                        },
                    )?;
                    self.runs.update(id, |record| {
                        record.status = RunStatus::Failed;
                        record.error = Some(message.clone());
                    })?;
                    return Err(error);
                }
            }
        }
        if self.runs.is_cancel_requested(id) {
            return self.cancel_remaining(id, "complete").await;
        }
        let definition_id = definition.id.clone();
        self.runs.update(id, |record| {
            record.status = RunStatus::Completed;
            // Termination lineage for evaluation: wall-clock latency and
            // the exact definition version this run executed.
            let latency = chrono::Utc::now()
                .signed_duration_since(record.created_at)
                .num_milliseconds()
                .max(0);
            record.latency_ms = Some(latency as u64);
            record
                .versions
                .insert("pipeline-definition".to_owned(), definition_id.clone());
        })
    }

    /// Reads the seeded question for a run.
    fn run_query(&self, id: &Id) -> Result<QueryRequest> {
        let artifact = self.runs.artifact(id, StepOp::QUERY_KEY)?;
        serde_json::from_value(artifact.payload).map_err(Error::serialization)
    }

    /// Whether every declared output is already cached.
    fn outputs_cached(&self, id: &Id, step: &PipelineStep) -> Result<bool> {
        let record = self.runs.get(id)?;
        let done: std::collections::BTreeSet<&str> = record
            .checkpoints
            .iter()
            .filter(|checkpoint| {
                checkpoint.step_id == step.id
                    && matches!(
                        checkpoint.status,
                        StepStatus::Completed | StepStatus::Skipped
                    )
            })
            .flat_map(|checkpoint| checkpoint.artifacts.iter().map(String::as_str))
            .collect();
        Ok(step.outputs.iter().all(|output| {
            done.contains(output.key.as_str()) || record.artifacts.contains_key(&output.key)
        }))
    }

    /// Marks the run cancelled from `step_id` onward.
    async fn cancel_remaining(&self, id: &Id, step_id: &str) -> Result<RunRecord> {
        self.runs.checkpoint(
            id,
            Checkpoint {
                step_id: step_id.to_owned(),
                status: StepStatus::Cancelled,
                artifacts: Vec::new(),
                detail: Some("cancel requested".to_owned()),
                latency_ms: None,
                at: chrono::Utc::now(),
            },
        )?;
        self.runs.update(id, |record| {
            record.status = RunStatus::Cancelled;
        })
    }

    /// Adds generation usage to the run totals.
    fn accumulate_usage(&self, id: &Id, usage: &ontology_core::evidence::TokenUsage) -> Result<()> {
        let prompt = usage.prompt_tokens;
        let completion = usage.completion_tokens;
        self.runs.update(id, |record| {
            record.usage.prompt_tokens = record.usage.prompt_tokens.saturating_add(prompt);
            record.usage.completion_tokens =
                record.usage.completion_tokens.saturating_add(completion);
        })?;
        Ok(())
    }

    /// Executes one step, returning `(key, kind, payload)` triples.
    async fn run_step(
        &self,
        id: &Id,
        step: &PipelineStep,
        query: &QueryRequest,
    ) -> Result<Vec<(String, ArtifactKind, serde_json::Value)>> {
        match &step.op {
            StepOp::Retrieve {
                operator,
                max_evidence,
            } => {
                let evidence = self
                    .retrieval
                    .retrieve(ontology_core::command::RetrievalRequest {
                        operator: operator.clone(),
                        text: query.text.clone(),
                        limit: Some((*max_evidence).max(1)),
                    })
                    .await?;
                let payload = serde_json::to_value(&evidence).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Evidence,
                    payload,
                )])
            }
            StepOp::Rank => {
                let evidence = self.evidence_input(id, &step.inputs[0])?;
                let ctx = RetrievalContext {
                    limit: evidence.items.len().max(1),
                    graphs: Vec::new(),
                };
                let ranked = ScoreRanker.rank(query, evidence, &ctx).await?;
                let payload = serde_json::to_value(&ranked).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Evidence,
                    payload,
                )])
            }
            StepOp::Reason { max_derivations } => {
                let evidence = self.evidence_input(id, &step.inputs[0])?;
                let ctx = ReasoningContext {
                    max_derivations: (*max_derivations).max(1),
                };
                let output = self.reasoning.reason(query, evidence, &ctx).await?;
                let payload = serde_json::to_value(&output).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Reasoning,
                    payload,
                )])
            }
            StepOp::Organize => {
                let evidence = self.evidence_input(id, &step.inputs[0])?;
                let ctx = RetrievalContext {
                    limit: evidence.items.len().max(1),
                    graphs: Vec::new(),
                };
                let organized = IdentityOrganizer.organize(query, evidence, &ctx).await?;
                let payload = serde_json::to_value(&organized).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Evidence,
                    payload,
                )])
            }
            StepOp::Fuse => {
                let mut merged = EvidenceSet::default();
                for key in &step.inputs {
                    merged.merge(self.evidence_input(id, key)?);
                }
                merged
                    .metadata
                    .insert("operator".to_owned(), "pipeline-fuse".to_owned());
                let payload = serde_json::to_value(&merged).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Evidence,
                    payload,
                )])
            }
            StepOp::Render { format, max_tokens } => {
                let evidence = self.evidence_input(id, &step.inputs[0])?;
                let ctx = RenderContext {
                    format: *format,
                    max_tokens: *max_tokens,
                };
                let rendered = FormatRenderer.render(&evidence, &ctx).await?;
                let payload = serde_json::to_value(&rendered).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Rendered,
                    payload,
                )])
            }
            StepOp::Generate { max_tokens } => {
                let rendered = self.rendered_input(id, &step.inputs[0])?;
                let output = self.generate(id, query, &rendered, *max_tokens).await?;
                let payload = serde_json::to_value(&output).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Draft,
                    payload,
                )])
            }
            StepOp::Verify => {
                let draft = self.draft_input(id, &step.inputs[0])?;
                let evidence = self.evidence_input(id, &step.inputs[1])?;
                let answer = query::verify(
                    &id.to_string(),
                    query,
                    &draft.answer,
                    draft.citations.clone(),
                    draft
                        .citations
                        .iter()
                        .map(|citation| citation.evidence_id.clone())
                        .collect(),
                    draft.usage.clone(),
                    &evidence,
                    &self.policy,
                    false,
                );
                let payload = serde_json::to_value(&answer).map_err(Error::serialization)?;
                Ok(vec![(
                    step.outputs[0].key.clone(),
                    ArtifactKind::Answer,
                    payload,
                )])
            }
        }
    }

    /// Reads an evidence artifact, extracting enriched evidence out of
    /// reasoning output.
    fn evidence_input(&self, id: &Id, key: &str) -> Result<EvidenceSet> {
        let artifact = self.runs.artifact(id, key)?;
        match artifact.kind {
            ArtifactKind::Evidence => {
                serde_json::from_value(artifact.payload).map_err(Error::serialization)
            }
            ArtifactKind::Reasoning => {
                let output: ReasoningOutput =
                    serde_json::from_value(artifact.payload).map_err(Error::serialization)?;
                Ok(output.evidence)
            }
            other => Err(Error::validation(format!(
                "expected evidence for {key:?}, found {other:?}"
            ))),
        }
    }

    /// Reads a rendered-context artifact.
    fn rendered_input(&self, id: &Id, key: &str) -> Result<RenderedContext> {
        let artifact = self.runs.artifact(id, key)?;
        if artifact.kind != ArtifactKind::Rendered {
            return Err(Error::validation(format!(
                "expected rendered context for {key:?}, found {:?}",
                artifact.kind
            )));
        }
        serde_json::from_value(artifact.payload).map_err(Error::serialization)
    }

    /// Reads an unverified draft artifact.
    fn draft_input(&self, id: &Id, key: &str) -> Result<GenerationOutput> {
        let artifact = self.runs.artifact(id, key)?;
        if artifact.kind != ArtifactKind::Draft {
            return Err(Error::validation(format!(
                "expected generation draft for {key:?}, found {:?}",
                artifact.kind
            )));
        }
        serde_json::from_value(artifact.payload).map_err(Error::serialization)
    }

    /// Streams one answer turn: the attached backend when enabled, the
    /// deterministic template fallback otherwise. Empty evidence never
    /// reaches the model: it yields an empty draft the verifier refuses.
    async fn generate(
        &self,
        id: &Id,
        query: &QueryRequest,
        rendered: &RenderedContext,
        max_tokens: u32,
    ) -> Result<GenerationOutput> {
        if rendered.evidence_ids.is_empty() {
            return Ok(GenerationOutput {
                answer: String::new(),
                citations: Vec::new(),
                usage: ontology_core::evidence::TokenUsage::default(),
                metadata: ontology_core::evidence::Metadata::from([(
                    "generator".to_owned(),
                    "empty-evidence".to_owned(),
                )]),
            });
        }
        let ctx = GenerationContext {
            max_tokens,
            temperature: self.temperature_override.unwrap_or(self.llm.temperature),
            run_id: Some(id.to_string()),
        };
        // The sink only observes; failures to send (dropped receiver) never
        // fail generation.
        let mut forward = |delta: &str| {
            if let Some(sink) = &self.chunk_sink {
                let _ = sink.send(delta.to_owned());
            }
        };
        if self.llm.is_enabled() {
            let mut connection = self.llm.clone();
            if let Some(model) = &self.model_override {
                connection.model = model.clone();
            }
            let hook = AgentStreamLanguageModel::new(connection);
            let stream = hook.generate_stream(query, rendered, &ctx).await?;
            return stream
                .collect_with(hook.generator_id().as_str(), &mut forward)
                .await;
        }
        if !self.policy.allow_template_when_disabled {
            return Err(Error::Unavailable {
                operation: "LLM generation is disabled and template fallback is off".to_owned(),
            });
        }
        let stream = TemplateGenerator::new()
            .generate_stream(query, rendered, &ctx)
            .await?;
        stream.collect_with("template-v1", &mut forward).await
    }
}

/// Serializes one bounded page of run records (Phase 12: design §38 —
/// pages echo the applied limit/offset so capping is explicit).
pub(crate) fn run_collection(
    records: Vec<RunRecord>,
    page: ontology_core::page::Pagination,
) -> Result<CommandResult> {
    let items = records
        .into_iter()
        .map(|record| serde_json::to_value(&record).map_err(Error::serialization))
        .collect::<Result<Vec<_>>>()?;
    let (items, applied) = ontology_core::page::page_items(items, page);
    let count = items.len();
    Ok(CommandResult::Collection(CollectionResult {
        items,
        count,
        limit: applied.limit,
        offset: applied.offset,
    }))
}
