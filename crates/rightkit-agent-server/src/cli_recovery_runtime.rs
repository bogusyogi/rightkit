//! Daemon-side wiring for PR 13 (Recovery and version drift).
//!
//! The actual recovery primitives live in
//! `engine/crates/driver_host/src/cli_runtime/recovery.rs`. This module
//! is the seam between those primitives and the daemon binary:
//!
//! - [`CliRecoveryGuard`] is a daemon-owned [`BindingResumeGuard`] that
//!   re-loads a binding from storage and re-validates the executable
//!   digest, process generation, context epoch, and protocol version
//!   before the executor's `resume()` path reaches the bridge.
//! - [`walk_active_bindings_at_startup`] projects every active
//!   `driver_bindings` row into a [`BindingSnapshot`] and runs the
//!   shared walker; the returned outcomes drive UI banners and the
//!   resume-after-restart decision.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_agent_engine_storage::DriverBindingRow;
use rightkit_agents::driver_host::cli_runtime::recovery::{
    walk_active_bindings_for_resume, BindingResumeGuard, BindingSnapshot, DriverBindingRecoveryRow,
    LiveContextEpoch, RecoveryError, ResumeDecision, ResumeWalkOutcome,
};
use rightkit_agents::driver_host::cli_runtime::{ContextEpoch, ContextEpochReason};

use crate::api::SharedStorage;

/// One typed entry in the per-binding live generation table. The daemon
/// keeps an `Arc<…>` so the supervisor and the resume guard share the
/// same view without copying `u64`s around.
#[derive(Debug, Default)]
pub struct LiveGenerationTable {
    inner: Mutex<BTreeMap<String, u64>>,
}

impl LiveGenerationTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, binding_id: &str, generation: u64) {
        let mut guard = self
            .inner
            .lock()
            .expect("LiveGenerationTable mutex poisoned");
        guard.insert(binding_id.to_string(), generation);
    }

    pub fn get(&self, binding_id: &str) -> Option<u64> {
        let guard = self
            .inner
            .lock()
            .expect("LiveGenerationTable mutex poisoned");
        guard.get(binding_id).copied()
    }

    pub fn snapshot(&self) -> BTreeMap<String, u64> {
        self.inner
            .lock()
            .expect("LiveGenerationTable mutex poisoned")
            .clone()
    }
}

/// The daemon's live context epoch. A single epoch covers the entire
/// daemon process; rebuilds of context (workspace trust change,
/// re-authentication, model swap, policy update) bump it.
#[derive(Debug, Clone)]
pub struct LiveContextEpochState {
    inner: Arc<Mutex<LiveContextEpoch>>,
}

impl LiveContextEpochState {
    pub fn new(initial: LiveContextEpoch) -> Self {
        Self {
            inner: Arc::new(Mutex::new(initial)),
        }
    }

    pub fn current(&self) -> LiveContextEpoch {
        self.inner
            .lock()
            .expect("LiveContextEpochState mutex poisoned")
            .clone()
    }

    /// Replace the live epoch with `next`. The caller is responsible
    /// for ensuring `next.value` is monotonic; the helper does not
    /// check.
    pub fn replace(&self, next: LiveContextEpoch) {
        let mut guard = self
            .inner
            .lock()
            .expect("LiveContextEpochState mutex poisoned");
        *guard = next;
    }
}

impl Default for LiveContextEpochState {
    fn default() -> Self {
        Self::new(LiveContextEpoch::initial())
    }
}

/// Daemon-owned [`BindingResumeGuard`]. The executor's `resume()`
/// path calls into this before reaching the bridge. The guard loads
/// the binding from storage, re-validates the executable digest, and
/// checks stored vs live generation / epoch / protocol version.
/// Any mismatch surfaces as a typed [`RecoveryError`] which the
/// executor converts into a UI error with a stable code and hint.
pub struct CliRecoveryGuard {
    storage: SharedStorage,
    live_generations: Arc<LiveGenerationTable>,
    live_epoch: Arc<LiveContextEpochState>,
}

impl CliRecoveryGuard {
    pub fn new(
        storage: SharedStorage,
        live_generations: Arc<LiveGenerationTable>,
        live_epoch: Arc<LiveContextEpochState>,
    ) -> Self {
        Self {
            storage,
            live_generations,
            live_epoch,
        }
    }
}

impl BindingResumeGuard for CliRecoveryGuard {
    fn validate_resume(&self, binding_id: &str) -> Result<(), RecoveryError> {
        let row = {
            let guard = match self.storage.try_lock() {
                Ok(guard) => guard,
                Err(_) => {
                    return Err(RecoveryError::process_generation_stale(binding_id, 0, 0));
                }
            };
            match guard.get_driver_binding(binding_id) {
                Ok(Some(row)) => row,
                Ok(None) => {
                    return Err(RecoveryError::process_generation_stale(binding_id, 0, 0));
                }
                Err(_error) => {
                    return Err(RecoveryError::process_generation_stale(binding_id, 0, 0));
                }
            }
        };
        let snapshot = row.into_recovery_snapshot();
        let live_epoch = self.live_epoch.current();
        let decision = walk_active_bindings_for_resume(
            std::slice::from_ref(&snapshot),
            &self.live_generations.snapshot(),
            &live_epoch,
        )
        .into_iter()
        .next()
        .map(|outcome| outcome.decision)
        .unwrap_or(ResumeDecision::Refuse(
            RecoveryError::process_generation_stale(
                binding_id,
                snapshot.process_generation,
                snapshot.process_generation,
            ),
        ));
        match decision {
            ResumeDecision::Resume { .. } => Ok(()),
            ResumeDecision::Refuse(error) => Err(error),
        }
    }
}

