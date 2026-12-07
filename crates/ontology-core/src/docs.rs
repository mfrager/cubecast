//! Documents, representations, and segments (Phase 3: design §§8-9).
//!
//! A document is a logical content object derived from one or more items. A
//! representation is one converted format for a document, content-addressed
//! where possible (`urn:sha256:<hex>`). Segments preserve hierarchy and
//! source locations (page, section, chunk, row, function). Conversion never
//! silently overwrites: re-parsing and re-chunking create new artifacts while
//! old ones remain for lineage.

use serde::{Deserialize, Serialize};

use crate::context::ProvenanceRef;
use crate::error::{Error, Result};
use crate::id::Id;
use crate::source::short_hash;

/// A logical content object derived from one or more items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    /// Document IRI (content-addressed for derived documents).
    pub id: Id,
    /// Items this document was derived from.
    #[serde(default)]
    pub items: Vec<Id>,
    /// Representation IRIs.
    #[serde(default)]
    pub representations: Vec<Id>,
    /// Datasets this document belongs to.
    #[serde(default)]
    pub datasets: Vec<Id>,
    /// Provenance chain (ingestion, source, run).
    #[serde(default)]
    pub provenance: Vec<ProvenanceRef>,
}

/// One converted content format for a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Representation {
    /// Representation IRI (content-addressed: `urn:sha256:<hex>`).
    pub id: Id,
    /// Parent document.
    pub document: Id,
    /// Format kind.
    pub kind: RepresentationKind,
    /// Lowercase hex SHA-256 of the converted bytes.
    pub content_hash: String,
    /// Producing transformation (e.g. `text.extract`, `html.to_markdown`).
    pub transformer: String,
    /// Transformer version.
    pub transformer_version: String,
    /// Run that produced this representation.
    pub run: String,
    /// Inline converted text for text-bearing kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl Representation {
    /// Derives the content-addressed IRI for converted bytes.
    pub fn id_for_bytes(bytes: &[u8]) -> Id {
        Id::new(format!("urn:sha256:{}", hex_hash(bytes))).expect("sha256 IRIs are valid")
    }
}

/// Converted format kinds (§8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepresentationKind {
    /// Markdown projection.
    Markdown,
    /// Plain-text projection.
    PlainText,
    /// HTML projection.
    Html,
    /// JSON projection.
    Json,
    /// XML projection.
    Xml,
    /// Syntax-tree projection.
    Ast,
    /// OCR output.
    Ocr,
    /// Transcript projection.
    Transcript,
    /// Table projection.
    Table,
}

/// Inclusive-start, exclusive-end byte range into the representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteRange {
    /// First byte offset.
    pub start: u64,
    /// One past the last byte offset.
    pub end: u64,
}

impl ByteRange {
    /// Validates `start <= end`.
    pub fn validate(&self) -> Result<()> {
        if self.start > self.end {
            return Err(Error::validation(format!(
                "byte range {}..{} is inverted",
                self.start, self.end
            )));
        }
        Ok(())
    }

    /// Length in bytes.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    /// Whether the range is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// How a segment was produced (chunking is a typed transformation, §9.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChunkRecord {
    /// Chunker identity (e.g. `text.fixed_size`).
    pub chunker: String,
    /// Chunker version.
    pub version: String,
    /// Chunker parameters (window, overlap, …).
    #[serde(default)]
    pub parameters: serde_json::Value,
    /// Run that produced the segment.
    pub run: String,
}

/// One addressable unit of a representation (§9.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    /// Segment IRI (derived from representation + ordinal + kind).
    pub id: Id,
    /// Parent document.
    pub document: Id,
    /// Representation this segments.
    pub representation: Id,
    /// Segment kind.
    pub kind: SegmentKind,
    /// Hierarchical parent (section → paragraph, file → function).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    /// Position among siblings.
    pub ordinal: u64,
    /// Source offsets where available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offsets: Option<ByteRange>,
    /// Segment text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Reference to a vector embedding (Phase 6+; None until indexed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_ref: Option<String>,
    /// Character count.
    pub char_count: u64,
    /// Token count (None until a tokenizer runs; Phase 6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_count: Option<u64>,
    /// Chunking record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunker: Option<ChunkRecord>,
}

impl Segment {
    /// Derives a stable segment IRI from representation, kind, and ordinal.
    pub fn id_for(representation: &Id, kind: SegmentKind, ordinal: u64) -> Id {
        Id::new(format!(
            "urn:onto:segment:{}-{:?}-{ordinal}",
            short_hash(representation.as_str()),
            kind
        ))
        .expect("derived segment IRIs are valid")
    }

    /// Validates offset shape.
    ///
    /// Offsets address the parent representation, not the segment's own text,
    /// so only `start <= end` is checked here; callers holding the
    /// representation verify containment against its length.
    pub fn validate(&self) -> Result<()> {
        if let Some(offsets) = &self.offsets {
            offsets.validate()?;
        }
        Ok(())
    }
}

/// Segment addressability kinds (§9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentKind {
    /// One page.
    Page,
    /// One section.
    Section,
    /// One paragraph.
    Paragraph,
    /// One table.
    Table,
    /// One table row.
    Row,
    /// One figure.
    Figure,
    /// One code unit (function, class, block).
    CodeUnit,
    /// One transcript turn.
    TranscriptTurn,
    /// One semantic chunk.
    SemanticChunk,
}

/// Derives a stable document IRI for one source path.
///
/// Identity is per path, not per content: re-parsing changed bytes appends
/// new representations to the same document.
#[must_use]
pub fn document_id_for(source: &crate::id::Id, locator: &str) -> crate::id::Id {
    crate::id::Id::new(format!(
        "urn:onto:document:{}-{}",
        short_hash(source.as_str()),
        short_hash(locator)
    ))
    .expect("derived document IRIs are valid")
}

/// Lowercase hex SHA-256 of bytes.
pub fn hex_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn representation_ids_are_content_stable() {
        let first = Representation::id_for_bytes(b"hello");
        let second = Representation::id_for_bytes(b"hello");
        let other = Representation::id_for_bytes(b"world");
        assert_eq!(first, second);
        assert_ne!(first, other);
        assert!(first.as_str().starts_with("urn:sha256:"));
    }

    #[test]
    fn byte_ranges_validate() {
        assert!(ByteRange { start: 0, end: 10 }.validate().is_ok());
        assert!(ByteRange { start: 5, end: 5 }.validate().is_ok());
        assert!(ByteRange { start: 9, end: 2 }.validate().is_err());
    }

    #[test]
    fn segments_validate_offset_shape() {
        let representation = Representation::id_for_bytes(b"doc");
        let document = Id::new("urn:example:doc:1").expect("document IRI");
        let segment = Segment {
            id: Segment::id_for(&representation, SegmentKind::SemanticChunk, 0),
            document,
            representation,
            kind: SegmentKind::SemanticChunk,
            parent: None,
            ordinal: 0,
            offsets: Some(ByteRange { start: 0, end: 4 }),
            text: Some("abcd".to_owned()),
            embedding_ref: None,
            char_count: 4,
            token_count: None,
            chunker: None,
        };
        assert!(segment.validate().is_ok());
        let mut bad = segment.clone();
        bad.offsets = Some(ByteRange { start: 99, end: 4 });
        assert!(bad.validate().is_err());
    }
}
