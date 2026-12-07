//! Contextual execution: data points, environment, call stack, resolution.
//!
//! Phase 1 of the GraphRAG plan (design §§3-4). No LLM surface. Deterministic
//! only: every read/write resolves to concrete datasets, graphs, and
//! selections. There is no ambient global graph.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;

/// Stable identifier for a [`DataPoint`].
pub type DataPointId = String;

/// Typed value carried by a [`DataPoint`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "term", rename_all = "snake_case")]
pub enum DataValue {
    /// Plain string literal.
    Literal(String),
    /// Typed literal (`value` + datatype IRI).
    Typed {
        /// Lexical value.
        value: String,
        /// Datatype IRI.
        datatype: String,
    },
    /// Reference to an RDF resource (absolute IRI).
    Resource(String),
    /// Reference to another data point by id.
    DataPointRef(DataPointId),
    /// Arbitrary structured payload.
    Structured(serde_json::Value),
}

impl DataValue {
    /// Renders the value as a scope string (resource/literal text).
    #[must_use]
    pub fn as_scope_str(&self) -> Option<&str> {
        match self {
            Self::Literal(value) | Self::Resource(value) => Some(value.as_str()),
            Self::Typed { value, .. } => Some(value.as_str()),
            Self::DataPointRef(_) | Self::Structured(_) => None,
        }
    }
}

/// Provenance for a data point: which layer contributed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceRef {
    /// Layer name: `environment`, `stack:<frame>`, `action`, or `default`.
    pub layer: String,
    /// Optional run/operation that produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// Universal contextual primitive (design §3.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataPoint {
    /// Stable id, independent of rendering.
    pub id: DataPointId,
    /// Dimension key (e.g. `workspace`, `dataset`, `ontology`).
    pub key: String,
    /// Value.
    pub value: DataValue,
    /// Optional datatype IRI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datatype: Option<String>,
    /// Optional context URI scoping validity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_uri: Option<String>,
    /// Optional provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<ProvenanceRef>,
    /// Optional confidence for inferred/extracted context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
}

impl DataPoint {
    /// Creates a literal data point with a generated id.
    #[must_use]
    pub fn literal(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: ulid::Ulid::new().to_string(),
            key: key.into(),
            value: DataValue::Literal(value.into()),
            datatype: None,
            context_uri: None,
            provenance: None,
            confidence: None,
        }
    }

    /// Creates a resource data point with a generated id.
    #[must_use]
    pub fn resource(key: impl Into<String>, iri: impl Into<String>) -> Self {
        Self {
            id: ulid::Ulid::new().to_string(),
            key: key.into(),
            value: DataValue::Resource(iri.into()),
            datatype: None,
            context_uri: None,
            provenance: None,
            confidence: None,
        }
    }
}

/// Persistent ambient defaults (design §3.3).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    /// Points keyed by dimension.
    pub points: BTreeMap<String, DataPoint>,
}

impl Environment {
    /// Creates an empty environment.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets (or replaces) one dimension. Never creates org resources.
    pub fn set(&mut self, point: DataPoint) {
        self.points.insert(point.key.clone(), point);
    }

    /// Returns the point for `key`, if present.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&DataPoint> {
        self.points.get(key)
    }

    /// Removes one dimension. Returns true when something was removed.
    pub fn unset(&mut self, key: &str) -> bool {
        self.points.remove(key).is_some()
    }

    /// Snapshot of all points, ordered by key.
    #[must_use]
    pub fn snapshot(&self) -> Vec<DataPoint> {
        self.points.values().cloned().collect()
    }
}

/// Lifetime of a [`ContextFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameLifetime {
    /// Discarded when the operation completes.
    Ephemeral,
    /// Lives for the session.
    Session,
    /// Explicitly pinned.
    Pinned,
}

/// One nested execution frame (design §3.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextFrame {
    /// Frame id.
    pub id: String,
    /// Parent frame, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Human name (e.g. `project:graphrag`).
    pub name: String,
    /// Points contributed by this frame.
    #[serde(default)]
    pub data_points: Vec<DataPoint>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Lifetime.
    pub lifetime: FrameLifetime,
}

