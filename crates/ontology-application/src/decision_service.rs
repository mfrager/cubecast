//! Strategy routing with recorded outcomes (Phase 9: design §20).
//!
//! The service reads a [`DecisionContext`], runs the configured router
//! (rule-based first; linear as the trees/logistic-regression adapter
//! shape), and appends a [`DecisionRecord`] per decision. Outcomes reported
//! via [`DecisionService::record_outcome`] complete the row, creating the
//! training data the next router version will learn from (training itself is
//! deferred). The validity gate lives in `ontology-core::decision`: invalid
//! strategies never win on speed.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    RwLock,
};

use ontology_core::config::DecisionConfig;
use ontology_core::decision::{
    Decision, DecisionContext, DecisionOutcome, DecisionRecord, LinearRouter, Router,
    RuleBasedRouter,
};
use ontology_core::error::{Error, Result};

/// Which router the service runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RouterKind {
    /// Deterministic rules over context features.
    #[default]
    RuleBased,
    /// Linear scorer with hand-set default weights.
    Linear,
}

impl RouterKind {
    /// Stable router name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuleBased => "rule-based",
            Self::Linear => "linear",
        }
    }

    /// Parses a router name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "rule-based" => Some(Self::RuleBased),
            "linear" => Some(Self::Linear),
            _ => None,
        }
    }
}

/// Routes strategy decisions and records decision-plus-outcome rows.
pub struct DecisionService {
    router: RouterKind,
    records: RwLock<Vec<DecisionRecord>>,
    seq: AtomicU64,
}

impl Default for DecisionService {
    fn default() -> Self {
        Self::new()
    }
}

impl DecisionService {
    /// Creates the service with the rule-based router and no records.
    #[must_use]
    pub fn new() -> Self {
        Self {
            router: RouterKind::RuleBased,
            records: RwLock::new(Vec::new()),
            seq: AtomicU64::new(1),
        }
    }

    /// Selects the router.
    #[must_use]
    pub fn with_router(mut self, router: RouterKind) -> Self {
        self.router = router;
        self
    }

    /// Applies the `[decision]` section.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Config`] for an unknown router name.
    pub fn with_config(mut self, config: &DecisionConfig) -> Result<Self> {
        self.router = RouterKind::parse(config.router.as_str()).ok_or_else(|| Error::Config {
            detail: format!(
                "decision.router must be \"rule-based\" or \"linear\", got {:?}",
                config.router
            ),
        })?;
        Ok(self)
    }

    /// Returns the active router name.
    #[must_use]
    pub fn router_name(&self) -> &'static str {
        match self.router {
            RouterKind::RuleBased => RuleBasedRouter.name(),
            RouterKind::Linear => LinearRouter::default().name(),
        }
    }

    /// Routes `ctx` and records the decision (outcome pending).
    pub fn decide(&self, ctx: &DecisionContext) -> Decision {
        let decision = match self.router {
            RouterKind::RuleBased => RuleBasedRouter.decide(ctx),
            RouterKind::Linear => LinearRouter::default().decide(ctx),
        };
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut records) = self.records.write() {
            records.push(DecisionRecord {
                seq,
                context: ctx.clone(),
                decision: decision.clone(),
                outcome: None,
            });
        }
        decision
    }

    /// Returns every recorded decision plus its outcome, when reported.
    #[must_use]
    pub fn records(&self) -> Vec<DecisionRecord> {
        self.records
            .read()
            .map(|records| records.clone())
            .unwrap_or_default()
    }

    /// Completes the training row for `seq`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] for an unknown sequence number.
    pub fn record_outcome(&self, seq: u64, outcome: DecisionOutcome) -> Result<()> {
        let mut records = self.records.write().map_err(|_| Error::Storage {
            detail: "decision record log poisoned".to_owned(),
        })?;
        let record = records
            .iter_mut()
            .find(|record| record.seq == seq)
            .ok_or_else(|| Error::NotFound {
                kind: "decision",
                id: seq.to_string(),
            })?;
        record.outcome = Some(outcome);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ontology_core::decision::{QuestionFeatures, RetrievalDecision};

    #[test]
    fn defaults_are_rule_based_and_empty() {
        let service = DecisionService::new();
        assert_eq!(service.router_name(), "rule-based-v1");
        assert!(service.records().is_empty());
    }

    #[test]
    fn decide_records_and_outcome_completes() {
        let service = DecisionService::new();
        let question = QuestionFeatures {
            ambiguity_score: 0.9,
            ..QuestionFeatures::default()
        };
        let decision = service.decide(&DecisionContext {
            question,
            ..DecisionContext::default()
        });
        assert_eq!(decision.strategy, RetrievalDecision::Abstain);
        let records = service.records();
        assert_eq!(records.len(), 1);
        service
            .record_outcome(
                records[0].seq,
                DecisionOutcome {
                    valid: true,
                    ..DecisionOutcome::default()
                },
            )
            .expect("record");
        assert!(service.records()[0]
            .outcome
            .as_ref()
            .is_some_and(|outcome| outcome.valid));
        assert!(service
            .record_outcome(999, DecisionOutcome::default())
            .is_err());
    }
}
