//! Typed catalog entities.
//!
//! The types mirror the ontology table in `design/data_catalog1.md`. Every
//! type implements [`Entity`], so it can be written to any [`RdfStore`] or
//! serialized into a catalog file. Security types are evaluated by
//! [`crate::policy`]; federation and provenance types are representations.
//!
//! [`RdfStore`]: ontology_core::rdf::RdfStore

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use serde::{Deserialize, Serialize};

use crate::entity::{Entity, EntityNode, PropertyValue};
use crate::vocab;

/// A UTC timestamp.
pub type Timestamp = DateTime<Utc>;

/// The role a catalog plays in a federation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CatalogKind {
    /// The entry point of a deployment.
    Root,
    /// An organization's catalog.
    Organization,
    /// A network catalog.
    Network,
    /// An application catalog.
    Application,
    /// A dataset catalog.
    Dataset,
    /// A host catalog.
    Host,
    /// A storage catalog.
    Storage,
    /// A user catalog.
    User,
}

impl CatalogKind {
    /// Stable text form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Organization => "organization",
            Self::Network => "network",
            Self::Application => "application",
            Self::Dataset => "dataset",
            Self::Host => "host",
            Self::Storage => "storage",
            Self::User => "user",
        }
    }

    /// Parses a stable text form.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an unknown kind.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "root" => Ok(Self::Root),
            "organization" => Ok(Self::Organization),
            "network" => Ok(Self::Network),
            "application" => Ok(Self::Application),
            "dataset" => Ok(Self::Dataset),
            "host" => Ok(Self::Host),
            "storage" => Ok(Self::Storage),
            "user" => Ok(Self::User),
            other => Err(Error::validation(format!("unknown catalog kind {other:?}"))),
        }
    }
}

/// A catalog: an authority and discovery boundary.
///
/// A catalog is not a container. Its entities may live in any referenced graph
/// or catalog; `catalogs` and `describes` establish the relationships.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Catalog IRI.
    pub id: Id,
    /// Catalog kind.
    pub kind: CatalogKind,
    /// Human title.
    pub title: String,
    /// Optional description.
    pub description: Option<String>,
    /// Schema/catalog version string.
    pub version: String,
    /// Monotonic revision number.
    pub revision: u64,
    /// Owner principal.
    pub owner: Option<Id>,
    /// Administrator principal.
    pub administrator: Option<Id>,
    /// Importing or parent catalog.
    pub parent: Option<Id>,
    /// Entities this catalog describes.
    pub describes: Vec<Id>,
    /// Subordinate catalogs.
    pub catalogs: Vec<Id>,
    /// Trust anchors accepted by this catalog.
    pub trust_anchors: Vec<Id>,
    /// Logical graph for this catalog's triples.
    pub graph: Option<Id>,
    /// Physical location: a local path or an object URI.
    pub location: Option<String>,
    /// Integrity hash of the catalog document.
    pub integrity: Option<String>,
    /// Signature reference.
    pub signature: Option<String>,
    /// Access policy.
    pub access_policy: Option<Id>,
    /// Last update time.
    pub updated_at: Option<Timestamp>,
}

impl Catalog {
    /// Creates a catalog.
    #[must_use]
    pub fn new(id: Id, kind: CatalogKind, title: impl Into<String>) -> Self {
        Self {
            id,
            kind,
            title: title.into(),
            description: None,
            version: "1".to_owned(),
            revision: 0,
            owner: None,
            administrator: None,
            parent: None,
            describes: Vec::new(),
            catalogs: Vec::new(),
            trust_anchors: Vec::new(),
            graph: None,
            location: None,
            integrity: None,
            signature: None,
            access_policy: None,
            updated_at: None,
        }
    }

    /// Sets the catalog graph.
    #[must_use]
    pub fn with_graph(mut self, graph: Id) -> Self {
        self.graph = Some(graph);
        self
    }

    /// Sets the physical location.
    #[must_use]
    pub fn with_location(mut self, location: impl Into<String>) -> Self {
        self.location = Some(location.into());
        self
    }

    /// Adds a subordinate catalog.
    #[must_use]
    pub fn with_catalog(mut self, catalog: Id) -> Self {
        self.catalogs.push(catalog);
        self
    }

    /// Adds a described entity.
    #[must_use]
    pub fn describing(mut self, entity: Id) -> Self {
        self.describes.push(entity);
        self
    }
}

/// A reference from one catalog to another, with its physical location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogReference {
    /// Reference IRI.
    pub id: Id,
    /// Referenced catalog.
    pub catalog: Id,
    /// Local path, `file:` URI, `s3://` URI, or HTTPS URL.
    pub location: String,
    /// Serialization media type.
    pub media_type: Option<String>,
    /// Content hash.
    pub integrity: Option<String>,
    /// Signature reference.
    pub signature: Option<String>,
    /// Expected revision.
    pub revision: Option<u64>,
    /// Required trust level.
    pub trust_level: Option<String>,
}

impl CatalogReference {
    /// Creates a reference to a local catalog file.
    #[must_use]
    pub fn file(id: Id, catalog: Id, path: impl Into<String>) -> Self {
        Self {
            id,
            catalog,
            location: path.into(),
            media_type: Some("text/turtle".to_owned()),
            integrity: None,
            signature: None,
            revision: None,
            trust_level: None,
        }
    }
}

/// An immutable catalog revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRevision {
    /// Revision IRI.
    pub id: Id,
    /// Owning catalog.
    pub catalog: Id,
    /// Revision number.
    pub revision: u64,
    /// Parent revision.
    pub parent: Option<Id>,
    /// Content hash.
    pub content_hash: Option<String>,
    /// Signature reference.
    pub signature: Option<String>,
    /// Creation time.
    pub created_at: Option<Timestamp>,
    /// Author principal.
    pub author: Option<Id>,
    /// Change note.
    pub note: Option<String>,
}

/// A person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    /// User IRI.
    pub id: Id,
    /// Login name.
    pub username: String,
    /// Display name.
    pub display_name: Option<String>,
    /// Email address.
    pub email: Option<String>,
    /// Groups and organizations the user belongs to.
    pub member_of: Vec<Id>,
}

impl User {
    /// Creates a user.
    #[must_use]
    pub fn new(id: Id, username: impl Into<String>) -> Self {
        Self {
            id,
            username: username.into(),
            display_name: None,
            email: None,
            member_of: Vec::new(),
        }
    }
}

/// A group of principals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// Group IRI.
    pub id: Id,
    /// Group name.
    pub name: String,
    /// Direct members.
    pub members: Vec<Id>,
    /// Owning organization.
    pub belongs_to: Option<Id>,
}

/// An organization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Organization {
    /// Organization IRI.
    pub id: Id,
    /// Organization name.
    pub name: String,
    /// Members.
    pub members: Vec<Id>,
    /// Applications owned.
    pub applications: Vec<Id>,
    /// Datasets owned.
    pub datasets: Vec<Id>,
}

impl Organization {
    /// Creates an organization.
    #[must_use]
    pub fn new(id: Id, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            members: Vec::new(),
            applications: Vec::new(),
            datasets: Vec::new(),
        }
    }
}

/// A non-human principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceAccount {
    /// Account IRI.
    pub id: Id,
    /// Account name.
    pub name: String,
    /// Owning principal.
    pub owner: Option<Id>,
    /// Credential reference, never a secret.
    pub credential: Option<Id>,
}

