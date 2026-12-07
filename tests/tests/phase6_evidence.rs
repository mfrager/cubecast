//! Phase 6 acceptance: universal evidence with stable identity, typed scores,
//! the seven primary traits, and supporting capabilities.
//!
//! Mock-LLM policy: no LLM surface is wired yet (the adapter arrives in
//! Phase 8). Every test here is deterministic; the `llm` feature is off and
//! nothing reads env keys or opens a network connection.

use std::sync::Arc;

use ontology_core::error::Error;
use ontology_core::evidence::Metadata;
use ontology_core::evidence::{
    Citation, Evidence, EvidenceContent, EvidenceRelation, EvidenceSet, QueryRequest, RelationKind,
    ScoreKind,
};
use ontology_core::id::Id;
use ontology_core::model::{Quad, StatementId, Term};
use ontology_core::rdf::RdfStore;
use ontology_core::retrieval::{
    ContextRenderer, CountingTokenizer, GenerationContext, Generator, GraphAlgorithm, GraphView,
    IdentityOrganizer, InMemoryKnowledgeStore, KnowledgeObject, KnowledgeStore,
    NeighborhoodExpansion, Organizer, Ranker, Reasoner, ReasoningContext, ReasoningOutput,
    RenderContext, RetrievalContext, Retriever, ScoreRanker, StoreQuery, TemplateGenerator,
    Tokenizer, TripleRenderer,
};
use ontology_integration_tests::memory_store_handle;
use ontology_rdf::OxigraphStore;

fn text_evidence(id: &str, body: &str, kind: ScoreKind, score: f32) -> Evidence {
    Evidence::new(id, EvidenceContent::Text(body.to_owned()))
        .expect("evidence id")
        .with_score(kind, score)
}

#[test]
fn identical_triples_in_different_graphs_are_distinct_evidence() {
    let subject = Term::Iri(Id::new("urn:ex:s").expect("iri"));
    let predicate = Id::new("urn:ex:p").expect("iri");
    let object = Term::Iri(Id::new("urn:ex:o").expect("iri"));
    let asserted = Quad::in_graph(
        subject.clone(),
        predicate.clone(),
        object.clone(),
        ontology_core::model::GraphName::Iri(ontology_core::graph::GraphKind::Asserted.iri()),
    );
    let provenance = Quad::in_graph(
        subject,
        predicate,
        object,
        ontology_core::model::GraphName::Iri(ontology_core::graph::GraphKind::Provenance.iri()),
    );
    let first = ontology_core::evidence::RdfTriple::from_quad(&asserted);
    let second = ontology_core::evidence::RdfTriple::from_quad(&provenance);
    assert_eq!(first.subject, second.subject);
    assert_ne!(first.graph, second.graph);
    // Statement identity includes the graph, so citations never collide.
    assert_ne!(first.statement, second.statement);
    assert_eq!(
        first.statement.as_deref(),
        Some(StatementId::of(&asserted).to_string()).as_deref()
    );

    let set = EvidenceSet {
        items: vec![
            Evidence::new(
                first.statement.clone().expect("id"),
                EvidenceContent::Triple(first),
            )
            .expect("evidence"),
            Evidence::new(
                second.statement.clone().expect("id"),
                EvidenceContent::Triple(second),
            )
            .expect("evidence"),
        ],
        relations: Vec::new(),
        metadata: Metadata::new(),
    };
    assert_eq!(
        set.items.len(),
        2,
        "same lexical triple is two evidence items"
    );
}

#[test]
fn evidence_merge_preserves_first_raw_signals() {
    let mut vector = EvidenceSet {
        items: vec![text_evidence(
            "urn:ev:1",
            "acme",
            ScoreKind::Similarity,
            0.91,
        )],
        relations: Vec::new(),
        metadata: Metadata::from([("operator".to_owned(), "vector".to_owned())]),
    };
    let lexical = EvidenceSet {
        items: vec![
            text_evidence("urn:ev:1", "acme", ScoreKind::Relevance, 0.44),
            text_evidence("urn:ev:2", "acme corp", ScoreKind::Relevance, 0.80),
        ],
        relations: vec![EvidenceRelation {
            source: "urn:ev:1".to_owned(),
            target: "urn:ev:2".to_owned(),
            relation: RelationKind::ConnectedTo,
        }],
        metadata: Metadata::from([("operator".to_owned(), "lexical".to_owned())]),
    };
    vector.merge(lexical);
    assert_eq!(vector.items.len(), 2);
    let kept = vector.get("urn:ev:1").expect("kept");
    assert_eq!(
        kept.score_kind,
        Some(ScoreKind::Similarity),
        "fusion never overwrites a raw signal with a different score kind"
    );
    assert_eq!(
        vector.metadata.get("operator").map(String::as_str),
        Some("vector")
    );
    assert_eq!(vector.relations.len(), 1);
}

