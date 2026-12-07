//! Decision layer (Phase 9: design §20).
//!
//! Finite strategy choices over question, graph, ontology, index, and budget
//! features — never text alone. The rule-based router runs first; the linear
//! router is the trees/logistic-regression adapter with hand-set default
//! weights (learning weights from external data is deferred). The
//! correctness gate [`select_valid`] guarantees invalid answers never win on
//! speed: validity filters before cost ranks. Decision plus outcome are
//! recorded as [`DecisionRecord`]s, creating training data for the next router
//! version (training itself is deferred).
//!
//! All routers are deterministic and require no model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::evidence::EvidenceSet;
use crate::operators::OperatorKind;

/// Finite retrieval strategy choices (§20.2), including [`Self::Abstain`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetrievalDecision {
    /// Identifier or IRI resolution.
    ExactLookup,
    /// BM25 / trigram over labels, notations, chunk text.
    LexicalSearch,
    /// Embedding nearest-neighbours over entities.
    SemanticSearch,
    /// One triple pattern against the RDF store.
    DirectTripleLookup,
    /// Instances of a class with taxonomy expansion.
    TypeExpansion,
    /// Typed multi-hop walk under constraints.
    ConstrainedTraversal,
    /// Relationship discovery between two endpoints.
    ShortestPath,
    /// Associative propagation from seeds.
    Ppr,
    /// Compact relevant subgraph selection.
    Pcst,
    /// Community retrieval for global questions.
    CommunitySearch,
    /// RAPTOR-style hierarchical search.
    HierarchicalSearch,
    /// Valid/observation-time filtering and supersession.
    TemporalQuery,
    /// Support tracing and source filtering.
    ProvenanceQuery,
    /// Weighted fusion across branches.
    Hybrid,
    /// Split into sub-queries and compose.
    Decompose,
    /// Refuse with a reason rather than guess.
    Abstain,
}

impl RetrievalDecision {
    /// Every decision variant.
    pub const ALL: [Self; 16] = [
        Self::ExactLookup,
        Self::LexicalSearch,
        Self::SemanticSearch,
        Self::DirectTripleLookup,
        Self::TypeExpansion,
        Self::ConstrainedTraversal,
        Self::ShortestPath,
        Self::Ppr,
        Self::Pcst,
        Self::CommunitySearch,
        Self::HierarchicalSearch,
        Self::TemporalQuery,
        Self::ProvenanceQuery,
        Self::Hybrid,
        Self::Decompose,
        Self::Abstain,
    ];

    /// Stable strategy name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExactLookup => "exactLookup",
            Self::LexicalSearch => "lexicalSearch",
            Self::SemanticSearch => "semanticSearch",
            Self::DirectTripleLookup => "directTripleLookup",
            Self::TypeExpansion => "typeExpansion",
            Self::ConstrainedTraversal => "constrainedTraversal",
            Self::ShortestPath => "shortestPath",
            Self::Ppr => "ppr",
            Self::Pcst => "pcst",
            Self::CommunitySearch => "communitySearch",
            Self::HierarchicalSearch => "hierarchicalSearch",
            Self::TemporalQuery => "temporalQuery",
            Self::ProvenanceQuery => "provenanceQuery",
            Self::Hybrid => "hybrid",
            Self::Decompose => "decompose",
            Self::Abstain => "abstain",
        }
    }

    /// Parses a strategy name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Base execution cost before context scaling (same unit as
    /// [`Decision::expected_cost`]).
    #[must_use]
    pub const fn base_cost(self) -> f32 {
        match self {
            Self::Abstain => 0.0,
            Self::ExactLookup => 1.0,
            Self::DirectTripleLookup => 1.5,
            Self::LexicalSearch => 2.0,
            Self::SemanticSearch => 3.0,
            Self::ProvenanceQuery => 3.0,
            Self::TypeExpansion => 4.0,
            Self::TemporalQuery => 4.0,
            Self::CommunitySearch => 5.0,
            Self::HierarchicalSearch => 5.0,
            Self::ConstrainedTraversal => 6.0,
            Self::ShortestPath => 7.0,
            Self::Ppr => 8.0,
            Self::Pcst => 9.0,
            Self::Hybrid => 10.0,
            Self::Decompose => 12.0,
        }
    }

    /// Best-effort bridge to the Phase 7 operator catalogue: strategies
    /// without a direct operator (identifier resolution, built-in lexical,
    /// taxonomy expansion, temporal/provenance filters, abstention) map to
    /// `None` and are composed by the caller.
    #[must_use]
    pub const fn operator_kind(self) -> Option<OperatorKind> {
        match self {
            Self::SemanticSearch => Some(OperatorKind::Vector),
            Self::DirectTripleLookup => Some(OperatorKind::Sparql),
            Self::ConstrainedTraversal | Self::ShortestPath => Some(OperatorKind::Traversal),
            Self::Ppr => Some(OperatorKind::Ppr),
            Self::Pcst => Some(OperatorKind::Pcst),
            Self::CommunitySearch => Some(OperatorKind::Community),
            Self::HierarchicalSearch => Some(OperatorKind::Tree),
            Self::Hybrid => Some(OperatorKind::Hybrid),
            Self::ExactLookup
            | Self::LexicalSearch
            | Self::TypeExpansion
            | Self::TemporalQuery
            | Self::ProvenanceQuery
            | Self::Decompose
            | Self::Abstain => None,
        }
    }
}

