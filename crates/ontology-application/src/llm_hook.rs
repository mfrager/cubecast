//! The single LLM boundary (Phase 8: design §§18.8-18.9).
//!
//! [`AgentStreamLanguageModel`] holds an [`LlmConnection`] cloned from
//! `Cubecast` / `ApplicationService`. `None` inside the connection means
//! disabled: every call returns [`Error::Unavailable`](ontology_core::error::Error::Unavailable)
//! and callers fall back to deterministic behavior. No env var is read, no
//! network call is made, and no key is required while disabled.
//!
//! Conversational turns use a fresh [`AgentStream`] per call (never shared
//! across runs or stages); single-shot calls go through
//! [`LLMBackend::complete`] / [`stream_complete`](LLMBackend::stream_complete)
//! directly. The adapter also implements [`Generator`]: `generate` collects
//! `generate_stream`, and usage from the terminal chunk is recorded on the
//! output.

use std::sync::Arc;

use ontology_core::error::{Error, Result};
use ontology_core::evidence::{Citation, QueryRequest};
use ontology_core::llm::{
    AbortSignal, AgentConfig, AgentStream, BackendChunk, BackendRequest, BackendResponse,
    LLMBackend, LlmConnection, LlmTool,
};
use ontology_core::retrieval::{GenerationContext, GenerationStream, Generator, RenderedContext};
use ontology_core::transform::ExtractedEntity;

/// The sole LLM interface. Disabled by default; no backend, no network.
#[derive(Clone, Debug, Default)]
pub struct AgentStreamLanguageModel {
    connection: LlmConnection,
}

impl AgentStreamLanguageModel {
    /// Creates the adapter over `connection`.
    #[must_use]
    pub fn new(connection: LlmConnection) -> Self {
        Self { connection }
    }

    /// Creates the disabled adapter.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            connection: LlmConnection::disabled(),
        }
    }

    /// Returns the underlying connection.
    #[must_use]
    pub fn connection(&self) -> &LlmConnection {
        &self.connection
    }

    /// Replaces the connection.
    #[must_use]
    pub fn with_connection(mut self, connection: LlmConnection) -> Self {
        self.connection = connection;
        self
    }

    /// Whether an LLM backend is attached (`backend.is_some()`).
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.connection.is_enabled()
    }

    /// Completes one request through the attached backend.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when disabled; propagates backend
    /// failures otherwise.
    pub async fn complete(
        &self,
        request: BackendRequest,
        abort: &AbortSignal,
    ) -> Result<BackendResponse> {
        let backend = self.require_backend()?;
        backend
            .complete(request, abort)
            .await
            .map_err(map_backend_error)
    }

    /// Streams one request through the attached backend. Dropping the stream
    /// drops the call; `abort` propagation stops further chunks.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when disabled; propagates backend
    /// failures otherwise.
    pub async fn stream_complete(
        &self,
        request: BackendRequest,
        abort: &AbortSignal,
    ) -> Result<
        std::pin::Pin<
            Box<
                dyn futures_core::Stream<
                        Item = std::result::Result<
                            BackendChunk,
                            agentstream::backends::BackendError,
                        >,
                    > + Send,
            >,
        >,
    > {
        let backend = self.require_backend()?;
        backend
            .stream_complete(request, abort)
            .await
            .map_err(map_backend_error)
    }

    /// Opens a fresh conversation for one turn. Never shared across runs or
    /// stages: each LLM turn constructs its own `AgentStream`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when disabled.
    pub fn fresh_conversation(&self, max_tokens: u32) -> Result<AgentStream> {
        let backend = self.require_backend()?;
        let config = AgentConfig::new(self.connection.model.clone(), max_tokens)
            .with_temperature(self.connection.temperature);
        Ok(AgentStream::new(config, backend))
    }

    /// Builds the streaming [`BackendRequest`] for one generation turn:
    /// `stream: true`, plus `output_schema` (+ name/checksum) for structured
    /// calls and `tools` for tool use.
    #[must_use]
    pub fn generate_request(
        &self,
        context: &RenderedContext,
        ctx: &GenerationContext,
        system: Option<&str>,
        output_schema: Option<serde_json::Value>,
        output_schema_name: Option<&str>,
        tools: Vec<LlmTool>,
    ) -> BackendRequest {
        self.connection.backend_request(
            context.content.as_str(),
            system,
            Some(ctx.max_tokens),
            Some(ctx.temperature),
            output_schema,
            output_schema_name,
            tools,
        )
    }

    /// Suggests entity mentions for `text`.
    ///
    /// Disabled (or aborted/refused) calls return [`Error::Unavailable`] so
    /// the extraction service falls back to rule-based extractors. Each
    /// non-empty response line becomes one candidate mention.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when disabled, aborted, or refused.
    pub async fn suggest_entities(&self, text: &str) -> Result<Vec<ExtractedEntity>> {
        let backend = self.require_backend()?;
        let request = BackendRequest {
            messages: vec![agentstream::backends::BackendMessage::user(format!(
                "List the named entity mentions in this text, one per line:\n{text}"
            ))],
            model: self.connection.model.clone(),
            system: Some("entity-extraction".to_owned()),
            max_tokens: 256,
            temperature: 0.0,
            stream: false,
            output_schema: None,
            output_schema_name: None,
            output_schema_checksum: None,
            tools: Vec::new(),
        };
        let abort = AbortSignal::new();
        let response = backend
            .complete(request, &abort)
            .await
            .map_err(map_backend_error)?;
        Ok(response
            .text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|mention| ExtractedEntity {
                mention: mention.to_owned(),
                normalized: ontology_core::vocab::normalize_label(mention),
                kind: None,
                confidence: 0.5,
                segment: None,
            })
            .collect())
    }

    fn require_backend(&self) -> Result<Arc<dyn LLMBackend>> {
        self.connection.require_backend()
    }
}

