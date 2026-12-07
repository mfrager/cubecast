//! Query plans, answer verification, and abstention (Phase 10: design §§21-22, 26).
//!
//! A question becomes a [`QueryPlan`]: an ordered DAG of retrieval stages
//! chosen from the routed [`RetrievalDecision`](crate::decision::RetrievalDecision)
//! — never from text alone. The run pipeline (see [`crate::pipeline`] and
//! [`crate::run`]) executes the stages, assembles the evidence, renders one
//! context, streams one answer, and [`verify`]s it before anything is
//! committed: partial text is never an answer until every citation resolves
//! to a stable evidence ID. When the evidence cannot support an answer the
//! pipeline abstains with an [`AbstentionReason`] instead of guessing.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::decision::{DecisionContext, RetrievalDecision};
use crate::error::{Error, Result};
use crate::evidence::{Citation, EvidenceSet, QueryRequest, TokenUsage};

/// One retrieval stage of a query plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryStage {
    /// Stable stage identifier (`stage-1`, `stage-2`, ...).
    pub id: String,
    /// What this stage does.
    pub kind: StageKind,
    /// Operator name for lookup/traverse/global stages (e.g. `"hybrid"`,
    /// `"traversal"`). Question-text lookups run the `hybrid` operator
    /// (vector plus traversal, both deterministic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    /// Stage IDs that must complete first (fan-in); empty means the stage
    /// runs from the question alone (fan-out).
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Maximum evidence items this stage may contribute.
    #[serde(default = "default_stage_evidence")]
    pub max_evidence: usize,
}

fn default_stage_evidence() -> usize {
    20
}

impl QueryStage {
    /// Creates a stage with default evidence budget.
    pub fn new(id: impl Into<String>, kind: StageKind) -> Self {
        Self {
            id: id.into(),
            kind,
            operator: None,
            depends_on: Vec::new(),
            max_evidence: default_stage_evidence(),
        }
    }

    /// Sets the operator name.
    #[must_use]
    pub fn with_operator(mut self, operator: impl Into<String>) -> Self {
        self.operator = Some(operator.into());
        self
    }

    /// Sets the stage dependencies.
    #[must_use]
    pub fn with_dependencies(mut self, depends_on: Vec<String>) -> Self {
        self.depends_on = depends_on;
        self
    }
}

/// Retrieval stage kinds. Assembly, rendering, generation, and verification
/// are the fixed run-pipeline tail, not plan stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StageKind {
    /// Single-operator lookup (lexical, vector, SPARQL, ...).
    Lookup,
    /// Multi-hop walk from lookup seeds.
    Traverse,
    /// Region aggregation (community, tree).
    Global,
    /// Cross-entity comparison over two lookup branches.
    Compare,
    /// Deterministic reasoning over assembled evidence.
    Reason,
}

/// An ordered DAG of retrieval stages for one question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryPlan {
    /// Stable plan identifier.
    pub id: String,
    /// Question this plan answers.
    pub query_id: String,
    /// Routed strategy the plan was built from.
    pub strategy: RetrievalDecision,
    /// Retrieval stages in execution order (dependencies first).
    pub stages: Vec<QueryStage>,
    /// Maximum stages the budget allows; recorded for audit.
    #[serde(default = "default_max_stages")]
    pub max_stages: usize,
    /// When the plan was built.
    pub created_at: DateTime<Utc>,
}

fn default_max_stages() -> usize {
    8
}

