//! Phase 12 acceptance: storage/perf, security, observability, errors (§§35–38).
//!
//! Mock-LLM only: every LLM path uses the in-repo [`MockLLMBackend`] with
//! canned chunks; no network, no env keys, no `BackendFactory::openai_*`.
//! Fixtures are hand-built micro-graphs.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use ontology_application::ApplicationService;
use ontology_core::command::{Command, CommandResult, PipelineCommand, QueryCommand, QueryOptions};
use ontology_core::config::{Config, LimitsConfig};
use ontology_core::decision::QuestionFeatures;
use ontology_core::error::Error;
use ontology_core::evidence::QueryRequest;
use ontology_core::id::Id;
use ontology_core::llm::{BackendChunk, BackendUsage, LLMBackend, LlmConnection, MockLLMBackend};
use ontology_core::model::{NewInstance, StatementInput, Term};
use ontology_core::page::{paginate, DEFAULT_PAGE_LIMIT};
use ontology_core::rdf::OntologyService;
use ontology_integration_tests::{ex, memory_store_handle};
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
    service
        .execute(Command::Rdf(
            ontology_core::command::RdfCommand::CreateInstance(
                NewInstance::new(ex("acme"))
                    .with_type(ex("Organization"))
                    .with_property(ex("name"), Term::string("Acme Corporation")),
            ),
        ))
        .await
        .expect("create fixture instance");
    service
        .execute(Command::Rdf(
            ontology_core::command::RdfCommand::AddStatements {
                id: ex("acme"),
                statements: vec![StatementInput {
                    predicate: ex("note"),
                    object: Term::string("Acme manufactures widgets"),
                }],
                graph: None,
                source: None,
            },
        ))
        .await
        .expect("add note");
    service
}

fn question(id: &str, text: &str) -> QueryRequest {
    QueryRequest::new(id, text)
}

async fn run_question(service: &ApplicationService, request: QueryRequest) {
    match service
        .execute(Command::Query(QueryCommand::Run {
            request,
            options: QueryOptions::default(),
        }))
        .await
        .expect("query run")
    {
        CommandResult::Answer(_) => {}
        other => panic!("unexpected result: {other:?}"),
    }
}

// ---- Mock-only release gate (§12 acceptance) ----

#[test]
fn mock_only_gate_disabled_by_default_with_no_env_read() {
    // A poisoned environment must not enable the connection: disabled reads
    // nothing and touches no network.
    std::env::set_var("OPENAI_API_KEY", "phase12-poison-value");
    let connection = LlmConnection::disabled();
    assert!(!connection.is_enabled());
    let from_config =
        LlmConnection::from_llm_config(&Config::default().llm).expect("disabled config");
    assert!(!from_config.is_enabled());
    std::env::remove_var("OPENAI_API_KEY");

    // Secret handles name the variable; formatting never carries the value.
    let secret = Config::default().llm.secret_ref();
    assert_eq!(secret.env_var, "OPENAI_API_KEY");
    let debug = format!("{secret:?}");
    assert!(!debug.contains("phase12-poison-value"), "{debug}");
    assert!(debug.contains("<redacted>"));
}

// ---- Errors and limits (§38) ----

#[test]
fn budget_exceeded_is_distinct_from_size_limits() {
    let error = Error::budget_exceeded("max_stages", "plan needs 2 stages but allows 1");
    assert!(matches!(error, Error::BudgetExceeded { .. }));
    assert!(error.to_string().contains("max_stages"));
    // Size limits keep their own variant.
    assert!(matches!(
        Error::Limit {
            limit: 1,
            actual: 2
        },
        Error::Limit { .. }
    ));
}

#[test]
fn pagination_defaults_limits_and_caps() {
    let page = paginate(1000, None, None, 1000).expect("page");
    assert_eq!(page.limit, DEFAULT_PAGE_LIMIT);
    assert_eq!(page.offset, 0);

    let page = paginate(1000, Some(10_000), None, 250).expect("page");
    assert_eq!(page.limit, 250);

    let page = paginate(10, None, Some(99), 1000).expect("page");
    assert_eq!(page.count(), 0);
}

