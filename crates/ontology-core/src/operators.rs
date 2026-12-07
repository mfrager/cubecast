//! Retrieval operator catalogue, fusion, and graph algorithms (Phase 7:
//! design §§19, 23).
//!
//! Every operator declares its inputs, outputs, preconditions, and cost so a
//! decision layer (Phase 9) can select among them without executing them.
//! Fusion keeps raw scores beside the combined value: a branch's similarity is
//! never overwritten by another branch's relevance.
//!
//! All algorithms here are deterministic and require no model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::evidence::{Candidate, CandidateKind, Evidence, EvidenceSet, Score, ScoreKind};
use crate::retrieval::{AlgorithmConfig, GraphAlgorithm, GraphView};

/// Retrieval operator families (§19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperatorKind {
    /// Embedding nearest neighbours over the vector projection.
    Vector,
    /// Arbitrary read-only SPARQL with graph scoping.
    Sparql,
    /// Bounded neighborhood / meta-path traversal.
    Traversal,
    /// Personalized PageRank propagation from seeds.
    Ppr,
    /// Prize-collecting Steiner tree subgraph selection.
    Pcst,
    /// Community retrieval over grouped regions.
    Community,
    /// Tree retrieval over hierarchical clusters.
    Tree,
    /// Weighted fusion of several branches.
    Hybrid,
}

impl OperatorKind {
    /// Every operator kind built in this phase.
    pub const ALL: [Self; 8] = [
        Self::Vector,
        Self::Sparql,
        Self::Traversal,
        Self::Ppr,
        Self::Pcst,
        Self::Community,
        Self::Tree,
        Self::Hybrid,
    ];

    /// Stable operator name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vector => "vector",
            Self::Sparql => "sparql",
            Self::Traversal => "traversal",
            Self::Ppr => "ppr",
            Self::Pcst => "pcst",
            Self::Community => "community",
            Self::Tree => "tree",
            Self::Hybrid => "hybrid",
        }
    }

    /// Parses an operator name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// Kind of value an operator consumes or produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IoKind {
    /// Question text.
    Text,
    /// Query embedding.
    Vector,
    /// SPARQL text.
    Sparql,
    /// Algorithm seeds.
    Seeds,
    /// Retrieved evidence.
    Evidence,
    /// Ranked candidates.
    Candidates,
    /// Graph adjacency.
    Graph,
    /// Scored signal.
    Score,
}

/// One declared input or output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorIo {
    /// Human name, e.g. `"question"`.
    pub name: String,
    /// Value kind.
    pub kind: IoKind,
}

impl OperatorIo {
    fn new(name: &str, kind: IoKind) -> Self {
        Self {
            name: name.to_owned(),
            kind,
        }
    }
}

/// Coarse cost class used before execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CostClass {
    /// Index lookup.
    Low,
    /// Bounded traversal or scoring.
    Medium,
    /// Expansive subgraph search.
    High,
}

impl CostClass {
    /// Stable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// Declared cost of an operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorCost {
    /// Coarse class.
    pub class: CostClass,
    /// Relative cost, 1.0 = cheapest.
    pub relative: f32,
}

/// A registered operator: what it consumes, produces, needs, and costs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperatorDescriptor {
    /// Stable operator name.
    pub name: String,
    /// Operator family.
    pub kind: OperatorKind,
    /// Declared inputs.
    #[serde(default)]
    pub inputs: Vec<OperatorIo>,
    /// Declared outputs.
    #[serde(default)]
    pub outputs: Vec<OperatorIo>,
    /// Preconditions that must hold before execution.
    #[serde(default)]
    pub preconditions: Vec<String>,
    /// Declared cost.
    pub cost: OperatorCost,
    /// Whether repeated identical calls give identical results.
    pub deterministic: bool,
}

