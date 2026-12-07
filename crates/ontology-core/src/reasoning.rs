//! Reasoners (Phase 9: design §24).
//!
//! Deterministic-first entailment over evidence: subclass/subproperty,
//! domain/range, OWL equivalence and property characteristics, Datalog
//! rules, logical-form execution, temporal windows, and provenance tracing.
//! Derived facts always name their supports and the rule that produced
//! them; explanations are structured, never prose-only.
//!
//! The LLM-assisted reasoner ([`LlmReasoner`]) is an optional
//! agentstream adapter holding an [`LlmConnection`]: disabled
//! (`backend: None`) by default, [`Error::Unavailable`] when not enabled,
//! with strictly validated output. Embeddings stay on
//! [`EmbeddingProvider`](crate::semantic::EmbeddingProvider), never on the
//! LLM adapter.
//!
//! All deterministic reasoners are pure functions over [`EvidenceSet`]s and
//! require no model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::evidence::{
    CompareOp, EvidenceSet, FactView, LogicalForm, QueryRequest, TriplePatternRef,
};
use crate::llm::{AbortSignal, LlmConnection};
use crate::retrieval::{Reasoner, ReasoningContext, ReasoningOutput};
use crate::semantic::Explanation;

/// RDF type predicate.
pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
/// RDFS subclass predicate.
pub const RDFS_SUBCLASS_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
/// RDFS subproperty predicate.
pub const RDFS_SUBPROPERTY_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subPropertyOf";
/// RDFS domain predicate.
pub const RDFS_DOMAIN: &str = "http://www.w3.org/2000/01/rdf-schema#domain";
/// RDFS range predicate.
pub const RDFS_RANGE: &str = "http://www.w3.org/2000/01/rdf-schema#range";
/// OWL equivalent-class predicate.
pub const OWL_EQUIVALENT_CLASS: &str = "http://www.w3.org/2002/07/owl#equivalentClass";
/// OWL equivalent-property predicate.
pub const OWL_EQUIVALENT_PROPERTY: &str = "http://www.w3.org/2002/07/owl#equivalentProperty";
/// OWL individual-equality predicate.
pub const OWL_SAME_AS: &str = "http://www.w3.org/2002/07/owl#sameAs";
/// OWL transitive-property class.
pub const OWL_TRANSITIVE_PROPERTY: &str = "http://www.w3.org/2002/07/owl#TransitiveProperty";
/// OWL symmetric-property class.
pub const OWL_SYMMETRIC_PROPERTY: &str = "http://www.w3.org/2002/07/owl#SymmetricProperty";
/// OWL inverse-property predicate.
pub const OWL_INVERSE_OF: &str = "http://www.w3.org/2002/07/owl#inverseOf";

fn is_predicate(predicate: &str, full: &str, fragment: &str) -> bool {
    predicate == full || predicate.ends_with(fragment)
}

/// Whether `predicate` is `rdf:type`.
#[must_use]
pub fn is_type_predicate(predicate: &str) -> bool {
    is_predicate(predicate, RDF_TYPE, "#type")
}

/// Whether `predicate` is `rdfs:subClassOf`.
#[must_use]
pub fn is_subclass_predicate(predicate: &str) -> bool {
    is_predicate(predicate, RDFS_SUBCLASS_OF, "subClassOf")
}

/// Whether `predicate` is `rdfs:subPropertyOf`.
#[must_use]
pub fn is_subproperty_predicate(predicate: &str) -> bool {
    is_predicate(predicate, RDFS_SUBPROPERTY_OF, "subPropertyOf")
}

/// Whether `predicate` is `rdfs:domain`.
#[must_use]
pub fn is_domain_predicate(predicate: &str) -> bool {
    is_predicate(predicate, RDFS_DOMAIN, "#domain")
}

/// Whether `predicate` is `rdfs:range`.
#[must_use]
pub fn is_range_predicate(predicate: &str) -> bool {
    is_predicate(predicate, RDFS_RANGE, "#range")
}

/// Whether `predicate` is `owl:equivalentClass`.
#[must_use]
pub fn is_equivalent_class_predicate(predicate: &str) -> bool {
    is_predicate(predicate, OWL_EQUIVALENT_CLASS, "equivalentClass")
}

/// Whether `predicate` is `owl:equivalentProperty`.
#[must_use]
pub fn is_equivalent_property_predicate(predicate: &str) -> bool {
    is_predicate(predicate, OWL_EQUIVALENT_PROPERTY, "equivalentProperty")
}

/// Whether `predicate` is `owl:sameAs`.
#[must_use]
pub fn is_same_as_predicate(predicate: &str) -> bool {
    is_predicate(predicate, OWL_SAME_AS, "sameAs")
}

/// Whether `predicate` is `owl:inverseOf`.
#[must_use]
pub fn is_inverse_of_predicate(predicate: &str) -> bool {
    is_predicate(predicate, OWL_INVERSE_OF, "inverseOf")
}

/// OWL entailment profile in force for a query or scenario (§24.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OwlProfile {
    /// No OWL entailment.
    #[default]
    None,
    /// RDFS entailment.
    Rdfs,
    /// OWL 2 RL.
    Owl2Rl,
    /// OWL 2 QL.
    Owl2Ql,
    /// OWL 2 EL.
    Owl2El,
    /// OWL 2 DL.
    Owl2Dl,
}

/// Entailment profile declared by every query and scenario (§24.1).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EntailmentProfile {
    /// RDFS subclass/subproperty/domain/range entailment.
    #[serde(default)]
    pub rdfs: bool,
    /// OWL profile in force.
    #[serde(default)]
    pub owl_profile: OwlProfile,
    /// Named Datalog rules to apply.
    #[serde(default)]
    pub rules: Vec<String>,
    /// Temporal window filtering.
    #[serde(default)]
    pub temporal: bool,
    /// Provenance-aware derivation tracing.
    #[serde(default)]
    pub provenance_aware: bool,
}

/// One triple with the evidence ID behind it.
#[derive(Debug, Clone)]
struct SourcedTriple<'a> {
    subject: &'a str,
    predicate: &'a str,
    object: &'a str,
    id: &'a str,
}

/// Collects triple evidence (statement identity preserved per item).
fn sourced_triples(evidence: &EvidenceSet) -> Vec<SourcedTriple<'_>> {
    let mut out = Vec::new();
    for item in &evidence.items {
        if let crate::evidence::EvidenceContent::Triple(triple) = &item.content {
            out.push(SourcedTriple {
                subject: triple.subject.as_str(),
                predicate: triple.predicate.as_str(),
                object: triple.object.as_str(),
                id: item.id.as_str(),
            });
        }
    }
    out
}

/// Deterministic derived-fact identifier: rule slug plus per-call counter.
fn derived_id(rule_slug: &str, counter: usize) -> String {
    format!("urn:onto:derived:{rule_slug}:{counter}")
}

fn explanation_for(rule: &str, count: usize, detail: &str) -> Explanation {
    Explanation {
        summary: format!("{rule}: derived {count} fact(s); {detail}"),
        rules: vec![rule.to_owned()],
        ..Explanation::default()
    }
}

