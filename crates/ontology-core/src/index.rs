//! Indexing projections (Phase 7: design §16).
//!
//! The ontology and instance database stay canonical; each retrieval
//! algorithm gets a derived projection instead of re-extraction. Projections
//! built here are deterministic: the same input set always produces the same
//! records and the same content fingerprint, so rebuilds are comparable.
//!
//! Implemented projections: lexical (built-in BM25 over labels and literal
//! text), graph adjacency, community (deterministic connected components),
//! tree (RAPTOR-style recursive clustering), and vector (through the
//! [`VectorIndex`] trait). The catalogue also names the chunk-graph, passage,
//! temporal, and provenance projections; building those reports
//! [`Error::Unsupported`] rather than returning a half-built index.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::evidence::{CommunityView, EdgeView, NodeView, TreeNodeView};
use crate::id::Id;
use crate::retrieval::GraphView;
use crate::semantic::{SimilarityMetric, VectorIndex, VectorMatch, VectorRecord};

/// A derived projection of canonical knowledge (§16.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectionKind {
    /// Embeddings plus stable IDs, searched through [`VectorIndex`].
    Vector,
    /// Built-in BM25 over labels and literal text.
    Lexical,
    /// Compact adjacency for traversal, PPR, and shortest paths.
    Graph,
    /// Community membership (deterministic connected components).
    Community,
    /// RAPTOR-style recursive clusters with summaries.
    Tree,
    /// Chunk nodes plus entity links (not built in this phase).
    ChunkGraph,
    /// Passages linked to entities (not built in this phase).
    PassageLink,
    /// Valid/observation time indexes (not built in this phase).
    Temporal,
    /// Derivation edges for support tracing (not built in this phase).
    Provenance,
}

impl ProjectionKind {
    /// Every projection named by the design catalogue.
    pub const ALL: [Self; 9] = [
        Self::Vector,
        Self::Lexical,
        Self::Graph,
        Self::Community,
        Self::Tree,
        Self::ChunkGraph,
        Self::PassageLink,
        Self::Temporal,
        Self::Provenance,
    ];

    /// Stable storage name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vector => "vector",
            Self::Lexical => "lexical",
            Self::Graph => "graph",
            Self::Community => "community",
            Self::Tree => "tree",
            Self::ChunkGraph => "chunkGraph",
            Self::PassageLink => "passageLink",
            Self::Temporal => "temporal",
            Self::Provenance => "provenance",
        }
    }

    /// Parses a storage name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Whether this phase builds the projection.
    #[must_use]
    pub const fn is_built(self) -> bool {
        matches!(
            self,
            Self::Vector | Self::Lexical | Self::Graph | Self::Community | Self::Tree
        )
    }
}

/// One input record for a projection: a subject with its text and labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexItem {
    /// Subject IRI.
    pub id: Id,
    /// Literal text collected from the subject's statements.
    #[serde(default)]
    pub text: String,
    /// Labels used for lexical matching.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Graph the subject was read from, when scoped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<Id>,
}

impl IndexItem {
    /// Creates an item with text and no labels.
    #[must_use]
    pub fn new(id: Id, text: impl Into<String>) -> Self {
        Self {
            id,
            text: text.into(),
            labels: Vec::new(),
            graph: None,
        }
    }

    /// Attaches labels.
    #[must_use]
    pub fn with_labels(mut self, labels: Vec<String>) -> Self {
        self.labels = labels;
        self
    }

    /// Attaches the source graph.
    #[must_use]
    pub fn with_graph(mut self, graph: Id) -> Self {
        self.graph = Some(graph);
        self
    }

    /// All searchable text for this item.
    #[must_use]
    pub fn searchable(&self) -> String {
        let mut parts = vec![self.text.clone()];
        parts.extend(self.labels.iter().cloned());
        parts.join(" ")
    }
}

/// Lifecycle state of a projection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IndexStatus {
    /// Built from current inputs.
    #[default]
    Built,
    /// A dependency changed; rebuild before trusting the records.
    Stale,
}

