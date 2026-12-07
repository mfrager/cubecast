//! Source registry, sync, ingestion records, and derived artifacts (Phase 3:
//! design §§7-9).
//!
//! Filesystem sync walks a directory and, per file, collects an [`Item`]
//! (bytes, hash, locator), derives a [`Document`] (stable per source path),
//! a content-addressed [`Representation`], and fixed-size [`Segment`]s.
//! Sync and derivation only create records: re-sync re-references unchanged
//! items and appends new representations for changed bytes; nothing is
//! silently overwritten. No LLM surface.

use std::collections::BTreeMap;
use std::sync::RwLock;

use chrono::Utc;
use ontology_core::command::{CollectionResult, CommandResult, SourceCommand};
use ontology_core::context::ProvenanceRef;
use ontology_core::docs::{
    document_id_for, hex_hash, ByteRange, ChunkRecord, Document, Representation,
    RepresentationKind, Segment, SegmentKind,
};
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::source::{Ingestion, IngestionStatus, Item, Source, SourceKind, SyncPolicy};

use crate::service::ApplicationService;

/// Maximum file size collected by filesystem sync (16 MiB); larger files are
/// recorded as errors and the ingestion completes as partial.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Fixed chunk window for the Phase 3 chunker (`text.fixed_size` v1).
const CHUNK_WINDOW: usize = 500;

/// Registry and derivation state for the `Source` command family.
pub struct SourceService {
    sources: RwLock<BTreeMap<String, Source>>,
    ingestions: RwLock<BTreeMap<String, Ingestion>>,
    items: RwLock<BTreeMap<String, Item>>,
    documents: RwLock<BTreeMap<String, Document>>,
    representations: RwLock<BTreeMap<String, Representation>>,
    segments: RwLock<BTreeMap<String, Segment>>,
}

impl Default for SourceService {
    fn default() -> Self {
        Self::new()
    }
}

impl SourceService {
    /// Creates empty registries.
    #[must_use]
    pub fn new() -> Self {
        Self {
            sources: RwLock::new(BTreeMap::new()),
            ingestions: RwLock::new(BTreeMap::new()),
            items: RwLock::new(BTreeMap::new()),
            documents: RwLock::new(BTreeMap::new()),
            representations: RwLock::new(BTreeMap::new()),
            segments: RwLock::new(BTreeMap::new()),
        }
    }

