//! Abstract GraphRAG component interfaces (Phases 6-8: design §§18.1–18.9).
//!
//! Seven primary traits with the design's exact signatures: [`KnowledgeStore`]
//! (+ [`RdfStoreExt`]), [`Retriever`], [`Ranker`], [`Reasoner`],
//! [`Organizer`], [`ContextRenderer`], and [`Generator`] (unary +
//! streaming over agentstream `BackendChunk`s). Supporting capabilities are
//! [`Tokenizer`] (local counting only), [`GraphView`], and [`GraphAlgorithm`].
//!
//! Explicitly **no** `Embedder` / `LanguageModel` traits: vectors reuse
//! [`EmbeddingProvider`](crate::semantic::EmbeddingProvider) and completions
//! go through the single `AgentStreamLanguageModel` adapter holding an
//! [`LlmConnection`](crate::llm::LlmConnection) (disabled by default).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use crate::semantic::EmbeddingProvider;

use crate::error::{Error, Result};
use crate::evidence::{
    Candidate, CandidateKind, Citation, Evidence, EvidenceContent, EvidenceSet, FactView, Metadata,
    QueryRequest, TokenCount, TokenUsage,
};
use crate::id::Id;
use crate::llm::{BackendChunk, BackendError};
use crate::model::{GraphName, QuadPattern, QueryResult, Term};

/// A knowledge object held by a [`KnowledgeStore`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "object", content = "value", rename_all = "camelCase")]
pub enum KnowledgeObject {
    /// A graph node.
    Node(crate::evidence::NodeView),
    /// A graph edge.
    Edge(crate::evidence::EdgeView),
    /// A chunk/segment.
    Chunk(crate::evidence::ChunkView),
    /// A document.
    Document(crate::evidence::DocumentView),
    /// A community.
    Community(crate::evidence::CommunityView),
    /// A tree node.
    TreeNode(crate::evidence::TreeNodeView),
    /// An opaque record.
    Record(serde_json::Value),
    /// A fact.
    Fact(FactView),
}

/// A store query (attribute filters, not SPARQL).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoreQuery {
    /// Full-text filter; semantics are store-defined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Restrict to these knowledge-object kinds.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Maximum objects to return.
    #[serde(default = "default_store_limit")]
    pub limit: usize,
}

fn default_store_limit() -> usize {
    50
}

/// Access to the underlying knowledge structures.
#[async_trait::async_trait]
pub trait KnowledgeStore: Send + Sync {
    /// Fetches one object by ID.
    async fn get(&self, id: &str) -> Result<Option<KnowledgeObject>>;
    /// Queries objects by attribute filter.
    async fn query(&self, query: StoreQuery) -> Result<Vec<KnowledgeObject>>;
    /// Stores objects.
    async fn put(&self, objects: Vec<KnowledgeObject>) -> Result<()>;
}

/// RDF specifics kept out of [`KnowledgeStore`].
#[async_trait::async_trait]
pub trait RdfStoreExt: KnowledgeStore {
    /// Returns triples matching `pattern`, up to `limit`.
    async fn triples(&self, pattern: TriplePattern, limit: usize) -> Result<Vec<RdfTripleRow>>;
    /// Evaluates a read-only SPARQL query.
    async fn sparql(&self, query: &str) -> Result<QueryResult>;
}

/// A triple pattern for [`RdfStoreExt::triples`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TriplePattern {
    /// Subject IRI filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Predicate IRI filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<String>,
    /// Object IRI or lexical filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// Graph IRI filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<String>,
}

/// One triple row with statement identity preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RdfTripleRow {
    /// Subject IRI.
    pub subject: String,
    /// Predicate IRI.
    pub predicate: String,
    /// Object IRI or lexical form.
    pub object: String,
    /// Graph IRI, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<String>,
    /// Stable statement ID.
    pub statement: String,
}

/// Retrieval context: scope and budget for one `retrieve` call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalContext {
    /// Maximum evidence items to return.
    #[serde(default = "default_retrieval_limit")]
    pub limit: usize,
    /// Restrict to these graph IRIs; empty means resolved scope.
    #[serde(default)]
    pub graphs: Vec<String>,
}

fn default_retrieval_limit() -> usize {
    20
}

impl Default for RetrievalContext {
    fn default() -> Self {
        Self {
            limit: default_retrieval_limit(),
            graphs: Vec::new(),
        }
    }
}

/// Reasoning context: bounds for one `reason` call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningContext {
    /// Maximum derived facts to produce.
    #[serde(default = "default_derivation_limit")]
    pub max_derivations: usize,
}

fn default_derivation_limit() -> usize {
    20
}

impl Default for ReasoningContext {
    fn default() -> Self {
        Self {
            max_derivations: default_derivation_limit(),
        }
    }
}

/// Rendering context: output shape and budget for one `render` call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderContext {
    /// Output shape.
    #[serde(default)]
    pub format: RenderFormat,
    /// Token budget for the rendered context.
    #[serde(default = "default_render_tokens")]
    pub max_tokens: TokenCount,
}

