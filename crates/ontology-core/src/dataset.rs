//! Dataset layout (Phase 2: design §6.3).
//!
//! A dataset is a logical collection, not a physical directory. It references
//! member graphs, member resources (URI prefixes), owning and permitted
//! contextual associations, ontology and index bindings, plus provenance and
//! version. Datasets never nest; cross-dataset relations travel through
//! [`crate::org::ContextualAssociation`], never containment.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;
use crate::model::GraphName;

/// A logical collection of resources (§6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dataset {
    /// Dataset resource IRI.
    pub id: Id,
    /// Human title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Member named graphs (reserved or dataset-scoped).
    #[serde(default)]
    pub member_graphs: Vec<Id>,
    /// Member resources by URI prefix (e.g. `https://example.org/research/`).
    #[serde(default)]
    pub member_prefixes: Vec<String>,
    /// Owning and permitted contextual association IRIs.
    #[serde(default)]
    pub associations: Vec<Id>,
    /// Bound ontology IRIs.
    #[serde(default)]
    pub ontology_refs: Vec<Id>,
    /// Bound index IRIs.
    #[serde(default)]
    pub index_refs: Vec<Id>,
    /// Monotonic version label (e.g. `1`, `2026-05-01`).
    #[serde(default = "default_version")]
    pub version: String,
}

fn default_version() -> String {
    "1".to_owned()
}

impl Dataset {
    /// Creates a dataset with no members yet (validation deferred to
    /// [`Dataset::validate`], so builders can assemble it incrementally).
    #[must_use]
    pub fn new(id: Id) -> Self {
        Self {
            id,
            title: None,
            member_graphs: Vec::new(),
            member_prefixes: Vec::new(),
            associations: Vec::new(),
            ontology_refs: Vec::new(),
            index_refs: Vec::new(),
            version: default_version(),
        }
    }

    /// Validates the descriptor shape.
    ///
    /// Requires at least one membership signal (a member graph, a URI prefix,
    /// or an association); rejects blank prefixes/versions and duplicate
    /// member graphs. All IRIs are validated at construction ([`Id`]).
    pub fn validate(&self) -> Result<()> {
        if self.member_graphs.is_empty()
            && self.member_prefixes.is_empty()
            && self.associations.is_empty()
        {
            return Err(Error::validation(
                "dataset must reference at least one member graph, URI prefix, or association",
            ));
        }
        if self.version.trim().is_empty() {
            return Err(Error::validation("dataset version must not be empty"));
        }
        for prefix in &self.member_prefixes {
            if prefix.trim().is_empty() {
                return Err(Error::validation("dataset member prefix must not be empty"));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for graph in &self.member_graphs {
            if !seen.insert(graph.as_str()) {
                return Err(Error::validation(format!(
                    "dataset lists graph {} twice",
                    graph.as_str()
                )));
            }
        }
        Ok(())
    }

    /// Member graphs as [`GraphName`] values for storage calls.
    #[must_use]
    pub fn member_graph_names(&self) -> Vec<GraphName> {
        self.member_graphs
            .iter()
            .map(|graph| GraphName::Iri(graph.clone()))
            .collect()
    }

    /// Returns whether `graph` is a member graph of this dataset.
    #[must_use]
    pub fn contains_graph(&self, graph: &Id) -> bool {
        self.member_graphs.iter().any(|member| member == graph)
    }

    /// Returns whether `iri` falls under a member URI prefix.
    #[must_use]
    pub fn contains_iri(&self, iri: &Id) -> bool {
        self.member_prefixes
            .iter()
            .any(|prefix| iri.as_str().starts_with(prefix.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dataset() -> Dataset {
        let mut dataset =
            Dataset::new(Id::new("urn:example:dataset:research").expect("dataset IRI"));
        dataset
            .member_graphs
            .push(Id::new("urn:onto:data:asserted").expect("graph IRI"));
        dataset
            .member_prefixes
            .push("https://example.org/research/".to_owned());
        dataset
    }

    #[test]
    fn valid_dataset_passes() {
        assert!(dataset().validate().is_ok());
    }

    #[test]
    fn empty_dataset_is_rejected() {
        let empty = Dataset::new(Id::new("urn:example:dataset:empty").expect("dataset IRI"));
        assert!(empty.validate().is_err());
    }

    #[test]
    fn duplicate_graphs_are_rejected() {
        let mut dataset = dataset();
        dataset
            .member_graphs
            .push(Id::new("urn:onto:data:asserted").expect("graph IRI"));
        assert!(dataset.validate().is_err());
    }

    #[test]
    fn membership_checks() {
        let dataset = dataset();
        assert!(dataset.contains_graph(&Id::new("urn:onto:data:asserted").expect("graph IRI")));
        assert!(!dataset.contains_graph(&Id::new("urn:onto:data:staging").expect("graph IRI")));
        assert!(
            dataset.contains_iri(&Id::new("https://example.org/research/paper-1").expect("iri"))
        );
        assert!(!dataset.contains_iri(&Id::new("https://example.org/other").expect("iri")));
    }
}
