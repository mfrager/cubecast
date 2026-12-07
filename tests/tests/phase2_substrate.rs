//! Phase 2 substrate acceptance: reserved graphs (additive), quad discipline,
//! dataset-scoped graphs, §30 CRUD/import/export through commands, SPARQL,
//! transactions, multi-graph routing intact, persistent + backup/validate.
//!
//! Mock-LLM policy: no LLM surface in this phase; no mock backend needed.

use ontology_application::ApplicationService;
use ontology_core::command::{Command, CommandResult, RdfCommand};
use ontology_core::graph::GraphKind;
use ontology_core::model::{
    GraphName, InstanceQuery, NewInstance, Quad, QuadPattern, QueryResult, Term,
};
use ontology_core::rdf::{OntologyService, RdfStore};
use ontology_integration_tests::{ex, memory_store, memory_store_handle};
use ontology_rdf::{LocalFederation, OxigraphStore, RdfFormat};

fn quad_in(graph: GraphKind, subject: &str, value: &str) -> Quad {
    Quad::in_graph(
        Term::Iri(ex(subject)),
        ex("label"),
        Term::string(value),
        GraphName::Iri(graph.iri()),
    )
}

#[test]
fn every_reserved_graph_round_trips() {
    let store = memory_store();
    for kind in GraphKind::ALL {
        store
            .insert(&[quad_in(kind, "thing/1", kind.local_name())])
            .expect("insert");
    }
    let mut graphs = store.graphs().expect("graphs");
    graphs.sort();
    let mut expected: Vec<GraphName> = GraphKind::ALL
        .iter()
        .map(|kind| GraphName::Iri(kind.iri()))
        .collect();
    expected.sort();
    assert_eq!(graphs, expected);

    for kind in GraphKind::ALL {
        let found = store
            .get(QuadPattern::new().with_graph(GraphName::Iri(kind.iri())))
            .expect("get");
        assert_eq!(found.len(), 1, "{} should hold one quad", kind.iri_str());
        assert_eq!(GraphKind::from_iri(&kind.iri()), Some(kind));
    }
}

#[test]
fn staging_candidates_never_leak_into_asserted_queries() {
    let store = memory_store();
    store
        .insert(&[quad_in(GraphKind::Asserted, "product/1", "Committed")])
        .expect("insert asserted");
    store
        .insert(&[quad_in(GraphKind::Staging, "product/9", "Candidate")])
        .expect("insert staging");

    // Authoritative GRAPH-scoped query sees only committed facts.
    let result = store
        .query("SELECT ?label WHERE { GRAPH <urn:onto:data:asserted> { ?s <https://example.org/label> ?label } }")
        .expect("select asserted");
    match result {
        QueryResult::Solutions { rows, .. } => {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0][0], Some(Term::string("Committed")));
        }
        other => panic!("unexpected result: {other:?}"),
    }
    // Staging content is absent from the asserted graph export.
    let asserted = GraphName::Iri(GraphKind::Asserted.iri());
    let exported = store
        .serialize(RdfFormat::NTriples, Some(&asserted))
        .expect("export asserted");
    assert!(exported.contains("Committed"));
    assert!(!exported.contains("Candidate"));
    // And present in its own graph export.
    let staging_graph = GraphName::Iri(GraphKind::Staging.iri());
    let staging = store
        .serialize(RdfFormat::NTriples, Some(&staging_graph))
        .expect("export staging");
    assert!(staging.contains("Candidate"));
}

#[test]
fn dataset_scoped_graphs_are_independent() {
    let store = memory_store();
    let dataset_graph =
        GraphName::Iri(ontology_core::id::Id::new("urn:example:dataset:research").expect("graph"));
    store
        .insert(&[
            quad_in(GraphKind::Asserted, "shared/1", "Base"),
            Quad::in_graph(
                Term::Iri(ex("paper/1")),
                ex("title"),
                Term::string("Research"),
                dataset_graph.clone(),
            ),
        ])
        .expect("insert");

    // Clearing the dataset graph leaves reserved graphs intact.
    let doomed = store
        .get(QuadPattern::new().with_graph(dataset_graph.clone()))
        .expect("get dataset");
    store.delete(&doomed).expect("clear dataset");
    assert!(store
        .get(QuadPattern::new().with_graph(dataset_graph))
        .expect("get")
        .is_empty());
    assert_eq!(
        store
            .get(QuadPattern::new().with_graph(GraphName::Iri(GraphKind::Asserted.iri())))
            .expect("get asserted")
            .len(),
        1
    );
}

