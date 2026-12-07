//! Index projections over the canonical store (Phase 7: design §16).
//!
//! Each projection is derived from store contents, deterministic, and
//! replaceable: rebuilding the same kind over the same scope swaps the records
//! instead of accumulating versions. Invalidation is dependency-directed —
//! invalidating the graph projection marks the community projection stale and
//! leaves unrelated projections alone.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use chrono::Utc;
use ontology_core::command::{CollectionResult, CommandResult, IndexCommand, OperationReport};
use ontology_core::error::{Error, Result};
use ontology_core::evidence::Metadata;
use ontology_core::id::Id;
use ontology_core::index::{
    edges_fingerprint, ensure_supported, items_fingerprint, CommunityProjection, GraphEdge,
    GraphProjection, IndexDescriptor, IndexItem, IndexSnapshot, IndexStatus, LexicalProjection,
    ProjectionCatalog, ProjectionKind, TreeProjection, VectorProjection,
};
use ontology_core::model::{GraphName, QuadPattern, Term};
use ontology_core::namespace::{RDFS, RDF_TYPE, SKOS};
use ontology_core::rdf::RdfStore;
use ontology_core::semantic::{EmbeddingProvider, VectorIndex, VectorRecord};
use serde_json::json;

use crate::service::ApplicationService;

/// Default tree fan-out for RAPTOR-style clustering.
/// Built records for every projection kind this phase supports.
#[derive(Debug, Clone, Default)]
struct BuiltProjection {
    lexical: Option<LexicalProjection>,
    graph: Option<GraphProjection>,
    community: Option<CommunityProjection>,
    tree: Option<TreeProjection>,
}

/// Builds, stores, and invalidates index projections.
///
/// Tunables live in `IndexConfig` (`[index]`); fields start from
/// `IndexConfig::default()` so code and config agree.
pub struct IndexService {
    store: Arc<dyn RdfStore>,
    provider: Arc<dyn EmbeddingProvider>,
    vectors: Arc<dyn VectorIndex>,
    catalog: RwLock<ProjectionCatalog>,
    built: RwLock<BTreeMap<String, BuiltProjection>>,
    tree_fanout: std::sync::atomic::AtomicUsize,
}

impl IndexService {
    /// Creates the service over a store, embedding provider, and vector index.
    pub fn new(
        store: Arc<dyn RdfStore>,
        provider: Arc<dyn EmbeddingProvider>,
        vectors: Arc<dyn VectorIndex>,
    ) -> Self {
        Self {
            store,
            provider,
            vectors,
            catalog: RwLock::new(ProjectionCatalog::new()),
            built: RwLock::new(BTreeMap::new()),
            tree_fanout: std::sync::atomic::AtomicUsize::new(
                ontology_core::config::IndexConfig::default().tree_fanout,
            ),
        }
    }

    /// Applies the `[index]` section (tree fanout for tree rebuilds).
    pub fn set_tree_fanout(&self, fanout: usize) {
        self.tree_fanout
            .store(fanout.max(2), std::sync::atomic::Ordering::Relaxed);
    }

