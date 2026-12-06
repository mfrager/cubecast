//! Authorization over catalog RDF relationships.
//!
//! [`PolicyEvaluator`] evaluates [`AccessPolicy`] entities, their
//! [`Permission`] grants, identity membership, [`Capability`] delegations, and
//! ownership. It never mutates the catalog and does not use OWL reasoning:
//! every decision follows explicit `se:` triples.
//!
//! # Decision order
//!
//! 1. An applicable **deny** policy wins.
//! 2. Ownership grants access when owner access is enabled (the default).
//! 3. An applicable **allow** policy whose grantee is the principal, its group,
//!    its organization, or the requesting application grants access.
//! 4. A delegated capability grants access when its issuer is trusted, it is
//!    signed, unexpired, and covers the action and resource.
//! 5. Everything else is denied.
//!
//! Conditions are exact-match assertions. The evaluator supplies `action`,
//! `resource`, `principal`, `application`, and `network`; callers may add more
//! with [`AccessRequest::with_attribute`]. A condition with no matching
//! attribute fails.
//!
//! Capability signatures are references: this module checks that a signature is
//! present and that the issuer is explicitly trusted, but does not verify the
//! signature cryptographically. A host that requires verification should check
//! capabilities before delegating to this evaluator or treat trusted issuers as
//! a signature-verification boundary.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::rdf::RdfStore;

use crate::entity::EntityNode;
use crate::model::{
    AccessEffect, AccessPolicy, Capability, Collection, Group, Organization, Permission, User,
};
use crate::vocab;

/// The action used by resource resolution and mapping lookups.
pub const READ_ACTION: &str = "read";

/// One authorization question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessRequest {
    /// Authenticated principal, if any.
    pub principal: Option<Id>,
    /// Application acting on behalf of the principal, if any.
    pub application: Option<Id>,
    /// Network the request arrived from, if known.
    pub network: Option<Id>,
    /// Requested action, for example `read` or `write`.
    pub action: String,
    /// Target resource.
    pub resource: Id,
    /// Additional exact-match conditions.
    pub attributes: BTreeMap<String, String>,
}

impl AccessRequest {
    /// Creates a request for an authenticated principal.
    #[must_use]
    pub fn new(principal: Id, action: impl Into<String>, resource: Id) -> Self {
        Self {
            principal: Some(principal),
            application: None,
            network: None,
            action: action.into(),
            resource,
            attributes: BTreeMap::new(),
        }
    }

    /// Creates an unauthenticated request.
    ///
    /// An unauthenticated request can never match a policy grantee or an owner;
    /// it can only be allowed by a policy that uses no principal (not possible
    /// with the current model) or by disabling evaluation.
    #[must_use]
    pub fn anonymous(action: impl Into<String>, resource: Id) -> Self {
        Self {
            principal: None,
            application: None,
            network: None,
            action: action.into(),
            resource,
            attributes: BTreeMap::new(),
        }
    }

    /// Sets the application identity.
    #[must_use]
    pub fn with_application(mut self, application: Id) -> Self {
        self.application = Some(application);
        self
    }

    /// Sets the network identity.
    #[must_use]
    pub fn with_network(mut self, network: Id) -> Self {
        self.network = Some(network);
        self
    }

    /// Adds an exact-match attribute for policy conditions.
    #[must_use]
    pub fn with_attribute(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.insert(name.into(), value.into());
        self
    }

    fn normalized_action(&self) -> String {
        self.action.trim().to_ascii_lowercase()
    }
}

/// The result of evaluating one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessDecision {
    /// Whether access is allowed.
    pub allowed: bool,
    /// Human-readable explanation.
    pub reason: String,
    /// Policies that participated in the decision.
    pub matched_policies: Vec<Id>,
    /// Capabilities that participated in the decision.
    pub capabilities: Vec<Id>,
    /// Principal, application, groups, and organizations considered.
    pub effective_principals: Vec<Id>,
}