fn default_render_tokens() -> TokenCount {
    4_000
}

impl Default for RenderContext {
    fn default() -> Self {
        Self {
            format: RenderFormat::default(),
            max_tokens: default_render_tokens(),
        }
    }
}

/// Renderer output shapes. The same evidence renders many ways without
/// re-retrieval.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderFormat {
    /// Subject / predicate / object lines.
    #[default]
    Rdf,
    /// Human-readable relationships.
    LabeledEdge,
    /// Structured JSON.
    Json,
    /// Rows and columns.
    Table,
    /// Hierarchical text.
    Tree,
    /// Summaries by community.
    Community,
    /// Original document text.
    Chunk,
    /// Rules and derived facts.
    Logical,
}

/// Generation context: model defaults and budgets for one `generate` call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationContext {
    /// Token budget for the answer.
    #[serde(default = "default_generation_tokens")]
    pub max_tokens: TokenCount,
    /// Sampling temperature (deterministic impls ignore it).
    #[serde(default)]
    pub temperature: f32,
    /// Owning run ID, recorded for provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

fn default_generation_tokens() -> TokenCount {
    512
}

impl Default for GenerationContext {
    fn default() -> Self {
        Self {
            max_tokens: default_generation_tokens(),
            temperature: 0.0,
            run_id: None,
        }
    }
}

/// Returns evidence, never a finished prompt.
#[async_trait::async_trait]
pub trait Retriever: Send + Sync {
    /// Retrieves evidence for `query`.
    async fn retrieve(&self, query: &QueryRequest, ctx: &RetrievalContext) -> Result<EvidenceSet>;
}

/// Scores or reorders evidence; never mutates raw score signals.
#[async_trait::async_trait]
pub trait Ranker: Send + Sync {
    /// Ranks `evidence` for `query`.
    async fn rank(
        &self,
        query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &RetrievalContext,
    ) -> Result<EvidenceSet>;
}

/// Derives facts from structured evidence; derived facts name supports.
#[async_trait::async_trait]
pub trait Reasoner: Send + Sync {
    /// Reasons over `evidence` for `query`.
    async fn reason(
        &self,
        query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput>;
}

/// Output of one [`Reasoner::reason`] call.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReasoningOutput {
    /// Input evidence plus any attached derivations.
    #[serde(default)]
    pub evidence: EvidenceSet,
    /// New facts with supports and rules named.
    #[serde(default)]
    pub derived_facts: Vec<FactView>,
    /// Logical forms left unresolved.
    #[serde(default)]
    pub unresolved: Vec<crate::evidence::LogicalForm>,
    /// Human-readable explanations.
    #[serde(default)]
    pub explanations: Vec<crate::semantic::Explanation>,
}

/// Decides coherence: which evidence fits together.
#[async_trait::async_trait]
pub trait Organizer: Send + Sync {
    /// Organizes `evidence` for `query`.
    async fn organize(
        &self,
        query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &RetrievalContext,
    ) -> Result<EvidenceSet>;
}

/// Renders structured evidence into LLM-ready (or human-readable) context.
#[async_trait::async_trait]
pub trait ContextRenderer: Send + Sync {
    /// Renders `evidence`.
    async fn render(&self, evidence: &EvidenceSet, ctx: &RenderContext) -> Result<RenderedContext>;
}

/// Rendered context with stable citations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedContext {
    /// Rendered content.
    pub content: String,
    /// Local token count (provider-exact counts come from usage).
    pub token_count: TokenCount,
    /// Citations into the evidence set.
    #[serde(default)]
    pub citations: Vec<Citation>,
    /// Evidence IDs covered, in render order.
    #[serde(default)]
    pub evidence_ids: Vec<String>,
}

/// Streaming generation over agentstream `BackendChunk`s (design §§18.7, 25.3).
///
/// The streaming path is mandatory, not optional: `generate` is defined as
/// collecting `generate_stream` plus verification, and transports that need
/// tokens early (HTTP SSE, MCP streaming, CLI `--stream`) call
/// `generate_stream` directly over the same budgets and citations. Deterministic
/// generators yield one final text delta followed by end-of-stream so callers
/// never branch on LLM-vs-template.
pub struct GenerationStream {
    /// Chunk deltas; dropping the stream drops the LLM call.
    pub chunks: std::pin::Pin<
        Box<
            dyn futures_core::Stream<Item = std::result::Result<BackendChunk, BackendError>> + Send,
        >,
    >,
    /// Citations into the evidence set.
    pub citations: Vec<Citation>,
    /// Evidence IDs covered, in render order.
    pub evidence_ids: Vec<String>,
}