/// An application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Application {
    /// Application IRI.
    pub id: Id,
    /// Application name.
    pub name: String,
    /// Owning organization.
    pub owner: Option<Id>,
    /// Datasets the application uses.
    pub datasets: Vec<Id>,
    /// Deployed instances.
    pub instances: Vec<Id>,
    /// Bindings to external systems.
    pub bindings: Vec<Id>,
    /// Declared schema.
    pub schema: Option<Id>,
}

impl Application {
    /// Creates an application.
    #[must_use]
    pub fn new(id: Id, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            owner: None,
            datasets: Vec::new(),
            instances: Vec::new(),
            bindings: Vec::new(),
            schema: None,
        }
    }
}

/// One deployment of an application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationInstance {
    /// Instance IRI.
    pub id: Id,
    /// Owning application.
    pub application: Id,
    /// Hosting machine.
    pub host: Option<Id>,
    /// Environment: production, staging, development.
    pub environment: Option<String>,
    /// Service endpoint.
    pub endpoint: Option<String>,
}

/// A binding between an application and a catalog resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationBinding {
    /// Binding IRI.
    pub id: Id,
    /// Application.
    pub application: Id,
    /// Bound resource or dataset.
    pub resource: Id,
    /// Configuration reference.
    pub configuration: Option<Id>,
    /// Credential reference.
    pub credential: Option<Id>,
}

/// A network of hosts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    /// Network IRI.
    pub id: Id,
    /// Network name.
    pub name: String,
    /// Network administrator.
    pub administrator: Option<Id>,
    /// Member hosts.
    pub hosts: Vec<Id>,
    /// Federated networks.
    pub federates_with: Vec<Id>,
    /// Remote endpoints.
    pub endpoints: Vec<Id>,
}

/// A machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    /// Host IRI.
    pub id: Id,
    /// Hostname.
    pub hostname: String,
    /// Network membership.
    pub network: Option<Id>,
    /// Address.
    pub address: Option<String>,
    /// Attached volumes.
    pub volumes: Vec<Id>,
    /// Administrator.
    pub administrator: Option<Id>,
}

/// A volume mounted on a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    /// Volume IRI.
    pub id: Id,
    /// Hosting machine.
    pub host: Option<Id>,
    /// Mount point.
    pub mount_point: Option<String>,
    /// Capacity in bytes.
    pub capacity_bytes: Option<u64>,
    /// Storage provider.
    pub provider: Option<Id>,
}

/// The technology behind a storage provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StorageKind {
    /// A local host directory.
    Filesystem,
    /// An S3-compatible object store.
    ObjectStorage,
    /// A network filesystem.
    NetworkFilesystem,
    /// Block storage.
    Block,
    /// A database.
    Database,
}

impl StorageKind {
    /// Stable text form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Filesystem => "filesystem",
            Self::ObjectStorage => "object-storage",
            Self::NetworkFilesystem => "network-filesystem",
            Self::Block => "block",
            Self::Database => "database",
        }
    }

    /// Parses a stable text form.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an unknown kind.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "filesystem" => Ok(Self::Filesystem),
            "object-storage" => Ok(Self::ObjectStorage),
            "network-filesystem" => Ok(Self::NetworkFilesystem),
            "block" => Ok(Self::Block),
            "database" => Ok(Self::Database),
            other => Err(Error::validation(format!("unknown storage kind {other:?}"))),
        }
    }
}

/// Capabilities advertised by a storage provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageCapabilities {
    /// Range reads.
    pub range_read: bool,
    /// Conditional writes.
    pub conditional_write: bool,
    /// Consistency model label.
    pub consistency: Option<String>,
    /// Whether the catalog only references the storage.
    pub reference_only: bool,
}

impl Default for StorageCapabilities {
    fn default() -> Self {
        Self {
            range_read: true,
            conditional_write: false,
            consistency: Some("strong".to_owned()),
            reference_only: false,
        }
    }
}

/// A storage provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageProvider {
    /// Provider IRI.
    pub id: Id,
    /// Storage technology.
    pub kind: StorageKind,
    /// Provider type label, e.g. `s3-compatible`.
    pub provider_type: String,
    /// Service endpoint.
    pub endpoint: Option<String>,
    /// Region.
    pub region: Option<String>,
    /// Root locator: a directory, bucket, or mount.
    pub root: Option<String>,
    /// Root prefix inside the root.
    pub root_prefix: Option<String>,
    /// Credential reference, never a secret.
    pub credential: Option<Id>,
    /// Advertised capabilities.
    pub capabilities: StorageCapabilities,
}

impl StorageProvider {
    /// Creates a provider.
    #[must_use]
    pub fn new(id: Id, kind: StorageKind, provider_type: impl Into<String>) -> Self {
        Self {
            id,
            kind,
            provider_type: provider_type.into(),
            endpoint: None,
            region: None,
            root: None,
            root_prefix: None,
            credential: None,
            capabilities: StorageCapabilities::default(),
        }
    }
}

/// A namespace for datasets and resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Namespace {
    /// Namespace entity IRI.
    pub id: Id,
    /// Short prefix.
    pub prefix: String,
    /// Namespace URI.
    pub uri: String,
    /// Owner.
    pub owner: Option<Id>,
}

impl Namespace {
    /// Creates a namespace.
    #[must_use]
    pub fn new(id: Id, prefix: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            id,
            prefix: prefix.into(),
            uri: uri.into(),
            owner: None,
        }
    }
}

/// A dataset: a logical collection of resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dataset {
    /// Dataset IRI.
    pub id: Id,
    /// Name.
    pub name: String,
    /// Description.
    pub description: Option<String>,
    /// Namespace.
    pub namespace: Option<Id>,
    /// Owner.
    pub owner: Option<Id>,
    /// Member resources.
    pub resources: Vec<Id>,
    /// Collections.
    pub collections: Vec<Id>,
    /// Declared schemas.
    pub schemas: Vec<Id>,
    /// Policies.
    pub policies: Vec<Id>,
    /// Dataset version.
    pub version: Option<String>,
    /// Catalog owning the entry.
    pub catalog: Option<Id>,
}

impl Dataset {
    /// Creates a dataset.
    #[must_use]
    pub fn new(id: Id, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            description: None,
            namespace: None,
            owner: None,
            resources: Vec::new(),
            collections: Vec::new(),
            schemas: Vec::new(),
            policies: Vec::new(),
            version: None,
            catalog: None,
        }
    }

    /// Adds a resource.
    #[must_use]
    pub fn with_resource(mut self, resource: Id) -> Self {
        self.resources.push(resource);
        self
    }
}

/// A logical data object:
///
/// A resource is independent of its replicas. Moving or copying the bytes does
/// not change the resource IRI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    /// Resource IRI.
    pub id: Id,
    /// Resource name.
    pub name: String,
    /// Owning dataset.
    pub dataset: Option<Id>,
    /// Media type.
    pub media_type: Option<String>,
    /// Content hash, e.g. `sha256:...`.
    pub content_hash: Option<String>,
    /// Content size in bytes.
    pub content_size: Option<u64>,
    /// Replicas.
    pub replicas: Vec<Id>,
    /// Schema.
    pub schema: Option<Id>,
    /// Version label.
    pub version: Option<String>,
    /// Catalog owning the entry.
    pub catalog: Option<Id>,
}

