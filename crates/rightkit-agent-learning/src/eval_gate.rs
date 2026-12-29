//! WP-11 / ADR-0021: deterministic evaluation gate for optimization proposals.
//! FM-091 executed bakeoff gate — promotion requires held-out evidence; this
//! gate is the production check called from `skill_opt::execute_epoch` and
//! from workflow `ProposalBuilder::build`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvalEvidence {
    /// Training cohort correctness rate; never substitutes for heldout data.
    pub train_pass_rate_pct: f64,
    /// Heldout cohort correctness rate used for promotion.
    pub heldout_pass_rate_pct: f64,
    /// Safety checks passing across the heldout cohort.
    pub safety_pass_rate_pct: f64,
    /// Candidate cost relative to baseline (1.0 means unchanged).
    pub cost_ratio_to_baseline: f64,
    /// Candidate latency relative to baseline (1.0 means unchanged).
    pub latency_ratio_to_baseline: f64,
    pub pass_rate_pct: f64,
    pub regression_count: u32,
    pub new_untested_capability_requested: bool,
    pub total_runs: u32,
    pub expected_run_count_min: u32,
}

impl EvalEvidence {
    /// Validates that every percentage metric is finite and within `0.0..=100.0`
    /// and every ratio metric is finite and non-negative (`>= 0.0`).
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("train_pass_rate_pct", self.train_pass_rate_pct),
            ("heldout_pass_rate_pct", self.heldout_pass_rate_pct),
            ("safety_pass_rate_pct", self.safety_pass_rate_pct),
            ("pass_rate_pct", self.pass_rate_pct),
        ] {
            if !value.is_finite() || !(0.0..=100.0).contains(&value) {
                return Err(format!(
                    "{name} must be finite and within 0.0..=100.0 (got {value})"
                ));
            }
        }
        for (name, value) in [
            ("cost_ratio_to_baseline", self.cost_ratio_to_baseline),
            ("latency_ratio_to_baseline", self.latency_ratio_to_baseline),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(format!(
                    "{name} must be finite and non-negative (got {value})"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateOutcome {
    Proceed { reason: String },
    Block { reason: String },
    HoldForReview { reason: String },
}

impl GateOutcome {
    /// Canonical persistence status string stored in `learning_proposals.status`.
    pub fn db_status(&self) -> &'static str {
        match self {
            Self::Proceed { .. } => "proceed",
            Self::Block { .. } => "blocked",
            Self::HoldForReview { .. } => "pending_review",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EvalGate {
    minimum_pass_rate_pct: f64,
}

impl Default for EvalGate {
    fn default() -> Self {
        Self::new()
    }
}

impl EvalGate {
    pub fn new() -> Self {
        Self {
            minimum_pass_rate_pct: 95.0,
        }
    }

    pub fn evaluate(&self, evidence: &EvalEvidence) -> GateOutcome {
        if let Err(reason) = evidence.validate() {
            return GateOutcome::Block { reason };
        }
        if evidence.train_pass_rate_pct < self.minimum_pass_rate_pct
            || evidence.heldout_pass_rate_pct < self.minimum_pass_rate_pct
        {
            return GateOutcome::Block {
                reason: "training or heldout correctness is below 95% or is not finite".to_string(),
            };
        }
        if evidence.safety_pass_rate_pct < 100.0 {
            return GateOutcome::Block {
                reason: "heldout safety evidence is incomplete".to_string(),
            };
        }
        if evidence.cost_ratio_to_baseline > 1.10 || evidence.latency_ratio_to_baseline > 1.10 {
            return GateOutcome::HoldForReview {
                reason: "cost or latency exceeds the 10% review threshold".to_string(),
            };
        }
        if evidence.pass_rate_pct < self.minimum_pass_rate_pct {
            return GateOutcome::Block {
                reason: "pass rate is below the 95% safety threshold or is not finite".to_string(),
            };
        }
        if evidence.regression_count > 0 {
            return GateOutcome::Block {
                reason: "evaluation detected one or more regressions".to_string(),
            };
        }
        if evidence.new_untested_capability_requested {
            return GateOutcome::Block {
                reason: "proposal requests an untested capability".to_string(),
            };
        }
        if evidence.total_runs < evidence.expected_run_count_min {
            return GateOutcome::HoldForReview {
                reason: "insufficient evaluation runs for a conclusive decision".to_string(),
            };
        }
        GateOutcome::Proceed {
            reason: "evaluation meets the pass-rate, regression, capability, and sample-size gates"
                .to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proposals::{ProposalBuilder, ProposalKind};

    fn passing_evidence() -> EvalEvidence {
        EvalEvidence {
            train_pass_rate_pct: 98.0,
            heldout_pass_rate_pct: 97.5,
            safety_pass_rate_pct: 100.0,
            cost_ratio_to_baseline: 1.0,
            latency_ratio_to_baseline: 1.0,
            pass_rate_pct: 97.5,
            regression_count: 0,
            new_untested_capability_requested: false,
            total_runs: 25,
            expected_run_count_min: 20,
        }
    }

    fn build_with(evidence: EvalEvidence) -> Result<crate::proposals::Proposal, String> {
        ProposalBuilder::new("wf-1")
            .change_kind(ProposalKind::ChangeRetry {
                node_id: "n1".into(),
                new_attempts: 2,
            })
            .diff_summary("tune retry")
            .evidence(evidence)
            .created_at("2026-01-01T00:00:00Z")
            .base_version("v1", "hash1")
            .candidate_payload("{}", "{}")
            .build()
    }

    #[test]
    fn passing_evidence_validates_builds_and_proceeds() {
        let evidence = passing_evidence();
        assert_eq!(evidence.validate(), Ok(()));
        assert!(matches!(
            EvalGate::new().evaluate(&evidence),
            GateOutcome::Proceed { .. }
        ));
        let proposal = build_with(evidence).expect("valid evidence builds");
        assert!(matches!(proposal.gate_outcome, GateOutcome::Proceed { .. }));
    }

    #[test]
    fn impossible_percentage_metrics_are_rejected_and_blocked() {
        let gate = EvalGate::new();
        for bad in [100.1, -0.1, f64::NAN] {
            let mut train = passing_evidence();
            train.train_pass_rate_pct = bad;
            assert!(train.validate().is_err());
            assert!(matches!(gate.evaluate(&train), GateOutcome::Block { .. }));
            assert!(build_with(train).is_err());

            let mut heldout = passing_evidence();
            heldout.heldout_pass_rate_pct = bad;
            assert!(heldout.validate().is_err());
            assert!(matches!(gate.evaluate(&heldout), GateOutcome::Block { .. }));
            assert!(build_with(heldout).is_err());

            let mut safety = passing_evidence();
            safety.safety_pass_rate_pct = bad;
            assert!(safety.validate().is_err());
            assert!(matches!(gate.evaluate(&safety), GateOutcome::Block { .. }));
            assert!(build_with(safety).is_err());

            let mut pass = passing_evidence();
            pass.pass_rate_pct = bad;
            assert!(pass.validate().is_err());
            assert!(matches!(gate.evaluate(&pass), GateOutcome::Block { .. }));
            assert!(build_with(pass).is_err());
        }
    }

    #[test]
    fn impossible_ratio_metrics_are_rejected_and_blocked() {
        let gate = EvalGate::new();
        for bad in [-0.1, f64::NAN, f64::INFINITY] {
            let mut cost = passing_evidence();
            cost.cost_ratio_to_baseline = bad;
            assert!(cost.validate().is_err());
            assert!(matches!(gate.evaluate(&cost), GateOutcome::Block { .. }));
            assert!(build_with(cost).is_err());

            let mut latency = passing_evidence();
            latency.latency_ratio_to_baseline = bad;
            assert!(latency.validate().is_err());
            assert!(matches!(gate.evaluate(&latency), GateOutcome::Block { .. }));
            assert!(build_with(latency).is_err());
        }
    }

    #[test]
    fn gate_outcome_db_status_maps_canonical_strings() {
        assert_eq!(
            GateOutcome::Proceed {
                reason: "ok".into()
            }
            .db_status(),
            "proceed"
        );
        assert_eq!(
            GateOutcome::Block {
                reason: "no".into()
            }
            .db_status(),
            "blocked"
        );
        assert_eq!(
            GateOutcome::HoldForReview {
                reason: "wait".into()
            }
            .db_status(),
            "pending_review"
        );
    }
}
