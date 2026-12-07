//! Ontology construction: intermediate IR, validation, versioned proposals,
//! and alignment records (Phase 5: design §§13-14).
//!
//! The [`OntologyIr`] is built, validated, and versioned before any RDF
//! commit. Committing compiles the IR to [`OwlClass`](crate::owl::OwlClass) /
//! [`OwlProperty`](crate::owl::OwlProperty) types explicitly; class
//! expressions beyond named references fail compilation loudly instead of
//! being dropped silently. Alignment mappings accept only exact relations as
//! equivalences: close and related matches stay distinct forever.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::id::Id;
use crate::owl::{OwlClass, OwlProperty, PropertyCharacteristic, PropertyKind};
use crate::vocab::{Label, TermDefinition};

/// Intermediate ontology independent of OWL serialization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OntologyIr {
    /// Ontology IRI.
    pub id: Id,
    /// IR version label.
    pub version: String,
    /// Canonical vocabulary feeding the build.
    #[serde(default)]
    pub terms: Vec<TermDefinition>,
    /// Candidate classes.
    #[serde(default)]
    pub classes: Vec<ClassDefinition>,
    /// Candidate properties.
    #[serde(default)]
    pub properties: Vec<PropertyDefinition>,
    /// Candidate axioms.
    #[serde(default)]
    pub axioms: Vec<OntologyAxiom>,
    /// Alignment mappings.
    #[serde(default)]
    pub mappings: Vec<OntologyMapping>,
}

/// One candidate class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassDefinition {
    /// Class IRI.
    pub id: Id,
    /// Labels.
    #[serde(default)]
    pub labels: Vec<Label>,
    /// Direct parent class IRIs.
    #[serde(default)]
    pub parents: Vec<Id>,
    /// Descriptions.
    #[serde(default)]
    pub descriptions: Vec<String>,
}

/// One candidate property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyDefinition {
    /// Property IRI.
    pub id: Id,
    /// Object, datatype, or annotation.
    pub kind: PropertyKind,
    /// Declared domains (external IRIs allowed).
    #[serde(default)]
    pub domain: Vec<Id>,
    /// Declared ranges (external IRIs allowed).
    #[serde(default)]
    pub range: Vec<Id>,
    /// OWL characteristics.
    #[serde(default)]
    pub characteristics: Vec<PropertyCharacteristic>,
    /// Labels.
    #[serde(default)]
    pub labels: Vec<Label>,
}

/// Class expressions (named level compiles; the rest fails loudly).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClassExpression {
    /// A named class.
    Named(Id),
    /// Intersection of expressions.
    Intersection(Vec<ClassExpression>),
    /// Union of expressions.
    Union(Vec<ClassExpression>),
    /// Complement of an expression.
    Complement(Box<ClassExpression>),
}

/// Candidate axioms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "axiom", content = "value", rename_all = "camelCase")]
pub enum OntologyAxiom {
    /// `sub` is a subclass of `super_`.
    SubClassOf {
        /// Subclass expression.
        sub: ClassExpression,
        /// Superclass expression.
        #[serde(rename = "super")]
        sup: ClassExpression,
    },
    /// All listed classes are mutually equivalent.
    EquivalentClasses(Vec<ClassExpression>),
    /// All listed classes are pairwise disjoint.
    DisjointClasses(Vec<ClassExpression>),
    /// `sub` is a sub-property of `super_`.
    SubPropertyOf {
        /// Sub-property IRI.
        sub: Id,
        /// Super-property IRI.
        #[serde(rename = "super")]
        sup: Id,
    },
    /// Domain declaration.
    Domain {
        /// Property IRI.
        property: Id,
        /// Domain class IRI.
        class: Id,
    },
    /// Range declaration.
    Range {
        /// Property IRI.
        property: Id,
        /// Range class or datatype IRI.
        class: Id,
    },
}

/// One alignment mapping (§13.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OntologyMapping {
    /// Mapping record IRI.
    pub id: Id,
    /// Local term/class/property IRI.
    pub source: Id,
    /// External target IRI.
    pub target: Id,
    /// Mapping relation.
    pub relation: MappingRelation,
    /// Confidence in `0.0..=1.0`.
    pub confidence: f32,
    /// Supporting evidence (segment or run IRIs).
    #[serde(default)]
    pub evidence: Vec<Id>,
    /// Lifecycle state.
    pub status: MappingStatus,
}

