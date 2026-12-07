//! Phase 11 acceptance: systems, bindings, config, transports, library use.
//!
//! Mock-LLM only: the streaming test drives `/api/v1/query/stream` against
//! the in-repo [`MockLLMBackend`] through an in-process router (no socket,
//! no network, no env keys, no live backend). MCP gates are exercised
//! through [`Policy`](ontology_mcp::Policy) plus the JSONL audit log.
//! Fixtures are hand-built micro-graphs.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use clap::Parser;
use ontology_application::ApplicationService;
use ontology_cli::cli::{self, Action, Cli};
use ontology_core::command::{Command, CommandResult, PipelineCommand, QueryOptions};
use ontology_core::config::Config;
use ontology_core::decision::{QuestionFeatures, ResourceBudget};
use ontology_core::id::Id;
use ontology_core::llm::{BackendChunk, BackendUsage, LLMBackend, MockLLMBackend};
use ontology_core::model::{NewInstance, StatementInput, Term};
use ontology_core::rdf::OntologyService;
use ontology_core::system::{ModelRef, System, SystemBinding};
use ontology_integration_tests::{ex, memory_store_handle};
use ontology_mcp::{AccessMode, Policy};
use tower::ServiceExt;

fn usage() -> BackendUsage {
    BackendUsage {
        input_tokens: 9,
        output_tokens: 4,
        total_tokens: 13,
    }
}

/// Seeds acme —manufactures→ widget with a note, with a mock backend.
async fn mock_service(chunks: Vec<BackendChunk>) -> ApplicationService {
    let backend = Arc::new(MockLLMBackend::new(chunks, usage()));
    let service = ApplicationService::new(memory_store_handle())
        .with_llm_backend(Arc::clone(&backend) as Arc<dyn LLMBackend>, "mock-model");
    for (id, label, kind) in [
        ("acme", "Acme Corporation", "Organization"),
        ("widget", "Industrial Widget", "Product"),
    ] {
        service
            .execute(Command::Rdf(
                ontology_core::command::RdfCommand::CreateInstance(
                    NewInstance::new(ex(id))
                        .with_type(ex(kind))
                        .with_property(ex("name"), Term::string(label)),
                ),
            ))
            .await
            .expect("create fixture instance");
    }
    service
        .execute(Command::Rdf(
            ontology_core::command::RdfCommand::AddStatements {
                id: ex("acme"),
                statements: vec![
                    StatementInput {
                        predicate: ex("manufactures"),
                        object: Term::Iri(ex("widget")),
                    },
                    StatementInput {
                        predicate: ex("note"),
                        object: Term::string("Acme manufactures widgets"),
                    },
                ],
                graph: None,
                source: None,
            },
        ))
        .await
        .expect("add relationship");
    service
}

/// Decodes SSE `data:` frames from a response body.
fn sse_events(body: &str) -> Vec<serde_json::Value> {
    body.split("\n\n")
        .filter_map(|frame| {
            frame
                .lines()
                .find_map(|line| line.strip_prefix("data:"))
                .map(str::trim)
        })
        .filter(|data| !data.is_empty())
        .map(|data| serde_json::from_str(data).expect("SSE JSON event"))
        .collect()
}

#[tokio::test]
async fn http_sse_streams_mock_deltas_then_verified_answer() {
    let service = mock_service(vec![
        BackendChunk::delta("Acme "),
        BackendChunk::delta("makes widgets."),
    ])
    .await;
    let app = Router::new().merge(ontology_api::router(ontology_api::AppState::open(
        Arc::new(service),
    )));
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/query/stream")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "request": { "id": "q1", "text": "Who manufactures widgets?" },
                        "options": {},
                    }))
                    .expect("JSON body"),
                ))
                .expect("request"),
        )
        .await
        .expect("router response");
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get("content-type")
        .expect("content type")
        .to_str()
        .expect("ascii")
        .to_owned();
    assert!(content_type.contains("text/event-stream"), "{content_type}");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let events = sse_events(std::str::from_utf8(&body).expect("utf8"));
    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|event| {
            (event["type"] == "delta")
                .then(|| event["delta"].as_str())
                .flatten()
        })
        .collect();
    assert_eq!(deltas, vec!["Acme ", "makes widgets."]);
    let terminal: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["type"] == "answer")
        .collect();
    assert_eq!(terminal.len(), 1);
    let answer = &terminal[0]["answer"];
    assert_eq!(answer["answer"], "Acme makes widgets.");
    assert!(!answer["abstention"].is_object() || answer["abstention"].is_null());
    assert_eq!(answer["verification"]["verdict"], "verified");
    assert!(!answer["citations"]
        .as_array()
        .expect("citations")
        .is_empty());
}