/// A projection's identity and provenance, without its records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDescriptor {
    /// Stable projection IRI (deterministic for kind + scope).
    pub id: Id,
    /// Projection kind.
    pub projection: ProjectionKind,
    /// Graph scope, when the projection covers one graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_graph: Option<Id>,
    /// Number of indexed records.
    pub records: usize,
    /// Content fingerprint of the inputs; identical inputs give equal values.
    pub fingerprint: String,
    /// Projections this one was derived from.
    #[serde(default)]
    pub dependencies: Vec<Id>,
    /// Lifecycle state.
    #[serde(default)]
    pub status: IndexStatus,
    /// When the projection was built.
    pub built_at: DateTime<Utc>,
}

impl IndexDescriptor {
    /// Returns the deterministic projection IRI for a kind and scope.
    ///
    /// Rebuilding the same kind over the same scope replaces the descriptor
    /// instead of accumulating duplicates.
    pub fn id_for(projection: ProjectionKind, source_graph: Option<&Id>) -> Result<Id> {
        let scope = source_graph.map_or_else(|| "all".to_owned(), |id| id.to_string());
        let digest = hex(&format!("{}|{scope}", projection.as_str()));
        Id::new(format!("urn:onto:index:{}:{digest}", projection.as_str()))
    }
}

/// One directed graph edge in a graph projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    /// Source node IRI or lexical form.
    pub source: String,
    /// Predicate IRI.
    pub predicate: String,
    /// Target node IRI or lexical form.
    pub target: String,
    /// Stable statement ID, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    /// Graph IRI, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<String>,
}

/// A document in the lexical projection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LexicalDoc {
    tokens: Vec<String>,
    length: usize,
}

/// One lexical hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LexicalHit {
    /// Matching item IRI.
    pub id: String,
    /// BM25 score (higher is better).
    pub score: f64,
}

/// Built-in lexical projection: BM25 over labels and literal text.
///
/// Deterministic: tokenization and scoring use no external state, and ties
/// break by item IRI.
#[derive(Debug, Clone, Default)]
pub struct LexicalProjection {
    docs: BTreeMap<String, LexicalDoc>,
    postings: BTreeMap<String, BTreeSet<String>>,
    total_length: usize,
}

/// BM25 term saturation.
const BM25_K1: f64 = 1.2;
/// BM25 length normalization.
const BM25_B: f64 = 0.75;

impl LexicalProjection {
    /// Builds the projection from items (sorted internally by IRI).
    #[must_use]
    pub fn build(items: &[IndexItem]) -> Self {
        let mut sorted: Vec<&IndexItem> = items.iter().collect();
        sorted.sort_by(|left, right| left.id.cmp(&right.id));
        let mut docs = BTreeMap::new();
        let mut postings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut total_length = 0;
        for item in sorted {
            let tokens = tokenize(&item.searchable());
            total_length += tokens.len();
            for token in &tokens {
                postings
                    .entry(token.clone())
                    .or_default()
                    .insert(item.id.to_string());
            }
            docs.insert(
                item.id.to_string(),
                LexicalDoc {
                    length: tokens.len(),
                    tokens,
                },
            );
        }
        Self {
            docs,
            postings,
            total_length,
        }
    }

    /// Number of indexed documents.
    #[must_use]
    pub fn len(&self) -> usize {
        self.docs.len()
    }

