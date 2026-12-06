//! Catalog management: entities, local catalog files, and resource resolution.
//!
//! [`CatalogManager`] is the library entry point for a loaded catalog. It
//! stores entities as RDF and resolves resource replicas through registered
//! [`StorageAdapter`]s.
//!
//! [`LocalCatalogRepository`] loads a top-level Turtle or TriG file and follows
//! local sub-catalog references. Remote (`s3://`, `http(s)://`) references are
//! recorded as unresolved; no network fetch happens.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::model::{GraphName, Quad, Term};
use ontology_core::rdf::RdfStore;
use ontology_rdf::{parse_quads, OxigraphStore, RdfFormat};
use sha2::{Digest, Sha256};

use crate::entity::{Entity, EntityNode};
use crate::model::{
    Catalog, CatalogReference, Collection, Dataset, Replica, ReplicaState, Resource,
    StorageLocation, StorageProvider,
};
use crate::policy::{AccessDecision, AccessRequest, PolicyEvaluator, READ_ACTION};
use crate::storage::{ObjectMetadata, ResolvedLocation, StorageAdapter, StorageRegistry};
use crate::vocab;

/// Maximum sub-catalog depth followed by the local loader.
pub const DEFAULT_MAX_DEPTH: usize = 16;
/// Maximum catalog files loaded from one root.
pub const DEFAULT_MAX_FILES: usize = 256;

/// A manager over an RDF catalog store.
pub struct CatalogManager {
    store: Arc<dyn RdfStore>,
    adapters: StorageRegistry,
    policy: PolicyEvaluator,
    policy_enabled: bool,
    principal: Option<Id>,
    application: Option<Id>,
    network: Option<Id>,
}

impl CatalogManager {
    /// Creates a manager over an existing store.
    #[must_use]
    pub fn new(store: Arc<dyn RdfStore>) -> Self {
        Self {
            policy: PolicyEvaluator::new(store.clone()),
            store,
            adapters: StorageRegistry::new(),
            policy_enabled: true,
            principal: None,
            application: None,
            network: None,
        }
    }

    /// The underlying store.
    #[must_use]
    pub fn store(&self) -> &Arc<dyn RdfStore> {
        &self.store
    }

    /// Registers a storage adapter.
    pub fn register_adapter(&mut self, adapter: Arc<dyn StorageAdapter>) {
        self.adapters.insert(adapter);
    }

    /// Registered storage adapters.
    #[must_use]
    pub fn adapters(&self) -> &StorageRegistry {
        &self.adapters
    }

    /// Whether policy evaluation is enabled.
    ///
    /// It is enabled by default. The default denies resource access when no
    /// principal is authenticated or no policy grants access.
    #[must_use]
    pub fn policy_evaluation_enabled(&self) -> bool {
        self.policy_enabled
    }

    /// Enables or disables policy evaluation.
    ///
    /// Disabling evaluation makes [`CatalogManager::resolve_resource`] and
    /// mapping lookups trusted operations. Use it only for offline catalog
    /// inspection or when authorization is enforced by a surrounding layer.
    pub fn set_policy_evaluation(&mut self, enabled: bool) {
        self.policy_enabled = enabled;
    }

    /// Builder form of [`CatalogManager::set_policy_evaluation`].
    #[must_use]
    pub fn with_policy_evaluation(mut self, enabled: bool) -> Self {
        self.policy_enabled = enabled;
        self
    }

    /// The policy evaluator, including when enforcement is disabled.
    #[must_use]
    pub fn policy_evaluator(&self) -> &PolicyEvaluator {
        &self.policy
    }

    /// Mutable access for configuring trusted capability issuers and owner
    /// access.
    pub fn policy_evaluator_mut(&mut self) -> &mut PolicyEvaluator {
        &mut self.policy
    }

    /// The authenticated principal used for automatic access requests.
    #[must_use]
    pub fn principal(&self) -> Option<&Id> {
        self.principal.as_ref()
    }

    /// Sets the authenticated principal for automatic access requests.
    pub fn set_principal(&mut self, principal: Option<Id>) {
        self.principal = principal;
    }

