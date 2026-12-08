//! Standardized no-LLM GraphRAG eval harness.
//!
//! Registry-driven: adding a future benchmark = one [`EvalSpec`] entry,
//! no CLI grammar change. Scoring is exact (normalized string/set match,
//! F1) so no LLM judge is required. Promotion between the 10 → 100 →
//! full → final stages is gated on [`PASS_THRESHOLD`] (50%).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Minimum whole-eval success rate required to advance to the next phase.
pub const PASS_THRESHOLD: f64 = 0.50;

/// Canonical eval identifiers (CLI `--eval` values). Append-only.
pub const EVAL_IDS: [&str; 4] = ["metaqa", "qald9plus", "lcquad2", "wikimultihopqa"];

/// Which rung of the per-phase ladder to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvalStage {
    /// First 10 records.
    Sample10,
    /// First 100 records.
    Sample100,
    /// Entire split.
    Full,
    /// Clean re-run after fixes.
    Final,
}

impl EvalStage {
    /// Parses a CLI `--stage` value.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "sample10" | "10" => Some(Self::Sample10),
            "sample100" | "100" => Some(Self::Sample100),
            "full" | "all" => Some(Self::Full),
            "final" => Some(Self::Final),
            _ => None,
        }
    }

    /// Record cap for the stage (`None` = no cap).
    #[must_use]
    pub fn limit(self) -> Option<usize> {
        match self {
            Self::Sample10 => Some(10),
            Self::Sample100 => Some(100),
            Self::Full | Self::Final => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sample10 => "sample10",
            Self::Sample100 => "sample100",
            Self::Full => "full",
            Self::Final => "final",
        }
    }
}

/// One registered benchmark. All fields render via `onto eval list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSpec {
    /// CLI id, e.g. `metaqa`.
    pub id: &'static str,
    /// Human title.
    pub title: &'static str,
    /// HuggingFace dataset repo, e.g. `camazlucas/MetaQA`.
    pub hf_dataset: &'static str,
    /// Source paper / challenge.
    pub paper: &'static str,
    /// License of the upstream data.
    pub license: &'static str,
    /// Split / size summary.
    pub split: &'static str,
    /// Primary metric computed by [`score_pair`] / [`score_batch`].
    pub metric: &'static str,
    /// Why this phase comes in this order.
    pub rationale: &'static str,
}

/// The four Phase E1–E4 specs from `design/graphrag/graphrag_eval_plan.md`.
#[must_use]
pub fn registry() -> Vec<EvalSpec> {
    vec![
        EvalSpec {
            id: "metaqa",
            title: "E1 MetaQA movie multi-hop (1-hop first)",
            hf_dataset: "camazlucas/MetaQA (+ structured mirror mhivanov123/metaqa-3hop)",
            paper: "Zhang et al. 2018, Variational Reasoning for QA with KB",
            license: "upstream (see HF card; kb.txt subject|relation|object)",
            split: "408k rows (train 329k / val 39.1k / test 39.1k); 1/2/3-hop",
            metric: "Hits@1 / exact entity-set match",
            rationale: "Simplest template-based traversal; labelled topic entity; no SPARQL dump needed.",
        },
        EvalSpec {
            id: "qald9plus",
            title: "E2 QALD-9-plus English (real SPARQL)",
            hf_dataset: "casey-martin/qald_9_plus (en ~779 rows of 7.92k multilingual)",
            paper: "Perevalov et al. QALD-9-plus; Usbeck et al. 2024 QALD-10 (SWJ)",
            license: "CC-BY-4.0 (HF card)",
            split: "en filter; fields: question, query.sparql, result.query",
            metric: "macro-F1 + exact-match rate",
            rationale: "Smallest human-curated real-world SPARQL eval; tests linking + OPTIONAL/FILTER/COUNT.",
        },
        EvalSpec {
            id: "lcquad2",
            title: "E3 LC-QuAD 2.0 (complex SPARQL)",
            hf_dataset: "mohnish/lc_quad (30k question+SPARQL, Wikidata/DBpedia 2018)",
            paper: "Dubey et al. ISWC 2019, LC-QuAD 2.0",
            license: "CC-BY-3.0 / CC-BY-4.0 (see HF card + figshare)",
            split: "30k; 10 question types; 21k entities / 1.3k relations",
            metric: "exact-match + per-type F1",
            rationale: "Same SPARQL-exact harness as E2 with broader complex-query coverage.",
        },
        EvalSpec {
            id: "wikimultihopqa",
            title: "E4 2WikiMultiHopQA (evidence + provenance)",
            hf_dataset: "xanhho/2WikiMultihopQA (official mirror; ~192k; dev 12,576)",
            paper: "Ho et al. COLING 2020",
            license: "Apache-2.0 (mirror card)",
            split: "dev 12,576 (test answers hidden); comparison/inference/compositional/bridge",
            metric: "answer EM/F1 + supporting-fact recall",
            rationale: "First retrieval eval: explicit evidences triple paths + supporting_facts for provenance.",
        },
    ]
}

