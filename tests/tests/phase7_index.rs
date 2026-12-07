//! Phase 7 acceptance: deterministic index projections, a declared operator
//! catalogue, typed-score fusion, and rendering that never re-retrieves.
//!
//! Mock-LLM policy: no LLM surface (the adapter lands in Phase 8). Every
//! assertion here is deterministic; fixtures are hand-built micro-graphs, not
//! §31 evaluation corpora.

use ontology_application::ApplicationService;
use ontology_core::command::RdfCommand;
use ontology_core::command::{
    CollectionResult, Command, CommandResult, IndexCommand, RetrievalCommand, RetrievalRequest,
};
use ontology_core::evidence::{Evidence, EvidenceContent, EvidenceSet, Metadata, ScoreKind};
use ontology_core::id::Id;
use ontology_core::index::{IndexStatus, ProjectionKind};
use ontology_core::model::{NewInstance, Term};
use ontology_core::operators::{
    fuse, FusionBranch, FusionConfig, FusionMethod, OperatorKind, OperatorRegistry,
    WeightedRetriever,
};
use ontology_core::rdf::OntologyService;
use ontology_core::retrieval::RenderFormat;
use ontology_integration_tests::memory_store_handle;

fn service() -> ApplicationService {
    ApplicationService::new(memory_store_handle())
}

fn ex(local: &str) -> Id {
    Id::new(format!("urn:example:{local}")).expect("example IRI")
}

/// Builds a small supplier graph:
/// acme —manufactures→ widget, eurocorp —manufactures→ widget,
/// widget —kind→ Product.
async fn seeded_service() -> ApplicationService {
    let service = service();
    for (id, label, kind) in [
        ("acme", "Acme Corporation", "Organization"),
        ("eurocorp", "Eurocorp Manufacturing", "Organization"),
        ("widget", "Industrial Widget", "Product"),
    ] {
        service
            .execute(Command::Rdf(RdfCommand::CreateInstance(
                NewInstance::new(ex(id))
                    .with_type(ex(kind))
                    .with_property(ex("name"), Term::string(label)),
            )))
            .await
            .expect("create fixture instance");
    }
    for (subject, predicate, object) in [
        ("acme", "manufactures", "widget"),
        ("eurocorp", "manufactures", "widget"),
    ] {
        service
            .execute(Command::Rdf(RdfCommand::AddStatements {
                id: ex(subject),
                statements: vec![ontology_core::model::StatementInput {
                    predicate: ex(predicate),
                    object: Term::Iri(ex(object)),
                }],
                graph: None,
                source: None,
            }))
            .await
            .expect("add relationship");
    }
    service
}

async fn rebuild(service: &ApplicationService, projection: ProjectionKind) -> Id {
    match service
        .execute(Command::Index(IndexCommand::Rebuild {
            projection,
            source_graph: None,
        }))
        .await
        .expect("rebuild")
    {
        CommandResult::Resource(resource) => Id::new(resource.id).expect("descriptor IRI"),
        other => panic!("expected a descriptor, got {other:?}"),
    }
}

async fn descriptor(
    service: &ApplicationService,
    id: &Id,
) -> ontology_core::index::IndexDescriptor {
    match service
        .execute(Command::Index(IndexCommand::Get { id: id.clone() }))
        .await
        .expect("get descriptor")
    {
        CommandResult::Resource(resource) => {
            serde_json::from_value(resource.resource).expect("descriptor")
        }
        other => panic!("expected a descriptor, got {other:?}"),
    }
}

async fn retrieve(
    service: &ApplicationService,
    operator: &str,
    text: &str,
    limit: usize,
) -> EvidenceSet {
    match service
        .execute(Command::Retrieval(RetrievalCommand::Retrieve(
            RetrievalRequest {
                operator: operator.to_owned(),
                text: text.to_owned(),
                limit: Some(limit),
            },
        )))
        .await
        .expect("retrieve")
    {
        CommandResult::Evidence(evidence) => evidence,
        other => panic!("expected evidence, got {other:?}"),
    }
}

