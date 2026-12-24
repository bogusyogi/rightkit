//! Small helpers every part of the host uses.

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_remote_gateway::audit;
use serde_json::Value;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// A line in the security audit.
pub(crate) fn audit(event: &str, fields: Value) {
    audit::record_security(event, fields);
}

/// A device id cut for the audit.
pub(crate) fn short(id: &str) -> String {
    audit::short_id(id)
}
