//! Phase 5 acceptance: ontology proposals validate then commit, alignment
//! stays exact-only, resolution never mutates, and retirement is explicit.
//!
//! Mock-LLM policy: nothing here touches the LLM hook; proposal review is
//! structural plus a read-only competency smoke. Eval-time execution of
//! populated knowledge graphs is deferred per §§31-32.

use ontology_application::ApplicationService;
use ontology_core::command::{
    CollectionResult, Command, CommandResult, KnowledgeCommand, OntologyCommand, RdfCommand,
};
use ontology_core::error::Error;
use ontology_core::id::Id;
use ontology_core::model::{NewInstance, Resolution, StatementInput, Term};
use ontology_core::ontology_build::{
    ClassDefinition, ClassExpression, CompetencyQuestion, MappingRelation, OntologyAxiom,
    OntologyIr, OntologyProposal, ProposalStatus,
};
use ontology_core::rdf::OntologyService;
use ontology_core::KnowledgeConfig;
use ontology_integration_tests::memory_store_handle;

fn service() -> ApplicationService {
    ApplicationService::new(memory_store_handle())
}

fn org_id(local: &str) -> Id {
    Id::new(format!("urn:example:org:{local}")).expect("org IRI")
}

fn organization_ir() -> OntologyIr {
    OntologyIr {
        id: Id::new("urn:example:org:build:1").expect("build IRI"),
        version: "1".to_owned(),
        terms: Vec::new(),
        classes: vec![ClassDefinition {
            id: org_id("Organization"),
            labels: Vec::new(),
            parents: Vec::new(),
            descriptions: Vec::new(),
        }],
        properties: Vec::new(),
        axioms: Vec::new(),
        mappings: Vec::new(),
    }
}

fn competency() -> Vec<CompetencyQuestion> {
    vec![CompetencyQuestion {
        id: Id::new("urn:example:q:orgs").expect("question"),
        description: "Which organizations exist?".to_owned(),
        sparql: "SELECT ?org WHERE { ?org a <urn:example:org:Organization> }".to_owned(),
    }]
}

fn proposal_id(result: CommandResult) -> Id {
    match result {
        CommandResult::Resource(resource) => Id::new(resource.id).expect("resource id parses"),
        other => panic!("expected a resource, got {other:?}"),
    }
}

fn proposal_of(result: CommandResult) -> OntologyProposal {
    match result {
        CommandResult::Resource(resource) => {
            serde_json::from_value(resource.resource).expect("proposal data")
        }
        other => panic!("expected a resource, got {other:?}"),
    }
}

async fn propose(service: &ApplicationService, ir: OntologyIr) -> Id {
    proposal_id(
        service
            .execute(Command::Knowledge(KnowledgeCommand::OntologyPropose {
                ir,
                competency: competency(),
            }))
            .await
            .expect("propose"),
    )
}

#[tokio::test]
async fn proposal_cycle_commits_validated_ontology() {
    let service = service();
    let id = propose(&service, organization_ir()).await;

    // Commit is refused before validation: no silent auto-commit.
    let refused = service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit {
            id: id.clone(),
        }))
        .await
        .expect_err("unvalidated commit refused");
    assert!(
        matches!(refused, Error::Validation { .. }),
        "unvalidated commit fails closed: {refused:?}"
    );

    let validated = proposal_of(
        service
            .execute(Command::Knowledge(KnowledgeCommand::OntologyValidate {
                id: id.clone(),
            }))
            .await
            .expect("validate"),
    );
    assert_eq!(validated.status, ProposalStatus::Validated);
    let committed = proposal_of(
        service
            .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit {
                id: id.clone(),
            }))
            .await
            .expect("commit"),
    );
    assert_eq!(committed.status, ProposalStatus::Committed);

    // The committed class is retrievable as OWL schema.
    assert!(matches!(
        service
            .execute(Command::Ontology(OntologyCommand::GetClass {
                id: org_id("Organization"),
            }))
            .await,
        Ok(CommandResult::Resource(_))
    ));

    // Recommitting an already-committed proposal is rejected.
    assert!(service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit { id }))
        .await
        .is_err());
}

#[tokio::test]
async fn conflicting_definitions_conflict_instead_of_overwriting() {
    let service = service();
    let id = propose(&service, organization_ir()).await;
    service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyValidate {
            id: id.clone(),
        }))
        .await
        .expect("validate");
    service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit { id }))
        .await
        .expect("first commit lands");

    // Same class IRI with a different hierarchy must conflict, not overwrite.
    let other_parent = org_id("Other");
    let redefined = OntologyIr {
        classes: vec![
            ClassDefinition {
                id: other_parent.clone(),
                labels: Vec::new(),
                parents: Vec::new(),
                descriptions: Vec::new(),
            },
            ClassDefinition {
                id: org_id("Organization"),
                labels: Vec::new(),
                parents: vec![other_parent],
                descriptions: Vec::new(),
            },
        ],
        ..organization_ir()
    };
    let second = propose(&service, redefined).await;
    service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyValidate {
            id: second.clone(),
        }))
        .await
        .expect("redefinition validates structurally");
    let conflict = service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit {
            id: second,
        }))
        .await
        .expect_err("conflict");
    assert!(
        matches!(conflict, Error::Conflict { .. }),
        "differing definitions conflict: {conflict:?}"
    );
}

