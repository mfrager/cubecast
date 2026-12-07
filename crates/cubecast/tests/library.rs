//! The facade crate works as an embeddable library.

use std::sync::Arc;

use cubecast::core::command::{Command, CommandResult, QueryCommand, RdfCommand};
use cubecast::core::evidence::QueryRequest;
use cubecast::core::id::Id;
use cubecast::core::llm::{BackendChunk, BackendUsage, MockLLMBackend};
use cubecast::core::model::{NewInstance, StatementInput, Term};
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

/// Mock-LLM injection through the library: the consumer owns the backend
/// (origin `External`), the engine streams the canned chunks end to end.
#[tokio::test]
async fn injected_mock_backend_answers_through_library() {
    let backend = Arc::new(MockLLMBackend::new(
        vec![BackendChunk::delta("Acme manufactures widgets.")],
        BackendUsage {
            input_tokens: 9,
            output_tokens: 4,
            total_tokens: 13,
        },
    ));
    let engine = Cubecast::in_memory()
        .expect("engine")
        .with_llm_backend(backend, "mock-model");
    assert!(engine.service().llm().is_enabled());

    engine
        .execute(Command::Rdf(RdfCommand::CreateInstance(
            NewInstance::new(Id::new("urn:example:acme").expect("id"))
                .with_type(Id::new("urn:example:Organization").expect("id"))
                .with_property(
                    Id::new("urn:example:name").expect("id"),
                    Term::string("Acme"),
                ),
        )))
        .await
        .expect("seed instance");
    engine
        .execute(Command::Rdf(RdfCommand::AddStatements {
            id: Id::new("urn:example:acme").expect("id"),
            statements: vec![StatementInput {
                predicate: Id::new("urn:example:note").expect("id"),
                object: Term::string("Acme manufactures widgets"),
            }],
            graph: None,
            source: None,
        }))
        .await
        .expect("seed note");

    match engine
        .execute(Command::Query(QueryCommand::Run {
            request: QueryRequest::new("q1", "Who manufactures widgets?"),
            options: Default::default(),
        }))
        .await
        .expect("query run")
    {
        CommandResult::Answer(answer) => {
            assert!(!answer.is_abstention());
            assert_eq!(answer.answer, "Acme manufactures widgets.");
        }
        other => panic!("unexpected result: {other:?}"),
    }
    // Library accessors expose the shared service state.
    assert!(!engine.service().runs().list().expect("runs").is_empty());
    assert!(!engine.service().decisions().records().is_empty());
}