impl OperatorDescriptor {
    fn new(
        kind: OperatorKind,
        inputs: Vec<OperatorIo>,
        preconditions: &[&str],
        cost: OperatorCost,
    ) -> Self {
        Self {
            name: kind.as_str().to_owned(),
            kind,
            inputs,
            outputs: vec![OperatorIo::new("evidence", IoKind::Evidence)],
            preconditions: preconditions
                .iter()
                .map(|item| (*item).to_owned())
                .collect(),
            cost,
            deterministic: true,
        }
    }
}

/// The operator registry (§19).
#[derive(Debug, Clone, Default)]
pub struct OperatorRegistry {
    entries: BTreeMap<String, OperatorDescriptor>,
}

impl OperatorRegistry {
    /// Builds the eight built-in operators with their declarations.
    #[must_use]
    pub fn builtin() -> Self {
        let mut registry = Self::default();
        registry.register(OperatorDescriptor::new(
            OperatorKind::Vector,
            vec![
                OperatorIo::new("question", IoKind::Text),
                OperatorIo::new("query_vector", IoKind::Vector),
            ],
            &[
                "vector projection is built",
                "embedding provider is configured",
            ],
            OperatorCost {
                class: CostClass::Low,
                relative: 1.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Sparql,
            vec![OperatorIo::new("sparql", IoKind::Sparql)],
            &["query is read-only (SELECT/ASK/CONSTRUCT/DESCRIBE)"],
            OperatorCost {
                class: CostClass::Medium,
                relative: 2.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Traversal,
            vec![
                OperatorIo::new("seeds", IoKind::Seeds),
                OperatorIo::new("graph", IoKind::Graph),
            ],
            &["graph projection is built", "seeds resolve to graph nodes"],
            OperatorCost {
                class: CostClass::Medium,
                relative: 3.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Ppr,
            vec![
                OperatorIo::new("seeds", IoKind::Seeds),
                OperatorIo::new("graph", IoKind::Graph),
            ],
            &["graph projection is built", "damping in (0, 1)"],
            OperatorCost {
                class: CostClass::High,
                relative: 5.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Pcst,
            vec![
                OperatorIo::new("seeds", IoKind::Seeds),
                OperatorIo::new("graph", IoKind::Graph),
            ],
            &["graph projection is built", "seeds carry prizes"],
            OperatorCost {
                class: CostClass::High,
                relative: 6.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Community,
            vec![
                OperatorIo::new("question", IoKind::Text),
                OperatorIo::new("graph", IoKind::Graph),
            ],
            &["community projection is built"],
            OperatorCost {
                class: CostClass::Low,
                relative: 2.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Tree,
            vec![
                OperatorIo::new("question", IoKind::Text),
                OperatorIo::new("tree", IoKind::Graph),
            ],
            &["tree projection is built"],
            OperatorCost {
                class: CostClass::Low,
                relative: 2.0,
            },
        ));
        registry.register(OperatorDescriptor::new(
            OperatorKind::Hybrid,
            vec![
                OperatorIo::new("branches", IoKind::Evidence),
                OperatorIo::new("weights", IoKind::Score),
            ],
            &["at least two branches", "fusion weights are non-negative"],
            OperatorCost {
                class: CostClass::Medium,
                relative: 4.0,
            },
        ));
        registry
    }

    /// Registers or replaces a descriptor.
    pub fn register(&mut self, descriptor: OperatorDescriptor) {
        self.entries.insert(descriptor.name.clone(), descriptor);
    }

    /// Looks up an operator by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&OperatorDescriptor> {
        self.entries.get(name)
    }

    /// Looks up an operator, failing with a validation error when unknown.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] naming the unknown operator.
    pub fn require(&self, name: &str) -> Result<&OperatorDescriptor> {
        self.get(name).ok_or_else(|| {
            Error::validation(format!(
                "unknown retrieval operator {name:?}; known operators: {}",
                self.names().join(", ")
            ))
        })
    }

    /// Every operator, sorted by name.
    #[must_use]
    pub fn list(&self) -> Vec<&OperatorDescriptor> {
        self.entries.values().collect()
    }

    /// Operator names, sorted.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
}

/// How branch scores are combined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FusionMethod {
    /// Reciprocal rank fusion (§23 default).
    #[default]
    ReciprocalRank,
    /// Weighted sum of the branch scores.
    WeightedScore,
    /// Maximum weighted branch score.
    MaxScore,
}

impl FusionMethod {
    /// Stable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReciprocalRank => "reciprocalRank",
            Self::WeightedScore => "weightedScore",
            Self::MaxScore => "maxScore",
        }
    }
}

/// A named branch with a fusion weight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeightedRetriever {
    /// Branch name.
    pub name: String,
    /// Non-negative weight.
    pub weight: f32,
}

/// One branch's evidence, as produced by an operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusionBranch {
    /// Branch name.
    pub name: String,
    /// Retrieved evidence.
    pub evidence: EvidenceSet,
}