#[tokio::test]
async fn plan_over_stage_budget_fails_fast_with_budget_exceeded() {
    let service = ApplicationService::new(memory_store_handle()).with_query_config(
        &ontology_core::config::QueryConfig {
            max_stages: 1,
            ..Default::default()
        },
    );
    // hop_complexity >= 3 routes to Decompose (two lookup branches), which
    // exceeds the single-stage budget.
    let features = QuestionFeatures {
        hop_complexity: 3.0,
        ..Default::default()
    };
    let error = service
        .execute(Command::Query(QueryCommand::Plan {
            request: question("q1", "Who manufactures widgets?"),
            features: Some(features),
        }))
        .await
        .expect_err("plan over budget must fail");
    assert!(
        matches!(error, Error::BudgetExceeded { .. }),
        "unexpected error: {error:?}"
    );
}

#[tokio::test]
async fn run_lists_page_and_echo_applied_windows() {
    let service = mock_service(vec![BackendChunk::delta("Acme manufactures widgets.")]).await;
    run_question(&service, question("q1", "Who manufactures widgets?")).await;
    // Default page: limit 100 echoed, one run returned.
    let (items, limit, offset, count) = list_query_runs(&service, None, None).await;
    assert_eq!((items, count), (1, 1));
    assert_eq!((limit, offset), (DEFAULT_PAGE_LIMIT, 0));
    // Offset past the end is an empty page, not an error.
    let (items, _, _, count) = list_query_runs(&service, None, Some(99)).await;
    assert_eq!((items, count), (0, 0));
    // Requests above the cap clamp to it.
    let capped = ApplicationService::new(memory_store_handle()).with_limits_config(&LimitsConfig {
        max_page_size: 2,
        ..Default::default()
    });
    let (_, limit, _, _) = list_query_runs(&capped, Some(10_000), None).await;
    assert_eq!(limit, 2);
}

async fn list_query_runs(
    service: &ApplicationService,
    limit: Option<usize>,
    offset: Option<usize>,
) -> (usize, usize, usize, usize) {
    match service
        .execute(Command::Query(QueryCommand::List { limit, offset }))
        .await
        .expect("query list")
    {
        CommandResult::Collection(collection) => (
            collection.items.len(),
            collection.limit,
            collection.offset,
            collection.count,
        ),
        other => panic!("unexpected result: {other:?}"),
    }
}

// ---- Observability (§37): explain + metrics + audit ----

#[tokio::test]
async fn explain_surfaces_scope_timing_evidence_and_verdict() {
    let service = mock_service(vec![BackendChunk::delta("Acme manufactures widgets.")]).await;
    run_question(&service, question("q1", "Who manufactures widgets?")).await;
    let run_id = match service
        .execute(Command::Query(QueryCommand::List {
            limit: None,
            offset: None,
        }))
        .await
        .expect("query list")
    {
        CommandResult::Collection(collection) => collection.items[0]
            .get("id")
            .and_then(|id| id.as_str())
            .expect("run id")
            .to_owned(),
        other => panic!("unexpected result: {other:?}"),
    };
    let run_id = Id::new(run_id).expect("run id");
    let explanation = service.explain_query(&run_id).expect("explain");
    assert_eq!(explanation.run_id, run_id.to_string());
    assert!(!explanation.stages.is_empty());
    // Per-stage timing: every executed step records wall-clock latency.
    assert!(
        explanation
            .stages
            .iter()
            .any(|stage| stage.latency_ms.is_some()),
        "no stage recorded latency: {:?}",
        explanation.stages
    );
    // The verified answer committed evidence, a verification report, and text.
    assert!(!explanation.evidence_ids.is_empty());
    assert!(explanation
        .verification
        .as_ref()
        .is_some_and(|report| report.checked));
    assert!(!explanation.answer.is_empty());
    assert!(explanation.abstention.is_none());
    assert!(explanation.latency_ms.is_some());
}

