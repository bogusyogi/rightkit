//! WP-11 / ADR-0021: durable workflow optimization proposal persistence.
//! FM-091 persistence — proposals are idempotent by `id` (ON CONFLICT DO NOTHING)
//! and status-mapped from `GateOutcome` (proceed/blocked/pending_review).

use crate::proposals::Proposal;
use rightkit_agent_engine_storage::{Result, Storage};
use rightkit_db::rusqlite::params;
use std::sync::Arc;

#[derive(Clone)]
pub struct ProposalStore {
    pub storage: Arc<Storage>,
}

impl ProposalStore {
    pub fn new(storage: Arc<Storage>) -> Self {
        Self { storage }
    }

    pub fn upsert(&self, proposal: &Proposal) -> Result<()> {
        let json = serde_json::to_string(proposal)?;
        let status = proposal.gate_outcome.db_status();
        self.storage.conn().execute(
            "INSERT INTO learning_proposals (id, workflow_id, proposed_by, proposal_json, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO NOTHING",
            params![proposal.id, proposal.workflow_id, proposal.proposed_by, json, status, proposal.created_at],
        )?;
        Ok(())
    }

    pub fn list_pending_review(&self) -> Result<Vec<Proposal>> {
        let mut statement = self.storage.conn().prepare(
            "SELECT proposal_json FROM learning_proposals WHERE status IN ('pending_review', 'hold') ORDER BY created_at ASC",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|row| {
            let json = row?;
            serde_json::from_str(&json).map_err(rightkit_agent_engine_storage::StorageError::from)
        })
        .collect()
    }

    pub fn mark_applied(&self, proposal_id: &str, applied_at: &str) -> Result<()> {
        self.storage.conn().execute(
            "UPDATE learning_proposals SET status='applied', applied_at=?2 WHERE id=?1",
            params![proposal_id, applied_at],
        )?;
        Ok(())
    }

    pub fn mark_rejected(&self, proposal_id: &str, reason: &str) -> Result<()> {
        self.storage.conn().execute(
            "UPDATE learning_proposals SET status='rejected', rejection_reason=?2 WHERE id=?1",
            params![proposal_id, reason],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval_gate::{EvalEvidence, GateOutcome};
    use crate::proposals::{ProposalBuilder, ProposalKind};

    fn hold_evidence() -> EvalEvidence {
        EvalEvidence {
            train_pass_rate_pct: 98.0,
            heldout_pass_rate_pct: 98.0,
            safety_pass_rate_pct: 100.0,
            cost_ratio_to_baseline: 1.25,
            latency_ratio_to_baseline: 1.0,
            pass_rate_pct: 98.0,
            regression_count: 0,
            new_untested_capability_requested: false,
            total_runs: 25,
            expected_run_count_min: 20,
        }
    }

    fn proceed_evidence() -> EvalEvidence {
        EvalEvidence {
            cost_ratio_to_baseline: 1.0,
            ..hold_evidence()
        }
    }

    fn make_proposal(workflow_id: &str, created_at: &str, evidence: EvalEvidence) -> Proposal {
        ProposalBuilder::new(workflow_id)
            .change_kind(ProposalKind::ChangeRetry {
                node_id: "n1".into(),
                new_attempts: 2,
            })
            .diff_summary("proposal")
            .evidence(evidence)
            .created_at(created_at)
            .base_version("v1", "h1")
            .candidate_payload("{}", "{}")
            .build()
            .expect("proposal")
    }

    #[test]
    fn list_pending_review_returns_both_pending_review_and_legacy_hold_rows() {
        // `ProposalStore` takes an `Arc`, though the SQLite connection stays on one thread.
        #[allow(clippy::arc_with_non_send_sync)]
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
        let store = ProposalStore::new(Arc::clone(&storage));

        let legacy_hold = make_proposal("wf-hold", "2026-01-01T00:00:01Z", hold_evidence());
        assert!(matches!(
            legacy_hold.gate_outcome,
            GateOutcome::HoldForReview { .. }
        ));
        let legacy_json = serde_json::to_string(&legacy_hold).expect("serialize");
        storage
            .conn()
            .execute(
                "INSERT INTO learning_proposals (id, workflow_id, proposed_by, proposal_json, status, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'hold', ?5)",
                params![
                    legacy_hold.id,
                    legacy_hold.workflow_id,
                    legacy_hold.proposed_by,
                    legacy_json,
                    legacy_hold.created_at
                ],
            )
            .expect("insert legacy hold row");

        let pending = make_proposal("wf-pending", "2026-01-01T00:00:02Z", hold_evidence());
        store.upsert(&pending).expect("upsert pending_review row");

        let proceed = make_proposal("wf-proceed", "2026-01-01T00:00:03Z", proceed_evidence());
        store.upsert(&proceed).expect("upsert proceed row");

        let listed = store.list_pending_review().expect("list pending review");
        let ids: Vec<&str> = listed.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec![legacy_hold.id.as_str(), pending.id.as_str()]);
    }
}
