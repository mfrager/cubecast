//! Taxonomy inference with reviewable SKOS proposals (Phase 4: design §12).
//!
//! Hypernym mentions become candidate `is-a` edges with confidence and
//! segment evidence. Proposals validate as DAGs (cycles rejected) and compile
//! to `skos:Concept` / `skos:ConceptScheme` review artifacts. Committing to
//! the taxonomy store stays explicit through the existing `Taxonomy`
//! commands; this service never writes to the store.

use std::collections::BTreeMap;
use std::sync::RwLock;

use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::skos::{Concept, ConceptScheme};
use ontology_core::taxonomy_build::{TaxonomyEdge, TaxonomyProposal};

use crate::extraction_service::hypernym_mentions;

/// Inference service producing reviewable taxonomy proposals.
pub struct TaxonomyBuildService {
    proposals: RwLock<BTreeMap<String, TaxonomyProposal>>,
}

impl Default for TaxonomyBuildService {
    fn default() -> Self {
        Self::new()
    }
}

impl TaxonomyBuildService {
    /// Creates an empty proposal registry.
    #[must_use]
    pub fn new() -> Self {
        Self {
            proposals: RwLock::new(BTreeMap::new()),
        }
    }

    /// Infers candidate edges from hypernym mentions in `text`.
    pub fn infer(&self, segment: Option<Id>, text: &str) -> Result<TaxonomyProposal> {
        let mut edges: Vec<TaxonomyEdge> = hypernym_mentions(text)
            .into_iter()
            .map(|(child, _, parent)| TaxonomyEdge {
                child,
                parent,
                confidence: 0.5,
                evidence: segment.clone().into_iter().collect(),
            })
            .collect();
        edges.sort_by(|a, b| (&a.child, &a.parent).cmp(&(&b.child, &b.parent)));
        edges.dedup_by(|a, b| a.child == b.child && a.parent == b.parent);
        let proposal = TaxonomyProposal {
            id: Id::new(format!(
                "urn:onto:taxonomy-proposal:{}",
                ontology_core::id::OperationId::generate()
            ))
            .expect("generated proposal IRIs are valid"),
            edges,
        };
        proposal.validate()?;
        write(&self.proposals)?.insert(proposal.id.to_string(), proposal.clone());
        Ok(proposal)
    }

    /// Re-checks a stored proposal (DAG validation).
    pub fn check(&self, id: &Id) -> Result<()> {
        read(&self.proposals)?
            .get(id.as_str())
            .ok_or_else(|| Error::NotFound {
                kind: "taxonomy_proposal",
                id: id.to_string(),
            })?
            .validate()
    }

    /// Compiles a stored proposal to SKOS review artifacts (no store writes).
    pub fn compile(
        &self,
        id: &Id,
        scheme: &ConceptScheme,
    ) -> Result<(ConceptScheme, Vec<Concept>)> {
        read(&self.proposals)?
            .get(id.as_str())
            .ok_or_else(|| Error::NotFound {
                kind: "taxonomy_proposal",
                id: id.to_string(),
            })?
            .into_skos(scheme)
    }

    /// Returns one proposal.
    pub fn get(&self, id: &Id) -> Result<TaxonomyProposal> {
        read(&self.proposals)?
            .get(id.as_str())
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "taxonomy_proposal",
                id: id.to_string(),
            })
    }

    /// Lists all proposals.
    pub fn list(&self) -> Result<Vec<TaxonomyProposal>> {
        Ok(read(&self.proposals)?.values().cloned().collect())
    }
}

fn read<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockReadGuard<'_, T>> {
    lock.read().map_err(|_| Error::Storage {
        detail: "taxonomy proposal lock poisoned".to_owned(),
    })
}

fn write<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockWriteGuard<'_, T>> {
    lock.write().map_err(|_| Error::Storage {
        detail: "taxonomy proposal lock poisoned".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inference_produces_reviewable_dag() {
        let service = TaxonomyBuildService::new();
        let proposal = service
            .infer(
                None,
                "Acme is a Manufacturer. Manufacturer is a type of Organization.",
            )
            .expect("infer");
        assert_eq!(proposal.edges.len(), 2);
        service.check(&proposal.id).expect("acyclic");
        let scheme = ConceptScheme::new(Id::new("urn:example:scheme:a").expect("scheme"));
        let (compiled, concepts) = service.compile(&proposal.id, &scheme).expect("compile");
        assert_eq!(concepts.len(), 3);
        assert_eq!(compiled.top_concepts.len(), 1);
    }

    #[test]
    fn cycles_are_rejected_before_storage() {
        let service = TaxonomyBuildService::new();
        let result = service.infer(None, "Acme is a Manufacturer. Manufacturer is a Acme.");
        assert!(result.is_err(), "cycle must fail validation");
        assert!(service.list().expect("list").is_empty());
    }
}
