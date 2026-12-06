# ontology-datacatalog

An RDF data catalog for Rust: catalog files are entry points, datasets and
resources have stable identities, replicas record where the bytes live, and
adapters resolve the logical graph to physical storage.

The crate implements the design in
`design/data_catalog1.md`(../../design/data_catalog1.md) as an embeddable
library. It is also re-exported as `cubecast::datacatalog`.

## What it does

- **Complete entity model.** Identity, applications, infrastructure, catalogs,
  datasets, resources, collections, storage providers, replicas, manifests,
  security policies, provenance, federation, and schema references are typed
  Rust structs and RDF entities.
- **Local catalog files.** A top-level Turtle or TriG file can reference local
  sub-catalogs. The loader follows them inside a configured root, rejects
  traversal and cycles, and reports remote references instead of fetching them.
- **Host directories.** A sandboxed filesystem adapter lists, stats, and reads
  files beneath a canonical root.
- **S3-style references.** Bucket roots, root prefixes, and full object keys are
  represented and resolved as catalog resources. The adapter never performs
  network I/O.
- **Resource mappings.** Map one resource or a whole collection to an external
  source, derive a key dynamically, and look it up through a pluggable provider.
  SQL is a first-class source: the crate builds the statement, the host supplies
  the executor.
- **Policy evaluation.** `PolicyEvaluator` evaluates policies, permissions,
  identities, groups, organizations, applications, deny rules, conditions,
  ownership, and delegated capabilities over the catalog graph. Resource
  resolution and mapping lookups are checked by default.

## What it deliberately does not do

No S3 client, SQL driver, cryptographic capability-signature verifier,
federation transport, or graph synchronization ships with the crate. Those are
represented faithfully and left behind traits or storage manifests. A catalog is
authoritative; indexes and physical reads are separate adapters.

## Install

The crate lives in this workspace:

```toml
[dependencies]
ontology-datacatalog = { path = "crates/ontology-datacatalog" }
```

Or use the facade, which is the intended library interface:

```toml
[dependencies]
cubecast = { path = "crates/cubecast" }
# `cubecast::datacatalog` is available through the default `application`
# feature, or on its own with default-features = false, features = ["datacatalog"].
```

Rust 1.88, MIT, workspace version 0.1.0.

## Architecture

| Layer | Implementation |
|---|---|
| Catalog files | `CatalogDocument` writes Turtle/TriG; `LocalCatalogRepository` loads a root and follows local references |
| RDF graph | `CatalogManager` over any `ontology_core::rdf::RdfStore`; named graphs preserve catalog authority |
| Entities | `model` types implementing `Entity` (`to_node`, `to_quads`) |
| Storage manifests | `StorageProvider`, `StorageLocation`, `Replica`, `StorageManifest` entities |
| Storage adapters | `FilesystemAdapter` and `ObjectStoreAdapter` behind `StorageAdapter` |
| Resource resolution | `CatalogManager::resolve_resource` joins resource → replicas → location → provider → adapter |
| External mappings | `MappingService` with `LookupProvider`s; `SqlLookupProvider` over a host `SqlExecutor` |

The vocabulary is modular, following the design's CO/CA/ID/AP/IN/DA/ST/SE/FE/PR
split, under `urn:onto:catalog:*`. See `vocab` for every IRI.

## Quick start

### Create catalog files

```rust
use ontology_datacatalog::{
    Catalog, CatalogDocument, CatalogKind, CatalogReference, Dataset, Id, Resource,
};

let root = Catalog::new(Id::new("urn:catalog:root")?, CatalogKind::Root, "Acme data")
    .with_location("root.ttl");
let mut document = CatalogDocument::new(root);

document.add(&Dataset::new(Id::new("urn:dataset:customers")?, "customers"));
document.add(
    &Resource::new(Id::new("urn:resource:customer-1")?, "customer-1.json")
        .with_replica(Id::new("urn:replica:customer-1:host")?),
);
document.add_reference(CatalogReference::file(
    Id::new("urn:catalog-reference:acme")?,
    Id::new("urn:catalog:organization:acme")?,
    "acme.ttl",
));
document.write("catalog/root.ttl")?;
```

Writing chooses Turtle for `.ttl`/`.turtle` and TriG for `.trig`. TriG
preserves named graphs; Turtle is flattened into the default graph and
reassigned on load.

