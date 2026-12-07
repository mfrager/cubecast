//! Phase 8 acceptance: LLM connection, adapter, streaming Generator.
//!
//! Mock-LLM only: every LLM-path test uses the in-repo [`MockLLMBackend`]
//! (`complete` returns a canned response, `stream_complete` returns canned
//! chunks plus terminal usage). No network, no env keys, no live backend.
//! Deterministic retrieval/rendering paths are covered by earlier phases;
//! fixtures here are hand-built micro-contexts, not §31 evaluation corpora.

use std::sync::Arc;

use ontology_application::{AgentStreamLanguageModel, ApplicationService};
use ontology_core::config::Config;
use ontology_core::error::Error;
use ontology_core::evidence::{Citation, QueryRequest, TokenUsage};
use ontology_core::llm::{
    AbortSignal, BackendChunk, BackendUsage, LlmConnection, LlmOrigin, MockLLMBackend,
};
use ontology_core::retrieval::{
    GenerationContext, GenerationStream, Generator, RenderedContext, TemplateGenerator,
};
use ontology_integration_tests::memory_store_handle;

fn usage() -> BackendUsage {
    BackendUsage {
        input_tokens: 12,
        output_tokens: 5,
        total_tokens: 17,
    }
}

fn rendered() -> RenderedContext {
    RenderedContext {
        content: "acme manufactures widget".to_owned(),
        token_count: 3,
        citations: vec![Citation::new("urn:ev:1").expect("cite")],
        evidence_ids: vec!["urn:ev:1".to_owned()],
    }
}

fn service_with_mock(chunks: Vec<BackendChunk>) -> (ApplicationService, Arc<MockLLMBackend>) {
    let backend = Arc::new(MockLLMBackend::new(chunks, usage()));
    let service = ApplicationService::new(memory_store_handle())
        .with_llm_backend(
            Arc::clone(&backend) as Arc<dyn ontology_core::llm::LLMBackend>,
            "mock-model",
        )
        .with_llm_defaults(64, 0.0);
    (service, backend)
}

#[test]
fn disabled_is_the_default() {
    assert!(!LlmConnection::disabled().is_enabled());
    assert_eq!(LlmConnection::disabled().origin, LlmOrigin::Disabled);

    let service = ApplicationService::new(memory_store_handle());
    assert!(!service.llm().is_enabled());
    assert_eq!(service.llm().origin, LlmOrigin::Disabled);
    assert!(!service.llm_hook().is_enabled());
}

#[test]
fn llm_config_defaults_to_disabled() {
    let config = Config::from_toml_str("").expect("empty document");
    assert!(!config.llm.enabled);
    assert_eq!(config.llm.model, "gpt-4o-mini");
    let connection = LlmConnection::from_llm_config(&config.llm).expect("disabled");
    assert!(!connection.is_enabled());

    let config = Config::from_toml_str(
        "[llm]\nenabled = true\nmodel = \"mock-model\"\nmax_tokens = 64\ntemperature = 0.0\n",
    )
    .expect("llm section");
    assert!(config.llm.enabled);
    config.validate().expect("valid llm section");
}

#[tokio::test]
async fn mock_asserts_request_shape() {
    let (service, backend) = service_with_mock(vec![BackendChunk::delta("hello")]);
    let hook = service.llm_hook();
    assert!(hook.is_enabled());
    assert_eq!(service.llm().origin, LlmOrigin::External);

    let context = rendered();
    let gen = GenerationContext::default();
    let schema = serde_json::json!({"type": "object"});
    let request = hook.generate_request(
        &context,
        &gen,
        Some("answer"),
        Some(schema.clone()),
        Some("answer-schema"),
        Vec::new(),
    );
    assert_eq!(request.model, "mock-model");
    assert_eq!(request.system, Some("answer".to_owned()));
    assert_eq!(request.max_tokens, gen.max_tokens);
    assert!(request.stream);
    assert_eq!(request.output_schema, Some(schema));
    assert_eq!(request.output_schema_name, Some("answer-schema".to_owned()));
    let checksum = request.output_schema_checksum.clone().expect("checksum");
    assert_eq!(checksum.len(), 64);

    let abort = AbortSignal::new();
    hook.complete(request, &abort).await.expect("complete");
    let seen = backend.last_request().expect("request recorded");
    assert_eq!(seen.model, "mock-model");
    assert!(seen.stream);
}

#[tokio::test]
async fn generate_equals_collect_generate_stream() {
    let (service, _) = service_with_mock(vec![
        BackendChunk::delta("acme "),
        BackendChunk::delta("manufactures widget"),
    ]);
    let hook = service.llm_hook();
    let query = QueryRequest::new("q", "What does Acme manufacture?");
    let context = rendered();
    let gen = GenerationContext::default();

    let stream = hook
        .generate_stream(&query, &context, &gen)
        .await
        .expect("stream");
    assert_eq!(stream.evidence_ids, context.evidence_ids);
    assert_eq!(stream.citations, context.citations);
    let collected = stream
        .collect("agentstream:mock-model")
        .await
        .expect("collect");

    let unary = hook
        .generate(&query, &context, &gen)
        .await
        .expect("generate");
    assert_eq!(unary.answer, collected.answer);
    assert_eq!(unary.answer, "acme manufactures widget");
}