    /// Dispatches one [`SourceCommand`].
    pub fn execute(&self, command: SourceCommand) -> Result<CommandResult> {
        match command {
            SourceCommand::SourceCreate {
                id,
                kind,
                locator,
                credentials_ref,
                sync_policy,
                datasets,
            } => {
                let id = id.unwrap_or_else(|| {
                    Id::new(format!(
                        "urn:onto:source:{}",
                        ontology_core::id::OperationId::generate()
                    ))
                    .expect("generated source IRIs are valid")
                });
                let source = Source {
                    id: id.clone(),
                    kind,
                    locator,
                    credentials_ref,
                    sync_policy: sync_policy.unwrap_or(SyncPolicy::Manual),
                    datasets,
                    context: Vec::new(),
                };
                source.validate()?;
                let mut sources = write(&self.sources)?;
                if sources.contains_key(id.as_str()) {
                    return Err(Error::Conflict {
                        kind: "source",
                        id: id.to_string(),
                    });
                }
                sources.insert(id.to_string(), source.clone());
                resource("source", &id, &source)
            }
            SourceCommand::SourceGet { id } => {
                let sources = read(&self.sources)?;
                let source = sources.get(id.as_str()).ok_or_else(|| Error::NotFound {
                    kind: "source",
                    id: id.to_string(),
                })?;
                resource("source", &id, source)
            }
            SourceCommand::SourceList => {
                let sources = read(&self.sources)?;
                let mut values: Vec<&Source> = sources.values().collect();
                values.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
                collection(values)
            }
            SourceCommand::SourceDelete { id } => {
                let mut sources = write(&self.sources)?;
                if sources.remove(id.as_str()).is_none() {
                    return Err(Error::NotFound {
                        kind: "source",
                        id: id.to_string(),
                    });
                }
                // Collected records are retained: deleting a registration never
                // deletes ingestion history, items, or derived artifacts.
                Ok(CommandResult::Report(
                    ontology_core::command::OperationReport {
                        operation: "delete_source".to_owned(),
                        affected: 1,
                        message: None,
                    },
                ))
            }
            SourceCommand::SourceSync { id } => {
                let source = read(&self.sources)?
                    .get(id.as_str())
                    .cloned()
                    .ok_or_else(|| Error::NotFound {
                        kind: "source",
                        id: id.to_string(),
                    })?;
                let ingestion = self.sync(&source)?;
                resource("ingestion", &ingestion.id.clone(), &ingestion)
            }
            SourceCommand::IngestionGet { id } => {
                let ingestions = read(&self.ingestions)?;
                let ingestion = ingestions.get(id.as_str()).ok_or_else(|| Error::NotFound {
                    kind: "ingestion",
                    id: id.to_string(),
                })?;
                resource("ingestion", &id, ingestion)
            }
            SourceCommand::IngestionList { source } => {
                let ingestions = read(&self.ingestions)?;
                let mut values: Vec<&Ingestion> = ingestions
                    .values()
                    .filter(|ingestion| source.as_ref().is_none_or(|s| &ingestion.source == s))
                    .collect();
                values.sort_by_key(|ingestion| ingestion.started_at);
                collection(values)
            }
            SourceCommand::ItemGet { id } => {
                let items = read(&self.items)?;
                let item = items.get(id.as_str()).ok_or_else(|| Error::NotFound {
                    kind: "item",
                    id: id.to_string(),
                })?;
                resource("item", &id, item)
            }
            SourceCommand::ItemList { source, ingestion } => {
                let items = read(&self.items)?;
                let mut values: Vec<&Item> = items
                    .values()
                    .filter(|item| {
                        source.as_ref().is_none_or(|s| &item.source == s)
                            && ingestion.as_ref().is_none_or(|i| &item.ingestion == i)
                    })
                    .collect();
                values.sort_by(|a, b| a.locator.cmp(&b.locator));
                collection(values)
            }
            SourceCommand::DocumentGet { id } => {
                let documents = read(&self.documents)?;
                let document = documents.get(id.as_str()).ok_or_else(|| Error::NotFound {
                    kind: "document",
                    id: id.to_string(),
                })?;
                resource("document", &id, document)
            }
            SourceCommand::DocumentList => {
                let documents = read(&self.documents)?;
                let mut values: Vec<&Document> = documents.values().collect();
                values.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
                collection(values)
            }
            SourceCommand::SegmentList { document } => {
                let segments = read(&self.segments)?;
                let mut values: Vec<&Segment> = segments
                    .values()
                    .filter(|segment| document.as_ref().is_none_or(|d| &segment.document == d))
                    .collect();
                values.sort_by(|a, b| {
                    (a.document.as_str(), a.ordinal).cmp(&(b.document.as_str(), b.ordinal))
                });
                collection(values)
            }
        }
    }