impl Resource {
    /// Creates a resource.
    #[must_use]
    pub fn new(id: Id, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            dataset: None,
            media_type: None,
            content_hash: None,
            content_size: None,
            replicas: Vec::new(),
            schema: None,
            version: None,
            catalog: None,
        }
    }

    /// Adds a replica.
    #[must_use]
    pub fn with_replica(mut self, replica: Id) -> Self {
        self.replicas.push(replica);
        self
    }
}

/// An explicitly enumerated collection of resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    /// Collection IRI.
    pub id: Id,
    /// Name.
    pub name: String,
    /// Description.
    pub description: Option<String>,
    /// Owning dataset.
    pub dataset: Option<Id>,
    /// Member resource IRIs.
    pub members: Vec<Id>,
}

impl Collection {
    /// Creates a collection.
    #[must_use]
    pub fn new(id: Id, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            description: None,
            dataset: None,
            members: Vec::new(),
        }
    }

    /// Adds a member.
    #[must_use]
    pub fn with_member(mut self, resource: Id) -> Self {
        self.members.push(resource);
        self
    }
}

/// A storage location managed by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageLocation {
    /// Location IRI.
    pub id: Id,
    /// Provider.
    pub provider: Id,
    /// Root path: a directory, bucket URI, or mount.
    pub locator: String,
    /// Display label.
    pub label: Option<String>,
}

impl StorageLocation {
    /// Creates a location.
    #[must_use]
    pub fn new(id: Id, provider: Id, locator: impl Into<String>) -> Self {
        Self {
            id,
            provider,
            locator: locator.into(),
            label: None,
        }
    }
}

/// Replica availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReplicaState {
    /// Readable.
    Available,
    /// Known but not reachable.
    Unavailable,
    /// Not verified recently.
    Stale,
    /// Hash mismatch.
    Corrupt,
}

impl ReplicaState {
    /// Stable text form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::Stale => "stale",
            Self::Corrupt => "corrupt",
        }
    }

    /// Parses a stable text form.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an unknown state.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "available" => Ok(Self::Available),
            "unavailable" => Ok(Self::Unavailable),
            "stale" => Ok(Self::Stale),
            "corrupt" => Ok(Self::Corrupt),
            other => Err(Error::validation(format!(
                "unknown replica state {other:?}"
            ))),
        }
    }
}

/// The role a replica plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReplicaRole {
    /// Primary copy.
    Primary,
    /// Secondary copy.
    Secondary,
    /// Backup copy.
    Backup,
    /// Cached copy.
    Cache,
}

impl ReplicaRole {
    /// Stable text form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::Backup => "backup",
            Self::Cache => "cache",
        }
    }

    /// Parses a stable text form.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an unknown role.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "primary" => Ok(Self::Primary),
            "secondary" => Ok(Self::Secondary),
            "backup" => Ok(Self::Backup),
            "cache" => Ok(Self::Cache),
            other => Err(Error::validation(format!("unknown replica role {other:?}"))),
        }
    }
}

/// One physical copy of a resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replica {
    /// Replica IRI.
    pub id: Id,
    /// Resource.
    pub resource: Id,
    /// Storage location.
    pub location: Id,
    /// Host, for host-local storage.
    pub host: Option<Id>,
    /// Key or path inside the location.
    pub locator: String,
    /// Availability.
    pub state: ReplicaState,
    /// Role.
    pub role: ReplicaRole,
    /// Content hash expected at this replica.
    pub content_hash: Option<String>,
    /// Size in bytes.
    pub size: Option<u64>,
    /// Last verification time.
    pub verified_at: Option<Timestamp>,
}

impl Replica {
    /// Creates a replica.
    #[must_use]
    pub fn new(id: Id, resource: Id, location: Id, locator: impl Into<String>) -> Self {
        Self {
            id,
            resource,
            location,
            host: None,
            locator: locator.into(),
            state: ReplicaState::Available,
            role: ReplicaRole::Primary,
            content_hash: None,
            size: None,
            verified_at: None,
        }
    }
}

/// A listing of replicas for a dataset at a point in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageManifest {
    /// Manifest IRI.
    pub id: Id,
    /// Dataset.
    pub dataset: Id,
    /// Generation time.
    pub generated_at: Option<Timestamp>,
    /// Listed replicas.
    pub entries: Vec<Id>,
    /// Manifest document location.
    pub location: Option<String>,
}

/// Whether a policy allows or denies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessEffect {
    /// Grant.
    Allow,
    /// Explicit denial.
    Deny,
}

impl AccessEffect {
    /// Stable text form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }

    /// Parses a stable text form.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an unknown effect.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            other => Err(Error::validation(format!(
                "unknown policy effect {other:?}"
            ))),
        }
    }
}

/// An access policy representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessPolicy {
    /// Policy IRI.
    pub id: Id,
    /// Protected entities.
    pub applies_to: Vec<Id>,
    /// Granted permissions.
    pub grants: Vec<Id>,
    /// Grantee principal.
    pub grantee: Id,
    /// Allow or deny.
    pub effect: AccessEffect,
    /// Additional conditions.
    pub conditions: BTreeMap<String, String>,
}

/// A policy; the design document calls this class `Policy`.
pub type Policy = AccessPolicy;

/// A named permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permission {
    /// Permission IRI.
    pub id: Id,
    /// Action, e.g. `read` or `write`.
    pub action: String,
    /// Constrained resource.
    pub resource: Option<Id>,
}

/// A signed delegation of permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    /// Capability IRI.
    pub id: Id,
    /// Issuer principal.
    pub issuer: Id,
    /// Subject principal.
    pub subject: Id,
    /// Allowed actions.
    pub actions: Vec<String>,
    /// Allowed resources.
    pub resources: Vec<Id>,
    /// Expiry.
    pub expires: Option<Timestamp>,
    /// Signature reference.
    pub signature: Option<String>,
}

/// A reference to a credential held outside the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    /// Credential IRI.
    pub id: Id,
    /// Scheme, e.g. `aws-role` or `vault`.
    pub scheme: String,
    /// Lookup location, never the secret itself.
    pub locator: String,
}

/// A version record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// Version IRI.
    pub id: Id,
    /// Versioned entity.
    pub entity: Id,
    /// Version label.
    pub label: String,
    /// Content hash.
    pub content_hash: Option<String>,
    /// Creation time.
    pub created_at: Option<Timestamp>,
    /// Superseded version.
    pub supersedes: Option<Id>,
}

/// A set of additions and deletions to one graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSet {
    /// Change-set IRI.
    pub id: Id,
    /// Graph.
    pub graph: Id,
    /// Parent graph revision.
    pub parent_revision: u64,
    /// New graph revision.
    pub new_revision: u64,
    /// Additions document.
    pub additions: Option<String>,
    /// Deletions document.
    pub deletions: Option<String>,
    /// Author principal.
    pub author: Option<Id>,
    /// Creation time.
    pub created_at: Option<Timestamp>,
}

/// A snapshot pointer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Snapshot IRI.
    pub id: Id,
    /// Catalog.
    pub catalog: Id,
    /// Captured revision.
    pub revision: u64,
    /// Creation time.
    pub created_at: Option<Timestamp>,
    /// Snapshot document.
    pub location: Option<String>,
}

