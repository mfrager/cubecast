# Data Catalog — Pending Design Work

Status: proposed
Scope: remaining operational capabilities for `ontology-datacatalog`
Design input: [`data_catalog1.md`](data_catalog1.md)
Current implementation: [`crates/ontology-datacatalog`](../crates/ontology-datacatalog)

---

## 1. Purpose

The catalog crate has the entity model, local catalog loading, filesystem and
S3-style reference storage, external mapping, and policy evaluation. What
remains is the operational layer that turns those representations into a data
catalog that can safely read, change, validate, and federate real data.

This document records the known gaps and defines the intended behavior for each.
It is not an implementation plan for a specific release. It is the design
baseline for follow-up work.

## 2. Current baseline

Implemented:

- RDF encoders for the full entity model and typed decoders for the
  management-critical types.
- Local top-level and sub-catalog loading with root confinement and cycle,
  depth, and file limits.
- Sandboxed filesystem resolution and reference-only S3-style resolution.
- Resource → replica → location → provider → adapter resolution.
- Single-resource and collection-based external mappings with SQL and object
  lookup providers.
- Policy evaluation over users, groups, organizations, applications, explicit
  deny, conditions, ownership, and delegated capabilities.
- Default-on authorization for resource resolution and mapping lookups.

The gap is behavioral, not representational. Most missing capabilities already
have RDF fields or entity types but no service API, lifecycle, or enforcement
behind them.

## 3. Priority summary

| Priority | Area | Reason |
| --- | --- | --- |
| P0 | End-to-end resource access | Resolution currently stops before reading bytes or verifying content. |
| P0 | Authorization boundary | Policy checks cover only selected resolution paths. |
| P1 | Catalog lifecycle and revisions | The graph is append-oriented; revisions are representation-only. |
| P1 | Validation and schema | No SHACL, ontology checks, or catalog metadata constraints. |
| P2 | Federation and trust | Remote catalogs and cross-network access are not fetched or evaluated. |
| P2 | Storage and mapping breadth | Adapters are read-only and mapping providers are narrow. |
| P3 | Operational concerns | Search, indexing, auditing, and concurrency are undefined. |

## 4. Pending items

### 4.1 End-to-end resource access

**Problem.** `CatalogManager` resolves metadata but does not read data. Callers
must choose a replica and call a storage adapter themselves, bypassing catalog
selection and integrity checks.

**Required behavior.**

- Add a policy-aware resource read operation that:
  1. authorizes `read` for the logical resource;
  2. loads the resource and candidate replicas;
  3. selects a replica using a defined policy;
  4. resolves the adapter and locator;
  5. reads bytes through the adapter; and
  6. verifies size and content hash when the catalog declares them.
- Replica selection must account for:
  - `ReplicaState` (`Available` before `Stale`, `Unavailable`, `Corrupt`);
  - `ReplicaRole` (`Primary`, then `Secondary`, then `Cache`; `Backup` only when
    explicitly allowed);
  - adapter availability and reachability;
  - optional locality or provider preference.
- A failed primary must not fail the whole read when another readable replica
  exists. The result should report attempted replicas and the final choice.
- Integrity verification must use the strongest declared hash on the resource or
  replica. A mismatch is a failed read and must not be cached as a successful
  resolution.
- Add a write path before claiming general data-catalog support:
  - adapter `write`, `delete`, and optionally range/conditional operations;
  - policy action for writes;
  - declared hash/size checks after write;
  - behavior for immutable, versioned, and content-addressed resources.
- Keep metadata resolution available independently of byte access. A reference-
  only adapter must still resolve, but `read` must return `Unsupported`.

**Suggested surface.**