### Load a catalog

```rust
use std::sync::Arc;
use ontology_datacatalog::{
    load_local, FilesystemAdapter, Id, ObjectStoreAdapter,
};

let (mut catalogs, report) = load_local("catalog/root.ttl")?;
println!("root={} files={}", report.root, report.files.len());
for unresolved in &report.unresolved {
    println!("not fetched: {} ({})", unresolved.target, unresolved.reason);
}

catalogs.register_adapter(Arc::new(FilesystemAdapter::new(
    Id::new("urn:storage:host-a")?,
    "/srv/data",
)?));
catalogs.register_adapter(Arc::new(ObjectStoreAdapter::new(
    Id::new("urn:storage:s3")?,
    "acme-data",
    None,
    Some("warehouse".to_owned()),
)?));

// Resolution is policy-checked by default. For a trusted local inspection,
// either authenticate and grant read access (see Authorization below), or
// explicitly use trusted mode:
// catalogs.set_policy_evaluation(false);
let resolved = catalogs.resolve_resource(&Id::new("urn:resource:customer-1")?)?;
for replica in resolved.replicas {
    println!(
        "{} reference_only={} reachable={}",
        replica.replica.id, replica.reference_only, replica.reachable
    );
}
```

`load_local` builds an in-memory Oxigraph store and no adapters. Register one
adapter per storage provider before resolving. Replicas whose provider has no
adapter are returned with `resolved: None` and an explanation, not as a hard
failure. The call above denies with `Error::AccessDenied` unless policy
evaluation is disabled or the manager has an authenticated principal with a
matching policy.

### Catalog files and references

A catalog is an authority boundary, not a container. It names the entities it
describes and the sub-catalogs it references:

```turtle
@prefix ca: <urn:onto:catalog:catalog#> .
@prefix dct: <http://purl.org/dc/terms/> .

<urn:catalog:root> a ca:Catalog ;
    dct:title "Acme data" ;
    ca:catalogKind "root" ;
    ca:location "root.ttl" ;
    ca:hasCatalog <urn:catalog:organization:acme> .

<urn:catalog-reference:acme> a ca:CatalogReference ;
    ca:targetCatalog <urn:catalog:organization:acme> ;
    ca:location "acme.ttl" .
```

Loading rules:

- The root file must declare one catalog, or exactly one catalog of kind
  `root`.
- Every local reference is resolved relative to the file that declares it and
  must remain inside the repository root. Symlinks are canonicalized before the
  check.
- Cycles are skipped; depth is limited to 16 and total files to 256 by default
  (`with_max_depth`, `with_max_files`).
- `s3://`, `http://`, and `https://` references are recorded in
  `CatalogLoadReport::unresolved`; nothing is fetched.
- A missing **local** referenced file is an error.
- Catalog subclasses such as `ca:RootCatalog` in inherited files are normalised
  to `ca:Catalog`, so typed lookups still work.

### Host directories

`FilesystemAdapter` canonicalizes its root once. Locators may be relative keys,
absolute paths inside the root, or `file:` URIs. `..`, symlinks that leave the
root, and absolute paths outside the root are rejected. Listing skips symlinks.

```rust
let adapter = FilesystemAdapter::new(provider_id, "/srv/data")?;
let entries = adapter.list("customers", true)?;
let bytes = adapter.read("customers/customer-1.json")?;
```

### S3-style references

`ObjectStoreAdapter` is bound to one bucket and an optional root prefix. It
recognises:

| Reference | Scope | Result |
|---|---|---|
| empty locator | root | configured bucket + prefix |
| `s3://acme-data` | root | bucket root |
| `s3://acme-data/warehouse/` | root | prefix root (trailing slash) |
| `s3://acme-data/warehouse/a.json` | object | full object path |
| `a.json` | object | prefix + `a.json` |

`scope()` distinguishes a root from an object; `reference_only` is always true.
`stat`, `list`, and `read` return `Error::Unsupported` with a message pointing
at the adapter boundary. A catalog can therefore reference data it does not
own, and an application can decide which client to attach at runtime.

`combine_locator` joins a storage-location root (`/srv/data`,
`s3://acme-data/warehouse`) with a replica key. A replica locator that is
already absolute wins.

### Resource mappings

A mapping connects catalog resources to an external source:

