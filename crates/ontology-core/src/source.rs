//! Sources, ingestions, and items (Phase 3: design §7).
//!
//! A source is an independent RDF resource (`cc:Source`). One ingestion is one
//! collection attempt; items are collected objects before interpretation as
//! documents. Ingestion never parses semantics: it preserves bytes, locators,
//! hashes, and source offsets. Re-sync creates new records; nothing is
//! silently overwritten.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::context::DataPoint;
use crate::error::{Error, Result};
use crate::id::{Id, OperationId};

/// External data origin category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Local files and directories.
    Filesystem,
    /// HTTP and HTTPS endpoints.
    Http,
    /// Third-party APIs (host adapter owned by the caller).
    Api,
    /// Databases (explicit host adapters; no SQL driver bundled).
    Database,
    /// Object storage (reference-only; no cloud client bundled).
    ObjectStore,
    /// Message streams.
    Stream,
    /// Another dataset.
    Dataset,
    /// Another RDF graph.
    Graph,
}

/// When a source is synchronized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "policy", rename_all = "snake_case")]
pub enum SyncPolicy {
    /// Only on explicit request.
    Manual,
    /// On demand (per-query or per-pipeline).
    OnDemand,
    /// On a schedule; the string is an opaque cron expression.
    Scheduled {
        /// Cron expression, validated for shape only (non-empty).
        cron: String,
    },
}

/// An external data origin: an independent resource with its own locator,
/// permissions, provenance, validity, and contextual associations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// Source resource IRI.
    pub id: Id,
    /// Origin category.
    pub kind: SourceKind,
    /// Locator snapshot (path, URL, connection label, …).
    pub locator: String,
    /// Opaque secret handle; never a raw credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials_ref: Option<String>,
    /// Sync policy.
    pub sync_policy: SyncPolicy,
    /// Datasets this source feeds.
    #[serde(default)]
    pub datasets: Vec<Id>,
    /// Ambient context captured at registration.
    #[serde(default)]
    pub context: Vec<DataPoint>,
}

impl Source {
    /// Validates the descriptor shape (locator non-empty, cron non-blank).
    pub fn validate(&self) -> Result<()> {
        if self.locator.trim().is_empty() {
            return Err(Error::validation("source locator must not be empty"));
        }
        if let SyncPolicy::Scheduled { cron } = &self.sync_policy {
            if cron.trim().is_empty() {
                return Err(Error::validation(
                    "scheduled sync requires a cron expression",
                ));
            }
        }
        Ok(())
    }
}

/// One collection or synchronization attempt against a source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ingestion {
    /// Ingestion record IRI.
    pub id: Id,
    /// Source collected from.
    pub source: Id,
    /// Locator as observed by this attempt.
    pub locator_snapshot: String,
    /// Attempt start.
    pub started_at: DateTime<Utc>,
    /// Attempt end (None while running).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// Outcome.
    pub status: IngestionStatus,
    /// Collected item IRIs (existing items re-referenced, never rewritten).
    #[serde(default)]
    pub items: Vec<Id>,
    /// Non-fatal errors with retry metadata.
    #[serde(default)]
    pub errors: Vec<String>,
    /// Attempts so far for this ingestion.
    #[serde(default)]
    pub retry_count: u32,
}

/// Outcome of an ingestion attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IngestionStatus {
    /// All objects collected.
    Succeeded,
    /// Some objects collected; see `errors`.
    Partial,
    /// Nothing collected; see `errors`.
    Failed,
    /// Cancelled before completion.
    Cancelled,
}

/// A collected source object (file, row, message, page) before interpretation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Item IRI.
    pub id: Id,
    /// Source collected from.
    pub source: Id,
    /// Ingestion that first collected it.
    pub ingestion: Id,
    /// Source-local locator (path relative to the source root, URL, offset).
    pub locator: String,
    /// Byte length at collection.
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the collected bytes.
    pub hash: String,
    /// Media type when known (e.g. `text/markdown`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Collection time.
    pub collected_at: DateTime<Utc>,
}

impl Item {
    /// Derives a deterministic item IRI from source, locator, and content hash,
    /// so re-sync of unchanged bytes re-references the same item.
    pub fn id_for(source: &Id, locator: &str, hash: &str) -> Id {
        Id::new(format!(
            "urn:onto:item:{}-{}-{}",
            short_hash(source.as_str()),
            short_hash(locator),
            hash.get(..16).unwrap_or(hash)
        ))
        .expect("derived item IRIs are valid")
    }
}

/// Operation-scoped identifier for ingestion runs.
pub type IngestionRunId = OperationId;

/// Short hex fingerprint used in derived IRIs.
pub(crate) fn short_hash(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(value.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source {
            id: Id::new("urn:onto:source:research").expect("source IRI"),
            kind: SourceKind::Filesystem,
            locator: "./research".to_owned(),
            credentials_ref: None,
            sync_policy: SyncPolicy::Manual,
            datasets: Vec::new(),
            context: Vec::new(),
        }
    }

    #[test]
    fn valid_source_passes() {
        assert!(source().validate().is_ok());
    }

    #[test]
    fn blank_locator_and_cron_are_rejected() {
        let mut bad = source();
        bad.locator = "  ".to_owned();
        assert!(bad.validate().is_err());
        let mut bad = source();
        bad.sync_policy = SyncPolicy::Scheduled {
            cron: String::new(),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn item_ids_are_content_stable() {
        let source_id = Id::new("urn:onto:source:s").expect("source IRI");
        let first = Item::id_for(&source_id, "a.txt", "abc123");
        let second = Item::id_for(&source_id, "a.txt", "abc123");
        let changed = Item::id_for(&source_id, "a.txt", "def456");
        assert_eq!(first, second);
        assert_ne!(first, changed);
    }
}
