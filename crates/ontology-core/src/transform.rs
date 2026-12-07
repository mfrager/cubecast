//! Typed transformations and candidate extractions (Phase 4: design §10).
//!
//! Extraction produces candidates, never authoritative knowledge. Candidates
//! live in proposal state, are inspectable, and require normalization,
//! validation, and an explicit commit. Transitions are explicit method calls:
//! nothing auto-commits.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;

/// A typed operation with explicit input/output contracts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transformation {
    /// Stable identity (e.g. `text.extract_entities`).
    pub id: String,
    /// Transformer version.
    pub version: String,
    /// Capability kind.
    pub kind: TransformKind,
    /// Declared input contracts (e.g. `segment.text`).
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Declared output contracts (e.g. `extraction.entities`).
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Transformer parameters.
    #[serde(default)]
    pub parameters: serde_json::Value,
    /// Capability labels.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl Transformation {
    /// Validates identity, version, and at least one input and output.
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err(Error::validation("transformation id must not be empty"));
        }
        if self.version.trim().is_empty() {
            return Err(Error::validation(
                "transformation version must not be empty",
            ));
        }
        if self.inputs.is_empty() || self.outputs.is_empty() {
            return Err(Error::validation(
                "transformation must declare inputs and outputs",
            ));
        }
        Ok(())
    }
}

/// Transformation capability kinds (Phase 4 covers extract/normalize).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformKind {
    /// Mention/entity discovery.
    ExtractEntities,
    /// Relation discovery.
    ExtractRelations,
    /// Claim discovery.
    ExtractClaims,
    /// Surface-form normalization.
    Normalize,
}

/// One structured extraction result: a candidate, not knowledge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Extraction {
    /// Extraction IRI.
    pub id: Id,
    /// Segments it was drawn from.
    #[serde(default)]
    pub segments: Vec<Id>,
    /// Producing transformer.
    pub transformer: String,
    /// Transformer version.
    pub transformer_version: String,
    /// Candidate entities.
    #[serde(default)]
    pub entities: Vec<ExtractedEntity>,
    /// Candidate relations.
    #[serde(default)]
    pub relations: Vec<ExtractedRelation>,
    /// Candidate claims.
    #[serde(default)]
    pub claims: Vec<ExtractedClaim>,
    /// Overall confidence.
    pub confidence: f32,
    /// Lifecycle state.
    pub status: ExtractionStatus,
    /// Validation issues (non-empty when rejected).
    #[serde(default)]
    pub issues: Vec<String>,
}

impl Extraction {
    /// Moves `Proposed -> Normalized`.
    pub fn normalize(&mut self) -> Result<()> {
        match self.status {
            ExtractionStatus::Proposed => {
                self.status = ExtractionStatus::Normalized;
                Ok(())
            }
            _ => Err(Error::validation(format!(
                "extraction {} cannot normalize from {:?}",
                self.id.as_str(),
                self.status
            ))),
        }
    }

    /// Moves `Normalized -> Validated` (issues must be empty) or records
    /// rejection reasons and moves to `Rejected`.
    pub fn validate(&mut self, issues: Vec<String>) -> Result<()> {
        match self.status {
            ExtractionStatus::Normalized => {
                if issues.is_empty() {
                    self.status = ExtractionStatus::Validated;
                } else {
                    self.issues = issues;
                    self.status = ExtractionStatus::Rejected;
                }
                Ok(())
            }
            _ => Err(Error::validation(format!(
                "extraction {} cannot validate from {:?}",
                self.id.as_str(),
                self.status
            ))),
        }
    }

    /// Moves `Validated -> Committed`. Only an explicit call commits.
    pub fn commit(&mut self) -> Result<()> {
        match self.status {
            ExtractionStatus::Validated => {
                self.status = ExtractionStatus::Committed;
                Ok(())
            }
            _ => Err(Error::validation(format!(
                "extraction {} requires validation before commit (status: {:?})",
                self.id.as_str(),
                self.status
            ))),
        }
    }
}