impl AccessDecision {
    pub(crate) fn allow(reason: impl Into<String>) -> Self {
        Self {
            allowed: true,
            reason: reason.into(),
            matched_policies: Vec::new(),
            capabilities: Vec::new(),
            effective_principals: Vec::new(),
        }
    }

    pub(crate) fn deny(reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            reason: reason.into(),
            matched_policies: Vec::new(),
            capabilities: Vec::new(),
            effective_principals: Vec::new(),
        }
    }

    /// Whether the decision allows the request.
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        self.allowed
    }

    fn with_principals(mut self, principals: &BTreeSet<Id>) -> Self {
        self.effective_principals = principals.iter().cloned().collect();
        self
    }
}

/// Evaluates catalog policies against explicit RDF relationships.
#[derive(Clone)]
pub struct PolicyEvaluator {
    store: Arc<dyn RdfStore>,
    trusted_issuers: BTreeSet<Id>,
    owner_access: bool,
}

impl PolicyEvaluator {
    /// Creates an evaluator over a store.
    ///
    /// No capability issuer is trusted until [`PolicyEvaluator::trust_issuer`]
    /// is called.
    #[must_use]
    pub fn new(store: Arc<dyn RdfStore>) -> Self {
        Self {
            store,
            trusted_issuers: BTreeSet::new(),
            owner_access: true,
        }
    }

    /// Enables or disables implicit owner access.
    #[must_use]
    pub fn with_owner_access(mut self, enabled: bool) -> Self {
        self.owner_access = enabled;
        self
    }

    /// Whether ownership grants access unless explicitly denied.
    #[must_use]
    pub fn owner_access(&self) -> bool {
        self.owner_access
    }

    /// Trusts a capability issuer.
    pub fn trust_issuer(&mut self, issuer: Id) {
        self.trusted_issuers.insert(issuer);
    }

    /// Trusts a capability issuer in a builder chain.
    #[must_use]
    pub fn with_trusted_issuer(mut self, issuer: Id) -> Self {
        self.trust_issuer(issuer);
        self
    }

    /// Trusted capability issuers.
    #[must_use]
    pub fn trusted_issuers(&self) -> &BTreeSet<Id> {
        &self.trusted_issuers
    }

    /// Evaluates a request at the current time.
    ///
    /// # Errors
    ///
    /// Propagates malformed entities and storage failures.
    pub fn evaluate(&self, request: &AccessRequest) -> Result<AccessDecision> {
        self.evaluate_at(request, Utc::now())
    }

    /// Evaluates a request at a supplied time, for deterministic expiry tests.
    ///
    /// # Errors
    ///
    /// Propagates malformed entities and storage failures.
    pub fn evaluate_at(
        &self,
        request: &AccessRequest,
        now: DateTime<Utc>,
    ) -> Result<AccessDecision> {
        let action = request.normalized_action();
        let scope = self.scope(&request.resource)?;
        let principals = self.effective_principals(request)?;
        let policies = self.policies()?;
        let mut matched = Vec::new();

        // Explicit denial always wins, including over ownership and
        // capabilities.
        for policy in &policies {
            if !self.policy_applies(policy, &scope)
                || !principals.contains(&policy.grantee)
                || !conditions_match(&policy.conditions, request, &action)
            {
                continue;
            }
            if !self.policy_grants(policy, &action, &scope)? {
                continue;
            }
            if policy.effect == AccessEffect::Deny {
                matched.push(policy.id.clone());
                let mut decision =
                    AccessDecision::deny(format!("explicitly denied by policy {}", policy.id))
                        .with_principals(&principals);
                decision.matched_policies = matched;
                return Ok(decision);
            }
            matched.push(policy.id.clone());
        }

        if !matched.is_empty() {
            let mut decision =
                AccessDecision::allow(format!("allowed by {} policy grant(s)", matched.len()))
                    .with_principals(&principals);
            decision.matched_policies = matched;
            return Ok(decision);
        }

        if self.owner_access
            && request
                .principal
                .as_ref()
                .is_some_and(|principal| scope.owners.contains(principal))
        {
            return Ok(AccessDecision::allow(format!(
                "{} owns {}",
                request
                    .principal
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                request.resource
            ))
            .with_principals(&principals));
        }

        let mut via_capabilities = Vec::new();
        for capability in self.capabilities()? {
            if !self.capability_applies(&capability, &principals, &action, &scope, now) {
                continue;
            }
            via_capabilities.push(capability.id);
        }
        if !via_capabilities.is_empty() {
            let mut decision = AccessDecision::allow(format!(
                "allowed by {} delegated capability(ies)",
                via_capabilities.len()
            ))
            .with_principals(&principals);
            decision.capabilities = via_capabilities;
            return Ok(decision);
        }

        let reason = if request.principal.is_none() {
            "no authenticated principal was supplied"
        } else {
            "no applicable allow policy or capability grants access"
        };
        Ok(AccessDecision::deny(reason).with_principals(&principals))
    }

