//! Vendored `agentstream` v2.0.0 surface: the sole LLM interface.
//!
//! The design pins `agentstream` v2.0.0 (`~/Scripts/agentstream`) as the only
//! model-provider interface Cubecast uses. This crate carries the neutral
//! vocabulary verbatim (`LLMBackend`, `BackendRequest` / `BackendResponse` /
//! `BackendChunk`, `AgentConfig` / `AgentStream` / `AgentResponse`,
//! `BackendFactory`, message / `Tool` types) so every GraphRAG stage speaks one
//! dialect and swapping providers means swapping the injected backend, never
//! the traits. Provider specifics (keys, base URLs, timeouts) live only inside
//! the backend instance; secrets are referenced by handle and never enter runs,
//! artifacts, evidence, or logs.

pub mod backends;

pub use backends::{
    AbortSignal, BackendChunk, BackendError, BackendFactory, BackendMessage, BackendRequest,
    BackendResponse, BackendUsage, LLMBackend, LlmTool, ToolCall,
};

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Per-call defaults carried into every turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Model identifier sent as `BackendRequest.model`.
    pub model: String,
    /// Token budget for the call.
    pub max_tokens: u32,
    /// Sampling temperature.
    #[serde(default)]
    pub temperature: f32,
    /// Optional system prompt identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
}

impl AgentConfig {
    /// Creates per-call defaults.
    #[must_use]
    pub fn new(model: impl Into<String>, max_tokens: u32) -> Self {
        Self {
            model: model.into(),
            max_tokens,
            temperature: 0.0,
            system: None,
        }
    }

    /// Overrides the sampling temperature.
    #[must_use]
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature;
        self
    }

    /// Sets the system prompt identifier.
    #[must_use]
    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }
}

/// A single agent turn answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentResponse {
    /// Response text.
    pub text: String,
    /// Finish reason reported by the backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Token/cost/latency accounting.
    #[serde(default)]
    pub usage: BackendUsage,
}

/// A short-lived conversation handle. Never shared across runs or stages:
/// callers build one per LLM turn and drop it afterwards.
pub struct AgentStream {
    config: AgentConfig,
    backend: Arc<dyn LLMBackend>,
    system: Option<String>,
}

impl AgentStream {
    /// Creates a fresh conversation for one turn.
    pub fn new(config: AgentConfig, backend: Arc<dyn LLMBackend>) -> Self {
        Self {
            config,
            backend,
            system: None,
        }
    }

    /// Sets the system prompt for this turn.
    #[must_use]
    pub fn set_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    /// Returns the per-call defaults.
    #[must_use]
    pub fn config(&self) -> &AgentConfig {
        &self.config
    }

    fn request(
        &self,
        messages: Vec<BackendMessage>,
        max_tokens: u32,
        stream: bool,
    ) -> BackendRequest {
        BackendRequest {
            messages,
            model: self.config.model.clone(),
            system: self.system.clone().or_else(|| self.config.system.clone()),
            max_tokens,
            temperature: self.config.temperature,
            stream,
            output_schema: None,
            output_schema_name: None,
            output_schema_checksum: None,
            tools: Vec::new(),
        }
    }

    /// Sends one turn and collects the full response.
    pub async fn send(
        &self,
        messages: Vec<BackendMessage>,
        abort: &AbortSignal,
    ) -> Result<AgentResponse, BackendError> {
        let max_tokens = self.config.max_tokens;
        let response = self
            .backend
            .complete(self.request(messages, max_tokens, false), abort)
            .await?;
        Ok(AgentResponse {
            text: response.text,
            finish_reason: response.finish_reason,
            usage: response.usage,
        })
    }

    /// Sends pre-built messages and collects the full response.
    pub async fn send_messages(
        &self,
        messages: Vec<BackendMessage>,
        abort: &AbortSignal,
    ) -> Result<AgentResponse, BackendError> {
        self.send(messages, abort).await
    }

    /// Streams one turn; chunks are forwarded as they arrive.
    pub async fn send_streaming(
        &self,
        messages: Vec<BackendMessage>,
        abort: &AbortSignal,
    ) -> Result<
        std::pin::Pin<
            Box<dyn futures_core::Stream<Item = Result<BackendChunk, BackendError>> + Send>,
        >,
        BackendError,
    > {
        let max_tokens = self.config.max_tokens;
        self.backend
            .stream_complete(self.request(messages, max_tokens, true), abort)
            .await
    }
}