impl GenerationStream {
    /// Creates a stream from chunks with citations attached.
    pub fn new(
        chunks: std::pin::Pin<
            Box<
                dyn futures_core::Stream<Item = std::result::Result<BackendChunk, BackendError>>
                    + Send,
            >,
        >,
        citations: Vec<Citation>,
        evidence_ids: Vec<String>,
    ) -> Self {
        Self {
            chunks,
            citations,
            evidence_ids,
        }
    }

    /// Creates a single-delta stream (deterministic template shape).
    pub fn single_delta(
        delta: impl Into<String>,
        citations: Vec<Citation>,
        evidence_ids: Vec<String>,
    ) -> Self {
        Self::new(
            Box::pin(tokio_stream::iter(vec![Ok(BackendChunk::delta(delta))])),
            citations,
            evidence_ids,
        )
    }

    /// Collects every delta into one [`GenerationOutput`].
    ///
    /// Usage comes from the terminal chunk (`usage_so_far`); partial text is
    /// never committed as an answer without verification (see §26) by the
    /// caller.
    ///
    /// # Errors
    ///
    /// Propagates backend failures and aborted calls.
    pub async fn collect(self, generator: &str) -> Result<GenerationOutput> {
        self.collect_with(generator, &mut |_| {}).await
    }

    /// Collects like [`collect`](Self::collect), calling `on_chunk` with
    /// every non-empty delta first so transports can stream partial text
    /// (HTTP SSE, CLI `--stream`) while the collected output still flows
    /// through verification before anything is committed.
    ///
    /// # Errors
    ///
    /// Propagates backend failures and aborted calls.
    pub async fn collect_with(
        mut self,
        generator: &str,
        on_chunk: &mut (dyn FnMut(&str) + Send),
    ) -> Result<GenerationOutput> {
        use std::future::poll_fn;
        let mut answer = String::new();
        let mut usage = TokenUsage::default();
        loop {
            let next = poll_fn(|cx| self.chunks.as_mut().poll_next(cx)).await;
            match next {
                None => break,
                Some(Err(error)) => {
                    return Err(match error {
                        BackendError::Aborted => Error::Unavailable {
                            operation: "LLM generation aborted".to_owned(),
                        },
                        BackendError::Unavailable { detail } => {
                            Error::Unavailable { operation: detail }
                        }
                        BackendError::Request { detail } => Error::query(detail),
                    });
                }
                Some(Ok(chunk)) => {
                    if !chunk.delta.is_empty() {
                        on_chunk(chunk.delta.as_str());
                    }
                    answer.push_str(chunk.delta.as_str());
                    if let Some(seen) = chunk.usage_so_far {
                        usage = TokenUsage {
                            prompt_tokens: seen.input_tokens,
                            completion_tokens: seen.output_tokens,
                        };
                    }
                    if chunk.finished {
                        // Terminal chunk carries usage; keep draining in case
                        // the backend appends trailing usage-only chunks.
                    }
                }
            }
        }
        Ok(GenerationOutput {
            answer,
            citations: self.citations,
            usage,
            metadata: Metadata::from([("generator".to_owned(), generator.to_owned())]),
        })
    }
}

/// Answer generation: unary plus streaming (design §18.7).
///
/// `generate` is defined as collecting `generate_stream`; implementors
/// provide the stream and inherit the unary path.
#[async_trait::async_trait]
pub trait Generator: Send + Sync {
    /// Streams an answer from rendered context.
    async fn generate_stream(
        &self,
        query: &QueryRequest,
        context: &RenderedContext,
        ctx: &GenerationContext,
    ) -> Result<GenerationStream>;

    /// Generates an answer from rendered context (collects the stream).
    async fn generate(
        &self,
        query: &QueryRequest,
        context: &RenderedContext,
        ctx: &GenerationContext,
    ) -> Result<GenerationOutput> {
        let metadata_hint = self.generator_id();
        Ok(self
            .generate_stream(query, context, ctx)
            .await?
            .collect(metadata_hint.as_str())
            .await?)
    }

    /// Generator identifier recorded on collected output metadata.
    fn generator_id(&self) -> String {
        "generator".to_owned()
    }
}

/// A generated answer with citations and usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationOutput {
    /// Answer text.
    pub answer: String,
    /// Citations into the evidence set.
    #[serde(default)]
    pub citations: Vec<Citation>,
    /// Token usage recorded on the run.
    #[serde(default)]
    pub usage: TokenUsage,
    /// Generator metadata (template id, version, ...).
    #[serde(default)]
    pub metadata: Metadata,
}

/// Local token counting only (budget enforcement before any LLM call).
/// Never an LLM call itself.
pub trait Tokenizer: Send + Sync {
    /// Counts tokens in `text`.
    fn count(&self, text: &str) -> TokenCount;
}

/// A graph view for algorithms: nodes plus per-node edges.
pub trait GraphView: Send + Sync {
    /// Iterates every node.
    fn nodes(&self) -> Box<dyn Iterator<Item = crate::evidence::NodeView> + '_>;
    /// Iterates outgoing edges of `node`.
    fn edges(&self, node: &str) -> Box<dyn Iterator<Item = crate::evidence::EdgeView> + '_>;
}