    /// Whether no documents are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Searches with OR semantics over the query terms.
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> Vec<LexicalHit> {
        if limit == 0 || self.docs.is_empty() {
            return Vec::new();
        }
        let terms = tokenize(query);
        let average = self.total_length as f64 / self.docs.len() as f64;
        let document_count = self.docs.len() as f64;
        let mut scores: BTreeMap<String, f64> = BTreeMap::new();
        for term in terms {
            let Some(holders) = self.postings.get(&term) else {
                continue;
            };
            let frequency = holders.len() as f64;
            let idf = (1.0 + (document_count - frequency + 0.5) / (frequency + 0.5)).ln();
            for id in holders {
                let Some(doc) = self.docs.get(id) else {
                    continue;
                };
                let occurrences = doc.tokens.iter().filter(|token| **token == term).count() as f64;
                if occurrences == 0.0 {
                    continue;
                }
                let length = doc.length as f64;
                let norm = 1.0 - BM25_B + BM25_B * (length / average.max(1.0));
                let weight = idf * (occurrences * (BM25_K1 + 1.0)) / (occurrences + BM25_K1 * norm);
                *scores.entry(id.clone()).or_insert(0.0) += weight;
            }
        }
        let mut hits: Vec<LexicalHit> = scores
            .into_iter()
            .map(|(id, score)| LexicalHit { id, score })
            .collect();
        hits.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.id.cmp(&right.id))
        });
        hits.truncate(limit);
        hits
    }
}

/// Graph adjacency projection for traversal, PPR, and path algorithms.
#[derive(Debug, Clone, Default)]
pub struct GraphProjection {
    nodes: BTreeSet<String>,
    adjacency: BTreeMap<String, Vec<GraphEdge>>,
    edge_count: usize,
}

impl GraphProjection {
    /// Builds adjacency from edges; edge order is deterministic.
    #[must_use]
    pub fn build(edges: &[GraphEdge]) -> Self {
        let mut sorted: Vec<GraphEdge> = edges.to_vec();
        sorted.sort_by(|left, right| {
            (&left.source, &left.predicate, &left.target, &left.statement).cmp(&(
                &right.source,
                &right.predicate,
                &right.target,
                &right.statement,
            ))
        });
        let mut nodes = BTreeSet::new();
        let mut adjacency: BTreeMap<String, Vec<GraphEdge>> = BTreeMap::new();
        let mut edge_count = 0;
        for edge in sorted {
            nodes.insert(edge.source.clone());
            nodes.insert(edge.target.clone());
            adjacency.entry(edge.source.clone()).or_default().push(edge);
            edge_count += 1;
        }
        Self {
            nodes,
            adjacency,
            edge_count,
        }
    }

    /// Outgoing edges of a node, in deterministic order.
    #[must_use]
    pub fn neighbors(&self, node: &str) -> &[GraphEdge] {
        self.adjacency.get(node).map_or(&[], Vec::as_slice)
    }

    /// Number of distinct nodes.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Number of edges.
    #[must_use]
    pub fn edge_count(&self) -> usize {
        self.edge_count
    }

    /// Every node IRI, in sorted order.
    pub fn nodes(&self) -> impl Iterator<Item = &String> {
        self.nodes.iter()
    }

    /// Whether a node exists.
    #[must_use]
    pub fn contains(&self, node: &str) -> bool {
        self.nodes.contains(node)
    }
}

impl GraphView for GraphProjection {
    fn nodes(&self) -> Box<dyn Iterator<Item = NodeView> + '_> {
        Box::new(self.nodes.iter().map(|id| NodeView {
            id: id.clone(),
            labels: Vec::new(),
            properties: BTreeMap::new(),
        }))
    }

    fn edges(&self, node: &str) -> Box<dyn Iterator<Item = EdgeView> + '_> {
        Box::new(self.neighbors(node).iter().map(|edge| EdgeView {
            id:
                edge.statement.clone().unwrap_or_else(|| {
                    format!("{}|{}|{}", edge.source, edge.predicate, edge.target)
                }),
            source: edge.source.clone(),
            predicate: edge.predicate.clone(),
            target: edge.target.clone(),
            graph: edge.graph.clone(),
        }))
    }
}

/// Community projection: deterministic connected components of the undirected
/// graph. Communities are DAG-safe and never merge two components implicitly.
#[derive(Debug, Clone, Default)]
pub struct CommunityProjection {
    communities: Vec<CommunityView>,
    membership: BTreeMap<String, String>,
}