    /// Builder form of [`CatalogManager::set_principal`].
    #[must_use]
    pub fn with_principal(mut self, principal: Id) -> Self {
        self.principal = Some(principal);
        self
    }

    /// Sets the application identity used for automatic access requests.
    pub fn set_application(&mut self, application: Option<Id>) {
        self.application = application;
    }

    /// Sets the network identity used for automatic access requests.
    pub fn set_network(&mut self, network: Option<Id>) {
        self.network = network;
    }

    /// Builds an access request from the manager's current actor.
    #[must_use]
    pub fn access_request(&self, action: impl Into<String>, resource: Id) -> AccessRequest {
        let mut request = AccessRequest::anonymous(action, resource);
        request.principal = self.principal.clone();
        request.application = self.application.clone();
        request.network = self.network.clone();
        request
    }

    /// Evaluates a request, or allows it when policy evaluation is disabled.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures. A denial is returned as a
    /// decision, not an error; use [`CatalogManager::require_access`] to turn it
    /// into [`Error::AccessDenied`].
    pub fn authorize(&self, request: &AccessRequest) -> Result<AccessDecision> {
        if !self.policy_enabled {
            return Ok(AccessDecision::allow("policy evaluation is disabled"));
        }
        self.policy.evaluate(request)
    }

    /// Evaluates a request and returns [`Error::AccessDenied`] on denial.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AccessDenied`] when the policy evaluator denies the
    /// request, and propagates storage or decoding failures.
    pub fn require_access(&self, request: &AccessRequest) -> Result<AccessDecision> {
        let decision = self.authorize(request)?;
        if decision.allowed {
            return Ok(decision);
        }
        Err(Error::AccessDenied {
            principal: request.principal.as_ref().map(ToString::to_string),
            action: request.action.clone(),
            resource: request.resource.to_string(),
            reason: decision.reason,
        })
    }

    /// Inserts an entity into the manager's default data graph.
    ///
    /// # Errors
    ///
    /// Propagates storage failures.
    pub fn insert<E: Entity>(&self, entity: &E) -> Result<()> {
        let graph = GraphName::Iri(vocab::default_data_graph());
        self.insert_in(&graph, entity)
    }

    /// Inserts an entity into one graph.
    ///
    /// # Errors
    ///
    /// Propagates encoding and storage failures.
    pub fn insert_in<E: Entity>(&self, graph: &GraphName, entity: &E) -> Result<()> {
        self.insert_node(graph, &entity.to_node())
    }

    /// Inserts a generic node into one graph.
    ///
    /// # Errors
    ///
    /// Propagates encoding and storage failures.
    pub fn insert_node(&self, graph: &GraphName, node: &EntityNode) -> Result<()> {
        let quads = node.to_quads(graph)?;
        self.store.insert(&quads)
    }

    /// Reads one entity as a generic node.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the entity is absent.
    pub fn node(&self, id: &Id) -> Result<EntityNode> {
        EntityNode::read(self.store.as_ref(), id)
    }

    /// Reads and decodes one entity.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the entity is absent and
    /// [`Error::Validation`] when it has the wrong class or a missing field.
    pub fn entity<T>(&self, id: &Id) -> Result<T>
    where
        for<'a> T: TryFrom<&'a EntityNode, Error = Error>,
    {
        let node = self.node(id)?;
        T::try_from(&node)
    }

    /// Lists and decodes every entity of `class`.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn entities<T>(&self, class: &Id) -> Result<Vec<T>>
    where
        for<'a> T: TryFrom<&'a EntityNode, Error = Error>,
    {
        EntityNode::list(self.store.as_ref(), class)?
            .iter()
            .map(T::try_from)
            .collect()
    }

