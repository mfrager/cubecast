//! Taxonomy inference and SKOS proposal compilation (Phase 4: design §12).
//!
//! The builder produces candidate `is-a` hierarchies with confidence and
//! evidence. Proposals compile to `skos:Concept` / `skos:ConceptScheme`
//! candidates for review: committing them to the taxonomy store (via the
//! existing `Taxonomy` commands, Phase 5) is always explicit. Taxonomies may
//! be DAGs (multiple inheritance is legitimate); cycles are rejected.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;
use crate::skos::{Concept, ConceptScheme};

/// One candidate `child is-a parent` edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaxonomyEdge {
    /// Child label.
    pub child: String,
    /// Parent label.
    pub parent: String,
    /// Inference confidence in `0.0..=1.0`.
    pub confidence: f32,
    /// Supporting segment IRIs.
    #[serde(default)]
    pub evidence: Vec<Id>,
}

impl TaxonomyEdge {
    /// Validates labels and confidence shape.
    pub fn validate(&self) -> Result<()> {
        if self.child.trim().is_empty() || self.parent.trim().is_empty() {
            return Err(Error::validation("taxonomy edge labels must not be empty"));
        }
        if !(0.0..=1.0).contains(&self.confidence) {
            return Err(Error::validation(
                "taxonomy edge confidence must be in 0.0..=1.0",
            ));
        }
        if self.child.trim().eq_ignore_ascii_case(self.parent.trim()) {
            return Err(Error::validation(
                "taxonomy edge must not be self-parenting",
            ));
        }
        Ok(())
    }
}

/// A candidate hierarchy for review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaxonomyProposal {
    /// Proposal IRI.
    pub id: Id,
    /// Candidate edges.
    #[serde(default)]
    pub edges: Vec<TaxonomyEdge>,
}

impl TaxonomyProposal {
    /// Validates every edge and rejects cycles (DAGs are fine).
    pub fn validate(&self) -> Result<()> {
        for edge in &self.edges {
            edge.validate()?;
        }
        if let Some(cycle) = find_cycle(&self.edges) {
            return Err(Error::validation(format!(
                "taxonomy proposal contains a cycle: {}",
                cycle.join(" -> ")
            )));
        }
        Ok(())
    }

    /// Compiles the proposal to a SKOS scheme plus one concept per label.
    ///
    /// The output is a review artifact: callers commit it through the
    /// existing taxonomy commands explicitly. Concept IRIs derive
    /// deterministically from the scheme plus the normalized label, so
    /// recompiling the same proposal yields the same concepts.
    pub fn into_skos(&self, scheme: &ConceptScheme) -> Result<(ConceptScheme, Vec<Concept>)> {
        self.validate()?;
        let mut scheme = scheme.clone();
        let mut labels: BTreeSet<String> = BTreeSet::new();
        for edge in &self.edges {
            labels.insert(edge.child.trim().to_owned());
            labels.insert(edge.parent.trim().to_owned());
        }
        let mut ids: BTreeMap<String, Id> = BTreeMap::new();
        for label in &labels {
            ids.insert(
                label.clone(),
                Id::new(format!("{}-{}", scheme.id.as_str(), slug(label)))
                    .map_err(|_| Error::validation(format!("unusable concept label {label:?}")))?,
            );
        }
        let mut children: BTreeMap<Id, Vec<Id>> = BTreeMap::new();
        let mut concepts = Vec::new();
        for label in &labels {
            let id = &ids[label];
            let broader: Vec<Id> = self
                .edges
                .iter()
                .filter(|edge| edge.child.trim() == label)
                .filter_map(|edge| ids.get(edge.parent.trim()).cloned())
                .collect();
            for parent in broader.clone() {
                children.entry(parent).or_default().push(id.clone());
            }
            let mut concept = Concept::new(id.clone())
                .with_scheme(scheme.id.clone())
                .with_pref_label(label, "");
            concept.broader = broader;
            concepts.push(concept);
        }
        for concept in &mut concepts {
            if let Some(narrower) = children.get(&concept.id) {
                let mut derived = narrower.clone();
                derived.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                derived.dedup();
                concept.narrower = derived;
            }
        }
        let mut roots: Vec<Id> = ids
            .values()
            .filter(|id| {
                !self
                    .edges
                    .iter()
                    .any(|edge| ids.get(edge.child.trim()).is_some_and(|child| child == *id))
            })
            .cloned()
            .collect();
        roots.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        scheme.top_concepts = roots;
        Ok((scheme, concepts))
    }
}

