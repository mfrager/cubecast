//! Phase 10 acceptance: query run DAG, pipelines, run records, abstention.
//!
//! Mock-LLM only: LLM-path tests use the in-repo [`MockLLMBackend`] with a
//! canned answer chunk; the disabled path falls back to the deterministic
//! template generator. No network, no env keys, no live backend, no §31
//! evaluation corpora. Fixtures are hand-built micro-graphs.

use std::sync::Arc;

use ontology_application::ApplicationService;
use ontology_core::command::{
    Command, CommandResult, PipelineCommand, QueryCommand, QueryOptions, RdfCommand,
};
use ontology_core::decision::{QuestionFeatures, ResourceBudget};
use ontology_core::error::Error;
use ontology_core::evidence::QueryRequest;
use ontology_core::id::Id;
use ontology_core::llm::{BackendChunk, BackendUsage, LLMBackend, MockLLMBackend};
use ontology_core::model::{GraphName, NewInstance, StatementInput, Term};
use ontology_core::pipeline::{PipelineDefinition, PipelineStep, StepOp, StepOutput};
use ontology_core::query::{AbstentionReason, AnswerPolicy, VerificationVerdict};
use ontology_core::rdf::OntologyService;
use ontology_core::retrieval::RenderFormat;
use ontology_core::run::{ArtifactKind, RunKind, RunStatus, StepStatus};
use ontology_integration_tests::{ex, memory_store_handle};

