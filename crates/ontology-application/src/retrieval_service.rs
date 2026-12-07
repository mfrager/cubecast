//! Single-operator retrieval, fusion, and rendering (Phase 7: design §§19, 23).
//!
//! Operators return [`EvidenceSet`]s, never prompts. Rendering is a separate
//! step over the same evidence, so many renderings cost one retrieval. Fusion
//! keeps raw branch signals beside the combined score.
//!
//! Nothing here calls a model: the LLM adapter lands in Phase 8.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ontology_core::command::{
    CommandResult, FusionRequest, RenderRequest, RetrievalCommand, RetrievalRequest,
};
use ontology_core::error::{Error, Result};
use ontology_core::evidence::{
    Candidate, CandidateKind, Evidence, EvidenceContent, EvidenceSet, Metadata, Provenance,
    RdfTriple, ScoreKind,
};
use ontology_core::id::Id;
use ontology_core::index::{
    GraphProjection, IndexItem, IndexSnapshot, LexicalHit, LexicalProjection, ProjectionKind,
};
use ontology_core::model::{QueryResult, Term};
use ontology_core::operators::{
    fuse, BoundedTraversal, FusionBranch, FusionConfig, OperatorKind, OperatorRegistry, PcstConfig,
    PersonalizedPageRank, PprConfig, PrizeCollectingSteinerTree,
};
use ontology_core::rdf::RdfStore;
use ontology_core::retrieval::{
    AlgorithmConfig, ContextRenderer, FormatRenderer, GraphAlgorithm, RenderContext,
};
use serde_json::json;

use crate::index_service::IndexService;
use crate::service::ApplicationService;

/// Executes retrieval operators over index projections and the store.
///
/// Tunables live in `RetrievalConfig` (`[retrieval]`); fields start from
/// `RetrievalConfig::default()` so code and config agree.
pub struct RetrievalService {
    store: Arc<dyn RdfStore>,
    index: Arc<IndexService>,
    registry: OperatorRegistry,
    default_operator: String,
    max_evidence: usize,
    seed_limit: usize,
}

impl RetrievalService {
    /// Creates the service.
    pub fn new(store: Arc<dyn RdfStore>, index: Arc<IndexService>) -> Self {
        let defaults = ontology_core::config::RetrievalConfig::default();
        Self {
            store,
            index,
            registry: OperatorRegistry::builtin(),
            default_operator: defaults.default_operator,
            max_evidence: defaults.max_evidence,
            seed_limit: defaults.seed_limit,
        }
    }

    /// Applies the `[retrieval]` section: the default operator (used when a
    /// request names none), the per-call evidence cap, and the graph seed
    /// limit. The config is validated by `Config::validate`; unknown
    /// operators set here surface as validation errors at retrieve time.
    #[must_use]
    pub fn with_retrieval_config(
        mut self,
        config: &ontology_core::config::RetrievalConfig,
    ) -> Self {
        self.default_operator = config.default_operator.clone();
        self.max_evidence = config.max_evidence.max(1);
        self.seed_limit = config.seed_limit.max(1);
        self
    }

    /// Returns the operator catalogue.
    #[must_use]
    pub fn registry(&self) -> &OperatorRegistry {
        &self.registry
    }

    /// Dispatches one [`RetrievalCommand`].
    ///
    /// # Errors
    ///
    /// Rejects unknown operators, non-read SPARQL, and invalid fusion
    /// configurations; propagates store and index failures.
    pub async fn execute(&self, command: RetrievalCommand) -> Result<CommandResult> {
        match command {
            RetrievalCommand::OperatorList => {
                let descriptors = self.registry.list();
                collection(descriptors)
            }
            RetrievalCommand::OperatorGet { name } => {
                let descriptor = self.registry.require(&name)?.clone();
                let id = Id::new(format!("urn:onto:operator:{}", descriptor.name))
                    .expect("operator names are IRI-safe");
                resource("operator", &id, &descriptor)
            }
            RetrievalCommand::Retrieve(request) => {
                Ok(CommandResult::Evidence(self.retrieve(request).await?))
            }
            RetrievalCommand::Fuse(request) => Ok(CommandResult::Evidence(fuse_command(request)?)),
            RetrievalCommand::Render(request) => {
                let rendered = render_command(request).await?;
                let id = Id::new("urn:onto:rendered-context").expect("static IRI");
                resource("rendered_context", &id, &rendered)
            }
        }
    }