/// A federation between two networks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Federation {
    /// Federation IRI.
    pub id: Id,
    /// First network.
    pub network_a: Id,
    /// Second network.
    pub network_b: Id,
    /// Trust mode.
    pub trust_mode: String,
    /// Whether catalog discovery is allowed.
    pub allows_catalog_discovery: bool,
}

/// A trust relationship between principals or networks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustRelationship {
    /// Relationship IRI.
    pub id: Id,
    /// Trusting party.
    pub from: Id,
    /// Trusted party.
    pub to: Id,
    /// Trust mode.
    pub mode: String,
    /// Public key reference.
    pub public_key: Option<String>,
    /// Expiry.
    pub expires: Option<Timestamp>,
}

/// A remote endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEndpoint {
    /// Endpoint IRI.
    pub id: Id,
    /// Network.
    pub network: Option<Id>,
    /// URL.
    pub url: String,
    /// Protocol label.
    pub protocol: Option<String>,
    /// Authentication reference.
    pub credential: Option<Id>,
}

/// A declared data schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSchema {
    /// Schema IRI.
    pub id: Id,
    /// Name.
    pub name: String,
    /// Kind: sql, json-schema, avro, parquet, shacl, ...
    pub kind: String,
    /// Version.
    pub version: Option<String>,
    /// Document location.
    pub location: Option<String>,
    /// Owner.
    pub owner: Option<Id>,
}

/// A SHACL shape reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    /// Shape IRI.
    pub id: Id,
    /// Targeted class.
    pub target_class: Option<Id>,
    /// Severity label.
    pub severity: String,
    /// Shape document.
    pub location: Option<String>,
}

/// A controlled vocabulary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vocabulary {
    /// Vocabulary entity IRI.
    pub id: Id,
    /// Namespace URI.
    pub namespace: String,
    /// Version.
    pub version: Option<String>,
    /// Document location.
    pub location: Option<String>,
}

fn node<E: Entity>(entity: &E) -> EntityNode {
    EntityNode::new(entity.id().clone(), entity.class())
}

fn add_opt_text(node: EntityNode, predicate: &Id, value: Option<&str>) -> EntityNode {
    match value {
        Some(value) => node.with_text(predicate, value),
        None => node,
    }
}

impl Entity for Catalog {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::CATALOG.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_text(&vocab::CATALOG_KIND, self.kind.as_str())
            .with_text(&vocab::DCT_TITLE_ID, &self.title)
            .with_text(&vocab::CATALOG_VERSION, &self.version)
            .with_integer(&vocab::REVISION, self.revision as i64)
            .with_iris(&vocab::DESCRIBES, self.describes.clone())
            .with_iris(&vocab::HAS_CATALOG, self.catalogs.clone())
            .with_iris(&vocab::TRUST_ANCHOR, self.trust_anchors.clone());
        node = add_opt_text(
            node,
            &vocab::DCT_DESCRIPTION_ID,
            self.description.as_deref(),
        );
        if let Some(owner) = &self.owner {
            node = node.with_iri(&vocab::OWNER, owner.clone());
        }
        if let Some(administrator) = &self.administrator {
            node = node.with_iri(&vocab::ADMINISTRATOR, administrator.clone());
        }
        if let Some(parent) = &self.parent {
            node = node.with_iri(&vocab::PARENT_CATALOG, parent.clone());
        }
        if let Some(graph) = &self.graph {
            node = node.with_iri(&vocab::GRAPH, graph.clone());
        }
        node = add_opt_text(node, &vocab::LOCATION, self.location.as_deref());
        node = add_opt_text(node, &vocab::INTEGRITY_HASH, self.integrity.as_deref());
        node = add_opt_text(node, &vocab::SIGNATURE, self.signature.as_deref());
        if let Some(policy) = &self.access_policy {
            node = node.with_iri(&vocab::ACCESS_POLICY, policy.clone());
        }
        if let Some(updated) = self.updated_at {
            node = node.with_datetime(&vocab::DCT_MODIFIED_ID, updated);
        }
        node
    }
}

impl Entity for CatalogReference {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::CATALOG_REFERENCE.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_iri(&vocab::TARGET_CATALOG, self.catalog.clone())
            .with_text(&vocab::LOCATION, &self.location);
        let node = add_opt_text(node, &vocab::MEDIA_TYPE, self.media_type.as_deref());
        let node = add_opt_text(node, &vocab::INTEGRITY_HASH, self.integrity.as_deref());
        let node = add_opt_text(node, &vocab::SIGNATURE, self.signature.as_deref());
        let node = add_opt_text(node, &vocab::TRUST_LEVEL, self.trust_level.as_deref());
        match self.revision {
            Some(revision) => node.with_integer(&vocab::REVISION, revision as i64),
            None => node,
        }
    }
}

impl Entity for CatalogRevision {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::CATALOG_REVISION.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_iri(&vocab::TARGET_CATALOG, self.catalog.clone())
            .with_integer(&vocab::REVISION, self.revision as i64);
        let node = match &self.parent {
            Some(parent) => node.with_iri(&vocab::PARENT_REVISION, parent.clone()),
            None => node,
        };
        let node = add_opt_text(node, &vocab::INTEGRITY_HASH, self.content_hash.as_deref());
        let node = add_opt_text(node, &vocab::SIGNATURE, self.signature.as_deref());
        let node = add_opt_text(node, &vocab::DCT_DESCRIPTION_ID, self.note.as_deref());
        let node = match &self.author {
            Some(author) => node.with_iri(&vocab::AUTHOR, author.clone()),
            None => node,
        };
        match self.created_at {
            Some(created_at) => node.with_datetime(&vocab::DCT_CREATED_ID, created_at),
            None => node,
        }
    }
}

impl Entity for User {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::USER.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_text(&vocab::USERNAME, &self.username)
            .with_iris(&vocab::MEMBER_OF, self.member_of.clone());
        let node = add_opt_text(node, &vocab::DISPLAY_NAME, self.display_name.as_deref());
        add_opt_text(node, &vocab::EMAIL, self.email.as_deref())
    }
}

impl Entity for Group {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::GROUP.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_iris(&vocab::HAS_MEMBER, self.members.clone());
        match &self.belongs_to {
            Some(organization) => node.with_iri(&vocab::BELONGS_TO, organization.clone()),
            None => node,
        }
    }
}

impl Entity for Organization {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::ORGANIZATION.clone()
    }

    fn to_node(&self) -> EntityNode {
        node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_iris(&vocab::HAS_MEMBER, self.members.clone())
            .with_iris(&vocab::OWNS_APPLICATION, self.applications.clone())
            .with_iris(&vocab::OWNS_DATASET, self.datasets.clone())
    }
}

impl Entity for ServiceAccount {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::SERVICE_ACCOUNT.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self).with_text(&vocab::DCT_TITLE_ID, &self.name);
        let node = match &self.owner {
            Some(owner) => node.with_iri(&vocab::OWNER, owner.clone()),
            None => node,
        };
        match &self.credential {
            Some(credential) => node.with_iri(&vocab::STORAGE_CREDENTIAL, credential.clone()),
            None => node,
        }
    }
}

impl Entity for Application {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::APPLICATION.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_iris(&vocab::USES_DATASET, self.datasets.clone())
            .with_iris(&vocab::HAS_INSTANCE, self.instances.clone())
            .with_iris(&vocab::HAS_BINDING, self.bindings.clone());
        let node = match &self.owner {
            Some(owner) => node.with_iri(&vocab::OWNER, owner.clone()),
            None => node,
        };
        match &self.schema {
            Some(schema) => node.with_iri(&vocab::HAS_SCHEMA, schema.clone()),
            None => node,
        }
    }
}

