//! Vocabulary discovery and resolution (Phase 4: design §11).
//!
//! Four layers stay distinct: vocabulary terms, ontology classes, instances,
//! and evidence. Resolution never destructively merges: `NearSynonym` never
//! auto-merges into `ExactSynonym`, and the merger exposes no removal API.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;

/// A lexical term with variants, definitions, and evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermDefinition {
    /// Term IRI.
    pub id: Id,
    /// Canonical display form.
    pub canonical_label: String,
    /// All known labels.
    #[serde(default)]
    pub labels: Vec<Label>,
    /// Surface variants (acronyms, spellings, inflections).
    #[serde(default)]
    pub variants: Vec<String>,
    /// Candidate definitions.
    #[serde(default)]
    pub definitions: Vec<String>,
    /// Semantic category, when classified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_type: Option<TermCategory>,
    /// Observation count.
    #[serde(default)]
    pub frequency: u64,
    /// Discovery confidence in `0.0..=1.0`.
    #[serde(default = "default_confidence")]
    pub confidence: f32,
    /// Supporting segment IRIs.
    #[serde(default)]
    pub evidence: Vec<Id>,
}

fn default_confidence() -> f32 {
    0.5
}

impl TermDefinition {
    /// Validates label, frequency, and confidence shape.
    pub fn validate(&self) -> Result<()> {
        if self.canonical_label.trim().is_empty() {
            return Err(Error::validation("term canonical label must not be empty"));
        }
        if !(0.0..=1.0).contains(&self.confidence) {
            return Err(Error::validation("term confidence must be in 0.0..=1.0"));
        }
        Ok(())
    }
}

/// One label for a term.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    /// Lexical value.
    pub value: String,
    /// Language tag, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Label role.
    pub kind: TermLabelKind,
}

/// Label roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermLabelKind {
    /// Canonical display form.
    Preferred,
    /// Accepted alternative.
    Alternative,
    /// Short form.
    Abbreviation,
    /// True synonym (post human/validated merge only).
    Synonym,
    /// Historical name.
    FormerName,
}

/// Semantic categories for discovered terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermCategory {
    /// Entity type candidate.
    EntityType,
    /// Relationship type candidate.
    RelationshipType,
    /// Attribute candidate.
    Attribute,
    /// Event type candidate.
    EventType,
    /// Process candidate.
    Process,
    /// Role candidate.
    Role,
    /// Measurement candidate.
    Measurement,
    /// Abstract concept candidate.
    AbstractConcept,
    /// Unclassified.
    Unknown,
}

/// Relations between terms (§11.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermRelation {
    /// Interchangeable in all contexts (explicit merge only).
    ExactSynonym,
    /// Overlapping but distinct (never auto-merged).
    NearSynonym,
    /// Broader meaning.
    BroaderThan,
    /// Narrower meaning.
    NarrowerThan,
    /// Associated without hierarchy.
    RelatedTo,
    /// Short form of.
    AcronymOf,
    /// Translation of.
    TranslationOf,
    /// Same surface form, different concept.
    HomonymOf,
}

/// Normalizes a surface form for comparison: lowercase, trimmed, collapsed
/// whitespace, stripped edge punctuation.
#[must_use]
pub fn normalize_label(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut pending_space = false;
    for ch in value.chars() {
        if ch.is_whitespace() {
            pending_space = !normalized.is_empty();
        } else if ch.is_alphanumeric() || ch == '-' || ch == '\'' {
            if pending_space {
                normalized.push(' ');
                pending_space = false;
            }
            normalized.extend(ch.to_lowercase());
        } else if normalized.is_empty() {
            // Skip leading punctuation.
        } else {
            pending_space = true;
        }
    }
    normalized
}

/// Outcome of resolving a surface form against known terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermResolution {
    /// Normalized form matches a known term exactly.
    Exact(Id),
    /// Overlaps known terms without an exact match; review required.
    Near(Vec<Id>),
    /// No match; a new term is appropriate.
    New,
}