impl QueryPlan {
    /// Validates stage identity, dependency order, and budget shape.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for duplicate or empty stage IDs,
    /// dependencies on unknown or later stages (cycles), empty plans, or
    /// plans larger than `max_stages`.
    pub fn validate(&self) -> Result<()> {
        if self.stages.is_empty() {
            return Err(Error::validation(
                "query plan must contain at least one stage",
            ));
        }
        if self.stages.len() > self.max_stages {
            return Err(Error::validation(format!(
                "query plan has {} stages but the budget allows {}",
                self.stages.len(),
                self.max_stages
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for stage in &self.stages {
            if stage.id.trim().is_empty() {
                return Err(Error::validation("query stage id must not be empty"));
            }
            if !seen.insert(stage.id.clone()) {
                return Err(Error::validation(format!(
                    "duplicate query stage id {:?}",
                    stage.id
                )));
            }
            for dependency in &stage.depends_on {
                if !seen.contains(dependency) {
                    return Err(Error::validation(format!(
                        "stage {:?} depends on unknown or later stage {:?}",
                        stage.id, dependency
                    )));
                }
            }
            if stage.max_evidence == 0 {
                return Err(Error::validation(format!(
                    "stage {:?} must allow at least one evidence item",
                    stage.id
                )));
            }
        }
        Ok(())
    }

    /// Stage IDs with no dependencies (fan-out roots).
    #[must_use]
    pub fn roots(&self) -> Vec<&QueryStage> {
        self.stages
            .iter()
            .filter(|stage| stage.depends_on.is_empty())
            .collect()
    }
}

/// Builds a validated [`QueryPlan`] from the routed strategy.
///
/// Budgets come from the decision context; strategies without a direct
/// operator compose from `lexical` lookups plus deterministic stages.
/// Abstain strategies yield an empty plan: the caller abstains instead of
/// retrieving.
///
/// # Errors
///
/// Propagates [`QueryPlan::validate`] failures (only possible for
/// Sequential `stage-N` identifiers for one plan.
#[derive(Debug, Default)]
struct StageIds {
    counter: usize,
}

impl StageIds {
    fn next(&mut self) -> String {
        self.counter += 1;
        format!("stage-{}", self.counter)
    }

    fn lookup(&mut self, operator: &str, max_evidence: usize) -> QueryStage {
        QueryStage {
            id: self.next(),
            kind: StageKind::Lookup,
            operator: Some(operator.to_owned()),
            depends_on: Vec::new(),
            max_evidence,
        }
    }
}

/// caller-supplied stage overrides, which this constructor does not take).
pub fn plan_query(
    query: &QueryRequest,
    decision: &crate::decision::Decision,
    ctx: &DecisionContext,
) -> Result<QueryPlan> {
    let mut stages = Vec::new();
    let mut counter = StageIds::default();
    let per_stage = ctx.budget.max_evidence.max(1);
    match decision.strategy {
        RetrievalDecision::Abstain => {}
        RetrievalDecision::Decompose => {
            // Fan-out: one lookup per sub-query branch, merged by assembly.
            for operator in ["hybrid", "traversal"] {
                stages.push(counter.lookup(operator, per_stage));
            }
        }
        RetrievalDecision::Hybrid => {
            let first = counter.lookup("hybrid", per_stage);
            let second = counter.lookup("vector", per_stage);
            let dependencies = vec![first.id.clone(), second.id.clone()];
            stages.push(first);
            stages.push(second);
            stages.push(
                QueryStage::new(counter.next(), StageKind::Traverse)
                    .with_operator("traversal")
                    .with_dependencies(dependencies),
            );
        }
        RetrievalDecision::ConstrainedTraversal
        | RetrievalDecision::ShortestPath
        | RetrievalDecision::Ppr
        | RetrievalDecision::Pcst => {
            let seed = counter.lookup("hybrid", per_stage);
            let dependencies = vec![seed.id.clone()];
            stages.push(seed);
            stages.push(
                QueryStage::new(counter.next(), StageKind::Traverse)
                    .with_operator(decision.strategy.as_str())
                    .with_dependencies(dependencies),
            );
        }
        RetrievalDecision::CommunitySearch | RetrievalDecision::HierarchicalSearch => {
            stages.push(QueryStage {
                id: counter.next(),
                kind: StageKind::Global,
                operator: Some(decision.strategy.as_str().to_owned()),
                depends_on: Vec::new(),
                max_evidence: per_stage,
            });
        }
        RetrievalDecision::TemporalQuery
        | RetrievalDecision::ProvenanceQuery
        | RetrievalDecision::TypeExpansion => {
            let seed = counter.lookup("hybrid", per_stage);
            let dependencies = vec![seed.id.clone()];
            stages.push(seed);
            stages.push(
                QueryStage::new(counter.next(), StageKind::Reason).with_dependencies(dependencies),
            );
        }
        RetrievalDecision::ExactLookup
        | RetrievalDecision::LexicalSearch
        | RetrievalDecision::SemanticSearch
        | RetrievalDecision::DirectTripleLookup => {
            let operator = decision
                .strategy
                .operator_kind()
                .map(|kind| kind.as_str())
                .unwrap_or("hybrid");
            stages.push(counter.lookup(operator, per_stage));
        }
    }
    // Comparison questions compare two lookup branches before reasoning.
    if decision.strategy != RetrievalDecision::Abstain && ctx.question.has_comparison {
        let left = counter.lookup("hybrid", per_stage);
        let right = counter.lookup("hybrid", per_stage);
        let dependencies = vec![left.id.clone(), right.id.clone()];
        stages.push(left);
        stages.push(right);
        stages.push(
            QueryStage::new(counter.next(), StageKind::Compare).with_dependencies(dependencies),
        );
    }
    let plan = QueryPlan {
        id: format!("urn:onto:query-plan:{}", query.id),
        query_id: query.id.clone(),
        strategy: decision.strategy,
        stages,
        max_stages: default_max_stages(),
        created_at: Utc::now(),
    };
    if plan.stages.is_empty() {
        return Err(Error::validation(
            "the routed strategy abstains: no retrieval stages planned",
        ));
    }
    plan.validate()?;
    Ok(plan)
}

/// Why the pipeline refused to answer instead of guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AbstentionReason {
    /// The question is ambiguous under the resolved scope.
    Ambiguous,
    /// Too little evidence survived budgets and verification.
    InsufficientEvidence,
    /// Cited evidence contradicts itself.
    Contradictory,
    /// The question is scoped outside available knowledge.
    OutOfScope,
    /// The plan needs more stages or evidence than the budget allows.
    BudgetExceeded,
}

impl AbstentionReason {
    /// Stable reason name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ambiguous => "ambiguous",
            Self::InsufficientEvidence => "insufficientEvidence",
            Self::Contradictory => "contradictory",
            Self::OutOfScope => "outOfScope",
            Self::BudgetExceeded => "budgetExceeded",
        }
    }
}

/// A refusal with a reason; the answer text stays empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Abstention {
    /// Why the pipeline refused.
    pub reason: AbstentionReason,
    /// Human-readable explanation (never a guessed answer).
    pub message: String,
    /// Evidence IDs consulted before refusing, when any.
    #[serde(default)]
    pub evidence_ids: Vec<String>,
}

