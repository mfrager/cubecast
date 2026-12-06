//! Generic RDF entity plumbing shared by every cataloged type.
//!
//! Catalog entities are described as a node with one class and a set of
//! predicate/value pairs. That keeps the typed model and the RDF
//! representation in step: a type implements [`Entity`] once, and the same
//! node can be written to a store, serialized into a catalog file, or read
//! back generically.

use std::fmt;

use chrono::{DateTime, Utc};
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::model::{GraphName, Literal, Quad, QuadPattern, Term};
use ontology_core::rdf::RdfStore;
use serde::{Deserialize, Serialize};

use crate::vocab;

/// A property value in an [`EntityNode`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PropertyValue {
    /// A link to another entity.
    Iri {
        /// Target IRI.
        value: Id,
    },
    /// An untyped string literal.
    Text {
        /// Lexical value.
        value: String,
    },
    /// A literal with an explicit datatype.
    Typed {
        /// Lexical value.
        value: String,
        /// Datatype IRI.
        datatype: Id,
    },
    /// An integer literal.
    Integer {
        /// Numeric value.
        value: i64,
    },
    /// A boolean literal.
    Boolean {
        /// Boolean value.
        value: bool,
    },
    /// A UTC timestamp.
    DateTime {
        /// Timestamp value.
        value: DateTime<Utc>,
    },
}

impl PropertyValue {
    /// Returns the IRI value, if this is an IRI.
    #[must_use]
    pub fn as_iri(&self) -> Option<&Id> {
        match self {
            Self::Iri { value } => Some(value),
            _ => None,
        }
    }

    /// Returns the string form of the value, whatever its variant.
    #[must_use]
    pub fn as_text(&self) -> String {
        match self {
            Self::Iri { value } => value.to_string(),
            Self::Text { value } | Self::Typed { value, .. } => value.clone(),
            Self::Integer { value } => value.to_string(),
            Self::Boolean { value } => value.to_string(),
            Self::DateTime { value } => value.to_rfc3339(),
        }
    }

    fn as_term(&self) -> Result<Term> {
        Ok(match self {
            Self::Iri { value } => Term::Iri(value.clone()),
            Self::Text { value } => Term::Literal(Literal::simple(value.clone())),
            Self::Typed { value, datatype } => {
                Term::Literal(Literal::typed(value.clone(), datatype.clone()))
            }
            Self::Integer { value } => {
                Term::Literal(Literal::typed(value.to_string(), xsd("integer")))
            }
            Self::Boolean { value } => {
                Term::Literal(Literal::typed(value.to_string(), xsd("boolean")))
            }
            Self::DateTime { value } => {
                Term::Literal(Literal::typed(value.to_rfc3339(), xsd("dateTime")))
            }
        })
    }

    fn from_term(term: &Term) -> Self {
        match term {
            Term::Iri(id) => Self::Iri { value: id.clone() },
            Term::BlankNode(id) => Self::Text {
                value: format!("_:{id}"),
            },
            Term::Literal(literal) => {
                let Some(datatype) = &literal.datatype else {
                    return Self::Text {
                        value: literal.value.clone(),
                    };
                };
                match datatype.as_str() {
                    "http://www.w3.org/2001/XMLSchema#integer"
                    | "http://www.w3.org/2001/XMLSchema#int"
                    | "http://www.w3.org/2001/XMLSchema#long" => {
                        literal.value.parse::<i64>().map_or_else(
                            |_| Self::Text {
                                value: literal.value.clone(),
                            },
                            |value| Self::Integer { value },
                        )
                    }
                    "http://www.w3.org/2001/XMLSchema#boolean" => match literal.value.as_str() {
                        "true" | "1" => Self::Boolean { value: true },
                        "false" | "0" => Self::Boolean { value: false },
                        _ => Self::Text {
                            value: literal.value.clone(),
                        },
                    },
                    "http://www.w3.org/2001/XMLSchema#dateTime" => {
                        DateTime::parse_from_rfc3339(&literal.value).map_or_else(
                            |_| Self::Text {
                                value: literal.value.clone(),
                            },
                            |value| Self::DateTime {
                                value: value.with_timezone(&Utc),
                            },
                        )
                    }
                    _ => Self::Typed {
                        value: literal.value.clone(),
                        datatype: datatype.clone(),
                    },
                }
            }
        }
    }
}

