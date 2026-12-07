//! Rule-based extraction with candidate lifecycle (Phase 4: design §10).
//!
//! Extractors are deterministic: capitalized-run entity mentions, quoted
//! spans, and hypernym relation patterns. The disabled
//! [`AgentStreamLanguageModel`](crate::llm_hook::AgentStreamLanguageModel)
//! is consulted first when enabled; on
//! [`Error::Unavailable`](ontology_core::error::Error::Unavailable) the
//! service falls back to rules. Nothing auto-commits: `commit` requires a
//! validated extraction and only marks it.

use std::collections::BTreeMap;
use std::sync::RwLock;

use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::transform::{
    check_extraction, ExtractedEntity, ExtractedRelation, Extraction, ExtractionStatus,
    TransformKind, Transformation,
};
use ontology_core::vocab::normalize_label;

use crate::llm_hook::AgentStreamLanguageModel;

/// Rule-based extractor with explicit candidate lifecycle.
pub struct ExtractionService {
    extractions: RwLock<BTreeMap<String, Extraction>>,
    transformations: Vec<Transformation>,
    llm: AgentStreamLanguageModel,
}

impl Default for ExtractionService {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtractionService {
    /// Creates the service with built-in transformation records.
    #[must_use]
    pub fn new() -> Self {
        Self {
            extractions: RwLock::new(BTreeMap::new()),
            transformations: vec![
                Transformation {
                    id: "text.extract_entities".to_owned(),
                    version: "1".to_owned(),
                    kind: TransformKind::ExtractEntities,
                    inputs: vec!["segment.text".to_owned()],
                    outputs: vec!["extraction.entities".to_owned()],
                    parameters: serde_json::json!({}),
                    capabilities: vec!["rule-based".to_owned()],
                },
                Transformation {
                    id: "text.extract_relations".to_owned(),
                    version: "1".to_owned(),
                    kind: TransformKind::ExtractRelations,
                    inputs: vec!["segment.text".to_owned()],
                    outputs: vec!["extraction.relations".to_owned()],
                    parameters: serde_json::json!({}),
                    capabilities: vec!["rule-based".to_owned()],
                },
                Transformation {
                    id: "text.normalize".to_owned(),
                    version: "1".to_owned(),
                    kind: TransformKind::Normalize,
                    inputs: vec!["extraction".to_owned()],
                    outputs: vec!["extraction.normalized".to_owned()],
                    parameters: serde_json::json!({}),
                    capabilities: vec!["rule-based".to_owned()],
                },
            ],
            llm: AgentStreamLanguageModel::disabled(),
        }
    }

    /// Attaches an LLM hook (disabled in Phase 4; enabled in Phase 8).
    #[must_use]
    pub fn with_llm(mut self, llm: AgentStreamLanguageModel) -> Self {
        self.llm = llm;
        self
    }

    /// Registered transformation records.
    #[must_use]
    pub fn transformations(&self) -> &[Transformation] {
        &self.transformations
    }

    /// Extracts candidates from `text`, consulting the LLM hook first when it
    /// is enabled and falling back to rules on unavailability.
    pub async fn extract(&self, segment: Option<Id>, text: &str) -> Result<Extraction> {
        let mut entities = if self.llm.is_enabled() {
            match self.llm.suggest_entities(text).await {
                Ok(suggested) => suggested,
                Err(Error::Unavailable { .. }) => rule_entities(segment.clone(), text),
                Err(error) => return Err(error),
            }
        } else {
            rule_entities(segment.clone(), text)
        };
        for entity in &mut entities {
            entity.segment = segment.clone();
        }
        let relations = rule_relations(text);
        let confidence = if entities.is_empty() && relations.is_empty() {
            0.0
        } else {
            0.6
        };
        let extraction = Extraction {
            id: Id::new(format!(
                "urn:onto:extraction:{}",
                ontology_core::id::OperationId::generate()
            ))
            .expect("generated extraction IRIs are valid"),
            segments: segment.into_iter().collect(),
            transformer: "text.extract_entities".to_owned(),
            transformer_version: "1".to_owned(),
            entities,
            relations,
            claims: Vec::new(),
            confidence,
            status: ExtractionStatus::Proposed,
            issues: Vec::new(),
        };
        write(&self.extractions)?.insert(extraction.id.to_string(), extraction.clone());
        Ok(extraction)
    }