/// Verification verdict for generated text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerificationVerdict {
    /// Every citation resolved and no contradiction was cited.
    Verified,
    /// Verification failed; the answer must not be committed.
    Failed {
        /// Machine-readable causes.
        reasons: Vec<String>,
    },
}

/// Citation and coverage report for one generated answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerificationReport {
    /// Whether verification ran (always true for pipeline answers).
    #[serde(default = "default_true")]
    pub checked: bool,
    /// Citations the draft carried.
    #[serde(default)]
    pub citation_count: usize,
    /// Cited IDs missing from the evidence set.
    #[serde(default)]
    pub unresolved_citations: Vec<String>,
    /// Fraction of evidence items cited (`0.0..=1.0`).
    #[serde(default)]
    pub evidence_coverage: f32,
    /// The verdict.
    #[serde(default)]
    pub verdict: VerificationVerdict,
}

fn default_true() -> bool {
    true
}

impl Default for VerificationVerdict {
    fn default() -> Self {
        Self::Failed {
            reasons: vec!["verification did not run".to_owned()],
        }
    }
}

/// Answer policy: what may be committed as an answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnswerPolicy {
    /// Answers without citations are refused.
    #[serde(default = "default_true")]
    pub require_citations: bool,
    /// Minimum evidence items behind a committed answer.
    #[serde(default = "default_min_evidence")]
    pub min_evidence: usize,
    /// Disabled LLM falls back to the deterministic template generator.
    #[serde(default = "default_true")]
    pub allow_template_when_disabled: bool,
    /// Refuse with a reason instead of guessing; when false, unanswerable
    /// questions are errors rather than abstentions.
    #[serde(default = "default_true")]
    pub allow_abstention: bool,
}