fn map_backend_error(error: agentstream::backends::BackendError) -> Error {
    match error {
        agentstream::backends::BackendError::Aborted => Error::Unavailable {
            operation: "agentstream LLM call aborted".to_owned(),
        },
        agentstream::backends::BackendError::Unavailable { detail } => {
            Error::Unavailable { operation: detail }
        }
        agentstream::backends::BackendError::Request { detail } => Error::query(detail),
    }
}

#[async_trait::async_trait]
impl Generator for AgentStreamLanguageModel {
    async fn generate_stream(
        &self,
        query: &QueryRequest,
        context: &RenderedContext,
        ctx: &GenerationContext,
    ) -> Result<GenerationStream> {
        let backend = self.require_backend()?;
        let system = format!("graphrag-answer:{}", query.id.as_str());
        let request =
            self.generate_request(context, ctx, Some(system.as_str()), None, None, Vec::new());
        if request.stream {
            // The adapter always streams; `generate` collects this stream.
        }
        let abort = AbortSignal::new();
        let chunks = backend
            .stream_complete(request, &abort)
            .await
            .map_err(map_backend_error)?;
        Ok(GenerationStream::new(
            chunks,
            context.citations.clone(),
            context.evidence_ids.clone(),
        ))
    }

    fn generator_id(&self) -> String {
        format!("agentstream:{}", self.connection.model)
    }
}

/// Builds citations for `evidence_ids` (stable-ID citations, never
/// rendered-text hashes).
#[must_use]
pub fn citations_for(evidence_ids: &[String]) -> Vec<Citation> {
    evidence_ids
        .iter()
        .filter_map(|id| Citation::new(id.clone()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_by_default() {
        let hook = AgentStreamLanguageModel::disabled();
        assert!(!hook.is_enabled());
    }

    #[tokio::test]
    async fn disabled_hook_is_unavailable() {
        let hook = AgentStreamLanguageModel::disabled();
        assert!(matches!(
            hook.suggest_entities("Acme").await,
            Err(Error::Unavailable { .. })
        ));
        let abort = AbortSignal::new();
        assert!(matches!(
            hook.complete(
                BackendRequest {
                    messages: Vec::new(),
                    model: String::new(),
                    system: None,
                    max_tokens: 8,
                    temperature: 0.0,
                    stream: true,
                    output_schema: None,
                    output_schema_name: None,
                    output_schema_checksum: None,
                    tools: Vec::new(),
                },
                &abort,
            )
            .await,
            Err(Error::Unavailable { .. })
        ));
        assert!(hook.fresh_conversation(8).is_err());
    }
}