/// Mapping relations. Only exact relations may be accepted as equivalences;
///
/// `CloseMatch` and `RelatedMatch` stay distinct by construction (see
/// [`OntologyMapping::accept`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MappingRelation {
    /// `owl:equivalentClass`.
    EquivalentClass,
    /// `rdfs:subClassOf`.
    SubClassOf,
    /// `rdfs:subPropertyOf` reversed: local is the superclass.
    SuperClassOf,
    /// `owl:equivalentProperty`.
    EquivalentProperty,
    /// `rdfs:subPropertyOf`.
    SubPropertyOf,
    /// `skos:exactMatch` (lexical, not logical equivalence).
    ExactMatch,
    /// `skos:closeMatch`: overlaps, never equivalence.
    CloseMatch,
    /// `skos:relatedMatch`: associated, never equivalence.
    RelatedMatch,
}

impl MappingRelation {
    /// Whether accepting this relation asserts logical equivalence.
    #[must_use]
    pub fn is_equivalence(self) -> bool {
        matches!(
            self,
            Self::EquivalentClass | Self::EquivalentProperty | Self::ExactMatch
        )
    }
}

/// Lifecycle of one mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MappingStatus {
    /// Proposed, awaiting review.
    Candidate,
    /// Accepted by explicit review.
    Accepted,
    /// Rejected by review.
    Rejected,
    /// Superseded by a newer mapping.
    Deprecated,
}

impl OntologyMapping {
    /// Accepts a candidate mapping. Non-exact relations (`CloseMatch`,
    /// `RelatedMatch`) can never be accepted: they stay distinct.
    pub fn accept(&mut self) -> Result<()> {
        if self.status != MappingStatus::Candidate {
            return Err(Error::validation(format!(
                "mapping {} is {:?}, not a candidate",
                self.id.as_str(),
                self.status
            )));
        }
        if !self.relation.is_equivalence() {
            return Err(Error::validation(format!(
                "{:?} matches stay distinct and cannot be accepted as equivalences",
                self.relation
            )));
        }
        if !(0.0..=1.0).contains(&self.confidence) {
            return Err(Error::validation("mapping confidence must be in 0.0..=1.0"));
        }
        self.status = MappingStatus::Accepted;
        Ok(())
    }

    /// Rejects a candidate mapping.
    pub fn reject(&mut self) -> Result<()> {
        if self.status != MappingStatus::Candidate {
            return Err(Error::validation(format!(
                "mapping {} is {:?}, not a candidate",
                self.id.as_str(),
                self.status
            )));
        }
        self.status = MappingStatus::Rejected;
        Ok(())
    }
}

/// One executable competency question (§13.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompetencyQuestion {
    /// Question IRI.
    pub id: Id,
    /// Human description.
    pub description: String,
    /// SPARQL (or query-operation) text the build must express.
    pub sparql: String,
}

/// A versioned, reviewable ontology build.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OntologyProposal {
    /// Proposal IRI.
    pub id: Id,
    /// Candidate IR.
    pub ir: OntologyIr,
    /// Build version label.
    pub version: String,
    /// Lifecycle state.
    pub status: ProposalStatus,
    /// Validation issues (non-empty when rejected).
    #[serde(default)]
    pub issues: Vec<String>,
    /// Competency questions shipping with the build.
    #[serde(default)]
    pub competency: Vec<CompetencyQuestion>,
}

/// Lifecycle of an ontology proposal: propose, validate, commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProposalStatus {
    /// Built, awaiting validation.
    Proposed,
    /// Validated, awaiting explicit commit.
    Validated,
    /// Committed to the schema store.
    Committed,
    /// Failed validation with recorded issues.
    Rejected,
}

impl OntologyProposal {
    /// Moves `Proposed -> Validated` (issues empty) or records issues and
    /// moves to `Rejected`. Requires at least one competency question.
    pub fn validate(&mut self, issues: Vec<String>) -> Result<()> {
        if self.status != ProposalStatus::Proposed {
            return Err(Error::validation(format!(
                "proposal {} is {:?}, not proposed",
                self.id.as_str(),
                self.status
            )));
        }
        let mut issues = issues;
        if self
            .competency
            .iter()
            .all(|question| question.sparql.trim().is_empty())
        {
            issues.push("ontology ships no executable competency question".to_owned());
        }
        if issues.is_empty() {
            self.status = ProposalStatus::Validated;
        } else {
            self.issues = issues;
            self.status = ProposalStatus::Rejected;
        }
        Ok(())
    }

    /// Moves `Validated -> Committed`. Only an explicit commit commits.
    pub fn commit(&mut self) -> Result<()> {
        if self.status != ProposalStatus::Validated {
            return Err(Error::validation(format!(
                "proposal {} requires validation before commit (status: {:?})",
                self.id.as_str(),
                self.status
            )));
        }
        self.status = ProposalStatus::Committed;
        Ok(())
    }
}