fn cap_facts(mut facts: Vec<FactView>, ctx: &ReasoningContext) -> Vec<FactView> {
    facts.truncate(ctx.max_derivations);
    facts
}

/// Transitive closure of `(sub, sup)` edges with support paths.
fn close_hierarchy(edges: &[(String, String, String)]) -> BTreeMap<(String, String), Vec<String>> {
    let mut closure: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (sub, sup, id) in edges {
        closure
            .entry((sub.clone(), sup.clone()))
            .or_insert_with(|| vec![id.clone()]);
    }
    loop {
        let mut added = false;
        let pairs: Vec<((String, String), Vec<String>)> = closure
            .iter()
            .map(|(pair, supports)| (pair.clone(), supports.clone()))
            .collect();
        for ((left_sub, mid), left_supports) in &pairs {
            for ((other_mid, sup), right_supports) in &pairs {
                if mid == other_mid && left_sub != sup {
                    let key = (left_sub.clone(), sup.clone());
                    if let std::collections::btree_map::Entry::Vacant(slot) = closure.entry(key) {
                        let mut supports = left_supports.clone();
                        for support in right_supports {
                            if !supports.contains(support) {
                                supports.push(support.clone());
                            }
                        }
                        slot.insert(supports);
                        added = true;
                    }
                }
            }
        }
        if !added {
            break;
        }
    }
    closure
}

/// RDFS subclass entailment: `?x rdf:type ?A` plus `?A rdfs:subClassOf ?B`
/// yields `?x rdf:type ?B` with supports and rule named.
#[derive(Debug, Clone, Default)]
pub struct SubclassReasoner;

#[async_trait::async_trait]
impl Reasoner for SubclassReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE: &str = "rdfs:subClassOf-transitivity";
        let triples = sourced_triples(&evidence);
        let edges: Vec<(String, String, String)> = triples
            .iter()
            .filter(|triple| is_subclass_predicate(triple.predicate))
            .map(|triple| {
                (
                    triple.subject.to_owned(),
                    triple.object.to_owned(),
                    triple.id.to_owned(),
                )
            })
            .collect();
        let closure = close_hierarchy(&edges);
        let asserted: BTreeSet<(String, String)> = triples
            .iter()
            .filter(|triple| is_type_predicate(triple.predicate))
            .map(|triple| (triple.subject.to_owned(), triple.object.to_owned()))
            .collect();
        let type_ids: BTreeMap<(String, String), String> = triples
            .iter()
            .filter(|triple| is_type_predicate(triple.predicate))
            .map(|triple| {
                (
                    (triple.subject.to_owned(), triple.object.to_owned()),
                    triple.id.to_owned(),
                )
            })
            .collect();
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        let mut emitted: BTreeSet<(String, String)> = BTreeSet::new();
        for ((instance, class), type_id) in &type_ids {
            for ((sub, sup), edge_supports) in &closure {
                if sub == class && !asserted.contains(&(instance.clone(), sup.clone())) {
                    let key = (instance.clone(), sup.clone());
                    if emitted.insert(key) {
                        counter += 1;
                        let mut supports = vec![type_id.clone()];
                        supports.extend(edge_supports.iter().cloned());
                        facts.push(FactView {
                            id: derived_id("subclass", counter),
                            statement: format!("{instance} {RDF_TYPE} {sup}"),
                            supports,
                            rule: Some(RULE.to_owned()),
                        });
                    }
                }
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![explanation_for(
                RULE,
                count,
                "transitive rdf:type over rdfs:subClassOf",
            )],
        })
    }
}

/// RDFS subproperty entailment: `?s ?p ?o` plus `?p rdfs:subPropertyOf ?q`
/// yields `?s ?q ?o` with supports and rule named.
#[derive(Debug, Clone, Default)]
pub struct SubpropertyReasoner;

#[async_trait::async_trait]
impl Reasoner for SubpropertyReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE: &str = "rdfs:subPropertyOf-transitivity";
        let triples = sourced_triples(&evidence);
        let edges: Vec<(String, String, String)> = triples
            .iter()
            .filter(|triple| is_subproperty_predicate(triple.predicate))
            .map(|triple| {
                (
                    triple.subject.to_owned(),
                    triple.object.to_owned(),
                    triple.id.to_owned(),
                )
            })
            .collect();
        let closure = close_hierarchy(&edges);
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        let mut emitted: BTreeSet<(String, String, String)> = BTreeSet::new();
        for triple in &triples {
            for ((sub, sup), edge_supports) in &closure {
                if sub == triple.predicate {
                    let key = (
                        triple.subject.to_owned(),
                        sup.clone(),
                        triple.object.to_owned(),
                    );
                    if emitted.insert(key.clone()) {
                        counter += 1;
                        let mut supports = vec![triple.id.to_owned()];
                        supports.extend(edge_supports.iter().cloned());
                        facts.push(FactView {
                            id: derived_id("subproperty", counter),
                            statement: format!("{} {sup} {}", triple.subject, triple.object),
                            supports,
                            rule: Some(RULE.to_owned()),
                        });
                    }
                }
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![explanation_for(
                RULE,
                count,
                "property assertions over rdfs:subPropertyOf",
            )],
        })
    }
}

/// RDFS domain/range entailment: `?s ?p ?o` plus `?p rdfs:domain ?C`
/// yields `?s rdf:type ?C`; `?p rdfs:range ?D` yields `?o rdf:type ?D`
/// for IRI objects. Supports and rule named.
#[derive(Debug, Clone, Default)]
pub struct DomainRangeReasoner;

#[async_trait::async_trait]
impl Reasoner for DomainRangeReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE: &str = "rdfs:domain-range";
        let triples = sourced_triples(&evidence);
        let domains: Vec<(&str, &str, &str)> = triples
            .iter()
            .filter(|triple| is_domain_predicate(triple.predicate))
            .map(|triple| (triple.subject, triple.object, triple.id))
            .collect();
        let ranges: Vec<(&str, &str, &str)> = triples
            .iter()
            .filter(|triple| is_range_predicate(triple.predicate))
            .map(|triple| (triple.subject, triple.object, triple.id))
            .collect();
        let asserted: BTreeSet<(String, String)> = triples
            .iter()
            .filter(|triple| is_type_predicate(triple.predicate))
            .map(|triple| (triple.subject.to_owned(), triple.object.to_owned()))
            .collect();
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        let mut emitted: BTreeSet<(String, String)> = BTreeSet::new();
        for triple in &triples {
            if is_type_predicate(triple.predicate)
                || is_subclass_predicate(triple.predicate)
                || is_subproperty_predicate(triple.predicate)
                || is_domain_predicate(triple.predicate)
                || is_range_predicate(triple.predicate)
            {
                continue;
            }
            for (property, class, edge_id) in &domains {
                if *property == triple.predicate {
                    let key = (triple.subject.to_owned(), (*class).to_owned());
                    if !asserted.contains(&key) && emitted.insert(key.clone()) {
                        counter += 1;
                        facts.push(FactView {
                            id: derived_id("domain-range", counter),
                            statement: format!("{} {RDF_TYPE} {class}", triple.subject),
                            supports: vec![triple.id.to_owned(), (*edge_id).to_owned()],
                            rule: Some(RULE.to_owned()),
                        });
                    }
                }
            }
            // Range applies to IRI objects only, never literals.
            if triple.object.contains(':') {
                for (property, class, edge_id) in &ranges {
                    if *property == triple.predicate {
                        let key = (triple.object.to_owned(), (*class).to_owned());
                        if !asserted.contains(&key) && emitted.insert(key.clone()) {
                            counter += 1;
                            facts.push(FactView {
                                id: derived_id("domain-range", counter),
                                statement: format!("{} {RDF_TYPE} {class}", triple.object),
                                supports: vec![triple.id.to_owned(), (*edge_id).to_owned()],
                                rule: Some(RULE.to_owned()),
                            });
                        }
                    }
                }
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![explanation_for(
                RULE,
                count,
                "rdf:type from rdfs:domain and rdfs:range",
            )],
        })
    }
}