/// Expected answer shape (drives global vs lookup routing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnswerType {
    /// True/false.
    Boolean,
    /// One entity.
    Entity,
    /// A set of entities.
    EntitySet,
    /// An integer count.
    Count,
    /// SPARQL bindings.
    Bindings,
    /// A subgraph.
    Graph,
    /// Paths with direction and predicates.
    Paths,
    /// A temporal reading.
    Temporal,
    /// A support listing.
    Provenance,
    /// A per-claim explanation.
    Explanation,
    /// Explicit refusal.
    Abstention,
    /// Not yet classified.
    #[default]
    Unknown,
}

/// Question features: entities, specificity, shape, complexity (§20.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionFeatures {
    /// Distinct entity mentions.
    #[serde(default)]
    pub entity_count: u16,
    /// Predicate specificity in `0.0..=1.0`.
    #[serde(default)]
    pub predicate_specificity: f32,
    /// Expected answer shape.
    #[serde(default)]
    pub expected_answer_type: AnswerType,
    /// Estimated hops (`0` = lookup).
    #[serde(default)]
    pub hop_complexity: f32,
    /// Names a class rather than an instance.
    #[serde(default)]
    pub is_class_lookup: bool,
    /// Comparison across entities.
    #[serde(default)]
    pub has_comparison: bool,
    /// Aggregation over a region.
    #[serde(default)]
    pub has_aggregation: bool,
    /// Valid/observation-time constraint.
    #[serde(default)]
    pub has_temporal_constraint: bool,
    /// Provenance/support listing requested.
    #[serde(default)]
    pub wants_provenance: bool,
    /// Per-claim explanation required.
    #[serde(default)]
    pub requires_explanation: bool,
    /// Ambiguity in `0.0..=1.0`.
    #[serde(default)]
    pub ambiguity_score: f32,
}

impl Default for QuestionFeatures {
    fn default() -> Self {
        Self {
            entity_count: 0,
            predicate_specificity: 0.0,
            expected_answer_type: AnswerType::Unknown,
            hop_complexity: 0.0,
            is_class_lookup: false,
            has_comparison: false,
            has_aggregation: false,
            has_temporal_constraint: false,
            wants_provenance: false,
            requires_explanation: false,
            ambiguity_score: 0.0,
        }
    }
}

/// Ontology features: schema breadth and taxonomy availability.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OntologyFeatures {
    /// Classes visible in scope.
    #[serde(default)]
    pub class_count: u32,
    /// Properties visible in scope.
    #[serde(default)]
    pub property_count: u32,
    /// Whether taxonomy expansion is available.
    #[serde(default)]
    pub has_taxonomy: bool,
}

/// Graph features: shape of the region under scope.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphFeatures {
    /// Mean out-degree over scoped nodes.
    #[serde(default)]
    pub estimated_degree: f32,
    /// Classes with instances in scope.
    #[serde(default)]
    pub relevant_class_count: u32,
    /// Estimated candidate path count.
    #[serde(default)]
    pub estimated_path_count: u64,
    /// Graph density in `0.0..=1.0`.
    #[serde(default)]
    pub graph_density: f32,
    /// Connected components in scope.
    #[serde(default)]
    pub component_count: u32,
    /// Distinct predicate IRIs in scope.
    #[serde(default)]
    pub available_relation_types: u32,
}