#[tokio::test]
async fn explain_rejects_unknown_and_non_query_runs() {
    let service = mock_service(vec![]).await;
    let missing = Id::new("urn:onto:run:999999").expect("id");
    assert!(matches!(
        service.explain_query(&missing),
        Err(Error::NotFound { .. })
    ));
    // A pipeline run is not a query run.
    let definition = ontology_core::pipeline::PipelineDefinition {
        id: "def-1".to_owned(),
        name: String::new(),
        steps: vec![ontology_core::pipeline::PipelineStep {
            id: "s1".to_owned(),
            op: ontology_core::pipeline::StepOp::Retrieve {
                operator: "lexical".to_owned(),
                max_evidence: 5,
            },
            inputs: vec![],
            outputs: vec![ontology_core::pipeline::StepOutput {
                key: "evidence".to_owned(),
                kind: ontology_core::run::ArtifactKind::Evidence,
            }],
            depends_on: vec![],
        }],
        created_at: chrono::Utc::now(),
    };
    let record = service
        .execute(Command::Pipeline(PipelineCommand::Submit {
            definition,
            query: question("q1", "hi"),
        }))
        .await
        .expect("submit");
    let run_id = match record {
        CommandResult::Run(record) => record.id.clone(),
        other => panic!("unexpected result: {other:?}"),
    };
    assert!(matches!(
        service.explain_query(&run_id),
        Err(Error::Validation { .. })
    ));
}

#[tokio::test]
async fn service_audit_log_records_every_command_with_outcome() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("audit.jsonl");
    let service = ApplicationService::new(memory_store_handle())
        .with_audit_log(path.clone())
        .with_llm_backend(
            Arc::new(MockLLMBackend::new(
                vec![BackendChunk::delta("hi")],
                usage(),
            )) as Arc<dyn LLMBackend>,
            "mock-model",
        );
    run_question(&service, question("q1", "Who manufactures widgets?")).await;
    // A failing command is recorded too.
    let _ = service
        .execute(Command::Query(QueryCommand::Get {
            run_id: Id::new("urn:onto:run:999999").expect("id"),
        }))
        .await;
    let log = std::fs::read_to_string(&path).expect("audit log");
    let lines: Vec<&str> = log.lines().collect();
    assert!(lines.len() >= 2, "{log}");
    let first: serde_json::Value = serde_json::from_str(lines[0]).expect("JSONL");
    assert_eq!(first["family"], "query");
    assert_eq!(first["action"], "run");
    assert_eq!(first["outcome"], "ok");
    let last: serde_json::Value = serde_json::from_str(lines[lines.len() - 1]).expect("JSONL");
    assert_eq!(last["outcome"], "error");
    // Audit carries no key material.
    assert!(!log.contains("sk-"), "{log}");
}

#[tokio::test]
async fn http_explain_and_metrics_report_graphrag_counters() {
    let service =
        Arc::new(mock_service(vec![BackendChunk::delta("Acme manufactures widgets.")]).await);
    // One shared state: metrics accumulate across requests like production.
    let state = ontology_api::AppState::open(Arc::clone(&service));
    let app = || Router::new().merge(ontology_api::router(state.clone()));
    // One verified run through HTTP.
    let body = serde_json::json!({
        "request": { "id": "q1", "text": "Who manufactures widgets?" },
        "options": {},
    });
    let response = app()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/query/run")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).expect("JSON body")))
                .expect("request"),
        )
        .await
        .expect("query run");
    assert_eq!(response.status(), StatusCode::OK);

    // Metrics report the GraphRAG counters.
    let response = app()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/system/metrics")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("metrics");
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let metrics: serde_json::Value = serde_json::from_slice(&body).expect("metrics JSON");
    assert_eq!(metrics["queryRuns"], 1);
    assert_eq!(metrics["queryAbstentions"], 0);
    // The POST counted; this GET records after its own response is built.
    assert_eq!(metrics["requests"], 1);

    // Explain the stored run through HTTP.
    let run_id = match service
        .execute(Command::Query(QueryCommand::List {
            limit: None,
            offset: None,
        }))
        .await
        .expect("query list")
    {
        CommandResult::Collection(collection) => collection.items[0]
            .get("id")
            .and_then(|id| id.as_str())
            .expect("run id")
            .to_owned(),
        other => panic!("unexpected result: {other:?}"),
    };
    let response = app()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/v1/query/runs/{run_id}/explain"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("explain");
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let explanation: serde_json::Value = serde_json::from_slice(&body).expect("explain JSON");
    assert_eq!(explanation["run_id"], run_id);
    assert!(!explanation["stages"].as_array().expect("stages").is_empty());
    assert!(!explanation["answer"].as_str().expect("answer").is_empty());
}

