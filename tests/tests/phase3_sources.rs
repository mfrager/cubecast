//! Phase 3 acceptance: filesystem source sync, segment addressability, and
//! the source → item → document → segment provenance chain.
//!
//! Mock-LLM policy: no LLM surface in this phase; no mock backend needed.

use std::collections::BTreeMap;

use ontology_application::ApplicationService;
use ontology_core::command::{Command, CommandResult, SourceCommand};
use ontology_core::docs::Segment;
use ontology_core::id::Id;
use ontology_core::rdf::OntologyService;
use ontology_core::source::{Ingestion, IngestionStatus, Item, Source, SourceKind};
use ontology_integration_tests::memory_store_handle;

fn service() -> ApplicationService {
    ApplicationService::new(memory_store_handle())
}

fn source_id(result: CommandResult) -> Id {
    match result {
        CommandResult::Resource(resource) => Id::new(resource.id).expect("source id"),
        other => panic!("unexpected: {other:?}"),
    }
}

async fn sync(service: &ApplicationService, id: &Id) -> Ingestion {
    match service
        .execute(Command::Source(SourceCommand::SourceSync {
            id: id.clone(),
        }))
        .await
        .expect("sync")
    {
        CommandResult::Resource(resource) => {
            serde_json::from_value(resource.resource).expect("ingestion")
        }
        other => panic!("unexpected: {other:?}"),
    }
}

fn write_tree(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("papers")).expect("papers dir");
    std::fs::write(
        root.join("papers/p1.md"),
        "# Paper\n\nAbstract text here.\n",
    )
    .expect("p1");
    std::fs::write(root.join("papers/p2.txt"), "plain notes\nline two\n").expect("p2");
    std::fs::write(root.join("binary.bin"), [0x00_u8, 0xFF, 0x42]).expect("bin");
}

