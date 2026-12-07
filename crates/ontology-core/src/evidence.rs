//! Universal evidence model (Phase 6: design §17).
//!
//! Retrieval operates over RDF graphs, chunk collections, trees,
//! communities, tables, and logical expressions. Forcing all of those into
//! triples loses structure, so every retrieval output is an [`EvidenceSet`]
//! of typed structural payloads with stable identity.
//!
//! Identity is an immutable ID pointing at a record, triple, document, or
//! tree node — never a hash of rendered text. Identical lexical triples
//! with different provenance or in different graphs are distinct evidence.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{Quad, StatementId};

/// A retrieval score. Meaning comes from [`ScoreKind`]; raw values from
/// different kinds are never directly compared or overwritten.
pub type Score = f32;

/// A token count used for budget enforcement before any LLM call.
pub type TokenCount = u32;

/// Free-form string metadata attached to evidence and sets.
pub type Metadata = BTreeMap<String, String>;

/// A GraphRAG query request (retrieval input, not a finished prompt).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryRequest {
    /// Stable query identifier.
    pub id: String,
    /// Natural-language question text.
    pub text: String,
    /// Scope and budget constraints.
    #[serde(default)]
    pub constraints: QueryConstraints,
    /// Classified intent, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<QueryIntent>,
}

impl QueryRequest {
    /// Creates a request with default constraints.
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            constraints: QueryConstraints::default(),
            intent: None,
        }
    }

    /// Sets the intent.
    #[must_use]
    pub fn with_intent(mut self, intent: QueryIntent) -> Self {
        self.intent = Some(intent);
        self
    }
}

/// Scope constraints for a query request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueryConstraints {
    /// Maximum evidence items wanted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Restrict to these graph IRIs; empty means resolved scope.
    #[serde(default)]
    pub graphs: Vec<String>,
}

/// Query shape intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueryIntent {
    /// Single-fact lookup.
    Local,
    /// Multi-hop traversal.
    MultiHop,
    /// Aggregation over a region.
    Global,
    /// Aggregation / comparison.
    Analytical,
    /// Structured logical query.
    Logical,
    /// Comparison across entities.
    Comparative,
    /// Open exploration.
    Exploratory,
}

/// A retrieval candidate seed (algorithm input, §18.8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// Seed identifier (node/edge/chunk/document id).
    pub id: String,
    /// Seed score with meaning given by the producing algorithm.
    pub score: Score,
    /// What kind of object the seed points at.
    pub kind: CandidateKind,
    /// Producing operator, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Kinds of retrieval candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CandidateKind {
    /// A graph node.
    Node,
    /// A graph edge.
    Edge,
    /// A document chunk/segment.
    Chunk,
    /// A document.
    Document,
    /// A community.
    Community,
    /// A tree node.
    TreeNode,
    /// A record/row.
    Record,
    /// A logical fact.
    LogicalFact,
}

/// A set of retrieved evidence with relations between items.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EvidenceSet {
    /// Retrieved items.
    #[serde(default)]
    pub items: Vec<Evidence>,
    /// Relations between retrieved items (not the knowledge graph).
    #[serde(default)]
    pub relations: Vec<EvidenceRelation>,
    /// Set-level metadata (operator, run, fusion inputs, ...).
    #[serde(default)]
    pub metadata: Metadata,
}

impl EvidenceSet {
    /// Creates an empty set.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Merges `other` into `self` by evidence ID.
    ///
    /// The first item with an ID wins; later duplicates are dropped so raw
    /// score signals are never overwritten by fusion. Relations dedup by
    /// `(source, target, relation)`. Metadata keeps existing keys and fills
    /// missing ones from `other`.
    pub fn merge(&mut self, other: EvidenceSet) {
        let mut ids: BTreeSet<String> = self.items.iter().map(|item| item.id.clone()).collect();
        for item in other.items {
            if ids.insert(item.id.clone()) {
                self.items.push(item);
            }
        }
        let mut rels: BTreeSet<(String, String, &'static str)> = self
            .relations
            .iter()
            .map(|relation| {
                (
                    relation.source.clone(),
                    relation.target.clone(),
                    relation_label(&relation.relation),
                )
            })
            .collect();
        for relation in other.relations {
            let key = (
                relation.source.clone(),
                relation.target.clone(),
                relation_label(&relation.relation),
            );
            if rels.insert(key) {
                self.relations.push(relation);
            }
        }
        for (key, value) in other.metadata {
            self.metadata.entry(key).or_insert(value);
        }
    }

    /// Merges another set, returning the combined set.
    #[must_use]
    pub fn merged(mut self, other: EvidenceSet) -> Self {
        self.merge(other);
        self
    }

    /// Looks up an item by ID.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Evidence> {
        self.items.iter().find(|item| item.id == id)
    }
}

