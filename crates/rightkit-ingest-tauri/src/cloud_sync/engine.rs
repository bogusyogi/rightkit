//! `cloud_sync::engine` — the shell's link to the engine-hosted iCloud sync
//! (#27). The sync worker, mapper, hooks and settings live in the engine
//! (`rightkit_ingest_engine::cloud_sync_*`); this module is only the IPC surface the
//! shell needs: drive the service (including the user's answer to an account
//! change) and pump its CloudKit calls. `SupervisorEngine` binds the trait to the real
//! `EngineSupervisor`; tests substitute a fake `EngineLink`.

use std::path::Path;
use std::sync::Arc;

use rightkit_ingest_protocol::{
    CloudSyncControlOp, CloudSyncServiceStatus, CloudTransportEnvelope, CloudTransportPoll,
    CloudTransportReply, EngineRequest,
};

use crate::engine_supervisor::EngineSupervisor;

/// What the shell needs from the engine for iCloud sync. Sync, blocking calls,
/// like `EngineSupervisor::call`.
pub trait EngineLink: Send + Sync {
    /// One operation on the engine-hosted sync service.
    fn control(&self, dir: &Path, op: CloudSyncControlOp)
        -> Result<CloudSyncServiceStatus, String>;
    /// The next CloudKit call the engine's worker is waiting on, holding up to
    /// `wait_ms` for one. `None` = nothing was waiting.
    fn poll(&self, wait_ms: u32) -> Result<Option<CloudTransportEnvelope>, String>;
    /// Answer a polled call.
    fn reply(&self, call_id: u64, reply: CloudTransportReply) -> Result<(), String>;
}

pub struct SupervisorEngine {
    supervisor: Arc<EngineSupervisor>,
}

impl SupervisorEngine {
    pub fn new(supervisor: Arc<EngineSupervisor>) -> Self {
        Self { supervisor }
    }
}

impl EngineLink for SupervisorEngine {
    fn control(
        &self,
        dir: &Path,
        op: CloudSyncControlOp,
    ) -> Result<CloudSyncServiceStatus, String> {
        self.supervisor
            .call::<CloudSyncServiceStatus>(EngineRequest::CloudSyncControl {
                dir: dir.to_string_lossy().into_owned(),
                op,
            })
            .map_err(|e| e.message)
    }

    fn poll(&self, wait_ms: u32) -> Result<Option<CloudTransportEnvelope>, String> {
        self.supervisor
            .call::<CloudTransportPoll>(EngineRequest::CloudSyncTransportPoll { wait_ms })
            .map(|poll| poll.call)
            .map_err(|e| e.message)
    }

    fn reply(&self, call_id: u64, reply: CloudTransportReply) -> Result<(), String> {
        self.supervisor
            .call::<serde_json::Value>(EngineRequest::CloudSyncTransportReply { call_id, reply })
            .map(|_| ())
            .map_err(|e| e.message)
    }
}
