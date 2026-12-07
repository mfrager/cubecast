//! Typed pipelines with fan-out/fan-in, checkpoints, and artifact caching
//! (Phase 10: design §28).
//!
//! A [`PipelineDefinition`] is an ordered list of [`PipelineStep`]s with
//! declared typed I/O: every step names the artifact keys it reads and the
//! keys (with kinds) it writes. Dependencies order execution; independent
//! steps fan out, and steps that read several keys fan in. The executor
//! (see `ontology-application`) checkpoints every step and caches outputs
//! in the run record, so resume reuses cached artifacts instead of
//! re-running completed steps.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::query::{QueryPlan, StageKind};
use crate::retrieval::RenderFormat;
use crate::run::ArtifactKind;

/// One declared step output: an artifact key with its payload type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepOutput {
    /// Artifact key written by the step.
    pub key: String,
    /// Payload type.
    pub kind: ArtifactKind,
}

/// Pipeline operations: the seven GraphRAG traits plus fusion and
/// verification as steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum StepOp {
    /// Runs one retrieval operator over the run's `query` artifact.
    Retrieve {
        /// Operator name (e.g. `"lexical"`, `"traversal"`).
        operator: String,
        /// Maximum evidence items this step may contribute.
        max_evidence: usize,
    },
    /// Sorts evidence by score; preserves raw signals.
    Rank,
    /// Runs the profile-gated deterministic reasoner chain.
    Reason {
        /// Maximum derived facts to produce.
        max_derivations: usize,
    },
    /// Dedups and organizes evidence by identity.
    Organize,
    /// Merges several evidence artifacts (fan-in).
    Fuse,
    /// Renders evidence into one context.
    Render {
        /// Output shape.
        format: RenderFormat,
        /// Token budget for the rendered context.
        max_tokens: u32,
    },
    /// Streams one answer from the rendered context.
    Generate {
        /// Token budget for the answer.
        max_tokens: u32,
    },
    /// Verifies the draft before it may be committed.
    Verify,
}

impl StepOp {
    /// Artifact key every step may read without a producer: the seeded
    /// [`QueryRequest`](crate::evidence::QueryRequest).
    pub const QUERY_KEY: &'static str = "query";

    /// Required input artifact kinds, positional with
    /// [`PipelineStep::inputs`]. `Retrieve` reads the seeded query and
    /// declares no inputs.
    #[must_use]
    pub fn input_kinds(&self) -> Vec<ArtifactKind> {
        match self {
            Self::Retrieve { .. } => Vec::new(),
            Self::Rank | Self::Organize | Self::Fuse => vec![ArtifactKind::Evidence],
            Self::Reason { .. } => vec![ArtifactKind::Evidence],
            Self::Render { .. } => vec![ArtifactKind::Evidence],
            Self::Generate { .. } => vec![ArtifactKind::Rendered],
            Self::Verify => vec![ArtifactKind::Draft, ArtifactKind::Evidence],
        }
    }

    /// Produced artifact kinds, positional with
    /// [`PipelineStep::outputs`].
    #[must_use]
    pub fn output_kinds(&self) -> Vec<ArtifactKind> {
        match self {
            Self::Retrieve { .. } | Self::Rank | Self::Organize | Self::Fuse => {
                vec![ArtifactKind::Evidence]
            }
            Self::Reason { .. } => vec![ArtifactKind::Reasoning],
            Self::Render { .. } => vec![ArtifactKind::Rendered],
            Self::Generate { .. } => vec![ArtifactKind::Draft],
            Self::Verify => vec![ArtifactKind::Answer],
        }
    }

    /// Whether the step reads a variable number of same-kind inputs
    /// (fan-in: one key per branch).
    #[must_use]
    pub const fn is_variadic(&self) -> bool {
        matches!(self, Self::Fuse)
    }

    /// Stable operation name for checkpoints and run records.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Retrieve { .. } => "retrieve",
            Self::Rank => "rank",
            Self::Reason { .. } => "reason",
            Self::Organize => "organize",
            Self::Fuse => "fuse",
            Self::Render { .. } => "render",
            Self::Generate { .. } => "generate",
            Self::Verify => "verify",
        }
    }
}

