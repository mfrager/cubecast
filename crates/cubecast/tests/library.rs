//! The facade crate works as an embeddable library.

use cubecast::core::command::{Command, CommandResult, RdfCommand};
use cubecast::prelude::*;

#[tokio::test]
async fn in_memory_engine_executes_sparql() {
    let engine = Cubecast::in_memory().expect("in-memory engine");

    let result = engine
        .execute(Command::Rdf(RdfCommand::Query {
            sparql: "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 1".to_owned(),
        }))
        .await
        .expect("query");

    assert!(matches!(result, CommandResult::Query(_)));
}

#[tokio::test]
async fn from_store_wraps_a_caller_supplied_store() {
    let store = OxigraphStore::in_memory().expect("store");
    store.bootstrap_schema().expect("schema");

    let engine = Cubecast::from_store(std::sync::Arc::new(store));
    let result = engine
        .execute(Command::Rdf(RdfCommand::Query {
            sparql: "SELECT ?s WHERE { ?s ?p ?o } LIMIT 1".to_owned(),
        }))
        .await
        .expect("query");

    assert!(matches!(result, CommandResult::Query(_)));
}