/// Structural checks over an IR: unique ids, resolvable parents, acyclic
/// hierarchy, disjointness conflicts, confidence ranges.
pub fn check_ontology_ir(ir: &OntologyIr) -> Vec<String> {
    let mut issues = Vec::new();
    let mut class_ids = BTreeSet::new();
    for class in &ir.classes {
        if !class_ids.insert(class.id.as_str()) {
            issues.push(format!("duplicate class {}", class.id.as_str()));
        }
    }
    let mut property_ids = BTreeSet::new();
    for property in &ir.properties {
        if !property_ids.insert(property.id.as_str()) {
            issues.push(format!("duplicate property {}", property.id.as_str()));
        }
    }
    for class in &ir.classes {
        for parent in &class.parents {
            if !class_ids.contains(parent.as_str()) {
                issues.push(format!(
                    "class {} has unknown parent {}",
                    class.id.as_str(),
                    parent.as_str()
                ));
            }
            if parent == &class.id {
                issues.push(format!("class {} is its own parent", class.id.as_str()));
            }
        }
    }
    if let Some(cycle) = find_subclass_cycle(ir) {
        issues.push(format!("subclass cycle: {}", cycle.join(" -> ")));
    }
    issues.extend(disjoint_conflicts(ir));
    for mapping in &ir.mappings {
        if !(0.0..=1.0).contains(&mapping.confidence) {
            issues.push(format!(
                "mapping {} has out-of-range confidence {}",
                mapping.id.as_str(),
                mapping.confidence
            ));
        }
    }
    issues
}

fn parents_of(ir: &OntologyIr) -> BTreeMap<&str, Vec<&str>> {
    let mut map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for class in &ir.classes {
        map.entry(class.id.as_str())
            .or_default()
            .extend(class.parents.iter().map(Id::as_str));
    }
    for axiom in &ir.axioms {
        if let OntologyAxiom::SubClassOf {
            sub: ClassExpression::Named(sub),
            sup: ClassExpression::Named(sup),
        } = axiom
        {
            map.entry(sub.as_str()).or_default().push(sup.as_str());
        }
    }
    map
}

fn ancestors<'a>(parents: &BTreeMap<&'a str, Vec<&'a str>>, start: &'a str) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![start];
    while let Some(node) = stack.pop() {
        if let Some(next) = parents.get(node) {
            for parent in next {
                if seen.insert(*parent) {
                    stack.push(parent);
                }
            }
        }
    }
    seen
}

fn find_subclass_cycle(ir: &OntologyIr) -> Option<Vec<String>> {
    let parents = parents_of(ir);
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    let mut stack: Vec<&str> = Vec::new();
    for class in &ir.classes {
        if let Some(cycle) = visit_cycle(&parents, class.id.as_str(), &mut state, &mut stack) {
            return Some(cycle);
        }
    }
    None
}

fn visit_cycle<'a>(
    parents: &BTreeMap<&'a str, Vec<&'a str>>,
    node: &'a str,
    state: &mut BTreeMap<&'a str, u8>,
    stack: &mut Vec<&'a str>,
) -> Option<Vec<String>> {
    match state.get(node).copied().unwrap_or(0) {
        2 => return None,
        1 => {
            let start = stack.iter().position(|name| *name == node).unwrap_or(0);
            let mut cycle: Vec<String> = stack[start..].iter().map(ToString::to_string).collect();
            cycle.push(node.to_owned());
            return Some(cycle);
        }
        _ => {}
    }
    state.insert(node, 1);
    stack.push(node);
    if let Some(next) = parents.get(node) {
        for parent in next {
            if let Some(cycle) = visit_cycle(parents, parent, state, stack) {
                return Some(cycle);
            }
        }
    }
    stack.pop();
    state.insert(node, 2);
    None
}

/// Classes transitively under two disjoint classes are unsatisfiable.
fn disjoint_conflicts(ir: &OntologyIr) -> Vec<String> {
    let mut disjoint: BTreeSet<(&str, &str)> = BTreeSet::new();
    for axiom in &ir.axioms {
        if let OntologyAxiom::DisjointClasses(members) = axiom {
            let named: Vec<&str> = members
                .iter()
                .filter_map(|member| match member {
                    ClassExpression::Named(id) => Some(id.as_str()),
                    _ => None,
                })
                .collect();
            for (index, left) in named.iter().enumerate() {
                for right in &named[index + 1..] {
                    disjoint.insert((left.min(right), left.max(right)));
                }
            }
        }
    }
    if disjoint.is_empty() {
        return Vec::new();
    }
    let parents = parents_of(ir);
    let mut issues = Vec::new();
    for class in &ir.classes {
        let mut line = ancestors(&parents, class.id.as_str());
        line.insert(class.id.as_str());
        let line: Vec<&str> = line.into_iter().collect();
        for (index, left) in line.iter().enumerate() {
            for right in &line[index + 1..] {
                if disjoint.contains(&(left.min(right), left.max(right))) {
                    issues.push(format!(
                        "class {} is under disjoint classes {left} and {right}",
                        class.id.as_str()
                    ));
                    break;
                }
            }
        }
    }
    issues
}