impl Entity for ApplicationInstance {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::APPLICATION_INSTANCE.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self).with_iri(&vocab::APPLICATION_LINK, self.application.clone());
        let node = match &self.host {
            Some(host) => node.with_iri(&vocab::HOSTED_ON, host.clone()),
            None => node,
        };
        let node = add_opt_text(node, &vocab::ENVIRONMENT, self.environment.as_deref());
        add_opt_text(node, &vocab::ENDPOINT, self.endpoint.as_deref())
    }
}

impl Entity for ApplicationBinding {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::APPLICATION_BINDING.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_iri(&vocab::APPLICATION_LINK, self.application.clone())
            .with_iri(&vocab::BINDS_RESOURCE, self.resource.clone());
        let node = match &self.configuration {
            Some(configuration) => node.with_iri(&vocab::CONFIGURATION, configuration.clone()),
            None => node,
        };
        match &self.credential {
            Some(credential) => node.with_iri(&vocab::CREDENTIAL_LINK, credential.clone()),
            None => node,
        }
    }
}

impl Entity for Network {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::NETWORK.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_iris(&vocab::HAS_HOST, self.hosts.clone())
            .with_iris(&vocab::FEDERATES_WITH, self.federates_with.clone())
            .with_iris(&vocab::REMOTE_ENDPOINT_LINK, self.endpoints.clone());
        match &self.administrator {
            Some(administrator) => node.with_iri(&vocab::ADMINISTRATOR, administrator.clone()),
            None => node,
        }
    }
}

impl Entity for Host {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::HOST.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.hostname)
            .with_iris(&vocab::HAS_VOLUME, self.volumes.clone());
        let node = match &self.network {
            Some(network) => node.with_iri(&vocab::CONNECTED_TO, network.clone()),
            None => node,
        };
        let node = add_opt_text(node, &vocab::ADDRESS, self.address.as_deref());
        match &self.administrator {
            Some(admin) => node.with_iri(&vocab::ADMINISTRATOR, admin.clone()),
            None => node,
        }
    }
}

impl Entity for Volume {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::VOLUME.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self);
        if let Some(host) = &self.host {
            node = node.with_iri(&vocab::HOSTED_ON, host.clone());
        }
        node = add_opt_text(node, &vocab::MOUNT_POINT, self.mount_point.as_deref());
        if let Some(capacity) = self.capacity_bytes {
            node = node.with_integer(&vocab::CAPACITY_BYTES, capacity as i64);
        }
        if let Some(provider) = &self.provider {
            node = node.with_iri(&vocab::USES_PROVIDER, provider.clone());
        }
        node
    }
}

impl Entity for StorageProvider {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::STORAGE_PROVIDER.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_text(&vocab::STORAGE_KIND, self.kind.as_str())
            .with_text(&vocab::PROVIDER_TYPE, &self.provider_type)
            .with_boolean(&vocab::SUPPORTS_RANGE_READ, self.capabilities.range_read)
            .with_boolean(
                &vocab::SUPPORTS_CONDITIONAL_WRITE,
                self.capabilities.conditional_write,
            )
            .with_boolean(&vocab::REFERENCE_ONLY, self.capabilities.reference_only);
        node = add_opt_text(node, &vocab::ENDPOINT, self.endpoint.as_deref());
        node = add_opt_text(node, &vocab::REGION, self.region.as_deref());
        node = add_opt_text(node, &vocab::ROOT_LOCATOR, self.root.as_deref());
        node = add_opt_text(node, &vocab::ROOT_PREFIX, self.root_prefix.as_deref());
        node = add_opt_text(
            node,
            &vocab::CONSISTENCY_MODEL,
            self.capabilities.consistency.as_deref(),
        );
        match &self.credential {
            Some(credential) => node.with_iri(&vocab::STORAGE_CREDENTIAL, credential.clone()),
            None => node,
        }
    }
}

impl Entity for Namespace {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::NAMESPACE.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_text(&vocab::PREFIX_NAME, &self.prefix)
            .with_text(&vocab::NAMESPACE_URI, &self.uri);
        match &self.owner {
            Some(owner) => node.with_iri(&vocab::OWNER, owner.clone()),
            None => node,
        }
    }
}

impl Entity for Dataset {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::DATASET.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_iris(&vocab::HAS_RESOURCE, self.resources.clone())
            .with_iris(&vocab::HAS_COLLECTION, self.collections.clone())
            .with_iris(&vocab::HAS_SCHEMA, self.schemas.clone())
            .with_iris(&vocab::HAS_POLICY, self.policies.clone());
        node = add_opt_text(
            node,
            &vocab::DCT_DESCRIPTION_ID,
            self.description.as_deref(),
        );
        if let Some(namespace) = &self.namespace {
            node = node.with_iri(&vocab::BELONGS_TO, namespace.clone());
        }
        if let Some(owner) = &self.owner {
            node = node.with_iri(&vocab::OWNER, owner.clone());
        }
        if let Some(version) = &self.version {
            node = node.with_text(&vocab::DATASET_VERSION, version);
        }
        if let Some(catalog) = &self.catalog {
            node = node.with_iri(&vocab::TARGET_CATALOG, catalog.clone());
        }
        node
    }
}

impl Entity for Resource {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::RESOURCE.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_text(&vocab::RESOURCE_NAME, &self.name)
            .with_iris(&vocab::HAS_REPLICA, self.replicas.clone());
        if let Some(dataset) = &self.dataset {
            node = node.with_iri(&vocab::BELONGS_TO_DATASET, dataset.clone());
        }
        node = add_opt_text(
            node,
            &vocab::RESOURCE_MEDIA_TYPE,
            self.media_type.as_deref(),
        );
        node = add_opt_text(node, &vocab::CONTENT_HASH, self.content_hash.as_deref());
        if let Some(size) = self.content_size {
            node = node.with_integer(&vocab::CONTENT_SIZE, size as i64);
        }
        if let Some(schema) = &self.schema {
            node = node.with_iri(&vocab::HAS_SCHEMA, schema.clone());
        }
        node = add_opt_text(node, &vocab::DATASET_VERSION, self.version.as_deref());
        if let Some(catalog) = &self.catalog {
            node = node.with_iri(&vocab::TARGET_CATALOG, catalog.clone());
        }
        node
    }
}

impl Entity for Collection {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::COLLECTION.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_iris(&vocab::HAS_MEMBER_RESOURCE, self.members.clone());
        node = add_opt_text(
            node,
            &vocab::DCT_DESCRIPTION_ID,
            self.description.as_deref(),
        );
        if let Some(dataset) = &self.dataset {
            node = node.with_iri(&vocab::BELONGS_TO_DATASET, dataset.clone());
        }
        node
    }
}

impl Entity for StorageLocation {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::STORAGE_LOCATION.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self)
            .with_iri(&vocab::USES_PROVIDER, self.provider.clone())
            .with_text(&vocab::LOCATOR, &self.locator);
        match &self.label {
            Some(label) => node.with_text(&vocab::DCT_TITLE_ID, label),
            None => node,
        }
    }
}