/// OWL 2 RL/RDF description-logic rules over evidence (design §24.2).
///
/// Covers class/property equivalence, `owl:sameAs` (symmetry, transitivity,
/// replacement), transitive and symmetric properties, and inverse
/// properties. Single pass over asserted evidence, capped by the reasoning
/// budget. Every derived fact names its supports (the data assertion plus
/// the axiom edge IDs behind it) and the rule that produced it.
#[derive(Debug, Clone, Default)]
pub struct OwlReasoner;

/// Schema predicates never treated as replaceable data properties.
fn is_schema_predicate(predicate: &str) -> bool {
    is_type_predicate(predicate)
        || is_subclass_predicate(predicate)
        || is_subproperty_predicate(predicate)
        || is_domain_predicate(predicate)
        || is_range_predicate(predicate)
        || is_equivalent_class_predicate(predicate)
        || is_equivalent_property_predicate(predicate)
        || is_same_as_predicate(predicate)
        || is_inverse_of_predicate(predicate)
}

/// Union-find canonical representatives for equivalence pairs.
fn canonical_map(pairs: &BTreeMap<(String, String), Vec<String>>) -> BTreeMap<String, String> {
    let mut parent: BTreeMap<String, String> = BTreeMap::new();
    for (left, right) in pairs.keys() {
        parent.entry(left.clone()).or_insert_with(|| left.clone());
        parent.entry(right.clone()).or_insert_with(|| right.clone());
    }
    fn find(parent: &mut BTreeMap<String, String>, node: &str) -> String {
        let mut root = node.to_owned();
        while parent.get(&root).is_some_and(|above| above != &root) {
            root = parent[&root].clone();
        }
        root
    }
    for (left, right) in pairs.keys() {
        let left_root = find(&mut parent, left);
        let right_root = find(&mut parent, right);
        if left_root != right_root {
            parent.insert(left_root, right_root);
        }
    }
    let keys: Vec<String> = parent.keys().cloned().collect();
    for key in &keys {
        let root = find(&mut parent, key);
        parent.insert(key.clone(), root);
    }
    // Canonical representative: smallest member of each class.
    let mut members: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (member, root) in &parent {
        members
            .entry(root.clone())
            .or_default()
            .insert(member.clone());
    }
    let mut canonical = BTreeMap::new();
    for group in members.values() {
        let first = group.iter().next().cloned().unwrap_or_default();
        for member in group {
            canonical.insert(member.clone(), first.clone());
        }
    }
    canonical
}