#[tokio::test]
async fn ranker_organizer_renderer_generator_compose_without_llm() {
    let query = QueryRequest::new("urn:query:1", "Which organizations exist?");
    let evidence = EvidenceSet {
        items: vec![
            text_evidence("urn:ev:b", "Beta", ScoreKind::Cost, 0.1),
            text_evidence("urn:ev:a", "Alpha", ScoreKind::Similarity, 0.9),
            text_evidence("urn:ev:a", "Alpha duplicate", ScoreKind::Similarity, 0.9),
        ],
        relations: Vec::new(),
        metadata: Metadata::new(),
    };

    let ranked = ScoreRanker
        .rank(&query, evidence, &RetrievalContext::default())
        .await
        .expect("rank");
    assert_eq!(ranked.items[0].id, "urn:ev:a");
    assert_eq!(ranked.items[0].score_kind, Some(ScoreKind::Similarity));

    let organized = IdentityOrganizer
        .organize(&query, ranked, &RetrievalContext::default())
        .await
        .expect("organize");
    assert_eq!(organized.items.len(), 2);

    let rendered = TripleRenderer
        .render(&organized, &RenderContext::default())
        .await
        .expect("render");
    assert_eq!(rendered.evidence_ids.len(), 2);
    assert_eq!(rendered.citations[0].evidence_id, "urn:ev:a");
    assert!(rendered.content.contains("[1]"));

    let generated = TemplateGenerator::new()
        .generate(&query, &rendered, &GenerationContext::default())
        .await
        .expect("generate");
    assert!(!generated.answer.is_empty());
    assert_eq!(generated.citations, rendered.citations);
    assert_eq!(
        generated.usage.prompt_tokens, 0,
        "deterministic: no LLM usage"
    );
}

#[test]
fn tokenizer_counts_locally() {
    assert_eq!(CountingTokenizer.count("which organizations exist"), 3);
    assert_eq!(CountingTokenizer.count("   "), 0);
}

#[tokio::test]
async fn knowledge_store_round_trips_objects() {
    let store = InMemoryKnowledgeStore::new();
    let object = KnowledgeObject::Node(ontology_core::evidence::NodeView {
        id: "urn:ex:acme".to_owned(),
        labels: vec!["Acme".to_owned()],
        properties: std::collections::BTreeMap::new(),
    });
    store.put(vec![object.clone()]).await.expect("put");
    assert_eq!(store.get("urn:ex:acme").await.expect("get"), Some(object));
    assert!(store.get("urn:ex:missing").await.expect("get").is_none());

    let found = store
        .query(StoreQuery {
            text: None,
            kinds: vec!["node".to_owned()],
            limit: 10,
        })
        .await
        .expect("query");
    assert_eq!(found.len(), 1);
    let other = store
        .query(StoreQuery {
            text: None,
            kinds: vec!["chunk".to_owned()],
            limit: 10,
        })
        .await
        .expect("query");
    assert!(other.is_empty(), "stores declare what they hold");
}

#[tokio::test]
async fn rdf_adapter_preserves_statement_ids_through_graph_view() {
    let handle = memory_store_handle();
    let store: Arc<dyn RdfStore> = handle;
    let quad = Quad::in_graph(
        Term::Iri(Id::new("urn:ex:acme").expect("iri")),
        Id::new("urn:ex:name").expect("iri"),
        Term::string("Acme"),
        ontology_core::model::GraphName::Iri(ontology_core::graph::GraphKind::Asserted.iri()),
    );
    store.insert(std::slice::from_ref(&quad)).expect("insert");

    let knowledge = ontology_core::retrieval::RdfKnowledgeStore::new(Arc::clone(&store));
    let node = knowledge.get("urn:ex:acme").await.expect("get");
    assert!(
        matches!(node, Some(KnowledgeObject::Node(_))),
        "RDF subjects surface as nodes"
    );

    let rows = ontology_core::retrieval::RdfStoreExt::triples(
        &knowledge,
        ontology_core::retrieval::TriplePattern {
            subject: Some("urn:ex:acme".to_owned()),
            predicate: None,
            object: None,
            graph: None,
        },
        10,
    )
    .await
    .expect("triples");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].statement, StatementId::of(&quad).to_string());
    assert_eq!(
        rows[0].graph.as_deref(),
        Some(ontology_core::graph::GraphKind::Asserted.iri().as_str())
    );

    // The RDF substrate owns mutation; the adapter refuses writes.
    assert!(matches!(
        knowledge
            .put(vec![KnowledgeObject::TreeNode(
                ontology_core::evidence::TreeNodeView {
                    id: "urn:ex:node".to_owned(),
                    label: "n".to_owned(),
                    children: Vec::new(),
                    depth: 0,
                }
            )])
            .await,
        Err(Error::Unsupported { .. })
    ));

    let view = ontology_core::retrieval::RdfGraphView::new(store.as_ref());
    let nodes: Vec<_> = view.nodes().collect();
    assert!(nodes.iter().any(|node| node.id == "urn:ex:acme"));
    let edges: Vec<_> = view.edges("urn:ex:acme").collect();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].id, StatementId::of(&quad).to_string());
}