fn slug(label: &str) -> String {
    let slug: String = label
        .trim()
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { '-' })
        .collect();
    let mut collapsed = String::with_capacity(slug.len());
    let mut dash = false;
    for ch in slug.chars() {
        if ch == '-' {
            if !dash {
                collapsed.push(ch);
            }
            dash = true;
        } else {
            collapsed.push(ch);
            dash = false;
        }
    }
    collapsed.trim_matches('-').to_owned()
}

/// Returns one cycle path when the edge set is not a DAG.
fn find_cycle(edges: &[TaxonomyEdge]) -> Option<Vec<String>> {
    let mut graph: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in edges {
        graph
            .entry(edge.child.trim().to_lowercase())
            .or_default()
            .push(edge.parent.trim().to_lowercase());
    }
    let mut state: BTreeMap<String, u8> = BTreeMap::new();
    let mut stack: Vec<String> = Vec::new();
    for node in graph.keys().cloned().collect::<Vec<_>>() {
        if let Some(cycle) = visit(&graph, &node, &mut state, &mut stack) {
            return Some(cycle);
        }
    }
    None
}

fn visit(
    graph: &BTreeMap<String, Vec<String>>,
    node: &str,
    state: &mut BTreeMap<String, u8>,
    stack: &mut Vec<String>,
) -> Option<Vec<String>> {
    match state.get(node).copied().unwrap_or(0) {
        2 => return None,
        1 => {
            let start = stack.iter().position(|name| name == node).unwrap_or(0);
            let mut cycle: Vec<String> = stack[start..].to_vec();
            cycle.push(node.to_owned());
            return Some(cycle);
        }
        _ => {}
    }
    state.insert(node.to_owned(), 1);
    stack.push(node.to_owned());
    if let Some(parents) = graph.get(node) {
        for parent in parents {
            if let Some(cycle) = visit(graph, parent, state, stack) {
                return Some(cycle);
            }
        }
    }
    stack.pop();
    state.insert(node.to_owned(), 2);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(child: &str, parent: &str) -> TaxonomyEdge {
        TaxonomyEdge {
            child: child.to_owned(),
            parent: parent.to_owned(),
            confidence: 0.5,
            evidence: Vec::new(),
        }
    }

    fn proposal() -> TaxonomyProposal {
        TaxonomyProposal {
            id: Id::new("urn:example:taxonomy:1").expect("proposal IRI"),
            edges: vec![
                edge("Manufacturer", "Organization"),
                edge("MedicalDeviceManufacturer", "Manufacturer"),
                edge("MedicalDeviceManufacturer", "HealthcareOrganization"),
            ],
        }
    }

    #[test]
    fn dag_with_multiple_inheritance_passes() {
        assert!(proposal().validate().is_ok());
    }

    #[test]
    fn cycles_are_rejected() {
        let mut proposal = proposal();
        proposal
            .edges
            .push(edge("Organization", "MedicalDeviceManufacturer"));
        let error = proposal.validate().expect_err("cycle must fail");
        assert!(error.to_string().contains("cycle"));
    }

    #[test]
    fn skos_compile_is_deterministic_and_reviewable() {
        let scheme = ConceptScheme::new(Id::new("urn:example:scheme:1").expect("scheme"));
        let (compiled, concepts) = proposal().into_skos(&scheme).expect("compile");
        // Four labels, two roots (Organization, HealthcareOrganization).
        assert_eq!(concepts.len(), 4);
        assert_eq!(compiled.top_concepts.len(), 2);
        let child = concepts
            .iter()
            .find(|concept| {
                concept
                    .pref_labels
                    .iter()
                    .any(|label| label.value == "MedicalDeviceManufacturer")
            })
            .expect("child concept");
        assert_eq!(child.broader.len(), 2, "DAG parents preserved");
        // Recompiling yields identical concepts.
        let (_, again) = proposal().into_skos(&scheme).expect("compile");
        assert_eq!(concepts, again);
    }
}