#[async_trait::async_trait]
impl Reasoner for OwlReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        let triples = sourced_triples(&evidence);
        let asserted: BTreeSet<(String, String, String)> = triples
            .iter()
            .map(|triple| {
                (
                    triple.subject.to_owned(),
                    triple.predicate.to_owned(),
                    triple.object.to_owned(),
                )
            })
            .collect();
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        let mut emitted: BTreeSet<(String, String, String)> = BTreeSet::new();
        let mut push = |subject: String,
                        predicate: &str,
                        object: String,
                        supports: Vec<String>,
                        rule: &str| {
            let key = (subject.clone(), predicate.to_owned(), object.clone());
            if !asserted.contains(&key) && emitted.insert(key) {
                counter += 1;
                facts.push(FactView {
                    id: derived_id("owl", counter),
                    statement: format!("{subject} {predicate} {object}"),
                    supports,
                    rule: Some(rule.to_owned()),
                });
            }
        };
        // Axiom edges and property declarations.
        let mut equivalent_classes: Vec<(String, String, String)> = Vec::new();
        let mut equivalent_properties: Vec<(String, String, String)> = Vec::new();
        let mut same_individuals: Vec<(String, String, String)> = Vec::new();
        let mut inverse_pairs: Vec<(String, String, String)> = Vec::new();
        let mut transitive: BTreeMap<String, String> = BTreeMap::new();
        let mut symmetric: BTreeMap<String, String> = BTreeMap::new();
        for triple in &triples {
            let edge = (
                triple.subject.to_owned(),
                triple.object.to_owned(),
                triple.id.to_owned(),
            );
            if is_equivalent_class_predicate(triple.predicate) {
                equivalent_classes.push(edge);
            } else if is_equivalent_property_predicate(triple.predicate) {
                equivalent_properties.push(edge);
            } else if is_same_as_predicate(triple.predicate) {
                same_individuals.push(edge);
            } else if is_inverse_of_predicate(triple.predicate) {
                inverse_pairs.push(edge);
            } else if is_type_predicate(triple.predicate) {
                if triple.object == OWL_TRANSITIVE_PROPERTY {
                    transitive.insert(triple.subject.to_owned(), triple.id.to_owned());
                } else if triple.object == OWL_SYMMETRIC_PROPERTY {
                    symmetric.insert(triple.subject.to_owned(), triple.id.to_owned());
                }
            }
        }
        // Class equivalence: symmetry, then type propagation both ways.
        for (class, other, id) in &equivalent_classes {
            if class != other {
                push(
                    other.clone(),
                    OWL_EQUIVALENT_CLASS,
                    class.clone(),
                    vec![id.clone()],
                    "owl:equivalentClass",
                );
            }
        }
        let mut both_directions = equivalent_classes.clone();
        both_directions.extend(
            equivalent_classes
                .iter()
                .map(|(class, other, id)| (other.clone(), class.clone(), id.clone())),
        );
        let class_closure = close_hierarchy(&both_directions);
        for triple in &triples {
            if !is_type_predicate(triple.predicate) {
                continue;
            }
            for ((class, other), edge_supports) in &class_closure {
                if triple.object == *class && triple.object != *other {
                    let mut supports = vec![triple.id.to_owned()];
                    supports.extend(edge_supports.iter().cloned());
                    push(
                        triple.subject.to_owned(),
                        RDF_TYPE,
                        other.clone(),
                        supports,
                        "owl:equivalentClass",
                    );
                }
            }
        }
        // Property equivalence: symmetry, then assertion propagation.
        for (property, other, id) in &equivalent_properties {
            if property != other {
                push(
                    other.clone(),
                    OWL_EQUIVALENT_PROPERTY,
                    property.clone(),
                    vec![id.clone()],
                    "owl:equivalentProperty",
                );
            }
        }
        let mut both_properties = equivalent_properties.clone();
        both_properties.extend(
            equivalent_properties
                .iter()
                .map(|(property, other, id)| (other.clone(), property.clone(), id.clone())),
        );
        let property_closure = close_hierarchy(&both_properties);
        for triple in &triples {
            if is_schema_predicate(triple.predicate) {
                continue;
            }
            for ((property, other), edge_supports) in &property_closure {
                if triple.predicate == *property && triple.predicate != *other {
                    let mut supports = vec![triple.id.to_owned()];
                    supports.extend(edge_supports.iter().cloned());
                    push(
                        triple.subject.to_owned(),
                        other.as_str(),
                        triple.object.to_owned(),
                        supports,
                        "owl:equivalentProperty",
                    );
                }
            }
        }
        // sameAs: symmetry, transitivity, then replacement by canonical member.
        for (left, right, id) in &same_individuals {
            if left != right {
                push(
                    right.clone(),
                    OWL_SAME_AS,
                    left.clone(),
                    vec![id.clone()],
                    "owl:sameAs",
                );
            }
        }
        let mut both_ways = same_individuals.clone();
        both_ways.extend(
            same_individuals
                .iter()
                .map(|(left, right, id)| (right.clone(), left.clone(), id.clone())),
        );
        let same_closure = close_hierarchy(&both_ways);
        for ((left, right), edge_supports) in &same_closure {
            if left != right {
                push(
                    left.clone(),
                    OWL_SAME_AS,
                    right.clone(),
                    edge_supports.clone(),
                    "owl:sameAs",
                );
            }
        }
        let canonical = canonical_map(&same_closure);
        let mut same_edge_ids: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (left, right, id) in &same_individuals {
            if let Some(root) = canonical.get(left) {
                same_edge_ids
                    .entry(root.clone())
                    .or_default()
                    .insert(id.clone());
            }
            if let Some(root) = canonical.get(right) {
                same_edge_ids
                    .entry(root.clone())
                    .or_default()
                    .insert(id.clone());
            }
        }
        for triple in &triples {
            let subject = canonical
                .get(triple.subject)
                .cloned()
                .unwrap_or_else(|| triple.subject.to_owned());
            let object = canonical
                .get(triple.object)
                .cloned()
                .unwrap_or_else(|| triple.object.to_owned());
            // Reflexive replacements are never useful derivations.
            if (subject != triple.subject || object != triple.object) && subject != object {
                let mut supports = vec![triple.id.to_owned()];
                for member in [triple.subject, triple.object] {
                    if let Some(root) = canonical.get(member) {
                        if let Some(ids) = same_edge_ids.get(root) {
                            supports.extend(ids.iter().cloned());
                        }
                    }
                }
                supports.sort();
                supports.dedup();
                push(subject, triple.predicate, object, supports, "owl:sameAs");
            }
        }
        // Property characteristics and inverses.
        for (property, declaration) in &transitive {
            let edges: Vec<(String, String, String)> = triples
                .iter()
                .filter(|triple| triple.predicate == *property)
                .map(|triple| {
                    (
                        triple.subject.to_owned(),
                        triple.object.to_owned(),
                        triple.id.to_owned(),
                    )
                })
                .collect();
            // Reflexive pairs are never useful derivations.
            for ((source, target), mut edge_supports) in close_hierarchy(&edges) {
                if source != target {
                    edge_supports.push(declaration.clone());
                    push(
                        source,
                        property.as_str(),
                        target,
                        edge_supports,
                        "owl:TransitiveProperty",
                    );
                }
            }
        }
        for (property, declaration) in &symmetric {
            for triple in &triples {
                if triple.predicate == *property {
                    push(
                        triple.object.to_owned(),
                        property.as_str(),
                        triple.subject.to_owned(),
                        vec![triple.id.to_owned(), declaration.clone()],
                        "owl:SymmetricProperty",
                    );
                }
            }
        }
        for (forward, backward, id) in &inverse_pairs {
            if forward != backward {
                push(
                    backward.clone(),
                    OWL_INVERSE_OF,
                    forward.clone(),
                    vec![id.clone()],
                    "owl:inverseOf",
                );
            }
            for triple in &triples {
                if triple.predicate == *forward {
                    push(
                        triple.object.to_owned(),
                        backward.as_str(),
                        triple.subject.to_owned(),
                        vec![triple.id.to_owned(), id.clone()],
                        "owl:inverseOf",
                    );
                } else if triple.predicate == *backward {
                    push(
                        triple.object.to_owned(),
                        forward.as_str(),
                        triple.subject.to_owned(),
                        vec![triple.id.to_owned(), id.clone()],
                        "owl:inverseOf",
                    );
                }
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        let rules: Vec<String> = {
            let mut names: BTreeSet<&str> = BTreeSet::new();
            for fact in &facts {
                if let Some(rule) = fact.rule.as_deref() {
                    names.insert(rule);
                }
            }
            names.into_iter().map(str::to_owned).collect()
        };
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![Explanation {
                summary: format!(
                    "owl: derived {count} fact(s) from equivalence and property characteristics"
                ),
                rules,
                ..Explanation::default()
            }],
        })
    }
}

/// One Horn rule over triple patterns; `?variables` unify across the body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DatalogRule {
    /// Rule name recorded on derived facts.
    pub name: String,
    /// Consequent pattern (fully bound after a successful body match).
    pub head: TriplePatternRef,
    /// Antecedent patterns joined in order.
    pub body: Vec<TriplePatternRef>,
}

/// Variable bindings for one rule match.
pub type Binding = BTreeMap<String, String>;

fn is_variable(term: &str) -> bool {
    term.starts_with('?') && term.len() > 1
}

fn unify(pattern: &str, value: &str, binding: &mut Binding) -> bool {
    if is_variable(pattern) {
        match binding.get(pattern) {
            Some(bound) => bound == value,
            None => {
                binding.insert(pattern.to_owned(), value.to_owned());
                true
            }
        }
    } else {
        pattern == value
    }
}

fn match_pattern(
    pattern: &TriplePatternRef,
    triple: &SourcedTriple<'_>,
    binding: &Binding,
) -> Option<Binding> {
    let mut next = binding.clone();
    if unify(pattern.subject.as_str(), triple.subject, &mut next)
        && unify(pattern.predicate.as_str(), triple.predicate, &mut next)
        && unify(pattern.object.as_str(), triple.object, &mut next)
    {
        Some(next)
    } else {
        None
    }
}

fn instantiate(pattern: &TriplePatternRef, binding: &Binding) -> Option<(String, String, String)> {
    let mut resolved = Vec::new();
    for term in [&pattern.subject, &pattern.predicate, &pattern.object] {
        if is_variable(term) {
            resolved.push(binding.get(term.as_str())?.clone());
        } else {
            resolved.push(term.clone());
        }
    }
    Some((
        resolved[0].clone(),
        resolved[1].clone(),
        resolved[2].clone(),
    ))
}

/// Datalog/DL rules over triple evidence: joins the body, instantiates the
/// head, and names supports plus the rule on every derived fact.
#[derive(Debug, Clone, Default)]
pub struct DatalogReasoner {
    /// Rules to apply in order.
    pub rules: Vec<DatalogRule>,
}