    /// Every catalog.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn catalogs(&self) -> Result<Vec<Catalog>> {
        self.entities(&vocab::CATALOG)
    }

    /// Every dataset.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn datasets(&self) -> Result<Vec<Dataset>> {
        self.entities(&vocab::DATASET)
    }

    /// Every resource.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn resources(&self) -> Result<Vec<Resource>> {
        self.entities(&vocab::RESOURCE)
    }

    /// Every collection.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn collections(&self) -> Result<Vec<Collection>> {
        self.entities(&vocab::COLLECTION)
    }

    /// Every replica.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn replicas(&self) -> Result<Vec<Replica>> {
        self.entities(&vocab::REPLICA)
    }

    /// Every storage location.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn storage_locations(&self) -> Result<Vec<StorageLocation>> {
        self.entities(&vocab::STORAGE_LOCATION)
    }

    /// Every storage provider.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn storage_providers(&self) -> Result<Vec<StorageProvider>> {
        self.entities(&vocab::STORAGE_PROVIDER)
    }

    /// Returns the members of a collection.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the collection is absent.
    pub fn collection_members(&self, collection: &Id) -> Result<Vec<Id>> {
        Ok(self.entity::<Collection>(collection)?.members)
    }

    /// Resolves a resource, its dataset, and all of its replicas.
    ///
    /// Replicas whose storage provider has no registered adapter are returned
    /// with `resolved: None` and an explanation; they do not fail the whole
    /// resolution.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the resource is absent and
    /// [`Error::AccessDenied`] when the manager's principal is not allowed to
    /// read it.
    pub fn resolve_resource(&self, resource: &Id) -> Result<ResolvedResource> {
        let request = self.access_request(READ_ACTION, resource.clone());
        self.resolve_resource_for(&request)
    }

    /// Resolves a resource after evaluating an explicit access request.
    ///
    /// The request's resource is resolved; the request may name any action,
    /// principal, application, network, or condition attributes. Policy
    /// evaluation uses the evaluator configured on this manager.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AccessDenied`] when the request is denied, and
    /// [`Error::NotFound`] when the resource is absent.
    pub fn resolve_resource_for(&self, request: &AccessRequest) -> Result<ResolvedResource> {
        self.require_access(request)?;
        self.resolve_resource_unchecked(&request.resource)
    }

    fn resolve_resource_unchecked(&self, resource: &Id) -> Result<ResolvedResource> {
        let resource = self.entity::<Resource>(resource)?;
        let dataset = match &resource.dataset {
            Some(id) => Some(self.entity::<Dataset>(id)?),
            None => None,
        };
        let mut replicas = Vec::with_capacity(resource.replicas.len());
        for replica_id in &resource.replicas {
            let replica = self.entity::<Replica>(replica_id)?;
            replicas.push(self.resolve_replica_unchecked(&replica)?);
        }
        Ok(ResolvedResource {
            resource,
            dataset,
            replicas,
        })
    }

    /// Resolves one replica through its storage location and provider.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the replica, location, or provider is
    /// absent, and [`Error::AccessDenied`] when read access to its resource is
    /// denied.
    pub fn resolve_replica(&self, replica: &Id) -> Result<ResolvedReplica> {
        let replica = self.entity::<Replica>(replica)?;
        let request = self.access_request(READ_ACTION, replica.resource.clone());
        self.require_access(&request)?;
        self.resolve_replica_unchecked(&replica)
    }

    fn resolve_replica_unchecked(&self, replica: &Replica) -> Result<ResolvedReplica> {
        let replica = replica.clone();
        let location = self.entity::<StorageLocation>(&replica.location)?;
        let provider = self.entity::<StorageProvider>(&location.provider)?;
        let Some(adapter) = self.adapters.get(&provider.id) else {
            let provider_id = provider.id.clone();
            return Ok(ResolvedReplica {
                replica,
                location,
                provider,
                resolved: None,
                object: None,
                reference_only: true,
                reachable: false,
                error: Some(format!(
                    "no storage adapter is registered for provider {provider_id}"
                )),
            });
        };

        let locator = combine_locator(&location.locator, &replica.locator);
        let resolved = adapter.resolve(&locator)?;
        if adapter.describe().capabilities.reference_only {
            return Ok(ResolvedReplica {
                replica,
                location,
                provider,
                resolved: Some(resolved),
                object: None,
                reference_only: true,
                reachable: false,
                error: None,
            });
        }
        match adapter.stat(&locator) {
            Ok(object) => {
                let reachable = replica.state == ReplicaState::Available;
                Ok(ResolvedReplica {
                    replica,
                    location,
                    provider,
                    resolved: Some(resolved),
                    object: Some(object),
                    reference_only: false,
                    reachable,
                    error: None,
                })
            }
            Err(error) => Ok(ResolvedReplica {
                replica,
                location,
                provider,
                resolved: Some(resolved),
                object: None,
                reference_only: false,
                reachable: false,
                error: Some(error.to_string()),
            }),
        }
    }
}