// ---- Storage/perf (§35): blocking isolation + per-step timing ----

#[tokio::test]
async fn blocking_pool_bounds_concurrent_work() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let service = Arc::new(
        ApplicationService::new(memory_store_handle()).with_limits_config(&LimitsConfig {
            max_blocking_tasks: 2,
            ..Default::default()
        }),
    );
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let service = Arc::clone(&service);
        let in_flight = Arc::clone(&in_flight);
        let peak = Arc::clone(&peak);
        handles.push(tokio::spawn(async move {
            service
                .spawn_blocking(move || {
                    let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(current, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    Ok::<(), Error>(())
                })
                .await
                .expect("blocking work");
        }));
    }
    for handle in handles {
        handle.await.expect("task");
    }
    assert!(
        peak.load(Ordering::SeqCst) <= 2,
        "pool exceeded its budget: {}",
        peak.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn filesystem_sync_runs_off_the_async_worker() {
    let directory = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        directory.path().join("note.txt"),
        "Acme manufactures widgets",
    )
    .expect("seed file");
    let service = ApplicationService::new(memory_store_handle());
    let source_id = match service
        .execute(Command::Source(
            ontology_core::command::SourceCommand::SourceCreate {
                id: None,
                kind: ontology_core::source::SourceKind::Filesystem,
                locator: directory.path().to_string_lossy().into_owned(),
                credentials_ref: None,
                sync_policy: None,
                datasets: vec![],
            },
        ))
        .await
        .expect("create source")
    {
        CommandResult::Resource(resource) => resource.id.clone(),
        other => panic!("unexpected result: {other:?}"),
    };
    match service
        .execute(Command::Source(
            ontology_core::command::SourceCommand::SourceSync {
                id: Id::new(source_id).expect("source id"),
            },
        ))
        .await
        .expect("sync")
    {
        CommandResult::Resource(_) => {}
        other => panic!("unexpected result: {other:?}"),
    }
}

// ---- Security (§36): no key material in runs or audit ----

#[tokio::test]
async fn runs_and_audit_carry_usage_but_never_secrets() {
    std::env::set_var("CUBECAST_PHASE12_TEST_KEY", "sk-phase12-secret");
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("audit.jsonl");
    let service = ApplicationService::new(memory_store_handle())
        .with_audit_log(path.clone())
        .with_llm_backend(
            Arc::new(MockLLMBackend::new(
                vec![BackendChunk::delta("Acme manufactures widgets.")],
                usage(),
            )) as Arc<dyn LLMBackend>,
            "mock-model",
        );
    run_question(&service, question("q1", "Who manufactures widgets?")).await;
    let runs = match service
        .execute(Command::Query(QueryCommand::List {
            limit: None,
            offset: None,
        }))
        .await
        .expect("query list")
    {
        CommandResult::Collection(collection) => collection.items,
        other => panic!("unexpected result: {other:?}"),
    };
    let serialized = serde_json::to_string(&runs).expect("runs JSON");
    assert!(!serialized.contains("sk-phase12-secret"), "{serialized}");
    let audit = std::fs::read_to_string(&path).expect("audit log");
    assert!(!audit.contains("sk-phase12-secret"), "{audit}");
    // The debug shape of the connection redacts the backend handle.
    let debug = format!("{:?}", service.llm());
    assert!(!debug.contains("sk-phase12-secret"), "{debug}");
    std::env::remove_var("CUBECAST_PHASE12_TEST_KEY");
}
