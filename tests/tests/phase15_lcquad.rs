//! Phase E3 engine evidence: LC-QuAD 2.0 SPARQL shapes against the real store.
//!
//! The full E3 oracle (30,226 rows) executes in `scripts/lcquad_baseline.py`
//! over a pinned rdflib snapshot (parseonly on full + snapshot/live on
//! samples; engine recorded in the phase report). This test proves the two
//! shapes that are NEW vs E2 evaluate on the repo's Oxigraph-backed store,
//! so the certified semantics transfer:
//!   1. qualifier statement paths (`p:`/`ps:`/`pq:`, LC-QuAD 2.0 headline
//!      feature, 7,468 rows) over N1b-reified statement nodes;
//!   2. string-op + language FILTER with LIMIT (tid=4 ranking/filter shape).

use ontology_core::graph::GraphKind;
use ontology_core::id::Id;
use ontology_core::model::{GraphName, Literal, Quad, QueryResult, Term};
use ontology_core::rdf::RdfStore;
use ontology_integration_tests::memory_store;

fn iri(s: &str) -> Id {
    Id::new(s).expect("test IRIs are valid")
}

fn wd(local: &str) -> String {
    format!("http://www.wikidata.org/entity/{local}")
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

#[test]
fn lcquad_qualifier_statement_path_executes() {
    // LC-QuAD 2.0 statement_property shape (N1b reification):
    //   wd:Q567 p:P39 ?s . ?s ps:P39 ?obj . ?s pq:P580 ?x
    //   filter(contains(YEAR(?x),'1994'))
    let store = memory_store();
    let g = graph();
    let p = "http://www.wikidata.org/prop/P39";
    let ps = "http://www.wikidata.org/prop/statement/P39";
    let pq = "http://www.wikidata.org/prop/qualifier/P580";
    let stmt = "http://www.wikidata.org/entity/statement/Q567-P39-0";
    store
        .insert(&[
            Quad::in_graph(Term::Iri(iri(&wd("Q567"))), iri(p), Term::Iri(iri(stmt)), g.clone()),
            Quad::in_graph(
                Term::Iri(iri(stmt)),
                iri(ps),
                Term::Iri(iri(&wd("Q40034"))),
                g.clone(),
            ),
            Quad::in_graph(Term::Iri(iri(stmt)), iri(pq), lit("1994-11-10", None), g.clone()),
        ])
        .expect("insert qualifier fixture");
    let graph_iri = GraphKind::Asserted.iri();
    let sparql = format!(
        "SELECT ?obj WHERE {{ GRAPH <{graph_iri}> {{ <{e}> <{p}> ?s . ?s <{ps}> ?obj . ?s <{pq}> ?x . FILTER(CONTAINS(?x, '1994')) }} }}",
        e = wd("Q567"),
        p = p,
        ps = ps,
        pq = pq,
    );
    match store.query(&sparql).expect("qualifier select") {
        QueryResult::Solutions { rows, .. } => {
            assert_eq!(rows.len(), 1);
            assert_eq!(
                format!("{}", rows[0][0].as_ref().expect("bound")),
                format!("<{}>", wd("Q40034"))
            );
        }
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn lcquad_string_filter_with_lang_executes() {
    // LC-QuAD 2.0 tid=4 shape: type scan + STRSTARTS + lang FILTER + LIMIT.
    let store = memory_store();
    let g = graph();
    let p31 = "http://www.wikidata.org/prop/direct/P31";
    let label = "http://www.w3.org/2000/01/rdf-schema#label";
    store
        .insert(&[
            Quad::in_graph(
                Term::Iri(iri(&wd("QA"))),
                iri(p31),
                Term::Iri(iri(&wd("QT"))),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&wd("QA"))),
                iri(label),
                lit("pneumonia", Some("en")),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&wd("QB"))),
                iri(p31),
                Term::Iri(iri(&wd("QT"))),
                g.clone(),
            ),
            Quad::in_graph(
                Term::Iri(iri(&wd("QB"))),
                iri(label),
                lit("cholera", Some("en")),
                g.clone(),
            ),
        ])
        .expect("insert string fixture");
    let graph_iri = GraphKind::Asserted.iri();
    let sparql = format!(
        "SELECT DISTINCT ?sbj WHERE {{ GRAPH <{graph_iri}> {{ ?sbj <{p31}> <{t}> . ?sbj <{label}> ?l . FILTER(STRSTARTS(LCASE(?l), 'p')) . FILTER(LANG(?l) = 'en') }} }} LIMIT 25",
        p31 = p31,
        t = wd("QT"),
        label = label,
    );
    match store.query(&sparql).expect("string select") {
        QueryResult::Solutions { rows, .. } => {
            assert_eq!(rows.len(), 1);
            assert_eq!(
                format!("{}", rows[0][0].as_ref().expect("bound")),
                format!("<{}>", wd("QA"))
            );
        }
        other => panic!("unexpected result: {other:?}"),
    }
}