fn default_min_evidence() -> usize {
    1
}

impl Default for AnswerPolicy {
    fn default() -> Self {
        Self {
            require_citations: true,
            min_evidence: default_min_evidence(),
            allow_template_when_disabled: true,
            allow_abstention: true,
        }
    }
}

/// A verified answer: committed text, or an abstention with empty text.
///
/// Partial generation text is never committed: [`verify`] runs before
/// construction, and every constructor that refuses leaves `answer` empty
/// with `abstention` set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerifiedAnswer {
    /// Run that produced this answer.
    #[serde(default)]
    pub run_id: String,
    /// Question answered.
    #[serde(default)]
    pub query_id: String,
    /// Committed answer text; empty when abstained.
    #[serde(default)]
    pub answer: String,
    /// Citations into the evidence set; empty when abstained.
    #[serde(default)]
    pub citations: Vec<Citation>,
    /// Evidence IDs consulted, in render order.
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    /// Token usage recorded on the run.
    #[serde(default)]
    pub usage: TokenUsage,
    /// Set exactly when the pipeline refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abstention: Option<Abstention>,
    /// Citation and coverage report.
    #[serde(default)]
    pub verification: VerificationReport,
    /// Whether rendering truncated the context to fit the token budget.
    #[serde(default)]
    pub truncated: bool,
}

impl VerifiedAnswer {
    /// Builds a refusal: empty text, no citations, verdict failed.
    #[must_use]
    pub fn abstained(
        run_id: impl Into<String>,
        query_id: impl Into<String>,
        reason: AbstentionReason,
        message: impl Into<String>,
        evidence_ids: Vec<String>,
    ) -> Self {
        let reasons = vec![reason.as_str().to_owned()];
        Self {
            run_id: run_id.into(),
            query_id: query_id.into(),
            answer: String::new(),
            citations: Vec::new(),
            evidence_ids,
            usage: TokenUsage::default(),
            abstention: Some(Abstention {
                reason,
                message: message.into(),
                evidence_ids: Vec::new(),
            }),
            verification: VerificationReport {
                checked: true,
                citation_count: 0,
                unresolved_citations: Vec::new(),
                evidence_coverage: 0.0,
                verdict: VerificationVerdict::Failed { reasons },
            },
            truncated: false,
        }
    }

    /// Whether the pipeline refused.
    #[must_use]
    pub fn is_abstention(&self) -> bool {
        self.abstention.is_some()
    }
}

/// One step of a run, as surfaced by `query explain` (Phase 12: design §37).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplainedStage {
    /// Step identifier within the definition.
    pub step_id: String,
    /// Step progress.
    pub status: String,
    /// Wall-clock step time in milliseconds, when the step ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    /// Human-readable note (operator used, counts, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Structured `query explain` output (Phase 12: design §37).
///
/// Surfaces everything an operator needs without re-running the query:
/// the resolved scope the run executed against, the plan DAG (as executed
/// definition steps), per-stage timing, evidence IDs, the verification
/// report, and the abstention reason when the run refused. Built purely
/// from the stored [`RunRecord`](crate::run::RunRecord), so explaining a
/// run never touches the store, an index, or a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryExplanation {
    /// Run explained.
    pub run_id: String,
    /// Whether the run may still progress.
    pub status: String,
    /// Effective scoped graphs the run executed against.
    #[serde(default)]
    pub scope: Vec<String>,
    /// Component versions pinned for this run (strategy, definition, ...).
    #[serde(default)]
    pub versions: std::collections::BTreeMap<String, String>,
    /// Executed definition steps in order.
    #[serde(default)]
    pub stages: Vec<ExplainedStage>,
    /// Total token usage recorded on the run.
    #[serde(default)]
    pub usage: TokenUsage,
    /// Wall-clock run latency in milliseconds, when terminated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    /// Estimated router cost, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// Evidence IDs consulted, in render order.
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    /// Citation and coverage report, when the run verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationReport>,
    /// Abstention reason, exactly when the run refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abstention: Option<Abstention>,
    /// Committed answer text; empty when abstained.
    #[serde(default)]
    pub answer: String,
}