```rust
impl CatalogManager {
    pub fn read_resource(&self, resource: &Id) -> Result<ResourceRead>;
    pub fn read_resource_for(&self, request: &AccessRequest) -> Result<ResourceRead>;
    pub fn write_resource(&self, request: &AccessRequest, bytes: &[u8]) -> Result<WriteOutcome>;
}

pub struct ResourceRead {
    pub resource: Resource,
    pub replica: ResolvedReplica,
    pub bytes: Vec<u8>,
    pub integrity: IntegrityCheck,
}

pub enum IntegrityCheck {
    Verified { algorithm: String },
    Declared { expected: String, actual: String },
    NotDeclared,
}
```

**Acceptance criteria.**

- A readable resource returns verified bytes through one catalog call.
- A corrupt or missing primary falls back to a valid secondary and reports the
  fallback.
- A hash mismatch fails closed and never produces `Ok`.
- Policy denial occurs before any adapter I/O.
- Reference-only providers never silently act as readable storage.

### 4.2 Catalog lifecycle and revisions

**Problem.** `CatalogManager` can insert entities but cannot update, delete, or
replace them. `CatalogRevision`, `ChangeSet`, and `Snapshot` are model types with
no lifecycle behavior. `insert` alone leaves stale triples after a logical
update.

**Required behavior.**

- Add mutation operations with explicit semantics:
  - update/replace an entity and remove obsolete statements;
  - delete an entity and its owned statements, with reference checks;
  - batch mutation with all-or-nothing behavior where the store supports it.
- Add immutable catalog revisions:
  - create a revision with a parent, author, timestamp, note, and content hash;
  - maintain exactly one current-revision pointer per catalog;
  - reject a revision whose parent is not the current revision unless an
    explicit merge/reconcile operation is used;
  - preserve revision history rather than overwriting catalog metadata.
- Add change-set support:
  - generate RDF additions and deletions between two revisions;
  - apply a change set only when its parent matches;
  - detect divergence instead of silently overwriting.
- Add optimistic concurrency:
  - mutations take an expected revision or graph revision;
  - stale writers receive a conflict.
- Verify catalog integrity and signatures when configured:
  - hash the catalog document with a named algorithm;
  - verify signature references through a host-provided verifier;
  - fail closed on mismatch for trusted loading.

**Acceptance criteria.**

- Updating a field removes the old triple rather than accumulating both values.
- Deleting an entity does not leave dangling catalog references.
- Two writers starting from the same revision cannot both commit without an
  explicit conflict resolution.
- A revision chain can be inspected and verified from the catalog.
- A modified catalog with a declared hash does not load as trusted.

### 4.3 Authorization boundary

**Problem.** Policy evaluation is attached to resolution and mapping only. The
raw store, metadata reads, mutation methods, and catalog loading remain
unchecked. Principal, application, and network identity are trusted caller
inputs. There is no query gateway.

**Required behavior.**

- Define which APIs are trusted internals and which are the public authorization
  boundary. Document the distinction prominently.
- Add policy checks to:
  - metadata entity reads and listings;
  - collection/dataset/resource discovery;
  - insert, update, and delete operations;
  - catalog load/import when policy evaluation is enabled.
- Do not expose an unrestricted query path as an authorization boundary. If a
  SPARQL gateway is added, it must:
  - bind the authenticated principal outside caller-supplied query text;
  - restrict graph and predicate access;
  - apply the same policy evaluator before returning rows;
  - prevent queries from reading policy or identity graphs without permission.
- Separate authentication from authorization:
  - the host authenticates the caller and supplies verified identity;
  - the catalog does not accept unverified principal/application/network claims
    as proof of membership;
  - network trust is checked against declared trust relationships before it can
    satisfy a policy condition.
- Record an audit event for every allow and deny decision, including:
  - action, resource, principal, application, network;
  - matched policies or capabilities;
  - reason and timestamp.
- Capability handling must eventually support:
  - cryptographic signature verification through a host verifier;
  - issuer trust anchors from the catalog;
  - revocation and expiry checks;
  - audience/network restrictions.

**Acceptance criteria.**

- A caller cannot enumerate a protected resource through a typed listing or raw
  query when policy evaluation is enabled.
- Mutations are denied unless the caller has the corresponding action.
- A claimed network does not grant access without a trust relationship.
- Disabling policy evaluation is explicit, documented, and auditable.

