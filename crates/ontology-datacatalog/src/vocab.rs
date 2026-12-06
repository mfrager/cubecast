//! RDF vocabulary for the data catalog.
//!
//! The vocabulary follows the modules described in
//! `design/data_catalog1.md`: core, catalog, identity, application,
//! infrastructure, data, storage, security, federation, provenance, and the
//! mapping extension used by external resource lookups.
//!
//! Every term is an IRI under `urn:onto:catalog:<module>#`. Catalog files may
//! use any prefix they like; the parser resolves them to these IRIs, so a file
//! that declares `sys:` as its own namespace is not interpreted as this
//! vocabulary unless it binds the exact IRIs.

use std::sync::LazyLock;

use ontology_core::id::Id;

/// Core entity vocabulary.
pub const NS_CORE: &str = "urn:onto:catalog:core#";
/// Catalog vocabulary.
pub const NS_CATALOG: &str = "urn:onto:catalog:catalog#";
/// Identity vocabulary.
pub const NS_IDENTITY: &str = "urn:onto:catalog:identity#";
/// Application vocabulary.
pub const NS_APPLICATION: &str = "urn:onto:catalog:application#";
/// Infrastructure vocabulary.
pub const NS_INFRASTRUCTURE: &str = "urn:onto:catalog:infrastructure#";
/// Data vocabulary.
pub const NS_DATA: &str = "urn:onto:catalog:data#";
/// Storage vocabulary.
pub const NS_STORAGE: &str = "urn:onto:catalog:storage#";
/// Security vocabulary.
pub const NS_SECURITY: &str = "urn:onto:catalog:security#";
/// Federation vocabulary.
pub const NS_FEDERATION: &str = "urn:onto:catalog:federation#";
/// Provenance vocabulary.
pub const NS_PROVENANCE: &str = "urn:onto:catalog:provenance#";
/// Mapping extension vocabulary.
pub const NS_MAPPING: &str = "urn:onto:catalog:mapping#";

/// `rdf:type`.
pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
/// `rdfs:label`.
pub const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
/// `dcterms:title`.
pub const DCT_TITLE: &str = "http://purl.org/dc/terms/title";
/// `dcterms:description`.
pub const DCT_DESCRIPTION: &str = "http://purl.org/dc/terms/description";
/// `dcterms:created`.
pub const DCT_CREATED: &str = "http://purl.org/dc/terms/created";
/// `dcterms:modified`.
pub const DCT_MODIFIED: &str = "http://purl.org/dc/terms/modified";
/// `prov:wasDerivedFrom`.
pub const PROV_DERIVED_FROM: &str = "http://www.w3.org/ns/prov#wasDerivedFrom";

/// Returns an IRI in `namespace`.
///
/// # Panics
///
/// Panics only when a hard-coded vocabulary namespace or local name is not a
/// valid IRI, which is a programming error.
#[must_use]
pub fn iri(namespace: &str, local: &str) -> Id {
    Id::new(format!("{namespace}{local}")).expect("vocabulary IRI must be valid")
}