/// Verifies generated text before it may be committed as an answer.
///
/// Every citation must resolve to an evidence ID; the draft must not cite
/// both sides of a recorded contradiction; and the evidence must meet the
/// policy minimum. Failures become abstentions with empty text — the draft
/// is never returned unverified.
///
/// The arity mirrors the verification inputs so call sites stay explicit.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn verify(
    run_id: &str,
    query: &QueryRequest,
    answer: &str,
    citations: Vec<Citation>,
    evidence_ids: Vec<String>,
    usage: TokenUsage,
    evidence: &EvidenceSet,
    policy: &AnswerPolicy,
    truncated: bool,
) -> VerifiedAnswer {
    let known: std::collections::BTreeSet<&str> =
        evidence.items.iter().map(|item| item.id.as_str()).collect();
    let unresolved: Vec<String> = citations
        .iter()
        .map(|citation| citation.evidence_id.as_str())
        .filter(|id| !known.contains(id))
        .map(str::to_owned)
        .collect();
    if !unresolved.is_empty() {
        return VerifiedAnswer::abstained(
            run_id,
            query.id.as_str(),
            AbstentionReason::InsufficientEvidence,
            format!(
                "refusing: {} citation(s) do not resolve to evidence: {}",
                unresolved.len(),
                unresolved.join(", ")
            ),
            evidence_ids,
        );
    }
    if policy.require_citations && citations.is_empty() {
        return VerifiedAnswer::abstained(
            run_id,
            query.id.as_str(),
            AbstentionReason::InsufficientEvidence,
            "refusing: the answer carries no citations".to_owned(),
            evidence_ids,
        );
    }
    if evidence.items.len() < policy.min_evidence {
        return VerifiedAnswer::abstained(
            run_id,
            query.id.as_str(),
            AbstentionReason::InsufficientEvidence,
            format!(
                "refusing: {} evidence item(s) below the minimum of {}",
                evidence.items.len(),
                policy.min_evidence
            ),
            evidence_ids,
        );
    }
    let cited: std::collections::BTreeSet<&str> = citations
        .iter()
        .map(|citation| citation.evidence_id.as_str())
        .collect();
    let mut contradictions = Vec::new();
    for relation in &evidence.relations {
        if relation.relation == crate::evidence::RelationKind::Contradicts
            && cited.contains(relation.source.as_str())
            && cited.contains(relation.target.as_str())
        {
            contradictions.push(format!(
                "{} contradicts {}",
                relation.source, relation.target
            ));
        }
    }
    if !contradictions.is_empty() {
        return VerifiedAnswer::abstained(
            run_id,
            query.id.as_str(),
            AbstentionReason::Contradictory,
            format!(
                "refusing: cited evidence contradicts itself: {}",
                contradictions.join("; ")
            ),
            evidence_ids,
        );
    }
    // Last use of `cited`: the borrow ends here so `citations` may move below.
    let citation_count = cited.len();
    let coverage = if evidence.items.is_empty() {
        0.0
    } else {
        (citation_count as f32 / evidence.items.len() as f32).min(1.0)
    };
    VerifiedAnswer {
        run_id: run_id.to_owned(),
        query_id: query.id.clone(),
        answer: answer.to_owned(),
        citations,
        evidence_ids,
        usage,
        abstention: None,
        verification: VerificationReport {
            checked: true,
            citation_count,
            unresolved_citations: Vec::new(),
            evidence_coverage: coverage,
            verdict: VerificationVerdict::Verified,
        },
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{Decision, DecisionContext, QuestionFeatures, RetrievalDecision};
    use crate::evidence::{Evidence, EvidenceContent, RdfTriple};

    fn decision_for(strategy: RetrievalDecision) -> (Decision, DecisionContext) {
        let ctx = DecisionContext {
            question: QuestionFeatures {
                entity_count: 1,
                predicate_specificity: 0.8,
                hop_complexity: 0.0,
                ..QuestionFeatures::default()
            },
            ..DecisionContext::default()
        };
        let decision = Decision {
            strategy,
            confidence: 0.9,
            expected_cost: strategy.base_cost(),
            fallback: None,
        };
        (decision, ctx)
    }

    #[test]
    fn lookup_strategy_plans_single_stage() {
        let query = QueryRequest::new("q1", "Who makes widgets?");
        let (decision, ctx) = decision_for(RetrievalDecision::LexicalSearch);
        let plan = plan_query(&query, &decision, &ctx).expect("plan builds");
        assert_eq!(plan.stages.len(), 1);
        assert_eq!(plan.stages[0].kind, StageKind::Lookup);
        assert!(plan.roots().len() == 1);
    }

    #[test]
    fn abstain_strategy_plans_no_stages() {
        let query = QueryRequest::new("q1", "???");
        let (decision, ctx) = decision_for(RetrievalDecision::Abstain);
        assert!(plan_query(&query, &decision, &ctx).is_err());
    }

    #[test]
    fn hybrid_fans_out_then_joins() {
        let query = QueryRequest::new("q1", "Compare makers");
        let (decision, mut ctx) = decision_for(RetrievalDecision::Hybrid);
        ctx.question.has_comparison = true;
        let plan = plan_query(&query, &decision, &ctx).expect("plan builds");
        // Two lookup roots plus a join stage plus the comparison branch.
        assert!(plan.roots().len() >= 2);
        plan.validate().expect("valid DAG");
    }

    #[test]
    fn verify_rejects_unresolved_citations() {
        let query = QueryRequest::new("q1", "Who?");
        let evidence = EvidenceSet::default();
        let citations = vec![Citation::new("ghost").expect("id")];
        let answer = verify(
            "run-1",
            &query,
            "draft",
            citations,
            vec!["ghost".to_owned()],
            TokenUsage::default(),
            &evidence,
            &AnswerPolicy::default(),
            false,
        );
        assert!(answer.is_abstention());
        assert_eq!(
            answer.abstention.as_ref().expect("abstention").reason,
            AbstentionReason::InsufficientEvidence
        );
        assert!(answer.answer.is_empty());
        assert!(answer.citations.is_empty());
    }

    #[test]
    fn verify_rejects_cited_contradictions() {
        let query = QueryRequest::new("q1", "Who?");
        let item = |id: &str| {
            Evidence::new(
                id,
                EvidenceContent::Triple(RdfTriple {
                    subject: "urn:ex:s".to_owned(),
                    predicate: "urn:ex:p".to_owned(),
                    object: format!("urn:ex:{id}"),
                    graph: None,
                    statement: None,
                }),
            )
            .expect("id")
        };
        let evidence = EvidenceSet {
            items: vec![item("a"), item("b")],
            relations: vec![crate::evidence::EvidenceRelation {
                source: "a".to_owned(),
                target: "b".to_owned(),
                relation: crate::evidence::RelationKind::Contradicts,
            }],
            metadata: Default::default(),
        };
        let citations = vec![
            Citation::new("a").expect("id"),
            Citation::new("b").expect("id"),
        ];
        let answer = verify(
            "run-1",
            &query,
            "draft",
            citations,
            vec!["a".to_owned(), "b".to_owned()],
            TokenUsage::default(),
            &evidence,
            &AnswerPolicy::default(),
            false,
        );
        assert!(answer.is_abstention());
        assert_eq!(
            answer.abstention.as_ref().expect("abstention").reason,
            AbstentionReason::Contradictory
        );
    }

    #[test]
    fn verify_commits_resolved_citations() {
        let query = QueryRequest::new("q1", "Who?");
        let evidence = EvidenceSet {
            items: vec![
                Evidence::new("a", EvidenceContent::Text("Acme makes widgets".to_owned()))
                    .expect("id"),
            ],
            relations: Vec::new(),
            metadata: Default::default(),
        };
        let answer = verify(
            "run-1",
            &query,
            "Acme makes widgets [1].",
            vec![Citation::new("a").expect("id")],
            vec!["a".to_owned()],
            TokenUsage::default(),
            &evidence,
            &AnswerPolicy::default(),
            false,
        );
        assert!(!answer.is_abstention());
        assert_eq!(answer.verification.verdict, VerificationVerdict::Verified);
    }
}