#[tokio::test]
async fn filesystem_sync_builds_the_full_chain() {
    let directory = tempfile::tempdir().expect("temp dir");
    write_tree(directory.path());
    let service = service();

    let id = source_id(
        service
            .execute(Command::Source(SourceCommand::SourceCreate {
                id: None,
                kind: SourceKind::Filesystem,
                locator: directory.path().to_string_lossy().into_owned(),
                credentials_ref: None,
                sync_policy: None,
                datasets: Vec::new(),
            }))
            .await
            .expect("create source"),
    );
    let ingestion = sync(&service, &id).await;
    assert_eq!(ingestion.status, IngestionStatus::Succeeded);
    assert_eq!(ingestion.items.len(), 3);
    assert!(ingestion.errors.is_empty());

    // Items carry source + ingestion provenance.
    let items: Vec<Item> = match service
        .execute(Command::Source(SourceCommand::ItemList {
            source: Some(id.clone()),
            ingestion: Some(ingestion.id.clone()),
        }))
        .await
        .expect("items")
    {
        CommandResult::Collection(collection) => {
            assert_eq!(collection.count, 3);
            collection
                .items
                .into_iter()
                .map(|item| serde_json::from_value(item).expect("item"))
                .collect()
        }
        other => panic!("unexpected: {other:?}"),
    };
    for item in &items {
        assert_eq!(item.source, id);
        assert_eq!(item.ingestion, ingestion.id);
        assert!(!item.hash.is_empty());
        assert!(item.bytes > 0);
    }

    // Documents derive from items; representations are content-addressed.
    let documents: Vec<ontology_core::docs::Document> = match service
        .execute(Command::Source(SourceCommand::DocumentList))
        .await
        .expect("documents")
    {
        CommandResult::Collection(collection) => {
            assert_eq!(collection.count, 3);
            collection
                .items
                .into_iter()
                .map(|item| serde_json::from_value(item).expect("document"))
                .collect()
        }
        other => panic!("unexpected: {other:?}"),
    };
    for document in &documents {
        assert_eq!(document.items.len(), 1);
        assert!(items.iter().any(|item| item.id == document.items[0]));
        for representation in &document.representations {
            assert!(
                representation.as_str().starts_with("urn:sha256:"),
                "representation is content-addressed"
            );
        }
    }
    // Binary file yields a document with no text representation.
    let binary = documents
        .iter()
        .find(|document| document.representations.is_empty())
        .expect("binary document without representations");

    // Segments address their representation with contiguous byte offsets.
    let segments: Vec<Segment> = match service
        .execute(Command::Source(SourceCommand::SegmentList {
            document: None,
        }))
        .await
        .expect("segments")
    {
        CommandResult::Collection(collection) => {
            assert!(!collection.items.is_empty());
            collection
                .items
                .into_iter()
                .map(|item| serde_json::from_value(item).expect("segment"))
                .collect()
        }
        other => panic!("unexpected: {other:?}"),
    };
    assert!(segments.iter().all(|segment| segment.document != binary.id));
    let mut by_representation: BTreeMap<String, Vec<&Segment>> = BTreeMap::new();
    for segment in &segments {
        segment.validate().expect("segment offsets valid");
        assert!(segment.token_count.is_none(), "no tokenizer before Phase 6");
        assert!(segment.embedding_ref.is_none(), "no vectors before Phase 6");
        by_representation
            .entry(segment.representation.to_string())
            .or_default()
            .push(segment);
    }
    for (_, mut group) in by_representation {
        group.sort_by_key(|segment| segment.ordinal);
        let mut cursor = 0_u64;
        for segment in group {
            let offsets = segment.offsets.expect("offsets");
            assert_eq!(offsets.start, cursor);
            cursor = offsets.end;
            // Segment text matches its byte window.
            assert_eq!(
                segment.text.as_ref().expect("text").len() as u64,
                offsets.len()
            );
        }
    }

    // Source inspection round-trips; ingestion history lists both.
    let fetched: Source = match service
        .execute(Command::Source(SourceCommand::SourceGet { id: id.clone() }))
        .await
        .expect("get source")
    {
        CommandResult::Resource(resource) => {
            serde_json::from_value(resource.resource).expect("source")
        }
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(fetched.kind, SourceKind::Filesystem);
    let history = match service
        .execute(Command::Source(SourceCommand::IngestionList {
            source: Some(id.clone()),
        }))
        .await
        .expect("history")
    {
        CommandResult::Collection(collection) => collection,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(history.count, 1);
}

#[tokio::test]
async fn resync_never_overwrites_and_delete_retains_records() {
    let directory = tempfile::tempdir().expect("temp dir");
    std::fs::write(directory.path().join("doc.txt"), "v1").expect("v1");
    let service = service();
    let id = source_id(
        service
            .execute(Command::Source(SourceCommand::SourceCreate {
                id: None,
                kind: SourceKind::Filesystem,
                locator: directory.path().to_string_lossy().into_owned(),
                credentials_ref: None,
                sync_policy: None,
                datasets: Vec::new(),
            }))
            .await
            .expect("create"),
    );
    let first = sync(&service, &id).await;
    let second = sync(&service, &id).await;
    assert_ne!(second.id, first.id, "each sync mints a new ingestion");
    assert_eq!(second.items, first.items, "unchanged bytes re-referenced");

    std::fs::write(directory.path().join("doc.txt"), "v2-changed").expect("v2");
    let third = sync(&service, &id).await;
    assert_ne!(third.items, first.items, "changed bytes mint a new item");

    // Deleting the registration retains every collected record.
    match service
        .execute(Command::Source(SourceCommand::SourceDelete {
            id: id.clone(),
        }))
        .await
        .expect("delete")
    {
        CommandResult::Report(report) => assert_eq!(report.affected, 1),
        other => panic!("unexpected: {other:?}"),
    }
    let items = match service
        .execute(Command::Source(SourceCommand::ItemList {
            source: Some(id.clone()),
            ingestion: None,
        }))
        .await
        .expect("items survive")
    {
        CommandResult::Collection(collection) => collection,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(items.count, 2, "both item generations retained");
    assert!(
        service
            .execute(Command::Source(SourceCommand::SourceSync { id }))
            .await
            .is_err(),
        "sync after delete is NotFound"
    );
}