/// Resolves `label` against `terms` without mutating anything.
///
/// Exact normalized matches on canonical labels or variants win. Otherwise
/// acronym, prefix, and token-overlap heuristics produce `Near` candidates
/// for human review; nothing merges automatically.
pub fn resolve_label(label: &str, terms: &[TermDefinition]) -> TermResolution {
    let wanted = normalize_label(label);
    if wanted.is_empty() {
        return TermResolution::New;
    }
    for term in terms {
        if normalize_label(&term.canonical_label) == wanted
            || term
                .variants
                .iter()
                .any(|variant| normalize_label(variant) == wanted)
        {
            return TermResolution::Exact(term.id.clone());
        }
    }
    let mut near = Vec::new();
    for term in terms {
        let canonical = normalize_label(&term.canonical_label);
        if is_acronym_of(&wanted, &canonical)
            || is_acronym_of(&canonical, &wanted)
            || canonical.starts_with(wanted.as_str())
            || wanted.starts_with(canonical.as_str())
        {
            near.push(term.id.clone());
        }
    }
    if near.is_empty() {
        TermResolution::New
    } else {
        TermResolution::Near(near)
    }
}

fn is_acronym_of(short: &str, long: &str) -> bool {
    if short.contains(' ') || short.len() < 2 {
        return false;
    }
    let initials: String = long
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .collect();
    initials.eq_ignore_ascii_case(short)
}

/// Merges discovery candidates into canonical terms.
///
/// Grouping key is the normalized canonical label. Merging only adds labels,
/// variants, evidence, and frequency: it never deletes or rewrites existing
/// terms, so destructive merges are impossible through this API.
pub struct VocabularyMerger;

impl VocabularyMerger {
    /// Folds `candidates` into `terms` in place.
    pub fn merge(terms: &mut Vec<TermDefinition>, candidates: Vec<TermDefinition>) {
        for mut candidate in candidates {
            if let Some(existing) = terms.iter_mut().find(|term| {
                normalize_label(&term.canonical_label)
                    == normalize_label(&candidate.canonical_label)
            }) {
                existing.frequency += candidate.frequency.max(1);
                for label in std::mem::take(&mut candidate.labels) {
                    if !existing.labels.contains(&label) {
                        existing.labels.push(label);
                    }
                }
                for variant in std::mem::take(&mut candidate.variants) {
                    if normalize_label(&variant) != normalize_label(&existing.canonical_label)
                        && !existing
                            .variants
                            .iter()
                            .any(|known| normalize_label(known) == normalize_label(&variant))
                    {
                        existing.variants.push(variant);
                    }
                }
                for evidence in std::mem::take(&mut candidate.evidence) {
                    if !existing.evidence.contains(&evidence) {
                        existing.evidence.push(evidence);
                    }
                }
                for definition in std::mem::take(&mut candidate.definitions) {
                    if !existing.definitions.contains(&definition) {
                        existing.definitions.push(definition);
                    }
                }
            } else {
                candidate.frequency = candidate.frequency.max(1);
                terms.push(candidate);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(canonical: &str) -> TermDefinition {
        TermDefinition {
            id: Id::new(format!(
                "urn:example:term:{}",
                normalize_label(canonical).replace(' ', "-")
            ))
            .expect("term IRI"),
            canonical_label: canonical.to_owned(),
            labels: Vec::new(),
            variants: Vec::new(),
            definitions: Vec::new(),
            semantic_type: None,
            frequency: 1,
            confidence: 0.5,
            evidence: Vec::new(),
        }
    }

    #[test]
    fn normalization_is_stable() {
        assert_eq!(
            normalize_label("  Customer-Accounts! "),
            "customer-accounts"
        );
        assert_eq!(normalize_label("ACME  Corp."), "acme corp");
        assert_eq!(normalize_label(""), "");
    }

    #[test]
    fn exact_match_wins_over_near() {
        let mut customer = term("Customer");
        customer.variants.push("Client".to_owned());
        let terms = vec![customer, term("Customer Account")];
        assert!(matches!(
            resolve_label("client", &terms),
            TermResolution::Exact(_)
        ));
        // Overlapping but distinct: near, never an automatic merge.
        assert!(matches!(
            resolve_label("Customer Accounts", &terms),
            TermResolution::Near(_)
        ));
        assert!(matches!(
            resolve_label("Invoice", &terms),
            TermResolution::New
        ));
    }

    #[test]
    fn merger_adds_without_destroying() {
        let existing = term("Customer");
        let mut terms = vec![existing.clone()];
        let mut candidate = term("customer");
        candidate.variants.push("Client".to_owned());
        candidate.frequency = 3;
        VocabularyMerger::merge(&mut terms, vec![candidate]);
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].frequency, 1 + 3);
        assert!(terms[0].variants.contains(&"Client".to_owned()));
        assert_eq!(terms[0].canonical_label, existing.canonical_label);
    }
}
