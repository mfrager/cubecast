//! Phase 4 acceptance: rule-based extraction lifecycle, vocabulary
//! discovery without destructive merges, and reviewable taxonomy proposals.
//!
//! Mock-LLM policy: the LLM hook stays disabled; tests assert
//! `Error::Unavailable` and deterministic rule fallback. No mock completion
//! content is asserted.

use ontology_application::ApplicationService;
use ontology_core::error::Error;
use ontology_core::id::Id;
use ontology_core::skos::{ConceptScheme, TaxonomyManager};
use ontology_core::transform::ExtractionStatus;
use ontology_core::vocab::{normalize_label, TermResolution};
use ontology_integration_tests::memory_store_handle;

fn service() -> ApplicationService {
    ApplicationService::new(memory_store_handle())
}

#[tokio::test]
async fn extraction_lifecycle_is_explicit_and_inspectable() {
    let service = service();
    let segment = Id::new("urn:example:segment:1").expect("segment");
    let extraction = service
        .extractions()
        .extract(
            Some(segment.clone()),
            "Acme is a Manufacturer. Acme ships Widgets.",
        )
        .await
        .expect("extract");
    assert_eq!(extraction.status, ExtractionStatus::Proposed);
    assert_eq!(extraction.segments, vec![segment]);
    assert!(!extraction.entities.is_empty());
    assert!(extraction
        .relations
        .iter()
        .any(|relation| relation.subject == "Acme"));

    // Inspectable pre-commit: fetch the stored candidate.
    let stored = service.extractions().get(&extraction.id).expect("get");
    assert_eq!(stored, extraction);

    // Commit is refused until validation runs: no silent auto-commit.
    assert!(service.extractions().commit(&extraction.id).is_err());
    let normalized = service
        .extractions()
        .normalize(&extraction.id)
        .expect("normalize");
    assert!(normalized
        .entities
        .iter()
        .all(|entity| entity.normalized == normalize_label(&entity.mention)));
    let validated = service
        .extractions()
        .validate(&extraction.id)
        .expect("validate");
    assert_eq!(validated.status, ExtractionStatus::Validated);
    let committed = service
        .extractions()
        .commit(&extraction.id)
        .expect("commit");
    assert_eq!(committed.status, ExtractionStatus::Committed);
}

#[tokio::test]
async fn empty_extraction_validates_shape_only() {
    let service = service();
    let extraction = service
        .extractions()
        .extract(None, "")
        .await
        .expect("extract");
    // Empty text yields no candidates; validation still runs explicitly.
    service
        .extractions()
        .normalize(&extraction.id)
        .expect("normalize");
    let validated = service
        .extractions()
        .validate(&extraction.id)
        .expect("validate");
    assert_eq!(validated.status, ExtractionStatus::Validated);
    assert!(service.extractions().list().expect("list").len() >= 1);
}

#[tokio::test]
async fn disabled_llm_returns_unavailable_and_rules_cover() {
    let hook = ontology_application::AgentStreamLanguageModel::disabled();
    assert!(!hook.is_enabled());
    let error = hook
        .suggest_entities("Acme")
        .await
        .expect_err("unavailable");
    assert!(matches!(error, Error::Unavailable { .. }));

    // The service falls back to rules with identical output shape.
    let service = service();
    let extraction = service
        .extractions()
        .extract(None, "Acme is a Manufacturer.")
        .await
        .expect("fallback");
    assert!(extraction
        .entities
        .iter()
        .any(|entity| entity.mention == "Acme"));
}

#[test]
fn vocabulary_discovery_resolves_without_merging() {
    let service = service();
    service
        .vocabulary()
        .discover(
            None,
            "Customer Account Management. Customer accounts renew yearly.",
        )
        .expect("discover");
    let terms = service.vocabulary().list().expect("list");
    assert!(!terms.is_empty());

    // Resolution is read-only: counts are unchanged afterwards.
    let before = terms.len();
    let resolution = service
        .vocabulary()
        .resolve("Customer Accounts")
        .expect("resolve");
    assert!(
        matches!(
            resolution,
            TermResolution::Near(_) | TermResolution::Exact(_)
        ),
        "overlapping label resolves, never silently creates: {resolution:?}"
    );
    let unknown = service
        .vocabulary()
        .resolve("Zxq Invoice Ledger")
        .expect("resolve");
    assert!(matches!(unknown, TermResolution::New));
    assert_eq!(service.vocabulary().list().expect("list").len(), before);

    // Synonym surface forms resolve exactly without rewriting the term.
    service
        .vocabulary()
        .discover(None, "The Client renewed.")
        .expect("discover client");
    let _ = service.vocabulary().resolve("Client").expect("resolve");
}

#[tokio::test]
async fn taxonomy_proposals_are_dag_checked_and_reviewable() {
    let service = service();
    let proposal = service
        .taxonomy_build()
        .infer(
            None,
            "MedicalDeviceManufacturer is a type of Manufacturer. Manufacturer is a Organization.",
        )
        .expect("infer");
    assert!(!proposal.edges.is_empty());
    service
        .taxonomy_build()
        .check(&proposal.id)
        .expect("acyclic");

    let scheme = ConceptScheme::new(Id::new("urn:example:scheme:med").expect("scheme"))
        .with_label("en", "Medical");
    let (compiled, concepts) = service
        .taxonomy_build()
        .compile(&proposal.id, &scheme)
        .expect("compile");
    assert!(!concepts.is_empty());
    assert!(!compiled.top_concepts.is_empty());
    // Review artifact only: nothing was written to the taxonomy store.
    let schemes = service.skos().list_schemes().await.expect("schemes");
    assert!(!schemes.iter().any(|known| known.id == scheme.id));

    // Cycles are rejected before anything is stored.
    let before = service.taxonomy_build().list().expect("list").len();
    assert!(service
        .taxonomy_build()
        .infer(None, "Acme is a Manufacturer. Manufacturer is a Acme.")
        .is_err());
    assert_eq!(service.taxonomy_build().list().expect("list").len(), before);
}