    /// Runs one operator.
    ///
    /// # Errors
    ///
    /// Rejects unknown operators and propagates store/index failures.
    pub async fn retrieve(&self, request: RetrievalRequest) -> Result<EvidenceSet> {
        // An empty operator means the configured default.
        let operator = if request.operator.trim().is_empty() {
            self.default_operator.clone()
        } else {
            request.operator.clone()
        };
        let kind = OperatorKind::parse(&operator).ok_or_else(|| {
            Error::validation(format!(
                "unknown retrieval operator {operator:?}; known operators: {}",
                self.registry.names().join(", ")
            ))
        })?;
        let limit = request.limit.unwrap_or(self.max_evidence).max(1);
        match kind {
            OperatorKind::Vector => self.vector(&request.text, limit).await,
            OperatorKind::Sparql => self.sparql(&request.text, limit),
            OperatorKind::Traversal => self.traversal(&request.text, limit).await,
            OperatorKind::Ppr => self.ppr(&request.text, limit).await,
            OperatorKind::Pcst => self.pcst(&request.text, limit).await,
            OperatorKind::Community => self.community(&request.text, limit).await,
            OperatorKind::Tree => self.tree(&request.text, limit).await,
            OperatorKind::Hybrid => self.hybrid(&request.text, limit).await,
        }
    }

    async fn vector(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        self.index.ensure(ProjectionKind::Vector, None).await?;
        let vector = self.index.embed_query(text).await?;
        let hits = self.index.search_vectors(&vector, limit).await?;
        let mut items = Vec::new();
        for hit in hits {
            let instance = hit.instance.clone();
            let label = self
                .index
                .label_of(&instance)
                .unwrap_or_else(|| instance.to_string());
            items.push(
                Evidence::new(instance.to_string(), EvidenceContent::Text(label))?
                    .with_score(ScoreKind::Similarity, hit.score as f32)
                    .with_provenance(vec![Provenance {
                        source_id: instance.to_string(),
                        document_uri: None,
                        location: Some("vector-projection".to_owned()),
                        derived_from: vec![hit.id.to_string()],
                    }]),
            );
        }
        Ok(set_of(
            items,
            [("operator".to_owned(), "vector".to_owned())],
        ))
    }

    fn sparql(&self, sparql: &str, limit: usize) -> Result<EvidenceSet> {
        let trimmed = sparql.trim_start().to_ascii_uppercase();
        if !(trimmed.starts_with("SELECT")
            || trimmed.starts_with("ASK")
            || trimmed.starts_with("CONSTRUCT")
            || trimmed.starts_with("DESCRIBE"))
        {
            return Err(Error::validation(
                "the sparql operator accepts read-only SELECT/ASK/CONSTRUCT/DESCRIBE queries",
            ));
        }
        let result = self.store.query(sparql)?;
        let mut items = Vec::new();
        match result {
            QueryResult::Solutions { variables, rows } => {
                for (position, row) in rows.into_iter().take(limit).enumerate() {
                    let mut record = serde_json::Map::new();
                    for (variable, value) in variables.iter().zip(row) {
                        if let Some(term) = value {
                            record.insert(variable.clone(), json!(term.to_string()));
                        }
                    }
                    let subject = record
                        .values()
                        .next()
                        .and_then(|value| value.as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("urn:onto:row:{position}"));
                    items.push(Evidence::new(
                        subject,
                        EvidenceContent::Record(record.into()),
                    )?);
                }
            }
            QueryResult::Graph(quads) => {
                for quad in quads.into_iter().take(limit) {
                    let triple = RdfTriple::from_quad(&quad);
                    let id = triple.statement.clone().unwrap_or_else(|| {
                        format!("{}|{}|{}", triple.subject, triple.predicate, triple.object)
                    });
                    items.push(Evidence::new(id, EvidenceContent::Triple(triple))?);
                }
            }
            QueryResult::Boolean(value) => {
                items.push(Evidence::new(
                    "urn:onto:ask",
                    EvidenceContent::Text(value.to_string()),
                )?);
            }
        }
        Ok(set_of(
            items,
            [("operator".to_owned(), "sparql".to_owned())],
        ))
    }