impl CommunityProjection {
    /// Builds communities from graph adjacency.
    ///
    /// Each connected component becomes one community whose IRI is derived
    /// from its member IRIs, so rebuilds over the same graph are identical
    /// regardless of insertion order.
    #[must_use]
    pub fn build(graph: &GraphProjection) -> Self {
        let mut adjacency: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for node in graph.nodes() {
            adjacency.entry(node.as_str()).or_default();
        }
        for node in graph.nodes() {
            for edge in graph.neighbors(node) {
                if let Some(target) = graph.nodes().find(|candidate| **candidate == edge.target) {
                    adjacency
                        .entry(node.as_str())
                        .or_default()
                        .insert(target.as_str());
                    adjacency
                        .entry(target.as_str())
                        .or_default()
                        .insert(node.as_str());
                }
            }
        }

        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut components: Vec<Vec<String>> = Vec::new();
        for start in graph.nodes() {
            if !seen.insert(start.as_str()) {
                continue;
            }
            let mut members = Vec::new();
            let mut stack = vec![start.as_str()];
            while let Some(node) = stack.pop() {
                members.push(node.to_owned());
                if let Some(neighbors) = adjacency.get(node) {
                    for neighbor in neighbors.iter().rev() {
                        if seen.insert(neighbor) {
                            stack.push(neighbor);
                        }
                    }
                }
            }
            members.sort();
            components.push(members);
        }

        let mut communities: Vec<CommunityView> = components
            .into_iter()
            .map(|members| {
                let digest = hex(&members.join("\n"));
                CommunityView {
                    id: format!("urn:onto:community:{digest}"),
                    members,
                    summary: None,
                }
            })
            .collect();
        communities.sort_by(|left, right| left.id.cmp(&right.id));

        let mut membership = BTreeMap::new();
        for community in &communities {
            for member in &community.members {
                membership.insert(member.clone(), community.id.clone());
            }
        }
        Self {
            communities,
            membership,
        }
    }

    /// Every community, sorted by IRI.
    #[must_use]
    pub fn communities(&self) -> &[CommunityView] {
        &self.communities
    }

    /// Community containing `node`, when any.
    #[must_use]
    pub fn community_of(&self, node: &str) -> Option<&str> {
        self.membership.get(node).map(String::as_str)
    }

    /// Number of communities.
    #[must_use]
    pub fn len(&self) -> usize {
        self.communities.len()
    }

    /// Whether the projection holds no communities.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.communities.is_empty()
    }
}

/// Tree projection: RAPTOR-style recursive clustering over sorted items.
///
/// Leaves are the items; parents group children in fixed-size clusters and are
/// named from their child IRIs, so the same items always produce the same tree.
#[derive(Debug, Clone, Default)]
pub struct TreeProjection {
    nodes: Vec<TreeNodeView>,
    roots: Vec<String>,
}

impl TreeProjection {
    /// Builds the tree with the given fan-out (minimum two).
    #[must_use]
    pub fn build(items: &[IndexItem], fanout: usize) -> Self {
        let fanout = fanout.max(2);
        let mut sorted: Vec<&IndexItem> = items.iter().collect();
        sorted.sort_by(|left, right| left.id.cmp(&right.id));

        let mut nodes: BTreeMap<String, TreeNodeView> = BTreeMap::new();
        let mut level: Vec<String> = sorted
            .iter()
            .map(|item| {
                let id = item.id.to_string();
                nodes.insert(
                    id.clone(),
                    TreeNodeView {
                        id: id.clone(),
                        label: if item.labels.is_empty() {
                            id.clone()
                        } else {
                            item.labels.join(", ")
                        },
                        children: Vec::new(),
                        depth: 0,
                    },
                );
                id
            })
            .collect();

        let mut depth = 1;
        while level.len() > 1 {
            let mut next = Vec::new();
            for chunk in level.chunks(fanout) {
                let digest = hex(&chunk.join("\n"));
                let id = format!("urn:onto:tree:{depth}:{digest}");
                nodes.insert(
                    id.clone(),
                    TreeNodeView {
                        id: id.clone(),
                        label: format!("cluster of {}", chunk.len()),
                        children: chunk.to_vec(),
                        depth,
                    },
                );
                next.push(id);
            }
            level = next;
            depth += 1;
        }

        let roots = level;
        let mut values: Vec<TreeNodeView> = nodes.into_values().collect();
        values.sort_by(|left, right| left.id.cmp(&right.id));
        Self {
            nodes: values,
            roots,
        }
    }