/// Index features: which projections exist (preconditions for strategies).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexFeatures {
    /// Vector projection available.
    #[serde(default)]
    pub has_vector: bool,
    /// Built-in lexical search available.
    #[serde(default = "default_true")]
    pub has_lexical: bool,
    /// Graph projection available.
    #[serde(default = "default_true")]
    pub has_graph: bool,
    /// Community projection available.
    #[serde(default)]
    pub has_community: bool,
    /// Tree projection available.
    #[serde(default)]
    pub has_tree: bool,
}

fn default_true() -> bool {
    true
}

impl Default for IndexFeatures {
    fn default() -> Self {
        Self {
            has_vector: false,
            has_lexical: true,
            has_graph: true,
            has_community: false,
            has_tree: false,
        }
    }
}

/// Execution budgets: bound work, never relax correctness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceBudget {
    /// Maximum evidence items to assemble.
    #[serde(default = "default_max_evidence")]
    pub max_evidence: usize,
    /// Maximum tokens to render or generate.
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    /// Timeout in milliseconds.
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_max_evidence() -> usize {
    200
}

fn default_max_tokens() -> u32 {
    8_000
}

fn default_timeout_ms() -> u64 {
    30_000
}

impl Default for ResourceBudget {
    fn default() -> Self {
        Self {
            max_evidence: default_max_evidence(),
            max_tokens: default_max_tokens(),
            timeout_ms: default_timeout_ms(),
        }
    }
}

/// Everything a router may read: question, graph, ontology, index, budget.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DecisionContext {
    /// Question shape and complexity.
    #[serde(default)]
    pub question: QuestionFeatures,
    /// Schema breadth.
    #[serde(default)]
    pub ontology: OntologyFeatures,
    /// Region shape.
    #[serde(default)]
    pub graph: GraphFeatures,
    /// Available projections.
    #[serde(default)]
    pub index: IndexFeatures,
    /// Execution budgets.
    #[serde(default)]
    pub budget: ResourceBudget,
}

/// One routing outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    /// Chosen strategy.
    pub strategy: RetrievalDecision,
    /// Router confidence in `0.0..=1.0`.
    pub confidence: f32,
    /// Predicted cost (same unit as [`RetrievalDecision::base_cost`]).
    pub expected_cost: f32,
    /// Strategy to try when the first is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<RetrievalDecision>,
}

/// Post-execution outcome recorded beside a decision for future training.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutcome {
    /// Whether the answer met its semantic requirements (`Valid(a)`).
    pub valid: bool,
    /// Observed latency in milliseconds.
    #[serde(default)]
    pub latency_ms: u64,
    /// Observed cost (same unit as [`Decision::expected_cost`]).
    #[serde(default)]
    pub cost: f32,
    /// Human-readable note (recall, abstention reason, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A decision plus its (eventual) outcome: one training row for the next
/// router version. Training itself is deferred; recording is not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    /// Sequence number within the service.
    pub seq: u64,
    /// Features the router read.
    pub context: DecisionContext,
    /// Strategy the router chose.
    pub decision: Decision,
    /// Post-execution outcome, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<DecisionOutcome>,
}

/// Whether `strategy` may run under `ctx` (index preconditions).
#[must_use]
pub fn is_valid(strategy: RetrievalDecision, ctx: &DecisionContext) -> bool {
    match strategy {
        RetrievalDecision::SemanticSearch => ctx.index.has_vector,
        RetrievalDecision::LexicalSearch => ctx.index.has_lexical,
        RetrievalDecision::CommunitySearch => ctx.index.has_community,
        RetrievalDecision::HierarchicalSearch => ctx.index.has_tree,
        RetrievalDecision::ConstrainedTraversal
        | RetrievalDecision::ShortestPath
        | RetrievalDecision::Ppr
        | RetrievalDecision::Pcst => ctx.index.has_graph,
        RetrievalDecision::TypeExpansion => ctx.ontology.has_taxonomy,
        RetrievalDecision::ExactLookup
        | RetrievalDecision::DirectTripleLookup
        | RetrievalDecision::TemporalQuery
        | RetrievalDecision::ProvenanceQuery
        | RetrievalDecision::Hybrid
        | RetrievalDecision::Decompose
        | RetrievalDecision::Abstain => true,
    }
}

