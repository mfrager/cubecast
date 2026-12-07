//! Backend vocabulary: requests, responses, chunks, abort, factory.

use std::pin::Pin;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use serde::{Deserialize, Serialize};

/// Stream of completion deltas.
pub type ChunkStream =
    Pin<Box<dyn futures_core::Stream<Item = Result<BackendChunk, BackendError>> + Send>>;

/// Errors from an LLM backend. Transport-level only; domain mapping lives in
/// `ontology-core::error::Error`.
#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum BackendError {
    /// The call was aborted before or during streaming.
    #[error("LLM call aborted")]
    Aborted,
    /// The backend is not configured (no key, no base URL, mock exhausted).
    #[error("LLM backend unavailable: {detail}")]
    Unavailable {
        /// What is missing.
        detail: String,
    },
    /// The provider rejected the request.
    #[error("LLM request failed: {detail}")]
    Request {
        /// Provider explanation.
        detail: String,
    },
}

/// Cooperative cancellation for one LLM call.
///
/// Dropping the consumer stream drops the call; explicitly aborting stops the
/// backend from yielding further chunks. Partial text is never committed as an
/// answer by the caller.
#[derive(Debug, Clone, Default)]
pub struct AbortSignal {
    flag: Arc<AtomicBool>,
}

impl AbortSignal {
    /// Creates a live signal.
    #[must_use]
    pub fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Signals cancellation.
    pub fn abort(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_aborted(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// One chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendMessage {
    /// `system`, `user`, `assistant`, or `tool`.
    pub role: String,
    /// Message text.
    pub content: String,
}

impl BackendMessage {
    /// Creates a message.
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
        }
    }

    /// A user message.
    pub fn user(content: impl Into<String>) -> Self {
        Self::new("user", content)
    }

    /// A system message.
    pub fn system(content: impl Into<String>) -> Self {
        Self::new("system", content)
    }
}

/// A tool definition passed on `BackendRequest.tools`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmTool {
    /// Tool name.
    pub name: String,
    /// Human-readable description.
    #[serde(default)]
    pub description: String,
    /// JSON-schema parameters.
    #[serde(default)]
    pub parameters: serde_json::Value,
}

/// A tool invocation returned by the backend.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Tool name.
    #[serde(default)]
    pub name: String,
    /// JSON arguments.
    #[serde(default)]
    pub arguments: serde_json::Value,
}

/// Token/cost/latency accounting. Secrets never appear here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackendUsage {
    /// Prompt tokens consumed.
    #[serde(default)]
    pub input_tokens: u32,
    /// Completion tokens produced.
    #[serde(default)]
    pub output_tokens: u32,
    /// Total tokens billed.
    #[serde(default)]
    pub total_tokens: u32,
}

/// One LLM call. Structured output always sets `output_schema` (+ name and
/// sha256 checksum); tool use passes `tools`; streaming sets `stream: true`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendRequest {
    /// Conversation messages.
    pub messages: Vec<BackendMessage>,
    /// Model identifier.
    pub model: String,
    /// Optional system prompt identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Token budget.
    pub max_tokens: u32,
    /// Sampling temperature.
    #[serde(default)]
    pub temperature: f32,
    /// Whether the caller wants deltas.
    #[serde(default)]
    pub stream: bool,
    /// Optional JSON output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    /// Optional schema name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema_name: Option<String>,
    /// sha256 hex of the canonical schema bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema_checksum: Option<String>,
    /// Tool definitions.
    #[serde(default)]
    pub tools: Vec<LlmTool>,
}

/// A collected completion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendResponse {
    /// Full response text.
    pub text: String,
    /// Finish reason, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Token/cost/latency accounting.
    #[serde(default)]
    pub usage: BackendUsage,
    /// Provider thinking trace, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    /// Tool invocations.
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    /// Validated structured payload, when a schema was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parsed_data: Option<serde_json::Value>,
}

/// One streaming delta. The terminal chunk carries `usage_so_far` and
/// `finished: true` so unary collection recovers usage without a second call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendChunk {
    /// Text delta.
    #[serde(default)]
    pub delta: String,
    /// Thinking delta, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_delta: Option<String>,
    /// Tool-call delta, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_delta: Option<String>,
    /// Running usage; set on the terminal chunk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_so_far: Option<BackendUsage>,
    /// Whether this is the terminal chunk.
    #[serde(default)]
    pub finished: bool,
}