    /// Every node, sorted by IRI.
    #[must_use]
    pub fn nodes(&self) -> &[TreeNodeView] {
        &self.nodes
    }

    /// Looks up one node.
    #[must_use]
    pub fn node(&self, id: &str) -> Option<&TreeNodeView> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Root node IRIs.
    #[must_use]
    pub fn roots(&self) -> &[String] {
        &self.roots
    }
}

/// Vector projection: embeddings stored in a pluggable [`VectorIndex`].
///
/// Only metadata lives in RDF elsewhere; vectors never serialize as literals.
pub struct VectorProjection {
    index: Arc<dyn VectorIndex>,
}

impl VectorProjection {
    /// Wraps a vector index.
    pub fn new(index: Arc<dyn VectorIndex>) -> Self {
        Self { index }
    }

    /// Inserts or replaces records.
    ///
    /// # Errors
    ///
    /// Propagates index failures.
    pub async fn upsert(&self, records: &[VectorRecord]) -> Result<()> {
        self.index.upsert(records).await
    }

    /// Searches by vector with cosine similarity.
    ///
    /// # Errors
    ///
    /// Propagates index failures.
    pub async fn search(&self, vector: &[f32], limit: usize) -> Result<Vec<VectorMatch>> {
        self.index
            .search(vector, limit, None, SimilarityMetric::Cosine)
            .await
    }

    /// Deletes records by identifier.
    ///
    /// # Errors
    ///
    /// Propagates index failures.
    pub async fn delete(&self, ids: &[Id]) -> Result<usize> {
        self.index.delete(ids).await
    }
}

/// In-memory catalogue of projection descriptors.
///
/// Invalidation is dependency-directed: invalidating a projection marks it and
/// its transitive dependents stale, never the whole catalogue.
#[derive(Debug, Clone, Default)]
pub struct ProjectionCatalog {
    entries: BTreeMap<String, IndexDescriptor>,
}

impl ProjectionCatalog {
    /// Creates an empty catalogue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a descriptor.
    pub fn register(&mut self, descriptor: IndexDescriptor) {
        self.entries.insert(descriptor.id.to_string(), descriptor);
    }

    /// Looks up a descriptor.
    #[must_use]
    pub fn get(&self, id: &Id) -> Option<&IndexDescriptor> {
        self.entries.get(id.as_str())
    }

    /// Every descriptor, sorted by IRI.
    #[must_use]
    pub fn list(&self) -> Vec<&IndexDescriptor> {
        self.entries.values().collect()
    }

    /// Removes a descriptor.
    pub fn remove(&mut self, id: &Id) -> bool {
        self.entries.remove(id.as_str()).is_some()
    }

    /// Marks `id` and every transitive dependent stale.
    ///
    /// Returns the IRIs whose status changed, sorted; a descriptor that was
    /// already stale is not reported again.
    pub fn invalidate(&mut self, id: &Id) -> Vec<Id> {
        let mut affected: BTreeSet<String> = BTreeSet::new();
        let mut queue = vec![id.to_string()];
        while let Some(current) = queue.pop() {
            if !affected.insert(current.clone()) {
                continue;
            }
            for (key, descriptor) in &self.entries {
                if descriptor
                    .dependencies
                    .iter()
                    .any(|dependency| dependency.as_str() == current)
                {
                    queue.push(key.clone());
                }
            }
        }
        let mut changed = Vec::new();
        for key in affected {
            if let Some(descriptor) = self.entries.get_mut(&key) {
                if descriptor.status == IndexStatus::Built {
                    descriptor.status = IndexStatus::Stale;
                    if let Ok(id) = Id::new(key) {
                        changed.push(id);
                    }
                }
            }
        }
        changed.sort();
        changed
    }
}

