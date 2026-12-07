//! Phase 9 acceptance: decision layer + deterministic-first reasoners.
//!
//! Mock-LLM only: every LLM-path test uses the in-repo [`MockLLMBackend`]
//! with canned derivation JSON; the failure case asserts schema validation.
//! No network, no env keys, no live backend, no learned weights from external
//! data. Fixtures are hand-built micro-graphs, not §31 evaluation corpora.

use std::sync::Arc;

use ontology_application::ApplicationService;
use ontology_core::config::Config;
use ontology_core::decision::{
    graph_features_from_evidence, is_valid, select_valid, AnswerType, Decision, DecisionContext,
    DecisionOutcome, GraphFeatures, IndexFeatures, LinearRouter, OntologyFeatures,
    QuestionFeatures, ResourceBudget, RetrievalDecision, Router, RuleBasedRouter,
};
use ontology_core::error::Error;
use ontology_core::evidence::{
    CompareOp, Evidence, EvidenceContent, EvidenceSet, LogicalForm, Metadata, Provenance,
    QueryRequest, RdfTriple, ScoreKind, TriplePatternRef,
};
use ontology_core::llm::{BackendUsage, LlmConnection, MockLLMBackend};
use ontology_core::reasoning::{
    DatalogReasoner, DatalogRule, DomainRangeReasoner, EntailmentProfile, LlmReasoner,
    LogicalFormReasoner, OwlProfile, ProvenanceReasoner, SubclassReasoner, SubpropertyReasoner,
    TemporalReasoner, OWL_EQUIVALENT_CLASS, RDFS_RANGE, RDFS_SUBCLASS_OF, RDFS_SUBPROPERTY_OF,
    RDF_TYPE,
};
use ontology_core::retrieval::{Reasoner, ReasoningContext};
use ontology_integration_tests::memory_store_handle;

const EX: &str = "urn:example";
const RDF_DOMAIN: &str = "http://www.w3.org/2000/01/rdf-schema#domain";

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

fn t(sub: &str, pred: &str, obj: &str) -> (String, String, String) {
    (
        format!("{EX}:{sub}"),
        pred.to_owned(),
        format!("{EX}:{obj}"),
    )
}

/// Acme —manufactures→ widget; widget a Product; Manufacturer ⊆ Organization
/// ⊆ Agent; manufactures has domain Manufacturer, range Product.
fn micro_graph() -> EvidenceSet {
    let (acme, _, _) = t("acme", "", "");
    let items = vec![
        triple("t-type", &acme, RDF_TYPE, &format!("{EX}:Manufacturer")),
        triple(
            "t-sub1",
            &format!("{EX}:Manufacturer"),
            RDFS_SUBCLASS_OF,
            &format!("{EX}:Organization"),
        ),
        triple(
            "t-sub2",
            &format!("{EX}:Organization"),
            RDFS_SUBCLASS_OF,
            &format!("{EX}:Agent"),
        ),
        triple(
            "t-makes",
            &acme,
            &format!("{EX}:manufactures"),
            &format!("{EX}:widget"),
        ),
        triple(
            "t-wtype",
            &format!("{EX}:widget"),
            RDF_TYPE,
            &format!("{EX}:Product"),
        ),
        triple(
            "t-makes-sub",
            &format!("{EX}:makes"),
            RDFS_SUBPROPERTY_OF,
            &format!("{EX}:produces"),
        ),
        triple(
            "t-makes-fact",
            &acme,
            &format!("{EX}:makes"),
            &format!("{EX}:widget"),
        ),
        triple(
            "t-domain",
            &format!("{EX}:manufactures"),
            RDF_DOMAIN,
            &format!("{EX}:Manufacturer"),
        ),
        triple(
            "t-range",
            &format!("{EX}:manufactures"),
            RDFS_RANGE,
            &format!("{EX}:Product"),
        ),
    ];
    EvidenceSet {
        items,
        relations: Vec::new(),
        metadata: Metadata::new(),
    }
}

fn query() -> QueryRequest {
    QueryRequest::new("q9", "Which organizations manufacture products?")
}