#[tokio::test]
async fn index_rebuilds_are_deterministic_and_replace() {
    let service = seeded_service().await;
    let first_id = rebuild(&service, ProjectionKind::Lexical).await;
    let first = descriptor(&service, &first_id).await;
    let second_id = rebuild(&service, ProjectionKind::Lexical).await;
    let second = descriptor(&service, &second_id).await;

    assert_eq!(
        first.id, second.id,
        "same kind and scope gives the same IRI"
    );
    assert_eq!(
        first.fingerprint, second.fingerprint,
        "rebuild is deterministic"
    );
    assert_eq!(first.records, second.records);
    assert!(first.records >= 3, "labels index every labelled subject");

    match service
        .execute(Command::Index(IndexCommand::List))
        .await
        .expect("list")
    {
        CommandResult::Collection(CollectionResult { count, .. }) => {
            assert_eq!(count, 1, "rebuild replaces the descriptor")
        }
        other => panic!("expected a collection, got {other:?}"),
    }
}

#[tokio::test]
async fn invalidation_is_dependency_directed() {
    let service = seeded_service().await;
    let lexical_id = rebuild(&service, ProjectionKind::Lexical).await;
    let community_id = rebuild(&service, ProjectionKind::Community).await;
    let community = descriptor(&service, &community_id).await;
    let graph_id = community.dependencies[0].clone();

    match service
        .execute(Command::Index(IndexCommand::Invalidate {
            id: graph_id.clone(),
        }))
        .await
        .expect("invalidate")
    {
        CommandResult::Report(report) => assert_eq!(report.affected, 2),
        other => panic!("expected a report, got {other:?}"),
    }
    assert_eq!(
        descriptor(&service, &community_id).await.status,
        IndexStatus::Stale
    );
    assert_eq!(
        descriptor(&service, &lexical_id).await.status,
        IndexStatus::Built,
        "unrelated projections stay fresh"
    );

    // Rebuilding restores freshness without touching the other projection.
    rebuild(&service, ProjectionKind::Community).await;
    assert_eq!(
        descriptor(&service, &community_id).await.status,
        IndexStatus::Built
    );
}

#[tokio::test]
async fn unsupported_projection_reports_its_capability() {
    let service = seeded_service().await;
    assert!(matches!(
        service
            .execute(Command::Index(IndexCommand::Rebuild {
                projection: ProjectionKind::Provenance,
                source_graph: None,
            }))
            .await,
        Err(ontology_core::Error::Unsupported { .. })
    ));
}

#[tokio::test]
async fn operator_catalogue_declares_contracts() {
    let service = service();
    match service
        .execute(Command::Retrieval(RetrievalCommand::OperatorList))
        .await
        .expect("list operators")
    {
        CommandResult::Collection(CollectionResult { count, items, .. }) => {
            assert_eq!(count, 8);
            assert_eq!(items.len(), 8);
        }
        other => panic!("expected a collection, got {other:?}"),
    }

    match service
        .execute(Command::Retrieval(RetrievalCommand::OperatorGet {
            name: "ppr".to_owned(),
        }))
        .await
        .expect("get operator")
    {
        CommandResult::Resource(resource) => {
            let descriptor: ontology_core::operators::OperatorDescriptor =
                serde_json::from_value(resource.resource).expect("operator");
            assert_eq!(descriptor.kind, OperatorKind::Ppr);
            assert!(!descriptor.preconditions.is_empty());
            assert!(
                descriptor.cost.relative > 1.0,
                "PPR is costlier than lookup"
            );
            assert!(descriptor.deterministic);
        }
        other => panic!("expected an operator, got {other:?}"),
    }

    assert!(service
        .execute(Command::Retrieval(RetrievalCommand::OperatorGet {
            name: "does-not-exist".to_owned(),
        }))
        .await
        .is_err());

    // The registry itself declares the same set as the command surface.
    let registry = OperatorRegistry::builtin();
    assert_eq!(registry.names().len(), OperatorKind::ALL.len());
}

#[tokio::test]
async fn vector_operator_has_recall_on_the_fixture() {
    let service = seeded_service().await;
    rebuild(&service, ProjectionKind::Vector).await;
    let evidence = retrieve(&service, "vector", "Acme Corporation", 5).await;
    assert!(
        evidence.items.iter().any(|item| item.id.contains("acme")),
        "the query's own entity is retrieved: {:?}",
        evidence
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>()
    );
    assert!(evidence
        .items
        .iter()
        .all(|item| item.score_kind == Some(ScoreKind::Similarity)));
}