/// acme —manufactures→ widget, eurocorp —manufactures→ widget.
async fn seeded_service() -> ApplicationService {
    let service = ApplicationService::new(memory_store_handle());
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
                statements: vec![StatementInput {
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

fn usage() -> BackendUsage {
    BackendUsage {
        input_tokens: 12,
        output_tokens: 5,
        total_tokens: 17,
    }
}

fn mock_service(chunks: Vec<BackendChunk>) -> ApplicationService {
    let backend = Arc::new(MockLLMBackend::new(chunks, usage()));
    ApplicationService::new(memory_store_handle())
        .with_llm_backend(Arc::clone(&backend) as Arc<dyn LLMBackend>, "mock-model")
}

fn question(id: &str, text: &str) -> QueryRequest {
    QueryRequest::new(id, text)
}

async fn run_question(
    service: &ApplicationService,
    request: QueryRequest,
    options: QueryOptions,
) -> ontology_core::query::VerifiedAnswer {
    match service
        .execute(Command::Query(QueryCommand::Run { request, options }))
        .await
        .expect("query run")
    {
        CommandResult::Answer(answer) => answer,
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn query_plan_routes_to_executable_stages() {
    let service = ApplicationService::new(memory_store_handle());
    let request = question("q1", "Which organizations manufacture products?");
    match service
        .execute(Command::Query(QueryCommand::Plan {
            request,
            features: None,
        }))
        .await
        .expect("plan")
    {
        CommandResult::QueryPlan(plan) => {
            assert_eq!(plan.query_id, "q1");
            assert!(!plan.stages.is_empty());
            plan.validate().expect("valid DAG");
            // Every planned operator resolves in the operator catalogue.
            for stage in &plan.stages {
                let operator = stage.operator.as_ref().expect("operator set");
                assert!(
                    service.retrieval().registry().names().contains(operator),
                    "unknown operator {operator}"
                );
            }
        }
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn query_run_end_to_end_via_mock_stream() {
    let service = mock_service(vec![BackendChunk::delta("Acme manufactures widgets.")]);
    // Seed after wiring the mock so both share one store handle each: the
    // mock service owns its store, so seed through it.
    for (id, label, kind) in [
        ("acme", "Acme Corporation", "Organization"),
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
    service
        .execute(Command::Rdf(RdfCommand::AddStatements {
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
        }))
        .await
        .expect("add relationship");

    let answer = run_question(
        &service,
        question("q1", "Who manufactures widgets?"),
        QueryOptions::default(),
    )
    .await;
    assert!(!answer.is_abstention());
    assert_eq!(answer.answer, "Acme manufactures widgets.");
    assert!(!answer.citations.is_empty());
    // Every citation resolves to an immutable evidence ID.
    let cited: Vec<&str> = answer
        .citations
        .iter()
        .map(|citation| citation.evidence_id.as_str())
        .collect();
    for id in &cited {
        assert!(
            answer.evidence_ids.iter().any(|known| known == id),
            "citation {id} resolves"
        );
    }
    assert_eq!(answer.verification.verdict, VerificationVerdict::Verified);
    // Terminal-chunk usage lands on the run totals.
    assert_eq!(answer.usage.completion_tokens, 5);

    // The run record carries the full lineage.
    let run_id = Id::new(answer.run_id.clone()).expect("run id");
    match service
        .execute(Command::Query(QueryCommand::Get { run_id }))
        .await
        .expect("get run")
    {
        CommandResult::Run(record) => {
            assert_eq!(record.kind, RunKind::Query);
            assert_eq!(record.status, RunStatus::Completed);
            assert!(record.definition.is_some());
            // Evaluation lineage: strategy + definition versions, cost,
            // latency, and the effective whole-store scope.
            assert!(record.versions.contains_key("strategy"));
            assert!(record.versions.contains_key("pipeline-definition"));
            assert!(record.cost.is_some_and(|cost| cost > 0.0));
            assert!(record.latency_ms.is_some());
            // Effective scope: every named graph present in the store.
            let expected_scope = match service
                .execute(Command::Rdf(RdfCommand::ListGraphs))
                .await
                .expect("list graphs")
            {
                CommandResult::Collection(collection) => collection
                    .items
                    .iter()
                    .filter_map(|item| {
                        serde_json::from_value::<GraphName>(item.clone())
                            .ok()
                            .and_then(|name| name.as_iri().map(|iri| iri.as_str().to_owned()))
                    })
                    .collect::<Vec<_>>(),
                other => panic!("unexpected result: {other:?}"),
            };
            assert_eq!(record.scope, expected_scope);
            assert!(record.artifacts.contains_key("query"));
            assert!(record.artifacts.contains_key("evidence"));
            assert!(record.artifacts.contains_key("rendered"));
            assert!(record.artifacts.contains_key("draft"));
            assert_eq!(
                record
                    .artifacts
                    .get("answer")
                    .expect("answer artifact")
                    .kind,
                ArtifactKind::Answer
            );
            assert!(record
                .checkpoints
                .iter()
                .any(|checkpoint| checkpoint.status == StepStatus::Completed));
        }
        other => panic!("unexpected result: {other:?}"),
    }
    // The decision training row completes with a valid outcome.
    let outcome = service
        .decisions()
        .records()
        .last()
        .and_then(|record| record.outcome.clone())
        .expect("decision outcome");
    assert!(outcome.valid);
}

#[tokio::test]
async fn query_run_disabled_llm_uses_template_fallback() {
    let service = seeded_service().await;
    assert!(!service.llm().is_enabled());
    let answer = run_question(
        &service,
        question("q1", "Who manufactures widgets?"),
        QueryOptions::default(),
    )
    .await;
    assert!(!answer.is_abstention());
    assert!(
        answer.answer.contains("evidence item(s)"),
        "template fallback answered: {}",
        answer.answer
    );
    assert!(!answer.citations.is_empty());
    assert_eq!(answer.verification.verdict, VerificationVerdict::Verified);
}

#[tokio::test]
async fn query_run_empty_store_abstains_insufficient_evidence() {
    let service = ApplicationService::new(memory_store_handle());
    let answer = run_question(
        &service,
        question("q1", "Who manufactures widgets?"),
        QueryOptions::default(),
    )
    .await;
    assert!(answer.is_abstention());
    let abstention = answer.abstention.expect("abstention");
    assert_eq!(abstention.reason, AbstentionReason::InsufficientEvidence);
    assert!(answer.answer.is_empty());
    assert!(answer.citations.is_empty());
    // The refusal still leaves a completed run record for evaluation.
    let run_id = Id::new(answer.run_id.clone()).expect("run id");
    match service
        .execute(Command::Query(QueryCommand::Get { run_id }))
        .await
        .expect("get run")
    {
        CommandResult::Run(record) => assert_eq!(record.status, RunStatus::Completed),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn query_run_ambiguous_question_abstains() {
    let service = ApplicationService::new(memory_store_handle());
    let mut features = QuestionFeatures::default();
    features.ambiguity_score = 0.9;
    let answer = run_question(
        &service,
        question("q1", "Who makes it?"),
        QueryOptions {
            features: Some(features),
            ..QueryOptions::default()
        },
    )
    .await;
    assert!(answer.is_abstention());
    assert_eq!(
        answer.abstention.expect("abstention").reason,
        AbstentionReason::Ambiguous
    );
    let outcome = service
        .decisions()
        .records()
        .last()
        .and_then(|record| record.outcome.clone())
        .expect("decision outcome");
    assert!(!outcome.valid);
    assert!(outcome.note.is_some_and(|note| note.contains("abstained")));
}

#[tokio::test]
async fn query_run_unknown_scope_abstains_out_of_scope() {
    let service = seeded_service().await;
    let mut request = question("q1", "Who manufactures widgets?");
    request.constraints.graphs = vec!["urn:example:missing-graph".to_owned()];
    let answer = run_question(&service, request, QueryOptions::default()).await;
    assert!(answer.is_abstention());
    assert_eq!(
        answer.abstention.expect("abstention").reason,
        AbstentionReason::OutOfScope
    );
    // The refused run still records its lineage for evaluation.
    let run_id = Id::new(answer.run_id.clone()).expect("run id");
    match service
        .execute(Command::Query(QueryCommand::Get { run_id }))
        .await
        .expect("get run")
    {
        CommandResult::Run(record) => {
            assert_eq!(record.status, RunStatus::Completed);
            assert!(record.scope.is_empty());
            assert_eq!(record.cost, Some(0.0));
            assert!(record.latency_ms.is_some());
            assert_eq!(
                record.versions.get("path").map(String::as_str),
                Some("pre-generation-abstention")
            );
        }
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn query_run_zero_evidence_budget_abstains() {
    let service = seeded_service().await;
    let answer = run_question(
        &service,
        question("q1", "Who manufactures widgets?"),
        QueryOptions {
            budget: Some(ResourceBudget {
                max_evidence: 0,
                ..ResourceBudget::default()
            }),
            ..QueryOptions::default()
        },
    )
    .await;
    assert!(answer.is_abstention());
    assert_eq!(
        answer.abstention.expect("abstention").reason,
        AbstentionReason::BudgetExceeded
    );
}

#[tokio::test]
async fn query_run_template_opt_out_errors_when_disabled() {
    let service = seeded_service().await;
    let error = service
        .execute(Command::Query(QueryCommand::Run {
            request: question("q1", "Who manufactures widgets?"),
            options: QueryOptions {
                policy: Some(AnswerPolicy {
                    allow_template_when_disabled: false,
                    ..AnswerPolicy::default()
                }),
                ..QueryOptions::default()
            },
        }))
        .await
        .expect_err("disabled LLM without fallback errors");
    assert!(matches!(error, Error::Unavailable { .. }));
}

#[tokio::test]
async fn pipeline_submit_cancel_resume_lifecycle() {
    let service = seeded_service().await;
    // Drive a real query pipeline through submit/cancel/resume: plan first,
    // then build the identical definition the query runner would use.
    let plan = match service
        .execute(Command::Query(QueryCommand::Plan {
            request: question("q1", "Who manufactures widgets?"),
            features: None,
        }))
        .await
        .expect("plan")
    {
        CommandResult::QueryPlan(plan) => plan,
        other => panic!("unexpected result: {other:?}"),
    };
    let definition = PipelineDefinition::for_query_plan(&plan, RenderFormat::Rdf, 4_000);
    let query = question("q1", "Who manufactures widgets?");
    let pending = match service
        .execute(Command::Pipeline(PipelineCommand::Submit {
            definition,
            query,
        }))
        .await
        .expect("submit")
    {
        CommandResult::Run(record) => record,
        other => panic!("unexpected result: {other:?}"),
    };
    assert_eq!(pending.status, RunStatus::Pending);
    // Cancel before start flips the pending run immediately.
    let cancelled = match service
        .execute(Command::Pipeline(PipelineCommand::Cancel {
            run_id: pending.id.clone(),
        }))
        .await
        .expect("cancel")
    {
        CommandResult::Run(record) => record,
        other => panic!("unexpected result: {other:?}"),
    };
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    // Resume reuses no cached artifacts yet (nothing ran) and completes.
    match service
        .execute(Command::Pipeline(PipelineCommand::Resume {
            run_id: pending.id.clone(),
        }))
        .await
        .expect("resume")
    {
        CommandResult::Run(record) => {
            assert_eq!(record.status, RunStatus::Completed);
            assert!(record.artifacts.contains_key("answer"));
            assert_eq!(
                record.artifacts.get("query").expect("query artifact").kind,
                ArtifactKind::Query
            );
        }
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn pipeline_resume_reuses_cached_artifacts_after_failure() {
    let service = seeded_service().await;
    // First step retrieves; the second names an unknown operator and fails.
    // Resume must skip the cached first step instead of re-running it.
    let mut first = PipelineStep::new(
        "retrieve-ok",
        StepOp::Retrieve {
            operator: "hybrid".to_owned(),
            max_evidence: 5,
        },
    );
    first.outputs.push(StepOutput {
        key: "evidence".to_owned(),
        kind: ArtifactKind::Evidence,
    });
    let mut second = PipelineStep::new(
        "retrieve-bad",
        StepOp::Retrieve {
            operator: "no-such-operator".to_owned(),
            max_evidence: 5,
        },
    );
    second.outputs.push(StepOutput {
        key: "evidence-bad".to_owned(),
        kind: ArtifactKind::Evidence,
    });
    second.depends_on = vec!["retrieve-ok".to_owned()];
    let mut definition = PipelineDefinition::new("urn:onto:pipeline:resume-test", "resume");
    definition.steps = vec![first, second];

    let failed = match service
        .execute(Command::Pipeline(PipelineCommand::Run {
            definition,
            query: question("q1", "Who manufactures widgets?"),
        }))
        .await
        .expect_err("unknown operator fails the run")
    {
        Error::Validation { .. } => service
            .runs()
            .list()
            .expect("runs")
            .into_iter()
            .find(|record| record.kind == RunKind::Pipeline)
            .expect("failed run recorded"),
        other => panic!("unexpected error: {other:?}"),
    };
    assert_eq!(failed.status, RunStatus::Failed);
    let run_id = failed.id.clone();

    service
        .execute(Command::Pipeline(PipelineCommand::Resume {
            run_id: run_id.clone(),
        }))
        .await
        .expect_err("still fails on the bad operator");
    let resumed = service.runs().get(&run_id).expect("run record");
    assert_eq!(resumed.status, RunStatus::Failed);
    // The cached first step was skipped, not re-run: exactly one completed
    // checkpoint plus one skipped checkpoint for it.
    let first_checkpoints: Vec<_> = resumed
        .checkpoints
        .iter()
        .filter(|checkpoint| checkpoint.step_id == "retrieve-ok")
        .collect();
    assert!(
        first_checkpoints
            .iter()
            .any(|checkpoint| checkpoint.status == StepStatus::Completed),
        "first attempt completed: {first_checkpoints:?}"
    );
    assert!(
        first_checkpoints
            .iter()
            .any(|checkpoint| checkpoint.status == StepStatus::Skipped),
        "resume skipped the cached step: {first_checkpoints:?}"
    );
    assert!(resumed.artifacts.contains_key("evidence"));
}

#[tokio::test]
async fn run_lists_filter_by_kind() {
    let service = mock_service(vec![BackendChunk::delta("Acme manufactures widgets.")]);
    run_question(
        &service,
        question("q1", "Who manufactures widgets?"),
        QueryOptions::default(),
    )
    .await;
    let queries = match service
        .execute(Command::Query(QueryCommand::List {
            limit: None,
            offset: None,
        }))
        .await
        .expect("query list")
    {
        CommandResult::Collection(collection) => collection,
        other => panic!("unexpected result: {other:?}"),
    };
    assert_eq!(queries.count, 1);
    let pipelines = match service
        .execute(Command::Pipeline(PipelineCommand::List {
            limit: None,
            offset: None,
        }))
        .await
        .expect("pipeline list")
    {
        CommandResult::Collection(collection) => collection,
        other => panic!("unexpected result: {other:?}"),
    };
    assert_eq!(pipelines.count, 0);
}

#[test]
fn query_config_defaults_and_validation() {
    use ontology_core::config::Config;
    let config = Config::from_toml_str("").expect("empty document");
    assert!(config.query.require_citations);
    assert!(config.query.allow_abstention);
    assert_eq!(config.query.max_evidence, 200);
    assert_eq!(config.query.max_tokens, 8_000);
    assert_eq!(config.query.max_stages, 8);
    config.validate().expect("defaults validate");

    let config = Config::from_toml_str("[query]\nmax_evidence = 0\n").expect("section");
    assert!(config.validate().is_err());
    let config = Config::from_toml_str("[query]\nrequire_citations = false\n").expect("section");
    config.validate().expect("opt-out validates");
    assert!(!config.query.require_citations);
}
