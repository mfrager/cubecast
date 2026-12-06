//! An RDF data catalog with local files, host storage, and external mappings.
//!
//! `ontology-datacatalog` implements the architecture in
//! `design/data_catalog1.md` as a Rust library. The catalog is authoritative
//! RDF; local catalog files are its top-level entry points; storage manifests
//! and replicas are separate entities; and adapters resolve logical resources
//! to physical locations.
//!
//! # What is implemented
//!
//! - The complete entity model: identity, applications, infrastructure,
//!   datasets, resources, replicas, storage providers, security,
//!   provenance, federation, and schema references. Every type is a Rust
//!   struct and an RDF entity.
//! - Local catalog files: a top-level Turtle/TriG file, local sub-catalog
//!   references resolved relative to it inside a configured root, cycles and
//!   traversal rejected.
//! - Host-directory storage: sandboxed listing, stat, and read.
//! - S3-style object storage references: bucket roots, root prefixes, and full
//!   object keys, represented in the catalog without network I/O.
//! - Resource mappings: one resource or a whole collection, keyed dynamically,
//!   looked up through pluggable providers. SQL is a first-class source; the
//!   SQL executor is supplied by the host.
//! - Authorization: [`PolicyEvaluator`] evaluates policies, permissions,
//!   groups, organizations, applications, explicit deny rules, conditions,
//!   ownership, and delegated capabilities over the catalog graph. Resource
//!   resolution and mapping lookups are policy-checked by default.
//!
//! # Not implemented
//!
//! There is no S3 client, no SQL driver, no cryptographic capability
//! signature verification, no federation transport, and no graph
//! synchronization. Those are representations and trait boundaries,
//! deliberately.
//!
//! # Example
//!
//! ```
//! use ontology_datacatalog::{
//!     Catalog, CatalogDocument, CatalogKind, Dataset, Id, Resource,
//! };
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let catalog = Catalog::new(
//!     Id::new("urn:catalog:root")?,
//!     CatalogKind::Root,
//!     "Acme data",
//! );
//! let dataset = Dataset::new(Id::new("urn:dataset:customers")?, "customers");
//! let resource = Resource::new(Id::new("urn:resource:customer-1")?, "customer-1.json")
//!     .with_replica(Id::new("urn:replica:customer-1:host-a")?);
//!
//! let mut document = CatalogDocument::new(catalog);
//! document.add(&dataset).add(&resource);
//!
//! let turtle = document.to_turtle()?;
//! assert!(turtle.contains("urn:dataset:customers"));
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod catalog;
pub mod entity;
pub mod mapping;
pub mod model;
pub mod policy;
pub mod prelude;
pub mod storage;
pub mod vocab;

pub use catalog::{
    combine_locator, load_local, CatalogDocument, CatalogLoadReport, CatalogManager, LoadedFile,
    LocalCatalogRepository, ResolvedReplica, ResolvedResource, UnresolvedReference,
};
pub use entity::{Entity, EntityNode, PropertyValue};
pub use mapping::{
    build_sql, CustomSource, ExternalRecord, ExternalSource, FieldMapping, FilesystemSource,
    HttpSource, KeySelector, LookupOutcome, LookupProvider, MappingService, MappingTarget,
    ObjectReferenceProvider, ObjectSource, ProviderRegistry, ResourceMapping, SqlExecutor,
    SqlLookupProvider, SqlSource, TargetLookup,
};
pub use model::{
    AccessEffect, AccessPolicy, Application, ApplicationBinding, ApplicationInstance, Capability,
    Catalog, CatalogKind, CatalogReference, CatalogRevision, ChangeSet, Collection, Credential,
    DataSchema, Dataset, Federation, Group, Host, Namespace, Network, Organization, Permission,
    Policy, RemoteEndpoint, Replica, ReplicaRole, ReplicaState, Resource, ServiceAccount, Shape,
    Snapshot, StorageCapabilities, StorageKind, StorageLocation, StorageManifest, StorageProvider,
    Timestamp, TrustRelationship, User, Version, Vocabulary, Volume,
};
pub use ontology_core::error::{Error, Result};
pub use ontology_core::id::Id;
pub use policy::{AccessDecision, AccessRequest, PolicyEvaluator, READ_ACTION};
pub use storage::{
    FilesystemAdapter, LocationScope, ObjectKind, ObjectMetadata, ObjectStoreAdapter,
    ResolvedLocation, StorageAdapter, StorageDescriptor, StorageRegistry,
};
