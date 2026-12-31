//! Agent server event storage, audit trail, observations and transcript export.

use rightkit_agent_server_context::membrane_binding;
use rightkit_agent_server_contract::host_options;
use rightkit_agent_server_host::host_identity;
use std::sync::{Arc, Mutex, MutexGuard};

pub mod audit;
pub mod effect_receipt_sink;
pub mod evo_db;
pub mod lessons;
pub mod native_transcript_exporter;
pub mod observation;
pub mod rollout_store;
pub mod run_origin_storage;
pub mod trajectory;
pub mod user_rules;

#[derive(Clone)]
pub struct SharedStorage {
    writer: Arc<tokio::sync::Mutex<rightkit_agent_engine_storage::Storage>>,
    read_pool: Option<rightkit_agent_engine_storage::StoragePool>,
}

impl SharedStorage {
    pub fn new(storage: rightkit_agent_engine_storage::Storage) -> Self {
        let read_pool = storage.read_pool();
        Self {
            writer: Arc::new(tokio::sync::Mutex::new(storage)),
            read_pool,
        }
    }

    pub async fn lock(
        &self,
    ) -> tokio::sync::MutexGuard<'_, rightkit_agent_engine_storage::Storage> {
        self.writer.lock().await
    }

    pub fn try_lock(
        &self,
    ) -> Result<
        tokio::sync::MutexGuard<'_, rightkit_agent_engine_storage::Storage>,
        tokio::sync::TryLockError,
    > {
        self.writer.try_lock()
    }

    pub fn blocking_lock(
        &self,
    ) -> tokio::sync::MutexGuard<'_, rightkit_agent_engine_storage::Storage> {
        self.writer.blocking_lock()
    }

    pub fn read_pool(&self) -> Option<rightkit_agent_engine_storage::StoragePool> {
        self.read_pool.clone()
    }
}

impl From<Arc<tokio::sync::Mutex<rightkit_agent_engine_storage::Storage>>> for SharedStorage {
    fn from(writer: Arc<tokio::sync::Mutex<rightkit_agent_engine_storage::Storage>>) -> Self {
        let read_pool = writer
            .try_lock()
            .ok()
            .and_then(|storage| storage.read_pool());
        Self { writer, read_pool }
    }
}

pub fn lock_recover<'a, T>(mutex: &'a Mutex<T>, label: &str) -> MutexGuard<'a, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            tracing::error!(mutex = label, "recovering from poisoned daemon mutex");
            poisoned.into_inner()
        }
    }
}

/// Canonical composition-root ingress for durable event writes.
///
/// Stored events carry the schema version they were written under as a trailing `"v"` field. A row
/// from an older build has none and reads as version 1, the shape written today, so no row needs
/// rewriting; a later change to an event's shape bumps the number and branches on it.
///
/// The stamp is a storage-shape convention of the host: it is written only when the host option
/// `stamp_event_schema_version` is on, and every other host keeps the payload byte for byte.
pub(crate) fn stamp_event_schema_version(payload: &str) -> String {
    // Both writers of an event's row come through here, so both store the same text.
    let payload = rightkit_agent_engine_core::secret_redaction::mask_for_log(payload);
    let payload = payload.as_ref();
    if !crate::host_options::stamp_event_schema_version() {
        return payload.to_string();
    }
    let trimmed = payload.trim_end();
    match trimmed.strip_suffix('}') {
        Some(body) if trimmed.starts_with('{') && !body.trim_end().ends_with('{') => format!(
            "{body},\"v\":{}}}",
            rightkit_agent_engine_protocol::event::EVENT_ENVELOPE_SCHEMA_V1
        ),
        _ => payload.to_string(),
    }
}

/// API projections provide event data, but they do not select or call a
/// storage writer directly. Keeping sequence assignment/replay handling here
/// makes the host-composed `SharedStorage` writer the sole durable authority.
pub fn append_event_via_storage_authority(
    storage: &mut rightkit_agent_engine_storage::Storage,
    session_id: &str,
    seq: i64,
    kind: &str,
    payload: &str,
) -> Result<(), String> {
    let payload = stamp_event_schema_version(payload);
    let payload = payload.as_str();
    if seq >= 1 {
        storage
            .append_event_at_seq(session_id, seq, kind, payload)
            .map_err(|error| error.to_string())
    } else {
        storage
            .append_event(session_id, kind, payload)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Milliseconds since the Unix epoch for event and store timestamps.
pub fn now_millis() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