/// Fusion configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusionConfig {
    /// Per-branch weights; branches absent here default to 1.0.
    #[serde(default)]
    pub strategies: Vec<WeightedRetriever>,
    /// Fusion method.
    #[serde(default)]
    pub method: FusionMethod,
    /// Reciprocal-rank constant (default 60).
    #[serde(default = "default_rrf_k")]
    pub k: f32,
}

/// Default reciprocal-rank constant.
#[must_use]
pub fn default_rrf_k() -> f32 {
    60.0
}

impl Default for FusionConfig {
    fn default() -> Self {
        Self {
            strategies: Vec::new(),
            method: FusionMethod::default(),
            k: default_rrf_k(),
        }
    }
}

impl FusionConfig {
    /// Weight for `name` (1.0 when unlisted).
    #[must_use]
    pub fn weight_of(&self, name: &str) -> f32 {
        self.strategies
            .iter()
            .find(|strategy| strategy.name == name)
            .map_or(1.0, |strategy| strategy.weight)
    }
}

/// Fuses branch evidence into one set with typed, derived scores.
///
/// Each branch's original score is copied into [`Evidence::raw_scores`], and
/// the combined value becomes the item's `score` with
/// [`ScoreKind::Relevance`]. Raw signals are never overwritten, so a later
/// consumer can still tell similarity from propagation from cost.
///
/// # Errors
///
/// Rejects empty branch lists, negative or non-finite weights, and a
/// non-positive reciprocal-rank constant.
pub fn fuse(branches: Vec<FusionBranch>, config: &FusionConfig) -> Result<EvidenceSet> {
    if branches.is_empty() {
        return Err(Error::validation("fusion requires at least one branch"));
    }
    for strategy in &config.strategies {
        if !strategy.weight.is_finite() || strategy.weight < 0.0 {
            return Err(Error::validation(format!(
                "fusion weight for {:?} must be finite and non-negative",
                strategy.name
            )));
        }
    }
    if config.method == FusionMethod::ReciprocalRank && config.k <= 0.0 {
        return Err(Error::validation(
            "reciprocal-rank constant k must be positive",
        ));
    }

    let mut combined: BTreeMap<String, (Evidence, f32)> = BTreeMap::new();
    let mut branch_names: Vec<String> = Vec::new();
    for branch in branches {
        let weight = config.weight_of(&branch.name);
        branch_names.push(branch.name.clone());
        for (rank, mut item) in branch.evidence.items.into_iter().enumerate() {
            if let Some(score) = item.score {
                let kind = item.score_kind.unwrap_or(ScoreKind::Relevance);
                item.raw_scores.push(crate::evidence::ScoredSignal {
                    source: branch.name.clone(),
                    kind,
                    score,
                });
            }
            let contribution = match config.method {
                FusionMethod::ReciprocalRank => weight / (config.k + rank as f32 + 1.0),
                FusionMethod::WeightedScore => weight * item.score.unwrap_or(0.0),
                FusionMethod::MaxScore => weight * item.score.unwrap_or(0.0),
            };
            match combined.get_mut(&item.id) {
                Some((existing, total)) => {
                    if config.method == FusionMethod::MaxScore {
                        *total = total.max(contribution);
                    } else {
                        *total += contribution;
                    }
                    existing.raw_scores.extend(item.raw_scores.iter().cloned());
                    for (key, value) in item.metadata {
                        existing.metadata.entry(key).or_insert(value);
                    }
                    for provenance in item.provenance {
                        if !existing.provenance.contains(&provenance) {
                            existing.provenance.push(provenance);
                        }
                    }
                }
                None => {
                    combined.insert(item.id.clone(), (item, contribution));
                }
            }
        }
    }

    let mut items: Vec<Evidence> = Vec::with_capacity(combined.len());
    for (_, (mut item, total)) in combined {
        item.score = Some(total);
        item.score_kind = Some(ScoreKind::Relevance);
        item.metadata.insert(
            "fusion.method".to_owned(),
            config.method.as_str().to_owned(),
        );
        item.metadata
            .insert("fusion.sources".to_owned(), branch_names.join(","));
        items.push(item);
    }
    items.sort_by(|left, right| {
        right
            .score
            .unwrap_or(0.0)
            .partial_cmp(&left.score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });

    Ok(EvidenceSet {
        items,
        relations: Vec::new(),
        metadata: crate::evidence::Metadata::from([
            (
                "fusion.method".to_owned(),
                config.method.as_str().to_owned(),
            ),
            ("fusion.branches".to_owned(), branch_names.join(",")),
        ]),
    })
}

/// Personalized PageRank configuration (§19.3).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PprConfig {
    /// Damping factor in `(0, 1)`.
    pub damping: f32,
    /// Iteration cap.
    pub max_iterations: usize,
    /// L1 convergence tolerance.
    pub tolerance: f32,
    /// Maximum candidates returned.
    pub top_k: usize,
}