impl ContextFrame {
    /// Creates a frame with a generated id.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        data_points: Vec<DataPoint>,
        lifetime: FrameLifetime,
        parent: Option<String>,
    ) -> Self {
        Self {
            id: ulid::Ulid::new().to_string(),
            parent,
            name: name.into(),
            data_points,
            created_at: Utc::now(),
            lifetime,
        }
    }
}

/// Per-dimension merge operation (design §3.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeOp {
    /// Use the nearest inherited value.
    Inherit,
    /// Add another value to the dimension.
    Add,
    /// Replace the inherited value(s).
    Replace,
    /// Explicitly exclude one value.
    Exclude,
    /// Stop inheriting a dimension entirely.
    Clear,
}

/// One action-layer directive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextOp {
    /// Dimension key.
    pub key: String,
    /// How to merge.
    pub op: MergeOp,
    /// Value for Add/Replace/Exclude; None for Inherit/Clear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<DataValue>,
}

impl ContextOp {
    /// Replace `key` with `value`.
    #[must_use]
    pub fn replace(key: impl Into<String>, value: DataValue) -> Self {
        Self {
            key: key.into(),
            op: MergeOp::Replace,
            value: Some(value),
        }
    }

    /// Add `value` to `key`.
    #[must_use]
    pub fn add(key: impl Into<String>, value: DataValue) -> Self {
        Self {
            key: key.into(),
            op: MergeOp::Add,
            value: Some(value),
        }
    }

    /// Exclude `value` from `key`.
    #[must_use]
    pub fn exclude(key: impl Into<String>, value: DataValue) -> Self {
        Self {
            key: key.into(),
            op: MergeOp::Exclude,
            value: Some(value),
        }
    }

    /// Clear `key` (stop inheriting it).
    #[must_use]
    pub fn clear(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            op: MergeOp::Clear,
            value: None,
        }
    }
}

/// Named saved selection (triple pattern / SPARQL fragment / prefix / membership).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionRef {
    /// Selection name or inline pattern.
    pub name: String,
}

/// Evaluated permission for the principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permission {
    /// Action (e.g. `read`, `write`).
    pub action: String,
    /// Resource scope the permission applies to.
    pub resource: String,
}

/// Concrete visible scope: datasets + graphs + indexes. No global fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadScope {
    /// Visible dataset IRIs.
    #[serde(default)]
    pub datasets: Vec<String>,
    /// Visible graph IRIs.
    #[serde(default)]
    pub graphs: Vec<String>,
}

/// Concrete write destination. `None` means writes are not permitted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteScope {
    /// Destination dataset IRI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<String>,
    /// Destination graph IRIs.
    #[serde(default)]
    pub graphs: Vec<String>,
}

/// Effective scope supplied to every operation (design §3.5.3).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResolvedContext {
    /// Effective data points with provenance (which layer contributed each).
    #[serde(default)]
    pub data_points: Vec<DataPoint>,
    /// Workspace refs.
    #[serde(default)]
    pub workspace_refs: Vec<String>,
    /// Application refs.
    #[serde(default)]
    pub application_refs: Vec<String>,
    /// Project refs.
    #[serde(default)]
    pub project_refs: Vec<String>,
    /// Source refs.
    #[serde(default)]
    pub source_refs: Vec<String>,
    /// Dataset refs.
    #[serde(default)]
    pub dataset_refs: Vec<String>,
    /// Graph refs.
    #[serde(default)]
    pub graph_refs: Vec<String>,
    /// Semantic context URIs.
    #[serde(default)]
    pub context_uris: Vec<String>,
    /// Ontology refs.
    #[serde(default)]
    pub ontology_refs: Vec<String>,
    /// Saved selections.
    #[serde(default)]
    pub selections: Vec<SelectionRef>,
    /// Evaluated permissions (empty in Phase 1).
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Concrete read scope (never an ambient global graph).
    pub read_scope: ReadScope,
    /// Concrete write scope.
    pub write_scope: WriteScope,
}

