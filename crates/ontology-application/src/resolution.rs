//! Entity resolution, normalization, and relationship lifecycle (Phase 5:
//! design §§14-15).
//!
//! Resolution never mutates: exact normalized matches return `Existing`,
//! partial matches return `Ambiguous` candidates for review, and unknown
//! forms propose (never create) an identifier. Relationship retirement is an
//! explicit, reported delete; nothing is overwritten silently.

use ontology_core::error::{Error, Result};
use ontology_core::id::{Id, OperationId};
use ontology_core::model::{GraphName, QuadPattern, Resolution, Term};
use ontology_core::vocab::normalize_label;

use crate::instance::InstanceService;

impl InstanceService {
    /// Normalizes a literal for comparison and storage: trimmed with
    /// collapsed internal whitespace. Case is preserved; matching lowercases
    /// through [`normalize_label`].
    #[must_use]
    pub fn normalize_literal(value: &str) -> String {
        value.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Resolves `label` against `candidates` without mutating anything.
    pub fn resolve_candidate(&self, label: &str, candidates: &[Id]) -> Result<Resolution> {
        let wanted = normalize_label(label);
        if wanted.is_empty() {
            return Err(Error::validation("resolution label must not be empty"));
        }
        if candidates.is_empty() {
            return Ok(Resolution::NeedsReview {
                reason: "no candidates supplied".to_owned(),
            });
        }
        let mut ambiguous = Vec::new();
        for candidate in candidates {
            let instance = match self.get_instance(candidate, None) {
                Ok(instance) => instance,
                Err(Error::NotFound { .. }) => continue,
                Err(error) => return Err(error),
            };
            let mut texts = vec![candidate.local_name().to_owned()];
            for (predicate, value) in instance.attribute_texts() {
                let _ = predicate;
                texts.push(value);
            }
            let mut matched = false;
            for text in &texts {
                let normalized = normalize_label(text);
                if normalized == wanted {
                    return Ok(Resolution::Existing {
                        id: candidate.clone(),
                        confidence: 1.0,
                    });
                }
                if is_partial(&wanted, &normalized) && !ambiguous.contains(candidate) {
                    matched = true;
                }
            }
            if matched {
                ambiguous.push(candidate.clone());
            }
        }
        if ambiguous.is_empty() {
            Ok(Resolution::New {
                proposed_id: Id::new(format!("urn:onto:entity:{}", OperationId::generate()))
                    .expect("generated entity IRIs are valid"),
            })
        } else {
            Ok(Resolution::Ambiguous {
                candidates: ambiguous,
            })
        }
    }

    /// Retires relationship statements explicitly, returning the count removed.
    ///
    /// With `graph: None` the default asserted graph applies (mutation
    /// default); pass a graph to retire dataset-scoped statements.
    pub fn retire_relationship(
        &self,
        subject: &Id,
        predicate: &Id,
        object: Option<&Term>,
        graph: Option<&GraphName>,
    ) -> Result<usize> {
        let graph = graph.cloned().unwrap_or_else(Self::default_graph);
        let mut pattern = QuadPattern::new()
            .with_subject(Term::Iri(subject.clone()))
            .with_graph(graph);
        if let Some(object) = object {
            pattern = pattern
                .with_predicate(predicate.clone())
                .with_object(object.clone());
        } else {
            pattern = pattern.with_predicate(predicate.clone());
        }
        let quads = self.store().get(pattern)?;
        let count = quads.len();
        self.store().delete(&quads)?;
        Ok(count)
    }
}

fn is_partial(wanted: &str, candidate: &str) -> bool {
    if candidate.is_empty() {
        return false;
    }
    if candidate.starts_with(wanted) || wanted.starts_with(candidate) {
        return true;
    }
    if wanted.contains(candidate) || candidate.contains(wanted) {
        return true;
    }
    let initials: String = candidate
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .collect();
    initials.eq_ignore_ascii_case(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ontology_core::model::NewInstance;

    fn service() -> InstanceService {
        let store = ontology_rdf::OxigraphStore::in_memory().expect("memory store");
        InstanceService::new(std::sync::Arc::new(store))
    }

    fn acme(service: &InstanceService) -> Id {
        let id = Id::new("urn:example:acme").expect("acme IRI");
        service
            .create_instance(
                NewInstance::new(id.clone())
                    .with_type(Id::new("urn:example:Organization").expect("type"))
                    .with_property(
                        Id::new("urn:example:name").expect("predicate"),
                        Term::string("Acme Corporation"),
                    ),
            )
            .expect("create");
        id
    }

    #[test]
    fn normalization_collapses_whitespace() {
        assert_eq!(
            InstanceService::normalize_literal("  Acme   Corp\n"),
            "Acme Corp"
        );
    }

    #[test]
    fn exact_match_returns_existing() {
        let service = service();
        let id = acme(&service);
        match service.resolve_candidate("ACME corporation", std::slice::from_ref(&id)) {
            Ok(Resolution::Existing {
                id: found,
                confidence,
            }) => {
                assert_eq!(found, id);
                assert_eq!(confidence, 1.0);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn partial_match_is_ambiguous_and_unknown_is_new() {
        let service = service();
        let id = acme(&service);
        assert!(matches!(
            service.resolve_candidate("Acme Corp", &[id]),
            Ok(Resolution::Ambiguous { .. })
        ));
        let other = Id::new("urn:example:other").expect("other");
        assert!(matches!(
            service.resolve_candidate("Zxq Ledger", &[other]),
            Ok(Resolution::New { .. })
        ));
        assert!(matches!(
            service.resolve_candidate("Acme", &[]),
            Ok(Resolution::NeedsReview { .. })
        ));
    }

    #[test]
    fn retirement_is_explicit_and_counted() {
        let service = service();
        let id = acme(&service);
        let predicate = Id::new("urn:example:partner").expect("predicate");
        let target = Term::Iri(Id::new("urn:example:other").expect("target"));
        service
            .add_statements(
                &id,
                &[ontology_core::model::StatementInput {
                    predicate: predicate.clone(),
                    object: target.clone(),
                }],
                None,
                None,
            )
            .expect("add relationship");
        let retired = service
            .retire_relationship(&id, &predicate, Some(&target), None)
            .expect("retire");
        assert_eq!(retired, 1);
        let again = service
            .retire_relationship(&id, &predicate, Some(&target), None)
            .expect("retire again");
        assert_eq!(again, 0, "retiring twice finds nothing new");
    }
}