impl Default for PprConfig {
    fn default() -> Self {
        Self {
            damping: 0.85,
            max_iterations: 50,
            tolerance: 1e-6,
            top_k: 10,
        }
    }
}

/// Prize-collecting Steiner tree configuration (§19.3).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PcstConfig {
    /// Weight applied to node prizes.
    pub node_prize_weight: f32,
    /// Weight applied to edge costs.
    pub edge_cost_weight: f32,
    /// Maximum selected nodes.
    pub max_nodes: usize,
    /// Maximum selected edges.
    pub max_edges: usize,
}

impl Default for PcstConfig {
    fn default() -> Self {
        Self {
            node_prize_weight: 1.0,
            edge_cost_weight: 1.0,
            max_nodes: 20,
            max_edges: 40,
        }
    }
}

/// Deterministic personalized PageRank over a [`GraphView`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PersonalizedPageRank {
    /// Iteration parameters.
    pub config: PprConfig,
}

impl PersonalizedPageRank {
    /// Creates the algorithm with explicit parameters.
    #[must_use]
    pub fn new(config: PprConfig) -> Self {
        Self { config }
    }
}

#[async_trait::async_trait]
impl GraphAlgorithm for PersonalizedPageRank {
    async fn execute(
        &self,
        graph: &dyn GraphView,
        seeds: &[Candidate],
        _config: &AlgorithmConfig,
    ) -> Result<Vec<Candidate>> {
        if !(0.0..1.0).contains(&self.config.damping) {
            return Err(Error::validation("PPR damping must be in (0, 1)"));
        }
        let nodes: Vec<String> = graph.nodes().map(|node| node.id).collect();
        if nodes.is_empty() || seeds.is_empty() {
            return Ok(Vec::new());
        }
        let index: BTreeMap<&str, usize> = nodes
            .iter()
            .enumerate()
            .map(|(position, node)| (node.as_str(), position))
            .collect();

        // Deterministic out-adjacency restricted to known nodes.
        let mut out: Vec<Vec<(usize, f32)>> = vec![Vec::new(); nodes.len()];
        for (position, node) in nodes.iter().enumerate() {
            for edge in graph.edges(node) {
                if let Some(target) = index.get(edge.target.as_str()) {
                    out[position].push((*target, 1.0));
                }
            }
            out[position].sort_by_key(|edge| edge.0);
        }

        let mut personal = vec![0.0_f32; nodes.len()];
        for seed in seeds {
            if let Some(position) = index.get(seed.id.as_str()) {
                personal[*position] = 1.0;
            }
        }
        let total: f32 = personal.iter().sum();
        if total <= 0.0 {
            return Ok(Vec::new());
        }
        for value in &mut personal {
            *value /= total;
        }

        let mut rank = personal.clone();
        let damping = self.config.damping;
        for _ in 0..self.config.max_iterations {
            let mut next = vec![0.0_f32; nodes.len()];
            for (position, edges) in out.iter().enumerate() {
                if edges.is_empty() {
                    // Dangling mass returns to the seed distribution.
                    for (target, value) in personal.iter().enumerate() {
                        next[target] += damping * rank[position] * value;
                    }
                    continue;
                }
                let share = damping * rank[position] / edges.len() as f32;
                for (target, _) in edges {
                    next[*target] += share;
                }
            }
            for (position, value) in personal.iter().enumerate() {
                next[position] += (1.0 - damping) * value;
            }
            let delta: f32 = next
                .iter()
                .zip(&rank)
                .map(|(left, right)| (left - right).abs())
                .sum();
            rank = next;
            if delta < self.config.tolerance {
                break;
            }
        }

        let mut scored: Vec<(String, f32)> = nodes
            .into_iter()
            .zip(rank)
            .filter(|(_, score)| *score > 0.0)
            .collect();
        scored.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.0.cmp(&right.0))
        });
        scored.truncate(self.config.top_k);
        Ok(scored
            .into_iter()
            .map(|(id, score)| Candidate {
                id,
                score,
                kind: CandidateKind::Node,
                source: Some("ppr".to_owned()),
            })
            .collect())
    }
}