fn reason_ctx() -> ReasoningContext {
    ReasoningContext::default()
}

#[test]
fn disabled_is_the_default() {
    assert!(!LlmConnection::disabled().is_enabled());
    let service = ApplicationService::new(memory_store_handle());
    assert!(!service.llm().is_enabled());
    assert_eq!(service.decisions().router_name(), "rule-based-v1");
    let profile = service.reasoning().profile();
    assert!(!profile.rdfs);
    assert!(profile.rules.is_empty());
}

#[tokio::test]
async fn disabled_llm_reasoner_is_unavailable() {
    let service = ApplicationService::new(memory_store_handle());
    let output = service
        .reasoning()
        .reason_with_llm(&query(), micro_graph(), &reason_ctx())
        .await;
    assert!(matches!(output, Err(Error::Unavailable { .. })));
    let direct = LlmReasoner::new(LlmConnection::disabled())
        .reason(&query(), micro_graph(), &reason_ctx())
        .await;
    assert!(matches!(direct, Err(Error::Unavailable { .. })));
}

fn ctx_with(
    question: QuestionFeatures,
    graph: GraphFeatures,
    index: IndexFeatures,
) -> DecisionContext {
    DecisionContext {
        question,
        ontology: OntologyFeatures {
            class_count: 4,
            property_count: 3,
            has_taxonomy: true,
        },
        graph,
        index,
        budget: ResourceBudget::default(),
    }
}

fn default_ctx(question: QuestionFeatures) -> DecisionContext {
    ctx_with(question, GraphFeatures::default(), IndexFeatures::default())
}

#[test]
fn router_selects_valid_strategy_on_fixtures() {
    let router = RuleBasedRouter;
    // Ambiguous questions abstain rather than guess.
    let abstain = router.decide(&default_ctx(QuestionFeatures {
        ambiguity_score: 0.9,
        ..QuestionFeatures::default()
    }));
    assert_eq!(abstain.strategy, RetrievalDecision::Abstain);
    // Temporal constraints route to temporal reasoning.
    let temporal = router.decide(&default_ctx(QuestionFeatures {
        has_temporal_constraint: true,
        ..QuestionFeatures::default()
    }));
    assert_eq!(temporal.strategy, RetrievalDecision::TemporalQuery);
    // Multi-hop with a specific predicate constrains traversal.
    let walk = router.decide(&default_ctx(QuestionFeatures {
        entity_count: 2,
        predicate_specificity: 0.8,
        hop_complexity: 2.0,
        ..QuestionFeatures::default()
    }));
    assert_eq!(walk.strategy, RetrievalDecision::ConstrainedTraversal);
    // Multi-hop without specificity discovers shortest paths.
    let paths = router.decide(&default_ctx(QuestionFeatures {
        entity_count: 2,
        predicate_specificity: 0.1,
        hop_complexity: 2.0,
        ..QuestionFeatures::default()
    }));
    assert_eq!(paths.strategy, RetrievalDecision::ShortestPath);
    // A named entity with a specific predicate is a direct lookup.
    let lookup = router.decide(&default_ctx(QuestionFeatures {
        entity_count: 1,
        predicate_specificity: 0.9,
        ..QuestionFeatures::default()
    }));
    assert_eq!(lookup.strategy, RetrievalDecision::ExactLookup);
    // Comparisons compose hybrid branches.
    let hybrid = router.decide(&default_ctx(QuestionFeatures {
        entity_count: 2,
        has_comparison: true,
        ..QuestionFeatures::default()
    }));
    assert_eq!(hybrid.strategy, RetrievalDecision::Hybrid);
    // Global questions use the community projection when present.
    let global = router.decide(&ctx_with(
        QuestionFeatures {
            expected_answer_type: AnswerType::EntitySet,
            has_aggregation: true,
            ..QuestionFeatures::default()
        },
        GraphFeatures::default(),
        IndexFeatures {
            has_community: true,
            ..IndexFeatures::default()
        },
    ));
    assert_eq!(global.strategy, RetrievalDecision::CommunitySearch);
    for decision in [abstain, temporal, walk, paths, lookup, hybrid, global] {
        assert!(decision.confidence > 0.0 && decision.confidence <= 1.0);
    }
}