#[tokio::test]
async fn validation_reports_cycles_and_competency() {
    let service = service();
    let class_a = org_id("A");
    let class_b = org_id("B");
    let cyclic = OntologyIr {
        classes: vec![
            ClassDefinition {
                id: class_a.clone(),
                labels: Vec::new(),
                parents: Vec::new(),
                descriptions: Vec::new(),
            },
            ClassDefinition {
                id: class_b.clone(),
                labels: Vec::new(),
                parents: Vec::new(),
                descriptions: Vec::new(),
            },
        ],
        axioms: vec![
            OntologyAxiom::SubClassOf {
                sub: ClassExpression::Named(class_a.clone()),
                sup: ClassExpression::Named(class_b.clone()),
            },
            OntologyAxiom::SubClassOf {
                sub: ClassExpression::Named(class_b),
                sup: ClassExpression::Named(class_a),
            },
        ],
        ..organization_ir()
    };
    let id = proposal_id(
        service
            .execute(Command::Knowledge(KnowledgeCommand::OntologyPropose {
                ir: cyclic,
                competency: vec![CompetencyQuestion {
                    id: Id::new("urn:example:q:bad").expect("question"),
                    description: "an update, not a question".to_owned(),
                    sparql: "DELETE WHERE { ?s ?p ?o }".to_owned(),
                }],
            }))
            .await
            .expect("propose"),
    );
    let rejected = proposal_of(
        service
            .execute(Command::Knowledge(KnowledgeCommand::OntologyValidate {
                id,
            }))
            .await
            .expect("validate runs"),
    );
    assert_eq!(rejected.status, ProposalStatus::Rejected);
    assert!(
        rejected.issues.iter().any(|issue| issue.contains("cycle")),
        "cycle reported: {:?}",
        rejected.issues
    );
    assert!(
        rejected
            .issues
            .iter()
            .any(|issue| issue.contains("SELECT or ASK")),
        "non-read competency reported: {:?}",
        rejected.issues
    );

    // Non-named expressions fail at compile with Unsupported, never silently.
    let complex = OntologyIr {
        classes: vec![ClassDefinition {
            id: org_id("Union"),
            labels: Vec::new(),
            parents: Vec::new(),
            descriptions: Vec::new(),
        }],
        axioms: vec![OntologyAxiom::EquivalentClasses(vec![
            ClassExpression::Named(org_id("Organization")),
            ClassExpression::Intersection(vec![]),
        ])],
        ..organization_ir()
    };
    let union_id = propose(&service, complex).await;
    service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyValidate {
            id: union_id.clone(),
        }))
        .await
        .expect("union validates structurally");
    let unsupported = service
        .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit {
            id: union_id,
        }))
        .await
        .expect_err("non-named expressions refuse to compile");
    assert!(
        matches!(unsupported, Error::Unsupported { .. }),
        "intersection fails loudly: {unsupported:?}"
    );
}

#[tokio::test]
async fn alignment_is_exact_only() {
    let service = service();
    let local = Id::new("urn:example:local:Org").expect("local");

    // Exact surface forms propose equivalences as reviewable candidates.
    let mapping_id = proposal_id(
        service
            .execute(Command::Knowledge(KnowledgeCommand::AlignLabel {
                label: "Organization".to_owned(),
                local: local.clone(),
            }))
            .await
            .expect("align"),
    );
    service
        .execute(Command::Knowledge(KnowledgeCommand::MappingAccept {
            id: mapping_id,
        }))
        .await
        .expect("exact accepted");

    // Close matches are proposed but never accepted as equivalences.
    let close_id = proposal_id(
        service
            .execute(Command::Knowledge(KnowledgeCommand::AlignLabel {
                label: "orgs".to_owned(),
                local,
            }))
            .await
            .expect("close align"),
    );
    let close = service
        .execute(Command::Knowledge(KnowledgeCommand::MappingAccept {
            id: close_id,
        }))
        .await
        .expect_err("close stays distinct");
    assert!(
        matches!(close, Error::Validation { .. }),
        "close matches stay distinct: {close:?}"
    );
}