```rust
use std::sync::Arc;
use ontology_datacatalog::{
    ExternalSource, FieldMapping, Id, KeySelector, MappingService, MappingTarget,
    ResourceMapping, SqlLookupProvider, SqlSource,
};

let mut sql = SqlSource::table("sqlite", "catalog.sqlite", "customers", "id");
sql.columns = vec!["name".to_owned(), "email".to_owned()];

let mut mapping = ResourceMapping::new(
    Id::new("urn:mapping:customers")?,
    MappingTarget::Collection {
        collection: Id::new("urn:collection:customers")?,
    },
    KeySelector::LocalName,
    ExternalSource::Sql(sql),
);
mapping.fields = vec![FieldMapping {
    column: "name".to_owned(),
    property: Id::new("urn:onto:catalog:data#displayName")?,
}];

let mut service = MappingService::new(Arc::new(catalogs));
service.register_provider(Arc::new(SqlLookupProvider::new(executor)));
service.register(&mapping)?;

let outcome = service.lookup(&mapping.id).await?;
for target in outcome.targets {
    println!("{} -> {:?}", target.key, target.mapped);
}
```

Targets:

- `MappingTarget::Resource` maps one resource.
- `MappingTarget::Collection` expands the collection at lookup time and maps
  every member. Membership is read from `da:hasMember`; members are sorted for
  deterministic results.

Key selectors:

- `KeySelector::LocalName` uses the resource IRI's local name.
- `KeySelector::Property` reads a catalog property (an IRI uses its local name).
- `KeySelector::Constant` uses the same key for every target.

Providers:

- `SqlLookupProvider` builds `SELECT ... FROM ... WHERE key = ? LIMIT n` with
  quoted, validated identifiers, or uses a trusted query override containing one
  `?`. The host implements `SqlExecutor` for its database library; the crate
  carries no driver.
- `ObjectReferenceProvider` turns an object source into a canonical URI record
  without I/O.
- Implement `LookupProvider` for HTTP, filesystem, or anything else. Register it
  by protocol with `MappingService::register_provider`.

Mappings are persisted as RDF in `urn:onto:catalog:graph:mappings` and
round-trip through `MappingService::mapping` and `mappings`.
`lookup_resource` restricts a collection mapping to the one resource;
`lookup_collection` expands the whole collection.

## Authorization

Policy evaluation is enabled on every new `CatalogManager`; disabling it is an
explicit trusted-mode operation. `resolve_resource` and every mapping lookup
require `read` access to each resource before touching a storage or lookup
provider. A request with no authenticated principal is denied.

Two ways to authenticate:

```rust
use ontology_datacatalog::{AccessRequest, Id};

// Manager-wide actor, used by resolve_resource and mapping lookups.
catalogs.set_principal(Some(Id::new("urn:user:alice")?));

// Per-call actor and context. This is the way to pass an application, network,
// or policy-condition attributes.
let request = AccessRequest::new(
    Id::new("urn:user:alice")?,
    "read",
    Id::new("urn:resource:customer-1")?,
)
.with_application(Id::new("urn:application:crm")?)
.with_network(Id::new("urn:network:internal")?)
.with_attribute("tenant", "acme");
let resolved = catalogs.resolve_resource_for(&request)?;
```

A policy grants a `Permission` to a grantee:

```rust
use std::collections::BTreeMap;
use ontology_datacatalog::{AccessEffect, AccessPolicy, Permission};

catalogs.insert(&Permission {
    id: Id::new("urn:permission:read")?,
    action: "read".to_owned(),
    resource: None,
})?;
catalogs.insert(&AccessPolicy {
    id: Id::new("urn:policy:analysts")?,
    applies_to: vec![Id::new("urn:dataset:customers")?],
    grants: vec![Id::new("urn:permission:read")?],
    grantee: Id::new("urn:group:analysts")?,
    effect: AccessEffect::Allow,
    conditions: BTreeMap::new(),
})?;
```

Evaluation rules:

- A policy applies when `appliesTo` names the resource or one of its ancestors:
  its dataset, collection, or catalog. A policy listed by a dataset's `hasPolicy`
  is inherited by that dataset's resources; a catalog's `accessPolicy` applies
  to resources in that catalog.
- A policy's grant normally names a `Permission` entity. If that entity is not
  present, the grant IRI's local name is the action, so design-style
  `<urn:permission:read>` grants work without a separate definition. A policy
  without an `effect` defaults to allow, matching the design examples; only an
  explicit `effect = deny` denies.
