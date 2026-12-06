use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ontology_datacatalog::{
    Catalog, CatalogDocument, CatalogKind, CatalogManager, CatalogReference, Collection, Dataset,
    ExternalRecord, ExternalSource, FieldMapping, FilesystemAdapter, Id, KeySelector,
    LocalCatalogRepository, MappingService, MappingTarget, ObjectStoreAdapter, Replica, Resource,
    ResourceMapping, SqlExecutor, SqlLookupProvider, SqlSource, StorageLocation, StorageProvider,
};
use ontology_rdf::OxigraphStore;

fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}

fn write_catalog_fixture(dir: &std::path::Path) -> (Id, Id, Id) {
    let data = dir.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("customer-1.json"), br#"{"id":1}"#).unwrap();
    fs::write(data.join("customer-2.json"), br#"{"id":2}"#).unwrap();

    let root_id = id("urn:catalog:root");
    let sub_id = id("urn:catalog:organization:acme");
    let dataset_id = id("urn:dataset:customers");
    let resource_one = id("urn:resource:customer-1");
    let resource_two = id("urn:resource:customer-2");
    let collection_id = id("urn:collection:customers");
    let fs_provider = id("urn:storage:host-a");
    let s3_provider = id("urn:storage:s3");
    let fs_location = id("urn:storage:host-a:data");
    let s3_location = id("urn:storage:s3:root");

    let mut sub = CatalogDocument::new(
        Catalog::new(sub_id.clone(), CatalogKind::Organization, "Acme").with_location("acme.ttl"),
    );
    let mut dataset =
        Dataset::new(dataset_id.clone(), "customers").with_resource(resource_one.clone());
    dataset.resources.push(resource_two.clone());
    dataset.collections.push(collection_id.clone());
    dataset.catalog = Some(sub_id.clone());
    sub.add(&dataset);
    sub.add(
        &Collection::new(collection_id.clone(), "customer files")
            .with_member(resource_one.clone())
            .with_member(resource_two.clone()),
    );
    sub.add(
        &Resource::new(resource_one.clone(), "customer-1.json")
            .with_replica(id("urn:replica:customer-1:host"))
            .with_replica(id("urn:replica:customer-1:s3")),
    );
    sub.add(
        &Resource::new(resource_two.clone(), "customer-2.json")
            .with_replica(id("urn:replica:customer-2:host")),
    );
    sub.add(&StorageProvider::new(
        fs_provider.clone(),
        ontology_datacatalog::StorageKind::Filesystem,
        "posix",
    ));
    let mut s3 = StorageProvider::new(
        s3_provider.clone(),
        ontology_datacatalog::StorageKind::ObjectStorage,
        "s3-compatible",
    );
    s3.root = Some("s3://acme-data".to_owned());
    s3.root_prefix = Some("customers".to_owned());
    sub.add(&s3);
    sub.add(&StorageLocation::new(
        fs_location.clone(),
        fs_provider.clone(),
        data.display().to_string(),
    ));
    sub.add(&StorageLocation::new(
        s3_location.clone(),
        s3_provider.clone(),
        "s3://acme-data".to_owned(),
    ));

    let mut first = Replica::new(
        id("urn:replica:customer-1:host"),
        resource_one.clone(),
        fs_location.clone(),
        "customer-1.json",
    );
    first.content_hash = Some("sha256:one".to_owned());
    sub.add(&first);
    sub.add(&Replica::new(
        id("urn:replica:customer-1:s3"),
        resource_one.clone(),
        s3_location.clone(),
        "customers/customer-1.json",
    ));
    sub.add(&Replica::new(
        id("urn:replica:customer-2:host"),
        resource_two.clone(),
        fs_location,
        "customer-2.json",
    ));
    sub.write(dir.join("acme.ttl")).unwrap();

    let mut root = CatalogDocument::new(
        Catalog::new(root_id.clone(), CatalogKind::Root, "Root").with_location("root.ttl"),
    );
    root.add_reference(CatalogReference::file(
        id("urn:catalog-reference:acme"),
        sub_id.clone(),
        "acme.ttl",
    ));
    root.write(dir.join("root.ttl")).unwrap();

    (root_id, sub_id, resource_one)
}

#[test]
fn loads_local_subcatalogs_and_resolves_storage() {
    let directory = tempfile::tempdir().unwrap();
    let (_root, sub, resource_one) = write_catalog_fixture(directory.path());

    let repository = LocalCatalogRepository::new(directory.path()).unwrap();
    let (mut manager, report) = repository.load(directory.path().join("root.ttl")).unwrap();
    // This test exercises storage, not authorization.
    manager.set_policy_evaluation(false);

    assert_eq!(report.files.len(), 2);
    assert_eq!(manager.catalogs().unwrap().len(), 2);
    assert!(report.unresolved.is_empty(), "{:?}", report.unresolved);
    assert_eq!(manager.datasets().unwrap().len(), 1);
    assert_eq!(
        manager
            .collection_members(&id("urn:collection:customers"))
            .unwrap(),
        vec![id("urn:resource:customer-1"), id("urn:resource:customer-2")]
    );

    manager.register_adapter(Arc::new(
        FilesystemAdapter::new(id("urn:storage:host-a"), directory.path().join("data")).unwrap(),
    ));
    manager.register_adapter(Arc::new(
        ObjectStoreAdapter::new(
            id("urn:storage:s3"),
            "acme-data",
            None,
            Some("customers".to_owned()),
        )
        .unwrap(),
    ));

    let resolved = manager.resolve_resource(&resource_one).unwrap();
    assert_eq!(resolved.resource.id, id("urn:resource:customer-1"));
    assert_eq!(resolved.replicas.len(), 2);
    let host = resolved
        .replicas
        .iter()
        .find(|replica| replica.replica.id == id("urn:replica:customer-1:host"))
        .unwrap();
    assert!(host.reachable);
    assert_eq!(host.object.as_ref().unwrap().size, Some(8));
    assert_eq!(host.object.as_ref().unwrap().locator, "customer-1.json");

    let s3 = resolved
        .replicas
        .iter()
        .find(|replica| replica.replica.id == id("urn:replica:customer-1:s3"))
        .unwrap();
    assert!(s3.reference_only);
    assert_eq!(
        s3.resolved.as_ref().unwrap().uri,
        "s3://acme-data/customers/customer-1.json"
    );

    let sub_catalog: Catalog = manager.entity(&sub).unwrap();
    assert_eq!(sub_catalog.kind, CatalogKind::Organization);
}

#[derive(Default)]
struct FakeSql {
    calls: Mutex<Vec<(String, String, Vec<String>)>>,
}

#[async_trait]
impl SqlExecutor for FakeSql {
    async fn query(
        &self,
        connection: &str,
        sql: &str,
        params: &[String],
    ) -> ontology_datacatalog::Result<Vec<ExternalRecord>> {
        self.calls
            .lock()
            .unwrap()
            .push((connection.to_owned(), sql.to_owned(), params.to_vec()));
        let key = params.first().cloned().unwrap_or_default();
        let mut values = BTreeMap::new();
        values.insert("name".to_owned(), key.to_uppercase());
        values.insert("email".to_owned(), format!("{key}@example.org"));
        Ok(vec![ExternalRecord { values }])
    }
}

#[tokio::test]
async fn maps_a_collection_and_looks_up_each_resource() {
    let store = Arc::new(OxigraphStore::in_memory().unwrap());
    let manager = Arc::new(CatalogManager::new(store).with_policy_evaluation(false));
    manager
        .insert(&Dataset::new(id("urn:dataset:customers"), "customers"))
        .unwrap();
    let mut collection = Collection::new(id("urn:collection:active"), "active customers");
    collection.members = vec![id("urn:resource:alice"), id("urn:resource:bob")];
    manager.insert(&collection).unwrap();
    manager
        .insert(&Resource::new(id("urn:resource:alice"), "alice.json"))
        .unwrap();
    manager
        .insert(&Resource::new(id("urn:resource:bob"), "bob.json"))
        .unwrap();

    let executor = Arc::new(FakeSql::default());
    let mut service = MappingService::new(manager.clone());
    service.register_provider(Arc::new(SqlLookupProvider::new(executor.clone())));

    let mut sql = SqlSource::table("sqlite", "catalog.sqlite", "customers", "id");
    sql.columns = vec!["name".to_owned(), "email".to_owned()];
    let mut mapping = ResourceMapping::new(
        id("urn:mapping:active-customers"),
        MappingTarget::Collection {
            collection: id("urn:collection:active"),
        },
        KeySelector::LocalName,
        ExternalSource::Sql(sql),
    );
    mapping.fields = vec![
        FieldMapping {
            column: "email".to_owned(),
            property: id("urn:onto:catalog:identity#email"),
        },
        FieldMapping {
            column: "name".to_owned(),
            property: id("urn:onto:catalog:data#displayName"),
        },
    ];
    service.register(&mapping).unwrap();

    let outcome = service.lookup(&mapping.id).await.unwrap();
    assert_eq!(outcome.targets.len(), 2);
    assert_eq!(outcome.targets[0].key, "alice");
    assert_eq!(outcome.targets[1].key, "bob");
    assert_eq!(
        outcome.targets[0]
            .records
            .first()
            .unwrap()
            .values
            .get("name"),
        Some(&"ALICE".to_owned())
    );
    assert_eq!(
        outcome.targets[0]
            .mapped
            .get(&id("urn:onto:catalog:data#displayName")),
        Some(&vec!["ALICE".to_owned()])
    );

    let single = service
        .lookup_resource(&id("urn:resource:alice"))
        .await
        .unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].targets.len(), 1);
    assert_eq!(single[0].targets[0].key, "alice");

    {
        let calls = executor.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0].1,
            "SELECT \"email\", \"name\" FROM \"customers\" WHERE \"id\" = ? LIMIT 100"
        );
        assert_eq!(calls[0].2, vec!["alice".to_owned()]);
    }

    // Mappings round-trip through RDF in the mapping graph.
    let decoded = service.mapping(&mapping.id).unwrap();
    assert_eq!(decoded.id, mapping.id);
    assert_eq!(decoded.target, mapping.target);
    assert_eq!(decoded.fields, mapping.fields);
    assert!(service.mappings().unwrap().len() == 1);
}