/// A built projection plus its descriptor, handed to retrieval operators.
#[derive(Debug, Clone)]
pub struct IndexSnapshot {
    /// Descriptor for the projection.
    pub descriptor: IndexDescriptor,
    /// Lexical records, when this is a lexical projection.
    pub lexical: Option<LexicalProjection>,
    /// Graph adjacency, when this is a graph projection.
    pub graph: Option<GraphProjection>,
    /// Communities, when this is a community projection.
    pub community: Option<CommunityProjection>,
    /// Tree nodes, when this is a tree projection.
    pub tree: Option<TreeProjection>,
}

/// Lowercase, split on non-alphanumeric characters.
#[must_use]
pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Hex SHA-256 of a string.
#[must_use]
pub fn hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Content fingerprint of projection inputs.
///
/// The value depends only on the sorted records, never on insertion order or
/// timestamps, so a deterministic rebuild reproduces it exactly.
#[must_use]
pub fn fingerprint(records: &[String]) -> String {
    let mut sorted = records.to_vec();
    sorted.sort();
    hex(&sorted.join("\n"))
}

/// Builds the deterministic fingerprint of `items`.
#[must_use]
pub fn items_fingerprint(items: &[IndexItem]) -> String {
    let records: Vec<String> = items
        .iter()
        .map(|item| format!("{}\u{1f}{}", item.id.as_str(), item.searchable()))
        .collect();
    fingerprint(&records)
}

/// Builds the deterministic fingerprint of graph edges.
#[must_use]
pub fn edges_fingerprint(edges: &[GraphEdge]) -> String {
    let records: Vec<String> = edges
        .iter()
        .map(|edge| {
            format!(
                "{}\u{1f}{}\u{1f}{}",
                edge.source, edge.predicate, edge.target
            )
        })
        .collect();
    fingerprint(&records)
}