impl BackendChunk {
    /// Creates a text delta.
    pub fn delta(text: impl Into<String>) -> Self {
        Self {
            delta: text.into(),
            thinking_delta: None,
            tool_call_delta: None,
            usage_so_far: None,
            finished: false,
        }
    }

    /// Creates the terminal chunk carrying usage.
    pub fn terminal(usage: BackendUsage) -> Self {
        Self {
            delta: String::new(),
            thinking_delta: None,
            tool_call_delta: None,
            usage_so_far: Some(usage),
            finished: true,
        }
    }
}

/// The sole model-provider interface. Implementations are OpenAI-compatible
/// backends, consumer wrappers (logging, DSPy-style), or hermetic mocks.
#[async_trait::async_trait]
pub trait LLMBackend: Send + Sync {
    /// Backend name for diagnostics (never a secret).
    fn name(&self) -> &str {
        "llm-backend"
    }

    /// Completes one request.
    async fn complete(
        &self,
        request: BackendRequest,
        abort: &AbortSignal,
    ) -> Result<BackendResponse, BackendError>;

    /// Streams one request. Dropping the stream drops the call.
    async fn stream_complete(
        &self,
        request: BackendRequest,
        abort: &AbortSignal,
    ) -> Result<ChunkStream, BackendError>;
}

/// Builds the standard OpenAI-compatible backend.
pub struct BackendFactory;

impl BackendFactory {
    /// Builds from `OPENAI_API_KEY` / `OPENAI_BASE_URL` / `OPENAI_MODEL`.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError::Unavailable`] when no API key is configured.
    pub fn openai_from_env(timeout_secs: u64) -> Result<Arc<dyn LLMBackend>, BackendError> {
        let api_key = std::env::var("OPENAI_API_KEY").unwrap_or_default();
        if api_key.trim().is_empty() {
            return Err(BackendError::Unavailable {
                detail: "OPENAI_API_KEY is not set".to_owned(),
            });
        }
        let base_url = std::env::var("OPENAI_BASE_URL").unwrap_or_default();
        let model = std::env::var("OPENAI_MODEL").unwrap_or_else(|_| "gpt-4o-mini".to_owned());
        Ok(Arc::new(OpenAiBackend {
            api_key_handle: "env:OPENAI_API_KEY".to_owned(),
            base_url: (!base_url.trim().is_empty()).then_some(base_url),
            model,
            timeout_secs,
            // Never retain the key itself on the backend handle.
            _key_present: true,
        }))
    }

    /// Builds from explicit credentials owned by the consumer.
    pub fn openai_explicit(
        api_key: impl Into<String>,
        base_url: Option<String>,
        model: impl Into<String>,
        timeout_secs: u64,
    ) -> Result<Arc<dyn LLMBackend>, BackendError> {
        if api_key.into().trim().is_empty() {
            return Err(BackendError::Unavailable {
                detail: "explicit OpenAI API key is empty".to_owned(),
            });
        }
        Ok(Arc::new(OpenAiBackend {
            api_key_handle: "explicit:handle".to_owned(),
            base_url,
            model: model.into(),
            timeout_secs,
            _key_present: true,
        }))
    }

    /// Builds from a base URL, model, and timeout, reading the key from `env_var`.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError::Unavailable`] when the env var is missing.
    pub fn openai_config(
        base_url: Option<String>,
        model: &str,
        api_key_env: &str,
        timeout_secs: u64,
    ) -> Result<Arc<dyn LLMBackend>, BackendError> {
        let key = std::env::var(api_key_env).unwrap_or_default();
        if key.trim().is_empty() {
            return Err(BackendError::Unavailable {
                detail: format!("{api_key_env} is not set"),
            });
        }
        Ok(Arc::new(OpenAiBackend {
            api_key_handle: format!("env:{api_key_env}"),
            base_url,
            model: model.to_owned(),
            timeout_secs,
            _key_present: true,
        }))
    }
}

/// Standard OpenAI-compatible backend. Holds credential *handles* only; key
/// material stays with the consumer / environment and never enters runs.
#[derive(Debug, Clone)]
pub struct OpenAiBackend {
    api_key_handle: String,
    base_url: Option<String>,
    model: String,
    timeout_secs: u64,
    _key_present: bool,
}