/// Deterministic greedy prize-collecting Steiner-tree growth.
///
/// Starts at the highest-prize seed and repeatedly adds the neighbour with the
/// best prize-minus-cost margin until no positive margin remains or a bound is
/// reached. Ties break on node IRI, so runs are reproducible.
#[derive(Debug, Clone, Copy, Default)]
pub struct PrizeCollectingSteinerTree {
    /// Growth parameters.
    pub config: PcstConfig,
}

impl PrizeCollectingSteinerTree {
    /// Creates the algorithm with explicit parameters.
    #[must_use]
    pub fn new(config: PcstConfig) -> Self {
        Self { config }
    }
}

#[async_trait::async_trait]
impl GraphAlgorithm for PrizeCollectingSteinerTree {
    async fn execute(
        &self,
        graph: &dyn GraphView,
        seeds: &[Candidate],
        config: &AlgorithmConfig,
    ) -> Result<Vec<Candidate>> {
        if seeds.is_empty() {
            return Ok(Vec::new());
        }
        if !self.config.node_prize_weight.is_finite() || !self.config.edge_cost_weight.is_finite() {
            return Err(Error::validation("PCST weights must be finite"));
        }
        let mut prizes: BTreeMap<String, f32> = BTreeMap::new();
        for seed in seeds {
            let entry = prizes.entry(seed.id.clone()).or_insert(0.0);
            *entry = entry.max(seed.score);
        }
        let max_nodes = self.config.max_nodes.min(config.limit).max(1);

        let mut selected: BTreeSet<String> = BTreeSet::new();
        let mut order: Vec<(String, f32)> = Vec::new();
        let mut edges_used = 0;

        // The highest-prize seed roots the tree; the remaining prizes are
        // terminals the growth step connects by shortest path.
        let mut seed_order: Vec<(&String, &f32)> = prizes.iter().collect();
        seed_order.sort_by(|left, right| {
            right
                .1
                .partial_cmp(left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.0.cmp(right.0))
        });
        if let Some((seed, prize)) = seed_order.first() {
            selected.insert((*seed).clone());
            order.push(((*seed).clone(), **prize));
            edges_used = 0;
        }

        // Bounded path-aware growth: connect the terminal with the best
        // prize-minus-path-cost margin, adding every node on its path.
        while selected.len() < max_nodes && edges_used < self.config.max_edges {
            let distances = distances_from(graph, &selected);
            let mut best: Option<(f32, String)> = None;
            for (node, prize) in &prizes {
                if selected.contains(node) {
                    continue;
                }
                let Some((distance, _)) = distances.get(node) else {
                    continue;
                };
                let margin = self.config.node_prize_weight * prize
                    - self.config.edge_cost_weight * *distance;
                if margin <= 0.0 {
                    continue;
                }
                let better = match &best {
                    None => true,
                    Some((current, current_node)) => {
                        margin > *current || (margin == *current && node < current_node)
                    }
                };
                if better {
                    best = Some((margin, node.clone()));
                }
            }
            let Some((_, terminal)) = best else {
                break;
            };
            // Walk predecessors back to the selected set.
            let mut path = Vec::new();
            let mut cursor = Some(terminal);
            while let Some(node) = cursor {
                if selected.contains(&node) {
                    break;
                }
                path.push(node.clone());
                cursor = distances
                    .get(&node)
                    .and_then(|(_, previous)| previous.clone());
            }
            path.reverse();
            for node in path {
                if selected.len() >= max_nodes || edges_used >= self.config.max_edges {
                    break;
                }
                if selected.insert(node.clone()) {
                    edges_used += 1;
                    let prize = prizes.get(&node).copied().unwrap_or(0.0);
                    order.push((node, prize));
                }
            }
        }

        Ok(order
            .into_iter()
            .map(|(id, prize)| Candidate {
                id,
                score: prize,
                kind: CandidateKind::Node,
                source: Some("pcst".to_owned()),
            })
            .collect())
    }
}