/// Correctness gate: invalid strategies never win on speed.
///
/// Filters candidates by `valid`, then ranks survivors by `expected_cost`
/// (ties break by strategy order). Returns `None` when nothing is valid.
pub fn select_valid<I>(decisions: I, valid: impl Fn(RetrievalDecision) -> bool) -> Option<Decision>
where
    I: IntoIterator<Item = Decision>,
{
    decisions
        .into_iter()
        .filter(|decision| valid(decision.strategy))
        .min_by(|left, right| {
            left.expected_cost
                .partial_cmp(&right.expected_cost)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.strategy.cmp(&right.strategy))
        })
}

/// Convenience gate over [`is_valid`] for one context.
pub fn select_valid_for<I>(decisions: I, ctx: &DecisionContext) -> Option<Decision>
where
    I: IntoIterator<Item = Decision>,
{
    select_valid(decisions, |strategy| is_valid(strategy, ctx))
}

/// Derives graph features from mock-scored evidence (no model, no text):
/// degree from triple edges, components by union-find, relation types from
/// distinct predicates, class count from `rdf:type` assertions.
#[must_use]
pub fn graph_features_from_evidence(evidence: &EvidenceSet) -> GraphFeatures {
    let mut nodes: BTreeSet<&str> = BTreeSet::new();
    let mut predicates: BTreeSet<&str> = BTreeSet::new();
    let mut edges: Vec<(&str, &str)> = Vec::new();
    let mut type_assertions = 0_u32;
    for item in &evidence.items {
        if let crate::evidence::EvidenceContent::Triple(triple) = &item.content {
            nodes.insert(triple.subject.as_str());
            nodes.insert(triple.object.as_str());
            predicates.insert(triple.predicate.as_str());
            edges.push((triple.subject.as_str(), triple.object.as_str()));
            if triple.predicate.ends_with("type") {
                type_assertions += 1;
            }
        }
    }
    let node_count = nodes.len().max(1) as f32;
    let edge_count = edges.len() as f32;
    // Union-find over triple edges for component count.
    let mut parent: BTreeMap<&str, &str> = nodes.iter().map(|node| (*node, *node)).collect();
    fn find<'a>(parent: &mut BTreeMap<&'a str, &'a str>, node: &'a str) -> &'a str {
        let mut root = node;
        while parent[&root] != root {
            root = parent[&root];
        }
        root
    }
    for (source, target) in &edges {
        let left = find(&mut parent, source);
        let right = find(&mut parent, target);
        if left != right {
            parent.insert(left, right);
        }
    }
    let mut roots = BTreeSet::new();
    for node in &nodes {
        // Path-halving omitted: graphs here are micro-fixtures.
        let mut root = *node;
        while parent[&root] != root {
            root = parent[&root];
        }
        roots.insert(root);
    }
    GraphFeatures {
        estimated_degree: if nodes.is_empty() {
            0.0
        } else {
            edge_count / node_count
        },
        relevant_class_count: type_assertions,
        estimated_path_count: (edge_count * edge_count.max(1.0)) as u64,
        graph_density: if nodes.len() < 2 {
            0.0
        } else {
            let possible = (nodes.len() * (nodes.len() - 1)) as f32;
            (edge_count / possible).min(1.0)
        },
        component_count: roots.len() as u32,
        available_relation_types: predicates.len() as u32,
    }
}

/// A strategy router: reads a [`DecisionContext`], emits a [`Decision`].
pub trait Router: Send + Sync {
    /// Router name for diagnostics and run records.
    fn name(&self) -> &'static str;

    /// Selects a strategy for `ctx`.
    fn decide(&self, ctx: &DecisionContext) -> Decision;
}

fn costed(strategy: RetrievalDecision, ctx: &DecisionContext, confidence: f32) -> Decision {
    costed_with_fallback(strategy, ctx, confidence, None)
}

fn costed_with_fallback(
    strategy: RetrievalDecision,
    ctx: &DecisionContext,
    confidence: f32,
    fallback: Option<RetrievalDecision>,
) -> Decision {
    let scale = 1.0 + 0.1 * ctx.question.hop_complexity.max(0.0);
    Decision {
        strategy,
        confidence: confidence.clamp(0.0, 1.0),
        expected_cost: strategy.base_cost() * scale,
        fallback,
    }
}

