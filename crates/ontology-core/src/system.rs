//! Abstract systems and provider bindings (Phase 11: design §27).
//!
//! A [`System`] defines capabilities, operations, dependencies, and
//! contextual requirements — not implementation. Systems are authored in
//! Markdown (see [`System::parse_markdown`]), independent of workspaces
//! and projects, and reusable across consumers. A [`SystemBinding`]
//! connects one abstract system to concrete transformations, stores,
//! indexes, and services: the binding names component implementations,
//! and its [`ModelRef`]s resolve model roles against the active
//! [`LlmConnection`](crate::llm::LlmConnection). Resolution is gated on
//! [`is_enabled`](crate::llm::LlmConnection::is_enabled): a disabled
//! connection refuses with [`Error::Unavailable`], and the connection
//! origin is recorded on the resolved model for provenance.
//!
//! [`SystemRegistry`] holds the process-local systems plus their bindings
//! and the active default (`use`), mirroring `use` semantics elsewhere:
//! it sets resolution defaults and creates no hierarchy.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::llm::{LlmConnection, LlmOrigin};

/// Whether a context dimension must be resolved before the system runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextRequirement {
    /// The dimension may stay unresolved.
    #[default]
    Optional,
    /// Resolution must supply this dimension.
    Required,
}

impl ContextRequirement {
    /// Parses `required` / `optional` (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for any other value.
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "required" => Ok(Self::Required),
            "optional" => Ok(Self::Optional),
            other => Err(Error::validation(format!(
                "unknown context requirement value {other:?}; expected 'required' or 'optional'"
            ))),
        }
    }
}

/// Context dimensions a system understands.
pub const KNOWN_CONTEXTS: &[&str] = &["workspace", "application", "project", "dataset", "ontology"];