    /// Dispatches one [`IndexCommand`].
    ///
    /// # Errors
    ///
    /// Propagates store, embedding, and projection failures.
    pub async fn execute(&self, command: IndexCommand) -> Result<CommandResult> {
        match command {
            IndexCommand::Rebuild {
                projection,
                source_graph,
            } => {
                let descriptor = self.rebuild(projection, source_graph.as_ref()).await?;
                resource("index_projection", &descriptor.id, &descriptor)
            }
            IndexCommand::Get { id } => {
                let descriptor = self.descriptor(&id)?;
                resource("index_projection", &id, &descriptor)
            }
            IndexCommand::List => {
                let catalog = self.read_catalog()?;
                collection(catalog.list())
            }
            IndexCommand::Invalidate { id } => {
                let changed = self.invalidate(&id)?;
                if changed.is_empty() {
                    return Err(Error::NotFound {
                        kind: "index_projection",
                        id: id.to_string(),
                    });
                }
                Ok(CommandResult::Report(OperationReport {
                    operation: "invalidate_index".to_owned(),
                    affected: changed.len(),
                    message: Some(
                        changed
                            .iter()
                            .map(Id::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    ),
                }))
            }
        }
    }

    /// Rebuilds one projection and returns its descriptor.
    ///
    /// # Errors
    ///
    /// Reports [`Error::Unsupported`] for projections this phase does not
    /// build, and propagates store and embedding failures.
    pub async fn rebuild(
        &self,
        projection: ProjectionKind,
        source_graph: Option<&Id>,
    ) -> Result<IndexDescriptor> {
        ensure_supported(projection)?;
        let items = self.items(source_graph)?;
        let edges = self.edges(source_graph)?;

        let mut built = BuiltProjection::default();
        let (records, fingerprint, dependencies) = match projection {
            ProjectionKind::Lexical => {
                built.lexical = Some(LexicalProjection::build(&items));
                (items.len(), items_fingerprint(&items), Vec::new())
            }
            ProjectionKind::Graph => {
                built.graph = Some(GraphProjection::build(&edges));
                (edges.len(), edges_fingerprint(&edges), Vec::new())
            }
            ProjectionKind::Community => {
                let graph = GraphProjection::build(&edges);
                let graph_id = IndexDescriptor::id_for(ProjectionKind::Graph, source_graph)?;
                self.register_graph(&graph, graph_id.clone(), &edges, source_graph)?;
                built.community = Some(CommunityProjection::build(&graph));
                let communities = built.community.as_ref().map_or(0, CommunityProjection::len);
                (communities, edges_fingerprint(&edges), vec![graph_id])
            }
            ProjectionKind::Tree => {
                let fanout = self.tree_fanout.load(std::sync::atomic::Ordering::Relaxed);
                built.tree = Some(TreeProjection::build(&items, fanout));
                let nodes = built.tree.as_ref().map_or(0, |tree| tree.nodes().len());
                (nodes, items_fingerprint(&items), Vec::new())
            }
            ProjectionKind::Vector => {
                let count = self.embed(&items).await?;
                (count, items_fingerprint(&items), Vec::new())
            }
            _ => unreachable!("unsupported projections are rejected above"),
        };

        let id = IndexDescriptor::id_for(projection, source_graph)?;
        let descriptor = IndexDescriptor {
            id: id.clone(),
            projection,
            source_graph: source_graph.cloned(),
            records,
            fingerprint,
            dependencies,
            status: IndexStatus::Built,
            built_at: Utc::now(),
        };
        self.write_catalog()?.register(descriptor.clone());
        self.write_built()?.insert(id.to_string(), built);
        Ok(descriptor)
    }

    /// Ensures a projection is built and fresh, returning its descriptor.
    ///
    /// # Errors
    ///
    /// Propagates rebuild failures.
    pub async fn ensure(
        &self,
        projection: ProjectionKind,
        source_graph: Option<&Id>,
    ) -> Result<IndexDescriptor> {
        let id = IndexDescriptor::id_for(projection, source_graph)?;
        let existing = {
            let catalog = self.read_catalog()?;
            catalog.get(&id).cloned()
        };
        match existing {
            Some(descriptor) if descriptor.status == IndexStatus::Built => Ok(descriptor),
            _ => self.rebuild(projection, source_graph).await,
        }
    }

    /// Returns a built projection snapshot, building it when missing or stale.
    ///
    /// # Errors
    ///
    /// Propagates rebuild failures.
    pub async fn snapshot(
        &self,
        projection: ProjectionKind,
        source_graph: Option<&Id>,
    ) -> Result<IndexSnapshot> {
        let descriptor = self.ensure(projection, source_graph).await?;
        let built = {
            let map = self.read_built()?;
            map.get(descriptor.id.as_str()).cloned().unwrap_or_default()
        };
        Ok(IndexSnapshot {
            descriptor,
            lexical: built.lexical,
            graph: built.graph,
            community: built.community,
            tree: built.tree,
        })
    }

    /// Marks a projection and its transitive dependents stale.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the projection is unknown.
    pub fn invalidate(&self, id: &Id) -> Result<Vec<Id>> {
        let changed = self.write_catalog()?.invalidate(id);
        if changed.is_empty() {
            let known = self.read_catalog()?.get(id).is_some();
            if !known {
                return Err(Error::NotFound {
                    kind: "index_projection",
                    id: id.to_string(),
                });
            }
        }
        Ok(changed)
    }

    /// Shows the current descriptor of a projection.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when it has never been built.
    pub fn descriptor(&self, id: &Id) -> Result<IndexDescriptor> {
        self.read_catalog()?
            .get(id)
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "index_projection",
                id: id.to_string(),
            })
    }

    /// Embeds an ad-hoc query text with the configured provider.
    ///
    /// # Errors
    ///
    /// Propagates provider failures.
    pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let embedding = self
            .provider
            .embed(&[text.to_owned()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| Error::Unavailable {
                operation: "embedding provider returned no vector".to_owned(),
            })?;
        Ok(embedding.vector)
    }

    /// Searches the vector projection.
    ///
    /// # Errors
    ///
    /// Propagates index failures.
    pub async fn search_vectors(
        &self,
        vector: &[f32],
        limit: usize,
    ) -> Result<Vec<ontology_core::semantic::VectorMatch>> {
        VectorProjection::new(Arc::clone(&self.vectors))
            .search(vector, limit)
            .await
    }

    /// Reads the label of one subject, when present.
    #[must_use]
    pub fn label_of(&self, id: &Id) -> Option<String> {
        let quads = self
            .store
            .get(QuadPattern::new().with_subject(Term::Iri(id.clone())))
            .ok()?;
        let label_predicates = [
            format!("{RDFS}label"),
            format!("{SKOS}prefLabel"),
            format!("{SKOS}altLabel"),
        ];
        for quad in &quads {
            if label_predicates
                .iter()
                .any(|predicate| quad.predicate.as_str() == predicate)
            {
                if let Term::Literal(literal) = &quad.object {
                    return Some(literal.value.clone());
                }
            }
        }
        for quad in &quads {
            if quad.predicate.as_str() == RDF_TYPE {
                continue;
            }
            if let Term::Literal(literal) = &quad.object {
                if !literal.value.trim().is_empty() {
                    return Some(literal.value.clone());
                }
            }
        }
        None
    }

    fn register_graph(
        &self,
        graph: &GraphProjection,
        id: Id,
        edges: &[GraphEdge],
        source_graph: Option<&Id>,
    ) -> Result<()> {
        let descriptor = IndexDescriptor {
            id: id.clone(),
            projection: ProjectionKind::Graph,
            source_graph: source_graph.cloned(),
            records: edges.len(),
            fingerprint: edges_fingerprint(edges),
            dependencies: Vec::new(),
            status: IndexStatus::Built,
            built_at: Utc::now(),
        };
        self.write_catalog()?.register(descriptor);
        let built = BuiltProjection {
            graph: Some(graph.clone()),
            ..BuiltProjection::default()
        };
        self.write_built()?.insert(id.to_string(), built);
        Ok(())
    }

    async fn embed(&self, items: &[IndexItem]) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = items
            .iter()
            .map(|item| {
                let searchable = item.searchable();
                if searchable.trim().is_empty() {
                    item.id.to_string()
                } else {
                    searchable
                }
            })
            .collect();
        let embeddings = self.provider.embed(&texts).await?;
        let records: Vec<VectorRecord> = items
            .iter()
            .zip(texts)
            .zip(embeddings)
            .enumerate()
            .map(|(position, ((item, text), embedding))| VectorRecord {
                id: Id::new(format!("{}/vector/{position}", item.id.as_str()))
                    .unwrap_or_else(|_| item.id.clone()),
                instance: item.id.clone(),
                attribute: None,
                model_id: self.provider.model_id().to_owned(),
                vector: embedding.vector,
                text_hash: ontology_core::index::hex(&text),
                generated_at: Utc::now(),
            })
            .collect();
        let count = records.len();
        VectorProjection::new(Arc::clone(&self.vectors))
            .upsert(&records)
            .await?;
        Ok(count)
    }

    fn items(&self, source_graph: Option<&Id>) -> Result<Vec<IndexItem>> {
        let quads = self.store.get(Self::pattern(source_graph))?;
        let mut items: BTreeMap<String, (IndexItem, BTreeSet<String>)> = BTreeMap::new();
        for quad in &quads {
            let Term::Iri(subject) = &quad.subject else {
                continue;
            };
            let Term::Literal(literal) = &quad.object else {
                continue;
            };
            let entry = items
                .entry(subject.to_string())
                .or_insert_with(|| (IndexItem::new(subject.clone(), ""), BTreeSet::new()));
            let is_label = quad.predicate.as_str() == format!("{RDFS}label")
                || quad.predicate.as_str() == format!("{SKOS}prefLabel")
                || quad.predicate.as_str() == format!("{SKOS}altLabel");
            if is_label {
                entry.1.insert(literal.value.clone());
            }
            if !entry.0.text.is_empty() {
                entry.0.text.push(' ');
            }
            entry.0.text.push_str(&literal.value);
        }
        let mut out: Vec<IndexItem> = items
            .into_values()
            .map(|(mut item, labels)| {
                item.labels = labels.into_iter().collect();
                item
            })
            .collect();
        out.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(out)
    }

    fn edges(&self, source_graph: Option<&Id>) -> Result<Vec<GraphEdge>> {
        let quads = self.store.get(Self::pattern(source_graph))?;
        let mut edges = Vec::with_capacity(quads.len());
        for quad in &quads {
            let (Term::Iri(subject), Term::Iri(object)) = (&quad.subject, &quad.object) else {
                continue;
            };
            edges.push(GraphEdge {
                source: subject.to_string(),
                predicate: quad.predicate.as_str().to_owned(),
                target: object.to_string(),
                statement: Some(ontology_core::model::StatementId::of(quad).to_string()),
                graph: match &quad.graph {
                    GraphName::Iri(graph) => Some(graph.as_str().to_owned()),
                    _ => None,
                },
            });
        }
        Ok(edges)
    }

    fn pattern(source_graph: Option<&Id>) -> QuadPattern {
        match source_graph {
            Some(graph) => QuadPattern::new().with_graph(GraphName::Iri(graph.clone())),
            None => QuadPattern::new(),
        }
    }

    fn read_catalog(&self) -> Result<std::sync::RwLockReadGuard<'_, ProjectionCatalog>> {
        self.catalog.read().map_err(|_| Error::Storage {
            detail: "index catalogue lock poisoned".to_owned(),
        })
    }

    fn write_catalog(&self) -> Result<std::sync::RwLockWriteGuard<'_, ProjectionCatalog>> {
        self.catalog.write().map_err(|_| Error::Storage {
            detail: "index catalogue lock poisoned".to_owned(),
        })
    }

    fn read_built(
        &self,
    ) -> Result<std::sync::RwLockReadGuard<'_, BTreeMap<String, BuiltProjection>>> {
        self.built.read().map_err(|_| Error::Storage {
            detail: "index store lock poisoned".to_owned(),
        })
    }

    fn write_built(
        &self,
    ) -> Result<std::sync::RwLockWriteGuard<'_, BTreeMap<String, BuiltProjection>>> {
        self.built.write().map_err(|_| Error::Storage {
            detail: "index store lock poisoned".to_owned(),
        })
    }

    #[allow(dead_code)]
    fn metadata_marker(&self) -> Metadata {
        Metadata::new()
    }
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
    Ok(CommandResult::Collection(CollectionResult {
        items,
        count,
        limit: count,
        offset: 0,
    }))
}