#[tokio::test]
async fn neighborhood_expansion_is_bounded_and_deterministic() {
    let store: Arc<dyn RdfStore> = memory_store_handle();
    let predicate = Id::new("urn:ex:linked").expect("iri");
    let mut quads = Vec::new();
    for index in 0..5 {
        quads.push(Quad::new(
            Term::Iri(Id::new("urn:ex:seed").expect("iri")),
            predicate.clone(),
            Term::Iri(Id::new(format!("urn:ex:target:{index}")).expect("iri")),
        ));
    }
    store.insert(&quads).expect("insert");
    let view = ontology_core::retrieval::RdfGraphView::new(store.as_ref());
    let seeds = vec![ontology_core::evidence::Candidate {
        id: "urn:ex:seed".to_owned(),
        score: 1.0,
        kind: ontology_core::evidence::CandidateKind::Node,
        source: None,
    }];
    let config = ontology_core::retrieval::AlgorithmConfig {
        limit: 3,
        max_depth: 1,
    };
    let first = NeighborhoodExpansion
        .execute(&view, &seeds, &config)
        .await
        .expect("execute");
    let second = NeighborhoodExpansion
        .execute(&view, &seeds, &config)
        .await
        .expect("execute");
    assert_eq!(first, second, "expansion is deterministic");
    assert_eq!(first.len(), 3);
    assert_eq!(first[0].id, "urn:ex:seed");
}

/// A stand-in reasoner proves the trait is implementable without a model and
/// that derived facts name their supports.
struct EchoReasoner;

#[async_trait::async_trait]
impl Reasoner for EchoReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        _ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput, Error> {
        let derived = evidence
            .items
            .iter()
            .map(|item| ontology_core::evidence::FactView {
                id: format!("derived:{}", item.id),
                statement: "derived statement".to_owned(),
                supports: vec![item.id.clone()],
                rule: Some("echo".to_owned()),
            })
            .collect();
        Ok(ReasoningOutput {
            evidence,
            derived_facts: derived,
            unresolved: Vec::new(),
            explanations: Vec::new(),
        })
    }
}

/// A stand-in retriever proves the trait returns evidence, never a prompt.
struct StaticRetriever;

#[async_trait::async_trait]
impl Retriever for StaticRetriever {
    async fn retrieve(
        &self,
        _query: &QueryRequest,
        ctx: &RetrievalContext,
    ) -> Result<EvidenceSet, Error> {
        let mut set = EvidenceSet {
            items: vec![text_evidence(
                "urn:ev:static",
                "static",
                ScoreKind::Similarity,
                1.0,
            )],
            relations: Vec::new(),
            metadata: Metadata::new(),
        };
        set.items.truncate(ctx.limit);
        Ok(set)
    }
}

#[tokio::test]
async fn retriever_and_reasoner_trait_objects_are_model_free() {
    let retriever: Box<dyn Retriever> = Box::new(StaticRetriever);
    let query = QueryRequest::new("urn:query:2", "anything");
    let evidence = retriever
        .retrieve(&query, &RetrievalContext::default())
        .await
        .expect("retrieve");
    assert_eq!(evidence.items.len(), 1);

    let reasoner: Box<dyn Reasoner> = Box::new(EchoReasoner);
    let output = reasoner
        .reason(&query, evidence, &ReasoningContext::default())
        .await
        .expect("reason");
    assert_eq!(output.derived_facts.len(), 1);
    assert_eq!(output.derived_facts[0].supports, vec!["urn:ev:static"]);
    assert_eq!(output.derived_facts[0].rule.as_deref(), Some("echo"));
}

#[test]
fn citations_reject_empty_ids() {
    assert!(Citation::new("").is_err());
    let evidence =
        Evidence::new("urn:ev:x", EvidenceContent::Summary("s".to_owned())).expect("evidence");
    assert_eq!(evidence.citation().evidence_id, "urn:ev:x");
}

#[test]
fn oxigraph_store_is_reachable_without_llm() {
    // Compile-time: the RDF store type is usable with no LLM feature at all.
    let store = OxigraphStore::in_memory().expect("memory store");
    let quads = store
        .get(ontology_core::model::QuadPattern::new())
        .expect("get");
    assert!(quads.is_empty());
}