fn relation_label(relation: &RelationKind) -> &'static str {
    match relation {
        RelationKind::Supports => "supports",
        RelationKind::DerivedFrom => "derivedFrom",
        RelationKind::ConnectedTo => "connectedTo",
        RelationKind::Contains => "contains",
        RelationKind::Summarizes => "summarizes",
        RelationKind::Contradicts => "contradicts",
    }
}

/// One score signal kept beside a fused score.
///
/// Fusion computes a new combined score and never overwrites the branch
/// signals that produced it; each signal keeps its producing branch and its
/// own [`ScoreKind`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredSignal {
    /// Producing operator or fusion branch.
    pub source: String,
    /// What the score means.
    pub kind: ScoreKind,
    /// Raw score value.
    pub score: Score,
}

/// One retrieved item with stable identity, content, score, and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// Stable ID: record, triple statement ID, document, or tree node.
    /// Never a hash of rendered text.
    pub id: String,
    /// Typed structural payload.
    pub content: EvidenceContent,
    /// Score value, if scored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<Score>,
    /// What the score means; always set when `score` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_kind: Option<ScoreKind>,
    /// Raw branch signals preserved through fusion, never overwritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_scores: Vec<ScoredSignal>,
    /// Where the evidence came from.
    #[serde(default)]
    pub provenance: Vec<Provenance>,
    /// Item-level metadata (operator, fusion derivation).
    #[serde(default)]
    pub metadata: Metadata,
}

impl Evidence {
    /// Creates unscored evidence.
    pub fn new(id: impl Into<String>, content: EvidenceContent) -> Result<Self> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(Error::validation("evidence id must not be empty"));
        }
        Ok(Self {
            id,
            content,
            score: None,
            score_kind: None,
            raw_scores: Vec::new(),
            provenance: Vec::new(),
            metadata: Metadata::new(),
        })
    }

    /// Attaches a typed score.
    #[must_use]
    pub fn with_score(mut self, kind: ScoreKind, score: Score) -> Self {
        self.score = Some(score);
        self.score_kind = Some(kind);
        self
    }

    /// Attaches provenance records.
    #[must_use]
    pub fn with_provenance(mut self, provenance: Vec<Provenance>) -> Self {
        self.provenance = provenance;
        self
    }

    /// Returns the stable citation for this item.
    #[must_use]
    pub fn citation(&self) -> Citation {
        Citation {
            evidence_id: self.id.clone(),
            locator: None,
        }
    }
}

/// Typed structural payload of one evidence item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "content", content = "value", rename_all = "camelCase")]
pub enum EvidenceContent {
    /// Plain text (chunk, summary source, verbalization).
    Text(String),
    /// An RDF triple with graph and statement identity preserved.
    Triple(RdfTriple),
    /// A structured record (row, JSON document).
    Record(serde_json::Value),
    /// A hierarchy node (RAPTOR-style).
    TreeNode(TreeNodeView),
    /// A logical form for exact execution.
    LogicalForm(LogicalForm),
    /// A precomputed summary (e.g. community summary).
    Summary(String),
}

/// An RDF triple as evidence: full RDF semantics plus identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RdfTriple {
    /// Subject IRI.
    pub subject: String,
    /// Predicate IRI.
    pub predicate: String,
    /// Object: IRI or lexical form.
    pub object: String,
    /// Named graph IRI, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<String>,
    /// Stable statement ID (see [`StatementId`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
}