#[allow(dead_code)]
fn descriptor_json(descriptor: &IndexDescriptor) -> serde_json::Value {
    json!({
        "projection": descriptor.projection.as_str(),
        "records": descriptor.records,
    })
}

#[cfg(test)]
mod tests {
    use ontology_core::index::IndexStatus;
    use ontology_core::semantic::{SimilarityMetric, VectorFilter, VectorMatch};
    use ontology_embedding::{HashingEmbeddingProvider, InMemoryVectorIndex};

    use super::*;

    fn service() -> IndexService {
        let store: Arc<dyn RdfStore> = ontology_rdf::OxigraphStore::in_memory()
            .map(|store| Arc::new(store) as Arc<dyn RdfStore>)
            .expect("memory store");
        store
            .insert(&[
                ontology_core::model::Quad::new(
                    Term::Iri(Id::new("urn:example:acme").expect("iri")),
                    Id::new(format!("{RDFS}label")).expect("iri"),
                    Term::string("Acme"),
                ),
                ontology_core::model::Quad::new(
                    Term::Iri(Id::new("urn:example:acme").expect("iri")),
                    Id::new("urn:example:manufactures").expect("iri"),
                    Term::Iri(Id::new("urn:example:widget").expect("iri")),
                ),
                ontology_core::model::Quad::new(
                    Term::Iri(Id::new("urn:example:widget").expect("iri")),
                    Id::new(format!("{RDFS}label")).expect("iri"),
                    Term::string("Widget"),
                ),
            ])
            .expect("insert");
        let provider: Arc<dyn EmbeddingProvider> = Arc::new(HashingEmbeddingProvider::new(32));
        let vectors: Arc<dyn VectorIndex> = Arc::new(InMemoryVectorIndex::new());
        IndexService::new(store, provider, vectors)
    }

