//! LLM connection: one struct plus origin flag (Phase 8: design §§18.8-18.9).
//!
//! The sole model-provider interface is the vendored `agentstream` v2.0.0
//! surface, re-exported here verbatim. [`LlmConnection`] holds one optional
//! `Arc<dyn LLMBackend>` plus model/defaults and an [`LlmOrigin`] flag.
//! `Disabled` is the default: no env is read, no network runs, and every
//! LLM-backed adapter returns [`Error::Unavailable`](crate::error::Error::Unavailable)
//! or falls back to deterministic behavior. `Internal` means cubecast built
//! the backend from `[llm]` config; `External` means the consumer injected it
//! via `with_llm_backend` and it overrides `[llm]`. Behavior gates only on
//! [`LlmConnection::is_enabled`] (`backend.is_some()`); the flag is provenance
//! metadata for diagnostics.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use agentstream::backends::{
    AbortSignal, BackendChunk, BackendError, BackendFactory, BackendMessage, BackendRequest,
    BackendResponse, BackendUsage, LLMBackend, LlmTool, MockLLMBackend, ToolCall,
};
pub use agentstream::{AgentConfig, AgentResponse, AgentStream};

use crate::config::LlmConfig;
use crate::error::{Error, Result};

/// Where the LLM handle came from. Origin only: never matched for behavior
/// except diagnostics and precedence (`External` overrides `[llm]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LlmOrigin {
    /// No backend (`backend: None`). The default.
    #[default]
    Disabled,
    /// Built by cubecast from `[llm]` config via `BackendFactory`.
    Internal,
    /// Injected by the consumer via `with_llm_backend`.
    External,
}

/// One struct owning every LLM decision: optional backend plus model/defaults
/// and the origin flag.
#[derive(Clone)]
pub struct LlmConnection {
    /// The injected or config-built backend; `None` means disabled.
    pub backend: Option<Arc<dyn LLMBackend>>,
    /// Model identifier sent as `BackendRequest.model`.
    pub model: String,
    /// Default token budget.
    pub max_tokens: u32,
    /// Default sampling temperature.
    pub temperature: f32,
    /// Where the handle came from (metadata only).
    pub origin: LlmOrigin,
}

impl std::fmt::Debug for LlmConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmConnection")
            .field("backend", &self.backend.as_ref().map(|_| "handle"))
            .field("model", &self.model)
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .field("origin", &self.origin)
            .finish()
    }
}

impl Default for LlmConnection {
    fn default() -> Self {
        Self::disabled()
    }
}

impl LlmConnection {
    /// Creates the disabled connection: no backend, no env read, no network.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            backend: None,
            model: String::new(),
            max_tokens: 0,
            temperature: 0.0,
            origin: LlmOrigin::Disabled,
        }
    }

    /// Creates an externally-injected connection (overrides `[llm]`).
    pub fn external(
        backend: Arc<dyn LLMBackend>,
        model: impl Into<String>,
        max_tokens: u32,
        temperature: f32,
    ) -> Self {
        Self {
            backend: Some(backend),
            model: model.into(),
            max_tokens,
            temperature,
            origin: LlmOrigin::External,
        }
    }

    /// The only behavior gate: a backend handle is attached.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.backend.is_some()
    }

    /// Requires the backend handle.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when disabled.
    pub fn require_backend(&self) -> Result<Arc<dyn LLMBackend>> {
        self.backend.clone().ok_or_else(|| Error::Unavailable {
            operation: "LLM backend is disabled; inject one via with_llm_backend or enable [llm]"
                .to_owned(),
        })
    }

    /// Overrides the default token budget.
    #[must_use]
    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// Overrides the default temperature.
    #[must_use]
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature;
        self
    }

    /// Builds the `Internal` connection from `[llm]` config.
    ///
    /// Reads no env and touches no network when `enabled == false` (returns
    /// [`LlmConnection::disabled`]). When enabled, construction goes through
    /// `BackendFactory` and needs the `llm` cargo feature (`openai-backend`);
    /// without it this returns [`Error::Unavailable`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for invalid enabled-config and
    /// [`Error::Unavailable`] when the `openai-backend` feature is off or the
    /// provider credentials are missing.
    pub fn from_llm_config(config: &LlmConfig) -> Result<Self> {
        if !config.enabled {
            return Ok(Self::disabled());
        }
        #[cfg(feature = "llm")]
        {
            let backend = build_internal_backend(config).map_err(|error| Error::Config {
                detail: error.to_string(),
            })?;
            Ok(Self {
                backend: Some(backend),
                model: config.model.clone(),
                max_tokens: config.max_tokens,
                temperature: config.temperature,
                origin: LlmOrigin::Internal,
            })
        }
        #[cfg(not(feature = "llm"))]
        {
            let _ = config;
            Err(Error::Unavailable {
                operation: "[llm].enabled = true needs the `llm` cargo feature (openai-backend)"
                    .to_owned(),
            })
        }
    }

    /// Builds one `BackendRequest` from rendered context plus budgets.
    ///
    /// Always sets `stream: true`; structured calls also set `output_schema`
    /// (+ name and sha256 checksum) and tool calls pass `tools`.
    ///
    /// The arity mirrors `BackendRequest` so call sites stay explicit.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn backend_request(
        &self,
        rendered: &str,
        system: Option<&str>,
        max_tokens: Option<u32>,
        temperature: Option<f32>,
        output_schema: Option<serde_json::Value>,
        output_schema_name: Option<&str>,
        tools: Vec<LlmTool>,
    ) -> BackendRequest {
        let (checksum, name) = match (&output_schema, output_schema_name) {
            (Some(schema), Some(name)) => {
                (Some(output_schema_checksum(schema)), Some(name.to_owned()))
            }
            (Some(schema), None) => (Some(output_schema_checksum(schema)), None),
            _ => (None, None),
        };
        BackendRequest {
            messages: vec![BackendMessage::user(rendered)],
            model: self.model.clone(),
            system: system.map(str::to_owned),
            max_tokens: max_tokens.unwrap_or(self.max_tokens),
            temperature: temperature.unwrap_or(self.temperature),
            stream: true,
            output_schema,
            output_schema_name: name,
            output_schema_checksum: checksum,
            tools,
        }
    }
}

/// sha256 hex of the canonical schema bytes (stored beside `output_schema`).
#[must_use]
pub fn output_schema_checksum(schema: &serde_json::Value) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(schema).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    format!("{digest:x}")
}

#[cfg(feature = "llm")]
fn build_internal_backend(
    config: &LlmConfig,
) -> std::result::Result<Arc<dyn LLMBackend>, BackendError> {
    if let Some(base_url) = config.base_url.clone() {
        let api_key_env = config.api_key_env.as_deref().unwrap_or("OPENAI_API_KEY");
        BackendFactory::openai_config(
            Some(base_url),
            config.model.as_str(),
            api_key_env,
            config.timeout_secs,
        )
    } else {
        BackendFactory::openai_from_env(config.timeout_secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_by_default_no_env_read() {
        let connection = LlmConnection::disabled();
        assert!(!connection.is_enabled());
        assert_eq!(connection.origin, LlmOrigin::Disabled);
        assert!(connection.require_backend().is_err());
    }

    #[test]
    fn disabled_config_reads_no_env() {
        let config = LlmConfig::default();
        assert!(!config.enabled);
        let connection = LlmConnection::from_llm_config(&config).expect("disabled");
        assert!(!connection.is_enabled());
    }
}
