//! Graph naming conventions.
//!
//! The system separates classes of information into reserved named graphs so
//! asserted data is never silently overwritten by inferred or derived data.

use crate::error::{Error, Result};
use crate::id::Id;
use crate::namespace::{DATA, SYSTEM};

/// The reserved graph families defined by the system design.
///
/// Variants are additive only: existing IRIs never change (Phase 2, §5.1).
/// The six GraphRAG additions quarantine execution state away from
/// authoritative knowledge: candidates live in [`GraphKind::Staging`],
/// never in [`GraphKind::Asserted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GraphKind {
    /// Internal OWL schema describing managed resources.
    Schema,
    /// Managed SKOS ConceptSchemes.
    Taxonomy,
    /// Imported external ontologies.
    External,
    /// Explicit instance statements.
    Asserted,
    /// Automatically inferred statements.
    Inferred,
    /// Taxonomy classification results.
    Classification,
    /// Source and derivation metadata.
    Provenance,
    /// Contextual resources: workspaces, applications, projects,
    /// associations, environments, frames, resolved snapshots (§§3-4).
    Context,
    /// Quarantined candidates: extractions, vocabulary/taxonomy/ontology
    /// proposals, mappings awaiting validation and commit (§§10-13).
    Staging,
    /// Index projection descriptors (vectors stay in dedicated indexes).
    Index,
    /// Queries, plans, evidence sets, verification reports.
    Evidence,
    /// Pipelines, transformations, systems, bindings, runs, artifacts,
    /// lineage edges.
    Runs,
    /// Scenarios, corpora, evaluation reports (use deferred to a future plan).
    Eval,
}

impl GraphKind {
    /// Every reserved graph, in design-document order.
    pub const ALL: [Self; 13] = [
        Self::Schema,
        Self::Taxonomy,
        Self::External,
        Self::Asserted,
        Self::Inferred,
        Self::Classification,
        Self::Provenance,
        Self::Context,
        Self::Staging,
        Self::Index,
        Self::Evidence,
        Self::Runs,
        Self::Eval,
    ];

    /// The local graph name (`schema`, `asserted`, …).
    #[must_use]
    pub const fn local_name(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::Taxonomy => "taxonomy",
            Self::External => "external",
            Self::Asserted => "asserted",
            Self::Inferred => "inferred",
            Self::Classification => "classification",
            Self::Provenance => "provenance",
            Self::Context => "context",
            Self::Staging => "staging",
            Self::Index => "index",
            Self::Evidence => "evidence",
            Self::Runs => "runs",
            Self::Eval => "eval",
        }
    }

    /// The absolute graph IRI (`urn:onto:system:schema`, `urn:onto:data:asserted`, …).
    #[must_use]
    pub const fn iri_str(self) -> &'static str {
        match self {
            Self::Schema => "urn:onto:system:schema",
            Self::Taxonomy => "urn:onto:system:taxonomy",
            Self::External => "urn:onto:system:external",
            Self::Asserted => "urn:onto:data:asserted",
            Self::Inferred => "urn:onto:data:inferred",
            Self::Classification => "urn:onto:data:classification",
            Self::Provenance => "urn:onto:data:provenance",
            Self::Context => "urn:onto:system:context",
            Self::Staging => "urn:onto:data:staging",
            Self::Index => "urn:onto:system:index",
            Self::Evidence => "urn:onto:data:evidence",
            Self::Runs => "urn:onto:system:runs",
            Self::Eval => "urn:onto:system:eval",
        }
    }

    /// Returns the graph IRI as an [`Id`].
    ///
    /// # Panics
    ///
    /// Panics only if a constant in this module is not a valid IRI; a unit test
    /// covers every variant.
    #[must_use]
    pub fn iri(self) -> Id {
        Id::new(self.iri_str()).expect("reserved graph IRIs are valid")
    }

    /// Looks up the kind from its graph IRI.
    #[must_use]
    pub fn from_iri_str(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.iri_str() == value)
    }

    /// Looks up the kind from a graph identifier.
    #[must_use]
    pub fn from_iri(value: &Id) -> Option<Self> {
        Self::from_iri_str(value.as_str())
    }

    /// Whether the graph belongs to the `system:` namespace.
    #[must_use]
    pub fn is_system(self) -> bool {
        self.iri_str().starts_with(SYSTEM)
    }

    /// Whether the graph belongs to the `data:` namespace.
    #[must_use]
    pub fn is_data(self) -> bool {
        self.iri_str().starts_with(DATA)
    }

    /// Whether the graph holds quarantined candidates (never authoritative).
    ///
    /// Quad-discipline (§5.2): candidate extractions and unvalidated proposals
    /// live in [`GraphKind::Staging`] until an explicit validated commit moves
    /// them to authoritative graphs. Readers must scope authoritative queries
    /// with `GRAPH <…>` and never union the staging graph implicitly.
    #[must_use]
    pub fn is_quarantine(self) -> bool {
        matches!(self, Self::Staging)
    }

    /// Whether the graph holds derived (inferred or classified) statements.
    ///
    /// Derived facts are never mixed silently with asserted facts (§5.2).
    #[must_use]
    pub fn is_derived(self) -> bool {
        matches!(self, Self::Inferred | Self::Classification)
    }
}