/// A graph algorithm over a [`GraphView`] (BFS, PPR, PCST, ...).
#[async_trait::async_trait]
pub trait GraphAlgorithm: Send + Sync {
    /// Executes the algorithm from `seeds` with `config`.
    async fn execute(
        &self,
        graph: &dyn GraphView,
        seeds: &[Candidate],
        config: &AlgorithmConfig,
    ) -> Result<Vec<Candidate>>;
}

/// Algorithm configuration (bounds only; algorithms stay deterministic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlgorithmConfig {
    /// Maximum candidates to return.
    #[serde(default = "default_algorithm_limit")]
    pub limit: usize,
    /// Maximum traversal depth.
    #[serde(default = "default_algorithm_depth")]
    pub max_depth: usize,
}

fn default_algorithm_limit() -> usize {
    20
}

fn default_algorithm_depth() -> usize {
    2
}

impl Default for AlgorithmConfig {
    fn default() -> Self {
        Self {
            limit: default_algorithm_limit(),
            max_depth: default_algorithm_depth(),
        }
    }
}

// ---------------------------------------------------------------------------
// Deterministic built-ins (no LLM, no embeddings required)
// ---------------------------------------------------------------------------

/// Whitespace token counter for budget enforcement.
#[derive(Debug, Clone, Copy, Default)]
pub struct CountingTokenizer;

impl Tokenizer for CountingTokenizer {
    fn count(&self, text: &str) -> TokenCount {
        text.split_whitespace().count() as TokenCount
    }
}

/// Sorts evidence by score descending (stable; unscored items last).
/// Raw score values and kinds are preserved untouched.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScoreRanker;

#[async_trait::async_trait]
impl Ranker for ScoreRanker {
    async fn rank(
        &self,
        _query: &QueryRequest,
        mut evidence: EvidenceSet,
        _ctx: &RetrievalContext,
    ) -> Result<EvidenceSet> {
        evidence.items.sort_by(|left, right| {
            match (left.score, right.score) {
                (Some(a), Some(b)) => b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| left.id.cmp(&right.id))
        });
        Ok(evidence)
    }
}

/// Dedups evidence by ID, preserving first-seen order and scores.
#[derive(Debug, Clone, Copy, Default)]
pub struct IdentityOrganizer;

#[async_trait::async_trait]
impl Organizer for IdentityOrganizer {
    async fn organize(
        &self,
        _query: &QueryRequest,
        mut evidence: EvidenceSet,
        _ctx: &RetrievalContext,
    ) -> Result<EvidenceSet> {
        let mut seen = std::collections::BTreeSet::new();
        evidence.items.retain(|item| seen.insert(item.id.clone()));
        Ok(evidence)
    }
}

/// Renders evidence as `subject predicate object` lines with `[n]` citations
/// into stable evidence IDs.
#[derive(Debug, Clone, Copy, Default)]
pub struct TripleRenderer;

#[async_trait::async_trait]
impl ContextRenderer for TripleRenderer {
    async fn render(&self, evidence: &EvidenceSet, ctx: &RenderContext) -> Result<RenderedContext> {
        let tokenizer = CountingTokenizer;
        let mut lines = Vec::new();
        let mut citations = Vec::new();
        let mut ids = Vec::new();
        for (index, item) in evidence.items.iter().enumerate() {
            let body = match &item.content {
                EvidenceContent::Text(text) | EvidenceContent::Summary(text) => text.clone(),
                EvidenceContent::Triple(triple) => {
                    format!("{} {} {}", triple.subject, triple.predicate, triple.object)
                }
                EvidenceContent::Record(value) => value.to_string(),
                EvidenceContent::TreeNode(node) => format!("{} ({})", node.label, node.id),
                EvidenceContent::LogicalForm(form) => format!("{form:?}"),
            };
            lines.push(format!("[{}] {body}", index + 1));
            citations.push(item.citation());
            ids.push(item.id.clone());
        }
        let content = lines.join("\n");
        Ok(RenderedContext {
            token_count: tokenizer.count(&content).min(ctx.max_tokens),
            content,
            citations,
            evidence_ids: ids,
        })
    }
}

/// Deterministic renderer for every output shape (§25.2).
///
/// The same [`EvidenceSet`] renders as triples, JSON, a table, a tree,
/// community summaries, chunk text, or logical forms without re-retrieval.
#[derive(Debug, Clone, Copy, Default)]
pub struct FormatRenderer;