    async fn traversal(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        let seeds = self.seeds(text)?;
        let snapshot = self.index.snapshot(ProjectionKind::Graph, None).await?;
        let graph = graph_of(&snapshot)?;
        let reached = BoundedTraversal
            .execute(
                graph,
                &seeds,
                &AlgorithmConfig {
                    limit,
                    max_depth: 2,
                },
            )
            .await?;
        self.evidence_for_candidates(reached, "traversal")
    }

    async fn ppr(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        let seeds = self.seeds(text)?;
        let snapshot = self.index.snapshot(ProjectionKind::Graph, None).await?;
        let graph = graph_of(&snapshot)?;
        let ranking = PersonalizedPageRank::new(PprConfig {
            top_k: limit,
            ..PprConfig::default()
        })
        .execute(graph, &seeds, &AlgorithmConfig::default())
        .await?;
        self.evidence_for_candidates(ranking, "ppr")
    }

    async fn pcst(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        let seeds = self.seeds(text)?;
        let snapshot = self.index.snapshot(ProjectionKind::Graph, None).await?;
        let graph = graph_of(&snapshot)?;
        let selected = PrizeCollectingSteinerTree::new(PcstConfig {
            max_nodes: limit,
            ..PcstConfig::default()
        })
        .execute(graph, &seeds, &AlgorithmConfig::default())
        .await?;
        self.evidence_for_candidates(selected, "pcst")
    }

    async fn community(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        let seeds = self.seeds(text)?;
        let snapshot = self.index.snapshot(ProjectionKind::Community, None).await?;
        let community = snapshot
            .community
            .as_ref()
            .ok_or_else(|| Error::Unavailable {
                operation: "community projection missing".to_owned(),
            })?;
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        for seed in &seeds {
            if let Some(id) = community.community_of(&seed.id) {
                if !seen.insert(id.to_owned()) {
                    continue;
                }
                if let Some(view) = community.communities().iter().find(|item| item.id == id) {
                    items.push(Evidence::new(
                        view.id.clone(),
                        EvidenceContent::Summary(
                            view.summary
                                .clone()
                                .unwrap_or_else(|| view.members.join(", ")),
                        ),
                    )?);
                }
            }
        }
        items.truncate(limit);
        Ok(set_of(
            items,
            [("operator".to_owned(), "community".to_owned())],
        ))
    }

    async fn tree(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        let snapshot = self.index.snapshot(ProjectionKind::Tree, None).await?;
        let tree = snapshot.tree.as_ref().ok_or_else(|| Error::Unavailable {
            operation: "tree projection missing".to_owned(),
        })?;
        let terms = ontology_core::index::tokenize(text);
        let mut items = Vec::new();
        for node in tree.nodes() {
            let haystack = node.label.to_lowercase();
            if terms.iter().any(|term| haystack.contains(term)) {
                items.push(Evidence::new(
                    node.id.clone(),
                    EvidenceContent::TreeNode(node.clone()),
                )?);
            }
            if items.len() >= limit {
                break;
            }
        }
        Ok(set_of(items, [("operator".to_owned(), "tree".to_owned())]))
    }

    async fn hybrid(&self, text: &str, limit: usize) -> Result<EvidenceSet> {
        let vector = self.vector(text, limit).await?;
        let traversal = self.traversal(text, limit).await?;
        let branches = vec![
            FusionBranch {
                name: "vector".to_owned(),
                evidence: vector,
            },
            FusionBranch {
                name: "traversal".to_owned(),
                evidence: traversal,
            },
        ];
        let mut fused = fuse(branches, &FusionConfig::default())?;
        fused
            .metadata
            .insert("operator".to_owned(), "hybrid".to_owned());
        fused.items.truncate(limit);
        Ok(fused)
    }