#[tokio::test]
async fn mapping_propose_accept_reject_cycle() {
    let service = service();
    let mapping_id = proposal_id(
        service
            .execute(Command::Knowledge(KnowledgeCommand::MappingPropose {
                source: Id::new("urn:example:local:Thing").expect("source"),
                target: Id::new("https://schema.org/Thing").expect("target"),
                relation: MappingRelation::ExactMatch,
                confidence: 1.0,
                evidence: Vec::new(),
            }))
            .await
            .expect("propose mapping"),
    );
    // Out-of-range confidence is refused up front.
    assert!(service
        .execute(Command::Knowledge(KnowledgeCommand::MappingPropose {
            source: Id::new("urn:example:local:Thing").expect("source"),
            target: Id::new("https://schema.org/Thing").expect("target"),
            relation: MappingRelation::ExactMatch,
            confidence: 2.0,
            evidence: Vec::new(),
        }))
        .await
        .is_err());
    service
        .execute(Command::Knowledge(KnowledgeCommand::MappingAccept {
            id: mapping_id.clone(),
        }))
        .await
        .expect("accept");
    // Accepted mappings cannot move again: lifecycle only moves forward.
    assert!(service
        .execute(Command::Knowledge(KnowledgeCommand::MappingReject {
            id: mapping_id
        }))
        .await
        .is_err());

    match service
        .execute(Command::Knowledge(KnowledgeCommand::MappingList))
        .await
        .expect("list")
    {
        CommandResult::Collection(CollectionResult { count, .. }) => {
            assert!(count >= 1, "mappings are listed");
        }
        other => panic!("expected a collection, got {other:?}"),
    }
}

#[tokio::test]
async fn resolution_never_mutates_and_retirement_is_explicit() {
    let service = service();
    let acme = Id::new("urn:example:acme").expect("acme");
    service
        .execute(Command::Rdf(RdfCommand::CreateInstance(
            NewInstance::new(acme.clone())
                .with_type(org_id("Organization"))
                .with_property(
                    Id::new("urn:example:name").expect("predicate"),
                    Term::string("Acme Corporation"),
                ),
        )))
        .await
        .expect("create instance");

    match service
        .execute(Command::Knowledge(KnowledgeCommand::InstanceResolve {
            label: "acme corporation".to_owned(),
            candidates: vec![acme.clone()],
        }))
        .await
        .expect("resolve")
    {
        CommandResult::Resource(resource) => {
            let resolution: Resolution =
                serde_json::from_value(resource.resource).expect("resolution data");
            assert!(
                matches!(resolution, Resolution::Existing { .. }),
                "exact label resolves: {resolution:?}"
            );
        }
        other => panic!("expected a resource, got {other:?}"),
    }

    // The instance is untouched by resolution: type and name intact.
    let fetched = service
        .instances()
        .get_instance(&acme, None)
        .expect("instance intact");
    assert!(
        fetched
            .attribute_texts()
            .iter()
            .any(|(_, text)| text == "Acme Corporation"),
        "resolution left the instance alone: {:?}",
        fetched.attribute_texts()
    );

    // Retirement removes the relationship and reports the count.
    service
        .execute(Command::Rdf(RdfCommand::AddStatements {
            id: acme.clone(),
            statements: vec![StatementInput {
                predicate: Id::new("urn:example:partner").expect("predicate"),
                object: Term::Iri(Id::new("urn:example:other").expect("other")),
            }],
            graph: None,
            source: None,
        }))
        .await
        .expect("add relationship");
    match service
        .execute(Command::Knowledge(KnowledgeCommand::RelationshipRetire {
            subject: acme.clone(),
            predicate: Id::new("urn:example:partner").expect("predicate"),
            object: Some(Term::Iri(Id::new("urn:example:other").expect("other"))),
            graph: None,
        }))
        .await
        .expect("retire")
    {
        CommandResult::Report(report) => assert_eq!(report.affected, 1),
        other => panic!("expected a report, got {other:?}"),
    }
    // Retiring again finds nothing and reports NotFound instead of silence.
    assert!(matches!(
        service
            .execute(Command::Knowledge(KnowledgeCommand::RelationshipRetire {
                subject: acme,
                predicate: Id::new("urn:example:partner").expect("predicate"),
                object: None,
                graph: None,
            }))
            .await,
        Err(Error::NotFound { .. })
    ));
}

#[tokio::test]
async fn commit_without_validation_requires_opt_out() {
    // Default configuration refuses unvalidated commits.
    let strict = service();
    let strict_id = propose(&strict, organization_ir()).await;
    assert!(matches!(
        strict
            .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit {
                id: strict_id
            }))
            .await,
        Err(Error::Validation { .. })
    ));

    let relaxed =
        ApplicationService::new(memory_store_handle()).with_knowledge_config(&KnowledgeConfig {
            require_validation_before_commit: false,
        });
    let id = propose(&relaxed, organization_ir()).await;
    relaxed
        .execute(Command::Knowledge(KnowledgeCommand::OntologyCommit { id }))
        .await
        .expect("opt-out commit lands");
}