    fn policies(&self) -> Result<Vec<AccessPolicy>> {
        EntityNode::list(self.store.as_ref(), &vocab::ACCESS_POLICY_CLASS)?
            .iter()
            .map(AccessPolicy::try_from)
            .collect()
    }

    fn capabilities(&self) -> Result<Vec<Capability>> {
        EntityNode::list(self.store.as_ref(), &vocab::CAPABILITY)?
            .iter()
            .map(Capability::try_from)
            .collect()
    }

    fn policy_applies(&self, policy: &AccessPolicy, scope: &TargetScope) -> bool {
        scope.explicit_policies.contains(&policy.id)
            || policy
                .applies_to
                .iter()
                .any(|target| scope.ids.contains(target))
    }

    fn policy_grants(
        &self,
        policy: &AccessPolicy,
        action: &str,
        scope: &TargetScope,
    ) -> Result<bool> {
        for grant in &policy.grants {
            let permission = match EntityNode::read(self.store.as_ref(), grant) {
                Ok(node) => Some(Permission::try_from(&node)?),
                Err(Error::NotFound { .. }) => None,
                Err(error) => return Err(error),
            };
            match permission {
                Some(permission) => {
                    if permission.action.trim().eq_ignore_ascii_case(action)
                        && permission
                            .resource
                            .as_ref()
                            .is_none_or(|resource| scope.ids.contains(resource))
                    {
                        return Ok(true);
                    }
                }
                // A policy may grant a permission IRI without defining the
                // Permission entity, as in the design document's examples.
                None if grant.local_name().eq_ignore_ascii_case(action) => return Ok(true),
                None => {}
            }
        }
        Ok(false)
    }

    fn capability_applies(
        &self,
        capability: &Capability,
        principals: &BTreeSet<Id>,
        action: &str,
        scope: &TargetScope,
        now: DateTime<Utc>,
    ) -> bool {
        self.trusted_issuers.contains(&capability.issuer)
            && capability
                .signature
                .as_deref()
                .is_some_and(|signature| !signature.trim().is_empty())
            && capability.expires.is_none_or(|expires| expires > now)
            && principals.contains(&capability.subject)
            && capability
                .actions
                .iter()
                .any(|allowed| allowed.trim().eq_ignore_ascii_case(action))
            && capability
                .resources
                .iter()
                .any(|resource| scope.ids.contains(resource))
    }

