//! Immutable run records with checkpoints, artifacts, and lineage (Phase 10:
//! design §§28-29).
//!
//! Every pipeline or query execution is a [`RunRecord`]: an immutable,
//! inspectable trace of what ran, what each step produced, and where every
//! artifact came from. Steps append [`Checkpoint`]s and cache typed
//! [`Artifact`]s by key, so a cancelled or failed run resumes from the first
//! incomplete step reusing cached artifacts instead of re-running work.
//! [`RunStore`] is the in-process record registry; cancellation is a flag
//! the executor checks between steps.

use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, RwLock,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::evidence::TokenUsage;
use crate::id::Id;
use crate::pipeline::PipelineDefinition;

/// Whether a run (or one of its steps) may still make progress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    /// Created but not started.
    #[default]
    Pending,
    /// Steps are executing.
    Running,
    /// Every step completed and the output verified.
    Completed,
    /// A step failed; resume retries from the first incomplete step.
    Failed,
    /// Cancellation was requested; resume restarts remaining steps.
    Cancelled,
}

impl RunStatus {
    /// Whether the run accepts no further transitions except resume.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        match self {
            Self::Pending | Self::Running => false,
            Self::Completed | Self::Failed | Self::Cancelled => true,
        }
    }
}

/// Per-step progress inside a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    /// Not started.
    #[default]
    Pending,
    /// Currently executing.
    Running,
    /// Finished; outputs are cached as artifacts.
    Completed,
    /// Skipped because cached artifacts already cover its outputs.
    Skipped,
    /// Failed; blocks the run until resume.
    Failed,
    /// Stopped by cancellation.
    Cancelled,
}

/// What kind of work a run records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunKind {
    /// A question answered through the query run DAG.
    #[default]
    Query,
    /// A generic pipeline definition execution.
    Pipeline,
}

/// One step checkpoint: the immutable trace of step progress.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// Step identifier within the definition.
    pub step_id: String,
    /// Step progress.
    pub status: StepStatus,
    /// Artifact keys this step wrote.
    #[serde(default)]
    pub artifacts: Vec<String>,
    /// Human-readable note (operator used, counts, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Wall-clock time the step took in milliseconds, when the step ran
    /// (Phase 12: per-stage timing for evaluation; skipped steps carry none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    /// When the checkpoint was recorded.
    pub at: DateTime<Utc>,
}

/// Typed artifact payloads cached by key for resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactKind {
    /// The original question.
    Query,
    /// The planned stage DAG.
    Plan,
    /// Assembled or intermediate evidence.
    Evidence,
    /// Reasoner output over evidence.
    Reasoning,
    /// Rendered context with citations.
    Rendered,
    /// Unverified generated draft (never committed as an answer).
    Draft,
    /// Verified answer.
    Answer,
    /// Verification report.
    Verification,
    /// Generic JSON report.
    Report,
}

/// One cached step output with lineage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    /// Cache key (the step's declared output name).
    pub key: String,
    /// Payload type.
    pub kind: ArtifactKind,
    /// Immutable payload snapshot.
    pub payload: serde_json::Value,
    /// Step that produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produced_by: Option<String>,
    /// When it was cached.
    pub at: DateTime<Utc>,
}

/// Immutable record of one pipeline or query execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// Stable run identifier.
    pub id: Id,
    /// What kind of work this run records.
    #[serde(default)]
    pub kind: RunKind,
    /// Human-readable name (question text or pipeline name).
    #[serde(default)]
    pub name: String,
    /// Current progress.
    #[serde(default)]
    pub status: RunStatus,
    /// Pipeline definition being executed (present for resumable runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<PipelineDefinition>,
    /// Step checkpoints in record order.
    #[serde(default)]
    pub checkpoints: Vec<Checkpoint>,
    /// Cached artifacts by key.
    #[serde(default)]
    pub artifacts: BTreeMap<String, Artifact>,
    /// Effective scoped graphs the run executed against; empty means the
    /// whole store (no `QueryRequest` graph constraints).
    #[serde(default)]
    pub scope: Vec<String>,
    /// Component versions pinned for this run (pipeline definition,
    /// routed strategy, ...); inputs and versions together make the run
    /// reproducible for future evaluation.
    #[serde(default)]
    pub versions: BTreeMap<String, String>,
    /// Token usage accumulated across generation steps.
    #[serde(default)]
    pub usage: TokenUsage,
    /// Wall-clock latency in milliseconds, set when the run terminates.
    #[serde(default)]
    pub latency_ms: Option<u64>,
    /// Estimated cost in abstract router-cost units, set when the run
    /// terminates (zero for pre-execution abstentions).
    #[serde(default)]
    pub cost: Option<f64>,
    /// Terminal failure message, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// When the run was created.
    pub created_at: DateTime<Utc>,
    /// Last checkpoint or status change.
    pub updated_at: DateTime<Utc>,
}

