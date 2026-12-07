//! Term discovery and resolution (Phase 4: design §11).
//!
//! Discovery scans segment text for candidate noun phrases (1-3 grams of
//! content words), counts frequency, and folds candidates into canonical
//! terms through [`VocabularyMerger`](ontology_core::vocab::VocabularyMerger).
//! Resolution is non-mutating: near matches are returned for review and are
//! never merged automatically. The store exposes no removal API, so
//! destructive merges are impossible through this service.

use std::collections::BTreeMap;
use std::sync::RwLock;

use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::vocab::{
    normalize_label, resolve_label, TermCategory, TermDefinition, TermResolution, VocabularyMerger,
};

/// Content-word stoplist for candidate generation.
const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "of", "to", "in", "on", "for", "with", "by", "from",
    "as", "at", "is", "are", "was", "were", "be", "been", "it", "its", "this", "that", "these",
    "those", "they", "them", "their", "we", "our", "you", "your", "he", "she", "his", "her",
    "which", "what", "when", "where", "how", "why", "not", "no", "yes", "if", "then", "than",
    "also", "such", "into", "over", "under", "between", "through", "during", "each", "other",
    "more", "most", "some", "any", "all", "both", "few", "many", "much", "own", "same", "so",
    "will", "would", "can", "could", "should", "may", "might", "must", "has", "have", "had",
    "does", "did", "doing", "about",
];

/// Term registry with discovery and non-mutating resolution.
pub struct VocabularyService {
    terms: RwLock<Vec<TermDefinition>>,
}

impl Default for VocabularyService {
    fn default() -> Self {
        Self::new()
    }
}

impl VocabularyService {
    /// Creates an empty vocabulary.
    #[must_use]
    pub fn new() -> Self {
        Self {
            terms: RwLock::new(Vec::new()),
        }
    }

    /// Discovers candidate terms in `text`, merges them into the registry,
    /// and returns the touched terms.
    pub fn discover(&self, segment: Option<Id>, text: &str) -> Result<Vec<TermDefinition>> {
        let candidates = candidates(text, segment);
        let mut terms = write(&self.terms)?;
        VocabularyMerger::merge(&mut terms, candidates);
        let touched = terms.clone();
        Ok(touched)
    }

    /// Resolves `label` without mutating the registry.
    pub fn resolve(&self, label: &str) -> Result<TermResolution> {
        Ok(resolve_label(label, &read(&self.terms)?))
    }

    /// Returns one term by IRI.
    pub fn get(&self, id: &Id) -> Result<TermDefinition> {
        read(&self.terms)?
            .iter()
            .find(|term| &term.id == id)
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "term",
                id: id.to_string(),
            })
    }

    /// Lists all terms ordered by canonical label.
    pub fn list(&self) -> Result<Vec<TermDefinition>> {
        let mut terms = read(&self.terms)?.clone();
        terms.sort_by(|a, b| a.canonical_label.cmp(&b.canonical_label));
        Ok(terms)
    }
}

fn candidates(text: &str, segment: Option<Id>) -> Vec<TermDefinition> {
    let words: Vec<&str> = text
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '\''))
        .filter(|word| word.len() >= 2 && !STOPWORDS.contains(&word.to_lowercase().as_str()))
        .collect();
    let mut counts: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for width in 1..=3 {
        for window in words.windows(width) {
            if window.len() < width {
                continue;
            }
            let surface = window.join(" ");
            let normalized = normalize_label(&surface);
            if normalized.is_empty() {
                continue;
            }
            counts
                .entry(normalized)
                .and_modify(|(_, count)| *count += 1)
                .or_insert((surface, 1));
        }
    }
    counts
        .into_iter()
        .map(|(normalized, (surface, frequency))| TermDefinition {
            id: Id::new(format!("urn:onto:term:{}", normalized.replace(' ', "-")))
                .expect("derived term IRIs are valid"),
            canonical_label: surface,
            labels: Vec::new(),
            variants: Vec::new(),
            definitions: Vec::new(),
            semantic_type: Some(TermCategory::Unknown),
            frequency,
            confidence: 0.5,
            evidence: segment.clone().into_iter().collect(),
        })
        .collect()
}

fn read<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockReadGuard<'_, T>> {
    lock.read().map_err(|_| Error::Storage {
        detail: "vocabulary registry lock poisoned".to_owned(),
    })
}

fn write<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockWriteGuard<'_, T>> {
    lock.write().map_err(|_| Error::Storage {
        detail: "vocabulary registry lock poisoned".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_counts_and_merges() {
        let service = VocabularyService::new();
        service
            .discover(
                None,
                "Acme manufactures Widgets. Acme ships Widgets worldwide.",
            )
            .expect("discover");
        let terms = service.list().expect("list");
        let acme = terms
            .iter()
            .find(|term| normalize_label(&term.canonical_label) == "acme")
            .expect("acme term");
        assert!(acme.frequency >= 2);
        // Second pass folds into the same terms: no duplicates.
        service
            .discover(None, "Acme manufactures Widgets.")
            .expect("rediscover");
        let again = service.list().expect("list");
        assert_eq!(again.len(), terms.len());
    }

    #[test]
    fn resolution_never_merges() {
        let service = VocabularyService::new();
        service
            .discover(None, "Customer Account Management")
            .expect("discover");
        let before = service.list().expect("list").len();
        let resolution = service.resolve("Customer Accounts").expect("resolve");
        assert!(matches!(
            resolution,
            TermResolution::Near(_) | TermResolution::New
        ));
        assert_eq!(service.list().expect("list").len(), before);
    }
}
