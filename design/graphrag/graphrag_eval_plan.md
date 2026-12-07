# Cubecast GraphRAG — 4-Phase Eval Plan (no-LLM, HF-grounded)

Normative design: `design/graphrag/graphrag_system_design.md` (§§31–32 deferred evals).
This plan covers only the deferred eval track. It changes no system design.

Global rule (all phases): **do not advance to phase N+1 until phase N passes
with ≥ 50% success rate on the whole eval** (exact-match / Hits@1 / F1 as
defined per eval, measured on the full split unless the stage says otherwise).

Each phase follows the same stage ladder:

1. Load dataset from the benchmark → run for **10 records** → fix problems.
2. Run for **100 records** → fix problems.
3. Run the **complete eval** → fix problems.
4. **Final run** (clean, recorded).

`onto eval` implements this ladder (`list | fetch | run | gate`).
Adding a future eval = one `EvalSpec` + one adapter, no CLI change.

All four evals below are chosen for: (a) grounding in the papers and
GraphRAG implementations cited in `graphrag_composer4.md` /
`graphrag_composer3.md`, (b) simple + straightforward first,
(c) verifiable **without any LLM access** (exact string/set/SPARQL match,
local Oxigraph, `LlmConnection::disabled()`), (d) live on HuggingFace.

## Why these four (research basis)

| # | Eval (CLI id) | HuggingFace dataset | Paper | Why first | No-LLM scoring |
|---|---|---|---|---|---|
| E1 | `metaqa` | `camazlucas/MetaQA` (408k rows; train 329k / val 39.1k / test 39.1k) + structured mirror `mhivanov123/metaqa-3hop` (143k rows, fields: `question, entities, answers, subgraph, graph`) | Zhang et al. 2018, *Variational Reasoning for QA with KB* (MetaQA: >400k movie 1/2/3-hop, template-based; KB in `kb.txt` as `subject\|relation\|object`) | Simplest possible multi-hop: single domain (movies), topic entity labelled in `[brackets]`, small KB, 1-hop → 2-hop → 3-hop curriculum matches composer3 ladder L0–L5 | Hits@1 / exact entity-set match against `answers`. Baseline: KB lookup + 1–3 hop traversal. No SPARQL endpoint, no Wikidata dump, no judge model |
| E2 | `qald9plus` | `casey-martin/qald_9_plus` (7.92k rows; `en` 779 rows; fields: `question, query.sparql, result.query, type`) | Perevalov et al. QALD-9-plus + Usbeck et al. 2024, *QALD-10* (SWJ): 412 train + 394 test human-curated multilingual KGQA, QALD-JSON, Precision/Recall/Macro-F1, maintained Wikidata dump + SPARQL endpoint | Smallest real-world SPARQL eval: 779 English rows is cheap to run 10/100/full; manually curated (not synthetic); tests entity/predicate linking, OPTIONAL/FILTER/COUNT | Exact answer-set match after executing `query.sparql` against pinned DBpedia/Wikidata snapshot in local Oxigraph, or direct `result.query` set comparison. No LLM judge |
| E3 | `lcquad2` | `mohnish/lc_quad` (30k question+SPARQL pairs; Wikidata + DBpedia 2018) | Dubey et al. ISWC 2019, *LC-QuAD 2.0* (30k, paraphrases, 10 types: qualifiers, 2-intention, boolean, count, ranking, string-op, temporal) | Natural step up from QALD: same SPARQL-exact harness, broader complex-query coverage (21k entities, 1.3k relations) | SPARQL string-normalized exact + answer-set F1. Deterministic. No LLM |
| E4 | `wikimultihopqa` | `xanhho/2WikiMultihopQA` (official mirror of Alab-NII/2wikimultihop; ~192k: train 167k / dev 12.5k / test 12.5k; fields: `question, answer, supporting_facts{title,sent_id}, context{title,sentences}, evidences, type`) | Ho et al. COLING 2020, *Constructing A Multi-hop QA Dataset Leveraging Wikidata* (comparison / inference / compositional / bridge-comparison; 31% yes/no) | First true GraphRAG retrieval eval in this plan: same question+answer exactness plus `supporting_facts` recall and `evidences` (Wikidata triple path) for provenance (composer3 L5–L6, composer4 Level-B evidence-graph conversion) | Answer EM/F1 + supporting-fact recall. Local only. No LLM judge |

Basis in GraphRAG practice: KAG, HippoRAG 1/2, Youtu-GraphRAG, Graph-R1,
Cognee and fast-graphrag all benchmark on HotpotQA / 2Wiki / MuSiQue
(Lightfoot-GraphRAG dataset survey; fast-graphrag benchmarks README).
We pick **2Wiki over HotpotQA for E4** because 2Wiki adds explicit
`evidences` reasoning paths (triples), which HotpotQA lacks — stronger
exact-correctness signal per composer4 §5. We defer HotpotQA
(`hotpotqa/hotpot_qa`: distractor 97.9k, fullwiki corpus 5.2M) and MuSiQue
(`dgslibisey/MuSiQue`, hardest, 20 paragraphs/q) to E5/E6: heavier corpora,
same harness shape.