impl RunRecord {
    /// Creates a pending record.
    pub fn new(id: Id, kind: RunKind, name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id,
            kind,
            name: name.into(),
            status: RunStatus::Pending,
            definition: None,
            checkpoints: Vec::new(),
            artifacts: BTreeMap::new(),
            scope: Vec::new(),
            versions: BTreeMap::new(),
            usage: TokenUsage::default(),
            latency_ms: None,
            cost: None,
            error: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Step IDs with a completed (or skipped) checkpoint.
    #[must_use]
    pub fn completed_steps(&self) -> Vec<String> {
        self.checkpoints
            .iter()
            .filter(|checkpoint| {
                matches!(
                    checkpoint.status,
                    StepStatus::Completed | StepStatus::Skipped
                )
            })
            .map(|checkpoint| checkpoint.step_id.clone())
            .collect()
    }

    /// Whether every declared step of `definition` is done.
    #[must_use]
    pub fn definition_complete(&self) -> bool {
        let Some(definition) = &self.definition else {
            return false;
        };
        let done: std::collections::BTreeSet<&str> = self
            .checkpoints
            .iter()
            .filter(|checkpoint| {
                matches!(
                    checkpoint.status,
                    StepStatus::Completed | StepStatus::Skipped
                )
            })
            .map(|checkpoint| checkpoint.step_id.as_str())
            .collect();
        definition
            .steps
            .iter()
            .all(|step| done.contains(step.id.as_str()))
    }
}

struct RunEntry {
    record: RunRecord,
    cancel: Arc<AtomicBool>,
}

/// In-process run registry: records, checkpoints, artifact cache, and
/// cancellation flags. Cloning shares the registry.
#[derive(Clone, Default)]
pub struct RunStore {
    inner: Arc<RunStoreInner>,
}

// No `Debug`: `RunEntry` holds an `Arc<AtomicBool>`.
#[derive(Default)]
struct RunStoreInner {
    seq: AtomicU64,
    records: RwLock<BTreeMap<Id, RunEntry>>,
}

impl RunStore {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocates a run ID (`urn:onto:run:<seq>`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIri`] when the allocated ID is malformed
    /// (only possible under counter corruption).
    pub fn alloc_id(&self) -> Result<Id> {
        let seq = self.inner.seq.fetch_add(1, Ordering::SeqCst) + 1;
        Id::new(format!("urn:onto:run:{seq}"))
    }

    /// Stores a new record; fails when the ID already exists.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Conflict`] for a duplicate run ID and
    /// a validation error when the registry lock is poisoned.
    pub fn insert(&self, record: RunRecord) -> Result<()> {
        let mut records = self
            .inner
            .records
            .write()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        if records.contains_key(&record.id) {
            return Err(Error::Conflict {
                kind: "run",
                id: record.id.to_string(),
            });
        }
        records.insert(
            record.id.clone(),
            RunEntry {
                record,
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
        Ok(())
    }

    /// Returns a snapshot of one record.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run and
    /// a validation error when the registry lock is poisoned.
    pub fn get(&self, id: &Id) -> Result<RunRecord> {
        let records = self
            .inner
            .records
            .read()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        records
            .get(id)
            .map(|entry| entry.record.clone())
            .ok_or_else(|| Error::NotFound {
                kind: "run",
                id: id.to_string(),
            })
    }

    /// Lists records, oldest first.
    ///
    /// # Errors
    ///
    /// Returns a validation error when the registry lock is poisoned.
    pub fn list(&self) -> Result<Vec<RunRecord>> {
        let records = self
            .inner
            .records
            .read()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        let mut snapshots: Vec<RunRecord> =
            records.values().map(|entry| entry.record.clone()).collect();
        snapshots.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(snapshots)
    }

    /// Applies `update` to one record in place.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run and
    /// a validation error when the registry lock is poisoned.
    pub fn update(&self, id: &Id, update: impl FnOnce(&mut RunRecord)) -> Result<RunRecord> {
        let mut records = self
            .inner
            .records
            .write()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        let entry = records.get_mut(id).ok_or_else(|| Error::NotFound {
            kind: "run",
            id: id.to_string(),
        })?;
        update(&mut entry.record);
        entry.record.updated_at = Utc::now();
        Ok(entry.record.clone())
    }

    /// Appends a checkpoint to one record.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run.
    pub fn checkpoint(&self, id: &Id, checkpoint: Checkpoint) -> Result<RunRecord> {
        self.update(id, |record| record.checkpoints.push(checkpoint))
    }

    /// Caches one artifact on a run.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run.
    pub fn put_artifact(&self, id: &Id, artifact: Artifact) -> Result<RunRecord> {
        self.update(id, |record| {
            record.artifacts.insert(artifact.key.clone(), artifact);
        })
    }

    /// Reads one cached artifact.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run or artifact key.
    pub fn artifact(&self, id: &Id, key: &str) -> Result<Artifact> {
        let records = self
            .inner
            .records
            .read()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        let entry = records.get(id).ok_or_else(|| Error::NotFound {
            kind: "run",
            id: id.to_string(),
        })?;
        entry
            .record
            .artifacts
            .get(key)
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "run artifact",
                id: format!("{}#{key}", entry.record.id),
            })
    }