/// An abstract, Markdown-authored capability definition.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct System {
    /// System name (from `# System: <name>`).
    #[serde(default)]
    pub name: String,
    /// Required or optional context dimensions.
    #[serde(default)]
    pub context: BTreeMap<String, ContextRequirement>,
    /// Named inputs the system consumes.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Operations the system performs.
    #[serde(default)]
    pub operations: Vec<String>,
    /// Named outputs the system produces.
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Capability declarations.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl System {
    /// Parses the design §27.1 Markdown shape:
    ///
    /// ```markdown
    /// # System: Engineering GraphRAG
    ///
    /// ## Context
    /// - dataset: required
    ///
    /// ## Operations
    /// - retrieve
    ///
    /// ## Capabilities
    /// - vector retrieval
    /// ```
    ///
    /// Sections are `## Context` (bullets `key: required|optional`),
    /// `## Inputs`, `## Operations`, `## Outputs`, and `## Capabilities`
    /// (plain bullets). Unknown sections are rejected; blank lines and
    /// other Markdown are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for a missing system title, unknown
    /// sections, or malformed context bullets.
    pub fn parse_markdown(document: &str) -> Result<Self> {
        let mut system = Self::default();
        let mut section: Option<String> = None;
        for (index, raw) in document.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(title) = line.strip_prefix("# System:") {
                system.name = title.trim().to_owned();
                continue;
            }
            if let Some(heading) = line.strip_prefix("## ") {
                let normalized = heading.trim().to_ascii_lowercase();
                section = Some(match normalized.as_str() {
                    "context" | "inputs" | "operations" | "outputs" | "capabilities" => {
                        normalized.clone()
                    }
                    other => {
                        return Err(Error::validation(format!(
                            "line {}: unknown system section {other:?}",
                            index + 1
                        )));
                    }
                });
                continue;
            }
            if line.starts_with('#') {
                continue;
            }
            let Some(bullet) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) else {
                continue;
            };
            let target = match section.as_deref() {
                Some("context") => {
                    let (key, requirement) = bullet.split_once(':').ok_or_else(|| {
                        Error::validation(format!(
                            "line {}: context bullets need `key: required|optional`, got {bullet:?}",
                            index + 1
                        ))
                    })?;
                    system.context.insert(
                        key.trim().to_owned(),
                        ContextRequirement::parse(requirement)?,
                    );
                    continue;
                }
                Some("inputs") => &mut system.inputs,
                Some("operations") => &mut system.operations,
                Some("outputs") => &mut system.outputs,
                Some("capabilities") => &mut system.capabilities,
                _ => {
                    return Err(Error::validation(format!(
                        "line {}: bullet outside a system section: {bullet:?}",
                        index + 1
                    )));
                }
            };
            target.push(bullet.trim().to_owned());
        }
        if system.name.trim().is_empty() {
            return Err(Error::validation(
                "system Markdown needs a `# System: <name>` title",
            ));
        }
        Ok(system)
    }

    /// Validates capability declarations, required contexts, and binding
    /// completeness inputs: non-empty name, operations, and capabilities,
    /// plus known context dimensions only.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete system.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::validation("system name must not be empty"));
        }
        if self.operations.is_empty() {
            return Err(Error::validation(format!(
                "system {:?} declares no operations",
                self.name
            )));
        }
        if self.capabilities.is_empty() {
            return Err(Error::validation(format!(
                "system {:?} declares no capabilities",
                self.name
            )));
        }
        for key in self.context.keys() {
            if !KNOWN_CONTEXTS.contains(&key.as_str()) {
                return Err(Error::validation(format!(
                    "system {:?} requires unknown context {key:?}",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

/// One model role: the abstract name a system uses plus the concrete
/// model (and optional budgets) the binding supplies. Execution takes
/// the backend from the [`LlmConnection`]; the model string never
/// carries credentials.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelRef {
    /// Abstract role (e.g. `"answer"`, `"rerank"`).
    #[serde(default)]
    pub role: String,
    /// Concrete model identifier sent as `BackendRequest.model`.
    #[serde(default)]
    pub model: String,
    /// Token budget override; falls back to the connection default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Temperature override; falls back to the connection default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

/// A resolved role: concrete model plus the connection origin that
/// supplied the backend, recorded for run provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedModel {
    /// Abstract role that was resolved.
    pub role: String,
    /// Concrete model identifier.
    pub model: String,
    /// Effective token budget.
    pub max_tokens: u32,
    /// Effective temperature.
    pub temperature: f32,
    /// Where the backend handle came from.
    pub origin: LlmOrigin,
}

/// Connects an abstract system to concrete providers.
///
/// Swapping a vector backend or LLM provider never changes the abstract
/// system: component names select implementations, and [`ModelRef`]s
/// resolve through [`SystemBinding::resolve_model`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemBinding {
    /// Abstract system this binding implements.
    #[serde(default)]
    pub system: String,
    /// Retriever implementation names.
    #[serde(default)]
    pub retrievers: Vec<String>,
    /// Ranker implementation names.
    #[serde(default)]
    pub rankers: Vec<String>,
    /// Organizer implementation names.
    #[serde(default)]
    pub organizers: Vec<String>,
    /// Reasoner implementation names.
    #[serde(default)]
    pub reasoners: Vec<String>,
    /// Renderer implementation names.
    #[serde(default)]
    pub renderers: Vec<String>,
    /// Generator implementation names.
    #[serde(default)]
    pub generators: Vec<String>,
    /// Store names.
    #[serde(default)]
    pub stores: Vec<String>,
    /// Index (projection) names.
    #[serde(default)]
    pub indexes: Vec<String>,
    /// Model roles with concrete models and budgets.
    #[serde(default)]
    pub models: Vec<ModelRef>,
}

impl SystemBinding {
    /// Validates binding completeness: a named system, at least one
    /// component, and non-empty model roles and models.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete binding.
    pub fn validate(&self) -> Result<()> {
        if self.system.trim().is_empty() {
            return Err(Error::validation("binding must name its system"));
        }
        let components = self.retrievers.len()
            + self.rankers.len()
            + self.organizers.len()
            + self.reasoners.len()
            + self.renderers.len()
            + self.generators.len()
            + self.stores.len()
            + self.indexes.len();
        if components == 0 {
            return Err(Error::validation(format!(
                "binding for {:?} names no components",
                self.system
            )));
        }
        for model in &self.models {
            if model.role.trim().is_empty() || model.model.trim().is_empty() {
                return Err(Error::validation(format!(
                    "binding for {:?} has a model ref with an empty role or model",
                    self.system
                )));
            }
        }
        Ok(())
    }

    /// Resolves a model role against the active connection.
    ///
    /// The binding supplies model and budgets; execution supplies the
    /// backend from `connection`. The connection origin lands on the
    /// resolved model for provenance.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when the connection is disabled and
    /// [`Error::NotFound`] for an unbound role.
    pub fn resolve_model(&self, role: &str, connection: &LlmConnection) -> Result<ResolvedModel> {
        connection.require_backend()?;
        let reference = self
            .models
            .iter()
            .find(|model| model.role == role)
            .ok_or_else(|| Error::NotFound {
                kind: "model role",
                id: role.to_owned(),
            })?;
        Ok(ResolvedModel {
            role: role.to_owned(),
            model: reference.model.clone(),
            max_tokens: reference.max_tokens.unwrap_or(connection.max_tokens),
            temperature: reference.temperature.unwrap_or(connection.temperature),
            origin: connection.origin,
        })
    }
}

/// Process-local systems, their bindings, and the active default.
///
/// `use_system` sets resolution defaults; it does not create hierarchy.
#[derive(Debug, Clone, Default)]
pub struct SystemRegistry {
    systems: BTreeMap<String, System>,
    bindings: BTreeMap<String, SystemBinding>,
    active: Option<String>,
}

impl SystemRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a system after validating it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete system and
    /// [`Error::Conflict`] for a duplicate name.
    pub fn register(&mut self, system: System) -> Result<()> {
        system.validate()?;
        if self.systems.contains_key(&system.name) {
            return Err(Error::Conflict {
                kind: "system",
                id: system.name.clone(),
            });
        }
        self.systems.insert(system.name.clone(), system);
        Ok(())
    }

    /// Registers a binding after validating it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete binding and
    /// [`Error::Conflict`] for a duplicate system binding.
    pub fn bind(&mut self, binding: SystemBinding) -> Result<()> {
        binding.validate()?;
        if self.bindings.contains_key(&binding.system) {
            return Err(Error::Conflict {
                kind: "system binding",
                id: binding.system.clone(),
            });
        }
        self.bindings.insert(binding.system.clone(), binding);
        Ok(())
    }

    /// Lists registered system names.
    #[must_use]
    pub fn list(&self) -> Vec<String> {
        self.systems.keys().cloned().collect()
    }

    /// Inspects one registered system.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown system.
    pub fn inspect(&self, name: &str) -> Result<System> {
        self.systems
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "system",
                id: name.to_owned(),
            })
    }

    /// Validates one system plus its binding completeness.
    ///
    /// # Errors
    ///
    /// Returns [`Error::validation`] for an incomplete system and
    /// [`Error::NotFound`] for a system without a binding.
    pub fn validate_system(&self, name: &str) -> Result<()> {
        let system = self.inspect(name)?;
        system.validate()?;
        if !self.bindings.contains_key(name) {
            return Err(Error::NotFound {
                kind: "system binding",
                id: name.to_owned(),
            });
        }
        Ok(())
    }

    /// Sets the active default for resolution.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown system.
    pub fn use_system(&mut self, name: &str) -> Result<()> {
        self.inspect(name)?;
        self.active = Some(name.to_owned());
        Ok(())
    }

    /// Returns the active default, if any.
    #[must_use]
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// Returns the binding for one system.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the system has no binding.
    pub fn binding(&self, name: &str) -> Result<SystemBinding> {
        self.bindings
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "system binding",
                id: name.to_owned(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::MockLLMBackend;
    use std::sync::Arc;

    const EXAMPLE: &str = r#"# System: Engineering GraphRAG

## Context
- workspace: optional
- dataset: required

## Inputs
- query
- context

## Operations
- retrieve
- traverse
- rerank

## Outputs
- evidence
- answer

## Capabilities
- vector retrieval
- full-text retrieval
"#;

    fn example_binding() -> SystemBinding {
        SystemBinding {
            system: "Engineering GraphRAG".to_owned(),
            retrievers: vec!["hybrid".to_owned()],
            rankers: vec!["score".to_owned()],
            stores: vec!["main".to_owned()],
            models: vec![ModelRef {
                role: "answer".to_owned(),
                model: "mock-answer".to_owned(),
                max_tokens: Some(512),
                temperature: None,
            }],
            ..SystemBinding::default()
        }
    }

    #[test]
    fn parses_design_example() {
        let system = System::parse_markdown(EXAMPLE).expect("parse");
        assert_eq!(system.name, "Engineering GraphRAG");
        assert_eq!(
            system.context.get("dataset"),
            Some(&ContextRequirement::Required)
        );
        assert_eq!(
            system.context.get("workspace"),
            Some(&ContextRequirement::Optional)
        );
        assert!(system.operations.contains(&"retrieve".to_owned()));
        assert!(system.capabilities.contains(&"vector retrieval".to_owned()));
        system.validate().expect("valid");
    }

    #[test]
    fn rejects_unknown_sections_and_contexts() {
        assert!(System::parse_markdown("## Surprise\\n- x\\n").is_err());
        let mut system = System::parse_markdown(EXAMPLE).expect("parse");
        system
            .context
            .insert("tenant".to_owned(), ContextRequirement::Required);
        assert!(system.validate().is_err());
        system.operations.clear();
        assert!(system.validate().is_err());
    }

    #[test]
    fn registry_registers_validates_and_uses() {
        let mut registry = SystemRegistry::new();
        let system = System::parse_markdown(EXAMPLE).expect("parse");
        registry.register(system).expect("register");
        assert_eq!(registry.list(), vec!["Engineering GraphRAG".to_owned()]);
        // No binding yet: validation reports the missing binding.
        assert!(registry.validate_system("Engineering GraphRAG").is_err());
        registry.bind(example_binding()).expect("bind");
        registry
            .validate_system("Engineering GraphRAG")
            .expect("valid");
        registry.use_system("Engineering GraphRAG").expect("use");
        assert_eq!(registry.active(), Some("Engineering GraphRAG"));
        assert!(registry.use_system("missing").is_err());
        // Duplicates conflict.
        let system = System::parse_markdown(EXAMPLE).expect("parse");
        assert!(registry.register(system).is_err());
    }

    #[test]
    fn resolve_gates_on_enabled_connection() {
        let binding = example_binding();
        assert!(binding
            .resolve_model("answer", &crate::llm::LlmConnection::disabled())
            .is_err());
        let backend = Arc::new(MockLLMBackend::new(
            Vec::new(),
            crate::llm::BackendUsage {
                input_tokens: 0,
                output_tokens: 0,
                total_tokens: 0,
            },
        ));
        let connection = LlmConnection::external(backend, "connection-model", 1024, 0.5);
        let resolved = binding
            .resolve_model("answer", &connection)
            .expect("resolve");
        assert_eq!(resolved.model, "mock-answer");
        assert_eq!(resolved.max_tokens, 512);
        assert_eq!(resolved.temperature, 0.5);
        assert_eq!(resolved.origin, LlmOrigin::External);
        assert!(binding.resolve_model("missing", &connection).is_err());
    }
}