impl DatalogReasoner {
    /// Creates the reasoner over `rules`.
    #[must_use]
    pub fn new(rules: Vec<DatalogRule>) -> Self {
        Self { rules }
    }
}

#[async_trait::async_trait]
impl Reasoner for DatalogReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        let triples = sourced_triples(&evidence);
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        let mut emitted: BTreeSet<(String, String, String)> = BTreeSet::new();
        for rule in &self.rules {
            // Partial matches: (binding, support ids) pairs per body atom.
            let mut partials: Vec<(Binding, Vec<String>)> = vec![(Binding::new(), Vec::new())];
            for atom in &rule.body {
                let mut next = Vec::new();
                for (binding, supports) in &partials {
                    for triple in &triples {
                        if let Some(joined) = match_pattern(atom, triple, binding) {
                            let mut joined_supports = supports.clone();
                            if !joined_supports.contains(&triple.id.to_owned()) {
                                joined_supports.push(triple.id.to_owned());
                            }
                            next.push((joined, joined_supports));
                        }
                    }
                }
                partials = next;
                if partials.is_empty() {
                    break;
                }
            }
            for (binding, supports) in partials {
                if let Some((subject, predicate, object)) = instantiate(&rule.head, &binding) {
                    if emitted.insert((subject.clone(), predicate.clone(), object.clone())) {
                        counter += 1;
                        facts.push(FactView {
                            id: derived_id("datalog", counter),
                            statement: format!("{subject} {predicate} {object}"),
                            supports,
                            rule: Some(rule.name.clone()),
                        });
                    }
                }
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        let rules: Vec<String> = {
            let mut names: BTreeSet<&str> =
                self.rules.iter().map(|rule| rule.name.as_str()).collect();
            std::mem::take(&mut names)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![Explanation {
                summary: format!("datalog: derived {count} fact(s)"),
                rules,
                ..Explanation::default()
            }],
        })
    }
}

type ScoredBinding = (Binding, Vec<String>);

fn binding_key(binding: &Binding) -> String {
    binding
        .iter()
        .map(|(var, value)| format!("{var}={value}"))
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

fn join_bindings(left: &[ScoredBinding], right: &[ScoredBinding]) -> Vec<ScoredBinding> {
    let mut out = Vec::new();
    for (left_binding, left_supports) in left {
        for (right_binding, right_supports) in right {
            let mut merged = left_binding.clone();
            let mut conflict = false;
            for (var, value) in right_binding {
                match merged.get(var) {
                    Some(existing) if existing != value => {
                        conflict = true;
                        break;
                    }
                    Some(_) => {}
                    None => {
                        merged.insert(var.clone(), value.clone());
                    }
                }
            }
            if !conflict {
                let mut supports = left_supports.clone();
                for support in right_supports {
                    if !supports.contains(support) {
                        supports.push(support.clone());
                    }
                }
                out.push((merged, supports));
            }
        }
    }
    out
}

fn eval_form(form: &LogicalForm, triples: &[SourcedTriple<'_>]) -> Vec<ScoredBinding> {
    match form {
        LogicalForm::TriplePattern(pattern) => triples
            .iter()
            .filter_map(|triple| {
                match_pattern(pattern, triple, &Binding::new())
                    .map(|binding| (binding, vec![triple.id.to_owned()]))
            })
            .collect(),
        LogicalForm::And(parts) => {
            let mut current = vec![(Binding::new(), Vec::new())];
            for part in parts {
                current = join_bindings(&current, &eval_form(part, triples));
                if current.is_empty() {
                    break;
                }
            }
            current
        }
        LogicalForm::Or(parts) => {
            let mut out = Vec::new();
            let mut seen = BTreeSet::new();
            for part in parts {
                for scored in eval_form(part, triples) {
                    if seen.insert(binding_key(&scored.0)) {
                        out.push(scored);
                    }
                }
            }
            out
        }
        LogicalForm::Not(inner) => {
            if eval_form(inner, triples).is_empty() {
                vec![(Binding::new(), Vec::new())]
            } else {
                Vec::new()
            }
        }
        LogicalForm::Exists {
            variable,
            condition,
        } => eval_form(condition, triples)
            .into_iter()
            .map(|(mut binding, supports)| {
                binding.remove(variable.as_str());
                (binding, supports)
            })
            .collect(),
        LogicalForm::Compare { left, op, right } => {
            let left_rows = eval_form(left, triples);
            let right_rows = eval_form(right, triples);
            let mut out = Vec::new();
            for (left_binding, left_supports) in &left_rows {
                for (right_binding, right_supports) in &right_rows {
                    if compare_values(
                        binding_key(left_binding).as_str(),
                        *op,
                        binding_key(right_binding).as_str(),
                    ) {
                        let mut merged = left_binding.clone();
                        let mut conflict = false;
                        for (var, value) in right_binding {
                            match merged.get(var) {
                                Some(existing) if existing != value => {
                                    conflict = true;
                                    break;
                                }
                                Some(_) => {}
                                None => {
                                    merged.insert(var.clone(), value.clone());
                                }
                            }
                        }
                        if !conflict {
                            let mut supports = left_supports.clone();
                            for support in right_supports {
                                if !supports.contains(support) {
                                    supports.push(support.clone());
                                }
                            }
                            out.push((merged, supports));
                        }
                    }
                }
            }
            out
        }
    }
}

fn compare_values(left: &str, op: CompareOp, right: &str) -> bool {
    match (left.parse::<f64>(), right.parse::<f64>()) {
        (Ok(left_num), Ok(right_num)) => match op {
            CompareOp::Eq => left_num == right_num,
            CompareOp::Ne => left_num != right_num,
            CompareOp::Lt => left_num < right_num,
            CompareOp::Le => left_num <= right_num,
            CompareOp::Gt => left_num > right_num,
            CompareOp::Ge => left_num >= right_num,
        },
        _ => match op {
            CompareOp::Eq => left == right,
            CompareOp::Ne => left != right,
            CompareOp::Lt => left < right,
            CompareOp::Le => left <= right,
            CompareOp::Gt => left > right,
            CompareOp::Ge => left >= right,
        },
    }
}

/// Logical-form execution over bindings (§19.2): conjunction, disjunction,
/// negation-as-failure, existentials, triple patterns, and comparisons run
/// without LLM reasoning over text. Each result binding becomes a derived
/// fact; an empty result leaves the form in `unresolved`.
#[derive(Debug, Clone)]
pub struct LogicalFormReasoner {
    /// Form to execute.
    pub form: LogicalForm,
}

impl LogicalFormReasoner {
    /// Creates the reasoner for `form`.
    #[must_use]
    pub fn new(form: LogicalForm) -> Self {
        Self { form }
    }
}

#[async_trait::async_trait]
impl Reasoner for LogicalFormReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE: &str = "logical-form";
        let triples = sourced_triples(&evidence);
        let rows = eval_form(&self.form, &triples);
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        let mut emitted = BTreeSet::new();
        for (binding, supports) in rows {
            let statement = binding
                .iter()
                .map(|(var, value)| format!("{var}={value}"))
                .collect::<Vec<_>>()
                .join(", ");
            if emitted.insert(statement.clone()) {
                counter += 1;
                facts.push(FactView {
                    id: derived_id("logical-form", counter),
                    statement,
                    supports,
                    rule: Some(RULE.to_owned()),
                });
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        let unresolved = if count == 0 {
            vec![self.form.clone()]
        } else {
            Vec::new()
        };
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved,
            explanations: vec![explanation_for(
                RULE,
                count,
                "bindings from exact execution",
            )],
        })
    }
}

