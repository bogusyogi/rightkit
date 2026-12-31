use super::*;

/// A daily background analysis task that feeds into the learning harness.
pub fn spawn_daily_analyzer(state: std::sync::Arc<crate::api::CollaborationCtx>) {
    tokio::spawn(async move {
        tokio::time::sleep(tokio::time::Duration::from_secs(60)).await;
        let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(86_400));
        loop {
            interval.tick().await;
            run_daily_analysis(&state).await;
        }
    });
}

pub(super) async fn run_daily_analysis(state: &crate::api::CollaborationCtx) {
    let started_at = crate::api::now_iso();
    let source = DaemonAnalyzerSource { state };
    let report = DailyAnalyzer::new().analyze(&source);
    let proposals_minted = mint_review_proposals(&state.learning, &report);
    // The analyzer only mints review proposals: a scheduled origin may not write
    // memory, so nothing is stored here without a person's approval.

    // FM-074 roster-status projection: every tick of the consolidation cycle
    // records its outcome so a status/roster surface can report it, instead
    // of the cycle running invisibly in the background. `memory_consolidation_status`
    // is a `rightkit_memory_client::ConsolidationStatusState` field the orchestrator
    // adds to `CollaborationCtx` (see the A11 wiring doc — this lane cannot edit
    // `CollaborationCtx` itself).
    state
        .memory_consolidation_status
        .record_run(rightkit_memory_client::ConsolidationRunOutcome {
            started_at,
            completed_at: crate::api::now_iso(),
            review_candidates_seen: report.review_candidates.len() as u64,
            memories_written: 0,
            repeated_failure_patterns: report.repeated_failures.len() as u64,
            proposals_minted,
            error: None,
        });
}

/// Turn a daily report's review candidates into learning proposals, deduped by
/// a stable `daily-analyzer-<session>` id so re-running the analysis is
/// idempotent. Pure over `(harness, report)` so it is unit-testable without a
/// full `CollaborationCtx`.
pub(super) fn mint_review_proposals(harness: &LearningHarness, report: &DailyReport) -> u64 {
    let mut minted = 0u64;
    for candidate in &report.review_candidates {
        let proposal = review_candidate_to_proposal(candidate);
        let is_new = harness.proposal(&proposal.id).is_none();
        harness.add_proposal_if_absent(proposal);
        if is_new {
            minted = minted.saturating_add(1);
        }
    }
    minted
}

pub(super) fn review_candidate_to_proposal(candidate: &ReviewCandidate) -> Proposal {
    let kind = match candidate.suggested_proposal_kind.as_str() {
        "HarnessRule" => ProposalKind::HarnessRule,
        "Workflow" => ProposalKind::Workflow,
        _ => ProposalKind::Memory,
    };
    Proposal {
        id: format!("daily-analyzer-{}", candidate.session_id),
        kind,
        summary: format!(
            "[daily-analyzer] {}: {}",
            candidate.session_id, candidate.reason
        ),
        evidence: String::new(),
        score: 0.5,
        status: ProposalStatus::Candidate,
        created_at: crate::api::now_iso(),
        age_sessions: 0,
        rejection_reason: None,
    }
}