/// Deterministic join of a storage-location root and a replica locator.
///
/// A replica locator that is already absolute (`/`, `file:`, or `s3://`) wins.
#[must_use]
pub fn combine_locator(location: &str, replica: &str) -> String {
    let replica = replica.trim();
    if replica.starts_with('/')
        || replica.starts_with("file:")
        || replica.starts_with("s3://")
        || replica.starts_with("http://")
        || replica.starts_with("https://")
    {
        return replica.to_owned();
    }
    let location = location.trim();
    if location.is_empty() {
        return replica.to_owned();
    }
    format!(
        "{}/{}",
        location.trim_end_matches('/'),
        replica.trim_start_matches('/')
    )
}

/// A resource and its physical replicas.
#[derive(Debug, Clone)]
pub struct ResolvedResource {
    /// Logical resource.
    pub resource: Resource,
    /// Owning dataset, when present in the catalog.
    pub dataset: Option<Dataset>,
    /// Physical replicas.
    pub replicas: Vec<ResolvedReplica>,
}

impl ResolvedResource {
    /// Returns replicas that were verified through a non-reference adapter.
    #[must_use]
    pub fn readable_replicas(&self) -> Vec<&ResolvedReplica> {
        self.replicas
            .iter()
            .filter(|replica| replica.object.is_some() && !replica.reference_only)
            .collect()
    }
}

/// One resolved replica.
#[derive(Debug, Clone)]
pub struct ResolvedReplica {
    /// Replica entity.
    pub replica: Replica,
    /// Storage location entity.
    pub location: StorageLocation,
    /// Storage provider entity.
    pub provider: StorageProvider,
    /// Canonical location, when an adapter resolved it.
    pub resolved: Option<ResolvedLocation>,
    /// Object metadata, for adapters that perform I/O.
    pub object: Option<ObjectMetadata>,
    /// Whether the adapter only references the bytes.
    pub reference_only: bool,
    /// Whether the object was found and the replica is marked available.
    pub reachable: bool,
    /// Resolution or stat failure, if any.
    pub error: Option<String>,
}

/// A catalog document ready to be written as Turtle or TriG.
///
/// The document is independent of a store: build it, write it, and load it
/// later through [`LocalCatalogRepository`].
pub struct CatalogDocument {
    /// Catalog entry point.
    pub catalog: Catalog,
    nodes: BTreeMap<Id, EntityNode>,
}