fn xsd(local: &str) -> Id {
    vocab::iri("http://www.w3.org/2001/XMLSchema#", local)
}

/// A generic RDF view of one entity.
///
/// `properties` is a multiset: predicates such as `da:hasResource` may repeat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityNode {
    /// Entity IRI.
    pub id: Id,
    /// `rdf:type` IRI.
    pub class: Id,
    /// Predicate/value pairs.
    pub properties: Vec<(Id, PropertyValue)>,
}

impl EntityNode {
    /// Creates an empty node with a class.
    #[must_use]
    pub fn new(id: Id, class: Id) -> Self {
        Self {
            id,
            class,
            properties: Vec::new(),
        }
    }

    /// Adds a property value.
    #[must_use]
    pub fn with(mut self, predicate: &Id, value: PropertyValue) -> Self {
        self.properties.push((predicate.clone(), value));
        self
    }

    /// Adds an IRI link.
    #[must_use]
    pub fn with_iri(self, predicate: &Id, value: Id) -> Self {
        self.with(predicate, PropertyValue::Iri { value })
    }

    /// Adds several IRI links.
    #[must_use]
    pub fn with_iris(mut self, predicate: &Id, values: impl IntoIterator<Item = Id>) -> Self {
        for value in values {
            self.properties
                .push((predicate.clone(), PropertyValue::Iri { value }));
        }
        self
    }

    /// Adds an untyped string.
    #[must_use]
    pub fn with_text(self, predicate: &Id, value: impl Into<String>) -> Self {
        self.with(
            predicate,
            PropertyValue::Text {
                value: value.into(),
            },
        )
    }

    /// Adds an integer.
    #[must_use]
    pub fn with_integer(self, predicate: &Id, value: i64) -> Self {
        self.with(predicate, PropertyValue::Integer { value })
    }

    /// Adds a boolean.
    #[must_use]
    pub fn with_boolean(self, predicate: &Id, value: bool) -> Self {
        self.with(predicate, PropertyValue::Boolean { value })
    }

    /// Adds a timestamp.
    #[must_use]
    pub fn with_datetime(self, predicate: &Id, value: DateTime<Utc>) -> Self {
        self.with(predicate, PropertyValue::DateTime { value })
    }

    /// Returns every IRI value for a predicate.
    #[must_use]
    pub fn iris(&self, predicate: &Id) -> Vec<&Id> {
        self.properties
            .iter()
            .filter(|(candidate, _)| candidate == predicate)
            .filter_map(|(_, value)| value.as_iri())
            .collect()
    }

    /// Returns the first IRI value for a predicate.
    #[must_use]
    pub fn iri(&self, predicate: &Id) -> Option<&Id> {
        self.iris(predicate).into_iter().next()
    }

    /// Returns the first text value for a predicate.
    #[must_use]
    pub fn text(&self, predicate: &Id) -> Option<&str> {
        self.properties
            .iter()
            .find(|(candidate, _)| candidate == predicate)
            .and_then(|(_, value)| match value {
                PropertyValue::Text { value } => Some(value.as_str()),
                _ => None,
            })
    }

    /// Returns the first integer value for a predicate.
    #[must_use]
    pub fn integer(&self, predicate: &Id) -> Option<i64> {
        self.properties
            .iter()
            .find(|(candidate, _)| candidate == predicate)
            .and_then(|(_, value)| match value {
                PropertyValue::Integer { value } => Some(*value),
                _ => None,
            })
    }

    /// Returns the first boolean value for a predicate.
    #[must_use]
    pub fn boolean(&self, predicate: &Id) -> Option<bool> {
        self.properties
            .iter()
            .find(|(candidate, _)| candidate == predicate)
            .and_then(|(_, value)| match value {
                PropertyValue::Boolean { value } => Some(*value),
                _ => None,
            })
    }

    /// Returns the first timestamp value for a predicate.
    #[must_use]
    pub fn datetime(&self, predicate: &Id) -> Option<DateTime<Utc>> {
        self.properties
            .iter()
            .find(|(candidate, _)| candidate == predicate)
            .and_then(|(_, value)| match value {
                PropertyValue::DateTime { value } => Some(*value),
                _ => None,
            })
    }