    /// Seeds for graph operators: lexical matches over the store.
    fn seeds(&self, text: &str) -> Result<Vec<Candidate>> {
        let items = self.index_items()?;
        let projection = LexicalProjection::build(&items);
        let hits: Vec<LexicalHit> = projection.search(text, self.seed_limit);
        Ok(hits
            .into_iter()
            .map(|hit| Candidate {
                id: hit.id,
                score: hit.score as f32,
                kind: CandidateKind::Node,
                source: Some("lexical".to_owned()),
            })
            .collect())
    }

    fn index_items(&self) -> Result<Vec<IndexItem>> {
        let quads = self.store.get(ontology_core::model::QuadPattern::new())?;
        let mut items: BTreeMap<String, IndexItem> = BTreeMap::new();
        for quad in &quads {
            let Term::Iri(subject) = &quad.subject else {
                continue;
            };
            if let Term::Literal(literal) = &quad.object {
                let entry = items
                    .entry(subject.to_string())
                    .or_insert_with(|| IndexItem::new(subject.clone(), ""));
                if !entry.text.is_empty() {
                    entry.text.push(' ');
                }
                entry.text.push_str(&literal.value);
            }
        }
        Ok(items.into_values().collect())
    }

    fn evidence_for_candidates(
        &self,
        candidates: Vec<Candidate>,
        operator: &str,
    ) -> Result<EvidenceSet> {
        let mut items = Vec::new();
        for candidate in candidates {
            let Some(id) = Id::new(candidate.id.clone()).ok() else {
                continue;
            };
            let label = self
                .index
                .label_of(&id)
                .unwrap_or_else(|| candidate.id.clone());
            items.push(
                Evidence::new(candidate.id.clone(), EvidenceContent::Text(label))?
                    .with_score(ScoreKind::Propagation, candidate.score)
                    .with_provenance(vec![Provenance {
                        source_id: candidate.id.clone(),
                        document_uri: None,
                        location: candidate.source.clone(),
                        derived_from: Vec::new(),
                    }]),
            );
        }
        Ok(set_of(
            items,
            [("operator".to_owned(), operator.to_owned())],
        ))
    }
}

fn graph_of(snapshot: &IndexSnapshot) -> Result<&GraphProjection> {
    snapshot.graph.as_ref().ok_or_else(|| Error::Unavailable {
        operation: "graph projection missing".to_owned(),
    })
}

fn set_of<const N: usize>(items: Vec<Evidence>, metadata: [(String, String); N]) -> EvidenceSet {
    EvidenceSet {
        items,
        relations: Vec::new(),
        metadata: Metadata::from(metadata),
    }
}

fn fuse_command(request: FusionRequest) -> Result<EvidenceSet> {
    let config = request.config();
    fuse(request.branches, &config)
}

async fn render_command(
    request: RenderRequest,
) -> Result<ontology_core::retrieval::RenderedContext> {
    let context = RenderContext {
        format: request.format,
        ..RenderContext::default()
    };
    FormatRenderer.render(&request.evidence, &context).await
}

fn resource<T: serde::Serialize>(kind: &str, id: &Id, value: &T) -> Result<CommandResult> {
    Ok(CommandResult::Resource(ApplicationService::resource(
        id, kind, value,
    )?))
}

fn collection<T: serde::Serialize>(values: Vec<&T>) -> Result<CommandResult> {
    let count = values.len();
    let items = values
        .iter()
        .map(|value| serde_json::to_value(value).map_err(Error::serialization))
        .collect::<Result<Vec<_>>>()?;
    Ok(CommandResult::Collection(
        ontology_core::command::CollectionResult {
            items,
            count,
            limit: count,
            offset: 0,
        },
    ))
}