### 4.4 Validation and schema

**Problem.** Decoding checks known fields but not catalog semantics. There are no
SHACL shapes, ontology constraints, or load-time validation rules.

**Required behavior.**

- Define SHACL shapes for at least:
  - catalog metadata and revision pointers;
  - dataset identity, namespace, owner, catalog, and policy;
  - resource identity and replica links;
  - storage location → provider references;
  - policy, permission, grantee, and capability structure;
  - federation and trust relationships.
- Add a validation API that returns structured violations with focus node,
  path, severity, and message.
- Validate on trusted load, with an explicit bypass for inspection workflows.
- Validate before mutation when the entity type has a shape.
- Support ontology version declarations and compatibility checks.
- Do not require OWL reasoning for runtime authorization or resolution; use
  explicit triples and SHACL constraints.

**Acceptance criteria.**

- A catalog missing a required owner, namespace, or graph reference produces a
  validation report rather than a partially usable catalog.
- Invalid RDF can be inspected in a non-strict mode but cannot be loaded as
  trusted.
- Validation failures identify the exact subject and predicate.

### 4.5 Federation and trust

**Problem.** `LocalCatalogRepository` reports remote references instead of
following them. Federation, trust, and remote endpoint entities have no
behavior.

**Required behavior.**

- Add remote catalog sources with explicit schemes and fetch policy:
  - HTTPS and S3-style references;
  - size, timeout, redirect, and content-type limits;
  - integrity and signature verification before import.
- Support the three design modes:
  - reference: keep remote graph identity without copying;
  - import: copy a verified snapshot into the local store;
  - materialization: cache selected relationships with provenance.
- Implement trust evaluation:
  - trust anchors and trust levels;
  - network-to-network relationships;
  - identity mapping rules;
  - delegated capabilities across networks;
  - revocation.
- Add graph synchronization:
  - immutable revisions and parent pointers;
  - change-set export/import;
  - divergence detection;
  - local materialized views that are rebuildable.
- Never treat a remote RDF reference as evidence of local authorization.

**Acceptance criteria.**

- A remote reference can be inspected without being fetched.
- Importing a remote catalog requires a valid hash/signature when configured.
- A remote network cannot read local resources merely by referencing them.
- Revoked trust no longer satisfies authorization.
- Synchronization detects divergent revisions instead of overwriting.

### 4.6 Storage and mapping breadth

**Problem.** Storage adapters are read-only. The object adapter is reference-only.
Only SQL and object-reference mapping providers ship. HTTP and filesystem sources
are represented but not executable by default.

**Required behavior.**

- Extend `StorageAdapter` with capability-aware write operations:
  - write, delete, and atomic replace;
  - optional range reads and conditional writes;
  - explicit capability flags so callers can fail before attempting an
    unsupported operation.
- Provide or document adapters for:
  - POSIX filesystems (current);
  - S3-compatible object stores;
  - NFS/SMB mounts where the host exposes them;
  - Azure Blob and GCS in a separate integration layer.
- Add lookup providers for `HttpSource` and `FilesystemSource`, or remove those
  variants from the advertised API until providers exist.
- Improve mapping execution:
  - pagination and result limits;
  - batching across collection members;
  - retries with bounded backoff;
  - caching with explicit invalidation;
  - partial-failure reporting per target;
  - type coercion and schema/field validation;
  - write-back or synchronization policy where supported;
  - credential resolution through a host credential provider, never RDF
    literals.
- Keep provider-specific clients outside the core catalog crate unless they can
  be feature-gated without expanding the default dependency surface.

**Acceptance criteria.**

- A caller can ask whether an adapter supports writes before calling `write`.
- Unsupported storage operations fail explicitly and do not mutate catalog
  metadata.
- HTTP and filesystem mappings either work through shipped providers or are not
  presented as supported sources.
- A collection lookup reports which targets succeeded and which failed.

### 4.7 Operational concerns

