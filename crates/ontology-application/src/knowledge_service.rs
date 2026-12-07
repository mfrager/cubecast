//! Knowledge maintenance: ontology proposals, alignment, validated commit
//! (Phase 5: design §§13-15).
//!
//! The proposal/validate/commit cycle is enforced: commits require a
//! validated proposal (when `require_validation_before_commit` holds, the
//! default), mappings accept only exact relations, and OWL writes never
//! overwrite differing definitions silently — conflicts fail instead.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use ontology_core::command::{CollectionResult, CommandResult, KnowledgeCommand};
use ontology_core::error::{Error, Result};
use ontology_core::id::{Id, OperationId};
use ontology_core::model::Resolution;
use ontology_core::namespace::{FOAF, PROV, SCHEMA};
use ontology_core::ontology_build::{
    check_ontology_ir, into_owl, CompetencyQuestion, MappingRelation, MappingStatus,
    OntologyMapping, OntologyProposal, ProposalStatus,
};
use ontology_core::owl::OntologyManager;
use ontology_core::rdf::RdfStore;
use ontology_owl::OwlManager;

use crate::instance::InstanceService;
use crate::service::ApplicationService;

/// Well-known alignment targets: `(local-name, namespace, relation)`.
/// Only exact (case-insensitive) label matches propose equivalences.
const KNOWN_TERMS: &[(&str, &str, MappingRelation)] = &[
    ("organization", SCHEMA, MappingRelation::ExactMatch),
    ("person", SCHEMA, MappingRelation::ExactMatch),
    ("product", SCHEMA, MappingRelation::ExactMatch),
    ("place", SCHEMA, MappingRelation::ExactMatch),
    ("event", SCHEMA, MappingRelation::ExactMatch),
    ("entity", PROV, MappingRelation::ExactMatch),
    ("activity", PROV, MappingRelation::ExactMatch),
    ("agent", PROV, MappingRelation::ExactMatch),
    ("person", FOAF, MappingRelation::ExactMatch),
    ("organization", FOAF, MappingRelation::ExactMatch),
    ("agent", FOAF, MappingRelation::ExactMatch),
];

/// Proposal, mapping, and validated-commit orchestration.
pub struct KnowledgeService {
    store: Arc<dyn RdfStore>,
    instances: InstanceService,
    owl: Arc<OwlManager>,
    proposals: RwLock<BTreeMap<String, OntologyProposal>>,
    mappings: RwLock<BTreeMap<String, OntologyMapping>>,
    require_validation: bool,
}

impl KnowledgeService {
    /// Creates the service; validation is required before commit.
    #[must_use]
    pub fn new(store: Arc<dyn RdfStore>, owl: Arc<OwlManager>) -> Self {
        Self {
            instances: InstanceService::new(Arc::clone(&store)),
            store,
            owl,
            proposals: RwLock::new(BTreeMap::new()),
            mappings: RwLock::new(BTreeMap::new()),
            require_validation: true,
        }
    }

    /// Sets whether commits require a validated proposal.
    pub fn set_require_validation(&mut self, require: bool) {
        self.require_validation = require;
    }