/// Compiles named-level IR to OWL manager types.
///
/// Class expressions beyond `Named` fail with `Unsupported`: the compiler
/// never drops semantics silently.
pub fn into_owl(ir: &OntologyIr) -> Result<(Vec<OwlClass>, Vec<OwlProperty>)> {
    let mut classes: BTreeMap<String, OwlClass> = BTreeMap::new();
    for definition in &ir.classes {
        let mut class = OwlClass::new(definition.id.clone());
        for label in &definition.labels {
            class.labels.insert(
                label.language.clone().unwrap_or_default(),
                label.value.clone(),
            );
        }
        for description in &definition.descriptions {
            class.comments.insert(String::new(), description.clone());
        }
        for parent in &definition.parents {
            class.sub_class_of.push(parent.clone());
        }
        classes.insert(definition.id.to_string(), class);
    }
    let mut properties: BTreeMap<String, OwlProperty> = BTreeMap::new();
    for definition in &ir.properties {
        let mut property = OwlProperty::new(definition.id.clone(), definition.kind);
        for label in &definition.labels {
            property.labels.insert(
                label.language.clone().unwrap_or_default(),
                label.value.clone(),
            );
        }
        property.domain = definition.domain.clone();
        property.range = definition.range.clone();
        property.characteristics = definition.characteristics.clone();
        properties.insert(definition.id.to_string(), property);
    }
    for axiom in &ir.axioms {
        apply_axiom(axiom, &mut classes, &mut properties)?;
    }
    Ok((
        classes.into_values().collect(),
        properties.into_values().collect(),
    ))
}

fn named(expression: &ClassExpression) -> Result<&Id> {
    match expression {
        ClassExpression::Named(id) => Ok(id),
        _ => Err(Error::Unsupported {
            operation: "compiling non-named class expressions (intersection/union/complement)"
                .to_owned(),
        }),
    }
}