    /// Runs one sync attempt against `source`, creating a new ingestion record.
    fn sync(&self, source: &Source) -> Result<Ingestion> {
        if source.kind != SourceKind::Filesystem {
            return Err(Error::Unsupported {
                operation: format!(
                    "sync for {:?} sources (only filesystem sync in Phase 3)",
                    source.kind
                ),
            });
        }
        let run = ontology_core::id::OperationId::generate().to_string();
        let ingestion_id = Id::new(format!("urn:onto:ingestion:{run}"))
            .expect("generated ingestion IRIs are valid");
        let mut ingestion = Ingestion {
            id: ingestion_id.clone(),
            source: source.id.clone(),
            locator_snapshot: source.locator.clone(),
            started_at: Utc::now(),
            completed_at: None,
            status: IngestionStatus::Succeeded,
            items: Vec::new(),
            errors: Vec::new(),
            retry_count: 0,
        };
        match self.collect_filesystem(source, &ingestion_id, &run, &mut ingestion) {
            Ok(()) => {}
            Err(error) => {
                ingestion.errors.push(error.to_string());
                ingestion.status = IngestionStatus::Failed;
            }
        }
        if !ingestion.errors.is_empty() && ingestion.status == IngestionStatus::Succeeded {
            ingestion.status = IngestionStatus::Partial;
        }
        ingestion.completed_at = Some(Utc::now());
        write(&self.ingestions)?.insert(ingestion_id.to_string(), ingestion.clone());
        Ok(ingestion)
    }