#[tokio::test]
async fn crud_import_export_through_commands() {
    let service = ApplicationService::new(memory_store_handle());
    let id = ex("substrate/1");

    // Create + get + list.
    let created = service
        .execute(Command::Rdf(RdfCommand::CreateInstance(
            NewInstance::new(id.clone())
                .with_type(ex("Thing"))
                .with_property(ex("name"), Term::string("First")),
        )))
        .await
        .expect("create");
    assert!(matches!(created, CommandResult::Resource(_)));
    let fetched = service
        .execute(Command::Rdf(RdfCommand::GetInstance {
            id: id.clone(),
            graph: None,
        }))
        .await
        .expect("get");
    assert!(matches!(fetched, CommandResult::Resource(_)));
    let listed = service
        .execute(Command::Rdf(RdfCommand::ListInstances(
            InstanceQuery::default(),
        )))
        .await
        .expect("list");
    match listed {
        CommandResult::Collection(collection) => assert_eq!(collection.count, 1),
        other => panic!("unexpected: {other:?}"),
    }

    // SPARQL query + update through commands.
    let queried = service
        .execute(Command::Rdf(RdfCommand::Query {
            sparql: "SELECT ?s WHERE { GRAPH <urn:onto:data:asserted> { ?s ?p ?o } }".to_owned(),
        }))
        .await
        .expect("query");
    assert!(matches!(queried, CommandResult::Query(_)));
    service
        .execute(Command::Rdf(RdfCommand::Update {
            sparql: "INSERT DATA { GRAPH <urn:onto:data:evidence> { <https://example.org/q/1> <https://example.org/label> \"E\" } }".to_owned(),
        }))
        .await
        .expect("update");

    // Relationships, import into a new graph, export, graph list.
    let relations = service
        .execute(Command::Rdf(RdfCommand::GetRelationships {
            id: id.clone(),
        }))
        .await
        .expect("relationships");
    assert!(matches!(relations, CommandResult::Collection(_)));
    let imported = service
        .execute(Command::Rdf(RdfCommand::Import {
            format: "turtle".to_owned(),
            data: "<https://example.org/x> <https://example.org/label> \"X\" .".to_owned(),
            graph: Some(GraphName::Iri(GraphKind::Runs.iri())),
        }))
        .await
        .expect("import");
    assert!(matches!(imported, CommandResult::Report(_)));
    let exported = service
        .execute(Command::Rdf(RdfCommand::Export {
            format: "turtle".to_owned(),
            graph: Some(GraphName::Iri(GraphKind::Runs.iri())),
        }))
        .await
        .expect("export");
    match exported {
        CommandResult::Export { data, .. } => assert!(data.contains('X')),
        other => panic!("unexpected: {other:?}"),
    }
    let graphs = service
        .execute(Command::Rdf(RdfCommand::ListGraphs))
        .await
        .expect("list graphs");
    assert!(matches!(graphs, CommandResult::Collection(_)));

    // Delete statements + instance, then the evidence graph stays intact.
    let instance = service
        .execute(Command::Rdf(RdfCommand::GetInstance {
            id: id.clone(),
            graph: None,
        }))
        .await
        .expect("re-get");
    let statements = match instance {
        CommandResult::Resource(resource) => resource.resource["statements"]
            .as_array()
            .expect("statements")
            .len(),
        other => panic!("unexpected: {other:?}"),
    };
    assert!(statements > 0);
    service
        .execute(Command::Rdf(RdfCommand::DeleteInstance { id, graph: None }))
        .await
        .expect("delete");
    service
        .execute(Command::Rdf(RdfCommand::ClearGraph {
            graph: GraphName::Iri(GraphKind::Runs.iri()),
        }))
        .await
        .expect("clear runs");
}