- The grantee may be the principal, its groups and organizations (including
  nested groups and a group's organization), or the request's application.
- An explicit `effect = deny` for a matching action, grantee, and target wins
  over every allow, ownership rule, and capability.
- Ownership of the target dataset or owning catalog grants access by default,
  unless an explicit deny applies. `PolicyEvaluator::with_owner_access(false)`
  disables this.
- Conditions are exact string matches. The evaluator supplies `action`,
  `resource`, `principal`, `application`, and `network`; extra attributes come
  from `AccessRequest::with_attribute`. A condition with no matching attribute
  fails.
- A capability grants access only when its issuer is in
  `PolicyEvaluator::trusted_issuers()`, it has a non-empty signature reference,
  it is unexpired, and its subject, action, and resource match. Signature
  references are not cryptographically verified.
- Everything else is denied.

Disable enforcement only when an outer layer already authorized the caller:

```rust
catalogs.set_policy_evaluation(false);
```

`CatalogManager::authorize` returns an `AccessDecision` with the matched
policies, capabilities, effective principals, and a reason. `require_access`
turns a denial into `Error::AccessDenied`; `resolve_resource_for` does that for
you.

## API map

| Item | Purpose |
|---|---|
| `Catalog` | Catalog entry point and authority |
| `CatalogReference`, `CatalogRevision` | Sub-catalog locations and immutable revisions |
| `CatalogDocument` | Build and write a catalog file |
| `LocalCatalogRepository`, `load_local` | Load local files and sub-catalogs |
| `CatalogLoadReport` | Loaded files and unresolved remote references |
| `CatalogManager` | Entity store, typed getters, policy-checked replica resolution |
| `ResolvedResource`, `ResolvedReplica` | Logical resource joined with physical replicas |
| `PolicyEvaluator`, `AccessRequest`, `AccessDecision` | RDF authorization engine |
| `FilesystemAdapter`, `ObjectStoreAdapter` | The two shipped storage adapters |
| `StorageRegistry` | Provider-keyed adapter lookup |
| `ExternalSource`, `ResourceMapping`, `KeySelector` | Mapping representation |
| `MappingService`, `LookupProvider`, `SqlLookupProvider` | Dynamic lookup |
| `Entity`, `EntityNode`, `PropertyValue` | Generic RDF entity layer |
| `model` types | Complete entity representations |

## Invariants

- The RDF graph is authoritative; adapters never mutate the catalog.
- A resource's identity is independent of every replica and provider.
- Catalog files cannot escape the repository root; a remote reference is never
  silently fetched.
- Object storage is reference-only in this build; reads fail explicitly.
- A mapping either targets one resource or one collection, never both.
- Resource resolution and mapping lookups are denied unless policy evaluation
  is disabled or an allow decision is reached.
- SQL statements are built from validated identifiers or an explicit override;
  the crate never interprets credentials.
- Collections and fields decoded from RDF are sorted because RDF is unordered.

## Limitations

1. **No cloud client.** `ObjectStoreAdapter` resolves references; use a client
   adapter or application code for bytes.
2. **No SQL driver.** `SqlLookupProvider` requires a host `SqlExecutor`.
3. **Local catalogs only.** Remote catalog files are reported, not fetched.
4. **No signature verification.** Capability signatures are references; the
   evaluator checks trusted issuers, presence, expiry, and scope, not
   cryptography.
5. **No federation or sync.** Federation and change-set entities are stored
   representations; transport and reconciliation are not implemented.
6. **In-memory load.** `load_local` produces a manager over an in-memory store;
   for persistence, call `LocalCatalogRepository::load_into` with your own
   `RdfStore` and wrap it with `CatalogManager::new`.
7. **Typed decoding coverage.** Every model type encodes to RDF. Typed decoding
   is implemented for the management-critical types (catalog, reference,
   dataset, resource, collection, replica, location, provider, namespace,
   organization, user, group, application, policy, permission, capability);
   the rest are available as `EntityNode`.
8. **Ordering.** RDF collections have no order; decoded members and fields are
   sorted.

## Development

```sh
cargo test -p ontology-datacatalog
cargo fmt -p ontology-datacatalog -- --check
cargo check --workspace --all-targets
```

Licence: MIT.