/// Deterministic rule-based router: ambiguity first, then temporal /
/// provenance / decomposition / global / multi-hop / lookup rules.
///
/// The preferred strategy is checked against [`is_valid`]; when its
/// preconditions fail the recorded fallback runs, else the cheapest valid
/// strategy wins — validity filters before cost ranks.
#[derive(Debug, Clone, Copy, Default)]
pub struct RuleBasedRouter;

impl Router for RuleBasedRouter {
    fn name(&self) -> &'static str {
        "rule-based-v1"
    }

    fn decide(&self, ctx: &DecisionContext) -> Decision {
        let question = &ctx.question;
        let preferred = if question.ambiguity_score >= 0.7 {
            costed(RetrievalDecision::Abstain, ctx, 0.85)
        } else if question.has_temporal_constraint {
            costed_with_fallback(
                RetrievalDecision::TemporalQuery,
                ctx,
                0.8,
                Some(RetrievalDecision::ConstrainedTraversal),
            )
        } else if question.wants_provenance {
            costed_with_fallback(
                RetrievalDecision::ProvenanceQuery,
                ctx,
                0.8,
                Some(RetrievalDecision::LexicalSearch),
            )
        } else if question.hop_complexity >= 3.0 {
            costed_with_fallback(
                RetrievalDecision::Decompose,
                ctx,
                0.75,
                Some(RetrievalDecision::ConstrainedTraversal),
            )
        } else if matches!(
            question.expected_answer_type,
            AnswerType::EntitySet | AnswerType::Graph
        ) || question.has_aggregation
        {
            if ctx.index.has_community {
                costed_with_fallback(
                    RetrievalDecision::CommunitySearch,
                    ctx,
                    0.8,
                    Some(RetrievalDecision::Hybrid),
                )
            } else if ctx.index.has_tree {
                costed_with_fallback(
                    RetrievalDecision::HierarchicalSearch,
                    ctx,
                    0.75,
                    Some(RetrievalDecision::Hybrid),
                )
            } else {
                costed_with_fallback(
                    RetrievalDecision::Hybrid,
                    ctx,
                    0.65,
                    Some(RetrievalDecision::LexicalSearch),
                )
            }
        } else if question.has_comparison {
            costed_with_fallback(
                RetrievalDecision::Hybrid,
                ctx,
                0.7,
                Some(RetrievalDecision::ShortestPath),
            )
        } else if question.hop_complexity >= 2.0 {
            if question.predicate_specificity >= 0.5 {
                costed_with_fallback(
                    RetrievalDecision::ConstrainedTraversal,
                    ctx,
                    0.8,
                    Some(RetrievalDecision::ShortestPath),
                )
            } else {
                costed_with_fallback(
                    RetrievalDecision::ShortestPath,
                    ctx,
                    0.75,
                    Some(RetrievalDecision::Ppr),
                )
            }
        } else if question.is_class_lookup && ctx.ontology.has_taxonomy {
            costed_with_fallback(
                RetrievalDecision::TypeExpansion,
                ctx,
                0.8,
                Some(RetrievalDecision::LexicalSearch),
            )
        } else if ctx.graph.estimated_degree >= 10.0 {
            costed_with_fallback(
                RetrievalDecision::Ppr,
                ctx,
                0.7,
                Some(RetrievalDecision::Pcst),
            )
        } else if question.entity_count >= 1 && question.predicate_specificity >= 0.7 {
            if question.hop_complexity > 0.0 {
                costed_with_fallback(
                    RetrievalDecision::DirectTripleLookup,
                    ctx,
                    0.8,
                    Some(RetrievalDecision::LexicalSearch),
                )
            } else {
                costed_with_fallback(
                    RetrievalDecision::ExactLookup,
                    ctx,
                    0.85,
                    Some(RetrievalDecision::DirectTripleLookup),
                )
            }
        } else if ctx.index.has_lexical {
            costed_with_fallback(
                RetrievalDecision::LexicalSearch,
                ctx,
                0.7,
                Some(RetrievalDecision::Hybrid),
            )
        } else if ctx.index.has_vector {
            costed_with_fallback(
                RetrievalDecision::SemanticSearch,
                ctx,
                0.65,
                Some(RetrievalDecision::Hybrid),
            )
        } else {
            costed(RetrievalDecision::Abstain, ctx, 0.6)
        };

        if is_valid(preferred.strategy, ctx) {
            return preferred;
        }
        if let Some(fallback) = preferred.fallback {
            let resolved = costed(fallback, ctx, preferred.confidence * 0.9);
            if is_valid(fallback, ctx) {
                return resolved;
            }
        }
        // Cheapest valid strategy wins; Abstain is always valid.
        select_valid_for(
            RetrievalDecision::ALL.map(|strategy| costed(strategy, ctx, 0.5)),
            ctx,
        )
        .unwrap_or_else(|| costed(RetrievalDecision::Abstain, ctx, 0.5))
    }
}

