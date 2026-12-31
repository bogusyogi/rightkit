use super::*;
pub(crate) use rightkit_agent_server_state::api::{
    initial_license_features, LlmDispatchClassifier,
};

pub(crate) fn require_license_feature(
    state: &DaemonState,
    feature: &str,
) -> Result<(), StatusCode> {
    if state.has_license_feature(feature) {
        Ok(())
    } else {
        Err(StatusCode::PAYMENT_REQUIRED)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionEntryOutcome {
    Direct,
    Conduct,
}

pub(crate) async fn run_dispatched_session_entry<Emit, Direct, DirectFut, Conduct, ConductFut>(
    auto_routing_enabled: bool,
    task: &str,
    classifier: Option<&dyn DispatchClassifier>,
    mut emit_decision: Emit,
    direct: Direct,
    conduct: Conduct,
) -> Result<SessionEntryOutcome, String>
where
    Emit: FnMut(&DispatchDecision),
    Direct: FnOnce() -> DirectFut,
    DirectFut: std::future::Future<Output = Result<(), String>>,
    Conduct: FnOnce() -> ConductFut,
    ConductFut: std::future::Future<Output = Result<(), String>>,
{
    let decision = if auto_routing_enabled {
        DispatchRouter::new().decide(task, classifier).await
    } else {
        DispatchDecision::direct(
            1.0,
            if crate::host_options::license_enforced() {
                "Automatic dispatch routing is off (`orchestration.conductor-routing`, or the `routing` Pro feature is missing); running direct."
            } else {
                "Automatic dispatch routing is off (orchestration.conductor-routing); running direct."
            },
            JudgeSource::Heuristic,
        )
    };

    emit_decision(&decision);

    match decision.strategy {
        ExecutionStrategy::Direct => {
            direct().await?;
            Ok(SessionEntryOutcome::Direct)
        }
        ExecutionStrategy::Conduct { .. } => {
            conduct().await?;
            Ok(SessionEntryOutcome::Conduct)
        }
    }
}

// ── Request / response shapes ─────────────────────────────────────────────────