impl RdfTriple {
    /// Builds a triple from a stored quad, preserving graph and statement ID.
    pub fn from_quad(quad: &Quad) -> Self {
        Self {
            subject: quad.subject.to_string(),
            predicate: quad.predicate.as_str().to_owned(),
            object: quad.object.to_string(),
            graph: match &quad.graph {
                crate::model::GraphName::Iri(id) => Some(id.as_str().to_owned()),
                _ => None,
            },
            statement: Some(StatementId::of(quad).to_string()),
        }
    }
}

/// A hierarchy node payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeNodeView {
    /// Node identifier.
    pub id: String,
    /// Human label.
    #[serde(default)]
    pub label: String,
    /// Child node IDs.
    #[serde(default)]
    pub children: Vec<String>,
    /// Depth in the tree.
    #[serde(default)]
    pub depth: u32,
}

/// A structured logical form for exact execution (see §19.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "form", content = "value", rename_all = "camelCase")]
pub enum LogicalForm {
    /// Conjunction of conditions.
    And(Vec<LogicalForm>),
    /// Disjunction of conditions.
    Or(Vec<LogicalForm>),
    /// Negation.
    Not(Box<LogicalForm>),
    /// Existential quantification.
    Exists {
        /// Bound variable.
        variable: String,
        /// Condition over the variable.
        condition: Box<LogicalForm>,
    },
    /// A triple pattern.
    TriplePattern(TriplePatternRef),
    /// A comparison between two forms.
    Compare {
        /// Left side.
        left: Box<LogicalForm>,
        /// Operator.
        op: CompareOp,
        /// Right side.
        right: Box<LogicalForm>,
    },
}

/// A triple pattern inside a [`LogicalForm`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriplePatternRef {
    /// Subject (IRI or `?variable`).
    pub subject: String,
    /// Predicate (IRI or `?variable`).
    pub predicate: String,
    /// Object (IRI, literal, or `?variable`).
    pub object: String,
}

/// Comparison operators for [`LogicalForm::Compare`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompareOp {
    /// Equality.
    Eq,
    /// Inequality.
    Ne,
    /// Less than.
    Lt,
    /// Less than or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
}

/// A relation between two retrieved items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceRelation {
    /// Source evidence ID.
    pub source: String,
    /// Target evidence ID.
    pub target: String,
    /// Relation kind.
    pub relation: RelationKind,
}

/// Relations between retrieved items (not the knowledge graph).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RelationKind {
    /// Source evidence supports the target.
    Supports,
    /// Target was derived from the source.
    DerivedFrom,
    /// Graph-adjacent items.
    ConnectedTo,
    /// Container membership (document/chunk, community/member).
    Contains,
    /// Source summarizes the target.
    Summarizes,
    /// Source contradicts the target.
    Contradicts,
}

/// What a score means. Similarity, relevance, propagation, confidence,
/// prize, and cost are not interchangeable; fusion must preserve raw
/// signals instead of overwriting them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScoreKind {
    /// Embedding / lexical similarity.
    Similarity,
    /// Query relevance (cross-encoder, learned scorer).
    Relevance,
    /// Graph propagation score (e.g. PPR).
    Propagation,
    /// Extraction / inference confidence.
    Confidence,
    /// Prize (e.g. PCST node prize).
    Prize,
    /// Cost (e.g. PCST edge cost, retrieval cost).
    Cost,
}

/// Provenance of one evidence item.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    /// Source record ID.
    pub source_id: String,
    /// Document URI, when the evidence came from a document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_uri: Option<String>,
    /// Location within the source (page, offsets, cell, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// IDs this item was derived from.
    #[serde(default)]
    pub derived_from: Vec<String>,
}

/// A stable citation: an evidence ID, never rendered text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Citation {
    /// Cited evidence ID.
    pub evidence_id: String,
    /// Optional locator within the evidence (page, line, cell).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
}

impl Citation {
    /// Creates a citation for an evidence ID.
    pub fn new(evidence_id: impl Into<String>) -> Result<Self> {
        let evidence_id = evidence_id.into();
        if evidence_id.trim().is_empty() {
            return Err(Error::validation("citation evidence id must not be empty"));
        }
        Ok(Self {
            evidence_id,
            locator: None,
        })
    }
}

/// Token usage recorded on a generation run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Prompt tokens consumed.
    #[serde(default)]
    pub prompt_tokens: TokenCount,
    /// Completion tokens produced.
    #[serde(default)]
    pub completion_tokens: TokenCount,
}