#[test]
fn loads_into_an_existing_store() {
    let directory = tempfile::tempdir().unwrap();
    write_catalog_fixture(directory.path());
    let store = Arc::new(OxigraphStore::in_memory().unwrap());
    let repository = LocalCatalogRepository::new(directory.path()).unwrap();
    let report = repository
        .load_into(store.as_ref(), directory.path().join("root.ttl"))
        .unwrap();
    assert_eq!(report.files.len(), 2);
    let manager = CatalogManager::new(store);
    assert_eq!(manager.resources().unwrap().len(), 2);
}

#[test]
fn remote_subcatalog_is_recorded_but_not_fetched() {
    let directory = tempfile::tempdir().unwrap();
    let mut root = CatalogDocument::new(Catalog::new(
        id("urn:catalog:root"),
        CatalogKind::Root,
        "Root",
    ));
    root.add_reference(CatalogReference::file(
        id("urn:catalog-reference:remote"),
        id("urn:catalog:remote"),
        "s3://acme-data/catalogs/remote.ttl",
    ));
    root.write(directory.path().join("root.ttl")).unwrap();

    let (_manager, report) = LocalCatalogRepository::new(directory.path())
        .unwrap()
        .load(directory.path().join("root.ttl"))
        .unwrap();
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.unresolved.len(), 1);
    assert_eq!(report.unresolved[0].target, id("urn:catalog:remote"));
    assert!(report.unresolved[0].reason.contains("s3"));
}