/// One pipeline step with declared typed I/O and dependencies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineStep {
    /// Stable step identifier.
    pub id: String,
    /// Operation to execute.
    pub op: StepOp,
    /// Artifact keys read (positional with [`StepOp::input_kinds`]).
    /// `Retrieve` steps declare none and read the seeded `query` artifact.
    /// `Fuse` steps list one evidence key per branch (fan-in).
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Artifacts written (positional with [`StepOp::output_kinds`]).
    pub outputs: Vec<StepOutput>,
    /// Step IDs that must complete first; empty means the step runs as soon
    /// as its inputs are cached (fan-out).
    #[serde(default)]
    pub depends_on: Vec<String>,
}

impl PipelineStep {
    /// Creates a step; callers add inputs/outputs/dependencies.
    pub fn new(id: impl Into<String>, op: StepOp) -> Self {
        Self {
            id: id.into(),
            op,
            inputs: Vec::new(),
            outputs: Vec::new(),
            depends_on: Vec::new(),
        }
    }
}

/// An ordered, validated pipeline: a query run DAG or a generic
/// transformation (§28).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineDefinition {
    /// Stable definition identifier.
    pub id: String,
    /// Human-readable name.
    #[serde(default)]
    pub name: String,
    /// Steps in execution order (dependencies first).
    pub steps: Vec<PipelineStep>,
    /// When the definition was built.
    pub created_at: DateTime<Utc>,
}