#[test]
fn invalid_strategies_never_win_on_speed() {
    let fast_invalid = Decision {
        strategy: RetrievalDecision::SemanticSearch,
        confidence: 0.99,
        expected_cost: 0.1,
        fallback: None,
    };
    let slow_valid = Decision {
        strategy: RetrievalDecision::LexicalSearch,
        confidence: 0.6,
        expected_cost: 5.0,
        fallback: None,
    };
    let picked = select_valid([fast_invalid, slow_valid], |strategy| {
        strategy == RetrievalDecision::LexicalSearch
    })
    .expect("valid candidate wins");
    assert_eq!(picked.strategy, RetrievalDecision::LexicalSearch);
    // Precondition validity: semantic search needs the vector projection.
    let ctx = DecisionContext::default();
    assert!(!is_valid(RetrievalDecision::SemanticSearch, &ctx));
    assert!(is_valid(RetrievalDecision::LexicalSearch, &ctx));
    assert!(is_valid(RetrievalDecision::Abstain, &ctx));
}

#[test]
fn router_reads_mock_scored_evidence_not_models() {
    // Mock similarity scores feed graph features; no model is consulted.
    let items = vec![
        triple(
            "m1",
            &format!("{EX}:acme"),
            RDF_TYPE,
            &format!("{EX}:Manufacturer"),
        )
        .with_score(ScoreKind::Similarity, 0.9),
        triple(
            "m2",
            &format!("{EX}:acme"),
            &format!("{EX}:manufactures"),
            &format!("{EX}:widget"),
        )
        .with_score(ScoreKind::Similarity, 0.7),
    ];
    let evidence = EvidenceSet {
        items,
        relations: Vec::new(),
        metadata: Metadata::new(),
    };
    let features = graph_features_from_evidence(&evidence);
    assert!(features.estimated_degree > 0.0);
    assert!(features.available_relation_types >= 2);
    let decision = RuleBasedRouter.decide(&ctx_with(
        QuestionFeatures {
            entity_count: 1,
            predicate_specificity: 0.9,
            ..QuestionFeatures::default()
        },
        features,
        IndexFeatures::default(),
    ));
    assert_eq!(decision.strategy, RetrievalDecision::ExactLookup);
    let linear = LinearRouter::default().decide(&ctx_with(
        QuestionFeatures {
            ambiguity_score: 0.95,
            ..QuestionFeatures::default()
        },
        GraphFeatures::default(),
        IndexFeatures::default(),
    ));
    assert_eq!(linear.strategy, RetrievalDecision::Abstain);
}

#[test]
fn decisions_are_recorded_for_future_training() {
    let service = ApplicationService::new(memory_store_handle());
    let decision = service.decisions().decide(&DecisionContext::default());
    assert_eq!(decision.strategy, RetrievalDecision::LexicalSearch);
    let records = service.decisions().records();
    assert_eq!(records.len(), 1);
    assert!(records[0].outcome.is_none());
    service
        .decisions()
        .record_outcome(
            records[0].seq,
            DecisionOutcome {
                valid: true,
                latency_ms: 3,
                cost: decision.expected_cost,
                note: Some("exact on fixture".to_owned()),
            },
        )
        .expect("record outcome");
    let completed = service.decisions().records();
    assert!(completed[0]
        .outcome
        .as_ref()
        .is_some_and(|outcome| outcome.valid));
    assert!(service
        .decisions()
        .record_outcome(9999, DecisionOutcome::default())
        .is_err());
}

