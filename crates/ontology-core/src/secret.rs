//! Secret handles (Phase 12: design §36).
//!
//! Credentials (source passwords, model keys, agentstream API keys and base
//! URLs) are referenced by handle, never embedded in runs, artifacts,
//! evidence, logs, or audit records. A [`SecretRef`] names the environment
//! variable holding the value; the value is read only at backend
//! construction time ([`SecretRef::resolve`]) and the handle itself redacts
//! on [`Debug`] and [`Display`].
//!
//! LLM usage (model, tokens, latency) is recorded on runs; key material is
//! not.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A handle naming the environment variable that holds a secret value.
///
/// The struct never carries the value: [`resolve`](Self::resolve) reads the
/// environment at the single construction site that needs it, and formatting
/// the handle only shows the variable name with the value redacted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRef {
    /// Environment variable holding the secret (e.g. `OPENAI_API_KEY`).
    pub env_var: String,
}

impl SecretRef {
    /// Creates a handle for `env_var`.
    pub fn new(env_var: impl Into<String>) -> Self {
        Self {
            env_var: env_var.into(),
        }
    }

    /// Reads the secret value from the environment.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] when the variable is unset or blank. The
    /// caller must use the value immediately (backend construction) and never
    /// store it in a run, artifact, log, or audit record.
    pub fn resolve(&self) -> Result<String> {
        std::env::var(&self.env_var)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| Error::Config {
                detail: format!("secret env var {} is not set", self.env_var),
            })
    }

    /// Whether the referenced variable is currently set and non-blank.
    #[must_use]
    pub fn is_present(&self) -> bool {
        std::env::var(&self.env_var)
            .ok()
            .is_some_and(|value| !value.trim().is_empty())
    }
}

impl std::fmt::Debug for SecretRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretRef")
            .field("env_var", &self.env_var)
            .field("value", &"<redacted>")
            .finish()
    }
}

impl std::fmt::Display for SecretRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "env:{} (<redacted>)", self.env_var)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_display_never_carry_the_value() {
        std::env::set_var("CUBECAST_PHASE12_TEST_SECRET", "super-secret-value");
        let handle = SecretRef::new("CUBECAST_PHASE12_TEST_SECRET");
        let debug = format!("{handle:?}");
        let display = format!("{handle}");
        assert!(!debug.contains("super-secret-value"), "{debug}");
        assert!(!display.contains("super-secret-value"), "{display}");
        assert!(debug.contains("<redacted>"));
        assert_eq!(handle.resolve().expect("resolve"), "super-secret-value");
        std::env::remove_var("CUBECAST_PHASE12_TEST_SECRET");
    }

    #[test]
    fn missing_secret_errors_without_leaking() {
        let handle = SecretRef::new("CUBECAST_PHASE12_DEFINITELY_UNSET_SECRET");
        assert!(!handle.is_present());
        let error = handle.resolve().expect_err("must fail");
        let message = error.to_string();
        assert!(message.contains("CUBECAST_PHASE12_DEFINITELY_UNSET_SECRET"));
    }
}