    /// Target, its dataset, collection, catalog, inherited policies, and owners.
    fn scope(&self, resource: &Id) -> Result<TargetScope> {
        let mut scope = TargetScope::default();
        let mut queue = VecDeque::from([resource.clone()]);
        let mut containers = Vec::new();

        if let Ok(node) = EntityNode::read(self.store.as_ref(), resource) {
            if node.class == *vocab::RESOURCE {
                containers = self.collections_containing(resource)?;
            }
        }
        queue.extend(containers);

        while let Some(current) = queue.pop_front() {
            if !scope.ids.insert(current.clone()) {
                continue;
            }
            let Some(node) = self.read_optional(&current)? else {
                continue;
            };
            match &node.class {
                class if class == &*vocab::RESOURCE => {
                    if let Some(dataset) = node.iri(&vocab::BELONGS_TO_DATASET) {
                        queue.push_back(dataset.clone());
                    }
                    if let Some(catalog) = node.iri(&vocab::TARGET_CATALOG) {
                        queue.push_back(catalog.clone());
                    }
                }
                class if class == &*vocab::DATASET => {
                    scope
                        .explicit_policies
                        .extend(node.iris(&vocab::HAS_POLICY).into_iter().cloned());
                    if let Some(catalog) = node.iri(&vocab::TARGET_CATALOG) {
                        queue.push_back(catalog.clone());
                    }
                    if let Some(owner) = node.iri(&vocab::OWNER) {
                        scope.owners.insert(owner.clone());
                    }
                }
                class if class == &*vocab::COLLECTION => {
                    if let Some(dataset) = node.iri(&vocab::BELONGS_TO_DATASET) {
                        queue.push_back(dataset.clone());
                    }
                }
                class if class == &*vocab::CATALOG => {
                    if let Some(policy) = node.iri(&vocab::ACCESS_POLICY) {
                        scope.explicit_policies.insert(policy.clone());
                    }
                    for owner in [&vocab::OWNER, &vocab::ADMINISTRATOR] {
                        if let Some(principal) = node.iri(owner) {
                            scope.owners.insert(principal.clone());
                        }
                    }
                }
                _ => {}
            }
        }

        // A policy bound directly to a dataset is inherited by its resources.
        for dataset in scope.ids.iter().cloned().collect::<Vec<_>>() {
            let Some(node) = self.read_optional(&dataset)? else {
                continue;
            };
            if node.class == *vocab::DATASET {
                scope
                    .explicit_policies
                    .extend(node.iris(&vocab::HAS_POLICY).into_iter().cloned());
                if let Some(owner) = node.iri(&vocab::OWNER) {
                    scope.owners.insert(owner.clone());
                }
            }
        }
        Ok(scope)
    }

    fn collections_containing(&self, resource: &Id) -> Result<Vec<Id>> {
        let mut collections = Vec::new();
        for node in EntityNode::list(self.store.as_ref(), &vocab::COLLECTION)? {
            let collection = Collection::try_from(&node)?;
            if collection.members.contains(resource) {
                collections.push(collection.id);
            }
        }
        Ok(collections)
    }