/// Temporal reasoning over valid/observation time (§24.2): keeps evidence
/// whose `valid_from`/`valid_to` item metadata overlaps the window (RFC3339
/// lexicographic order; absent bounds are open). Supersession and revision
/// chains are future work; the window decision is recorded verbatim.
#[derive(Debug, Clone, Default)]
pub struct TemporalReasoner {
    /// Inclusive window start; `None` means open.
    pub from: Option<String>,
    /// Inclusive window end; `None` means open.
    pub to: Option<String>,
}

impl TemporalReasoner {
    /// Creates the reasoner for `from..=to` (either bound may be open).
    #[must_use]
    pub fn new(from: Option<String>, to: Option<String>) -> Self {
        Self { from, to }
    }

    fn overlaps(&self, metadata: &crate::evidence::Metadata) -> bool {
        let valid_from = metadata.get("valid_from");
        let valid_to = metadata.get("valid_to");
        if let (Some(item_from), Some(window_to)) = (valid_from, &self.to) {
            if item_from.as_str() > window_to.as_str() {
                return false;
            }
        }
        if let (Some(item_to), Some(window_from)) = (valid_to, &self.from) {
            if item_to.as_str() < window_from.as_str() {
                return false;
            }
        }
        true
    }
}

#[async_trait::async_trait]
impl Reasoner for TemporalReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        evidence: EvidenceSet,
        _ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE: &str = "temporal-window";
        let total = evidence.items.len();
        let mut kept = EvidenceSet {
            items: Vec::with_capacity(total),
            relations: evidence.relations.clone(),
            metadata: evidence.metadata.clone(),
        };
        let mut dropped = Vec::new();
        for item in evidence.items {
            if self.overlaps(&item.metadata) {
                kept.items.push(item);
            } else {
                dropped.push(item.id);
            }
        }
        let summary = format!(
            "{RULE}: kept {} of {total} under window [{}, {}]",
            kept.items.len(),
            self.from.as_deref().unwrap_or("open"),
            self.to.as_deref().unwrap_or("open"),
        );
        Ok(ReasoningOutput {
            evidence: kept,
            derived_facts: Vec::new(),
            unresolved: Vec::new(),
            explanations: vec![Explanation {
                summary,
                rules: vec![RULE.to_owned()],
                validation: dropped
                    .iter()
                    .map(|id| format!("dropped {id}: outside window"))
                    .collect(),
                ..Explanation::default()
            }],
        })
    }
}

/// Provenance-aware derivation tracing (§24.2): follows `derived_from`
/// links transitively and names the full support chain on derived facts,
/// adding `DerivedFrom` relations (support → item) to the evidence.
#[derive(Debug, Clone, Default)]
pub struct ProvenanceReasoner;

#[async_trait::async_trait]
impl Reasoner for ProvenanceReasoner {
    async fn reason(
        &self,
        _query: &QueryRequest,
        mut evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE: &str = "provenance-trace";
        let ids: BTreeSet<&str> = evidence.items.iter().map(|item| item.id.as_str()).collect();
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        for item in &evidence.items {
            if item.provenance.is_empty() {
                continue;
            }
            let mut chain = Vec::new();
            let mut stack: Vec<&str> = item
                .provenance
                .iter()
                .flat_map(|provenance| provenance.derived_from.iter().map(String::as_str))
                .collect();
            while let Some(next) = stack.pop() {
                if !chain.contains(&next.to_owned()) {
                    chain.push(next.to_owned());
                    if let Some(source) = evidence.get(next) {
                        for provenance in &source.provenance {
                            for ancestor in &provenance.derived_from {
                                if ids.contains(ancestor.as_str()) {
                                    stack.push(ancestor.as_str());
                                }
                            }
                        }
                    }
                }
            }
            if chain.is_empty() {
                continue;
            }
            counter += 1;
            let mut supports = vec![item.id.clone()];
            supports.extend(chain.iter().cloned());
            facts.push(FactView {
                id: derived_id("provenance", counter),
                statement: format!("{} derived from {}", item.id, chain.join(", ")),
                supports,
                rule: Some(RULE.to_owned()),
            });
            for support in &chain {
                evidence.relations.push(crate::evidence::EvidenceRelation {
                    source: support.clone(),
                    target: item.id.clone(),
                    relation: crate::evidence::RelationKind::DerivedFrom,
                });
            }
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![explanation_for(RULE, count, "transitive support chains")],
        })
    }
}

/// Expected shape of one LLM derivation (validated, never trusted blindly).
const DERIVATION_SCHEMA_NAME: &str = "derivation";

fn derivation_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "derivations": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "statement": {"type": "string"},
                        "supports": {"type": "array", "items": {"type": "string"}},
                        "rule": {"type": "string"}
                    },
                    "required": ["statement", "supports", "rule"]
                }
            }
        },
        "required": ["derivations"]
    })
}

/// LLM-assisted reasoner: optional agentstream adapter with validated output.
///
/// Disabled (`backend: None`) by default and [`Error::Unavailable`] when not
/// enabled. Every derivation is schema-checked — non-empty statement, rule,
/// and supports that all reference known evidence IDs — and anything else
/// fails closed with [`Error::validation`].
#[derive(Debug, Clone)]
pub struct LlmReasoner {
    /// Connection holding the optional backend handle.
    pub connection: LlmConnection,
    /// Token budget for one derivation call.
    pub max_tokens: u32,
}

impl LlmReasoner {
    /// Creates the adapter over `connection`.
    #[must_use]
    pub fn new(connection: LlmConnection) -> Self {
        Self {
            connection,
            max_tokens: 512,
        }
    }

    /// Overrides the token budget.
    #[must_use]
    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }
}