impl PipelineDefinition {
    /// Creates a definition; callers push steps in execution order.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            steps: Vec::new(),
            created_at: Utc::now(),
        }
    }

    /// Builds the query run DAG for a plan: one retrieve step per stage
    /// (fan-out), one fuse assembly (fan-in), an optional reason step, then
    /// render → generate → verify.
    #[must_use]
    pub fn for_query_plan(plan: &QueryPlan, format: RenderFormat, max_tokens: u32) -> Self {
        let mut definition = Self::new(format!("{}:pipeline", plan.id), "query-run");
        let mut stage_keys = Vec::new();
        for stage in &plan.stages {
            let key = format!("evidence-{}", stage.id);
            let operator = stage
                .operator
                .clone()
                .unwrap_or_else(|| "lexical".to_owned());
            let mut step = PipelineStep::new(
                format!("retrieve-{}", stage.id),
                StepOp::Retrieve {
                    operator,
                    max_evidence: stage.max_evidence,
                },
            );
            step.outputs.push(StepOutput {
                key: key.clone(),
                kind: ArtifactKind::Evidence,
            });
            for dependency in &stage.depends_on {
                step.depends_on.push(format!("retrieve-{dependency}"));
            }
            stage_keys.push((stage.id.clone(), key));
            definition.steps.push(step);
        }
        let branch_keys: Vec<String> = stage_keys.iter().map(|(_, key)| key.clone()).collect();
        let mut fuse = PipelineStep::new("assemble", StepOp::Fuse);
        fuse.inputs = branch_keys;
        fuse.outputs.push(StepOutput {
            key: "evidence".to_owned(),
            kind: ArtifactKind::Evidence,
        });
        for (stage_id, _) in &stage_keys {
            fuse.depends_on.push(format!("retrieve-{stage_id}"));
        }
        definition.steps.push(fuse);
        let mut render_input = "evidence".to_owned();
        if plan
            .stages
            .iter()
            .any(|stage| matches!(stage.kind, StageKind::Reason | StageKind::Compare))
        {
            let mut reason = PipelineStep::new(
                "reason",
                StepOp::Reason {
                    max_derivations: 20,
                },
            );
            reason.inputs = vec!["evidence".to_owned()];
            reason.outputs.push(StepOutput {
                key: "reasoning".to_owned(),
                kind: ArtifactKind::Reasoning,
            });
            reason.depends_on = vec!["assemble".to_owned()];
            definition.steps.push(reason);
            // Render reads the enriched evidence out of the reasoning output.
            let mut render = PipelineStep::new("render", StepOp::Render { format, max_tokens });
            render.inputs = vec!["reasoning".to_owned()];
            render.outputs.push(StepOutput {
                key: "rendered".to_owned(),
                kind: ArtifactKind::Rendered,
            });
            render.depends_on = vec!["reason".to_owned()];
            definition.steps.push(render);
            render_input = "reasoning".to_owned();
        } else {
            let mut render = PipelineStep::new("render", StepOp::Render { format, max_tokens });
            render.inputs = vec!["evidence".to_owned()];
            render.outputs.push(StepOutput {
                key: "rendered".to_owned(),
                kind: ArtifactKind::Rendered,
            });
            render.depends_on = vec!["assemble".to_owned()];
            definition.steps.push(render);
        }
        let mut generate = PipelineStep::new("generate", StepOp::Generate { max_tokens });
        generate.inputs = vec!["rendered".to_owned()];
        generate.outputs.push(StepOutput {
            key: "draft".to_owned(),
            kind: ArtifactKind::Draft,
        });
        generate.depends_on = vec!["render".to_owned()];
        definition.steps.push(generate);
        let mut verify = PipelineStep::new("verify", StepOp::Verify);
        verify.inputs = vec!["draft".to_owned(), render_input];
        verify.outputs.push(StepOutput {
            key: "answer".to_owned(),
            kind: ArtifactKind::Answer,
        });
        verify.depends_on = vec!["generate".to_owned()];
        definition.steps.push(verify);
        definition
    }

    /// Validates identity, dependency order, and typed I/O: every input key
    /// is the seeded `query` or an earlier step's output of a compatible
    /// kind, and every step declares exactly the I/O its operation needs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for empty or duplicate step IDs or
    /// output keys, unknown or later dependencies (cycles), I/O arity
    /// mismatches, or kind-incompatible wiring.
    pub fn validate(&self) -> Result<()> {
        if self.steps.is_empty() {
            return Err(Error::validation("pipeline must contain at least one step"));
        }
        let mut step_ids = std::collections::BTreeSet::new();
        let mut produced: BTreeMap<String, ArtifactKind> = BTreeMap::new();
        for step in &self.steps {
            if step.id.trim().is_empty() {
                return Err(Error::validation("pipeline step id must not be empty"));
            }
            if !step_ids.insert(step.id.clone()) {
                return Err(Error::validation(format!(
                    "duplicate pipeline step id {:?}",
                    step.id
                )));
            }
            for dependency in &step.depends_on {
                if !step_ids.contains(dependency) {
                    return Err(Error::validation(format!(
                        "step {:?} depends on unknown or later step {:?}",
                        step.id, dependency
                    )));
                }
            }
            let expected_inputs = step.op.input_kinds();
            if step.op.is_variadic() {
                if step.inputs.is_empty() {
                    return Err(Error::validation(format!(
                        "step {:?} ({}) needs at least one input",
                        step.id,
                        step.op.name(),
                    )));
                }
            } else if step.inputs.len() != expected_inputs.len() {
                return Err(Error::validation(format!(
                    "step {:?} ({}) needs {} input(s), got {}",
                    step.id,
                    step.op.name(),
                    expected_inputs.len(),
                    step.inputs.len()
                )));
            }
            let expected_outputs = step.op.output_kinds();
            if step.outputs.len() != expected_outputs.len() {
                return Err(Error::validation(format!(
                    "step {:?} ({}) produces {} output(s), got {}",
                    step.id,
                    step.op.name(),
                    expected_outputs.len(),
                    step.outputs.len()
                )));
            }
            // Variadic steps repeat their single declared input kind once
            // per branch key.
            let kinds: Vec<ArtifactKind> = if step.op.is_variadic() {
                let only = expected_inputs
                    .first()
                    .copied()
                    .unwrap_or(ArtifactKind::Report);
                vec![only; step.inputs.len()]
            } else {
                expected_inputs.clone()
            };
            for (key, expected) in step.inputs.iter().zip(kinds.iter()) {
                let actual = if key == StepOp::QUERY_KEY {
                    Some(crate::run::ArtifactKind::Query)
                } else {
                    produced.get(key).copied()
                };
                match actual {
                    None => {
                        return Err(Error::validation(format!(
                            "step {:?} reads unproduced artifact {key:?}",
                            step.id
                        )));
                    }
                    Some(kind) if !Self::compatible(kind, *expected) => {
                        return Err(Error::validation(format!(
                            "step {:?} reads {key:?} as {kind:?}, expected {expected:?}",
                            step.id
                        )));
                    }
                    Some(_) => {}
                }
            }
            for (output, expected) in step.outputs.iter().zip(expected_outputs.iter()) {
                if output.key.trim().is_empty() {
                    return Err(Error::validation(format!(
                        "step {:?} has an empty output key",
                        step.id
                    )));
                }
                if output.kind != *expected {
                    return Err(Error::validation(format!(
                        "step {:?} declares output {:?} as {:?}, expected {expected:?}",
                        step.id, output.key, output.kind
                    )));
                }
                if output.key == StepOp::QUERY_KEY {
                    return Err(Error::validation(format!(
                        "step {:?} must not overwrite the seeded query artifact",
                        step.id
                    )));
                }
                // In-place updates (rank/organize over the same key) reuse the
                // cached key; every other key must be fresh.
                let in_place = step.inputs.contains(&output.key);
                if !in_place && produced.insert(output.key.clone(), output.kind).is_some() {
                    return Err(Error::validation(format!(
                        "duplicate pipeline output key {:?}",
                        output.key
                    )));
                }
            }
        }
        Ok(())
    }

    /// Input-kind compatibility: render also accepts reasoning output and
    /// extracts its enriched evidence.
    fn compatible(actual: ArtifactKind, expected: ArtifactKind) -> bool {
        actual == expected
            || matches!(
                (actual, expected),
                (ArtifactKind::Reasoning, ArtifactKind::Evidence)
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{Decision, DecisionContext};
    use crate::evidence::QueryRequest;

    fn test_plan() -> QueryPlan {
        let query = QueryRequest::new("q1", "Which organizations manufacture products?");
        let mut ctx = DecisionContext::default();
        ctx.question.entity_count = 1;
        ctx.question.predicate_specificity = 0.8;
        let decision = Decision {
            strategy: crate::decision::RetrievalDecision::LexicalSearch,
            confidence: 0.9,
            expected_cost: 2.0,
            fallback: None,
        };
        crate::query::plan_query(&query, &decision, &ctx).expect("plan builds")
    }

    #[test]
    fn query_pipeline_validates() {
        let plan = test_plan();
        let definition = PipelineDefinition::for_query_plan(&plan, RenderFormat::Rdf, 4_000);
        definition.validate().expect("valid pipeline");
        let kinds: Vec<&str> = definition.steps.iter().map(|step| step.op.name()).collect();
        assert_eq!(
            kinds,
            vec!["retrieve", "fuse", "render", "generate", "verify"]
        );
    }

    #[test]
    fn reason_plans_route_through_reasoning() {
        let query = QueryRequest::new("q1", "Manufacturers over time?");
        let mut ctx = DecisionContext::default();
        ctx.question.has_temporal_constraint = true;
        let decision = Decision {
            strategy: crate::decision::RetrievalDecision::TemporalQuery,
            confidence: 0.8,
            expected_cost: 4.0,
            fallback: None,
        };
        let plan = crate::query::plan_query(&query, &decision, &ctx).expect("plan builds");
        let definition = PipelineDefinition::for_query_plan(&plan, RenderFormat::Rdf, 4_000);
        definition.validate().expect("valid pipeline");
        assert!(definition
            .steps
            .iter()
            .any(|step| matches!(step.op, StepOp::Reason { .. })));
    }

    #[test]
    fn validation_rejects_unknown_inputs() {
        let mut definition = PipelineDefinition::new("p1", "bad");
        let mut step = PipelineStep::new("only", StepOp::Rank);
        step.inputs = vec!["ghost".to_owned()];
        step.outputs.push(StepOutput {
            key: "ghost".to_owned(),
            kind: ArtifactKind::Evidence,
        });
        definition.steps.push(step);
        assert!(definition.validate().is_err());
    }
}