/// Lifecycle of a candidate extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExtractionStatus {
    /// Freshly extracted, unnormalized.
    Proposed,
    /// Surface forms normalized.
    Normalized,
    /// Shape-checked, ready for explicit commit.
    Validated,
    /// Committed to the next stage (never automatic).
    Committed,
    /// Failed validation with recorded issues.
    Rejected,
}

/// One candidate entity mention.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedEntity {
    /// Surface mention.
    pub mention: String,
    /// Normalized form.
    pub normalized: String,
    /// Candidate kind label, when the extractor assigns one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Confidence in `0.0..=1.0`.
    pub confidence: f32,
    /// Segment the mention came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<Id>,
}

/// One candidate relation between mentions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedRelation {
    /// Subject mention.
    pub subject: String,
    /// Predicate label.
    pub predicate: String,
    /// Object mention.
    pub object: String,
    /// Confidence in `0.0..=1.0`.
    pub confidence: f32,
}

/// One candidate claim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedClaim {
    /// Claim text.
    pub text: String,
    /// Confidence in `0.0..=1.0`.
    pub confidence: f32,
}

/// Checks shape invariants: non-empty mentions/endpoints, confidence range.
pub fn check_extraction(extraction: &Extraction) -> Vec<String> {
    let mut issues = Vec::new();
    for entity in &extraction.entities {
        if entity.mention.trim().is_empty() {
            issues.push("entity with empty mention".to_owned());
        }
        if !(0.0..=1.0).contains(&entity.confidence) {
            issues.push(format!(
                "entity {:?} has out-of-range confidence {}",
                entity.mention, entity.confidence
            ));
        }
    }
    for relation in &extraction.relations {
        if relation.subject.trim().is_empty()
            || relation.predicate.trim().is_empty()
            || relation.object.trim().is_empty()
        {
            issues.push("relation with empty endpoint".to_owned());
        }
        if !(0.0..=1.0).contains(&relation.confidence) {
            issues.push(format!(
                "relation {:?} has out-of-range confidence {}",
                relation.predicate, relation.confidence
            ));
        }
    }
    if !(0.0..=1.0).contains(&extraction.confidence) {
        issues.push("extraction has out-of-range confidence".to_owned());
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extraction() -> Extraction {
        Extraction {
            id: Id::new("urn:example:extraction:1").expect("extraction IRI"),
            segments: Vec::new(),
            transformer: "text.extract_entities".to_owned(),
            transformer_version: "1".to_owned(),
            entities: vec![ExtractedEntity {
                mention: "Acme".to_owned(),
                normalized: "acme".to_owned(),
                kind: None,
                confidence: 0.6,
                segment: None,
            }],
            relations: Vec::new(),
            claims: Vec::new(),
            confidence: 0.6,
            status: ExtractionStatus::Proposed,
            issues: Vec::new(),
        }
    }

    #[test]
    fn lifecycle_requires_each_step_explicitly() {
        let mut extraction = extraction();
        // Commit without validation is refused: no auto-commit.
        assert!(extraction.commit().is_err());
        assert!(extraction.validate(Vec::new()).is_err());
        extraction.normalize().expect("normalize");
        assert!(extraction.normalize().is_err());
        extraction.validate(Vec::new()).expect("validate");
        extraction.commit().expect("commit");
        assert_eq!(extraction.status, ExtractionStatus::Committed);
        assert!(extraction.commit().is_err(), "committed is terminal");
    }

    #[test]
    fn validation_records_issues_and_rejects() {
        let mut extraction = extraction();
        extraction.entities.push(ExtractedEntity {
            mention: "  ".to_owned(),
            normalized: String::new(),
            kind: None,
            confidence: 2.0,
            segment: None,
        });
        extraction.normalize().expect("normalize");
        let issues = check_extraction(&extraction);
        assert_eq!(issues.len(), 2);
        extraction.validate(issues).expect("validate call");
        assert_eq!(extraction.status, ExtractionStatus::Rejected);
        assert_eq!(extraction.issues.len(), 2);
        assert!(extraction.commit().is_err());
    }
}