fn render_triples(evidence: &EvidenceSet) -> String {
    evidence
        .items
        .iter()
        .map(|item| match &item.content {
            crate::evidence::EvidenceContent::Triple(triple) => {
                format!("{} {} {}", triple.subject, triple.predicate, triple.object)
            }
            crate::evidence::EvidenceContent::Text(text)
            | crate::evidence::EvidenceContent::Summary(text) => text.clone(),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait::async_trait]
impl Reasoner for LlmReasoner {
    async fn reason(
        &self,
        query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        const RULE_PREFIX: &str = "llm";
        let backend = self.connection.require_backend()?;
        let prompt = format!(
            "Derive new facts for query '{}'.\nKnown evidence ids: {}.\nEvidence:\n{}",
            query.text,
            evidence
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            render_triples(&evidence),
        );
        let request = self.connection.backend_request(
            prompt.as_str(),
            Some("graphrag-reasoner"),
            Some(self.max_tokens),
            None,
            Some(derivation_schema()),
            Some(DERIVATION_SCHEMA_NAME),
            Vec::new(),
        );
        let abort = AbortSignal::new();
        let response = backend
            .complete(request, &abort)
            .await
            .map_err(|error| match error {
                crate::llm::BackendError::Aborted => Error::Unavailable {
                    operation: "agentstream LLM call aborted".to_owned(),
                },
                crate::llm::BackendError::Unavailable { detail } => {
                    Error::Unavailable { operation: detail }
                }
                crate::llm::BackendError::Request { detail } => Error::query(detail),
            })?;
        let body: serde_json::Value = match response.parsed_data {
            Some(data) => data,
            None => serde_json::from_str(response.text.as_str()).map_err(|_| {
                Error::validation("llm derivation failed schema validation: not JSON")
            })?,
        };
        let known: BTreeSet<&str> = evidence.items.iter().map(|item| item.id.as_str()).collect();
        let derivations = body
            .get("derivations")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                Error::validation("llm derivation failed schema validation: missing derivations[]")
            })?;
        let mut facts = Vec::new();
        let mut counter = 0_usize;
        for (index, derivation) in derivations.iter().enumerate() {
            let statement = derivation
                .get("statement")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            let rule = derivation
                .get("rule")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            let supports: Option<Vec<String>> = derivation.get("supports").and_then(|value| {
                value.as_array().map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
            });
            if statement.is_empty()
                || rule.is_empty()
                || supports.as_ref().is_none_or(Vec::is_empty)
            {
                return Err(Error::validation(format!(
                    "llm derivation failed schema validation: derivation {index} needs statement, supports, rule"
                )));
            }
            let supports = supports.unwrap_or_default();
            let unknown: Vec<&str> = supports
                .iter()
                .map(String::as_str)
                .filter(|id| !known.contains(id))
                .collect();
            if !unknown.is_empty() {
                return Err(Error::validation(format!(
                    "llm derivation failed schema validation: unknown supports {}",
                    unknown.join(", ")
                )));
            }
            counter += 1;
            facts.push(FactView {
                id: derived_id("llm", counter),
                statement: statement.to_owned(),
                supports,
                rule: Some(format!("{RULE_PREFIX}:{rule}")),
            });
        }
        let facts = cap_facts(facts, ctx);
        let count = facts.len();
        Ok(ReasoningOutput {
            evidence,
            derived_facts: facts,
            unresolved: Vec::new(),
            explanations: vec![explanation_for("llm-derivation", count, "schema-validated")],
        })
    }
}

/// Runs several reasoners in order and merges their outputs, capped at the
/// reasoning budget. Deterministic: order is the registration order.
#[derive(Default)]
pub struct CompositeReasoner {
    reasoners: Vec<Box<dyn Reasoner>>,
}

impl CompositeReasoner {
    /// Creates an empty chain.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a reasoner to the chain.
    #[must_use]
    pub fn with_reasoner(mut self, reasoner: impl Reasoner + 'static) -> Self {
        self.reasoners.push(Box::new(reasoner));
        self
    }
}

#[async_trait::async_trait]
impl Reasoner for CompositeReasoner {
    async fn reason(
        &self,
        query: &QueryRequest,
        mut evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        let mut output = ReasoningOutput {
            evidence: std::mem::take(&mut evidence),
            ..ReasoningOutput::default()
        };
        for reasoner in &self.reasoners {
            // Each stage sees the accumulated evidence (relations included).
            let mut stage = reasoner.reason(query, output.evidence, ctx).await?;
            output.evidence = stage.evidence;
            output.derived_facts.append(&mut stage.derived_facts);
            output.unresolved.append(&mut stage.unresolved);
            output.explanations.append(&mut stage.explanations);
        }
        output.derived_facts = cap_facts(output.derived_facts, ctx);
        Ok(output)
    }
}