#[test]
fn decision_config_defaults_and_parses() {
    let config = Config::from_toml_str("").expect("empty document");
    assert_eq!(config.decision.router, "rule-based");
    assert!(!config.decision.allow_llm_router);
    let linear =
        Config::from_toml_str("[decision]\nrouter = \"linear\"\n").expect("linear section");
    assert_eq!(linear.decision.router, "linear");
    linear.validate().expect("valid router");
    let bad = Config::from_toml_str("[decision]\nrouter = \"neural\"\n").expect("bad section");
    assert!(bad.validate().is_err());
    let service = ApplicationService::new(memory_store_handle())
        .with_decision_config(&linear.decision)
        .expect("linear service");
    assert_eq!(service.decisions().router_name(), "linear-v1");
}

#[tokio::test]
async fn subclass_reasoner_names_supports_and_rule() {
    let output = SubclassReasoner
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("reason");
    let statements: Vec<&str> = output
        .derived_facts
        .iter()
        .map(|fact| fact.statement.as_str())
        .collect();
    assert!(statements
        .iter()
        .any(|statement| statement.ends_with("Organization")));
    assert!(statements
        .iter()
        .any(|statement| statement.ends_with("Agent")));
    for fact in &output.derived_facts {
        assert!(fact.supports.contains(&"t-type".to_owned()));
        assert_eq!(fact.rule.as_deref(), Some("rdfs:subClassOf-transitivity"));
    }
}

#[tokio::test]
async fn subproperty_and_domain_range_derive_typed_facts() {
    let sub = SubpropertyReasoner
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("subproperty");
    assert!(sub
        .derived_facts
        .iter()
        .any(|fact| fact.statement.contains("produces")));
    let domain = DomainRangeReasoner
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("domain/range");
    // Widget already typed Product, so no duplicate; acme gains its type is
    // already asserted, but the range edge keeps the product typed.
    assert!(domain
        .derived_facts
        .iter()
        .all(|fact| fact.rule.as_deref() == Some("rdfs:domain-range")));
    assert!(domain
        .derived_facts
        .iter()
        .all(|fact| !fact.supports.is_empty()));
}

#[tokio::test]
async fn datalog_rule_joins_over_evidence() {
    let reasoner = DatalogReasoner::new(vec![DatalogRule {
        name: "supplies".to_owned(),
        head: TriplePatternRef {
            subject: "?maker".to_owned(),
            predicate: format!("{EX}:supplies"),
            object: "?product".to_owned(),
        },
        body: vec![
            TriplePatternRef {
                subject: "?maker".to_owned(),
                predicate: format!("{EX}:manufactures"),
                object: "?product".to_owned(),
            },
            TriplePatternRef {
                subject: "?product".to_owned(),
                predicate: RDF_TYPE.to_owned(),
                object: "?class".to_owned(),
            },
        ],
    }]);
    let output = reasoner
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("datalog");
    assert_eq!(output.derived_facts.len(), 1);
    assert_eq!(
        output.derived_facts[0].statement,
        format!("{EX}:acme {EX}:supplies {EX}:widget")
    );
    assert_eq!(output.derived_facts[0].rule.as_deref(), Some("supplies"));
    assert!(output.derived_facts[0]
        .supports
        .contains(&"t-makes".to_owned()));
}

#[tokio::test]
async fn logical_form_executes_and_leaves_unresolved() {
    let form = LogicalForm::And(vec![
        LogicalForm::TriplePattern(TriplePatternRef {
            subject: "?who".to_owned(),
            predicate: RDF_TYPE.to_owned(),
            object: format!("{EX}:Manufacturer"),
        }),
        LogicalForm::TriplePattern(TriplePatternRef {
            subject: "?who".to_owned(),
            predicate: format!("{EX}:manufactures"),
            object: "?what".to_owned(),
        }),
    ]);
    let output = LogicalFormReasoner::new(form)
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("logical form");
    assert!(output.unresolved.is_empty());
    assert_eq!(output.derived_facts.len(), 1);
    assert!(output.derived_facts[0]
        .statement
        .contains(&format!("{EX}:acme")));
    // A comparison nothing satisfies leaves the form unresolved.
    let empty = LogicalForm::Compare {
        left: Box::new(LogicalForm::TriplePattern(TriplePatternRef {
            subject: "?a".to_owned(),
            predicate: RDF_TYPE.to_owned(),
            object: format!("{EX}:NoSuchClass"),
        })),
        op: CompareOp::Eq,
        right: Box::new(LogicalForm::TriplePattern(TriplePatternRef {
            subject: "?b".to_owned(),
            predicate: RDF_TYPE.to_owned(),
            object: format!("{EX}:Manufacturer"),
        })),
    };
    let missed = LogicalFormReasoner::new(empty)
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("unresolved");
    assert!(missed.derived_facts.is_empty());
    assert_eq!(missed.unresolved.len(), 1);
}