    #[tokio::test]
    async fn rebuilds_are_deterministic_and_replace() {
        let service = service();
        let first = service
            .rebuild(ProjectionKind::Lexical, None)
            .await
            .expect("rebuild");
        let second = service
            .rebuild(ProjectionKind::Lexical, None)
            .await
            .expect("rebuild again");
        assert_eq!(first.id, second.id);
        assert_eq!(first.fingerprint, second.fingerprint);
        assert_eq!(first.records, second.records);
        let listed = service.read_catalog().expect("catalog").list().len();
        assert_eq!(listed, 1, "rebuild replaces, never duplicates");
    }

    #[tokio::test]
    async fn community_rebuild_registers_its_graph_dependency() {
        let service = service();
        let descriptor = service
            .rebuild(ProjectionKind::Community, None)
            .await
            .expect("rebuild");
        assert_eq!(descriptor.dependencies.len(), 1);
        let changed = service
            .invalidate(&descriptor.dependencies[0])
            .expect("invalidate");
        assert!(changed.contains(&descriptor.id));
        assert_eq!(
            service
                .descriptor(&descriptor.id)
                .expect("descriptor")
                .status,
            IndexStatus::Stale
        );
    }

    #[tokio::test]
    async fn vector_rebuild_upserts_searchable_records() {
        let service = service();
        let descriptor = service
            .rebuild(ProjectionKind::Vector, None)
            .await
            .expect("rebuild");
        assert_eq!(descriptor.records, 2);
        let vector = service.embed_query("Acme").await.expect("embed");
        let hits: Vec<VectorMatch> = service.search_vectors(&vector, 2).await.expect("search");
        assert!(!hits.is_empty());
    }

    #[tokio::test]
    async fn unsupported_projection_reports_capability() {
        let service = service();
        assert!(matches!(
            service.rebuild(ProjectionKind::Temporal, None).await,
            Err(Error::Unsupported { .. })
        ));
    }

    #[allow(dead_code)]
    fn _metric(_: SimilarityMetric, _: Option<VectorFilter>) {}
}