fn apply_axiom(
    axiom: &OntologyAxiom,
    classes: &mut BTreeMap<String, OwlClass>,
    properties: &mut BTreeMap<String, OwlProperty>,
) -> Result<()> {
    match axiom {
        OntologyAxiom::SubClassOf { sub, sup } => {
            let sub = named(sub)?.to_string();
            let sup = named(sup)?.clone();
            classes
                .entry(sub.clone())
                .or_insert_with(|| OwlClass::new(Id::new(&sub).expect("valid class IRI")))
                .sub_class_of
                .push(sup);
            Ok(())
        }
        OntologyAxiom::EquivalentClasses(members) => {
            let named_members: Vec<Id> = members
                .iter()
                .map(named)
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .cloned()
                .collect();
            for (index, member) in named_members.iter().enumerate() {
                let entry = classes
                    .entry(member.to_string())
                    .or_insert_with(|| OwlClass::new(member.clone()));
                for (other_index, other) in named_members.iter().enumerate() {
                    if index != other_index && !entry.equivalent_classes.contains(other) {
                        entry.equivalent_classes.push(other.clone());
                    }
                }
            }
            Ok(())
        }
        OntologyAxiom::DisjointClasses(members) => {
            let named_members: Vec<Id> = members
                .iter()
                .map(named)
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .cloned()
                .collect();
            for (index, member) in named_members.iter().enumerate() {
                let entry = classes
                    .entry(member.to_string())
                    .or_insert_with(|| OwlClass::new(member.clone()));
                for (other_index, other) in named_members.iter().enumerate() {
                    if index != other_index && !entry.disjoint_with.contains(other) {
                        entry.disjoint_with.push(other.clone());
                    }
                }
            }
            Ok(())
        }
        OntologyAxiom::SubPropertyOf { sub, sup } => {
            properties
                .entry(sub.to_string())
                .or_insert_with(|| OwlProperty::new(sub.clone(), PropertyKind::Object))
                .sub_property_of
                .push(sup.clone());
            Ok(())
        }
        OntologyAxiom::Domain { property, class } => {
            properties
                .entry(property.to_string())
                .or_insert_with(|| OwlProperty::new(property.clone(), PropertyKind::Object))
                .domain
                .push(class.clone());
            Ok(())
        }
        OntologyAxiom::Range { property, class } => {
            properties
                .entry(property.to_string())
                .or_insert_with(|| OwlProperty::new(property.clone(), PropertyKind::Object))
                .range
                .push(class.clone());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal_ir() -> OntologyIr {
        OntologyIr {
            id: Id::new("urn:example:onto:1").expect("ontology IRI"),
            version: "1".to_owned(),
            terms: Vec::new(),
            classes: vec![
                ClassDefinition {
                    id: Id::new("urn:example:Organization").expect("class"),
                    labels: Vec::new(),
                    parents: Vec::new(),
                    descriptions: Vec::new(),
                },
                ClassDefinition {
                    id: Id::new("urn:example:Manufacturer").expect("class"),
                    labels: Vec::new(),
                    parents: vec![Id::new("urn:example:Organization").expect("parent")],
                    descriptions: Vec::new(),
                },
            ],
            properties: Vec::new(),
            axioms: Vec::new(),
            mappings: Vec::new(),
        }
    }

    #[test]
    fn valid_ir_passes_and_compiles() {
        let ir = proposal_ir();
        assert!(check_ontology_ir(&ir).is_empty());
        let (classes, _) = into_owl(&ir).expect("compile");
        let manufacturer = classes
            .iter()
            .find(|class| class.id.as_str() == "urn:example:Manufacturer")
            .expect("manufacturer");
        assert_eq!(
            manufacturer.sub_class_of,
            vec![Id::new("urn:example:Organization").expect("parent")]
        );
    }

    #[test]
    fn cycles_unknown_parents_and_disjoint_conflicts_fail() {
        let mut ir = proposal_ir();
        ir.classes[0]
            .parents
            .push(Id::new("urn:example:Manufacturer").expect("parent"));
        let issues = check_ontology_ir(&ir);
        assert!(issues.iter().any(|issue| issue.contains("cycle")));
        let mut ir = proposal_ir();
        ir.classes[1]
            .parents
            .push(Id::new("urn:example:Ghost").expect("ghost"));
        assert!(check_ontology_ir(&ir)
            .iter()
            .any(|issue| issue.contains("unknown parent")));
        let mut ir = proposal_ir();
        ir.axioms.push(OntologyAxiom::DisjointClasses(vec![
            ClassExpression::Named(Id::new("urn:example:Organization").expect("a")),
            ClassExpression::Named(Id::new("urn:example:Manufacturer").expect("b")),
        ]));
        assert!(check_ontology_ir(&ir)
            .iter()
            .any(|issue| issue.contains("disjoint")));
    }

    #[test]
    fn non_named_expressions_fail_loudly() {
        let mut ir = proposal_ir();
        ir.axioms.push(OntologyAxiom::SubClassOf {
            sub: ClassExpression::Named(Id::new("urn:example:Manufacturer").expect("a")),
            sup: ClassExpression::Intersection(vec![ClassExpression::Named(
                Id::new("urn:example:Organization").expect("b"),
            )]),
        });
        assert!(matches!(into_owl(&ir), Err(Error::Unsupported { .. })));
    }

    #[test]
    fn proposal_requires_competency_and_commit_needs_validation() {
        let mut proposal = OntologyProposal {
            id: Id::new("urn:example:proposal:1").expect("proposal"),
            ir: proposal_ir(),
            version: "1".to_owned(),
            status: ProposalStatus::Proposed,
            issues: Vec::new(),
            competency: Vec::new(),
        };
        proposal.validate(Vec::new()).expect("validate call");
        assert_eq!(proposal.status, ProposalStatus::Rejected);
        assert!(proposal
            .issues
            .iter()
            .any(|issue| issue.contains("competency")));
        assert!(proposal.commit().is_err());
    }

    #[test]
    fn close_matches_stay_distinct() {
        let mut mapping = OntologyMapping {
            id: Id::new("urn:example:mapping:1").expect("mapping"),
            source: Id::new("urn:example:Customer").expect("source"),
            target: Id::new("https://schema.org/Organization").expect("target"),
            relation: MappingRelation::CloseMatch,
            confidence: 0.8,
            evidence: Vec::new(),
            status: MappingStatus::Candidate,
        };
        assert!(mapping.accept().is_err());
        assert_eq!(mapping.status, MappingStatus::Candidate);
        mapping.relation = MappingRelation::ExactMatch;
        mapping.accept().expect("exact accepts");
        assert_eq!(mapping.status, MappingStatus::Accepted);
    }
}