#[test]
fn subcatalog_outside_the_root_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(
        outside.path(),
        CatalogDocument::new(Catalog::new(
            id("urn:catalog:outside"),
            CatalogKind::Organization,
            "Outside",
        ))
        .to_turtle()
        .unwrap(),
    )
    .unwrap();

    let mut root = CatalogDocument::new(Catalog::new(
        id("urn:catalog:root"),
        CatalogKind::Root,
        "Root",
    ));
    root.add_reference(CatalogReference::file(
        id("urn:catalog-reference:outside"),
        id("urn:catalog:outside"),
        outside.path().display().to_string(),
    ));
    root.write(directory.path().join("root.ttl")).unwrap();

    assert!(LocalCatalogRepository::new(directory.path())
        .unwrap()
        .load(directory.path().join("root.ttl"))
        .is_err());
}

#[test]
fn catalog_document_round_trips_turtle() {
    let catalog = Catalog::new(id("urn:catalog:test"), CatalogKind::Root, "Test");
    let mut document = CatalogDocument::new(catalog);
    document.add(&Dataset::new(id("urn:dataset:test"), "data"));
    let turtle = document.to_turtle().unwrap();
    assert!(turtle.contains("urn:dataset:test"));
    assert!(turtle.contains("Test"));

    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("root.ttl"), turtle).unwrap();
    let (_manager, report) = LocalCatalogRepository::new(directory.path())
        .unwrap()
        .load(directory.path().join("root.ttl"))
        .unwrap();
    assert_eq!(report.root, id("urn:catalog:test"));
}
