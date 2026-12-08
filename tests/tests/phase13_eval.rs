//! Phase E1–E4 eval harness: registry, exact scoring, stage ladder + 50% gate.
//!
//! No LLM, no network: scoring is pure exact-match over supplied gold/pred pairs.

// Engine path (plan §E1 "KB load triples -> Oxigraph"): the same triple-pattern
// semantics the Python baseline mirrors, executed against the real store.

use ontology_eval::{EvalStage, apply_limit, build_report, passes_gate, registry, score_batch};

#[test]
fn registry_lists_four_phases_in_order() {
    let ids: Vec<&str> = registry().iter().map(|spec| spec.id).collect();
    assert_eq!(ids, vec!["metaqa", "qald9plus", "lcquad2", "wikimultihopqa"]);
    for spec in registry() {
        assert!(!spec.hf_dataset.is_empty(), "{}", spec.id);
        assert!(!spec.metric.is_empty(), "{}", spec.id);
    }
}

#[test]
fn stage_ladder_caps_match_plan() {
    assert_eq!(EvalStage::Sample10.limit(), Some(10));
    assert_eq!(EvalStage::Sample100.limit(), Some(100));
    assert_eq!(EvalStage::Full.limit(), None);
    assert_eq!(EvalStage::Final.limit(), None);
    assert_eq!(apply_limit(5000, EvalStage::Sample10), 10);
    assert_eq!(apply_limit(5000, EvalStage::Sample100), 100);
    assert_eq!(apply_limit(5000, EvalStage::Full), 5000);
}

#[test]
fn gate_blocks_below_half_and_passes_at_half() {
    assert!(!passes_gate(0.499));
    assert!(passes_gate(0.50));
    let spec = registry().into_iter().next().expect("metaqa");
    let failing = build_report(&spec, EvalStage::Sample10, 4, 10);
    assert!(!failing.passed);
    let passing = build_report(&spec, EvalStage::Sample10, 5, 10);
    assert!(passing.passed);
}

#[test]
fn exact_scoring_is_set_based_and_case_insensitive() {
    let gold_a = vec!["Acme Corporation".to_owned()];
    let pred_a = vec!["acme corporation".to_owned()];
    let gold_b = vec!["Paris".to_owned()];
    let pred_b = vec!["London".to_owned()];
    let pairs: Vec<(&[String], &[String])> =
        vec![(&gold_a, &pred_a), (&gold_b, &pred_b)];
    let (correct, accuracy) = score_batch(&pairs);
    assert_eq!(correct, 1);
    assert!((accuracy - 0.5).abs() < f64::EPSILON);
}

#[test]
fn metaqa_kb_lookup_executes_against_oxigraph() {
    use ontology_core::graph::GraphKind;
    use ontology_core::model::{GraphName, Quad, QueryResult, Term};
    use ontology_core::rdf::RdfStore;
    use ontology_integration_tests::{ex, memory_store};

    let store = memory_store();
    let graph = GraphName::Iri(GraphKind::Asserted.iri());
    let starred = ex("starred_actors");
    let films = ["film/a", "film/b"];
    let person = ex("person/p");
    let other = ex("person/other");
    let mut quads = Vec::new();
    for film in &films {
        quads.push(Quad::in_graph(
            Term::Iri(ex(film)),
            starred.clone(),
            Term::Iri(person.clone()),
            graph.clone(),
        ));
    }
    quads.push(Quad::in_graph(
        Term::Iri(ex("film/c")),
        starred.clone(),
        Term::Iri(other),
        graph.clone(),
    ));
    store.insert(&quads).expect("insert kb triples");

    // person -> films: SELECT ?s WHERE { ?s starred_actors "Person" }
    let sparql = format!(
        "SELECT ?s WHERE {{ GRAPH <{}> {{ ?s <https://example.org/starred_actors> <https://example.org/person/p> }} }} ORDER BY ?s",
        GraphKind::Asserted.iri()
    );
    match store.query(&sparql).expect("select") {
        QueryResult::Solutions { rows, .. } => {
            let got: Vec<String> = rows
                .iter()
                .map(|row| format!("{}", row[0].as_ref().expect("bound")))
                .collect();
            assert_eq!(got.len(), 2, "both films for the person resolve");
        }
        other => panic!("unexpected result: {other:?}"),
    }
}