impl Entity for Replica {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::REPLICA.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::REPLICA_OF, self.resource.clone())
            .with_iri(&vocab::STORED_IN, self.location.clone())
            .with_text(&vocab::LOCATOR, &self.locator)
            .with_text(&vocab::REPLICA_STATE, self.state.as_str())
            .with_text(&vocab::REPLICA_ROLE, self.role.as_str());
        if let Some(host) = &self.host {
            node = node.with_iri(&vocab::STORED_ON, host.clone());
        }
        node = add_opt_text(node, &vocab::CONTENT_HASH, self.content_hash.as_deref());
        if let Some(size) = self.size {
            node = node.with_integer(&vocab::CONTENT_SIZE, size as i64);
        }
        if let Some(verified) = self.verified_at {
            node = node.with_datetime(&vocab::VERIFIED_AT, verified);
        }
        node
    }
}

impl Entity for StorageManifest {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::STORAGE_MANIFEST.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::TARGET_RESOURCE, self.dataset.clone())
            .with_iris(&vocab::MANIFEST_ENTRY, self.entries.clone());
        if let Some(generated) = self.generated_at {
            node = node.with_datetime(&vocab::GENERATED_AT, generated);
        }
        node = add_opt_text(node, &vocab::LOCATION, self.location.as_deref());
        node
    }
}

impl Entity for AccessPolicy {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::ACCESS_POLICY_CLASS.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iris(&vocab::APPLIES_TO, self.applies_to.clone())
            .with_iris(&vocab::GRANTS, self.grants.clone())
            .with_iri(&vocab::GRANTEE, self.grantee.clone())
            .with_text(&vocab::EFFECT, self.effect.as_str());
        for (name, value) in &self.conditions {
            node = node.with_text(&vocab::CONDITION, format!("{name}={value}"));
        }
        node
    }
}

impl Entity for Permission {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::PERMISSION.clone()
    }

    fn to_node(&self) -> EntityNode {
        let node = node(self).with_text(&vocab::ACTION, &self.action);
        match &self.resource {
            Some(resource) => node.with_iri(&vocab::APPLIES_TO, resource.clone()),
            None => node,
        }
    }
}

impl Entity for Capability {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::CAPABILITY.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::ISSUER, self.issuer.clone())
            .with_iri(&vocab::GRANTEE, self.subject.clone())
            .with_iris(&vocab::APPLIES_TO, self.resources.clone());
        for action in &self.actions {
            node = node.with_text(&vocab::ACTION, action);
        }
        node = add_opt_text(node, &vocab::SIGNATURE, self.signature.as_deref());
        if let Some(expires) = self.expires {
            node = node.with_datetime(&vocab::EXPIRES, expires);
        }
        node
    }
}

impl Entity for Credential {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::CREDENTIAL.clone()
    }

    fn to_node(&self) -> EntityNode {
        node(self)
            .with_text(&vocab::CREDENTIAL_SCHEME, &self.scheme)
            .with_text(&vocab::CREDENTIAL_LOCATOR, &self.locator)
    }
}

impl Entity for Version {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::VERSION.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::TARGET_RESOURCE, self.entity.clone())
            .with_text(&vocab::DCT_TITLE_ID, &self.label);
        node = add_opt_text(node, &vocab::CONTENT_HASH, self.content_hash.as_deref());
        if let Some(created) = self.created_at {
            node = node.with_datetime(&vocab::DCT_CREATED_ID, created);
        }
        if let Some(supersedes) = &self.supersedes {
            node = node.with_iri(&vocab::SUPERSEDES, supersedes.clone());
        }
        node
    }
}

impl Entity for ChangeSet {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::CHANGESET.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::GRAPH, self.graph.clone())
            .with_integer(&vocab::PARENT_REVISION, self.parent_revision as i64)
            .with_integer(&vocab::NEW_REVISION, self.new_revision as i64);
        node = add_opt_text(node, &vocab::ADDITIONS, self.additions.as_deref());
        node = add_opt_text(node, &vocab::DELETIONS, self.deletions.as_deref());
        if let Some(author) = &self.author {
            node = node.with_iri(&vocab::AUTHOR, author.clone());
        }
        if let Some(created) = self.created_at {
            node = node.with_datetime(&vocab::DCT_CREATED_ID, created);
        }
        node
    }
}

impl Entity for Snapshot {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::SNAPSHOT.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::TARGET_CATALOG, self.catalog.clone())
            .with_integer(&vocab::REVISION, self.revision as i64);
        if let Some(created) = self.created_at {
            node = node.with_datetime(&vocab::DCT_CREATED_ID, created);
        }
        node = add_opt_text(node, &vocab::SNAPSHOT_LOCATION, self.location.as_deref());
        node
    }
}

impl Entity for Federation {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::FEDERATION.clone()
    }

    fn to_node(&self) -> EntityNode {
        node(self)
            .with_iri(&vocab::NETWORK_A, self.network_a.clone())
            .with_iri(&vocab::NETWORK_B, self.network_b.clone())
            .with_text(&vocab::TRUST_MODE, &self.trust_mode)
            .with_boolean(
                &vocab::ALLOWS_CATALOG_DISCOVERY,
                self.allows_catalog_discovery,
            )
    }
}

impl Entity for TrustRelationship {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::TRUST_RELATIONSHIP.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_iri(&vocab::TRUST_FROM, self.from.clone())
            .with_iri(&vocab::TRUST_TO, self.to.clone())
            .with_text(&vocab::TRUST_MODE, &self.mode);
        node = add_opt_text(node, &vocab::PUBLIC_KEY_REF, self.public_key.as_deref());
        if let Some(expires) = self.expires {
            node = node.with_datetime(&vocab::EXPIRES, expires);
        }
        node
    }
}

impl Entity for RemoteEndpoint {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::REMOTE_ENDPOINT.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self).with_text(&vocab::ENDPOINT_URL, &self.url);
        if let Some(network) = &self.network {
            node = node.with_iri(&vocab::CONNECTED_TO, network.clone());
        }
        node = add_opt_text(node, &vocab::PROTOCOL, self.protocol.as_deref());
        if let Some(credential) = &self.credential {
            node = node.with_iri(&vocab::STORAGE_CREDENTIAL, credential.clone());
        }
        node
    }
}

impl Entity for DataSchema {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::DATA_SCHEMA.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self)
            .with_text(&vocab::DCT_TITLE_ID, &self.name)
            .with_text(&vocab::SCHEMA_KIND, &self.kind);
        node = add_opt_text(node, &vocab::DATASET_VERSION, self.version.as_deref());
        node = add_opt_text(node, &vocab::DEFINITION_LOCATION, self.location.as_deref());
        if let Some(owner) = &self.owner {
            node = node.with_iri(&vocab::OWNER, owner.clone());
        }
        node
    }
}

impl Entity for Shape {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::SHAPE.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self).with_text(&vocab::SEVERITY, &self.severity);
        if let Some(target) = &self.target_class {
            node = node.with_iri(&vocab::TARGET_CLASS, target.clone());
        }
        node = add_opt_text(node, &vocab::DEFINITION_LOCATION, self.location.as_deref());
        node
    }
}

impl Entity for Vocabulary {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::VOCABULARY.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = node(self).with_text(&vocab::NAMESPACE_URI, &self.namespace);
        node = add_opt_text(node, &vocab::DATASET_VERSION, self.version.as_deref());
        node = add_opt_text(node, &vocab::DEFINITION_LOCATION, self.location.as_deref());
        node
    }
}