impl CatalogDocument {
    /// Creates a document around one catalog.
    #[must_use]
    pub fn new(catalog: Catalog) -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(catalog.id.clone(), catalog.to_node());
        Self { catalog, nodes }
    }

    /// Adds an entity.
    pub fn add<E: Entity>(&mut self, entity: &E) -> &mut Self {
        self.nodes.insert(entity.id().clone(), entity.to_node());
        self
    }

    /// Adds a generic node.
    pub fn add_node(&mut self, node: EntityNode) -> &mut Self {
        self.nodes.insert(node.id.clone(), node);
        self
    }

    /// Adds a reference and registers the target in the catalog's `hasCatalog`.
    pub fn add_reference(&mut self, reference: CatalogReference) -> &mut Self {
        if !self.catalog.catalogs.contains(&reference.catalog) {
            self.catalog.catalogs.push(reference.catalog.clone());
        }
        self.nodes.insert(reference.id.clone(), reference.to_node());
        self
    }

    /// Nodes in the document.
    #[must_use]
    pub fn nodes(&self) -> Vec<&EntityNode> {
        self.nodes.values().collect()
    }

    /// The catalog's graph: its declared graph, or one derived from its IRI.
    #[must_use]
    pub fn graph(&self) -> Id {
        self.catalog
            .graph
            .clone()
            .unwrap_or_else(|| vocab::catalog_graph(&self.catalog.id))
    }

    /// All statements, in the catalog graph.
    ///
    /// # Errors
    ///
    /// Propagates encoding failures.
    pub fn to_quads(&self) -> Result<Vec<Quad>> {
        let graph = GraphName::Iri(self.graph());
        let mut catalog = self.catalog.clone();
        catalog.graph.get_or_insert_with(|| self.graph());
        let mut quads = catalog.to_node().to_quads(&graph)?;
        for node in self.nodes.values() {
            if node.id == self.catalog.id {
                continue;
            }
            quads.extend(node.to_quads(&graph)?);
        }
        Ok(quads)
    }

    /// Serializes the document as Turtle.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Serialization`] when the store cannot be created or
    /// serialized.
    pub fn to_turtle(&self) -> Result<String> {
        let store = OxigraphStore::in_memory()?;
        let quads = self.to_quads()?;
        let default = GraphName::Default;
        let quads: Vec<Quad> = quads
            .into_iter()
            .map(|quad| Quad {
                graph: default.clone(),
                ..quad
            })
            .collect();
        store.insert(&quads)?;
        store.dump_graph_to_string(&default, RdfFormat::Turtle)
    }

    /// Serializes the document as TriG, preserving the catalog graph.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Serialization`] when serialization fails.
    pub fn to_trig(&self) -> Result<String> {
        let store = OxigraphStore::in_memory()?;
        store.insert(&self.to_quads()?)?;
        store.dump_to_string(RdfFormat::TriG)
    }

    /// Writes the document to a local path, choosing Turtle or TriG from the
    /// extension.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] for an unsupported extension and
    /// [`Error::Io`] when the file cannot be written.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let content = match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("ttl" | "turtle") => self.to_turtle()?,
            Some("trig") => self.to_trig()?,
            _ => {
                return Err(Error::validation(format!(
                    "catalog file {} must end in .ttl, .turtle, or .trig",
                    path.display()
                )));
            }
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
        Ok(())
    }
}

/// One file loaded by the local repository.
#[derive(Debug, Clone)]
pub struct LoadedFile {
    /// Canonical path.
    pub path: PathBuf,
    /// Catalogs declared in the file.
    pub catalogs: Vec<Id>,
    /// Number of parsed quads.
    pub quads: usize,
}

/// A reference the local loader did not follow.
#[derive(Debug, Clone)]
pub struct UnresolvedReference {
    /// Catalog that declared the reference.
    pub catalog: Id,
    /// Referenced catalog.
    pub target: Id,
    /// Declared location.
    pub location: Option<String>,
    /// Why it was not followed.
    pub reason: String,
}

/// The result of loading a top-level catalog.
#[derive(Debug, Clone)]
pub struct CatalogLoadReport {
    /// Root catalog.
    pub root: Id,
    /// Files loaded, root first.
    pub files: Vec<LoadedFile>,
    /// References left unresolved.
    pub unresolved: Vec<UnresolvedReference>,
}

/// Loads local catalog files and follows local sub-catalog references.
///
/// A repository is confined to its root directory: every referenced file must
/// resolve inside it, symlinks are canonicalized, and cycles are skipped.
pub struct LocalCatalogRepository {
    root: PathBuf,
    max_depth: usize,
    max_files: usize,
}

