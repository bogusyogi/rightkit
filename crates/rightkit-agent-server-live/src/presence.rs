//! One process-local registry for client connections, workers and live sessions.
use rightkit_agent_server_supervision::daemon::clients::{
    ClientId, DaemonSupervisor, SessionId as SupervisorSessionId,
};
/// Process-local supervisor authority shared by HTTP attach/heartbeat/detach
/// paths. The durable client map remains the wire-facing lease record; this
/// index enforces one identity model for connection ownership and reconnects.
static CLIENT_SUPERVISOR: std::sync::OnceLock<std::sync::Mutex<DaemonSupervisor>> =
    std::sync::OnceLock::new();

pub fn client_supervisor() -> &'static std::sync::Mutex<DaemonSupervisor> {
    CLIENT_SUPERVISOR
        .get_or_init(|| std::sync::Mutex::new(DaemonSupervisor::start_empty(Vec::new(), 0)))
}

pub fn supervisor_attach_session(client_id: &str, session_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.attach_session(
            &ClientId(client_id.to_string()),
            rightkit_agent_server_supervision::daemon::clients::SessionId(session_id.to_string()),
        );
    }
}

pub fn supervisor_pause_session(client_id: &str, session_id: &str) -> Option<String> {
    let mut supervisor = client_supervisor().lock().ok()?;
    supervisor
        .attach_session(
            &ClientId(client_id.to_string()),
            rightkit_agent_server_supervision::daemon::clients::SessionId(session_id.to_string()),
        )
        .ok()?;
    supervisor
        .acquire_pause_lease(
            &ClientId(client_id.to_string()),
            &rightkit_agent_server_supervision::daemon::clients::SessionId(session_id.to_string()),
        )
        .ok()
        .map(|lease| lease.0)
}

pub fn supervisor_claim_worker(worker_id: &str, session_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.claim_worker(
            None,
            rightkit_agent_server_supervision::daemon::clients::SessionId(session_id.to_string()),
            rightkit_agent_server_supervision::daemon::clients::WorkerId(worker_id.to_string()),
        );
    }
}

pub fn supervisor_resume_session(client_id: &str, session_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.release_pause_for_session(
            &ClientId(client_id.to_string()),
            &rightkit_agent_server_supervision::daemon::clients::SessionId(session_id.to_string()),
        );
    }
}

pub fn supervisor_seed_startup_residency(scheduled_work: usize) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        supervisor.set_scheduled_work(scheduled_work);
        let _ = supervisor.startup_residency();
    }
}

pub fn supervisor_release_worker(worker_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.release_worker(
            None,
            &rightkit_agent_server_supervision::daemon::clients::WorkerId(worker_id.to_string()),
        );
    }
}

pub fn supervisor_worker_owners(
) -> Vec<rightkit_agent_server_supervision::daemon::clients::WorkerOwner> {
    client_supervisor()
        .lock()
        .map(|supervisor| supervisor.worker_owners())
        .unwrap_or_default()
}

pub fn supervisor_attached_client_count(session_id: &str) -> usize {
    client_supervisor()
        .lock()
        .map(|supervisor| {
            supervisor.attached_client_count(&SupervisorSessionId(session_id.to_string()))
        })
        .unwrap_or(0)
}

pub fn supervisor_client_is_live(client_id: &str) -> bool {
    client_supervisor()
        .lock()
        .map(|supervisor| supervisor.client_is_live(&ClientId(client_id.to_string())))
        .unwrap_or(false)
}
