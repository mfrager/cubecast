//! Phase E4 engine evidence: 2WikiMultiHopQA evidence paths against the real store.
//!
//! The full E4 baseline (12,576 dev rows) runs in
//! `scripts/wikimultihop_baseline.py` over the per-question text graph
//! (TF-IDF ranking + 2-hop traversal + span extraction; engine recorded in
//! the phase report). This test proves the *graph* half of that pipeline on
//! the repo's Oxigraph-backed store: the `evidences` field of E4 is a list of
//! Wikidata triples (subject, relation, object) that spells out the reasoning
//! path, so a 2-hop traversal plus the same path as a property path must
//! resolve the gold answer object:
//!   1. explicit 2-hop pattern  `<film> <director> ?d . ?d <mother> ?a`
//!      (2Wiki compositional shape, e.g. "Who is the mother of the director
//!      of film Polish-Russian War?");
//!   2. the same chain as a SPARQL property path `<director>/<mother>`,
//!      which is how the Python traversal composes hop1 and hop2;
//!   3. evidence-as-provenance: a reified statement node keeps the sentence
//!      id it was extracted from, so the answer cites its supporting fact.

use ontology_core::graph::GraphKind;
use ontology_core::id::Id;
use ontology_core::model::{GraphName, Literal, Quad, QueryResult, Term};
use ontology_core::rdf::RdfStore;
use ontology_integration_tests::memory_store;

fn iri(s: &str) -> Id {
    Id::new(s).expect("test IRIs are valid")
}

fn ex(local: &str) -> String {
    format!("https://example.org/wikidata/{local}")
}

fn lit(value: &str, language: Option<&str>) -> Term {
    Term::Literal(Literal {
        value: value.to_owned(),
        language: language.map(str::to_owned),
        datatype: None,
    })
}

fn graph() -> GraphName {
    GraphName::Iri(GraphKind::Asserted.iri())
}

fn rows(store: &impl RdfStore, sparql: &str) -> Vec<Vec<String>> {
    match store.query(sparql).expect("query executes") {
        QueryResult::Solutions { rows, .. } => rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| format!("{}", cell.as_ref().expect("bound")))
                    .collect()
            })
            .collect(),
        other => panic!("unexpected result: {other:?}"),
    }
}

fn answer_rows(store: &impl RdfStore, sparql: &str) -> Vec<String> {
    match store.query(sparql).expect("query executes") {
        QueryResult::Solutions { rows, .. } => rows
            .iter()
            .map(|row| {
                let bound = row[0].as_ref().expect("bound");
                match bound {
                    Term::Literal(l) => l.value.clone(),
                    other => format!("{other}"),
                }
            })
            .collect(),
        other => panic!("unexpected result: {other:?}"),
    }
}

/// Fixture for the 2Wiki compositional chain used in the sample10 ladder:
/// film -> director -> mother (gold "Małgorzata Braunek").
fn insert_evidence_chain(store: &impl RdfStore) {
    let g = graph();
    let film = ex("Q_polish_russian_war_film");
    let director = ex("Q_xawery_zulawski");
    let mother = ex("Q_malgorzata_braunek");
    store
        .insert(&[
            Quad::in_graph(
                Term::Iri(iri(&film)),
                iri("http://www.wikidata.org/prop/direct/P57"), // director
                Term::Iri(iri(&director)),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&director)),
                iri("http://www.wikidata.org/prop/direct/P25"), // mother
                Term::Iri(iri(&mother)),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&mother)),
                iri("http://www.w3.org/2000/01/rdf-schema#label"),
                lit("Małgorzata Braunek", Some("en")),
                g,
            ),
        ])
        .expect("insert evidence chain");
}

#[test]
fn wikimultihop_two_hop_evidence_path_resolves_answer() {
    let store = memory_store();
    insert_evidence_chain(&store);
    let g = GraphKind::Asserted.iri();
    let sparql = format!(
        "SELECT ?a WHERE {{ GRAPH <{g}> {{ <{film}> <{p57}> ?d . ?d <{p25}> ?a }} }}",
        film = ex("Q_polish_russian_war_film"),
        p57 = "http://www.wikidata.org/prop/direct/P57",
        p25 = "http://www.wikidata.org/prop/direct/P25",
    );
    let got = rows(&store, &sparql);
    assert_eq!(got.len(), 1, "exactly one director-mother path");
    assert_eq!(got[0][0], format!("<{}>", ex("Q_malgorzata_braunek")));
}

#[test]
fn wikimultihop_evidence_chain_as_property_path_matches_python_traversal() {
    let store = memory_store();
    insert_evidence_chain(&store);
    let g = GraphKind::Asserted.iri();
    // The Python hop1->hop2 traversal is the same composition expressed as a
    // SPARQL property path; both must return the label that the baseline emits.
    let sparql = format!(
        "SELECT ?label WHERE {{ GRAPH <{g}> {{ <{film}> <{p57}>/<{p25}> ?a . ?a <{label}> ?label }} }}",
        film = ex("Q_polish_russian_war_film"),
        p57 = "http://www.wikidata.org/prop/direct/P57",
        p25 = "http://www.wikidata.org/prop/direct/P25",
        label = "http://www.w3.org/2000/01/rdf-schema#label",
    );
    let got = answer_rows(&store, &sparql);
    assert_eq!(got, vec!["Małgorzata Braunek".to_owned()]);
}

#[test]
fn wikimultihop_supporting_fact_provenance_is_queryable() {
    // Evidence-as-provenance (composer4 Level-B evidence-graph conversion):
    // the answer is a reified statement that records the sentence it came
    // from, so supporting_facts can be read back off the store.
    let store = memory_store();
    insert_evidence_chain(&store);
    let g = graph();
    let film = ex("Q_polish_russian_war_film");
    let stmt = format!("{}#statement/P57", film);
    let mother = ex("Q_malgorzata_braunek");
    store
        .insert(&[
            Quad::in_graph(
                Term::Iri(iri(&film)),
                iri("http://www.wikidata.org/prop/P57"),
                Term::Iri(iri(&stmt)),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&stmt)),
                iri("http://www.wikidata.org/prop/statement/P57"),
                Term::Iri(iri(&mother)),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&stmt)),
                iri("https://example.org/ontology/fromSentence"),
                lit("1", None),
                g,
            ),
        ])
        .expect("insert reified evidence");

    let graph_iri = GraphKind::Asserted.iri();
    let sparql = format!(
        "SELECT ?sent WHERE {{ GRAPH <{graph_iri}> {{ <{film}> <{p}> ?s . ?s <{ps}> <{mother}> . ?s <{sent}> ?sent }} }}",
        p = "http://www.wikidata.org/prop/P57",
        ps = "http://www.wikidata.org/prop/statement/P57",
        sent = "https://example.org/ontology/fromSentence",
    );
    let got = answer_rows(&store, &sparql);
    assert_eq!(got, vec!["1".to_owned()], "supporting sentence is recoverable");
}