    /// Walks the source directory; per file, re-references or creates the item
    /// chain. New bytes always create new records; unchanged bytes reuse them.
    fn collect_filesystem(
        &self,
        source: &Source,
        ingestion_id: &Id,
        run: &str,
        ingestion: &mut Ingestion,
    ) -> Result<()> {
        let root = std::path::Path::new(&source.locator);
        if !root.is_dir() {
            return Err(Error::Invalid {
                detail: format!("source locator {} is not a directory", root.display()),
            });
        }
        let mut stack = vec![root.to_path_buf()];
        let mut files = Vec::new();
        while let Some(directory) = stack.pop() {
            let entries = std::fs::read_dir(&directory).map_err(|error| Error::Io {
                detail: format!("could not list {}: {error}", directory.display()),
            })?;
            for entry in entries {
                let entry = entry.map_err(|error| Error::Io {
                    detail: format!("could not read entry: {error}"),
                })?;
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    files.push(path);
                }
            }
        }
        files.sort();
        for path in files {
            let locator = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            match self.collect_file(source, ingestion_id, run, &locator, &path) {
                Ok(item_id) => {
                    if !ingestion.items.contains(&item_id) {
                        ingestion.items.push(item_id);
                    }
                }
                Err(error) => ingestion.errors.push(format!("{locator}: {error}")),
            }
        }
        Ok(())
    }

    /// Collects one file: returns the (possibly pre-existing) item IRI.
    fn collect_file(
        &self,
        source: &Source,
        ingestion_id: &Id,
        run: &str,
        locator: &str,
        path: &std::path::Path,
    ) -> Result<Id> {
        let bytes = std::fs::read(path).map_err(|error| Error::Io {
            detail: format!("could not read {}: {error}", path.display()),
        })?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::Limit {
                limit: MAX_FILE_BYTES,
                actual: bytes.len() as u64,
            });
        }
        let hash = hex_hash(&bytes);
        let item_id = Item::id_for(&source.id, locator, &hash);
        if read(&self.items)?.contains_key(item_id.as_str()) {
            return Ok(item_id);
        }
        let item = Item {
            id: item_id.clone(),
            source: source.id.clone(),
            ingestion: ingestion_id.clone(),
            locator: locator.to_owned(),
            bytes: bytes.len() as u64,
            hash: hash.clone(),
            media_type: media_type_for(path),
            collected_at: Utc::now(),
        };
        write(&self.items)?.insert(item_id.to_string(), item);
        self.derive_document(source, ingestion_id, run, &item_id, locator, &bytes)?;
        Ok(item_id)
    }

    /// Derives the document chain for a new item: stable document per source
    /// path, content-addressed representation, fixed-size segments.
    fn derive_document(
        &self,
        source: &Source,
        ingestion_id: &Id,
        run: &str,
        item_id: &Id,
        locator: &str,
        bytes: &[u8],
    ) -> Result<()> {
        let document_id = document_id_for(&source.id, locator);
        let mut documents = write(&self.documents)?;
        let document = documents
            .entry(document_id.to_string())
            .or_insert_with(|| Document {
                id: document_id.clone(),
                items: Vec::new(),
                representations: Vec::new(),
                datasets: source.datasets.clone(),
                provenance: vec![ProvenanceRef {
                    layer: "ingestion".to_owned(),
                    run: Some(ingestion_id.to_string()),
                }],
            });
        if !document.items.contains(item_id) {
            document.items.push(item_id.clone());
        }
        let text = String::from_utf8(bytes.to_vec()).ok();
        let document_id = document.id.clone();
        let is_new_representation = text.is_some();
        drop(documents);
        if let Some(text) = text {
            self.derive_representation(&document_id, ingestion_id, run, locator, &text)?;
        }
        let _ = (is_new_representation, run);
        Ok(())
    }

    /// Creates (or reuses) the content-addressed representation and its
    /// segments for converted text.
    fn derive_representation(
        &self,
        document_id: &Id,
        ingestion_id: &Id,
        run: &str,
        locator: &str,
        text: &str,
    ) -> Result<()> {
        let representation_id = Representation::id_for_bytes(text.as_bytes());
        let mut representations = write(&self.representations)?;
        let is_new = !representations.contains_key(representation_id.as_str());
        if is_new {
            representations.insert(
                representation_id.to_string(),
                Representation {
                    id: representation_id.clone(),
                    document: document_id.clone(),
                    kind: representation_kind_for(locator),
                    content_hash: hex_hash(text.as_bytes()),
                    transformer: "text.extract".to_owned(),
                    transformer_version: "1".to_owned(),
                    run: run.to_owned(),
                    content: Some(text.to_owned()),
                },
            );
        }
        drop(representations);
        let mut documents = write(&self.documents)?;
        if let Some(document) = documents.get_mut(document_id.as_str()) {
            if !document.representations.contains(&representation_id) {
                document.representations.push(representation_id.clone());
            }
        }
        drop(documents);
        if is_new {
            self.chunk(document_id, &representation_id, ingestion_id, run, text)?;
        }
        let _ = ingestion_id;
        Ok(())
    }

    /// Fixed-size chunking (`text.fixed_size` v1): contiguous, non-overlapping
    /// windows with byte offsets; deterministic per representation.
    fn chunk(
        &self,
        document_id: &Id,
        representation_id: &Id,
        ingestion_id: &Id,
        run: &str,
        text: &str,
    ) -> Result<()> {
        let mut segments = write(&self.segments)?;
        let mut windows: Vec<(String, u64, u64)> = Vec::new();
        let mut current = String::new();
        let mut current_chars = 0_usize;
        let mut window_start = 0_u64;
        let mut byte_pos = 0_u64;
        for ch in text.chars() {
            if current_chars == CHUNK_WINDOW {
                windows.push((std::mem::take(&mut current), window_start, byte_pos));
                window_start = byte_pos;
                current_chars = 0;
            }
            byte_pos += ch.len_utf8() as u64;
            current.push(ch);
            current_chars += 1;
        }
        if !current.is_empty() {
            windows.push((current, window_start, byte_pos));
        }
        for (ordinal, (piece, start, end)) in windows.into_iter().enumerate() {
            let ordinal = ordinal as u64;
            let segment = Segment {
                id: Segment::id_for(representation_id, SegmentKind::SemanticChunk, ordinal),
                document: document_id.clone(),
                representation: representation_id.clone(),
                kind: SegmentKind::SemanticChunk,
                parent: None,
                ordinal,
                offsets: Some(ByteRange { start, end }),
                text: Some(piece.clone()),
                embedding_ref: None,
                char_count: piece.chars().count() as u64,
                token_count: None,
                chunker: Some(ChunkRecord {
                    chunker: "text.fixed_size".to_owned(),
                    version: "1".to_owned(),
                    parameters: serde_json::json!({ "window": CHUNK_WINDOW }),
                    run: run.to_owned(),
                }),
            };
            segment.validate()?;
            segments.entry(segment.id.to_string()).or_insert(segment);
        }
        let _ = ingestion_id;
        Ok(())
    }
}