    /// Applies surface-form normalization and moves to `Normalized`.
    pub fn normalize(&self, id: &Id) -> Result<Extraction> {
        let mut extractions = write(&self.extractions)?;
        let extraction = extractions
            .get_mut(id.as_str())
            .ok_or_else(|| Error::NotFound {
                kind: "extraction",
                id: id.to_string(),
            })?;
        for entity in &mut extraction.entities {
            entity.normalized = normalize_label(&entity.mention);
        }
        for relation in &mut extraction.relations {
            relation.subject = relation.subject.trim().to_owned();
            relation.object = relation.object.trim().to_owned();
        }
        extraction.normalize()?;
        Ok(extraction.clone())
    }

    /// Shape-checks the extraction, moving to `Validated` or `Rejected`.
    pub fn validate(&self, id: &Id) -> Result<Extraction> {
        let mut extractions = write(&self.extractions)?;
        let extraction = extractions
            .get_mut(id.as_str())
            .ok_or_else(|| Error::NotFound {
                kind: "extraction",
                id: id.to_string(),
            })?;
        let issues = check_extraction(extraction);
        extraction.validate(issues)?;
        Ok(extraction.clone())
    }

    /// Explicitly commits a validated extraction (marks only; RDF write is
    /// Phase 5).
    pub fn commit(&self, id: &Id) -> Result<Extraction> {
        let mut extractions = write(&self.extractions)?;
        let extraction = extractions
            .get_mut(id.as_str())
            .ok_or_else(|| Error::NotFound {
                kind: "extraction",
                id: id.to_string(),
            })?;
        extraction.commit()?;
        Ok(extraction.clone())
    }

    /// Returns one extraction.
    pub fn get(&self, id: &Id) -> Result<Extraction> {
        read(&self.extractions)?
            .get(id.as_str())
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "extraction",
                id: id.to_string(),
            })
    }

    /// Lists all extractions.
    pub fn list(&self) -> Result<Vec<Extraction>> {
        Ok(read(&self.extractions)?.values().cloned().collect())
    }
}

/// Capitalized runs and quoted spans as candidate entity mentions.
pub(crate) fn rule_entities(segment: Option<Id>, text: &str) -> Vec<ExtractedEntity> {
    let mut mentions: Vec<String> = Vec::new();
    for span in quoted_spans(text) {
        push_mention(&mut mentions, span);
    }
    for run in capitalized_runs(text) {
        // Skip sentence-initial articles: shape-only candidacy, less noise.
        if run.split_whitespace().count() == 1
            && matches!(
                run.to_ascii_lowercase().as_str(),
                "the" | "a" | "an" | "this" | "that" | "these" | "those"
            )
        {
            continue;
        }
        push_mention(&mut mentions, run);
    }
    mentions
        .into_iter()
        .map(|mention| ExtractedEntity {
            normalized: mention.trim().to_owned(),
            mention: mention.trim().to_owned(),
            kind: None,
            confidence: 0.6,
            segment: segment.clone(),
        })
        .collect()
}

/// Hypernym patterns (`X is a Y`, `X is a type of Y`, …) as candidate
/// `(subject, predicate, object)` triples.
pub(crate) fn rule_relations(text: &str) -> Vec<ExtractedRelation> {
    hypernym_mentions(text)
        .into_iter()
        .map(|(subject, predicate, object)| ExtractedRelation {
            subject,
            predicate,
            object,
            confidence: 0.5,
        })
        .collect()
}

/// Shared hypernym scan used by extraction and taxonomy inference.
pub(crate) fn hypernym_mentions(text: &str) -> Vec<(String, String, String)> {
    const MARKERS: &[(&str, &str)] = &[
        (" is a type of ", "is_a_type_of"),
        (" is an type of ", "is_a_type_of"),
        (" are types of ", "is_a_type_of"),
        (" is a ", "is_a"),
        (" is an ", "is_a"),
        (" are ", "is_a"),
    ];
    let folded = format!(" {} ", text.to_lowercase());
    let mut hits = Vec::new();
    // Markers run longest-first; a hit consumes its span so shorter markers
    // cannot re-fire inside it (`is a` inside `is a type of`).
    let mut consumed: Vec<(usize, usize)> = Vec::new();
    for (marker, predicate) in MARKERS {
        let mut from = 0;
        while let Some(found) = folded[from..].find(marker) {
            let at = from + found;
            from = at + marker.len();
            if consumed
                .iter()
                .any(|(start, end)| at >= *start && at < *end)
            {
                continue;
            }
            consumed.push((at, at + marker.len()));
            // Map back into the original text (folded has one leading space).
            let original_at = at.saturating_sub(1);
            if let Some(subject) = last_capitalized_run(&text[..original_at.min(text.len())]) {
                if let Some(object) =
                    leading_phrase(&text[(original_at + marker.len() - 1).min(text.len())..])
                {
                    hits.push((subject, (*predicate).to_owned(), object));
                }
            }
        }
    }
    hits.sort();
    hits.dedup();
    hits
}