/// Returns the isolated graph IRI for a tenant/workspace/project.
///
/// The reserved graphs keep their names; tenant graphs are placed under
/// `urn:onto:tenant:<tenant>:<kind>`, so one database can host several isolated
/// projects without changing the core conventions.
///
/// # Errors
///
/// Returns [`Error::Validation`] when the tenant name is empty or contains
/// characters that would make the IRI ambiguous.
pub fn tenant_graph(tenant: &str, kind: GraphKind) -> Result<Id> {
    let tenant = tenant.trim();
    if tenant.is_empty() {
        return Err(Error::validation("tenant name must not be empty"));
    }
    if !tenant
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return Err(Error::validation(format!(
            "tenant name {tenant:?} must be alphanumeric, '-' or '_'"
        )));
    }
    Id::new(format!("urn:onto:tenant:{tenant}:{}", kind.local_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reserved_graph_is_a_valid_iri() {
        for kind in GraphKind::ALL {
            let iri = kind.iri();
            assert_eq!(GraphKind::from_iri(&iri), Some(kind));
            assert!(iri.as_str().starts_with("urn:onto:"));
        }
    }

    #[test]
    fn design_graph_names_are_preserved() {
        assert_eq!(GraphKind::Schema.iri_str(), "urn:onto:system:schema");
        assert_eq!(GraphKind::Asserted.iri_str(), "urn:onto:data:asserted");
        assert_eq!(
            GraphKind::Classification.iri_str(),
            "urn:onto:data:classification"
        );
        // Phase 1 additions keep their original IRIs.
        assert_eq!(GraphKind::ALL.len(), 13);
    }

    #[test]
    fn graphrag_additions_resolve_and_classify() {
        for (kind, iri, system) in [
            (GraphKind::Context, "urn:onto:system:context", true),
            (GraphKind::Staging, "urn:onto:data:staging", false),
            (GraphKind::Index, "urn:onto:system:index", true),
            (GraphKind::Evidence, "urn:onto:data:evidence", false),
            (GraphKind::Runs, "urn:onto:system:runs", true),
            (GraphKind::Eval, "urn:onto:system:eval", true),
        ] {
            assert_eq!(kind.iri_str(), iri);
            assert_eq!(GraphKind::from_iri_str(iri), Some(kind));
            assert_eq!(kind.is_system(), system);
            assert_eq!(kind.is_data(), !system);
        }
        assert!(GraphKind::Staging.is_quarantine());
        assert!(!GraphKind::Asserted.is_quarantine());
        assert!(GraphKind::Inferred.is_derived());
        assert!(GraphKind::Classification.is_derived());
        assert!(!GraphKind::Asserted.is_derived());
    }

    #[test]
    fn builds_tenant_graphs() {
        let graph = tenant_graph("acme", GraphKind::Asserted).unwrap();
        assert_eq!(graph.as_str(), "urn:onto:tenant:acme:asserted");
        assert!(tenant_graph("", GraphKind::Asserted).is_err());
        assert!(tenant_graph("a b", GraphKind::Asserted).is_err());
    }
}