fn representation_kind_for(locator: &str) -> RepresentationKind {
    let extension = std::path::Path::new(locator)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "md" | "markdown" => RepresentationKind::Markdown,
        "html" | "htm" => RepresentationKind::Html,
        "json" => RepresentationKind::Json,
        "xml" => RepresentationKind::Xml,
        _ => RepresentationKind::PlainText,
    }
}

fn media_type_for(path: &std::path::Path) -> Option<String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "md" | "markdown" => Some("text/markdown".to_owned()),
        "txt" => Some("text/plain".to_owned()),
        "html" | "htm" => Some("text/html".to_owned()),
        "json" => Some("application/json".to_owned()),
        "xml" => Some("application/xml".to_owned()),
        _ => None,
    }
}

fn read<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockReadGuard<'_, T>> {
    lock.read().map_err(|_| Error::Storage {
        detail: "source registry lock poisoned".to_owned(),
    })
}

fn write<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockWriteGuard<'_, T>> {
    lock.write().map_err(|_| Error::Storage {
        detail: "source registry lock poisoned".to_owned(),
    })
}

fn resource<T: serde::Serialize>(kind: &str, id: &Id, value: &T) -> Result<CommandResult> {
    Ok(CommandResult::Resource(ApplicationService::resource(
        id, kind, value,
    )?))
}