fn push_mention(mentions: &mut Vec<String>, mention: String) {
    let mention = mention.trim().to_owned();
    if mention.len() >= 2 && !mentions.contains(&mention) {
        mentions.push(mention);
    }
}

fn quoted_spans(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (index, ch) in text.char_indices() {
        if ch == '"' {
            if let Some(from) = start.take() {
                spans.push(text[from + 1..index].to_owned());
            } else {
                start = Some(index);
            }
        }
    }
    spans
}

fn capitalized_runs(text: &str) -> Vec<String> {
    let tokens: Vec<&str> = text
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '\''))
        .collect();
    let mut runs = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for token in tokens {
        if token.len() >= 2
            && token
                .chars()
                .next()
                .is_some_and(|first| first.is_uppercase())
        {
            current.push(token);
        } else {
            if !current.is_empty() {
                runs.push(current.join(" "));
                current = Vec::new();
            }
        }
    }
    if !current.is_empty() {
        runs.push(current.join(" "));
    }
    runs
}

fn last_capitalized_run(before: &str) -> Option<String> {
    capitalized_runs(before).pop()
}

fn leading_phrase(after: &str) -> Option<String> {
    let end = after
        .find(['.', ';', '!', '?', '\n', ','])
        .unwrap_or(after.len());
    let phrase = after[..end].trim();
    let words: Vec<&str> = phrase.split_whitespace().take(4).collect();
    if words.is_empty() {
        return None;
    }
    let mut cleaned = words.join(" ");
    for article in ["the ", "a ", "an "] {
        if let Some(stripped) = cleaned.strip_prefix(article) {
            cleaned = stripped.to_owned();
            break;
        }
    }
    if cleaned.trim().len() < 2 {
        return None;
    }
    Some(cleaned.trim().to_owned())
}

fn read<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockReadGuard<'_, T>> {
    lock.read().map_err(|_| Error::Storage {
        detail: "extraction registry lock poisoned".to_owned(),
    })
}

fn write<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockWriteGuard<'_, T>> {
    lock.write().map_err(|_| Error::Storage {
        detail: "extraction registry lock poisoned".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rule_extractors_find_entities_and_hypernyms() {
        let service = ExtractionService::new();
        assert_eq!(service.transformations().len(), 3);
        let extraction = service
            .extract(None, "Acme is a Manufacturer. Acme makes Widgets.")
            .await
            .expect("extract");
        let mentions: Vec<&str> = extraction
            .entities
            .iter()
            .map(|entity| entity.mention.as_str())
            .collect();
        assert!(mentions.contains(&"Acme"));
        assert!(mentions.contains(&"Manufacturer"));
        assert!(
            extraction
                .relations
                .iter()
                .any(|relation| relation.subject == "Acme"
                    && relation.predicate == "is_a"
                    && relation.object == "Manufacturer"),
            "hypernym relation: {:?}",
            extraction.relations
        );
    }

    #[tokio::test]
    async fn disabled_llm_falls_back_to_rules() {
        let service = ExtractionService::new().with_llm(AgentStreamLanguageModel::disabled());
        let extraction = service
            .extract(None, "Acme is a Manufacturer.")
            .await
            .expect("fallback extract");
        assert!(!extraction.entities.is_empty());
    }

    #[tokio::test]
    async fn lifecycle_is_explicit_end_to_end() {
        let service = ExtractionService::new();
        let extraction = service
            .extract(None, "Acme is a Manufacturer.")
            .await
            .expect("extract");
        assert_eq!(extraction.status, ExtractionStatus::Proposed);
        assert!(service.commit(&extraction.id).is_err());
        let normalized = service.normalize(&extraction.id).expect("normalize");
        assert_eq!(normalized.status, ExtractionStatus::Normalized);
        let validated = service.validate(&extraction.id).expect("validate");
        assert_eq!(validated.status, ExtractionStatus::Validated);
        let committed = service.commit(&extraction.id).expect("commit");
        assert_eq!(committed.status, ExtractionStatus::Committed);
    }
}