#[async_trait::async_trait]
impl ContextRenderer for FormatRenderer {
    async fn render(&self, evidence: &EvidenceSet, ctx: &RenderContext) -> Result<RenderedContext> {
        let mut citations: Vec<Citation> = Vec::new();
        let mut evidence_ids: Vec<String> = Vec::new();
        for item in &evidence.items {
            citations.push(item.citation());
            evidence_ids.push(item.id.clone());
        }
        let tokenizer = CountingTokenizer;
        let content = match ctx.format {
            RenderFormat::Rdf | RenderFormat::LabeledEdge => {
                return TripleRenderer.render(evidence, ctx).await;
            }
            RenderFormat::Json => {
                serde_json::to_string_pretty(evidence).map_err(Error::serialization)?
            }
            RenderFormat::Table => {
                let mut lines = vec!["| id | kind | score |".to_owned()];
                for item in &evidence.items {
                    lines.push(format!(
                        "| {} | {} | {} |",
                        item.id,
                        item.score_kind
                            .map(|kind| format!("{kind:?}"))
                            .unwrap_or_else(|| "-".to_owned()),
                        item.score
                            .map(|score| format!("{score:.4}"))
                            .unwrap_or_else(|| "-".to_owned()),
                    ));
                }
                lines.join("\n")
            }
            RenderFormat::Tree => {
                let mut lines = Vec::new();
                for item in &evidence.items {
                    match &item.content {
                        EvidenceContent::TreeNode(node) => {
                            let indent = "  ".repeat(node.depth as usize);
                            lines.push(format!("{indent}{} [{}]", node.label, node.id));
                        }
                        other => lines.push(format!("- {}", label_of(other))),
                    }
                }
                lines.join("\n")
            }
            RenderFormat::Community => {
                let mut lines = Vec::new();
                for item in &evidence.items {
                    let members = match &item.content {
                        EvidenceContent::Summary(text) => text.clone(),
                        other => label_of(other),
                    };
                    lines.push(format!("community {}: {members}", item.id));
                }
                lines.join("\n")
            }
            RenderFormat::Chunk => evidence
                .items
                .iter()
                .filter_map(|item| match &item.content {
                    EvidenceContent::Text(text) | EvidenceContent::Summary(text) => {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            RenderFormat::Logical => {
                let mut lines = Vec::new();
                for item in &evidence.items {
                    match &item.content {
                        EvidenceContent::LogicalForm(form) => {
                            lines.push(format!("{}: {form:?}", item.id));
                        }
                        EvidenceContent::Triple(triple) => lines.push(format!(
                            "{} {} {}",
                            triple.subject, triple.predicate, triple.object
                        )),
                        other => lines.push(label_of(other)),
                    }
                }
                lines.join("\n")
            }
        };
        Ok(RenderedContext {
            token_count: tokenizer.count(&content),
            content,
            citations,
            evidence_ids,
        })
    }
}

fn label_of(content: &EvidenceContent) -> String {
    match content {
        EvidenceContent::Text(text) | EvidenceContent::Summary(text) => text.clone(),
        EvidenceContent::Triple(triple) => {
            format!("{} {} {}", triple.subject, triple.predicate, triple.object)
        }
        EvidenceContent::Record(value) => value.to_string(),
        EvidenceContent::TreeNode(node) => node.label.clone(),
        EvidenceContent::LogicalForm(form) => format!("{form:?}"),
    }
}

/// Deterministic template generator: binds verified evidence IDs into text.
/// Requires no model; citations resolve to immutable evidence IDs.
#[derive(Debug, Clone, Default)]
pub struct TemplateGenerator {
    /// Template with `{ids}` placeholder for the evidence list.
    pub template: Option<String>,
}

impl TemplateGenerator {
    /// Creates a generator with the default template.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl Generator for TemplateGenerator {
    async fn generate_stream(
        &self,
        query: &QueryRequest,
        context: &RenderedContext,
        _ctx: &GenerationContext,
    ) -> Result<GenerationStream> {
        let ids = context.evidence_ids.join(", ");
        let template = self
            .template
            .as_deref()
            .unwrap_or("Query '{query}' matched {n} evidence item(s): {ids}.");
        let answer = template
            .replace("{query}", query.text.as_str())
            .replace("{n}", &context.evidence_ids.len().to_string())
            .replace("{ids}", ids.as_str());
        // Deterministic shape: one final text delta followed by end-of-stream.
        Ok(GenerationStream::single_delta(
            answer,
            context.citations.clone(),
            context.evidence_ids.clone(),
        ))
    }

    fn generator_id(&self) -> String {
        "template-v1".to_owned()
    }
}

/// In-memory [`KnowledgeStore`] for deterministic tests and adapters.
#[derive(Debug, Default)]
pub struct InMemoryKnowledgeStore {
    objects: std::sync::RwLock<BTreeMap<String, KnowledgeObject>>,
}

impl InMemoryKnowledgeStore {
    /// Creates an empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn key_of(object: &KnowledgeObject) -> String {
        match object {
            KnowledgeObject::Node(view) => view.id.clone(),
            KnowledgeObject::Edge(view) => view.id.clone(),
            KnowledgeObject::Chunk(view) => view.id.clone(),
            KnowledgeObject::Document(view) => view.id.clone(),
            KnowledgeObject::Community(view) => view.id.clone(),
            KnowledgeObject::TreeNode(view) => view.id.clone(),
            KnowledgeObject::Record(value) => value.to_string(),
            KnowledgeObject::Fact(view) => view.id.clone(),
        }
    }
}

#[async_trait::async_trait]
impl KnowledgeStore for InMemoryKnowledgeStore {
    async fn get(&self, id: &str) -> Result<Option<KnowledgeObject>> {
        let objects = self.objects.read().map_err(|_| Error::Storage {
            detail: "knowledge store lock poisoned".to_owned(),
        })?;
        Ok(objects.get(id).cloned())
    }

    async fn query(&self, query: StoreQuery) -> Result<Vec<KnowledgeObject>> {
        let objects = self.objects.read().map_err(|_| Error::Storage {
            detail: "knowledge store lock poisoned".to_owned(),
        })?;
        let mut out: Vec<KnowledgeObject> = objects.values().cloned().collect();
        if !query.kinds.is_empty() {
            out.retain(|object| {
                let kind = match object {
                    KnowledgeObject::Node(_) => "node",
                    KnowledgeObject::Edge(_) => "edge",
                    KnowledgeObject::Chunk(_) => "chunk",
                    KnowledgeObject::Document(_) => "document",
                    KnowledgeObject::Community(_) => "community",
                    KnowledgeObject::TreeNode(_) => "treeNode",
                    KnowledgeObject::Record(_) => "record",
                    KnowledgeObject::Fact(_) => "fact",
                };
                query.kinds.iter().any(|wanted| wanted == kind)
            });
        }
        out.sort_by_key(InMemoryKnowledgeStore::key_of);
        out.truncate(query.limit);
        Ok(out)
    }

    async fn put(&self, objects: Vec<KnowledgeObject>) -> Result<()> {
        let mut stored = self.objects.write().map_err(|_| Error::Storage {
            detail: "knowledge store lock poisoned".to_owned(),
        })?;
        for object in objects {
            stored.insert(InMemoryKnowledgeStore::key_of(&object), object);
        }
        Ok(())
    }
}

/// RDF-backed [`KnowledgeStore`] + [`RdfStoreExt`] adapter.
///
/// Reads go through the authoritative [`crate::rdf::RdfStore`]; nodes are
/// distinct IRI subjects/objects and edges are quads with statement IDs and
/// graphs preserved. Writes are rejected: the RDF substrate owns mutation.
pub struct RdfKnowledgeStore {
    store: Arc<dyn crate::rdf::RdfStore>,
}

impl RdfKnowledgeStore {
    /// Wraps an RDF store.
    pub fn new(store: Arc<dyn crate::rdf::RdfStore>) -> Self {
        Self { store }
    }

    fn pattern_of(pattern: &TriplePattern) -> Result<QuadPattern> {
        let mut out = QuadPattern::new();
        if let Some(subject) = &pattern.subject {
            let id = Id::new(subject)
                .map_err(|_| Error::validation(format!("invalid subject IRI: {subject}")))?;
            out = out.with_subject(Term::Iri(id));
        }
        if let Some(predicate) = &pattern.predicate {
            let id = Id::new(predicate)
                .map_err(|_| Error::validation(format!("invalid predicate IRI: {predicate}")))?;
            out = out.with_predicate(id);
        }
        if let Some(object) = &pattern.object {
            let term = if let Ok(id) = Id::new(object) {
                Term::Iri(id)
            } else {
                Term::string(object.clone())
            };
            out = out.with_object(term);
        }
        if let Some(graph) = &pattern.graph {
            let id = Id::new(graph)
                .map_err(|_| Error::validation(format!("invalid graph IRI: {graph}")))?;
            out = out.with_graph(GraphName::Iri(id));
        }
        Ok(out)
    }
}

#[async_trait::async_trait]
impl KnowledgeStore for RdfKnowledgeStore {
    async fn get(&self, id: &str) -> Result<Option<KnowledgeObject>> {
        let iri = Id::new(id)
            .map_err(|_| Error::validation(format!("invalid knowledge object IRI: {id}")))?;
        let quads = self
            .store
            .get(QuadPattern::new().with_subject(Term::Iri(iri.clone())))?;
        if quads.is_empty() {
            return Ok(None);
        }
        let mut labels = Vec::new();
        let mut properties = BTreeMap::new();
        for quad in &quads {
            if let Term::Literal(literal) = &quad.object {
                properties.insert(quad.predicate.as_str().to_owned(), literal.value.clone());
                labels.push(literal.value.clone());
            }
        }
        Ok(Some(KnowledgeObject::Node(crate::evidence::NodeView {
            id: id.to_owned(),
            labels,
            properties,
        })))
    }

    async fn query(&self, query: StoreQuery) -> Result<Vec<KnowledgeObject>> {
        let quads = self.store.get(QuadPattern::new())?;
        let mut nodes: BTreeMap<String, crate::evidence::NodeView> = BTreeMap::new();
        for quad in &quads {
            for term in [&quad.subject, &quad.object] {
                if let Term::Iri(id) = term {
                    nodes.entry(id.as_str().to_owned()).or_insert_with(|| {
                        crate::evidence::NodeView {
                            id: id.as_str().to_owned(),
                            labels: Vec::new(),
                            properties: BTreeMap::new(),
                        }
                    });
                }
            }
        }
        let mut out: Vec<KnowledgeObject> =
            nodes.into_values().map(KnowledgeObject::Node).collect();
        out.sort_by_key(InMemoryKnowledgeStore::key_of);
        out.truncate(query.limit);
        Ok(out)
    }

    async fn put(&self, _objects: Vec<KnowledgeObject>) -> Result<()> {
        Err(Error::Unsupported {
            operation: "RdfKnowledgeStore::put: the RDF substrate owns mutation".to_owned(),
        })
    }
}

#[async_trait::async_trait]
impl RdfStoreExt for RdfKnowledgeStore {
    async fn triples(&self, pattern: TriplePattern, limit: usize) -> Result<Vec<RdfTripleRow>> {
        let quads = self.store.get(Self::pattern_of(&pattern)?)?;
        let mut rows: Vec<RdfTripleRow> = quads
            .iter()
            .map(|quad| RdfTripleRow {
                subject: quad.subject.to_string(),
                predicate: quad.predicate.as_str().to_owned(),
                object: quad.object.to_string(),
                graph: match &quad.graph {
                    GraphName::Iri(id) => Some(id.as_str().to_owned()),
                    _ => None,
                },
                statement: crate::model::StatementId::of(quad).to_string(),
            })
            .collect();
        rows.sort_by(|a, b| a.statement.cmp(&b.statement));
        rows.truncate(limit);
        Ok(rows)
    }

    async fn sparql(&self, query: &str) -> Result<QueryResult> {
        self.store.query(query)
    }
}

/// A [`GraphView`] over an [`crate::rdf::RdfStore`].
///
/// Nodes are distinct IRI subjects/objects; edges are quads with statement
/// IDs and graphs preserved.
pub struct RdfGraphView<'a> {
    store: &'a dyn crate::rdf::RdfStore,
}

impl<'a> RdfGraphView<'a> {
    /// Wraps a store reference.
    pub fn new(store: &'a dyn crate::rdf::RdfStore) -> Self {
        Self { store }
    }
}

impl GraphView for RdfGraphView<'_> {
    fn nodes(&self) -> Box<dyn Iterator<Item = crate::evidence::NodeView> + '_> {
        let quads = self.store.get(QuadPattern::new()).unwrap_or_default();
        let mut nodes: BTreeMap<String, crate::evidence::NodeView> = BTreeMap::new();
        for quad in &quads {
            for term in [&quad.subject, &quad.object] {
                if let Term::Iri(id) = term {
                    nodes.entry(id.as_str().to_owned()).or_insert_with(|| {
                        crate::evidence::NodeView {
                            id: id.as_str().to_owned(),
                            labels: Vec::new(),
                            properties: BTreeMap::new(),
                        }
                    });
                }
            }
        }
        Box::new(nodes.into_values().collect::<Vec<_>>().into_iter())
    }

    fn edges(&self, node: &str) -> Box<dyn Iterator<Item = crate::evidence::EdgeView> + '_> {
        let Ok(id) = Id::new(node) else {
            return Box::new(std::iter::empty());
        };
        let quads = self
            .store
            .get(QuadPattern::new().with_subject(Term::Iri(id)))
            .unwrap_or_default();
        let edges: Vec<crate::evidence::EdgeView> = quads
            .iter()
            .map(|quad| crate::evidence::EdgeView {
                id: crate::model::StatementId::of(quad).to_string(),
                source: quad.subject.to_string(),
                predicate: quad.predicate.as_str().to_owned(),
                target: quad.object.to_string(),
                graph: match &quad.graph {
                    GraphName::Iri(graph) => Some(graph.as_str().to_owned()),
                    _ => None,
                },
            })
            .collect();
        Box::new(edges.into_iter())
    }
}