/// Dimensions that resolve to reference lists.
type RefList = fn(&mut ResolvedContext) -> &mut Vec<String>;
const REF_KEYS: &[(&str, RefList)] = &[
    ("workspace", |r| &mut r.workspace_refs),
    ("application", |r| &mut r.application_refs),
    ("project", |r| &mut r.project_refs),
    ("source", |r| &mut r.source_refs),
    ("dataset", |r| &mut r.dataset_refs),
    ("graph", |r| &mut r.graph_refs),
    ("context", |r| &mut r.context_uris),
    ("ontology", |r| &mut r.ontology_refs),
];

fn push_ref(resolved: &mut ResolvedContext, key: &str, value: &str) {
    for (name, accessor) in REF_KEYS {
        if *name == key {
            let list = accessor(resolved);
            if !list.iter().any(|v| v == value) {
                list.push(value.to_owned());
            }
            return;
        }
    }
}

fn remove_ref(resolved: &mut ResolvedContext, key: &str, value: &str) {
    for (name, accessor) in REF_KEYS {
        if *name == key {
            let list = accessor(resolved);
            list.retain(|v| v != value);
            return;
        }
    }
}

fn clear_ref(resolved: &mut ResolvedContext, key: &str) {
    for (name, accessor) in REF_KEYS {
        if *name == key {
            accessor(resolved).clear();
            return;
        }
    }
}

/// Resolves effective context with per-dimension precedence (design §3.5.1):
///
/// 1. explicit action ops, 2. current + parent stack frames (nearest first),
/// 3. environment, 4. system defaults.
///
/// Dimensions merge independently: touching `dataset` never discards an
/// inherited `application`/`workspace`/`project` unless explicitly cleared
/// or excluded.
#[must_use]
pub fn resolve(
    env: &Environment,
    stack: &[ContextFrame],
    action: &[ContextOp],
    defaults: &[DataPoint],
) -> ResolvedContext {
    let mut resolved = ResolvedContext::default();

    // Low -> high precedence: defaults, environment, stack bottom -> top.
    // Action ops apply last with explicit merge semantics.
    let mut ordered: Vec<(&str, &DataValue, &str)> = Vec::new();
    for point in defaults {
        ordered.push((point.key.as_str(), &point.value, "default"));
    }
    for point in env.points.values() {
        ordered.push((point.key.as_str(), &point.value, "environment"));
    }
    for frame in stack.iter() {
        for point in frame.data_points.iter() {
            ordered.push((point.key.as_str(), &point.value, "stack"));
        }
    }

    // Seed: last writer wins per key for scalar seeding, but ref lists accumulate.
    // For Phase 1, ref dimensions accumulate across layers (nearest-first dedup);
    // scalar data_points keep the highest-precedence entry.
    let mut effective: BTreeMap<String, (DataValue, String)> = BTreeMap::new();
    for (key, value, layer) in ordered {
        if let Some(scope) = value.as_scope_str() {
            push_ref(&mut resolved, key, scope);
        }
        effective.insert(key.to_owned(), (value.clone(), layer.to_owned()));
    }

    // Apply explicit action ops.
    for op in action {
        match op.op {
            MergeOp::Inherit => {}
            MergeOp::Add => {
                if let Some(value) = op.value.as_ref() {
                    if let Some(scope) = value.as_scope_str() {
                        push_ref(&mut resolved, &op.key, scope);
                        effective.insert(op.key.clone(), (value.clone(), "action".to_owned()));
                    }
                }
            }
            MergeOp::Replace => {
                if let Some(value) = op.value.as_ref() {
                    clear_ref(&mut resolved, &op.key);
                    if let Some(scope) = value.as_scope_str() {
                        push_ref(&mut resolved, &op.key, scope);
                    }
                    effective.insert(op.key.clone(), (value.clone(), "action".to_owned()));
                }
            }
            MergeOp::Exclude => {
                if let Some(value) = op.value.as_ref() {
                    if let Some(scope) = value.as_scope_str() {
                        remove_ref(&mut resolved, &op.key, scope);
                    }
                }
            }
            MergeOp::Clear => {
                clear_ref(&mut resolved, &op.key);
                effective.remove(&op.key);
            }
        }
    }

    resolved.data_points = effective
        .into_iter()
        .map(|(key, (value, layer))| DataPoint {
            id: ulid::Ulid::new().to_string(),
            key,
            value,
            datatype: None,
            context_uri: None,
            provenance: Some(ProvenanceRef { layer, run: None }),
            confidence: None,
        })
        .collect();
    resolved.data_points.sort_by(|a, b| a.key.cmp(&b.key));

    // Concrete scopes derive only from resolved refs: no ambient global graph.
    resolved.read_scope = ReadScope {
        datasets: resolved.dataset_refs.clone(),
        graphs: resolved.graph_refs.clone(),
    };
    resolved.write_scope = WriteScope {
        dataset: resolved.dataset_refs.first().cloned(),
        graphs: resolved.graph_refs.clone(),
    };

    resolved
}