/// Rejects a projection this phase cannot build.
///
/// # Errors
///
/// Returns [`Error::Unsupported`] naming the projection.
pub fn ensure_supported(projection: ProjectionKind) -> Result<()> {
    if projection.is_built() {
        Ok(())
    } else {
        Err(Error::Unsupported {
            operation: format!("building the {} projection", projection.as_str()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> Id {
        Id::new(format!("urn:example:{value}")).expect("test IRI")
    }

    fn items() -> Vec<IndexItem> {
        vec![
            IndexItem::new(id("acme"), "Acme Corporation manufactures widgets")
                .with_labels(vec!["Acme".to_owned()]),
            IndexItem::new(id("globex"), "Globex sells consulting services"),
            IndexItem::new(id("widget"), "A widget is a manufactured product"),
        ]
    }

    #[test]
    fn lexical_search_ranks_matching_documents() {
        let projection = LexicalProjection::build(&items());
        let hits = projection.search("corporation product", 5);
        assert_eq!(hits.len(), 2, "OR semantics over the query terms");
        assert!(hits.iter().any(|hit| hit.id.ends_with("acme")));
        assert!(hits.iter().any(|hit| hit.id.ends_with("widget")));
        assert!(hits.iter().all(|hit| !hit.id.ends_with("globex")));
        // Label boosts the entity that carries the label.
        let labelled = projection.search("Acme", 1);
        assert_eq!(labelled.len(), 1);
        assert!(labelled[0].id.ends_with("acme"));
        assert!(projection.search("unrelated", 5).is_empty());
    }

    #[test]
    fn lexical_build_is_order_independent() {
        let mut shuffled = items();
        shuffled.reverse();
        assert_eq!(
            items_fingerprint(&items()),
            items_fingerprint(&shuffled),
            "fingerprints ignore insertion order"
        );
        assert_eq!(
            LexicalProjection::build(&items()).search("widget", 3),
            LexicalProjection::build(&shuffled).search("widget", 3)
        );
    }

    #[test]
    fn graph_projection_keeps_statement_ids_and_is_deterministic() {
        let edges = vec![
            GraphEdge {
                source: "urn:example:acme".to_owned(),
                predicate: "urn:example:manufactures".to_owned(),
                target: "urn:example:widget".to_owned(),
                statement: Some("urn:onto:statement:1".to_owned()),
                graph: Some("urn:onto:data:asserted".to_owned()),
            },
            GraphEdge {
                source: "urn:example:widget".to_owned(),
                predicate: "urn:example:kind".to_owned(),
                target: "Product".to_owned(),
                statement: None,
                graph: None,
            },
        ];
        let first = GraphProjection::build(&edges);
        let second = GraphProjection::build(&edges);
        assert_eq!(first.node_count(), second.node_count());
        assert_eq!(first.edge_count(), 2);
        let edges_out = first.edges("urn:example:acme").collect::<Vec<_>>();
        assert_eq!(edges_out[0].id, "urn:onto:statement:1");
        let view_nodes = first.nodes().count();
        assert_eq!(view_nodes, first.node_count());
    }

    #[test]
    fn communities_are_connected_components_with_stable_iris() {
        let graph = GraphProjection::build(&[
            GraphEdge {
                source: "urn:example:a".to_owned(),
                predicate: "urn:example:p".to_owned(),
                target: "urn:example:b".to_owned(),
                statement: None,
                graph: None,
            },
            GraphEdge {
                source: "urn:example:c".to_owned(),
                predicate: "urn:example:p".to_owned(),
                target: "urn:example:d".to_owned(),
                statement: None,
                graph: None,
            },
        ]);
        let first = CommunityProjection::build(&graph);
        let second = CommunityProjection::build(&graph);
        assert_eq!(first.len(), 2);
        assert_eq!(first.communities(), second.communities());
        assert_eq!(
            first.community_of("urn:example:a"),
            first.community_of("urn:example:b")
        );
        assert_ne!(
            first.community_of("urn:example:a"),
            first.community_of("urn:example:c")
        );
    }

    #[test]
    fn tree_clusters_items_deterministically() {
        let first = TreeProjection::build(&items(), 2);
        let second = TreeProjection::build(&items(), 2);
        assert_eq!(first.nodes(), second.nodes());
        assert_eq!(first.roots(), second.roots());
        assert_eq!(first.roots().len(), 1, "single root for any input size");
        // Leaves keep their original IRIs.
        assert!(first.node("urn:example:acme").is_some());
    }

    #[test]
    fn invalidation_is_dependency_directed() {
        let mut catalog = ProjectionCatalog::new();
        let graph_id = IndexDescriptor::id_for(ProjectionKind::Graph, None).expect("id");
        let community_id = IndexDescriptor::id_for(ProjectionKind::Community, None).expect("id");
        let lexical_id = IndexDescriptor::id_for(ProjectionKind::Lexical, None).expect("id");
        for (id, projection, dependencies) in [
            (graph_id.clone(), ProjectionKind::Graph, Vec::new()),
            (
                community_id.clone(),
                ProjectionKind::Community,
                vec![graph_id.clone()],
            ),
            (lexical_id.clone(), ProjectionKind::Lexical, Vec::new()),
        ] {
            catalog.register(IndexDescriptor {
                id,
                projection,
                source_graph: None,
                records: 1,
                fingerprint: "f".to_owned(),
                dependencies,
                status: IndexStatus::Built,
                built_at: Utc::now(),
            });
        }
        let changed = catalog.invalidate(&graph_id);
        assert_eq!(changed.len(), 2);
        assert!(changed.contains(&community_id));
        assert_eq!(
            catalog.get(&lexical_id).expect("lexical").status,
            IndexStatus::Built,
            "unrelated projections are untouched"
        );
        assert!(catalog.invalidate(&graph_id).is_empty(), "already stale");
    }

    #[test]
    fn unsupported_projections_fail_loudly() {
        assert!(ensure_supported(ProjectionKind::Temporal).is_err());
        assert!(ensure_supported(ProjectionKind::Vector).is_ok());
    }
}