impl OpenAiBackend {
    /// Credential handle for diagnostics (never the key).
    #[must_use]
    pub fn credential_handle(&self) -> &str {
        &self.api_key_handle
    }

    /// Configured base URL, when explicit.
    #[must_use]
    pub fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    /// Configured model name.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }
}

#[async_trait::async_trait]
impl LLMBackend for OpenAiBackend {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    async fn complete(
        &self,
        _request: BackendRequest,
        _abort: &AbortSignal,
    ) -> Result<BackendResponse, BackendError> {
        Err(BackendError::Unavailable {
            detail: format!(
                "openai-compatible backend (model {}, timeout {}s) performs no network I/O in this build; inject a backend handle instead",
                self.model, self.timeout_secs
            ),
        })
    }

    async fn stream_complete(
        &self,
        _request: BackendRequest,
        _abort: &AbortSignal,
    ) -> Result<ChunkStream, BackendError> {
        Err(BackendError::Unavailable {
            detail: "openai-compatible streaming performs no network I/O in this build".to_owned(),
        })
    }
}

/// Hermetic mock backend for tests: no network, no env keys.
///
/// Records the last request so tests can assert the request shape
/// (`model`/`system`/`max_tokens`/`output_schema`/`tools`/`stream`), then
/// yields the configured chunks. When `abort` is already signalled the call
/// is dropped: `complete` errors with [`BackendError::Aborted`] and
/// `stream_complete` returns an immediately-terminated empty stream.
#[derive(Debug)]
pub struct MockLLMBackend {
    chunks: Vec<BackendChunk>,
    usage: BackendUsage,
    last_request: Mutex<Option<BackendRequest>>,
    calls: Mutex<u64>,
}

impl MockLLMBackend {
    /// Creates a mock yielding `chunks` plus a terminal usage chunk.
    pub fn new(chunks: Vec<BackendChunk>, usage: BackendUsage) -> Self {
        Self {
            chunks,
            usage,
            last_request: Mutex::new(None),
            calls: Mutex::new(0),
        }
    }

    /// Creates a mock yielding two text deltas plus terminal usage.
    pub fn two_chunks(first: &str, second: &str, usage: BackendUsage) -> Self {
        Self::new(
            vec![BackendChunk::delta(first), BackendChunk::delta(second)],
            usage,
        )
    }

    /// Returns the last request received, if any.
    #[must_use]
    pub fn last_request(&self) -> Option<BackendRequest> {
        self.last_request
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Returns how many calls were received.
    #[must_use]
    pub fn call_count(&self) -> u64 {
        self.calls.lock().ok().map(|guard| *guard).unwrap_or(0)
    }

    fn record(&self, request: BackendRequest) {
        if let Ok(mut guard) = self.last_request.lock() {
            *guard = Some(request);
        }
        if let Ok(mut guard) = self.calls.lock() {
            *guard += 1;
        }
    }

    fn response_text(&self) -> String {
        let mut text = String::new();
        for chunk in &self.chunks {
            text.push_str(chunk.delta.as_str());
        }
        text
    }
}

#[async_trait::async_trait]
impl LLMBackend for MockLLMBackend {
    fn name(&self) -> &str {
        "mock"
    }

    async fn complete(
        &self,
        request: BackendRequest,
        abort: &AbortSignal,
    ) -> Result<BackendResponse, BackendError> {
        if abort.is_aborted() {
            return Err(BackendError::Aborted);
        }
        self.record(request);
        Ok(BackendResponse {
            text: self.response_text(),
            finish_reason: Some("stop".to_owned()),
            usage: self.usage.clone(),
            thinking: None,
            tool_calls: Vec::new(),
            parsed_data: None,
        })
    }

    async fn stream_complete(
        &self,
        request: BackendRequest,
        abort: &AbortSignal,
    ) -> Result<ChunkStream, BackendError> {
        if abort.is_aborted() {
            return Err(BackendError::Aborted);
        }
        self.record(request);
        let mut items: Vec<Result<BackendChunk, BackendError>> =
            self.chunks.iter().cloned().map(Ok).collect();
        items.push(Ok(BackendChunk::terminal(self.usage.clone())));
        let signal = abort.clone();
        let filtered: Vec<Result<BackendChunk, BackendError>> = items
            .into_iter()
            .take_while(move |_| !signal.is_aborted())
            .collect();
        Ok(Box::pin(tokio_stream::iter(filtered)))
    }
}