    /// Dispatches one [`KnowledgeCommand`].
    pub async fn execute(&self, command: KnowledgeCommand) -> Result<CommandResult> {
        match command {
            KnowledgeCommand::OntologyPropose { ir, competency } => {
                let proposal = OntologyProposal {
                    id: Id::new(format!("urn:onto:proposal:{}", OperationId::generate()))
                        .expect("generated proposal IRIs are valid"),
                    ir,
                    version: "1".to_owned(),
                    status: ProposalStatus::Proposed,
                    issues: Vec::new(),
                    competency,
                };
                let id = proposal.id.clone();
                write(&self.proposals)?.insert(id.to_string(), proposal.clone());
                resource("ontology_proposal", &id, &proposal)
            }
            KnowledgeCommand::OntologyGet { id } => {
                let proposal = self.proposal(&id)?;
                resource("ontology_proposal", &id, &proposal)
            }
            KnowledgeCommand::OntologyProposalList => {
                let proposals = read(&self.proposals)?;
                collection(proposals.values().collect())
            }
            KnowledgeCommand::OntologyValidate { id } => {
                let validated = self.validate_proposal(&id).await?;
                resource("ontology_proposal", &id, &validated)
            }
            KnowledgeCommand::OntologyCommit { id } => {
                let committed = self.commit_proposal(&id).await?;
                resource("ontology_proposal", &id, &committed)
            }
            KnowledgeCommand::MappingPropose {
                source,
                target,
                relation,
                confidence,
                evidence,
            } => {
                if !(0.0..=1.0).contains(&confidence) {
                    return Err(Error::validation("mapping confidence must be in 0.0..=1.0"));
                }
                let mapping = OntologyMapping {
                    id: Id::new(format!("urn:onto:mapping:{}", OperationId::generate()))
                        .expect("generated mapping IRIs are valid"),
                    source,
                    target,
                    relation,
                    confidence,
                    evidence,
                    status: MappingStatus::Candidate,
                };
                let id = mapping.id.clone();
                write(&self.mappings)?.insert(id.to_string(), mapping.clone());
                resource("ontology_mapping", &id, &mapping)
            }
            KnowledgeCommand::MappingList => {
                let mappings = read(&self.mappings)?;
                collection(mappings.values().collect())
            }
            KnowledgeCommand::MappingAccept { id } => {
                let mut mappings = write(&self.mappings)?;
                let mapping = mappings
                    .get_mut(id.as_str())
                    .ok_or_else(|| Error::NotFound {
                        kind: "ontology_mapping",
                        id: id.to_string(),
                    })?;
                mapping.accept()?;
                resource("ontology_mapping", &id, &mapping.clone())
            }
            KnowledgeCommand::MappingReject { id } => {
                let mut mappings = write(&self.mappings)?;
                let mapping = mappings
                    .get_mut(id.as_str())
                    .ok_or_else(|| Error::NotFound {
                        kind: "ontology_mapping",
                        id: id.to_string(),
                    })?;
                mapping.reject()?;
                resource("ontology_mapping", &id, &mapping.clone())
            }
            KnowledgeCommand::AlignLabel { label, local } => {
                let mapping = self.align(&label, &local)?;
                let id = mapping.id.clone();
                write(&self.mappings)?.insert(id.to_string(), mapping.clone());
                resource("ontology_mapping", &id, &mapping)
            }
            KnowledgeCommand::InstanceResolve { label, candidates } => {
                let resolution = self.instances.resolve_candidate(&label, &candidates)?;
                resource_resolution(&resolution)
            }
            KnowledgeCommand::RelationshipRetire {
                subject,
                predicate,
                object,
                graph,
            } => {
                let retired = self.instances.retire_relationship(
                    &subject,
                    &predicate,
                    object.as_ref(),
                    graph.as_ref(),
                )?;
                if retired == 0 {
                    return Err(Error::NotFound {
                        kind: "statement",
                        id: format!("{} {}", subject.as_str(), predicate.as_str()),
                    });
                }
                Ok(CommandResult::Report(
                    ontology_core::command::OperationReport {
                        operation: "retire_relationship".to_owned(),
                        affected: retired,
                        message: Some("relationship retired explicitly".to_owned()),
                    },
                ))
            }
        }
    }

    /// Proposes an alignment for `label`: exact well-known matches become
    /// `ExactMatch` candidates; overlaps become `CloseMatch`; the rest stay
    /// `RelatedMatch` candidates. Nothing is accepted here.
    fn align(&self, label: &str, local: &Id) -> Result<OntologyMapping> {
        let wanted = label.trim().to_lowercase();
        if wanted.is_empty() {
            return Err(Error::validation("alignment label must not be empty"));
        }
        let mut best: Option<(&str, MappingRelation, f32)> = None;
        for (name, namespace, relation) in KNOWN_TERMS {
            if wanted == *name {
                best = Some((namespace, *relation, 1.0));
                break;
            }
            let hit = wanted.contains(name) || name.contains(wanted.as_str());
            if hit && best.is_none() {
                best = Some((namespace, MappingRelation::CloseMatch, 0.5));
            }
        }
        let (namespace, relation, confidence) =
            best.unwrap_or((SCHEMA, MappingRelation::RelatedMatch, 0.2));
        let target_name = if relation == MappingRelation::RelatedMatch {
            "Thing"
        } else {
            KNOWN_TERMS
                .iter()
                .find(|(name, ns, _)| {
                    *ns == namespace
                        && (wanted == *name
                            || wanted.contains(name)
                            || name.contains(wanted.as_str()))
                })
                .map(|(name, _, _)| *name)
                .unwrap_or("Thing")
        };
        Ok(OntologyMapping {
            id: Id::new(format!("urn:onto:mapping:{}", OperationId::generate()))
                .expect("generated mapping IRIs are valid"),
            source: local.clone(),
            target: Id::new(format!("{namespace}{target_name}"))
                .map_err(|_| Error::validation("well-known target is not a valid IRI"))?,
            relation,
            confidence,
            evidence: Vec::new(),
            status: MappingStatus::Candidate,
        })
    }

    fn proposal(&self, id: &Id) -> Result<OntologyProposal> {
        read(&self.proposals)?
            .get(id.as_str())
            .cloned()
            .ok_or_else(|| Error::NotFound {
                kind: "ontology_proposal",
                id: id.to_string(),
            })
    }

    async fn validate_proposal(&self, id: &Id) -> Result<OntologyProposal> {
        let mut proposal = self.proposal(id)?;
        let mut issues = check_ontology_ir(&proposal.ir);
        issues.extend(self.competency_smoke(&proposal.competency).await);
        proposal.validate(issues)?;
        write(&self.proposals)?.insert(id.to_string(), proposal.clone());
        Ok(proposal)
    }