#[tokio::test]
async fn http_query_translators_share_command_semantics() {
    let service = mock_service(vec![BackendChunk::delta("Acme manufactures widgets.")]).await;
    let app = Router::new().merge(ontology_api::router(ontology_api::AppState::open(
        Arc::new(service),
    )));
    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).expect("JSON body")))
                    .expect("request"),
            )
            .await
            .expect("router response");
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (
            status,
            serde_json::from_slice::<serde_json::Value>(&body).expect("JSON"),
        )
    }
    let (status, value) = call(
        &app,
        "POST",
        "/api/v1/query/plan",
        serde_json::json!({ "request": { "id": "q1", "text": "Who manufactures widgets?" } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert!(!value["stages"].as_array().expect("stages").is_empty());

    let (status, value) = call(
        &app,
        "POST",
        "/api/v1/query/run",
        serde_json::json!({
            "request": { "id": "q1", "text": "Who manufactures widgets?" },
            "options": { "model": "mock-model", "temperature": 0.0 },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["answer"], "Acme manufactures widgets.");

    // Overrides reject degenerate values before planning (validation → 400).
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/query/run",
        serde_json::json!({
            "request": { "id": "q1", "text": "Who manufactures widgets?" },
            "options": { "temperature": -1.0 },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, value) = call(&app, "GET", "/api/v1/query/runs", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["count"], 1);
}

#[test]
fn mcp_confirm_and_dry_run_gates() {
    use ontology_core::command::{ProjectCommand, RdfCommand};
    let read_write = Policy {
        access: AccessMode::ReadWrite,
        ..Policy::default()
    };
    // Destructive actions need the switch and the confirmation together.
    let delete = Command::Rdf(RdfCommand::DeleteInstance {
        id: Id::new("urn:example:x").unwrap(),
        graph: None,
    });
    assert!(read_write.authorize(&delete, true).is_err());
    let destructive = Policy {
        allow_destructive: true,
        ..read_write.clone()
    };
    assert!(destructive.authorize(&delete, false).is_err());
    assert!(destructive.authorize(&delete, true).is_ok());
    // Confirmation-gated (not destructive) actions explain dry_run first.
    let accept = Command::Project(ProjectCommand::Accept {
        deliverable: Id::new("urn:example:d").unwrap(),
        evidence: None,
        criterion: None,
    });
    assert!(Policy::default().authorize(&accept, true).is_err());
    let error = read_write.authorize(&accept, false).expect_err("confirm");
    assert!(error.to_string().contains("dry_run"));
    assert!(read_write.authorize(&accept, true).is_ok());
}

#[test]
fn mcp_audit_log_records_jsonl_outcomes() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("audit.jsonl");
    let policy = Policy {
        audit_log: Some(path.clone()),
        ..Policy::default()
    };
    policy.audit("rdf", "delete", Some("urn:example:x"), None, "denied");
    policy.audit("rdf", "query", None, None, "ok");
    policy.audit("project", "accept", None, None, "dry_run");
    let log = std::fs::read_to_string(&path).expect("audit log");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3);
    let first: serde_json::Value = serde_json::from_str(lines[0]).expect("JSONL");
    assert_eq!(first["tool"], "rdf");
    assert_eq!(first["outcome"], "denied");
    let last: serde_json::Value = serde_json::from_str(lines[2]).expect("JSONL");
    assert_eq!(last["outcome"], "dry_run");
    assert!(last["timestamp"].is_string());
}

#[test]
fn full_config_parses_and_validates() {
    let config = Config::from_toml_str(
        r#"
[context.defaults]
dataset = "urn:example:data"

[index]
tree_fanout = 8

[retrieval]
default_operator = "hybrid"
max_evidence = 25
seed_limit = 5

[system]
default_system = "Engineering GraphRAG"

[query]
max_evidence = 50
"#,
    )
    .expect("parse");
    config.validate().expect("validates");
    assert_eq!(
        config.context.defaults.get("dataset").map(String::as_str),
        Some("urn:example:data")
    );
    assert_eq!(config.index.tree_fanout, 8);
    assert_eq!(config.retrieval.default_operator, "hybrid");
    assert_eq!(config.retrieval.max_evidence, 25);
    assert_eq!(
        config.system.default_system.as_deref(),
        Some("Engineering GraphRAG")
    );
    assert_eq!(config.query.max_evidence, 50);
}

#[test]
fn config_sections_reject_bad_values() {
    let bad = Config::from_toml_str("[retrieval]\ndefault_operator = \"nope\"\n").expect("parse");
    assert!(bad.validate().is_err());
    let bad = Config::from_toml_str("[index]\ntree_fanout = 1\n").expect("parse");
    assert!(bad.validate().is_err());
    let bad = Config::from_toml_str("[system]\ndefault_system = \"\"\n").expect("parse");
    assert!(bad.validate().is_err());
    let bad =
        Config::from_toml_str("[context.defaults]\n\"\" = \"urn:example:data\"\n").expect("parse");
    assert!(bad.validate().is_err());
    let bad = Config::from_toml_str("[retrieval]\nmax_evidence = 0\n").expect("parse");
    assert!(bad.validate().is_err());
}

#[test]
fn from_config_applies_system_default_and_rejects_unknown() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut config = Config::default();
    config.registry.artifact_dir = directory.path().join("artifacts");
    config.system.default_system = Some("ghost-system".to_owned());
    assert!(cubecast::Cubecast::from_config(&config).is_err());
    config.system.default_system = None;
    assert!(cubecast::Cubecast::from_config(&config).is_ok());
}

const EXAMPLE_SYSTEM: &str = r#"# System: Engineering GraphRAG

## Context
- dataset: required

## Operations
- retrieve
- rerank

## Capabilities
- vector retrieval
"#;

#[test]
fn systems_register_bind_use_and_resolve() {
    use ontology_core::llm::LlmConnection;
    let mut service = ApplicationService::new(memory_store_handle());
    let system = System::parse_markdown(EXAMPLE_SYSTEM).expect("parse");
    service.register_system(system).expect("register");
    assert_eq!(
        service.systems().list(),
        vec!["Engineering GraphRAG".to_owned()]
    );
    // No binding yet: validation reports the missing binding.
    assert!(service
        .systems()
        .validate_system("Engineering GraphRAG")
        .is_err());
    service
        .register_binding(SystemBinding {
            system: "Engineering GraphRAG".to_owned(),
            retrievers: vec!["hybrid".to_owned()],
            models: vec![ModelRef {
                role: "answer".to_owned(),
                model: "mock-answer".to_owned(),
                max_tokens: Some(128),
                temperature: None,
            }],
            ..SystemBinding::default()
        })
        .expect("bind");
    service
        .systems()
        .validate_system("Engineering GraphRAG")
        .expect("valid");
    service.use_system("Engineering GraphRAG").expect("use");
    assert_eq!(service.systems().active(), Some("Engineering GraphRAG"));
    let binding = service
        .systems()
        .binding("Engineering GraphRAG")
        .expect("binding");
    assert!(binding
        .resolve_model("answer", &LlmConnection::disabled())
        .is_err());
    let backend = Arc::new(MockLLMBackend::new(Vec::new(), usage()));
    let connection = LlmConnection::external(backend, "conn-model", 64, 0.25);
    let resolved = binding
        .resolve_model("answer", &connection)
        .expect("resolve");
    assert_eq!(resolved.model, "mock-answer");
    assert_eq!(resolved.max_tokens, 128);
    assert_eq!(resolved.temperature, 0.25);
}

fn parse_action(args: &[&str]) -> Action {
    let cli = Cli::try_parse_from(args).expect("parse CLI");
    cli::action(cli.command).expect("build action")
}

#[test]
fn parses_query_and_pipeline_tree() {
    match parse_action(&["onto", "query", "plan", "Who manufactures widgets?"]) {
        Action::Command(invocation) => match invocation.command {
            Command::Query(ontology_core::command::QueryCommand::Plan { request, .. }) => {
                assert_eq!(request.text, "Who manufactures widgets?");
            }
            other => panic!("unexpected command: {other:?}"),
        },
        other => panic!("unexpected action: {other:?}"),
    }
    match parse_action(&[
        "onto",
        "query",
        "run",
        "Who manufactures widgets?",
        "--model",
        "mock-model",
        "--temperature",
        "0.5",
        "--format",
        "json",
        "--max-evidence",
        "5",
        "--stream",
    ]) {
        Action::QueryStream { request, options } => {
            assert_eq!(request.text, "Who manufactures widgets?");
            assert_eq!(options.model.as_deref(), Some("mock-model"));
            assert_eq!(options.temperature, Some(0.5));
            assert_eq!(
                options.format,
                Some(ontology_core::retrieval::RenderFormat::Json)
            );
            assert_eq!(
                options.budget,
                Some(ResourceBudget {
                    max_evidence: 5,
                    ..ResourceBudget::default()
                })
            );
        }
        other => panic!("unexpected action: {other:?}"),
    }
    // Degenerate overrides fail before any command is built (clap parses
    // `nan` as f32; the action builder rejects it).
    let parsed = Cli::try_parse_from(["onto", "query", "run", "q", "--temperature", "nan"])
        .expect("clap parses nan");
    assert!(cli::action(parsed.command).is_err());
    assert!(Cli::try_parse_from(["onto", "query", "run", "q", "--format", "yaml"]).is_err());
    match parse_action(&["onto", "query", "get", "urn:onto:run:1"]) {
        Action::Command(invocation) => {
            assert!(matches!(
                invocation.command,
                Command::Query(ontology_core::command::QueryCommand::Get { .. })
            ));
        }
        other => panic!("unexpected action: {other:?}"),
    }
    let payload = serde_json::json!({
        "definition": { "id": "urn:onto:p:1", "name": "p", "steps": [], "created_at": "2026-01-01T00:00:00Z" },
        "query": { "id": "q1", "text": "q" },
    });
    match parse_action(&["onto", "pipeline", "submit", "--json", &payload.to_string()]) {
        Action::Command(invocation) => match invocation.command {
            Command::Pipeline(PipelineCommand::Submit { definition, .. }) => {
                assert_eq!(definition.id, "urn:onto:p:1");
            }
            other => panic!("unexpected command: {other:?}"),
        },
        other => panic!("unexpected action: {other:?}"),
    }
}

#[test]
fn query_options_carry_no_credentials() {
    let options = QueryOptions {
        features: Some(QuestionFeatures::default()),
        budget: Some(ResourceBudget::default()),
        format: Some(ontology_core::retrieval::RenderFormat::Json),
        policy: Some(ontology_core::query::AnswerPolicy::default()),
        model: Some("mock-model".to_owned()),
        temperature: Some(0.5),
    };
    let rendered = serde_json::to_string(&options).expect("serialize");
    for forbidden in [
        "api_key",
        "secret",
        "password",
        "bearer",
        "credential",
        "private",
    ] {
        assert!(
            !rendered.to_ascii_lowercase().contains(forbidden),
            "options must not carry {forbidden}: {rendered}"
        );
    }
}

#[tokio::test]
async fn context_config_defaults_apply_at_lowest_precedence() {
    use ontology_core::command::ContextCommand;
    use ontology_core::context::DataPoint;
    let config = Config::from_toml_str("[context.defaults]\ndataset = \"urn:example:data\"\n")
        .expect("parse");
    let service =
        ApplicationService::new(memory_store_handle()).with_context_config(&config.context);
    let resolve = |defaults: Vec<DataPoint>| async {
        match service
            .execute(Command::Context(ContextCommand::Resolve {
                ops: Vec::new(),
                defaults,
            }))
            .await
            .expect("resolve")
        {
            CommandResult::Context(result) => result.resolved.expect("resolved"),
            other => panic!("unexpected result: {other:?}"),
        }
    };
    // Config default applies when the request sets nothing.
    let resolved = resolve(Vec::new()).await;
    assert_eq!(resolved.dataset_refs, vec!["urn:example:data".to_owned()]);
    // Refs accumulate low-to-high precedence, so per-request defaults land
    // after (above) the config default.
    let resolved = resolve(vec![DataPoint::literal("dataset", "urn:example:other")]).await;
    assert_eq!(
        resolved.dataset_refs,
        vec![
            "urn:example:data".to_owned(),
            "urn:example:other".to_owned()
        ]
    );
}