#[tokio::test]
async fn traversal_and_graph_algorithms_reach_neighbours() {
    let service = seeded_service().await;
    rebuild(&service, ProjectionKind::Graph).await;

    let traversal = retrieve(&service, "traversal", "Acme Corporation", 10).await;
    let ids: Vec<&str> = traversal
        .items
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert!(ids.contains(&"urn:example:acme"), "seed retrieved");
    assert!(
        ids.contains(&"urn:example:widget"),
        "one hop reaches the manufactured widget: {ids:?}"
    );

    let ppr = retrieve(&service, "ppr", "Acme Corporation", 10).await;
    assert_eq!(
        ppr.items[0].id, "urn:example:acme",
        "the seed holds the most PageRank mass"
    );
    assert!(ppr.items.iter().any(|item| item.id == "urn:example:widget"));

    let pcst = retrieve(&service, "pcst", "Acme Corporation", 10).await;
    assert!(!pcst.items.is_empty());
    assert!(pcst
        .items
        .iter()
        .all(|item| item.score_kind == Some(ScoreKind::Propagation)));
}

#[tokio::test]
async fn community_and_tree_operators_return_structures() {
    let service = seeded_service().await;
    rebuild(&service, ProjectionKind::Community).await;
    let communities = retrieve(&service, "community", "Acme Manufacturing", 5).await;
    assert!(!communities.items.is_empty());
    assert!(communities
        .items
        .iter()
        .all(|item| matches!(item.content, EvidenceContent::Summary(_))));

    rebuild(&service, ProjectionKind::Tree).await;
    let tree = retrieve(&service, "tree", "Acme", 5).await;
    assert!(
        !tree.items.is_empty(),
        "tree nodes carry labels for matching"
    );
    assert!(tree
        .items
        .iter()
        .all(|item| matches!(item.content, EvidenceContent::TreeNode(_))));
}

#[tokio::test]
async fn sparql_operator_is_read_only() {
    let service = seeded_service().await;
    let evidence = retrieve(
        &service,
        "sparql",
        "SELECT ?s ?p ?o WHERE { GRAPH <urn:onto:data:asserted> { ?s ?p ?o } } LIMIT 5",
        5,
    )
    .await;
    assert!(!evidence.items.is_empty());

    assert!(service
        .execute(Command::Retrieval(RetrievalCommand::Retrieve(
            RetrievalRequest {
                operator: "sparql".to_owned(),
                text: "DELETE WHERE { ?s ?p ?o }".to_owned(),
                limit: None,
            },
        )))
        .await
        .is_err());
}

#[tokio::test]
async fn hybrid_fuses_branches_without_losing_raw_scores() {
    let service = seeded_service().await;
    let hybrid = retrieve(&service, "hybrid", "Acme Corporation", 5).await;
    assert_eq!(
        hybrid.metadata.get("fusion.method").map(String::as_str),
        Some("reciprocalRank"),
        "reciprocal rank is the default"
    );
    let acme = hybrid
        .items
        .iter()
        .find(|item| item.id == "urn:example:acme")
        .expect("seed survives fusion");
    assert_eq!(acme.score_kind, Some(ScoreKind::Relevance));
    assert!(
        !acme.raw_scores.is_empty(),
        "branch signals are preserved beside the fused score"
    );
}