fn required_text(node: &EntityNode, predicate: &Id, field: &str) -> Result<String> {
    node.text(predicate)
        .map(str::to_owned)
        .ok_or_else(|| Error::validation(format!("{field} is required on {}", node.id)))
}

fn required_iri(node: &EntityNode, predicate: &Id, field: &str) -> Result<Id> {
    node.iri(predicate)
        .cloned()
        .ok_or_else(|| Error::validation(format!("{field} is required on {}", node.id)))
}

fn check_class(node: &EntityNode, expected: &Id) -> Result<()> {
    if &node.class == expected {
        Ok(())
    } else {
        Err(Error::validation(format!(
            "{} is a {}, expected {}",
            node.id, node.class, expected
        )))
    }
}

fn catalog_kind(node: &EntityNode) -> Result<CatalogKind> {
    if let Some(value) = node.text(&vocab::CATALOG_KIND) {
        return CatalogKind::parse(value);
    }
    match node.class.local_name() {
        "RootCatalog" | "Catalog" => Ok(CatalogKind::Root),
        "OrganizationCatalog" => Ok(CatalogKind::Organization),
        "NetworkCatalog" => Ok(CatalogKind::Network),
        "ApplicationCatalog" => Ok(CatalogKind::Application),
        "DatasetCatalog" => Ok(CatalogKind::Dataset),
        "HostCatalog" => Ok(CatalogKind::Host),
        "StorageCatalog" => Ok(CatalogKind::Storage),
        "UserCatalog" => Ok(CatalogKind::User),
        other => Err(Error::validation(format!(
            "unknown catalog class {other:?} on {}",
            node.id
        ))),
    }
}

/// Whether a class denotes a catalog (including design-document subclasses).
fn class_is_catalog(class: &Id) -> bool {
    class.local_name().ends_with("Catalog")
        && !class.local_name().ends_with("CatalogReference")
        && !class.local_name().ends_with("CatalogRevision")
}

impl TryFrom<&EntityNode> for Catalog {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        if !class_is_catalog(&node.class) {
            return Err(Error::validation(format!(
                "{} is a {}, expected a catalog class",
                node.id, node.class
            )));
        }
        Ok(Self {
            id: node.id.clone(),
            kind: catalog_kind(node)?,
            title: required_text(node, &vocab::DCT_TITLE_ID, "title")?,
            description: node.text(&vocab::DCT_DESCRIPTION_ID).map(str::to_owned),
            version: node.text(&vocab::CATALOG_VERSION).unwrap_or("1").to_owned(),
            revision: node.integer(&vocab::REVISION).unwrap_or(0).max(0) as u64,
            owner: node.iri(&vocab::OWNER).cloned(),
            administrator: node.iri(&vocab::ADMINISTRATOR).cloned(),
            parent: node.iri(&vocab::PARENT_CATALOG).cloned(),
            describes: node.iris(&vocab::DESCRIBES).into_iter().cloned().collect(),
            catalogs: node
                .iris(&vocab::HAS_CATALOG)
                .into_iter()
                .cloned()
                .collect(),
            trust_anchors: node
                .iris(&vocab::TRUST_ANCHOR)
                .into_iter()
                .cloned()
                .collect(),
            graph: node.iri(&vocab::GRAPH).cloned(),
            location: node.text(&vocab::LOCATION).map(str::to_owned),
            integrity: node.text(&vocab::INTEGRITY_HASH).map(str::to_owned),
            signature: node.text(&vocab::SIGNATURE).map(str::to_owned),
            access_policy: node.iri(&vocab::ACCESS_POLICY).cloned(),
            updated_at: node.datetime(&vocab::DCT_MODIFIED_ID),
        })
    }
}

impl TryFrom<&EntityNode> for CatalogReference {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::CATALOG_REFERENCE)?;
        Ok(Self {
            id: node.id.clone(),
            catalog: required_iri(node, &vocab::TARGET_CATALOG, "targetCatalog")?,
            location: required_text(node, &vocab::LOCATION, "location")?,
            media_type: node.text(&vocab::MEDIA_TYPE).map(str::to_owned),
            integrity: node.text(&vocab::INTEGRITY_HASH).map(str::to_owned),
            signature: node.text(&vocab::SIGNATURE).map(str::to_owned),
            revision: node
                .integer(&vocab::REVISION)
                .map(|value| value.max(0) as u64),
            trust_level: node.text(&vocab::TRUST_LEVEL).map(str::to_owned),
        })
    }
}

impl TryFrom<&EntityNode> for Dataset {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::DATASET)?;
        Ok(Self {
            id: node.id.clone(),
            name: required_text(node, &vocab::DCT_TITLE_ID, "title")?,
            description: node.text(&vocab::DCT_DESCRIPTION_ID).map(str::to_owned),
            namespace: node.iri(&vocab::BELONGS_TO).cloned(),
            owner: node.iri(&vocab::OWNER).cloned(),
            resources: node
                .iris(&vocab::HAS_RESOURCE)
                .into_iter()
                .cloned()
                .collect(),
            collections: node
                .iris(&vocab::HAS_COLLECTION)
                .into_iter()
                .cloned()
                .collect(),
            schemas: node.iris(&vocab::HAS_SCHEMA).into_iter().cloned().collect(),
            policies: node.iris(&vocab::HAS_POLICY).into_iter().cloned().collect(),
            version: node.text(&vocab::DATASET_VERSION).map(str::to_owned),
            catalog: node.iri(&vocab::TARGET_CATALOG).cloned(),
        })
    }
}

impl TryFrom<&EntityNode> for Resource {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::RESOURCE)?;
        Ok(Self {
            id: node.id.clone(),
            name: required_text(node, &vocab::RESOURCE_NAME, "resourceName")?,
            dataset: node.iri(&vocab::BELONGS_TO_DATASET).cloned(),
            media_type: node.text(&vocab::RESOURCE_MEDIA_TYPE).map(str::to_owned),
            content_hash: node.text(&vocab::CONTENT_HASH).map(str::to_owned),
            content_size: node
                .integer(&vocab::CONTENT_SIZE)
                .map(|value| value.max(0) as u64),
            replicas: node
                .iris(&vocab::HAS_REPLICA)
                .into_iter()
                .cloned()
                .collect(),
            schema: node.iri(&vocab::HAS_SCHEMA).cloned(),
            version: node.text(&vocab::DATASET_VERSION).map(str::to_owned),
            catalog: node.iri(&vocab::TARGET_CATALOG).cloned(),
        })
    }
}

impl TryFrom<&EntityNode> for Collection {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::COLLECTION)?;
        let mut members: Vec<Id> = node
            .iris(&vocab::HAS_MEMBER_RESOURCE)
            .into_iter()
            .cloned()
            .collect();
        // RDF is unordered; normalise so collection lookups are stable.
        members.sort();
        members.dedup();
        Ok(Self {
            id: node.id.clone(),
            name: required_text(node, &vocab::DCT_TITLE_ID, "title")?,
            description: node.text(&vocab::DCT_DESCRIPTION_ID).map(str::to_owned),
            dataset: node.iri(&vocab::BELONGS_TO_DATASET).cloned(),
            members,
        })
    }
}

impl TryFrom<&EntityNode> for StorageLocation {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::STORAGE_LOCATION)?;
        Ok(Self {
            id: node.id.clone(),
            provider: required_iri(node, &vocab::USES_PROVIDER, "usesProvider")?,
            locator: required_text(node, &vocab::LOCATOR, "locator")?,
            label: node.text(&vocab::DCT_TITLE_ID).map(str::to_owned),
        })
    }
}