impl LocalCatalogRepository {
    /// Creates a repository rooted at a directory.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] when the root is missing and
    /// [`Error::Validation`] when it is not a directory.
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root.as_ref()).map_err(|error| Error::Io {
            detail: format!(
                "could not open catalog root {}: {error}",
                root.as_ref().display()
            ),
        })?;
        if !root.is_dir() {
            return Err(Error::validation(format!(
                "catalog root {} is not a directory",
                root.display()
            )));
        }
        Ok(Self {
            root,
            max_depth: DEFAULT_MAX_DEPTH,
            max_files: DEFAULT_MAX_FILES,
        })
    }

    /// Overrides the maximum sub-catalog depth.
    #[must_use]
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth.max(1);
        self
    }

    /// Overrides the maximum number of loaded files.
    #[must_use]
    pub fn with_max_files(mut self, max_files: usize) -> Self {
        self.max_files = max_files.max(1);
        self
    }

    /// Root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Loads a top-level catalog file and its local sub-catalogs.
    ///
    /// Remote references are reported in [`CatalogLoadReport::unresolved`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] for unreadable files, [`Error::Parse`] for invalid
    /// RDF, [`Error::Validation`] for a root outside the repository or an
    /// ambiguous root, and [`Error::Limit`] when configured limits are exceeded.
    pub fn load(&self, root_file: impl AsRef<Path>) -> Result<(CatalogManager, CatalogLoadReport)> {
        let store = OxigraphStore::in_memory()?;
        let report = self.load_into(&store, root_file)?;
        let manager = CatalogManager::new(Arc::new(store));
        Ok((manager, report))
    }

    /// Loads catalog files into an existing store.
    ///
    /// Identifiers and graphs are preserved, so this can add a catalog to a
    /// persistent manager. Loading the same file twice is idempotent at the
    /// quad level.
    ///
    /// # Errors
    ///
    /// Propagates the same failures as [`LocalCatalogRepository::load`].
    pub fn load_into(
        &self,
        store: &dyn RdfStore,
        root_file: impl AsRef<Path>,
    ) -> Result<CatalogLoadReport> {
        let root_file = self.canonical_file(root_file.as_ref())?;
        let mut loaded = Vec::new();
        let mut unresolved = Vec::new();
        let mut visited = HashSet::new();
        let mut queue = VecDeque::from([(root_file.clone(), 0_usize)]);
        let mut root_catalogs = None;

        while let Some((path, depth)) = queue.pop_front() {
            if !visited.insert(path.clone()) {
                continue;
            }
            if loaded.len() >= self.max_files {
                return Err(Error::Limit {
                    limit: self.max_files as u64,
                    actual: loaded.len() as u64 + 1,
                });
            }
            let parsed = parse_catalog_file(&path)?;
            let catalogs = catalog_ids(&parsed.quads);
            if catalogs.is_empty() {
                return Err(Error::validation(format!(
                    "catalog file {} declares no ca:Catalog",
                    path.display()
                )));
            }
            let graph = if catalogs.len() == 1 {
                catalog_graph_for(&parsed.quads, &catalogs[0])
            } else {
                file_graph(&path)
            };
            let quads = assign_graph(parsed.quads, &graph);
            store.insert(&quads)?;
            // Normalise design-document subclass declarations (for example
            // `a cat:RootCatalog`) so typed lookups still find the catalog.
            let type_quads: Vec<Quad> = catalogs
                .iter()
                .map(|catalog| Quad {
                    subject: Term::Iri(catalog.clone()),
                    predicate: vocab::RDF_TYPE_ID.clone(),
                    object: Term::Iri(vocab::CATALOG.clone()),
                    graph: GraphName::Iri(graph.clone()),
                })
                .collect();
            store.insert(&type_quads)?;
            if root_catalogs.is_none() {
                root_catalogs = Some(catalogs.clone());
            }
            loaded.push(LoadedFile {
                path: path.clone(),
                catalogs: catalogs.clone(),
                quads: quads.len(),
            });

            for (reference, source, target) in references(&quads) {
                let Some(location) = reference else {
                    unresolved.push(UnresolvedReference {
                        catalog: source,
                        target,
                        location: None,
                        reason: "no ca:location is declared".to_owned(),
                    });
                    continue;
                };
                if let Some(scheme) = remote_scheme(&location) {
                    unresolved.push(UnresolvedReference {
                        catalog: source,
                        target,
                        location: Some(location),
                        reason: format!(
                            "{scheme} catalog references are recorded but not fetched by the local loader"
                        ),
                    });
                    continue;
                }
                if depth + 1 > self.max_depth {
                    return Err(Error::Limit {
                        limit: self.max_depth as u64,
                        actual: depth as u64 + 1,
                    });
                }
                let next = self.resolve_local(&path, &location)?;
                if !visited.contains(&next) {
                    queue.push_back((next, depth + 1));
                }
            }
        }

        let mut root_catalogs = root_catalogs.unwrap_or_default();
        root_catalogs.sort();
        root_catalogs.dedup();
        let root = if root_catalogs.len() == 1 {
            root_catalogs.remove(0)
        } else {
            let mut roots = Vec::new();
            for catalog in &root_catalogs {
                if let Ok(node) = EntityNode::read(store, catalog) {
                    if let Ok(value) = Catalog::try_from(&node) {
                        if value.kind == crate::model::CatalogKind::Root {
                            roots.push(catalog.clone());
                        }
                    }
                }
            }
            if roots.len() == 1 {
                roots.remove(0)
            } else {
                return Err(Error::validation(format!(
                    "the top-level catalog file must declare exactly one catalog, or one catalog of kind root; found {}",
                    root_catalogs.len()
                )));
            }
        };

        let loaded_ids: HashSet<Id> = loaded
            .iter()
            .flat_map(|file| file.catalogs.iter().cloned())
            .collect();
        unresolved.retain(|entry| !loaded_ids.contains(&entry.target));
        unresolved.sort_by(|left, right| {
            (&left.target, &left.location).cmp(&(&right.target, &right.location))
        });
        unresolved
            .dedup_by(|left, right| left.target == right.target && left.location == right.location);

        Ok(CatalogLoadReport {
            root,
            files: loaded,
            unresolved,
        })
    }

    fn canonical_file(&self, path: &Path) -> Result<PathBuf> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let canonical = fs::canonicalize(&path).map_err(|error| Error::Io {
            detail: format!("could not open catalog file {}: {error}", path.display()),
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(Error::validation(format!(
                "catalog file {} is outside catalog root {}",
                canonical.display(),
                self.root.display()
            )));
        }
        if !canonical.is_file() {
            return Err(Error::validation(format!(
                "catalog path {} is not a file",
                canonical.display()
            )));
        }
        Ok(canonical)
    }

    fn resolve_local(&self, parent: &Path, location: &str) -> Result<PathBuf> {
        let location = location.strip_prefix("file://").unwrap_or(location);
        let path = Path::new(location);
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            parent.parent().unwrap_or(&self.root).join(path)
        };
        self.canonical_file(&joined).map_err(|error| {
            Error::validation(format!(
                "sub-catalog {location:?} referenced by {} could not be loaded: {error}",
                parent.display()
            ))
        })
    }
}

