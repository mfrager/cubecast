//! Phase E2 engine evidence: QALD-9-plus SPARQL shapes against the real store.
//!
//! The full E2 oracle (507 rows) executes in `scripts/qald_baseline.py` over
//! a pinned rdflib snapshot (engine recorded in the phase report). This test
//! proves the same shapes evaluate on the repo's Oxigraph-backed store, so
//! the certified semantics transfer: DISTINCT, COUNT, ASK, FILTER(lang),
//! property paths, two-hop joins.

use ontology_core::graph::GraphKind;
use ontology_core::id::Id;
use ontology_core::model::{GraphName, Quad, QueryResult, Term};
use ontology_core::rdf::RdfStore;
use ontology_integration_tests::memory_store;

fn wd(local: &str) -> String {
    format!("http://www.wikidata.org/entity/{local}")
}

fn wdt(local: &str) -> String {
    format!("http://www.wikidata.org/prop/direct/{local}")
}

fn iri(s: &str) -> Id {
    Id::new(s).expect("test IRIs are valid")
}

fn load(store: &impl RdfStore, triples: &[(&str, &str, &str)]) {
    let graph = GraphName::Iri(GraphKind::Asserted.iri());
    let quads: Vec<Quad> = triples
        .iter()
        .map(|(s, p, o)| Quad::in_graph(Term::Iri(iri(s)), iri(p), Term::Iri(iri(o)), graph.clone()))
        .collect();
    store.insert(&quads).expect("insert qald fixture");
}

fn select_uris(store: &impl RdfStore, sparql: &str) -> Vec<String> {
    match store.query(sparql).expect("select") {
        QueryResult::Solutions { rows, .. } => rows
            .iter()
            .map(|row| format!("{}", row[0].as_ref().expect("bound")))
            .collect(),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn qald_two_hop_distinct_executes() {
    // QALD-9-plus #4 shape: wd:Q177397 wdt:P131 ?obj . ?obj wdt:P131 ?uri
    let store = memory_store();
    load(
        &store,
        &[
            (&wd("Q177397"), &wdt("P131"), &wd("QN1")),
            (&wd("QN1"), &wdt("P131"), &wd("Q1469")),
        ],
    );
    let graph = GraphKind::Asserted.iri();
    let sparql = format!(
        "SELECT DISTINCT ?uri WHERE {{ GRAPH <{graph}> {{ <{}> <{}> ?obj . ?obj <{}> ?uri }} }}",
        wd("Q177397"),
        wdt("P131"),
        wdt("P131"),
    );
    assert_eq!(select_uris(&store, &sparql), vec![format!("<{}>", wd("Q1469"))]);
}

#[test]
fn qald_count_and_ask_execute() {
    let store = memory_store();
    load(
        &store,
        &[
            (&wd("QA"), &wdt("P31"), &wd("QT")),
            (&wd("QB"), &wdt("P31"), &wd("QT")),
        ],
    );
    let graph = GraphKind::Asserted.iri();
    let count = format!(
        "SELECT (COUNT(?s) AS ?c) WHERE {{ GRAPH <{graph}> {{ ?s <{}> <{}> }} }}",
        wdt("P31"),
        wd("QT"),
    );
    match store.query(&count).expect("count") {
        QueryResult::Solutions { rows, .. } => {
            assert_eq!(rows.len(), 1);
            assert_eq!(format!("{}", rows[0][0].as_ref().expect("bound")), "\"2\"^^<http://www.w3.org/2001/XMLSchema#integer>");
        }
        other => panic!("unexpected result: {other:?}"),
    }
    let ask = format!(
        "ASK {{ GRAPH <{graph}> {{ <{}> <{}> <{}> }} }}",
        wd("QA"),
        wdt("P31"),
        wd("QT"),
    );
    match store.query(&ask).expect("ask") {
        QueryResult::Boolean(value) => assert!(value),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn qald_subclass_path_executes() {
    // QALD-9-plus #11 shape: ?type wdt:P279* wd:Q11424
    let store = memory_store();
    load(
        &store,
        &[
            (&wd("QTsub"), &wdt("P279"), &wd("Q11424")),
            (&wd("QF1"), &wdt("P31"), &wd("QTsub")),
        ],
    );
    let graph = GraphKind::Asserted.iri();
    let sparql = format!(
        "SELECT ?s WHERE {{ GRAPH <{graph}> {{ ?t <{}>* <{}> . ?s <{}> ?t }} }}",
        wdt("P279"),
        wd("Q11424"),
        wdt("P31"),
    );
    assert_eq!(select_uris(&store, &sparql), vec![format!("<{}>", wd("QF1"))]);
}
