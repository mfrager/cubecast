use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use ontology_core::model::GraphName;
use ontology_core::rdf::RdfStore;
use ontology_datacatalog::{
    AccessEffect, AccessPolicy, AccessRequest, CatalogManager, Dataset, Entity, Error,
    ExternalRecord, ExternalSource, Group, Id, KeySelector, MappingService, MappingTarget,
    Permission, Resource, ResourceMapping, Result, SqlExecutor, SqlLookupProvider, SqlSource, User,
};
use ontology_rdf::OxigraphStore;

fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}

struct FakeSql;

#[async_trait]
impl SqlExecutor for FakeSql {
    async fn query(
        &self,
        _connection: &str,
        _sql: &str,
        _params: &[String],
    ) -> Result<Vec<ExternalRecord>> {
        Ok(vec![ExternalRecord {
            values: BTreeMap::from([("name".to_owned(), "Alice".to_owned())]),
        }])
    }
}

fn prepare(store: &OxigraphStore) -> (Id, Id) {
    let dataset_id = id("urn:dataset:customers");
    let resource_id = id("urn:resource:customer-1");
    let graph = GraphName::Iri(ontology_datacatalog::vocab::default_data_graph());
    let dataset = Dataset::new(dataset_id.clone(), "customers").with_resource(resource_id.clone());
    let mut resource = Resource::new(resource_id.clone(), "customer-1.json");
    resource.dataset = Some(dataset_id.clone());
    let mut user = User::new(id("urn:user:alice"), "alice");
    user.member_of = vec![id("urn:group:analysts")];
    let group = Group {
        id: id("urn:group:analysts"),
        name: "analysts".to_owned(),
        members: vec![id("urn:user:alice")],
        belongs_to: None,
    };
    let permission = Permission {
        id: id("urn:permission:read"),
        action: "read".to_owned(),
        resource: None,
    };
    let policy = AccessPolicy {
        id: id("urn:policy:analysts"),
        applies_to: vec![dataset_id.clone()],
        grants: vec![id("urn:permission:read")],
        grantee: id("urn:group:analysts"),
        effect: AccessEffect::Allow,
        conditions: BTreeMap::new(),
    };
    for quads in [
        dataset.to_quads(&graph).unwrap(),
        resource.to_quads(&graph).unwrap(),
        user.to_quads(&graph).unwrap(),
        group.to_quads(&graph).unwrap(),
        permission.to_quads(&graph).unwrap(),
        policy.to_quads(&graph).unwrap(),
    ] {
        store.insert(&quads).unwrap();
    }
    (dataset_id, resource_id)
}

#[test]
fn resource_resolution_is_denied_by_default_and_allowed_by_policy() {
    let store = Arc::new(OxigraphStore::in_memory().unwrap());
    let (_, resource) = prepare(store.as_ref());
    let mut manager = CatalogManager::new(store);
    assert!(manager.policy_evaluation_enabled());

    // No authenticated principal: deny even though the policy exists.
    assert!(matches!(
        manager.resolve_resource(&resource),
        Err(Error::AccessDenied { .. })
    ));

    manager.set_principal(Some(id("urn:user:alice")));
    assert!(manager.resolve_resource(&resource).is_ok());
    let decision = manager
        .authorize(&manager.access_request("read", resource.clone()))
        .unwrap();
    assert!(decision.allowed);
    assert_eq!(decision.matched_policies, vec![id("urn:policy:analysts")]);

    // A per-call identity does not inherit the manager principal's grants.
    let bob = AccessRequest::new(id("urn:user:bob"), "read", resource.clone());
    assert!(matches!(
        manager.resolve_resource_for(&bob),
        Err(Error::AccessDenied { .. })
    ));

    // Disabling evaluation makes resolution a trusted operation again.
    manager.set_policy_evaluation(false);
    assert!(!manager.policy_evaluation_enabled());
    assert!(manager
        .resolve_resource_for(&AccessRequest::anonymous("read", resource))
        .is_ok());
}

#[tokio::test]
async fn mapping_lookups_are_guarded_by_the_catalog_policy() {
    for (principal, allowed) in [(id("urn:user:alice"), true), (id("urn:user:bob"), false)] {
        let store = Arc::new(OxigraphStore::in_memory().unwrap());
        let (_, resource) = prepare(store.as_ref());
        let manager = Arc::new(CatalogManager::new(store).with_principal(principal));
        let mut service = MappingService::new(manager);
        service.register_provider(Arc::new(SqlLookupProvider::new(Arc::new(FakeSql))));

        let mapping = ResourceMapping::new(
            id("urn:mapping:customer"),
            MappingTarget::Resource {
                resource: resource.clone(),
            },
            KeySelector::LocalName,
            ExternalSource::Sql(SqlSource::table(
                "sqlite",
                "catalog.sqlite",
                "customers",
                "id",
            )),
        );
        service.register(&mapping).unwrap();

        let result = service.lookup(&mapping.id).await;
        if allowed {
            assert!(result.is_ok(), "{result:?}");
        } else {
            assert!(matches!(result, Err(Error::AccessDenied { .. })));
        }
    }
}