#[tokio::test]
async fn temporal_window_keeps_overlapping_evidence() {
    let mut old = triple(
        "t-old",
        &format!("{EX}:a"),
        &format!("{EX}:p"),
        &format!("{EX}:b"),
    );
    old.metadata
        .insert("valid_from".to_owned(), "2020-01-01T00:00:00Z".to_owned());
    old.metadata
        .insert("valid_to".to_owned(), "2020-12-31T00:00:00Z".to_owned());
    let mut current = triple(
        "t-new",
        &format!("{EX}:c"),
        &format!("{EX}:p"),
        &format!("{EX}:d"),
    );
    current
        .metadata
        .insert("valid_from".to_owned(), "2024-01-01T00:00:00Z".to_owned());
    let evidence = EvidenceSet {
        items: vec![old, current],
        relations: Vec::new(),
        metadata: Metadata::new(),
    };
    let reasoner = TemporalReasoner::new(
        Some("2024-06-01T00:00:00Z".to_owned()),
        Some("2025-01-01T00:00:00Z".to_owned()),
    );
    let output = reasoner
        .reason(&query(), evidence, &reason_ctx())
        .await
        .expect("temporal");
    assert_eq!(output.evidence.items.len(), 1);
    assert_eq!(output.evidence.items[0].id, "t-new");
}

#[tokio::test]
async fn provenance_tracing_names_support_chains() {
    let mut derived = triple(
        "t-derived",
        &format!("{EX}:x"),
        &format!("{EX}:p"),
        &format!("{EX}:y"),
    );
    derived.provenance = vec![Provenance {
        source_id: "urn:example:src".to_owned(),
        document_uri: None,
        location: None,
        derived_from: vec!["t-base".to_owned()],
    }];
    let mut base = triple(
        "t-base",
        &format!("{EX}:z"),
        &format!("{EX}:p"),
        &format!("{EX}:y"),
    );
    base.provenance = vec![Provenance {
        source_id: "urn:example:src".to_owned(),
        document_uri: None,
        location: None,
        derived_from: Vec::new(),
    }];
    let evidence = EvidenceSet {
        items: vec![derived, base],
        relations: Vec::new(),
        metadata: Metadata::new(),
    };
    let output = ProvenanceReasoner
        .reason(&query(), evidence, &reason_ctx())
        .await
        .expect("provenance");
    assert_eq!(output.derived_facts.len(), 1);
    assert!(output.derived_facts[0]
        .supports
        .contains(&"t-base".to_owned()));
    assert_eq!(
        output.derived_facts[0].rule.as_deref(),
        Some("provenance-trace")
    );
    assert_eq!(output.evidence.relations.len(), 1);
}