impl TryFrom<&EntityNode> for Replica {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::REPLICA)?;
        Ok(Self {
            id: node.id.clone(),
            resource: required_iri(node, &vocab::REPLICA_OF, "resource")?,
            location: required_iri(node, &vocab::STORED_IN, "storedIn")?,
            host: node.iri(&vocab::STORED_ON).cloned(),
            locator: required_text(node, &vocab::LOCATOR, "locator")?,
            state: ReplicaState::parse(&required_text(node, &vocab::REPLICA_STATE, "state")?)?,
            role: ReplicaRole::parse(&required_text(node, &vocab::REPLICA_ROLE, "role")?)?,
            content_hash: node.text(&vocab::CONTENT_HASH).map(str::to_owned),
            size: node
                .integer(&vocab::CONTENT_SIZE)
                .map(|value| value.max(0) as u64),
            verified_at: node.datetime(&vocab::VERIFIED_AT),
        })
    }
}

impl TryFrom<&EntityNode> for StorageProvider {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::STORAGE_PROVIDER)?;
        Ok(Self {
            id: node.id.clone(),
            kind: StorageKind::parse(&required_text(node, &vocab::STORAGE_KIND, "storageKind")?)?,
            provider_type: required_text(node, &vocab::PROVIDER_TYPE, "providerType")?,
            endpoint: node.text(&vocab::ENDPOINT).map(str::to_owned),
            region: node.text(&vocab::REGION).map(str::to_owned),
            root: node.text(&vocab::ROOT_LOCATOR).map(str::to_owned),
            root_prefix: node.text(&vocab::ROOT_PREFIX).map(str::to_owned),
            credential: node.iri(&vocab::STORAGE_CREDENTIAL).cloned(),
            capabilities: StorageCapabilities {
                range_read: node.boolean(&vocab::SUPPORTS_RANGE_READ).unwrap_or(true),
                conditional_write: node
                    .boolean(&vocab::SUPPORTS_CONDITIONAL_WRITE)
                    .unwrap_or(false),
                consistency: node.text(&vocab::CONSISTENCY_MODEL).map(str::to_owned),
                reference_only: node.boolean(&vocab::REFERENCE_ONLY).unwrap_or(false),
            },
        })
    }
}

impl TryFrom<&EntityNode> for Namespace {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::NAMESPACE)?;
        Ok(Self {
            id: node.id.clone(),
            prefix: required_text(node, &vocab::PREFIX_NAME, "prefix")?,
            uri: required_text(node, &vocab::NAMESPACE_URI, "namespaceUri")?,
            owner: node.iri(&vocab::OWNER).cloned(),
        })
    }
}

impl TryFrom<&EntityNode> for Organization {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::ORGANIZATION)?;
        Ok(Self {
            id: node.id.clone(),
            name: required_text(node, &vocab::DCT_TITLE_ID, "title")?,
            members: node.iris(&vocab::HAS_MEMBER).into_iter().cloned().collect(),
            applications: node
                .iris(&vocab::OWNS_APPLICATION)
                .into_iter()
                .cloned()
                .collect(),
            datasets: node
                .iris(&vocab::OWNS_DATASET)
                .into_iter()
                .cloned()
                .collect(),
        })
    }
}

impl TryFrom<&EntityNode> for User {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::USER)?;
        Ok(Self {
            id: node.id.clone(),
            username: required_text(node, &vocab::USERNAME, "username")?,
            display_name: node.text(&vocab::DISPLAY_NAME).map(str::to_owned),
            email: node.text(&vocab::EMAIL).map(str::to_owned),
            member_of: node.iris(&vocab::MEMBER_OF).into_iter().cloned().collect(),
        })
    }
}

impl TryFrom<&EntityNode> for Group {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::GROUP)?;
        Ok(Self {
            id: node.id.clone(),
            name: required_text(node, &vocab::DCT_TITLE_ID, "title")?,
            members: node.iris(&vocab::HAS_MEMBER).into_iter().cloned().collect(),
            belongs_to: node.iri(&vocab::BELONGS_TO).cloned(),
        })
    }
}

impl TryFrom<&EntityNode> for Application {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::APPLICATION)?;
        Ok(Self {
            id: node.id.clone(),
            name: required_text(node, &vocab::DCT_TITLE_ID, "title")?,
            owner: node.iri(&vocab::OWNER).cloned(),
            datasets: node
                .iris(&vocab::USES_DATASET)
                .into_iter()
                .cloned()
                .collect(),
            instances: node
                .iris(&vocab::HAS_INSTANCE)
                .into_iter()
                .cloned()
                .collect(),
            bindings: node
                .iris(&vocab::HAS_BINDING)
                .into_iter()
                .cloned()
                .collect(),
            schema: node.iri(&vocab::HAS_SCHEMA).cloned(),
        })
    }
}

impl TryFrom<&EntityNode> for AccessPolicy {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::ACCESS_POLICY_CLASS)?;
        let mut conditions = BTreeMap::new();
        for value in node
            .properties
            .iter()
            .filter(|(predicate, _)| predicate.as_str() == vocab::CONDITION.as_str())
        {
            let text = match &value.1 {
                PropertyValue::Text { value } => value,
                _ => {
                    return Err(Error::validation(format!(
                        "policy condition on {} is not text",
                        node.id
                    )));
                }
            };
            let (name, value) = text.split_once('=').ok_or_else(|| {
                Error::validation(format!(
                    "policy condition {text:?} on {} is not name=value",
                    node.id
                ))
            })?;
            conditions.insert(name.to_owned(), value.to_owned());
        }
        Ok(Self {
            id: node.id.clone(),
            applies_to: node.iris(&vocab::APPLIES_TO).into_iter().cloned().collect(),
            grants: node.iris(&vocab::GRANTS).into_iter().cloned().collect(),
            grantee: required_iri(node, &vocab::GRANTEE, "grantee")?,
            effect: match node.text(&vocab::EFFECT) {
                Some(value) => AccessEffect::parse(value)?,
                // The design document's example policies omit an effect; a
                // grant is an allow unless an explicit deny says otherwise.
                None => AccessEffect::Allow,
            },
            conditions,
        })
    }
}

impl TryFrom<&EntityNode> for Permission {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::PERMISSION)?;
        Ok(Self {
            id: node.id.clone(),
            action: required_text(node, &vocab::ACTION, "action")?,
            resource: node.iri(&vocab::APPLIES_TO).cloned(),
        })
    }
}

impl TryFrom<&EntityNode> for Capability {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        check_class(node, &vocab::CAPABILITY)?;
        Ok(Self {
            id: node.id.clone(),
            issuer: required_iri(node, &vocab::ISSUER, "issuer")?,
            subject: required_iri(node, &vocab::GRANTEE, "grantee")?,
            actions: node
                .properties
                .iter()
                .filter(|(predicate, _)| predicate.as_str() == vocab::ACTION.as_str())
                .filter_map(|(_, value)| match value {
                    PropertyValue::Text { value } => Some(value.clone()),
                    _ => None,
                })
                .collect(),
            resources: node.iris(&vocab::APPLIES_TO).into_iter().cloned().collect(),
            expires: node.datetime(&vocab::EXPIRES),
            signature: node.text(&vocab::SIGNATURE).map(str::to_owned),
        })
    }
}