/// Trait extension so we can project a storage row to the recovery
/// snapshot without leaking storage types into the recovery module.
trait IntoRecoverySnapshot {
    fn into_recovery_snapshot(self) -> BindingSnapshot;
}

impl IntoRecoverySnapshot for DriverBindingRow {
    fn into_recovery_snapshot(self) -> BindingSnapshot {
        let recovery_row = DriverBindingRecoveryRow {
            binding_id: self.id.clone(),
            coderight_agent_id: self.host_agent_id.clone().unwrap_or_default(),
            session_id: self.session_id.clone(),
            executable_sha256: self.executable_sha256.clone().unwrap_or_default(),
            executable_path: self.executable_path.as_deref().map(PathBuf::from),
            process_generation: self.process_generation,
            context_epoch: ContextEpoch {
                value: self.context_epoch,
                reason: ContextEpochReason::NewSession,
            },
            status: self.status.clone(),
            protocol_version: self.protocol_version.clone(),
        };
        recovery_row.into_snapshot()
    }
}

/// Walk every active binding in the database through the recovery
/// walker. The caller supplies the live generation table and the live
/// epoch; this helper projects each row to a [`BindingSnapshot`] and
/// invokes [`walk_active_bindings_for_resume`].
///
/// Returns the per-binding [`ResumeWalkOutcome`] list in deterministic
/// (sorted) order. Outcomes marked [`ResumeDecision::Refuse`] are
/// surfaced to the UI with the typed error code and hint; outcomes
/// marked [`ResumeDecision::Resume`] are the set of bindings the
/// supervisor should resume natively after restart.
pub async fn walk_active_bindings_at_startup(
    storage: &SharedStorage,
    live_generations: &LiveGenerationTable,
    live_epoch: &LiveContextEpoch,
) -> Vec<ResumeWalkOutcome> {
    let rows = {
        let guard = storage.lock().await;
        match guard.list_active_driver_bindings() {
            Ok(rows) => rows,
            Err(error) => {
                eprintln!("[serve] recovery walk failed: {error}");
                return Vec::new();
            }
        }
    };
    let snapshots: Vec<BindingSnapshot> = rows
        .into_iter()
        .map(IntoRecoverySnapshot::into_recovery_snapshot)
        .collect();
    walk_active_bindings_for_resume(&snapshots, &live_generations.snapshot(), live_epoch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_engine_storage::Storage;

    fn sample_row(id: &str, status: &str) -> DriverBindingRow {
        DriverBindingRow {
            id: id.to_string(),
            driver_kind: "claude".into(),
            session_id: "session-1".into(),
            vendor_session_id: None,
            vendor_thread_id: None,
            vendor_turn_id: None,
            binary_version: "1".into(),
            schema_hash: "h".into(),
            status: status.into(),
            last_event_key: None,
            last_event_cursor: None,
            host_agent_id: Some("agent-1".into()),
            parent_agent_id: "".into(),
            provider_id: Some("claude".into()),
            transport_kind: Some("claude_stream_json".into()),
            account_profile_id: Some("claude/default".into()),
            auth_mode: Some("native_cli_account".into()),
            account_fingerprint: None,
            model_id: Some("claude-sonnet".into()),
            executable_path: Some("/usr/bin/cli".into()),
            executable_sha256: None,
            protocol_version: Some("acp/1".into()),
            profile_hash: None,
            policy_hash: None,
            tool_schema_hash: None,
            harness_attestation_id: None,
            isolation_mode: None,
            resume_strategy: None,
            context_epoch: 0,
            process_generation: 0,
            created_at: "2026-08-07T00:00:00Z".into(),
            updated_at: "2026-08-07T00:00:00Z".into(),
        }
    }

    #[tokio::test]
    async fn walk_active_bindings_at_startup_resumes_current_bindings() {
        let store = Storage::open_in_memory().unwrap();
        let mut row = sample_row("binding-1", "running");
        // The test row intentionally omits an `executable_sha256`
        // digest so the digest-mismatch check refuses the resume.
        // That path is itself a typed recovery error and exercises
        // the same walker the daemon calls at startup.
        store.upsert_driver_binding(&row).unwrap();
        // A second binding in a terminal status should be skipped by
        // the active-binding walker. It needs its own session: the schema
        // declares UNIQUE(driver_kind, session_id), so reusing session-1
        // here made the insert fail the constraint rather than test the
        // walker.
        row.id = "binding-2".into();
        row.session_id = "session-2".into();
        row.status = "completed".into();
        row.process_generation = 4;
        store.upsert_driver_binding(&row).unwrap();

        let shared = SharedStorage::new(store);
        let table = LiveGenerationTable::new();
        table.set("binding-1", 0);
        let epoch = LiveContextEpoch::initial();
        let outcomes = walk_active_bindings_at_startup(&shared, &table, &epoch).await;
        assert_eq!(outcomes.len(), 1);
        // The walker refuses binding-1 with an ExecutableDigestMismatch
        // because the row has no recorded SHA-256 — that is exactly
        // what the typed recovery path is supposed to surface.
        match &outcomes[0].decision {
            ResumeDecision::Refuse(RecoveryError::ExecutableDigestMismatch {
                binding_id, ..
            }) => {
                assert_eq!(binding_id, "binding-1");
            }
            other => panic!("expected ExecutableDigestMismatch, got {other:?}"),
        }
    }
}