fn collection<T: serde::Serialize>(values: Vec<&T>) -> Result<CommandResult> {
    let items = values
        .iter()
        .map(|value| serde_json::to_value(value).map_err(Error::serialization))
        .collect::<Result<Vec<_>>>()?;
    let count = items.len();
    Ok(CommandResult::Collection(CollectionResult {
        count,
        items,
        limit: count,
        offset: 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ontology_core::command::{Command, SourceCommand};
    use std::io::Write as _;

    fn write_file(directory: &std::path::Path, name: &str, contents: &str) -> std::path::PathBuf {
        let path = directory.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        let mut file = std::fs::File::create(&path).expect("create file");
        file.write_all(contents.as_bytes()).expect("write file");
        path
    }

    fn register(service: &SourceService, locator: &str) -> Id {
        let result = service
            .execute(SourceCommand::SourceCreate {
                id: None,
                kind: SourceKind::Filesystem,
                locator: locator.to_owned(),
                credentials_ref: None,
                sync_policy: None,
                datasets: Vec::new(),
            })
            .expect("create source");
        match result {
            CommandResult::Resource(resource) => Id::new(resource.id).expect("source id"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn sync(service: &SourceService, id: &Id) -> Ingestion {
        match service
            .execute(SourceCommand::SourceSync { id: id.clone() })
            .expect("sync")
        {
            CommandResult::Resource(resource) => {
                serde_json::from_value(resource.resource).expect("ingestion")
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn sync_collects_items_documents_and_segments() {
        let directory = tempfile::tempdir().expect("temp dir");
        write_file(directory.path(), "notes.md", &"hello world\n".repeat(100));
        write_file(directory.path(), "data/nested.txt", "nested content");
        let service = SourceService::new();
        let id = register(&service, &directory.path().to_string_lossy());
        let ingestion = sync(&service, &id);
        assert_eq!(ingestion.status, IngestionStatus::Succeeded);
        assert_eq!(ingestion.items.len(), 2);

        // Provenance chain: item -> ingestion/source, segments -> document.
        let items = match service
            .execute(SourceCommand::ItemList {
                source: Some(id.clone()),
                ingestion: None,
            })
            .expect("items")
        {
            CommandResult::Collection(collection) => collection,
            other => panic!("unexpected: {other:?}"),
        };
        assert_eq!(items.count, 2);
        let documents = match service
            .execute(SourceCommand::DocumentList)
            .expect("documents")
        {
            CommandResult::Collection(collection) => collection,
            other => panic!("unexpected: {other:?}"),
        };
        assert_eq!(documents.count, 2);
        let segments = match service
            .execute(SourceCommand::SegmentList { document: None })
            .expect("segments")
        {
            CommandResult::Collection(collection) => collection,
            other => panic!("unexpected: {other:?}"),
        };
        assert!(!segments.items.is_empty());
        // Offsets are contiguous within each representation.
        let mut by_representation: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
        for item in &segments.items {
            let representation = item["representation"].as_str().expect("representation");
            let offsets = &item["offsets"];
            by_representation
                .entry(representation.to_owned())
                .or_default()
                .push((
                    offsets["start"].as_u64().expect("start"),
                    offsets["end"].as_u64().expect("end"),
                ));
        }
        for (_, mut ranges) in by_representation {
            ranges.sort();
            assert_eq!(ranges[0].0, 0);
            for pair in ranges.windows(2) {
                assert_eq!(pair[0].1, pair[1].0);
            }
        }
        // Command round-trip.
        let command = Command::Source(SourceCommand::SourceSync { id });
        let value = serde_json::to_value(&command).expect("serialize");
        assert_eq!(value["family"], "source");
        assert_eq!(
            serde_json::from_value::<Command>(value).expect("round trip"),
            command
        );
    }

    #[test]
    fn resync_creates_new_ingestion_without_overwrite() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = write_file(directory.path(), "doc.txt", "version one");
        let service = SourceService::new();
        let id = register(&service, &directory.path().to_string_lossy());

        let first = sync(&service, &id);
        assert_eq!(first.items.len(), 1);
        let first_item = first.items[0].clone();

        // Unchanged re-sync: new ingestion, same item, no duplicates.
        let second = sync(&service, &id);
        assert_ne!(second.id, first.id);
        assert_eq!(second.items, vec![first_item.clone()]);
        let items = match service
            .execute(SourceCommand::ItemList {
                source: Some(id.clone()),
                ingestion: None,
            })
            .expect("items")
        {
            CommandResult::Collection(collection) => collection,
            other => panic!("unexpected: {other:?}"),
        };
        assert_eq!(items.count, 1);

        // Changed bytes: new item appended, old item retained.
        std::fs::write(&path, "version two!!").expect("rewrite");
        let third = sync(&service, &id);
        assert_eq!(third.items.len(), 1);
        assert_ne!(third.items[0], first_item);
        let items = match service
            .execute(SourceCommand::ItemList {
                source: Some(id.clone()),
                ingestion: None,
            })
            .expect("items")
        {
            CommandResult::Collection(collection) => collection,
            other => panic!("unexpected: {other:?}"),
        };
        assert_eq!(items.count, 2);
        // Same document gained a second representation; both retained.
        let documents = match service
            .execute(SourceCommand::DocumentList)
            .expect("documents")
        {
            CommandResult::Collection(collection) => collection,
            other => panic!("unexpected: {other:?}"),
        };
        assert_eq!(documents.count, 1);
        assert_eq!(
            documents.items[0]["representations"]
                .as_array()
                .expect("reps")
                .len(),
            2
        );
    }

    #[test]
    fn non_filesystem_sync_is_unsupported() {
        let service = SourceService::new();
        let result = service.execute(SourceCommand::SourceCreate {
            id: None,
            kind: SourceKind::Http,
            locator: "https://example.org/feed".to_owned(),
            credentials_ref: None,
            sync_policy: None,
            datasets: Vec::new(),
        });
        let id = match result.expect("create") {
            CommandResult::Resource(resource) => Id::new(resource.id).expect("id"),
            other => panic!("unexpected: {other:?}"),
        };
        assert!(matches!(
            service.execute(SourceCommand::SourceSync { id }),
            Err(Error::Unsupported { .. })
        ));
    }
}
