//! Deterministic-first reasoning over evidence (Phase 9: design §24).
//!
//! The [`EntailmentProfile`] selects which reasoners run: RDFS
//! subclass/subproperty/domain/range, OWL equivalence and property
//! characteristics (any non-`None` [`OwlProfile`]), named Datalog rules,
//! temporal window filtering, and provenance tracing. The LLM-assisted reasoner stays a
//! disabled-gated adapter via [`ReasoningService::reason_with_llm`] —
//! [`Error::Unavailable`] when the connection has no backend — with strictly
//! validated output. Budgets bound work; they never relax correctness.

use ontology_core::error::Result;
use ontology_core::evidence::{EvidenceSet, LogicalForm, QueryRequest};
use ontology_core::llm::LlmConnection;
use ontology_core::reasoning::{
    CompositeReasoner, DatalogReasoner, DatalogRule, DomainRangeReasoner, EntailmentProfile,
    LlmReasoner, LogicalFormReasoner, OwlProfile, OwlReasoner, ProvenanceReasoner,
    SubclassReasoner, SubpropertyReasoner, TemporalReasoner,
};
use ontology_core::retrieval::{Reasoner, ReasoningContext, ReasoningOutput};

/// Runs profile-gated reasoners over evidence.
pub struct ReasoningService {
    profile: EntailmentProfile,
    datalog_rules: Vec<DatalogRule>,
    temporal_from: Option<String>,
    temporal_to: Option<String>,
    llm: LlmConnection,
}

impl Default for ReasoningService {
    fn default() -> Self {
        Self::new()
    }
}

impl ReasoningService {
    /// Creates the service: profile off, no rules, LLM disabled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            profile: EntailmentProfile::default(),
            datalog_rules: Vec::new(),
            temporal_from: None,
            temporal_to: None,
            llm: LlmConnection::disabled(),
        }
    }

    /// Sets the entailment profile.
    #[must_use]
    pub fn with_profile(mut self, profile: EntailmentProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Registers named Datalog rules; the profile selects them by name.
    #[must_use]
    pub fn with_datalog_rules(mut self, rules: Vec<DatalogRule>) -> Self {
        self.datalog_rules = rules;
        self
    }

    /// Sets the temporal window bounds (either may be open).
    #[must_use]
    pub fn with_temporal_window(mut self, from: Option<String>, to: Option<String>) -> Self {
        self.temporal_from = from;
        self.temporal_to = to;
        self
    }

    /// Attaches the LLM connection for the gated LLM-assisted reasoner.
    #[must_use]
    pub fn with_llm(mut self, llm: LlmConnection) -> Self {
        self.llm = llm;
        self
    }

    /// Replaces the LLM connection (follows `with_llm_backend`).
    pub fn set_llm(&mut self, llm: LlmConnection) {
        self.llm = llm;
    }

    /// Returns the active entailment profile.
    #[must_use]
    pub fn profile(&self) -> &EntailmentProfile {
        &self.profile
    }

    fn chain(&self) -> CompositeReasoner {
        let mut chain = CompositeReasoner::new();
        if self.profile.rdfs || self.profile.owl_profile != OwlProfile::None {
            chain = chain
                .with_reasoner(SubclassReasoner)
                .with_reasoner(SubpropertyReasoner)
                .with_reasoner(DomainRangeReasoner);
        }
        if self.profile.owl_profile != OwlProfile::None {
            chain = chain.with_reasoner(OwlReasoner);
        }
        if !self.profile.rules.is_empty() {
            let selected: Vec<DatalogRule> = self
                .datalog_rules
                .iter()
                .filter(|rule| self.profile.rules.iter().any(|name| name == &rule.name))
                .cloned()
                .collect();
            if !selected.is_empty() {
                chain = chain.with_reasoner(DatalogReasoner::new(selected));
            }
        }
        if self.profile.temporal {
            chain = chain.with_reasoner(TemporalReasoner::new(
                self.temporal_from.clone(),
                self.temporal_to.clone(),
            ));
        }
        if self.profile.provenance_aware {
            chain = chain.with_reasoner(ProvenanceReasoner);
        }
        chain
    }

    /// Reasons over `evidence` with the profile-gated deterministic chain.
    ///
    /// # Errors
    ///
    /// Propagates reasoner failures; budgets cap derivations.
    pub async fn reason(
        &self,
        query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        self.chain().reason(query, evidence, ctx).await
    }

    /// Executes one logical form over `evidence`.
    ///
    /// # Errors
    ///
    /// Propagates execution failures.
    pub async fn reason_logical(
        &self,
        query: &QueryRequest,
        form: LogicalForm,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        LogicalFormReasoner::new(form)
            .reason(query, evidence, ctx)
            .await
    }

    /// LLM-assisted reasoning with schema-validated output.
    ///
    /// Disabled-gated: [`Error::Unavailable`] when the connection has no
    /// backend; unknown supports or malformed derivations fail closed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unavailable`] when disabled and [`Error::validation`]
    /// when the derivation fails schema checks.
    pub async fn reason_with_llm(
        &self,
        query: &QueryRequest,
        evidence: EvidenceSet,
        ctx: &ReasoningContext,
    ) -> Result<ReasoningOutput> {
        LlmReasoner::new(self.llm.clone())
            .reason(query, evidence, ctx)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn empty_profile_derives_nothing() {
        let service = ReasoningService::new();
        let output = service
            .reason(
                &QueryRequest::new("q", "q?"),
                EvidenceSet::default(),
                &ReasoningContext::default(),
            )
            .await
            .expect("reason");
        assert!(output.derived_facts.is_empty());
    }

    #[tokio::test]
    async fn disabled_llm_reasoner_is_unavailable() {
        let service = ReasoningService::new();
        assert!(matches!(
            service
                .reason_with_llm(
                    &QueryRequest::new("q", "q?"),
                    EvidenceSet::default(),
                    &ReasoningContext::default(),
                )
                .await,
            Err(ontology_core::error::Error::Unavailable { .. })
        ));
    }
}