#[tokio::test]
async fn entailment_profile_gates_stages() {
    use ontology_application::ReasoningService;
    let gated = ReasoningService::new()
        .with_profile(EntailmentProfile::default())
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("gated");
    assert!(gated.derived_facts.is_empty());
    let open = ReasoningService::new()
        .with_profile(EntailmentProfile {
            rdfs: true,
            owl_profile: OwlProfile::None,
            rules: Vec::new(),
            temporal: false,
            provenance_aware: false,
        })
        .reason(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("rdfs");
    assert!(!open.derived_facts.is_empty());
}

#[tokio::test]
async fn owl_profile_gates_equivalence_reasoning() {
    use ontology_application::ReasoningService;
    let mut evidence = micro_graph();
    evidence.items.push(triple(
        "t-eqc",
        &format!("{EX}:Manufacturer"),
        OWL_EQUIVALENT_CLASS,
        &format!("{EX}:Maker"),
    ));
    // Profile off: the equivalence edge alone derives nothing.
    let gated = ReasoningService::new()
        .with_profile(EntailmentProfile::default())
        .reason(&query(), evidence.clone(), &reason_ctx())
        .await
        .expect("gated");
    assert!(gated.derived_facts.is_empty());
    // OWL 2 RL profile: type propagation names supports and the rule.
    let open = ReasoningService::new()
        .with_profile(EntailmentProfile {
            rdfs: false,
            owl_profile: OwlProfile::Owl2Rl,
            rules: Vec::new(),
            temporal: false,
            provenance_aware: false,
        })
        .reason(&query(), evidence, &reason_ctx())
        .await
        .expect("owl");
    let propagated = open
        .derived_facts
        .iter()
        .find(|fact| fact.statement == format!("{EX}:acme {RDF_TYPE} {EX}:Maker"))
        .expect("equivalent type");
    assert!(propagated.supports.contains(&"t-type".to_owned()));
    assert!(propagated.supports.contains(&"t-eqc".to_owned()));
    assert_eq!(propagated.rule.as_deref(), Some("owl:equivalentClass"));
    // The RDFS chain still runs under the OWL profile; the OWL layer adds
    // equivalence facts on top of it.
    assert!(
        open.derived_facts.iter().any(|fact| fact
            .rule
            .as_deref()
            .is_some_and(|rule| rule.starts_with("owl:"))),
        "no owl: facts derived"
    );
}

fn mock_service(canned: &str) -> ApplicationService {
    let usage = BackendUsage {
        input_tokens: 4,
        output_tokens: 6,
        total_tokens: 10,
    };
    let backend = Arc::new(MockLLMBackend::new(vec![agentstream_chunks(canned)], usage));
    ApplicationService::new(memory_store_handle()).with_llm_backend(
        Arc::clone(&backend) as Arc<dyn ontology_core::llm::LLMBackend>,
        "mock-model",
    )
}

fn agentstream_chunks(text: &str) -> ontology_core::llm::BackendChunk {
    ontology_core::llm::BackendChunk::delta(text)
}

#[tokio::test]
async fn llm_reasoner_validates_canned_derivations() {
    let canned = "{\"derivations\": [{\"statement\": \"acme supplies widget\", \"supports\": [\"t-makes\"], \"rule\": \"supplies-rule\"}]}";
    let service = mock_service(canned);
    let output = service
        .reasoning()
        .reason_with_llm(&query(), micro_graph(), &reason_ctx())
        .await
        .expect("canned derivation");
    assert_eq!(output.derived_facts.len(), 1);
    assert_eq!(output.derived_facts[0].statement, "acme supplies widget");
    assert_eq!(output.derived_facts[0].supports, vec!["t-makes".to_owned()]);
    assert_eq!(
        output.derived_facts[0].rule.as_deref(),
        Some("llm:supplies-rule")
    );
}

#[tokio::test]
async fn llm_reasoner_rejects_bad_schemas() {
    // Not JSON at all.
    let garbage = mock_service("definitely not json");
    assert!(matches!(
        garbage
            .reasoning()
            .reason_with_llm(&query(), micro_graph(), &reason_ctx())
            .await,
        Err(Error::Validation { .. })
    ));
    // Unknown supports fail closed.
    let unknown = mock_service(
        "{\"derivations\": [{\"statement\": \"x\", \"supports\": [\"nope\"], \"rule\": \"r\"}]}",
    );
    assert!(matches!(
        unknown
            .reasoning()
            .reason_with_llm(&query(), micro_graph(), &reason_ctx())
            .await,
        Err(Error::Validation { .. })
    ));
    // Missing rule fails closed.
    let missing =
        mock_service("{\"derivations\": [{\"statement\": \"x\", \"supports\": [\"t-makes\"]}]}");
    assert!(matches!(
        missing
            .reasoning()
            .reason_with_llm(&query(), micro_graph(), &reason_ctx())
            .await,
        Err(Error::Validation { .. })
    ));
}