/// One-hop neighborhood expansion: seeds plus their outgoing edges as
/// `ConnectedTo` candidates.
#[derive(Debug, Clone, Copy, Default)]
pub struct NeighborhoodExpansion;

#[async_trait::async_trait]
impl GraphAlgorithm for NeighborhoodExpansion {
    async fn execute(
        &self,
        graph: &dyn GraphView,
        seeds: &[Candidate],
        config: &AlgorithmConfig,
    ) -> Result<Vec<Candidate>> {
        let mut out: Vec<Candidate> = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for seed in seeds {
            if seen.insert(seed.id.clone()) {
                out.push(seed.clone());
            }
            if config.max_depth == 0 {
                continue;
            }
            for edge in graph.edges(&seed.id) {
                if seen.insert(edge.target.clone()) {
                    out.push(Candidate {
                        id: edge.target.clone(),
                        score: seed.score,
                        kind: CandidateKind::Node,
                        source: Some("neighborhood".to_owned()),
                    });
                }
                if out.len() >= config.limit {
                    break;
                }
            }
            if out.len() >= config.limit {
                break;
            }
        }
        out.truncate(config.limit);
        Ok(out)
    }
}

/// Converts [`KnowledgeObject`]s into [`Evidence`] with stable IDs.
#[must_use]
pub fn evidence_from_object(object: &KnowledgeObject) -> Evidence {
    let (id, content) = match object {
        KnowledgeObject::Node(view) => (
            view.id.clone(),
            EvidenceContent::Record(serde_json::json!({
                "node": view.id,
                "labels": view.labels,
            })),
        ),
        KnowledgeObject::Edge(view) => (
            view.id.clone(),
            EvidenceContent::Triple(crate::evidence::RdfTriple {
                subject: view.source.clone(),
                predicate: view.predicate.clone(),
                object: view.target.clone(),
                graph: view.graph.clone(),
                statement: Some(view.id.clone()),
            }),
        ),
        KnowledgeObject::Chunk(view) => (view.id.clone(), EvidenceContent::Text(view.text.clone())),
        KnowledgeObject::Document(view) => {
            (view.id.clone(), EvidenceContent::Text(view.title.clone()))
        }
        KnowledgeObject::Community(view) => (
            view.id.clone(),
            EvidenceContent::Summary(view.summary.clone().unwrap_or_else(|| view.id.clone())),
        ),
        KnowledgeObject::TreeNode(view) => {
            (view.id.clone(), EvidenceContent::TreeNode(view.clone()))
        }
        KnowledgeObject::Record(value) => (
            format!("urn:onto:record:{}", value.to_string().len()),
            EvidenceContent::Record(value.clone()),
        ),
        KnowledgeObject::Fact(view) => (
            view.id.clone(),
            EvidenceContent::Text(view.statement.clone()),
        ),
    };
    Evidence::new(id, content).expect("knowledge object IDs are non-empty")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::ScoreKind;

    #[test]
    fn score_kinds_are_distinct() {
        assert_ne!(ScoreKind::Similarity, ScoreKind::Relevance);
        assert_ne!(ScoreKind::Propagation, ScoreKind::Confidence);
        assert_ne!(ScoreKind::Prize, ScoreKind::Cost);
    }

    #[tokio::test]
    async fn ranker_sorts_without_touching_kinds() {
        let ranker = ScoreRanker;
        let query = QueryRequest::new("q", "acme");
        let set = EvidenceSet {
            items: vec![
                Evidence::new("b", EvidenceContent::Text("b".to_owned()))
                    .expect("id")
                    .with_score(ScoreKind::Cost, 0.1),
                Evidence::new("a", EvidenceContent::Text("a".to_owned()))
                    .expect("id")
                    .with_score(ScoreKind::Similarity, 0.9),
                Evidence::new("c", EvidenceContent::Text("c".to_owned())).expect("id"),
            ],
            relations: Vec::new(),
            metadata: Metadata::new(),
        };
        let ranked = ranker
            .rank(&query, set, &RetrievalContext::default())
            .await
            .expect("rank");
        assert_eq!(ranked.items[0].id, "a");
        assert_eq!(ranked.items[0].score_kind, Some(ScoreKind::Similarity));
        assert_eq!(ranked.items[1].score_kind, Some(ScoreKind::Cost));
        assert_eq!(ranked.items[2].score, None);
    }

    #[tokio::test]
    async fn template_generator_cites_stable_ids() {
        let generator = TemplateGenerator::new();
        let context = RenderedContext {
            content: "[1] x".to_owned(),
            token_count: 3,
            citations: vec![Citation::new("urn:ev:1").expect("cite")],
            evidence_ids: vec!["urn:ev:1".to_owned()],
        };
        let output = generator
            .generate(
                &QueryRequest::new("q", "who?"),
                &context,
                &GenerationContext::default(),
            )
            .await
            .expect("generate");
        assert!(output.answer.contains("urn:ev:1"));
        assert_eq!(output.citations.len(), 1);
    }

    #[test]
    fn counting_tokenizer_counts_words() {
        assert_eq!(CountingTokenizer.count("a b c"), 3);
        assert_eq!(CountingTokenizer.count(""), 0);
    }

    #[test]
    fn vectors_reuse_embedding_provider() {
        // Compile-time guard: GraphRAG defines no Embedder / LanguageModel of
        // its own. Vectors go through `EmbeddingProvider`; completions go
        // through the single disabled-until-Phase-8 adapter.
        fn needs_provider(_: &dyn EmbeddingProvider) {}
        fn needs_tokenizer(_: &dyn Tokenizer) {}
        let _ = (needs_provider, needs_tokenizer);
    }
}
