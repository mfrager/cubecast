# Decision Layer + Reasoners (Phase 9 — §§20, 24)

Finite strategy choices over question/graph/ontology/index/budget features —
never text alone. All routers are deterministic and model-free; the
LLM-assisted reasoner is a disabled-gated adapter whose output is
schema-validated.

Sources: `crates/ontology-core/src/{decision,reasoning}.rs`,
`crates/ontology-application/src/{decision,reasoning}_service.rs`;
tests: `tests/tests/phase9_decision.rs` (17), `phase9_api.rs`,
`phase9_registry.rs`.

## Strategies

`RetrievalDecision` (16 variants, `as_str()` stable names): `ExactLookup`,
`LexicalSearch`, `SemanticSearch`, `DirectTripleLookup`, `TypeExpansion`,
`ConstrainedTraversal`, `ShortestPath`, `Ppr`, `Pcst`, `CommunitySearch`,
`HierarchicalSearch`, `TemporalQuery`, `ProvenanceQuery`, `Hybrid`,
`Decompose`, and `Abstain`.

## Routing

- **Inputs**: `QuestionFeatures` (intent, complexity, comparison/
  aggregation flags, hop complexity, …), `GraphFeatures`,
  `OntologyFeatures`, `IndexFeatures` (which projections exist),
  `ResourceBudget` (evidence/token/stage ceilings) — bundled as
  `DecisionContext`.
- **Routers**: `RuleBasedRouter` runs first (ordered costed rules with
  fallbacks, e.g. hop-complexity ≥ 3 → `Decompose`); `LinearRouter` is the
  trees/logistic-regression adapter shape with hand-set default weights
  (learning from external data is deferred).
- **Correctness gate**: `is_valid(strategy, ctx)` filters strategies before
  cost ranks them; `select_valid` / `select_valid_for` guarantee an invalid
  answer never wins on speed. Invalid plans (cycles, type mismatches,
  unknown components, scope violations) are rejected with diagnostics.
- **Training rows**: every route records a `DecisionRecord`
  (`Decision` + `DecisionOutcome`: validity, latency, cost, note) via
  `DecisionService::{decide, record_outcome}` — the dataset the next
  router version will train on. Training itself is deferred.
- `[decision]` config: `router = "rule-based" | "linear"`,
  `allow_llm_router = false` default (LLM-assisted reasoning stays opt-in).

## Reasoners (`core::reasoning`)

`ReasoningService::chain()` runs the RDFS chain when RDFS is enabled or a
non-`None` `OwlProfile` is set, and adds OWL reasoning for
`OwlProfile != None`:

| Reasoner | Covers |
| --- | --- |
| `SubclassReasoner`, `SubpropertyReasoner` | Transitive closure over `rdfs:subClassOf` / `rdfs:subPropertyOf` (callers skip self-pairs and asserted triples) |
| `DomainRangeReasoner` | `rdfs:domain`/`rdfs:range` type propagation |
| `OwlReasoner` | OWL 2 RL/RDF rules: equivalence symmetry + type/property propagation, `owl:sameAs` symmetry/transitivity/replacement, `Transitive`/`Symmetric`/`InverseOf` property handling. Single pass over asserted evidence, budget-capped, every fact names its supporting rule |
| `DatalogReasoner` + `DatalogRule` | User rules over evidence |
| `LogicalFormReasoner` | Logical-form execution over assembled evidence |
| `TemporalReasoner` | Valid/observation-time filtering and supersession |
| `ProvenanceReasoner` | Support tracing back to sources |
| `CompositeReasoner` | Ordered composition of the above |
| `LlmReasoner` | Disabled-gated adapter: `Unavailable` without a backend; canned-derivation + schema-validation-failure paths tested via `MockLLMBackend` |

`EntailmentProfile` selects the RDFS/OWL/Datalog mix per run; derived facts
name supports, rules, and inference so provenance survives every stage.

## Services and commands

- `DecisionService`: `decide` (route + gate + record) and `record_outcome`.
- `ReasoningService`: profile-gated `chain()`, `reason_with_llm`.
- `Cubecast::with_decision_config`, `cubecast::decision` facade,
  `[decision]` validation in `Config::validate()`.

## Test coverage (Phase 9 suite)

`phase9_decision.rs` (17/17): router selects valid strategies on fixtures
using mock scores only; `Abstain` on ambiguous questions; linear-router
fallback; `select_valid` gate; `OwlReasoner` equivalence/replacement rules
(including sameAs reflexive/transitive closure); LLM-reasoner canned
derivation and schema-validation failure; `LlmConnection::disabled()`
default preserved.