impl std::fmt::Debug for CompositeReasoner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompositeReasoner")
            .field("stages", &self.reasoners.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{Evidence, EvidenceContent, EvidenceSet, RdfTriple};

    fn triple(id: &str, subject: &str, predicate: &str, object: &str) -> Evidence {
        Evidence::new(
            id,
            EvidenceContent::Triple(RdfTriple {
                subject: subject.to_owned(),
                predicate: predicate.to_owned(),
                object: object.to_owned(),
                graph: None,
                statement: None,
            }),
        )
        .expect("test ids are valid")
    }

    fn micro_graph() -> EvidenceSet {
        EvidenceSet {
            items: vec![
                triple("t1", "urn:ex:acme", RDF_TYPE, "urn:ex:Manufacturer"),
                triple(
                    "t2",
                    "urn:ex:Manufacturer",
                    RDFS_SUBCLASS_OF,
                    "urn:ex:Organization",
                ),
                triple(
                    "t3",
                    "urn:ex:Organization",
                    RDFS_SUBCLASS_OF,
                    "urn:ex:Agent",
                ),
                triple("t4", "urn:ex:acme", "urn:ex:manufactures", "urn:ex:widget"),
            ],
            relations: Vec::new(),
            metadata: crate::evidence::Metadata::new(),
        }
    }

    fn ctx() -> (QueryRequest, ReasoningContext) {
        (
            QueryRequest::new("q", "what is acme?"),
            ReasoningContext::default(),
        )
    }

    #[tokio::test]
    async fn subclass_transitive_with_supports() {
        let (query, ctx) = ctx();
        let output = SubclassReasoner
            .reason(&query, micro_graph(), &ctx)
            .await
            .expect("reason");
        let statements: Vec<&str> = output
            .derived_facts
            .iter()
            .map(|fact| fact.statement.as_str())
            .collect();
        assert!(statements.contains(
            &"urn:ex:acme http://www.w3.org/1999/02/22-rdf-syntax-ns#type urn:ex:Organization"
        ));
        assert!(statements
            .contains(&"urn:ex:acme http://www.w3.org/1999/02/22-rdf-syntax-ns#type urn:ex:Agent"));
        for fact in &output.derived_facts {
            assert!(!fact.supports.is_empty());
            assert_eq!(fact.rule.as_deref(), Some("rdfs:subClassOf-transitivity"));
        }
    }

    #[tokio::test]
    async fn datalog_joins_body_atoms() {
        let (query, ctx) = ctx();
        let reasoner = DatalogReasoner::new(vec![DatalogRule {
            name: "supplies".to_owned(),
            head: TriplePatternRef {
                subject: "?maker".to_owned(),
                predicate: "urn:ex:supplies".to_owned(),
                object: "?product".to_owned(),
            },
            body: vec![
                TriplePatternRef {
                    subject: "?maker".to_owned(),
                    predicate: "urn:ex:manufactures".to_owned(),
                    object: "?product".to_owned(),
                },
                TriplePatternRef {
                    subject: "?product".to_owned(),
                    predicate: RDF_TYPE.to_owned(),
                    object: "?class".to_owned(),
                },
            ],
        }]);
        let mut evidence = micro_graph();
        evidence
            .items
            .push(triple("t5", "urn:ex:widget", RDF_TYPE, "urn:ex:Product"));
        let output = reasoner
            .reason(&query, evidence, &ctx)
            .await
            .expect("reason");
        assert_eq!(output.derived_facts.len(), 1);
        assert_eq!(
            output.derived_facts[0].statement,
            "urn:ex:acme urn:ex:supplies urn:ex:widget"
        );
        assert_eq!(output.derived_facts[0].rule.as_deref(), Some("supplies"));
    }

    #[tokio::test]
    async fn logical_form_and_binds() {
        let (query, ctx) = ctx();
        let reasoner = LogicalFormReasoner::new(LogicalForm::And(vec![
            LogicalForm::TriplePattern(TriplePatternRef {
                subject: "?who".to_owned(),
                predicate: RDF_TYPE.to_owned(),
                object: "urn:ex:Manufacturer".to_owned(),
            }),
            LogicalForm::TriplePattern(TriplePatternRef {
                subject: "?who".to_owned(),
                predicate: "urn:ex:manufactures".to_owned(),
                object: "?what".to_owned(),
            }),
        ]));
        let output = reasoner
            .reason(&query, micro_graph(), &ctx)
            .await
            .expect("reason");
        assert!(output.unresolved.is_empty());
        assert_eq!(output.derived_facts.len(), 1);
        assert!(output.derived_facts[0].statement.contains("urn:ex:acme"));
    }

    #[tokio::test]
    async fn owl_equivalence_propagates_types_and_properties() {
        let (query, ctx) = ctx();
        let mut evidence = micro_graph();
        evidence.items.push(triple(
            "t-eqc",
            "urn:ex:Manufacturer",
            OWL_EQUIVALENT_CLASS,
            "urn:ex:Maker",
        ));
        evidence.items.push(triple(
            "t-eqp",
            "urn:ex:manufactures",
            OWL_EQUIVALENT_PROPERTY,
            "urn:ex:produces",
        ));
        let output = OwlReasoner
            .reason(&query, evidence, &ctx)
            .await
            .expect("owl");
        let statements: Vec<String> = output
            .derived_facts
            .iter()
            .map(|fact| fact.statement.clone())
            .collect();
        assert!(statements.contains(&format!(
            "urn:ex:Maker {OWL_EQUIVALENT_CLASS} urn:ex:Manufacturer"
        )));
        assert!(statements.contains(&format!("urn:ex:acme {RDF_TYPE} urn:ex:Maker")));
        assert!(statements
            .iter()
            .any(|statement| statement == "urn:ex:acme urn:ex:produces urn:ex:widget"));
        for fact in &output.derived_facts {
            assert!(!fact.supports.is_empty());
            assert!(fact
                .rule
                .as_deref()
                .is_some_and(|rule| rule.starts_with("owl:")));
        }
        let typed = output
            .derived_facts
            .iter()
            .find(|fact| fact.statement.ends_with("urn:ex:Maker"))
            .expect("propagated type");
        assert!(typed.supports.contains(&"t1".to_owned()));
        assert!(typed.supports.contains(&"t-eqc".to_owned()));
    }

    #[tokio::test]
    async fn owl_same_as_closes_and_replaces() {
        let (query, ctx) = ctx();
        let evidence = EvidenceSet {
            items: vec![
                triple("s1", "urn:ex:a", OWL_SAME_AS, "urn:ex:b"),
                triple("s2", "urn:ex:b", OWL_SAME_AS, "urn:ex:c"),
                triple("t1", "urn:ex:b", RDF_TYPE, "urn:ex:Manufacturer"),
            ],
            relations: Vec::new(),
            metadata: crate::evidence::Metadata::new(),
        };
        let output = OwlReasoner
            .reason(&query, evidence, &ctx)
            .await
            .expect("owl");
        let statements: Vec<String> = output
            .derived_facts
            .iter()
            .map(|fact| fact.statement.clone())
            .collect();
        // Symmetry and transitivity close the equality.
        assert!(statements.contains(&format!("urn:ex:b {OWL_SAME_AS} urn:ex:a")));
        assert!(statements.contains(&format!("urn:ex:a {OWL_SAME_AS} urn:ex:c")));
        // Replacement moves the type assertion onto the canonical member.
        assert!(statements.contains(&format!("urn:ex:a {RDF_TYPE} urn:ex:Manufacturer")));
        // Never reflexive, never unsupported.
        for fact in &output.derived_facts {
            let parts: Vec<&str> = fact.statement.split_whitespace().collect();
            assert_eq!(parts.len(), 3);
            if parts[1] == OWL_SAME_AS {
                assert_ne!(parts[0], parts[2]);
            }
            assert!(!fact.supports.is_empty());
            assert_eq!(fact.rule.as_deref(), Some("owl:sameAs"));
        }
        let moved = output
            .derived_facts
            .iter()
            .find(|fact| fact.statement.ends_with("urn:ex:Manufacturer"))
            .expect("replaced type");
        assert!(moved.supports.contains(&"t1".to_owned()));
        assert!(moved.supports.contains(&"s1".to_owned()));
    }

    #[tokio::test]
    async fn owl_property_characteristics_derive() {
        let (query, ctx) = ctx();
        let evidence = EvidenceSet {
            items: vec![
                triple("d-trans", "urn:ex:makes", RDF_TYPE, OWL_TRANSITIVE_PROPERTY),
                triple("d-sym", "urn:ex:sibling", RDF_TYPE, OWL_SYMMETRIC_PROPERTY),
                triple(
                    "d-inv",
                    "urn:ex:manufactures",
                    OWL_INVERSE_OF,
                    "urn:ex:madeBy",
                ),
                triple("f1", "urn:ex:acme", "urn:ex:makes", "urn:ex:parts"),
                triple("f2", "urn:ex:parts", "urn:ex:makes", "urn:ex:widget"),
                triple("f3", "urn:ex:acme", "urn:ex:sibling", "urn:ex:eurocorp"),
                triple("f4", "urn:ex:acme", "urn:ex:manufactures", "urn:ex:gizmo"),
            ],
            relations: Vec::new(),
            metadata: crate::evidence::Metadata::new(),
        };
        let output = OwlReasoner
            .reason(&query, evidence, &ctx)
            .await
            .expect("owl");
        let statements: Vec<String> = output
            .derived_facts
            .iter()
            .map(|fact| fact.statement.clone())
            .collect();
        assert!(statements
            .iter()
            .any(|statement| statement == "urn:ex:acme urn:ex:makes urn:ex:widget"));
        assert!(statements
            .iter()
            .any(|statement| statement == "urn:ex:eurocorp urn:ex:sibling urn:ex:acme"));
        assert!(statements
            .iter()
            .any(|statement| statement == "urn:ex:gizmo urn:ex:madeBy urn:ex:acme"));
        assert!(statements.contains(&format!(
            "urn:ex:madeBy {OWL_INVERSE_OF} urn:ex:manufactures"
        )));
        let transitive = output
            .derived_facts
            .iter()
            .find(|fact| fact.rule.as_deref() == Some("owl:TransitiveProperty"))
            .expect("transitive fact");
        for support in ["f1", "f2", "d-trans"] {
            assert!(
                transitive.supports.contains(&support.to_owned()),
                "chain support {support}: {:?}",
                transitive.supports
            );
        }
    }

    #[test]
    fn entailment_profile_defaults_off() {
        let profile = EntailmentProfile::default();
        assert!(!profile.rdfs);
        assert!(profile.rules.is_empty());
        assert!(!profile.temporal);
        assert!(!profile.provenance_aware);
    }
}