/// Unweighted shortest-path distances (and predecessors) from a selected set.
fn distances_from(
    graph: &dyn GraphView,
    selected: &BTreeSet<String>,
) -> BTreeMap<String, (f32, Option<String>)> {
    let mut distances: BTreeMap<String, (f32, Option<String>)> = BTreeMap::new();
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut starts: Vec<String> = selected.iter().cloned().collect();
    starts.sort();
    for start in starts {
        distances.insert(start.clone(), (0.0, None));
        queue.push_back(start);
    }
    while let Some(node) = queue.pop_front() {
        let distance = distances.get(&node).map_or(0.0, |entry| entry.0);
        for edge in graph.edges(&node) {
            if distances.contains_key(&edge.target) {
                continue;
            }
            distances.insert(edge.target.clone(), (distance + 1.0, Some(node.clone())));
            queue.push_back(edge.target);
        }
    }
    distances
}

/// Bounded breadth-first traversal from seeds (§19.3).
#[derive(Debug, Clone, Copy, Default)]
pub struct BoundedTraversal;

#[async_trait::async_trait]
impl GraphAlgorithm for BoundedTraversal {
    async fn execute(
        &self,
        graph: &dyn GraphView,
        seeds: &[Candidate],
        config: &AlgorithmConfig,
    ) -> Result<Vec<Candidate>> {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut out: Vec<Candidate> = Vec::new();
        let mut frontier: Vec<String> = Vec::new();
        for seed in seeds {
            if seen.insert(seed.id.clone()) {
                out.push(seed.clone());
                frontier.push(seed.id.clone());
            }
        }
        for depth in 1..=config.max_depth {
            let mut next = Vec::new();
            for node in &frontier {
                for edge in graph.edges(node) {
                    if seen.insert(edge.target.clone()) {
                        out.push(Candidate {
                            id: edge.target.clone(),
                            score: 1.0 / (depth as Score + 1.0),
                            kind: CandidateKind::Node,
                            source: Some("traversal".to_owned()),
                        });
                        next.push(edge.target.clone());
                    }
                    if out.len() >= config.limit {
                        break;
                    }
                }
                if out.len() >= config.limit {
                    break;
                }
            }
            if out.len() >= config.limit || next.is_empty() {
                break;
            }
            next.sort();
            frontier = next;
        }
        out.truncate(config.limit);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{EvidenceContent, Metadata};
    use crate::index::{GraphEdge, GraphProjection};

    fn evidence(id: &str, kind: ScoreKind, score: f32) -> Evidence {
        Evidence::new(id, EvidenceContent::Text(id.to_owned()))
            .expect("id")
            .with_score(kind, score)
    }

    fn graph() -> GraphProjection {
        GraphProjection::build(&[
            GraphEdge {
                source: "urn:ex:a".to_owned(),
                predicate: "urn:ex:knows".to_owned(),
                target: "urn:ex:b".to_owned(),
                statement: None,
                graph: None,
            },
            GraphEdge {
                source: "urn:ex:b".to_owned(),
                predicate: "urn:ex:knows".to_owned(),
                target: "urn:ex:c".to_owned(),
                statement: None,
                graph: None,
            },
            GraphEdge {
                source: "urn:ex:d".to_owned(),
                predicate: "urn:ex:knows".to_owned(),
                target: "urn:ex:e".to_owned(),
                statement: None,
                graph: None,
            },
        ])
    }

    #[test]
    fn registry_declares_every_operator_with_io_and_cost() {
        let registry = OperatorRegistry::builtin();
        assert_eq!(registry.list().len(), 8);
        for kind in OperatorKind::ALL {
            let descriptor = registry.get(kind.as_str()).expect("registered");
            assert!(
                !descriptor.inputs.is_empty(),
                "{} declares inputs",
                kind.as_str()
            );
            assert!(!descriptor.outputs.is_empty());
            assert!(!descriptor.preconditions.is_empty());
            assert!(descriptor.deterministic);
            assert!(descriptor.cost.relative > 0.0);
        }
        assert!(registry.require("nope").is_err());
    }

    #[test]
    fn reciprocal_rank_fusion_preserves_raw_signals() {
        let branches = vec![
            FusionBranch {
                name: "vector".to_owned(),
                evidence: EvidenceSet {
                    items: vec![evidence("urn:ev:a", ScoreKind::Similarity, 0.9)],
                    relations: Vec::new(),
                    metadata: Metadata::new(),
                },
            },
            FusionBranch {
                name: "sparql".to_owned(),
                evidence: EvidenceSet {
                    items: vec![
                        evidence("urn:ev:a", ScoreKind::Confidence, 0.5),
                        evidence("urn:ev:b", ScoreKind::Confidence, 0.8),
                    ],
                    relations: Vec::new(),
                    metadata: Metadata::new(),
                },
            },
        ];
        let fused = fuse(branches, &FusionConfig::default()).expect("fuse");
        assert_eq!(fused.items.len(), 2);
        assert_eq!(
            fused.metadata.get("fusion.method").map(String::as_str),
            Some("reciprocalRank")
        );
        let a = fused.get("urn:ev:a").expect("a");
        assert_eq!(a.score_kind, Some(ScoreKind::Relevance));
        assert_eq!(a.raw_scores.len(), 2, "both branch scores are preserved");
        assert!(a
            .raw_scores
            .iter()
            .any(|signal| signal.kind == ScoreKind::Similarity && signal.source == "vector"));
        assert!(a
            .raw_scores
            .iter()
            .any(|signal| signal.kind == ScoreKind::Confidence && signal.source == "sparql"));
        // a appears in both branches, so it outranks b.
        assert_eq!(fused.items[0].id, "urn:ev:a");
    }

    #[test]
    fn fusion_is_deterministic_and_validates_config() {
        let branch = |name: &str| FusionBranch {
            name: name.to_owned(),
            evidence: EvidenceSet {
                items: vec![
                    evidence("urn:ev:b", ScoreKind::Similarity, 0.4),
                    evidence("urn:ev:a", ScoreKind::Similarity, 0.4),
                ],
                relations: Vec::new(),
                metadata: Metadata::new(),
            },
        };
        let rrf = fuse(vec![branch("one"), branch("two")], &FusionConfig::default()).expect("fuse");
        assert_eq!(
            rrf,
            fuse(vec![branch("one"), branch("two")], &FusionConfig::default()).expect("fuse")
        );
        assert_eq!(
            rrf.items[0].id, "urn:ev:b",
            "equal ranks keep branch order under reciprocal rank fusion"
        );

        // Equal weighted scores are genuinely tied, so ordering falls back to ID.
        let tied = FusionConfig {
            strategies: Vec::new(),
            method: FusionMethod::WeightedScore,
            k: 60.0,
        };
        let fused = fuse(vec![branch("one"), branch("two")], &tied).expect("fuse");
        assert_eq!(fused.items[0].id, "urn:ev:a");
        assert_eq!(fused.items[1].id, "urn:ev:b");

        assert!(fuse(Vec::new(), &FusionConfig::default()).is_err());
        let mut bad = FusionConfig::default();
        bad.strategies.push(WeightedRetriever {
            name: "one".to_owned(),
            weight: -1.0,
        });
        assert!(fuse(vec![branch("one")], &bad).is_err());
    }

    #[tokio::test]
    async fn ppr_propagates_from_seeds_only() {
        let ranking = PersonalizedPageRank::default()
            .execute(
                &graph(),
                &[Candidate {
                    id: "urn:ex:a".to_owned(),
                    score: 1.0,
                    kind: CandidateKind::Node,
                    source: None,
                }],
                &AlgorithmConfig::default(),
            )
            .await
            .expect("ppr");
        assert_eq!(ranking[0].id, "urn:ex:a");
        let ids: Vec<&str> = ranking.iter().map(|item| item.id.as_str()).collect();
        assert!(ids.contains(&"urn:ex:b"), "neighbour receives mass");
        assert!(
            !ids.contains(&"urn:ex:d"),
            "disconnected components stay unreached"
        );
        let second = PersonalizedPageRank::default()
            .execute(
                &graph(),
                &[Candidate {
                    id: "urn:ex:a".to_owned(),
                    score: 1.0,
                    kind: CandidateKind::Node,
                    source: None,
                }],
                &AlgorithmConfig::default(),
            )
            .await
            .expect("ppr");
        assert_eq!(ranking, second, "PPR is deterministic");
    }

    #[tokio::test]
    async fn pcst_grows_the_best_margin_subgraph() {
        let seeds = vec![
            Candidate {
                id: "urn:ex:a".to_owned(),
                score: 5.0,
                kind: CandidateKind::Node,
                source: None,
            },
            Candidate {
                id: "urn:ex:c".to_owned(),
                score: 3.0,
                kind: CandidateKind::Node,
                source: None,
            },
        ];
        let selected = PrizeCollectingSteinerTree::default()
            .execute(&graph(), &seeds, &AlgorithmConfig::default())
            .await
            .expect("pcst");
        let ids: Vec<&str> = selected.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids[0], "urn:ex:a", "highest prize seeds the tree");
        assert!(ids.contains(&"urn:ex:c"));
        assert!(ids.contains(&"urn:ex:b"), "bridge node is added");
        assert!(
            !ids.contains(&"urn:ex:d"),
            "disconnected component excluded"
        );
    }

    #[tokio::test]
    async fn bounded_traversal_respects_depth_and_limit() {
        let seeds = vec![Candidate {
            id: "urn:ex:a".to_owned(),
            score: 1.0,
            kind: CandidateKind::Node,
            source: None,
        }];
        let one_hop = BoundedTraversal
            .execute(
                &graph(),
                &seeds,
                &AlgorithmConfig {
                    limit: 10,
                    max_depth: 1,
                },
            )
            .await
            .expect("traversal");
        assert_eq!(one_hop.len(), 2);
        let two_hops = BoundedTraversal
            .execute(
                &graph(),
                &seeds,
                &AlgorithmConfig {
                    limit: 10,
                    max_depth: 2,
                },
            )
            .await
            .expect("traversal");
        assert_eq!(two_hops.len(), 3);
    }
}