    /// Converts the node into quads in `graph`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Validation`] when an identifier was constructed
    /// incorrectly; values themselves are already typed.
    pub fn to_quads(&self, graph: &GraphName) -> Result<Vec<Quad>> {
        let subject = Term::Iri(self.id.clone());
        let mut quads = Vec::with_capacity(self.properties.len() + 1);
        quads.push(Quad {
            subject: subject.clone(),
            predicate: vocab::RDF_TYPE_ID.clone(),
            object: Term::Iri(self.class.clone()),
            graph: graph.clone(),
        });
        for (predicate, value) in &self.properties {
            quads.push(Quad {
                subject: subject.clone(),
                predicate: predicate.clone(),
                object: value.as_term()?,
                graph: graph.clone(),
            });
        }
        Ok(quads)
    }

    /// Reads one entity from any graph in `store`.
    ///
    /// A subject that spans several graphs is merged. Blank-node subjects are
    /// not supported.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the subject has no quads and
    /// [`Error::Storage`] when the store cannot be read.
    pub fn read(store: &dyn RdfStore, id: &Id) -> Result<Self> {
        let quads = store.get(QuadPattern::new().with_subject(Term::Iri(id.clone())))?;
        let mut class = None;
        let mut properties = Vec::new();
        for quad in quads {
            if quad.predicate.as_str() == vocab::RDF_TYPE {
                if let Term::Iri(value) = quad.object {
                    if value != *vocab::ENTITY {
                        class = Some(value);
                    }
                    continue;
                }
            }
            properties.push((quad.predicate, PropertyValue::from_term(&quad.object)));
        }
        let class = class.ok_or_else(|| Error::NotFound {
            kind: "entity",
            id: id.to_string(),
        })?;
        Ok(Self {
            id: id.clone(),
            class,
            properties,
        })
    }

    /// Reads every entity with `rdf:type` `class`.
    ///
    /// # Errors
    ///
    /// Propagates storage failures.
    pub fn list(store: &dyn RdfStore, class: &Id) -> Result<Vec<Self>> {
        let quads = store.get(
            QuadPattern::new()
                .with_predicate(vocab::RDF_TYPE_ID.clone())
                .with_object(Term::Iri(class.clone())),
        )?;
        let mut ids: Vec<Id> = quads
            .into_iter()
            .filter_map(|quad| quad.subject.as_iri().cloned())
            .collect();
        ids.sort();
        ids.dedup();
        ids.iter().map(|id| Self::read(store, id)).collect()
    }
}

/// A typed catalog entity that can be written as RDF.
pub trait Entity {
    /// The entity IRI.
    fn id(&self) -> &Id;

    /// The RDF class.
    fn class(&self) -> Id;

    /// Converts the typed value into a generic node.
    fn to_node(&self) -> EntityNode;

    /// Converts the entity into quads in one graph.
    ///
    /// # Errors
    ///
    /// Propagates conversion failures.
    fn to_quads(&self, graph: &GraphName) -> Result<Vec<Quad>> {
        self.to_node().to_quads(graph)
    }
}

impl fmt::Display for EntityNode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} a {}", self.id, self.class)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ontology_rdf::OxigraphStore;

    #[test]
    fn node_round_trips_through_rdf() {
        let store = OxigraphStore::in_memory().unwrap();
        let node = EntityNode::new(
            Id::new("urn:dataset:customers").unwrap(),
            vocab::DATASET.clone(),
        )
        .with_text(&vocab::RESOURCE_NAME, "customers")
        .with_integer(&vocab::CONTENT_SIZE, 42)
        .with_iri(
            &vocab::HAS_RESOURCE,
            Id::new("urn:resource:customer-123").unwrap(),
        );
        let graph = GraphName::Iri(vocab::default_data_graph());
        store.insert(&node.to_quads(&graph).unwrap()).unwrap();

        let read = EntityNode::read(&store, &node.id).unwrap();
        assert_eq!(read.class, vocab::DATASET.clone());
        assert_eq!(read.text(&vocab::RESOURCE_NAME), Some("customers"));
        assert_eq!(read.integer(&vocab::CONTENT_SIZE), Some(42));
        assert_eq!(read.iris(&vocab::HAS_RESOURCE).len(), 1);
    }
}