/// Looks up one spec by CLI id.
#[must_use]
pub fn lookup(id: &str) -> Option<EvalSpec> {
    registry().into_iter().find(|spec| spec.id == id)
}

/// Lowercase-trimmed normalization shared by all exact scoring.
#[must_use]
pub fn normalize(value: &str) -> String {
    value.trim().to_lowercase()
}

/// Exact set equality after [`normalize`] (order-insensitive, deduped).
#[must_use]
pub fn sets_equal(gold: &[String], pred: &[String]) -> bool {
    let gold: HashSet<String> = gold.iter().map(|v| normalize(v)).collect();
    let pred: HashSet<String> = pred.iter().map(|v| normalize(v)).collect();
    gold == pred
}

/// Token-level F1 between one gold and one predicted answer string.
#[must_use]
pub fn f1(gold: &str, pred: &str) -> f64 {
    let gold_norm = normalize(gold);
    let pred_norm = normalize(pred);
    let gold: Vec<&str> = gold_norm.split_whitespace().collect();
    let pred: Vec<&str> = pred_norm.split_whitespace().collect();
    if gold.is_empty() && pred.is_empty() {
        return 1.0;
    }
    if gold.is_empty() || pred.is_empty() {
        return 0.0;
    }
    let mut counts = std::collections::HashMap::new();
    let gold_len = gold.len();
    for token in gold {
        *counts.entry(token).or_insert(0usize) += 1;
    }
    let mut overlap = 0usize;
    for token in &pred {
        if let Some(count) = counts.get_mut(token) {
            if *count > 0 {
                overlap += 1;
                *count -= 1;
            }
        }
    }
    if overlap == 0 {
        return 0.0;
    }
    let precision = overlap as f64 / pred.len() as f64;
    let recall = overlap as f64 / gold_len as f64;
    2.0 * precision * recall / (precision + recall)
}

/// Scores one record: exact set match wins, else single-answer F1 >= 1.0 counts.
#[must_use]
pub fn score_pair(gold: &[String], pred: &[String]) -> bool {
    if gold.is_empty() && pred.is_empty() {
        return true;
    }
    if sets_equal(gold, pred) {
        return true;
    }
    gold.len() == 1 && pred.len() == 1 && f1(&gold[0], &pred[0]) == 1.0
}

/// Scores a batch; returns `(correct, accuracy)`.
#[must_use]
pub fn score_batch(pairs: &[(&[String], &[String])]) -> (usize, f64) {
    let correct = pairs.iter().filter(|(g, p)| score_pair(g, p)).count();
    let accuracy = if pairs.is_empty() {
        0.0
    } else {
        correct as f64 / pairs.len() as f64
    };
    (correct, accuracy)
}

/// Promotion rule: whole-eval success rate >= 50%.
#[must_use]
pub fn passes_gate(accuracy: f64) -> bool {
    accuracy >= PASS_THRESHOLD
}

/// Serializable eval report written by `onto eval run`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalReport {
    pub eval: String,
    pub stage: String,
    pub hf_dataset: String,
    pub limit: Option<usize>,
    pub total: usize,
    pub correct: usize,
    pub accuracy: f64,
    pub threshold: f64,
    pub passed: bool,
    pub timestamp: DateTime<Utc>,
}

/// Builds a report from a scored batch.
#[must_use]
pub fn build_report(eval: &EvalSpec, stage: EvalStage, correct: usize, total: usize) -> EvalReport {
    let accuracy = if total == 0 {
        0.0
    } else {
        correct as f64 / total as f64
    };
    EvalReport {
        eval: eval.id.to_owned(),
        stage: stage.as_str().to_owned(),
        hf_dataset: eval.hf_dataset.to_owned(),
        limit: stage.limit(),
        total,
        correct,
        accuracy,
        threshold: PASS_THRESHOLD,
        passed: passes_gate(accuracy),
        timestamp: Utc::now(),
    }
}

/// Applies a stage cap to a record count (for slicing gold/pred inputs).
#[must_use]
pub fn apply_limit(total: usize, stage: EvalStage) -> usize {
    match stage.limit() {
        Some(cap) => total.min(cap),
        None => total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_has_four_evals() {
        let ids: Vec<&str> = registry().iter().map(|s| s.id).collect();
        assert_eq!(ids, EVAL_IDS);
    }

    #[test]
    fn gate_requires_half() {
        assert!(!passes_gate(0.49));
        assert!(passes_gate(0.50));
        assert!(passes_gate(1.0));
    }

    #[test]
    fn scoring_is_case_insensitive_set_match() {
        let gold = vec!["Acme Corporation".to_owned()];
        let pred = vec!["acme corporation ".to_owned()];
        assert!(score_pair(&gold, &pred));
    }
}