/// Validates that a `key` is a legal dimension name.
pub fn validate_key(key: &str) -> Result<()> {
    if key.trim().is_empty() {
        return Err(Error::validation("context key must not be empty"));
    }
    if !key
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == ':')
    {
        return Err(Error::validation(format!("invalid context key {key:?}")));
    }
    Ok(())
}

/// Validates a resource reference is an absolute IRI.
pub fn validate_ref(value: &str) -> Result<Id> {
    Id::new(value).map_err(|_| {
        Error::validation(format!(
            "context reference {value:?} must be an absolute IRI"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(key: &str, value: &str) -> DataPoint {
        DataPoint::resource(key, value)
    }

    #[test]
    fn precedence_action_over_stack_over_env_over_defaults() {
        let mut env = Environment::new();
        env.set(point("dataset", "urn:example:env"));
        env.set(point("workspace", "urn:example:ws-env"));
        let frame = ContextFrame::new(
            "project:graphrag",
            vec![point("dataset", "urn:example:stack")],
            FrameLifetime::Ephemeral,
            None,
        );
        let action = vec![ContextOp::replace(
            "dataset",
            DataValue::Resource("urn:example:action".to_owned()),
        )];
        let defaults = vec![point("dataset", "urn:example:default")];
        let resolved = resolve(&env, &[frame], &action, &defaults);
        assert_eq!(resolved.dataset_refs, vec!["urn:example:action"]);
        // Independent dimensions survive: dataset override keeps workspace.
        assert_eq!(resolved.workspace_refs, vec!["urn:example:ws-env"]);
        // Highest-precedence data point wins per key.
        let dataset = resolved
            .data_points
            .iter()
            .find(|p| p.key == "dataset")
            .unwrap();
        assert_eq!(dataset.provenance.as_ref().unwrap().layer, "action");
    }

    #[test]
    fn stack_shadows_env_and_env_survives() {
        let mut env = Environment::new();
        env.set(point("dataset", "urn:example:env"));
        let frame = ContextFrame::new(
            "task",
            vec![point("dataset", "urn:example:stack")],
            FrameLifetime::Ephemeral,
            None,
        );
        let resolved = resolve(&env, &[frame], &[], &[]);
        assert!(resolved
            .dataset_refs
            .contains(&"urn:example:env".to_owned()));
        assert!(resolved
            .dataset_refs
            .contains(&"urn:example:stack".to_owned()));
    }

    #[test]
    fn exclude_and_clear_are_explicit() {
        let mut env = Environment::new();
        env.set(point("dataset", "urn:example:env"));
        let exclude = vec![ContextOp::exclude(
            "dataset",
            DataValue::Resource("urn:example:env".to_owned()),
        )];
        let resolved = resolve(&env, &[], &exclude, &[]);
        assert!(resolved.dataset_refs.is_empty());
        assert!(resolved.read_scope.datasets.is_empty());

        let mut env = Environment::new();
        env.set(point("project", "urn:example:proj"));
        let clear = vec![ContextOp::clear("project")];
        let resolved = resolve(&env, &[], &clear, &[]);
        assert!(resolved.project_refs.is_empty());
    }

    #[test]
    fn no_ambient_global_scope() {
        let resolved = resolve(&Environment::new(), &[], &[], &[]);
        assert!(resolved.read_scope.datasets.is_empty());
        assert!(resolved.read_scope.graphs.is_empty());
        assert!(resolved.write_scope.dataset.is_none());
    }
}