#[tokio::test]
async fn fusion_command_is_deterministic() {
    let service = service();
    let branch = |name: &str, score: f32| FusionBranch {
        name: name.to_owned(),
        evidence: EvidenceSet {
            items: vec![
                Evidence::new("urn:evidence:a", EvidenceContent::Text("Acme".to_owned()))
                    .expect("evidence")
                    .with_score(ScoreKind::Similarity, score),
            ],
            relations: Vec::new(),
            metadata: Metadata::new(),
        },
    };
    let request = |weight: f32| ontology_core::command::FusionRequest {
        branches: vec![branch("vector", 0.9), branch("sparql", 0.5)],
        method: FusionMethod::WeightedScore,
        k: 60.0,
        weights: vec![WeightedRetriever {
            name: "vector".to_owned(),
            weight,
        }],
    };
    let first = match service
        .execute(Command::Retrieval(RetrievalCommand::Fuse(request(1.0))))
        .await
        .expect("fuse")
    {
        CommandResult::Evidence(evidence) => evidence,
        other => panic!("expected evidence, got {other:?}"),
    };
    let second = match service
        .execute(Command::Retrieval(RetrievalCommand::Fuse(request(1.0))))
        .await
        .expect("fuse again")
    {
        CommandResult::Evidence(evidence) => evidence,
        other => panic!("expected evidence, got {other:?}"),
    };
    assert_eq!(first, second, "fusion is deterministic");

    let heavier = match service
        .execute(Command::Retrieval(RetrievalCommand::Fuse(request(10.0))))
        .await
        .expect("fuse weighted")
    {
        CommandResult::Evidence(evidence) => evidence,
        other => panic!("expected evidence, got {other:?}"),
    };
    assert!(
        heavier.items[0].score.unwrap_or(0.0) > first.items[0].score.unwrap_or(0.0),
        "weights change the combined score, never the raw signals"
    );
    assert_eq!(heavier.items[0].raw_scores.len(), 2);
}

#[test]
fn fusion_preserves_kinds_across_branches() {
    let branches = vec![
        FusionBranch {
            name: "vector".to_owned(),
            evidence: EvidenceSet {
                items: vec![
                    Evidence::new("urn:e:1", EvidenceContent::Text("a".to_owned()))
                        .expect("id")
                        .with_score(ScoreKind::Similarity, 0.8),
                ],
                relations: Vec::new(),
                metadata: Metadata::new(),
            },
        },
        FusionBranch {
            name: "ppr".to_owned(),
            evidence: EvidenceSet {
                items: vec![
                    Evidence::new("urn:e:1", EvidenceContent::Text("a".to_owned()))
                        .expect("id")
                        .with_score(ScoreKind::Propagation, 0.3),
                ],
                relations: Vec::new(),
                metadata: Metadata::new(),
            },
        },
    ];
    let fused = fuse(branches, &FusionConfig::default()).expect("fuse");
    let item = &fused.items[0];
    let kinds: Vec<ScoreKind> = item.raw_scores.iter().map(|signal| signal.kind).collect();
    assert!(kinds.contains(&ScoreKind::Similarity));
    assert!(kinds.contains(&ScoreKind::Propagation));
    assert_eq!(item.score_kind, Some(ScoreKind::Relevance));
}

#[tokio::test]
async fn one_retrieval_renders_many_ways() {
    let service = seeded_service().await;
    rebuild(&service, ProjectionKind::Graph).await;
    let evidence = retrieve(&service, "traversal", "Acme Corporation", 10).await;
    let ids: Vec<String> = evidence.items.iter().map(|item| item.id.clone()).collect();

    let mut rendered = Vec::new();
    for format in [
        RenderFormat::Rdf,
        RenderFormat::Json,
        RenderFormat::Table,
        RenderFormat::Chunk,
        RenderFormat::Logical,
        RenderFormat::Tree,
        RenderFormat::Community,
    ] {
        match service
            .execute(Command::Retrieval(RetrievalCommand::Render(
                ontology_core::command::RenderRequest {
                    evidence: evidence.clone(),
                    format,
                },
            )))
            .await
            .expect("render")
        {
            CommandResult::Resource(resource) => {
                let context: ontology_core::retrieval::RenderedContext =
                    serde_json::from_value(resource.resource).expect("rendered context");
                assert_eq!(
                    context.evidence_ids, ids,
                    "{format:?} covers the same evidence without re-retrieval"
                );
                assert_eq!(
                    context.citations.len(),
                    ids.len(),
                    "citations point at every immutable evidence ID"
                );
                rendered.push(context.content);
            }
            other => panic!("expected a rendered context, got {other:?}"),
        }
    }
    assert!(
        rendered
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            > 1,
        "formats produce distinct renderings"
    );
    assert!(
        rendered
            .iter()
            .any(|content| content.contains("urn:example:acme")),
        "at least one rendering names the stable evidence ID"
    );
}
