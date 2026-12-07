//! Organizational dimensions: workspace, application, project (design §4).
//!
//! The three dimensions are independent peers associated through
//! [`ContextualAssociation`] resources, never parent-child containers.
//! `use` changes the environment data point only, never ownership.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;

/// Workspace: organizational or operational scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// Resource IRI.
    pub id: Id,
    /// Human name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Workspace {
    /// Creates a workspace reference.
    pub fn new(id: Id) -> Self {
        Self { id, title: None }
    }
}

/// Application: software system consuming/producing graph data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Application {
    /// Resource IRI.
    pub id: Id,
    /// Human name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Application {
    /// Creates an application reference.
    pub fn new(id: Id) -> Self {
        Self { id, title: None }
    }
}

/// Project: body of work or subject area.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    /// Resource IRI.
    pub id: Id,
    /// Human name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl ProjectRef {
    /// Creates a project reference.
    pub fn new(id: Id) -> Self {
        Self { id, title: None }
    }
}

/// One contextual scope combining independent references (design §4.2).
///
/// Any combination is legal; another consumer may reuse the same project
/// and dataset under a different workspace, subject to permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextualAssociation {
    /// Association resource IRI.
    pub id: Id,
    /// Workspace ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Id>,
    /// Application ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<Id>,
    /// Project ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    /// Dataset ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset: Option<Id>,
    /// Source ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Id>,
    /// Graph ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<Id>,
    /// Semantic context URI, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Id>,
    /// Ontology ref, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ontology: Option<Id>,
}

impl ContextualAssociation {
    /// Creates an association with no dimensions set.
    #[must_use]
    pub fn new(id: Id) -> Self {
        Self {
            id,
            workspace: None,
            application: None,
            project: None,
            dataset: None,
            source: None,
            graph: None,
            context: None,
            ontology: None,
        }
    }

    /// Validates the association: at least one dimension must be set.
    ///
    /// Cubecast never infers ownership from co-presence; validation checks
    /// shape only (all `Id`s are already validated absolute IRIs).
    pub fn validate(&self) -> Result<()> {
        if self.workspace.is_none()
            && self.application.is_none()
            && self.project.is_none()
            && self.dataset.is_none()
            && self.source.is_none()
            && self.graph.is_none()
            && self.context.is_none()
            && self.ontology.is_none()
        {
            return Err(Error::validation(
                "contextual association must reference at least one dimension",
            ));
        }
        Ok(())
    }
}

/// Cubecast contextual ontology namespace.
pub const CC_NAMESPACE: &str = "https://cubecast.dev/ontology/";

/// Well-known `cc:` classes.
pub mod cc {
    /// `cc:Workspace`.
    pub const WORKSPACE: &str = "https://cubecast.dev/ontology/Workspace";
    /// `cc:Application`.
    pub const APPLICATION: &str = "https://cubecast.dev/ontology/Application";
    /// `cc:Project`.
    pub const PROJECT: &str = "https://cubecast.dev/ontology/Project";
    /// `cc:Dataset`.
    pub const DATASET: &str = "https://cubecast.dev/ontology/Dataset";
    /// `cc:Source`.
    pub const SOURCE: &str = "https://cubecast.dev/ontology/Source";
    /// `cc:Context`.
    pub const CONTEXT: &str = "https://cubecast.dev/ontology/Context";
    /// `cc:ContextualAssociation`.
    pub const ASSOCIATION: &str = "https://cubecast.dev/ontology/ContextualAssociation";
    /// `cc:DataPoint`.
    pub const DATA_POINT: &str = "https://cubecast.dev/ontology/DataPoint";
    /// `cc:Environment`.
    pub const ENVIRONMENT: &str = "https://cubecast.dev/ontology/Environment";
    /// `cc:ContextFrame`.
    pub const FRAME: &str = "https://cubecast.dev/ontology/ContextFrame";
    /// `cc:ResolvedContext`.
    pub const RESOLVED: &str = "https://cubecast.dev/ontology/ResolvedContext";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn association_requires_one_dimension() {
        let empty = ContextualAssociation::new(Id::new("urn:example:assoc-1").unwrap());
        assert!(empty.validate().is_err());

        let mut one = ContextualAssociation::new(Id::new("urn:example:assoc-1").unwrap());
        one.project = Some(Id::new("urn:example:project").unwrap());
        one.dataset = Some(Id::new("urn:example:dataset").unwrap());
        assert!(one.validate().is_ok());
    }

    #[test]
    fn dimensions_are_peers_not_containers() {
        // Same project+dataset reused under a different workspace is legal.
        let mut a = ContextualAssociation::new(Id::new("urn:example:a").unwrap());
        a.workspace = Some(Id::new("urn:example:ws-a").unwrap());
        a.project = Some(Id::new("urn:example:proj").unwrap());
        a.dataset = Some(Id::new("urn:example:ds").unwrap());
        let mut b = ContextualAssociation::new(Id::new("urn:example:b").unwrap());
        b.workspace = Some(Id::new("urn:example:ws-b").unwrap());
        b.project = Some(Id::new("urn:example:proj").unwrap());
        b.dataset = Some(Id::new("urn:example:ds").unwrap());
        assert!(a.validate().is_ok());
        assert!(b.validate().is_ok());
        assert_ne!(a.workspace, b.workspace);
        assert_eq!(a.project, b.project);
    }
}