    fn read_optional(&self, id: &Id) -> Result<Option<EntityNode>> {
        match EntityNode::read(self.store.as_ref(), id) {
            Ok(node) => Ok(Some(node)),
            Err(Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn effective_principals(&self, request: &AccessRequest) -> Result<BTreeSet<Id>> {
        let mut principals = BTreeSet::new();
        if let Some(principal) = &request.principal {
            principals.insert(principal.clone());
            if let Ok(node) = EntityNode::read(self.store.as_ref(), principal) {
                if let Ok(user) = User::try_from(&node) {
                    principals.extend(user.member_of);
                }
            }
        }
        if let Some(application) = &request.application {
            principals.insert(application.clone());
        }

        let groups: Vec<Group> = EntityNode::list(self.store.as_ref(), &vocab::GROUP)?
            .iter()
            .map(Group::try_from)
            .collect::<Result<_>>()?;
        let organizations: Vec<Organization> =
            EntityNode::list(self.store.as_ref(), &vocab::ORGANIZATION)?
                .iter()
                .map(Organization::try_from)
                .collect::<Result<_>>()?;

        let mut changed = true;
        while changed {
            changed = false;
            for group in &groups {
                if group
                    .members
                    .iter()
                    .any(|member| principals.contains(member))
                {
                    changed |= principals.insert(group.id.clone());
                    if let Some(organization) = &group.belongs_to {
                        changed |= principals.insert(organization.clone());
                    }
                }
                if principals.contains(&group.id) {
                    if let Some(organization) = &group.belongs_to {
                        changed |= principals.insert(organization.clone());
                    }
                }
            }
            for organization in &organizations {
                if organization
                    .members
                    .iter()
                    .any(|member| principals.contains(member))
                {
                    changed |= principals.insert(organization.id.clone());
                }
            }
        }
        Ok(principals)
    }
}

#[derive(Default)]
struct TargetScope {
    ids: BTreeSet<Id>,
    explicit_policies: BTreeSet<Id>,
    owners: BTreeSet<Id>,
}

fn conditions_match(
    conditions: &BTreeMap<String, String>,
    request: &AccessRequest,
    action: &str,
) -> bool {
    if conditions.is_empty() {
        return true;
    }
    let mut context = request.attributes.clone();
    context.insert("action".to_owned(), action.to_owned());
    context.insert("resource".to_owned(), request.resource.to_string());
    if let Some(principal) = &request.principal {
        context.insert("principal".to_owned(), principal.to_string());
    }
    if let Some(application) = &request.application {
        context.insert("application".to_owned(), application.to_string());
    }
    if let Some(network) = &request.network {
        context.insert("network".to_owned(), network.to_string());
    }
    conditions
        .iter()
        .all(|(name, expected)| context.get(name).is_some_and(|value| value == expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::Entity;
    use crate::model::{
        AccessEffect, AccessPolicy, Capability, Dataset, Group, Permission, Resource, User,
    };
    use ontology_core::model::GraphName;
    use ontology_rdf::OxigraphStore;

    fn id(value: &str) -> Id {
        Id::new(value).unwrap()
    }

    fn fixture() -> (Arc<OxigraphStore>, PolicyEvaluator) {
        let store = Arc::new(OxigraphStore::in_memory().unwrap());
        let graph = GraphName::Iri(vocab::default_data_graph());
        let dataset = Dataset::new(id("urn:dataset:customers"), "customers")
            .with_resource(id("urn:resource:customer-1"));
        let mut resource = Resource::new(id("urn:resource:customer-1"), "customer-1.json");
        resource.dataset = Some(id("urn:dataset:customers"));
        let user = User::new(id("urn:user:alice"), "alice");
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
            applies_to: vec![id("urn:dataset:customers")],
            grants: vec![id("urn:permission:read")],
            grantee: id("urn:group:analysts"),
            effect: AccessEffect::Allow,
            conditions: BTreeMap::new(),
        };
        for entity in [
            dataset.to_quads(&graph).unwrap(),
            resource.to_quads(&graph).unwrap(),
            user.to_quads(&graph).unwrap(),
            group.to_quads(&graph).unwrap(),
            permission.to_quads(&graph).unwrap(),
            policy.to_quads(&graph).unwrap(),
        ] {
            store.insert(&entity).unwrap();
        }
        let evaluator = PolicyEvaluator::new(store.clone());
        (store, evaluator)
    }

    #[test]
    fn group_membership_allows_a_dataset_policy() {
        let (_, evaluator) = fixture();
        let request =
            AccessRequest::new(id("urn:user:alice"), "read", id("urn:resource:customer-1"));
        let decision = evaluator.evaluate(&request).unwrap();
        assert!(decision.allowed, "{}", decision.reason);
        assert_eq!(decision.matched_policies, vec![id("urn:policy:analysts")]);
    }

    #[test]
    fn design_style_policy_defaults_to_allow_and_reads_the_grant_local_name() {
        let store = Arc::new(OxigraphStore::in_memory().unwrap());
        let graph = GraphName::Iri(vocab::default_data_graph());
        let dataset = Dataset::new(id("urn:dataset:customers"), "customers")
            .with_resource(id("urn:resource:customer-1"));
        let mut resource = Resource::new(id("urn:resource:customer-1"), "customer-1.json");
        resource.dataset = Some(id("urn:dataset:customers"));
        store.insert(&dataset.to_quads(&graph).unwrap()).unwrap();
        store.insert(&resource.to_quads(&graph).unwrap()).unwrap();
        let policy = EntityNode::new(id("urn:policy:design"), vocab::ACCESS_POLICY_CLASS.clone())
            .with_iris(&vocab::APPLIES_TO, [id("urn:dataset:customers")])
            .with_iris(&vocab::GRANTS, [id("urn:permission:read")])
            .with_iri(&vocab::GRANTEE, id("urn:user:alice"));
        store.insert(&policy.to_quads(&graph).unwrap()).unwrap();

        let evaluator = PolicyEvaluator::new(store);
        let request =
            AccessRequest::new(id("urn:user:alice"), "read", id("urn:resource:customer-1"));
        let decision = evaluator.evaluate(&request).unwrap();
        assert!(decision.allowed, "{}", decision.reason);
    }

    #[test]
    fn unrelated_principal_is_denied() {
        let (_, evaluator) = fixture();
        let request = AccessRequest::new(id("urn:user:bob"), "read", id("urn:resource:customer-1"));
        let decision = evaluator.evaluate(&request).unwrap();
        assert!(!decision.allowed);
    }

    #[test]
    fn explicit_deny_wins() {
        let (store, evaluator) = fixture();
        let graph = GraphName::Iri(vocab::default_data_graph());
        let deny = AccessPolicy {
            id: id("urn:policy:deny-alice"),
            applies_to: vec![id("urn:resource:customer-1")],
            grants: vec![id("urn:permission:read")],
            grantee: id("urn:user:alice"),
            effect: AccessEffect::Deny,
            conditions: BTreeMap::new(),
        };
        store.insert(&deny.to_quads(&graph).unwrap()).unwrap();
        let request =
            AccessRequest::new(id("urn:user:alice"), "read", id("urn:resource:customer-1"));
        assert!(!evaluator.evaluate(&request).unwrap().allowed);
    }

    #[test]
    fn condition_must_match_the_request() {
        let (store, evaluator) = fixture();
        let graph = GraphName::Iri(vocab::default_data_graph());
        let mut policy: AccessPolicy = AccessPolicy::try_from(
            &EntityNode::read(store.as_ref(), &id("urn:policy:analysts")).unwrap(),
        )
        .unwrap();
        policy
            .conditions
            .insert("network".to_owned(), "urn:network:internal".to_owned());
        store.insert(&policy.to_quads(&graph).unwrap()).unwrap();
        let request =
            AccessRequest::new(id("urn:user:alice"), "read", id("urn:resource:customer-1"))
                .with_network(id("urn:network:internal"));
        assert!(evaluator.evaluate(&request).unwrap().allowed);
        let external = request.with_network(id("urn:network:external"));
        assert!(!evaluator.evaluate(&external).unwrap().allowed);
    }

    #[test]
    fn trusted_signed_capability_grants_access() {
        let (store, mut evaluator) = fixture();
        evaluator.trust_issuer(id("urn:user:admin"));
        let graph = GraphName::Iri(vocab::default_data_graph());
        let capability = Capability {
            id: id("urn:capability:bob"),
            issuer: id("urn:user:admin"),
            subject: id("urn:user:bob"),
            actions: vec!["read".to_owned()],
            resources: vec![id("urn:resource:customer-1")],
            expires: None,
            signature: Some("urn:signature:1".to_owned()),
        };
        store.insert(&capability.to_quads(&graph).unwrap()).unwrap();
        let request = AccessRequest::new(id("urn:user:bob"), "read", id("urn:resource:customer-1"));
        let decision = evaluator.evaluate(&request).unwrap();
        assert!(decision.allowed, "{}", decision.reason);
        assert_eq!(decision.capabilities, vec![id("urn:capability:bob")]);
    }

    #[test]
    fn owner_access_can_be_disabled() {
        let (store, _) = fixture();
        let graph = GraphName::Iri(vocab::default_data_graph());
        let mut dataset = Dataset::new(id("urn:dataset:owned"), "owned");
        dataset.owner = Some(id("urn:user:alice"));
        store.insert(&dataset.to_quads(&graph).unwrap()).unwrap();
        let request = AccessRequest::new(id("urn:user:alice"), "write", id("urn:dataset:owned"));
        let evaluator = PolicyEvaluator::new(store.clone());
        assert!(evaluator.evaluate(&request).unwrap().allowed);
        let evaluator = evaluator.with_owner_access(false);
        assert!(!evaluator.evaluate(&request).unwrap().allowed);
    }
}