Explicitly deferred (later phases, same CLI): `GraphRAG-Bench/GraphRAG-Bench`
(needs LLM judge for summarization/creative tiers — violates no-LLM rule;
only its fact-retrieval tier fits this harness), STaRK, CFQ/GrailQA/KQA-Pro
(larger; Freebase versioning + 2025 NeurIPS audit finding ~57% avg factual
correctness across 16 KG-RAG sets — requires snapshot-pinning work per
composer4 §9), LUBM/WatDiv/SP2Bench/BSBM (synthetic RDF perf/CRUD, later).

## Phase E1 — MetaQA (baseline traversal)

Goal: prove deterministic 1-hop → multi-hop traversal over a tiny pinned KB.
- Load: `scripts/eval_fetch.py --eval metaqa --limit 10|100|full` (HF →
  `data/evals/metaqa/gold.jsonl` with `{id, question, answers[], hop}`).
- System under test: KB load (`kb.txt` triples → Oxigraph) + labelled-entity
  resolve + 1–3 hop constrained traversal. No embeddings, no LLM.
- Metric: Hits@1 / exact set match (order-insensitive, normalized lowercase).
- Gate: ≥ 50% on full test slice before E2. Start with 1-hop only; add 2-hop
  then 3-hop once 1-hop ≥ 80%.

## Phase E2 — QALD-9-plus English (real SPARQL)

Goal: prove SPARQL-exact correctness on human questions.
- Load: `--eval qald9plus` (filter `language == en`, ~779 rows).
- System under test: gold `query.sparql` executed against pinned snapshot
  (oracle check) + candidate planner output compared as answer sets.
  Preserve bag/DISTINCT/OPTIONAL/datatype semantics per composer4 §9.
- Metric: macro-F1 + exact-match rate; report Precision/Recall per QALD.
- Gate: ≥ 50% EM on full EN slice before E3.
- Record: endpoint snapshot id, dump date, query normalization rules in report.

## Phase E3 — LC-QuAD 2.0 (complex SPARQL)

Goal: prove complex-query coverage (10 types) with the same harness as E2.
- Load: `--eval lcquad2` (30k; run 10 → 100 → full).
- System under test: same SPARQL-exact path; focus fixes on qualifiers,
  counts, booleans, comparatives, temporals.
- Metric: EM + per-type breakdown (log which of the 10 types fails).
- Gate: ≥ 50% overall EM before E4.

## Phase E4 — 2WikiMultiHopQA (evidence + provenance)

Goal: prove multi-hop retrieval with verifiable evidence paths.
- Load: `--eval wikimultihopqa` (use dev 12,576; test answers hidden upstream).
- System under test: traversal over text + Wikidata triples → answer +
  `supporting_facts` + `evidences` path. Score answer EM/F1 **and**
  supporting-fact recall separately (composer3 §12: correctness ≠ retrieval).
- Metric: answer EM/F1; evidence recall; abstention accuracy on
  ambiguous/unsupported (must abstain, not guess).
- Gate: ≥ 50% answer EM on full dev slice to declare the 4-phase track done.
- Promotes to: HotpotQA-distractor, MuSiQue-answerable, GraphRAG-Bench
  fact-retrieval tier (same `EvalSpec` shape).

## Standardized CLI (extensible)

```
onto eval list
onto eval fetch --eval metaqa|qald9plus|lcquad2|wikimultihopqa [--limit 10|100|0] [--out data/evals/<eval>]
onto eval run   --eval <id> --stage sample10|sample100|full|final --gold <gold.jsonl> --pred <pred.jsonl> [--report <report.json>]
onto eval gate  <report.json>   # exit 0 iff accuracy >= 0.50
```

- `list`: the 4 specs above (id, HF dataset, splits, metric, paper, license).
- `fetch`: thin wrapper over `scripts/eval_fetch.py` (HF `datasets` lib);
  writes normalized `gold.jsonl`; `--limit 0` = full.
- `run`: pure-Rust exact scoring in `ontology-eval` (normalize → set-EM/F1);
  writes `{eval, stage, total, correct, accuracy, passed, timestamp}`.
- `gate`: enforces the 50% promotion rule in CI (`passed` + exit code).
- Adding E5+: implement `EvalSpec::new(...)` + optional gold normalizer;
  no CLI grammar change (registry-driven).

## Provenance / audit fields (every report)

`eval, stage, hf_dataset, hf_revision/commit, license, snapshot_date,
limit, total, correct, accuracy, threshold(0.50), passed, timestamp`.
Never self-certify: gold comes from HF/pinned dump; system output never
rewrites gold (composer3 §2, composer4 §9).