#[tokio::test]
async fn usage_is_recorded_from_terminal_chunk() {
    let (service, _) = service_with_mock(vec![BackendChunk::delta("answer")]);
    let hook = service.llm_hook();
    let output = hook
        .generate(
            &QueryRequest::new("q", "q?"),
            &rendered(),
            &GenerationContext::default(),
        )
        .await
        .expect("generate");
    assert_eq!(
        output.usage,
        TokenUsage {
            prompt_tokens: 12,
            completion_tokens: 5,
        }
    );
}

#[tokio::test]
async fn abort_drops_the_call() {
    let (service, backend) = service_with_mock(vec![BackendChunk::delta("late")]);
    let hook = service.llm_hook();
    let aborted = AbortSignal::new();
    aborted.abort();
    assert!(aborted.is_aborted());

    let request = hook.generate_request(
        &rendered(),
        &GenerationContext::default(),
        None,
        None,
        None,
        Vec::new(),
    );
    assert!(matches!(
        hook.complete(request, &aborted).await,
        Err(Error::Unavailable { .. })
    ));
    assert!(hook
        .stream_complete(
            hook.generate_request(
                &rendered(),
                &GenerationContext::default(),
                None,
                None,
                None,
                Vec::new(),
            ),
            &aborted,
        )
        .await
        .is_err());
    // Aborted calls record nothing.
    assert!(backend.last_request().is_none());

    // A live signal still streams after an unrelated abort object was used.
    let live = AbortSignal::new();
    let context = rendered();
    let chunks = hook
        .stream_complete(
            hook.generate_request(
                &context,
                &GenerationContext::default(),
                None,
                None,
                None,
                Vec::new(),
            ),
            &live,
        )
        .await
        .expect("live stream");
    let output = GenerationStream::new(
        chunks,
        context.citations.clone(),
        context.evidence_ids.clone(),
    )
    .collect("agentstream:mock-model")
    .await
    .expect("collect");
    assert_eq!(output.answer, "late");
}

#[tokio::test]
async fn template_stream_shape_is_single_delta_plus_end() {
    let generator = TemplateGenerator::new();
    let context = rendered();
    let query = QueryRequest::new("q", "who?");
    let gen = GenerationContext::default();

    let stream = generator
        .generate_stream(&query, &context, &gen)
        .await
        .expect("stream");
    let collected = stream.collect("template-v1").await.expect("collect");
    let unary = generator
        .generate(&query, &context, &gen)
        .await
        .expect("generate");
    assert_eq!(collected.answer, unary.answer);
    assert!(unary.answer.contains("urn:ev:1"));
    assert_eq!(unary.citations, context.citations);
    assert_eq!(
        unary.metadata.get("generator").map(String::as_str),
        Some("template-v1")
    );
}

#[tokio::test]
async fn fresh_conversation_per_turn_never_shared() {
    let (service, backend) = service_with_mock(vec![BackendChunk::delta("ok")]);
    let hook = service.llm_hook();
    let first = hook.fresh_conversation(32).expect("first turn");
    let second = hook.fresh_conversation(64).expect("second turn");
    assert_eq!(first.config().model, "mock-model");
    assert_eq!(second.config().model, "mock-model");
    assert_eq!(first.config().max_tokens, 32);
    assert_eq!(second.config().max_tokens, 64);

    let abort = AbortSignal::new();
    let response = first
        .send(
            vec![ontology_core::llm::BackendMessage::user("hello")],
            &abort,
        )
        .await
        .expect("send");
    assert_eq!(response.text, "ok");
    assert_eq!(backend.call_count(), 1);
    second
        .send(
            vec![ontology_core::llm::BackendMessage::user("again")],
            &abort,
        )
        .await
        .expect("send");
    assert_eq!(backend.call_count(), 2);
}

#[tokio::test]
async fn disabled_hook_reports_unavailable_without_network() {
    let hook = AgentStreamLanguageModel::disabled();
    let query = QueryRequest::new("q", "q?");
    let context = rendered();
    let gen = GenerationContext::default();
    assert!(matches!(
        hook.generate(&query, &context, &gen).await,
        Err(Error::Unavailable { .. })
    ));
    assert!(matches!(
        hook.generate_stream(&query, &context, &gen).await,
        Err(Error::Unavailable { .. })
    ));
}

#[tokio::test]
async fn external_backend_overrides_llm_config() {
    // `[llm]` disabled plus an injected backend: External wins and the
    // engine is enabled.
    let config = Config::from_toml_str("").expect("defaults");
    let connection = LlmConnection::from_llm_config(&config.llm).expect("disabled");
    assert!(!connection.is_enabled());

    let backend = Arc::new(MockLLMBackend::two_chunks("a", "b", usage()));
    let service = ApplicationService::new(memory_store_handle()).with_llm_backend(
        Arc::clone(&backend) as Arc<dyn ontology_core::llm::LLMBackend>,
        "ext-model",
    );
    assert!(service.llm().is_enabled());
    assert_eq!(service.llm().origin, LlmOrigin::External);
    let output = service
        .llm_hook()
        .generate(
            &QueryRequest::new("q", "q?"),
            &rendered(),
            &GenerationContext::default(),
        )
        .await
        .expect("generate");
    assert_eq!(output.answer, "ab");
}

#[tokio::test]
async fn suggest_entities_uses_mock_when_enabled() {
    let (service, _) = service_with_mock(vec![BackendChunk::delta("Acme Corp\nWidget")]);
    let hook = service.llm_hook();
    let suggested = hook
        .suggest_entities("Acme Corp makes Widget")
        .await
        .expect("suggest");
    assert_eq!(suggested.len(), 2);
    assert_eq!(suggested[0].mention, "Acme Corp");
}