    /// Requests cancellation. Running executors observe the flag between
    /// steps; pending runs flip to [`RunStatus::Cancelled`] immediately.
    /// Terminal runs are untouched.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run.
    pub fn request_cancel(&self, id: &Id) -> Result<RunRecord> {
        let mut records = self
            .inner
            .records
            .write()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        let entry = records.get_mut(id).ok_or_else(|| Error::NotFound {
            kind: "run",
            id: id.to_string(),
        })?;
        entry.cancel.store(true, Ordering::SeqCst);
        if matches!(entry.record.status, RunStatus::Pending | RunStatus::Running) {
            entry.record.status = RunStatus::Cancelled;
            entry.record.updated_at = Utc::now();
        }
        Ok(entry.record.clone())
    }

    /// Whether cancellation was requested for `id`.
    #[must_use]
    pub fn is_cancel_requested(&self, id: &Id) -> bool {
        match self.inner.records.read() {
            Ok(records) => records
                .get(id)
                .is_some_and(|entry| entry.cancel.load(Ordering::SeqCst)),
            Err(_) => false,
        }
    }

    /// Clears the cancellation flag so a cancelled or failed run may resume.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown run.
    pub fn clear_cancel(&self, id: &Id) -> Result<()> {
        let records = self
            .inner
            .records
            .read()
            .map_err(|_| Error::validation("run registry lock is poisoned"))?;
        let entry = records.get(id).ok_or_else(|| Error::NotFound {
            kind: "run",
            id: id.to_string(),
        })?;
        entry.cancel.store(false, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> (RunStore, Id) {
        let store = RunStore::new();
        let id = store.alloc_id().expect("id");
        store
            .insert(RunRecord::new(id.clone(), RunKind::Pipeline, "test"))
            .expect("insert");
        (store, id)
    }

    #[test]
    fn insert_get_list_round_trip() {
        let (store, id) = record();
        let loaded = store.get(&id).expect("get");
        assert_eq!(loaded.status, RunStatus::Pending);
        assert_eq!(store.list().expect("list").len(), 1);
    }

    #[test]
    fn cancel_pending_flips_status() {
        let (store, id) = record();
        let cancelled = store.request_cancel(&id).expect("cancel");
        assert_eq!(cancelled.status, RunStatus::Cancelled);
        assert!(store.is_cancel_requested(&id));
    }

    #[test]
    fn checkpoints_track_completed_steps() {
        let (store, id) = record();
        let now = Utc::now();
        store
            .checkpoint(
                &id,
                Checkpoint {
                    step_id: "s1".to_owned(),
                    status: StepStatus::Completed,
                    artifacts: vec!["evidence".to_owned()],
                    detail: None,
                    latency_ms: Some(7),
                    at: now,
                },
            )
            .expect("checkpoint");
        let loaded = store.get(&id).expect("get");
        assert_eq!(loaded.completed_steps(), vec!["s1".to_owned()]);
    }

    #[test]
    fn artifacts_cache_by_key() {
        let (store, id) = record();
        store
            .put_artifact(
                &id,
                Artifact {
                    key: "evidence".to_owned(),
                    kind: ArtifactKind::Evidence,
                    payload: serde_json::json!({"items": []}),
                    produced_by: Some("s1".to_owned()),
                    at: Utc::now(),
                },
            )
            .expect("put");
        let artifact = store.artifact(&id, "evidence").expect("artifact");
        assert_eq!(artifact.kind, ArtifactKind::Evidence);
        assert!(store.artifact(&id, "missing").is_err());
    }
}