/// Views of knowledge objects (see `KnowledgeObject` in `retrieval`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeView {
    /// Node identifier.
    pub id: String,
    /// Labels for display.
    #[serde(default)]
    pub labels: Vec<String>,
    /// String properties.
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
}

/// A graph edge with statement identity preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeView {
    /// Stable statement ID.
    pub id: String,
    /// Source node ID.
    pub source: String,
    /// Predicate IRI.
    pub predicate: String,
    /// Target node ID or lexical form.
    pub target: String,
    /// Named graph IRI, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<String>,
}

/// A chunk/segment view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChunkView {
    /// Chunk identifier.
    pub id: String,
    /// Chunk text.
    #[serde(default)]
    pub text: String,
    /// Parent document ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
}

/// A document view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentView {
    /// Document identifier.
    pub id: String,
    /// Document title.
    #[serde(default)]
    pub title: String,
}

/// A community view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommunityView {
    /// Community identifier.
    pub id: String,
    /// Member IDs.
    #[serde(default)]
    pub members: Vec<String>,
    /// Precomputed summary, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// A derived or asserted fact view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactView {
    /// Fact identifier.
    pub id: String,
    /// Human-readable statement.
    pub statement: String,
    /// Supporting evidence IDs.
    #[serde(default)]
    pub supports: Vec<String>,
    /// Rule or derivation that produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_dedups_by_id_and_keeps_first_scores() {
        let mut first = EvidenceSet {
            items: vec![
                Evidence::new("urn:ev:1", EvidenceContent::Text("a".to_owned()))
                    .expect("id")
                    .with_score(ScoreKind::Similarity, 0.9),
            ],
            relations: vec![EvidenceRelation {
                source: "urn:ev:1".to_owned(),
                target: "urn:ev:2".to_owned(),
                relation: RelationKind::ConnectedTo,
            }],
            metadata: Metadata::from([("operator".to_owned(), "vector".to_owned())]),
        };
        let second = EvidenceSet {
            items: vec![
                Evidence::new("urn:ev:1", EvidenceContent::Text("a-changed".to_owned()))
                    .expect("id")
                    .with_score(ScoreKind::Relevance, 0.1),
                Evidence::new("urn:ev:2", EvidenceContent::Text("b".to_owned()))
                    .expect("id")
                    .with_score(ScoreKind::Similarity, 0.5),
            ],
            relations: vec![EvidenceRelation {
                source: "urn:ev:1".to_owned(),
                target: "urn:ev:2".to_owned(),
                relation: RelationKind::ConnectedTo,
            }],
            metadata: Metadata::from([
                ("operator".to_owned(), "lexical".to_owned()),
                ("run".to_owned(), "r1".to_owned()),
            ]),
        };
        first.merge(second);
        assert_eq!(first.items.len(), 2);
        let kept = first.get("urn:ev:1").expect("kept");
        assert_eq!(kept.content, EvidenceContent::Text("a".to_owned()));
        assert_eq!(kept.score_kind, Some(ScoreKind::Similarity));
        assert_eq!(first.relations.len(), 1);
        assert_eq!(
            first.metadata.get("operator").map(String::as_str),
            Some("vector")
        );
        assert_eq!(first.metadata.get("run").map(String::as_str), Some("r1"));
    }

    #[test]
    fn triple_preserves_statement_id() {
        let quad = Quad::new(
            crate::model::Term::Iri(crate::id::Id::new("urn:ex:s").expect("iri")),
            crate::id::Id::new("urn:ex:p").expect("iri"),
            crate::model::Term::Iri(crate::id::Id::new("urn:ex:o").expect("iri")),
        );
        let triple = RdfTriple::from_quad(&quad);
        assert_eq!(
            triple.statement.as_deref(),
            Some(StatementId::of(&quad).to_string()).as_deref()
        );
    }

    #[test]
    fn citations_point_at_ids_not_text() {
        let evidence =
            Evidence::new("urn:ev:9", EvidenceContent::Text("rendered".to_owned())).expect("id");
        assert_eq!(evidence.citation().evidence_id, "urn:ev:9");
        assert!(Citation::new("").is_err());
    }
}