/// Linear-scoring router adapter (trees/logistic-regression shape).
///
/// Scores every precondition-valid strategy as `bias + w·features` over
/// normalized question/graph features and picks the best; ties break toward
/// lower cost. Default weights are hand-set placeholders — learning weights
/// from external data is deferred — and overridable via [`Self::with_bias`]
/// / [`Self::with_weights`] for future training.
#[derive(Debug, Clone)]
pub struct LinearRouter {
    weights: BTreeMap<RetrievalDecision, [f32; 9]>,
    biases: BTreeMap<RetrievalDecision, f32>,
}

impl Default for LinearRouter {
    fn default() -> Self {
        Self::with_default_weights()
    }
}

impl LinearRouter {
    /// Creates the router with hand-set default weights.
    #[must_use]
    pub fn with_default_weights() -> Self {
        use RetrievalDecision::*;
        // Features: [entities, specificity, hops, temporal, agg/cmp,
        //            explanation, ambiguity, degree, paths].
        let weights: BTreeMap<RetrievalDecision, [f32; 9]> = BTreeMap::from([
            (ExactLookup, [2.0, 1.0, -3.0, 0.0, 0.0, 0.0, -2.0, 0.0, 0.0]),
            (
                LexicalSearch,
                [1.0, -1.0, -2.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0],
            ),
            (
                SemanticSearch,
                [1.0, 0.0, -1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0],
            ),
            (
                DirectTripleLookup,
                [2.0, 2.0, -2.0, 0.0, 0.0, 0.0, -2.0, 0.0, 0.0],
            ),
            (TypeExpansion, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            (
                ConstrainedTraversal,
                [1.0, 2.0, 2.0, 0.0, 0.0, 0.0, -1.0, 1.0, 0.0],
            ),
            (
                ShortestPath,
                [1.0, -1.0, 2.0, 0.0, 0.0, 0.0, -1.0, 1.0, 0.0],
            ),
            (Ppr, [1.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0, 2.0, 1.0]),
            (Pcst, [1.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0, 1.0, 1.0]),
            (
                CommunitySearch,
                [0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0],
            ),
            (
                HierarchicalSearch,
                [0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
            ),
            (TemporalQuery, [0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            (
                ProvenanceQuery,
                [0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0],
            ),
            (Hybrid, [1.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0]),
            (Decompose, [0.0, 0.0, 3.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]),
            (Abstain, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0]),
        ]);
        let biases: BTreeMap<RetrievalDecision, f32> = BTreeMap::from([
            (ExactLookup, 1.0),
            (LexicalSearch, 1.5),
            (SemanticSearch, 0.0),
            (DirectTripleLookup, 0.5),
            (TypeExpansion, -1.0),
            (ConstrainedTraversal, 0.0),
            (ShortestPath, 0.0),
            (Ppr, -0.5),
            (Pcst, -1.0),
            (CommunitySearch, -0.5),
            (HierarchicalSearch, -1.0),
            (TemporalQuery, -2.0),
            (ProvenanceQuery, -2.0),
            (Hybrid, 0.5),
            (Decompose, -2.0),
            (Abstain, -3.0),
        ]);
        Self { weights, biases }
    }

    /// Overrides one strategy bias (future training hook).
    #[must_use]
    pub fn with_bias(mut self, strategy: RetrievalDecision, bias: f32) -> Self {
        self.biases.insert(strategy, bias);
        self
    }

    /// Overrides one strategy weight row (future training hook).
    #[must_use]
    pub fn with_weights(mut self, strategy: RetrievalDecision, weights: [f32; 9]) -> Self {
        self.weights.insert(strategy, weights);
        self
    }

    fn features(ctx: &DecisionContext) -> [f32; 9] {
        let question = &ctx.question;
        [
            (f32::from(question.entity_count) / 5.0).min(1.0),
            question.predicate_specificity.clamp(0.0, 1.0),
            (question.hop_complexity / 4.0).clamp(0.0, 1.0),
            f32::from(question.has_temporal_constraint as u8),
            f32::from((question.has_aggregation || question.has_comparison) as u8),
            f32::from(question.requires_explanation as u8),
            question.ambiguity_score.clamp(0.0, 1.0),
            (ctx.graph.estimated_degree / 50.0).clamp(0.0, 1.0),
            ((ctx.graph.estimated_path_count as f32) / 1000.0).clamp(0.0, 1.0),
        ]
    }

    fn score(&self, strategy: RetrievalDecision, features: &[f32; 9]) -> f32 {
        let weights = self.weights.get(&strategy).copied().unwrap_or([0.0; 9]);
        let bias = self.biases.get(&strategy).copied().unwrap_or(0.0);
        bias + weights
            .iter()
            .zip(features.iter())
            .map(|(weight, feature)| weight * feature)
            .sum::<f32>()
    }
}

impl Router for LinearRouter {
    fn name(&self) -> &'static str {
        "linear-v1"
    }

    fn decide(&self, ctx: &DecisionContext) -> Decision {
        let features = Self::features(ctx);
        let mut scored: Vec<(RetrievalDecision, f32)> = RetrievalDecision::ALL
            .into_iter()
            .filter(|strategy| is_valid(*strategy, ctx))
            .map(|strategy| (strategy, self.score(strategy, &features)))
            .collect();
        scored.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    left.0
                        .base_cost()
                        .partial_cmp(&right.0.base_cost())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        let Some((strategy, best)) = scored.first().copied() else {
            // Unreachable: Abstain is always valid.
            return costed(RetrievalDecision::Abstain, ctx, 0.5);
        };
        let runner_up = scored.get(1).map(|(_, score)| *score).unwrap_or(best - 1.0);
        let confidence = 0.5 + ((best - runner_up) / 4.0).clamp(0.0, 0.5);
        costed_with_fallback(strategy, ctx, confidence, Some(RetrievalDecision::Hybrid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_with(question: QuestionFeatures) -> DecisionContext {
        DecisionContext {
            question,
            ..DecisionContext::default()
        }
    }

    #[test]
    fn names_round_trip() {
        for decision in RetrievalDecision::ALL {
            assert_eq!(RetrievalDecision::parse(decision.as_str()), Some(decision));
        }
        assert_eq!(RetrievalDecision::parse("nope"), None);
    }

    #[test]
    fn gate_never_prefers_fast_invalid() {
        let fast_invalid = Decision {
            strategy: RetrievalDecision::SemanticSearch,
            confidence: 0.99,
            expected_cost: 0.1,
            fallback: None,
        };
        let slow_valid = Decision {
            strategy: RetrievalDecision::LexicalSearch,
            confidence: 0.6,
            expected_cost: 5.0,
            fallback: None,
        };
        let picked = select_valid([fast_invalid, slow_valid], |strategy| {
            strategy == RetrievalDecision::LexicalSearch
        })
        .expect("valid candidate");
        assert_eq!(picked.strategy, RetrievalDecision::LexicalSearch);
        assert!(select_valid(Vec::new(), |_| true).is_none());
    }

    #[test]
    fn rule_router_abstains_on_ambiguity() {
        let router = RuleBasedRouter;
        let decision = router.decide(&ctx_with(QuestionFeatures {
            ambiguity_score: 0.9,
            ..QuestionFeatures::default()
        }));
        assert_eq!(decision.strategy, RetrievalDecision::Abstain);
    }

    #[test]
    fn linear_router_matches_rules_on_clear_cases() {
        let router = LinearRouter::default();
        let ambiguous = router.decide(&ctx_with(QuestionFeatures {
            ambiguity_score: 0.95,
            ..QuestionFeatures::default()
        }));
        assert_eq!(ambiguous.strategy, RetrievalDecision::Abstain);
        let temporal = router.decide(&ctx_with(QuestionFeatures {
            has_temporal_constraint: true,
            ..QuestionFeatures::default()
        }));
        assert_eq!(temporal.strategy, RetrievalDecision::TemporalQuery);
    }
}