**Problem.** The catalog has no pagination, indexed search, audit trail, or
concurrency behavior at the service layer. `CatalogDocument::write` is not
atomic.

**Required behavior.**

- Add paginated and filtered listing for catalogs, datasets, resources,
  collections, and mappings.
- Define stable sort orders and cursor or offset semantics.
- Add optional indexes for:
  - resource → replica;
  - dataset → resource;
  - principal → permission;
  - catalog → catalog reference.
- Make catalog file writes atomic: write to a temporary file, fsync, then rename.
- Add structured tracing and metrics for resolution, adapter I/O, mapping
  lookups, policy decisions, and validation.
- Document concurrency guarantees for each store backend.
- Add an audit sink that can be wired to the host’s logging or event system.

**Acceptance criteria.**

- Large catalogs can be browsed without loading every entity into memory.
- A failed catalog write leaves the previous file intact.
- Access decisions and data reads are observable without logging secrets.
- Concurrency behavior is documented per backend rather than implied.

## 5. Suggested sequencing

1. **Data correctness:** end-to-end read, replica selection, hash verification,
   and a basic write path.
2. **Lifecycle and validation:** update/delete, revisions, change sets,
   optimistic concurrency, and SHACL validation.
3. **Authorization boundary:** metadata guards, mutation guards, query gateway,
   verified identity handoff, and audit.
4. **Federation:** remote fetch, import, trust evaluation, and synchronization.
5. **Breadth and operations:** additional adapters/providers, pagination,
   indexing, and atomic writes.

Authorization work must not be deferred past the first public mutation and query
APIs. Adding those APIs before defining the boundary would create a second,
unchecked access path.

## 6. Cross-cutting invariants

- The RDF graph remains authoritative; indexes and materialized views are
  rebuildable.
- A resource identity is independent of replicas and providers.
- Policy denial happens before storage I/O or external provider calls.
- Integrity failures fail closed.
- Reference-only storage never silently returns bytes.
- Remote references do not imply trust or authorization.
- Catalog revisions are immutable; the current pointer is mutable.
- Validation and authorization errors are distinguishable.
- Disabling policy evaluation is explicit and never implicit in a failed lookup.

## 7. Open design decisions

1. **Replica selection defaults.** Should `Backup` replicas be readable by
   default, and should role outrank locality?
2. **Hash algorithm.** Standardize on SHA-256 for interoperability or BLAKE3 for
   performance, while accepting both in stored values?
3. **Revision storage.** Store each revision as a named graph, a separate
   catalog file, or an external content-addressed object?
4. **Authorization granularity.** Enforce at resource, dataset, catalog, and
   graph boundaries, or only at resource/dataset plus a query gateway?
5. **Identity handoff.** Require a host-provided verified identity object rather
   than an `Id` on the request, and how should service accounts be represented?
6. **Write semantics.** Are catalog resources mutable by default, or must a
   write create a new resource/version unless explicitly marked mutable?
7. **Remote fetch.** Which schemes are in scope for the first federation
   delivery: HTTPS only, HTTPS plus S3, or a pluggable transport trait?
8. **Provider packaging.** Ship HTTP/filesystem providers in the core crate or
   feature-gated integration crates?

## 8. Non-goals for this pending work

- OWL reasoning for runtime authorization.
- A globally shared RDF store.
- Storing credentials or secrets as RDF literals.
- Treating physical storage location as ownership.
- Requiring all adapters or providers to ship in the default build.

## 9. Definition of done

The pending work is complete when:

- one catalog API call can read verified bytes through a selected replica;
- catalog updates and deletions are safe, revisioned, and conflict-aware;
- every public catalog access path enforces or explicitly bypasses policy;
- catalogs can be validated against declared shapes before trusted use;
- remote catalogs can be referenced, imported, or materialized with trust and
  integrity checks;
- storage and mapping capabilities are discoverable and fail explicitly when
  unsupported; and
- the operational behavior of writes, listings, and concurrency is documented
  and tested.