macro_rules! vocabulary {
    ($($(#[$doc:meta])* $name:ident => $namespace:expr, $local:expr;)*) => {
        $(
            $(#[$doc])*
            pub static $name: LazyLock<Id> =
                LazyLock::new(|| iri($namespace, $local));
        )*
    };
}

vocabulary! {
    /// `co:Entity`.
    ENTITY => NS_CORE, "Entity";

    /// `ca:Catalog`.
    CATALOG => NS_CATALOG, "Catalog";
    /// `ca:CatalogRevision`.
    CATALOG_REVISION => NS_CATALOG, "CatalogRevision";
    /// `ca:CatalogReference`.
    CATALOG_REFERENCE => NS_CATALOG, "CatalogReference";
    /// `ca:hasCatalog`.
    HAS_CATALOG => NS_CATALOG, "hasCatalog";
    /// `ca:describes`.
    DESCRIBES => NS_CATALOG, "describes";
    /// `ca:catalogKind`.
    CATALOG_KIND => NS_CATALOG, "catalogKind";
    /// `ca:catalogVersion`.
    CATALOG_VERSION => NS_CATALOG, "catalogVersion";
    /// `ca:revision`.
    REVISION => NS_CATALOG, "revision";
    /// `ca:graph`.
    GRAPH => NS_CATALOG, "graph";
    /// `ca:location`.
    LOCATION => NS_CATALOG, "location";
    /// `ca:mediaType`.
    MEDIA_TYPE => NS_CATALOG, "mediaType";
    /// `ca:integrityHash`.
    INTEGRITY_HASH => NS_CATALOG, "integrityHash";
    /// `ca:signature`.
    SIGNATURE => NS_CATALOG, "signature";
    /// `ca:accessPolicy`.
    ACCESS_POLICY => NS_CATALOG, "accessPolicy";
    /// `ca:trustAnchor`.
    TRUST_ANCHOR => NS_CATALOG, "trustAnchor";
    /// `ca:owner`.
    OWNER => NS_CATALOG, "owner";
    /// `ca:administrator`.
    ADMINISTRATOR => NS_CATALOG, "administrator";
    /// `ca:parentCatalog`.
    PARENT_CATALOG => NS_CATALOG, "parentCatalog";
    /// `ca:hasRevision`.
    HAS_REVISION => NS_CATALOG, "hasRevision";
    /// `ca:parentRevision`.
    PARENT_REVISION => NS_CATALOG, "parentRevision";
    /// `ca:generatedAt`.
    GENERATED_AT => NS_CATALOG, "generatedAt";
    /// `ca:trustLevel`.
    TRUST_LEVEL => NS_CATALOG, "trustLevel";
    /// `ca:targetCatalog`.
    TARGET_CATALOG => NS_CATALOG, "targetCatalog";
    /// `ca:application`.
    APPLICATION_LINK => NS_CATALOG, "application";
    /// `ca:configuration`.
    CONFIGURATION => NS_CATALOG, "configuration";
    /// `ca:credential`.
    CREDENTIAL_LINK => NS_CATALOG, "credential";
    /// `ca:referencesCatalog`.
    REFERENCES_CATALOG => NS_CATALOG, "referencesCatalog";

    /// `id:User`.
    USER => NS_IDENTITY, "User";
    /// `id:Group`.
    GROUP => NS_IDENTITY, "Group";
    /// `id:Organization`.
    ORGANIZATION => NS_IDENTITY, "Organization";
    /// `id:ServiceAccount`.
    SERVICE_ACCOUNT => NS_IDENTITY, "ServiceAccount";
    /// `id:memberOf`.
    MEMBER_OF => NS_IDENTITY, "memberOf";
    /// `id:hasMember`.
    HAS_MEMBER => NS_IDENTITY, "hasMember";
    /// `id:belongsTo`.
    BELONGS_TO => NS_IDENTITY, "belongsTo";
    /// `id:ownsApplication`.
    OWNS_APPLICATION => NS_IDENTITY, "ownsApplication";
    /// `id:ownsDataset`.
    OWNS_DATASET => NS_IDENTITY, "ownsDataset";
    /// `id:username`.
    USERNAME => NS_IDENTITY, "username";
    /// `id:displayName`.
    DISPLAY_NAME => NS_IDENTITY, "displayName";
    /// `id:email`.
    EMAIL => NS_IDENTITY, "email";

    /// `ap:Application`.
    APPLICATION => NS_APPLICATION, "Application";
    /// `ap:ApplicationInstance`.
    APPLICATION_INSTANCE => NS_APPLICATION, "ApplicationInstance";
    /// `ap:ApplicationBinding`.
    APPLICATION_BINDING => NS_APPLICATION, "ApplicationBinding";
    /// `ap:usesDataset`.
    USES_DATASET => NS_APPLICATION, "usesDataset";
    /// `ap:hasInstance`.
    HAS_INSTANCE => NS_APPLICATION, "hasInstance";
    /// `ap:hasBinding`.
    HAS_BINDING => NS_APPLICATION, "hasBinding";
    /// `ap:environment`.
    ENVIRONMENT => NS_APPLICATION, "environment";
    /// `ap:bindsResource`.
    BINDS_RESOURCE => NS_APPLICATION, "bindsResource";

    /// `in:Network`.
    NETWORK => NS_INFRASTRUCTURE, "Network";
    /// `in:Host`.
    HOST => NS_INFRASTRUCTURE, "Host";
    /// `in:Volume`.
    VOLUME => NS_INFRASTRUCTURE, "Volume";
    /// `in:connectedTo`.
    CONNECTED_TO => NS_INFRASTRUCTURE, "connectedTo";
    /// `in:federatesWith`.
    FEDERATES_WITH => NS_INFRASTRUCTURE, "federatesWith";
    /// `in:hostedOn`.
    HOSTED_ON => NS_INFRASTRUCTURE, "hostedOn";
    /// `in:mountPoint`.
    MOUNT_POINT => NS_INFRASTRUCTURE, "mountPoint";
    /// `in:capacityBytes`.
    CAPACITY_BYTES => NS_INFRASTRUCTURE, "capacityBytes";
    /// `in:hasHost`.
    HAS_HOST => NS_INFRASTRUCTURE, "hasHost";
    /// `in:hasVolume`.
    HAS_VOLUME => NS_INFRASTRUCTURE, "hasVolume";
    /// `in:address`.
    ADDRESS => NS_INFRASTRUCTURE, "address";

    /// `da:Namespace`.
    NAMESPACE => NS_DATA, "Namespace";
    /// `da:Dataset`.
    DATASET => NS_DATA, "Dataset";
    /// `da:Resource`.
    RESOURCE => NS_DATA, "Resource";
    /// `da:Collection`.
    COLLECTION => NS_DATA, "Collection";
    /// `da:belongsTo`.
    BELONGS_TO_DATASET => NS_DATA, "belongsTo";
    /// `da:hasResource`.
    HAS_RESOURCE => NS_DATA, "hasResource";
    /// `da:hasMember`.
    HAS_MEMBER_RESOURCE => NS_DATA, "hasMember";
    /// `da:resourceName`.
    RESOURCE_NAME => NS_DATA, "resourceName";
    /// `da:mediaType`.
    RESOURCE_MEDIA_TYPE => NS_DATA, "mediaType";
    /// `da:contentHash`.
    CONTENT_HASH => NS_DATA, "contentHash";
    /// `da:contentSize`.
    CONTENT_SIZE => NS_DATA, "contentSize";
    /// `da:hasReplica`.
    HAS_REPLICA => NS_DATA, "hasReplica";
    /// `st:replicaOf`.
    REPLICA_OF => NS_STORAGE, "replicaOf";
    /// `da:hasSchema`.
    HAS_SCHEMA => NS_DATA, "hasSchema";
    /// `da:hasPolicy`.
    HAS_POLICY => NS_DATA, "hasPolicy";
    /// `da:datasetVersion`.
    DATASET_VERSION => NS_DATA, "datasetVersion";
    /// `da:hasCollection`.
    HAS_COLLECTION => NS_DATA, "hasCollection";

    /// `st:StorageProvider`.
    STORAGE_PROVIDER => NS_STORAGE, "StorageProvider";
    /// `st:StorageLocation`.
    STORAGE_LOCATION => NS_STORAGE, "StorageLocation";
    /// `st:Replica`.
    REPLICA => NS_STORAGE, "Replica";
    /// `st:StorageManifest`.
    STORAGE_MANIFEST => NS_STORAGE, "StorageManifest";
    /// `st:storedIn`.
    STORED_IN => NS_STORAGE, "storedIn";
    /// `st:storedOn`.
    STORED_ON => NS_STORAGE, "storedOn";
    /// `st:locator`.
    LOCATOR => NS_STORAGE, "locator";
    /// `st:replicaState`.
    REPLICA_STATE => NS_STORAGE, "replicaState";
    /// `st:replicaRole`.
    REPLICA_ROLE => NS_STORAGE, "replicaRole";
    /// `st:usesProvider`.
    USES_PROVIDER => NS_STORAGE, "usesProvider";
    /// `st:providerType`.
    PROVIDER_TYPE => NS_STORAGE, "providerType";
    /// `st:storageKind`.
    STORAGE_KIND => NS_STORAGE, "storageKind";
    /// `st:endpoint`.
    ENDPOINT => NS_STORAGE, "endpoint";
    /// `st:region`.
    REGION => NS_STORAGE, "region";
    /// `st:bucket`.
    BUCKET => NS_STORAGE, "bucket";
    /// `st:rootPrefix`.
    ROOT_PREFIX => NS_STORAGE, "rootPrefix";
    /// `st:supportsRangeRead`.
    SUPPORTS_RANGE_READ => NS_STORAGE, "supportsRangeRead";
    /// `st:supportsConditionalWrite`.
    SUPPORTS_CONDITIONAL_WRITE => NS_STORAGE, "supportsConditionalWrite";
    /// `st:consistencyModel`.
    CONSISTENCY_MODEL => NS_STORAGE, "consistencyModel";
    /// `st:manifestEntry`.
    MANIFEST_ENTRY => NS_STORAGE, "manifestEntry";
    /// `st:verifiedAt`.
    VERIFIED_AT => NS_STORAGE, "verifiedAt";
    /// `st:credential`.
    STORAGE_CREDENTIAL => NS_STORAGE, "credential";
    /// `st:referenceOnly`.
    REFERENCE_ONLY => NS_STORAGE, "referenceOnly";
    /// `st:rootLocator`.
    ROOT_LOCATOR => NS_STORAGE, "rootLocator";

    /// `se:AccessPolicy`.
    ACCESS_POLICY_CLASS => NS_SECURITY, "AccessPolicy";
    /// `se:Permission`.
    PERMISSION => NS_SECURITY, "Permission";
    /// `se:Capability`.
    CAPABILITY => NS_SECURITY, "Capability";
    /// `se:Credential`.
    CREDENTIAL => NS_SECURITY, "Credential";
    /// `se:appliesTo`.
    APPLIES_TO => NS_SECURITY, "appliesTo";
    /// `se:grants`.
    GRANTS => NS_SECURITY, "grants";
    /// `se:grantee`.
    GRANTEE => NS_SECURITY, "grantee";
    /// `se:action`.
    ACTION => NS_SECURITY, "action";
    /// `se:effect`.
    EFFECT => NS_SECURITY, "effect";
    /// `se:condition`.
    CONDITION => NS_SECURITY, "condition";
    /// `se:expires`.
    EXPIRES => NS_SECURITY, "expires";
    /// `se:credentialScheme`.
    CREDENTIAL_SCHEME => NS_SECURITY, "credentialScheme";
    /// `se:credentialLocator`.
    CREDENTIAL_LOCATOR => NS_SECURITY, "credentialLocator";
    /// `se:issuer`.
    ISSUER => NS_SECURITY, "issuer";

    /// `pr:Version`.
    VERSION => NS_PROVENANCE, "Version";
    /// `pr:ChangeSet`.
    CHANGESET => NS_PROVENANCE, "ChangeSet";
    /// `pr:Snapshot`.
    SNAPSHOT => NS_PROVENANCE, "Snapshot";
    /// `pr:supersedes`.
    SUPERSEDES => NS_PROVENANCE, "supersedes";
    /// `pr:newRevision`.
    NEW_REVISION => NS_PROVENANCE, "newRevision";
    /// `pr:additions`.
    ADDITIONS => NS_PROVENANCE, "additions";
    /// `pr:deletions`.
    DELETIONS => NS_PROVENANCE, "deletions";
    /// `pr:author`.
    AUTHOR => NS_PROVENANCE, "author";
    /// `pr:snapshotLocation`.
    SNAPSHOT_LOCATION => NS_PROVENANCE, "snapshotLocation";
    /// `pr:trustFrom`.
    TRUST_FROM => NS_PROVENANCE, "trustFrom";
    /// `pr:trustTo`.
    TRUST_TO => NS_PROVENANCE, "trustTo";

    /// `fe:Federation`.
    FEDERATION => NS_FEDERATION, "Federation";
    /// `fe:TrustRelationship`.
    TRUST_RELATIONSHIP => NS_FEDERATION, "TrustRelationship";
    /// `fe:RemoteEndpoint`.
    REMOTE_ENDPOINT => NS_FEDERATION, "RemoteEndpoint";
    /// `fe:networkA`.
    NETWORK_A => NS_FEDERATION, "networkA";
    /// `fe:networkB`.
    NETWORK_B => NS_FEDERATION, "networkB";
    /// `fe:trustMode`.
    TRUST_MODE => NS_FEDERATION, "trustMode";
    /// `fe:allowsCatalogDiscovery`.
    ALLOWS_CATALOG_DISCOVERY => NS_FEDERATION, "allowsCatalogDiscovery";
    /// `fe:remoteEndpoint`.
    REMOTE_ENDPOINT_LINK => NS_FEDERATION, "remoteEndpoint";
    /// `fe:publicKeyRef`.
    PUBLIC_KEY_REF => NS_FEDERATION, "publicKeyRef";
    /// `fe:protocol`.
    PROTOCOL => NS_FEDERATION, "protocol";
    /// `fe:endpointUrl`.
    ENDPOINT_URL => NS_FEDERATION, "endpointUrl";

    /// `da:DataSchema`.
    DATA_SCHEMA => NS_DATA, "DataSchema";
    /// `da:Shape`.
    SHAPE => NS_DATA, "Shape";
    /// `da:Vocabulary`.
    VOCABULARY => NS_DATA, "Vocabulary";
    /// `da:schemaKind`.
    SCHEMA_KIND => NS_DATA, "schemaKind";
    /// `da:definitionLocation`.
    DEFINITION_LOCATION => NS_DATA, "definitionLocation";
    /// `da:targetClass`.
    TARGET_CLASS => NS_DATA, "targetClass";
    /// `da:namespaceUri`.
    NAMESPACE_URI => NS_DATA, "namespaceUri";
    /// `da:prefix`.
    PREFIX_NAME => NS_DATA, "prefix";
    /// `da:severity`.
    SEVERITY => NS_DATA, "severity";

    /// `map:ResourceMapping`.
    RESOURCE_MAPPING => NS_MAPPING, "ResourceMapping";
    /// `map:targetResource`.
    TARGET_RESOURCE => NS_MAPPING, "targetResource";
    /// `map:targetCollection`.
    TARGET_COLLECTION => NS_MAPPING, "targetCollection";
    /// `map:sourceKind`.
    SOURCE_KIND => NS_MAPPING, "sourceKind";
    /// `map:sourceConnection`.
    SOURCE_CONNECTION => NS_MAPPING, "sourceConnection";
    /// `map:sourceRelation`.
    SOURCE_RELATION => NS_MAPPING, "sourceRelation";
    /// `map:sourceQuery`.
    SOURCE_QUERY => NS_MAPPING, "sourceQuery";
    /// `map:sourceBase`.
    SOURCE_BASE => NS_MAPPING, "sourceBase";
    /// `map:keyColumn`.
    KEY_COLUMN => NS_MAPPING, "keyColumn";
    /// `map:keySelector`.
    KEY_SELECTOR => NS_MAPPING, "keySelector";
    /// `map:keyProperty`.
    KEY_PROPERTY => NS_MAPPING, "keyProperty";
    /// `map:keyValue`.
    KEY_VALUE => NS_MAPPING, "keyValue";
    /// `map:pathTemplate`.
    PATH_TEMPLATE => NS_MAPPING, "pathTemplate";
    /// `map:fieldMapping`.
    FIELD_MAPPING => NS_MAPPING, "fieldMapping";
    /// `map:sourceDriver`.
    SOURCE_DRIVER => NS_MAPPING, "sourceDriver";
    /// `map:sourceSpec`.
    SOURCE_SPEC => NS_MAPPING, "sourceSpec";
    /// `map:lookupLimit`.
    LOOKUP_LIMIT => NS_MAPPING, "lookupLimit";
}

/// `rdf:type` as a validated identifier.
pub static RDF_TYPE_ID: LazyLock<Id> =
    LazyLock::new(|| Id::new(RDF_TYPE).expect("rdf:type must be a valid IRI"));
/// `dcterms:title` as a validated identifier.
pub static DCT_TITLE_ID: LazyLock<Id> =
    LazyLock::new(|| Id::new(DCT_TITLE).expect("dcterms:title must be a valid IRI"));
/// `dcterms:description` as a validated identifier.
pub static DCT_DESCRIPTION_ID: LazyLock<Id> =
    LazyLock::new(|| Id::new(DCT_DESCRIPTION).expect("dcterms:description must be a valid IRI"));
/// `dcterms:created` as a validated identifier.
pub static DCT_CREATED_ID: LazyLock<Id> =
    LazyLock::new(|| Id::new(DCT_CREATED).expect("dcterms:created must be a valid IRI"));
/// `dcterms:modified` as a validated identifier.
pub static DCT_MODIFIED_ID: LazyLock<Id> =
    LazyLock::new(|| Id::new(DCT_MODIFIED).expect("dcterms:modified must be a valid IRI"));

/// Returns the graph IRI used for a catalog.
#[must_use]
pub fn catalog_graph(catalog: &Id) -> Id {
    iri("urn:onto:catalog:graph:", catalog.as_str())
}

/// Graph holding entities added directly through a manager.
#[must_use]
pub fn default_data_graph() -> Id {
    iri("urn:onto:catalog:graph:", "data")
}

/// Graph holding external resource mappings.
#[must_use]
pub fn mapping_graph() -> Id {
    iri("urn:onto:catalog:graph:", "mappings")
}

/// Graph holding catalog load provenance.
#[must_use]
pub fn provenance_graph() -> Id {
    iri("urn:onto:catalog:graph:", "provenance")
}

/// The object storage provider IRI used to recognise `s3://` locators.
#[must_use]
pub fn object_storage_provider() -> Id {
    iri("urn:onto:catalog:storage:", "object-storage")
}

/// The filesystem provider IRI used to recognise host directories.
#[must_use]
pub fn filesystem_provider() -> Id {
    iri("urn:onto:catalog:storage:", "filesystem")
}

/// Returns `id` if it is a valid IRI, otherwise a validation error.
///
/// # Errors
///
/// Returns [`ontology_core::error::Error::Validation`] when the value is not an
/// absolute IRI.
pub fn validate_iri(kind: &'static str, value: &str) -> ontology_core::error::Result<Id> {
    Id::new(value).map_err(|error| {
        ontology_core::error::Error::validation(format!("{kind} is not a valid IRI: {error}"))
    })
}