struct ParsedFile {
    quads: Vec<Quad>,
}

fn parse_catalog_file(path: &Path) -> Result<ParsedFile> {
    let data = fs::read(path)?;
    let format = match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("trig") => RdfFormat::TriG,
        Some("nt") => RdfFormat::NTriples,
        Some("nq") => RdfFormat::NQuads,
        _ => RdfFormat::Turtle,
    };
    let base = format!("file://{}", path.display());
    let quads = parse_quads(format, &data, Some(&base))?;
    Ok(ParsedFile { quads })
}

fn class_is_catalog(class: &Id) -> bool {
    class.local_name().ends_with("Catalog")
        && !class.local_name().ends_with("CatalogReference")
        && !class.local_name().ends_with("CatalogRevision")
}

fn catalog_ids(quads: &[Quad]) -> Vec<Id> {
    let mut ids = Vec::new();
    for quad in quads {
        if quad.predicate.as_str() != vocab::RDF_TYPE {
            continue;
        }
        let Term::Iri(class) = &quad.object else {
            continue;
        };
        if !class_is_catalog(class) {
            continue;
        }
        if let Some(subject) = quad.subject.as_iri() {
            ids.push(subject.clone());
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

fn catalog_graph_for(quads: &[Quad], catalog: &Id) -> Id {
    for quad in quads {
        if quad.subject.as_iri() != Some(catalog) {
            continue;
        }
        if quad.predicate.as_str() == vocab::GRAPH.as_str() {
            if let Term::Iri(graph) = &quad.object {
                return graph.clone();
            }
        }
    }
    vocab::catalog_graph(catalog)
}

fn graph_type(quads: &[Quad], subject: &Id) -> Option<Id> {
    quads.iter().find_map(|quad| {
        (quad.predicate.as_str() == vocab::RDF_TYPE && quad.subject.as_iri() == Some(subject))
            .then(|| match &quad.object {
                Term::Iri(class) => Some(class.clone()),
                _ => None,
            })
            .flatten()
    })
}

fn file_graph(path: &Path) -> Id {
    let mut hasher = Sha256::new();
    hasher.update(path.display().to_string().as_bytes());
    let digest = hasher.finalize();
    vocab::iri(
        "urn:onto:catalog:graph:file:",
        &digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    )
}

fn assign_graph(quads: Vec<Quad>, graph: &Id) -> Vec<Quad> {
    let graph = GraphName::Iri(graph.clone());
    quads
        .into_iter()
        .map(|quad| {
            if matches!(quad.graph, GraphName::Default) {
                Quad {
                    graph: graph.clone(),
                    ..quad
                }
            } else {
                quad
            }
        })
        .collect()
}

fn remote_scheme(location: &str) -> Option<&'static str> {
    if location.starts_with("s3://") {
        Some("s3")
    } else if location.starts_with("http://") || location.starts_with("https://") {
        Some("http")
    } else {
        None
    }
}

/// Returns `(location, target)` for every referenced catalog.
///
/// The location comes from a `ca:CatalogReference` when one exists, otherwise
/// from `ca:location` on the referenced catalog itself. `None` means the
/// reference is declared without a usable location.
fn references(quads: &[Quad]) -> Vec<(Option<String>, Id, Id)> {
    let mut locations: BTreeMap<Id, String> = BTreeMap::new();
    for quad in quads {
        if quad.predicate.as_str() != vocab::LOCATION.as_str() {
            continue;
        }
        let (Some(subject), Term::Literal(literal)) = (quad.subject.as_iri(), &quad.object) else {
            continue;
        };
        locations.insert(subject.clone(), literal.value.clone());
    }

    // Explicit reference entities win over a bare `ca:location` on the target.
    let mut explicit: BTreeMap<Id, (Id, String)> = BTreeMap::new();
    for quad in quads {
        if quad.predicate.as_str() != vocab::TARGET_CATALOG.as_str() {
            continue;
        }
        let (Some(subject), Term::Iri(target)) = (quad.subject.as_iri(), &quad.object) else {
            continue;
        };
        if !graph_type(quads, subject)
            .is_some_and(|class| class.local_name().ends_with("CatalogReference"))
        {
            continue;
        }
        if let Some(location) = locations.get(subject) {
            explicit.insert(target.clone(), (subject.clone(), location.clone()));
        }
    }

    let mut result = Vec::new();
    let mut declared = HashSet::new();
    for quad in quads {
        if quad.predicate.as_str() != vocab::HAS_CATALOG.as_str() {
            continue;
        }
        let Term::Iri(target) = &quad.object else {
            continue;
        };
        let Some(source) = quad.subject.as_iri() else {
            continue;
        };
        declared.insert(target.clone());
        let location = explicit
            .get(target)
            .map(|(_, location)| location.clone())
            .or_else(|| locations.get(target).cloned());
        result.push((location, source.clone(), target.clone()));
    }
    for (target, (source, location)) in explicit {
        if !declared.contains(&target) {
            result.push((Some(location), source, target));
        }
    }
    result
}

/// Loads a top-level catalog file with an in-memory store.
///
/// # Errors
///
/// Propagates repository and parse failures.
pub fn load_local(root_file: impl AsRef<Path>) -> Result<(CatalogManager, CatalogLoadReport)> {
    let root_file = root_file.as_ref();
    let parent = root_file.parent().unwrap_or_else(|| Path::new("."));
    LocalCatalogRepository::new(parent)?.load(root_file)
}