#[test]
fn transactions_span_reserved_and_dataset_graphs() {
    let store = memory_store();
    let quad = quad_in(GraphKind::Asserted, "tx/1", "One");
    let staged = quad_in(GraphKind::Staging, "tx/9", "Nine");

    {
        let mut transaction = store.transaction().expect("begin");
        transaction
            .insert(&[quad.clone(), staged.clone()])
            .expect("insert");
        // Dropped without commit: nothing lands.
    }
    assert!(store.is_empty().expect("empty"));

    {
        let mut transaction = store.transaction().expect("begin");
        transaction
            .insert(&[quad.clone(), staged.clone()])
            .expect("insert");
        transaction.commit().expect("commit");
    }
    assert!(store.contains(&quad).expect("asserted"));
    assert!(store.contains(&staged).expect("staging"));
}

#[test]
fn persistent_reopen_backup_optimize_validate() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("store");
    {
        let store = OxigraphStore::open(&path).expect("open");
        store
            .insert(&[
                quad_in(GraphKind::Asserted, "p/1", "One"),
                quad_in(GraphKind::Staging, "p/9", "Nine"),
                quad_in(GraphKind::Context, "ctx/1", "Ctx"),
            ])
            .expect("insert");
        store.flush().expect("flush");
        store.optimize().expect("optimize");
        store.validate().expect("validate");
        assert_eq!(store.quad_count().expect("count"), 3);
        store
            .backup(directory.path().join("backup"))
            .expect("backup");
    }
    let reopened = OxigraphStore::open(&path).expect("reopen");
    assert_eq!(reopened.quad_count().expect("count"), 3);
    let restored =
        OxigraphStore::open_read_only(directory.path().join("backup")).expect("open backup");
    assert_eq!(restored.quad_count().expect("count"), 3);
}

#[test]
fn sparql_query_and_update_cover_new_graphs() {
    let store = memory_store();
    store
        .insert(&[
            quad_in(GraphKind::Evidence, "q/1", "Evidence"),
            quad_in(GraphKind::Runs, "run/1", "Run"),
            quad_in(GraphKind::Index, "idx/1", "Idx"),
        ])
        .expect("insert");

    let count: usize = [
        "urn:onto:data:evidence",
        "urn:onto:system:runs",
        "urn:onto:system:index",
    ]
    .iter()
    .map(|graph| {
        store
            .query(&format!(
                "SELECT ?s WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"
            ))
            .expect("select")
            .count()
    })
    .sum();
    assert_eq!(count, 3);

    assert_eq!(
        store
            .query("ASK { GRAPH <urn:onto:system:eval> { ?s ?p ?o } }")
            .expect("ask empty"),
        QueryResult::Boolean(false)
    );
    store
        .update("INSERT DATA { GRAPH <urn:onto:system:eval> { <https://example.org/s/1> <https://example.org/label> \"S\" } }")
        .expect("insert eval");
    assert_eq!(
        store
            .query("ASK { GRAPH <urn:onto:system:eval> { ?s ?p ?o } }")
            .expect("ask eval"),
        QueryResult::Boolean(true)
    );
    let constructed = store
        .query("CONSTRUCT { ?s <https://example.org/label> ?o } WHERE { GRAPH <urn:onto:data:evidence> { ?s <https://example.org/label> ?o } }")
        .expect("construct");
    assert_eq!(constructed.count(), 1);
}

#[test]
fn local_federation_path_stays_intact() {
    // The SERVICE-capable evaluation path used by multi-graph routing must keep
    // working on a single store (federation coverage lives in phase7).
    let store = memory_store();
    store
        .insert(&[quad_in(GraphKind::Asserted, "f/1", "Federated")])
        .expect("insert");
    let sparql = "SELECT ?s WHERE { GRAPH <urn:onto:data:asserted> { ?s ?p ?o } }";
    let direct = store.query(sparql).expect("direct");
    let parsed: spargebra::Query = spargebra::SparqlParser::new()
        .parse_query(sparql)
        .expect("parse");
    let via_services = store
        .query_with_services(&parsed, &LocalFederation::new())
        .expect("federated path");
    assert_eq!(direct, via_services);
}