    /// Runs each competency question as a read-only SELECT/ASK: unparsable or
    /// non-read queries become validation issues. Correctness is eval-time
    /// (deferred); this gates expressibility only.
    async fn competency_smoke(&self, questions: &[CompetencyQuestion]) -> Vec<String> {
        let mut issues = Vec::new();
        for question in questions {
            let trimmed = question.sparql.trim().to_ascii_uppercase();
            if !(trimmed.starts_with("SELECT") || trimmed.starts_with("ASK")) {
                issues.push(format!(
                    "competency question {} must be a SELECT or ASK query",
                    question.id.as_str()
                ));
                continue;
            }
            if let Err(error) = self.store.query(&question.sparql) {
                issues.push(format!(
                    "competency question {} does not execute: {error}",
                    question.id.as_str()
                ));
            }
        }
        issues
    }

    async fn commit_proposal(&self, id: &Id) -> Result<OntologyProposal> {
        if !self.require_validation {
            let current = self.proposal(id)?;
            if current.status == ProposalStatus::Proposed {
                // Opt-out still runs the checks: commit folds validate and
                // commit into one explicit step, issues still reject.
                self.validate_proposal(id).await?;
            }
        }
        let mut proposal = self.proposal(id)?;
        if self.require_validation && proposal.status != ProposalStatus::Validated {
            return Err(Error::validation(format!(
                "require_validation_before_commit: proposal {} is {:?}, not validated",
                id.as_str(),
                proposal.status
            )));
        }
        let (classes, properties) = into_owl(&proposal.ir)?;
        for class in classes {
            self.create_class_unless_same(&class).await?;
        }
        for property in properties {
            self.create_property_unless_same(&property).await?;
        }
        proposal.commit()?;
        write(&self.proposals)?.insert(id.to_string(), proposal.clone());
        Ok(proposal)
    }

    /// Creates a class unless an identical one exists; differing definitions
    /// conflict instead of overwriting.
    async fn create_class_unless_same(&self, class: &ontology_core::owl::OwlClass) -> Result<()> {
        match self.owl.get_class(&class.id).await {
            Ok(existing) => {
                if existing == *class {
                    Ok(())
                } else {
                    Err(Error::Conflict {
                        kind: "owl_class",
                        id: class.id.to_string(),
                    })
                }
            }
            Err(Error::NotFound { .. }) => {
                self.owl.create_class(class.clone()).await?;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Creates a property unless an identical one exists; differing
    /// definitions conflict instead of overwriting.
    async fn create_property_unless_same(
        &self,
        property: &ontology_core::owl::OwlProperty,
    ) -> Result<()> {
        match self.owl.get_property(&property.id).await {
            Ok(existing) => {
                if existing == *property {
                    Ok(())
                } else {
                    Err(Error::Conflict {
                        kind: "owl_property",
                        id: property.id.to_string(),
                    })
                }
            }
            Err(Error::NotFound { .. }) => {
                self.owl.create_property(property.clone()).await?;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

fn read<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockReadGuard<'_, T>> {
    lock.read().map_err(|_| Error::Storage {
        detail: "knowledge registry lock poisoned".to_owned(),
    })
}

fn write<T>(lock: &RwLock<T>) -> Result<std::sync::RwLockWriteGuard<'_, T>> {
    lock.write().map_err(|_| Error::Storage {
        detail: "knowledge registry lock poisoned".to_owned(),
    })
}

fn resource<T: serde::Serialize>(kind: &str, id: &Id, value: &T) -> Result<CommandResult> {
    Ok(CommandResult::Resource(ApplicationService::resource(
        id, kind, value,
    )?))
}

fn collection<T: serde::Serialize>(values: Vec<&T>) -> Result<CommandResult> {
    let count = values.len();
    let items = values
        .iter()
        .map(|value| serde_json::to_value(value).map_err(Error::serialization))
        .collect::<Result<Vec<_>>>()?;
    Ok(CommandResult::Collection(CollectionResult {
        count,
        items,
        limit: count,
        offset: 0,
    }))
}

fn resource_resolution(resolution: &Resolution) -> Result<CommandResult> {
    let id = match resolution {
        Resolution::Existing { id, .. } => id.clone(),
        Resolution::New { proposed_id } => proposed_id.clone(),
        Resolution::Ambiguous { candidates } => candidates
            .first()
            .cloned()
            .unwrap_or_else(|| Id::new("urn:onto:entity:ambiguous").expect("static IRI")),
        Resolution::NeedsReview { .. } => Id::new("urn:onto:entity:review").expect("static IRI"),
    };
    Ok(CommandResult::Resource(ApplicationService::resource(
        &id,
        "resolution",
        resolution,
    )?))
}
