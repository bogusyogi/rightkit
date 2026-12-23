//! What the core serves and how the shell may call it.
//!
//! The allowlist is the engine method table plus `ui.subscribe` and
//! `ui.shutdown`, for the one label the shell. Authority does not rest
//! on the label: `host.rs` demands the session secret on every frame.
//!
//! `CONTROL` methods change the lock or the key or end the process. The shell
//! sends them on a dedicated connection so a transition never queues behind a
//! slow read, and they are never replayed after the request was written.
//! `IDEMPOTENT` reads may be replayed on a fresh connection.

use rightkit_daemon::Allowlist;

use super::{SHUTDOWN, SUBSCRIBE};
use crate::engine_api::{lock, maintenance, reads};

/// Lock, key and process control: unlock, lock, enable, rotate, shut down.
pub(crate) const CONTROL: &[&str] = &[
    lock::SET_LOCK,
    lock::SET_LOCK_ENABLED,
    lock::LOCK_GENERATION,
    maintenance::ROTATE_DB_KEY,
    SHUTDOWN,
];

/// Pure reads: safe to resend on a new connection after a failed round trip.
pub(crate) const IDEMPOTENT: &[&str] = &[
    reads::LIST_THREADS,
    reads::LIST_LABELS,
    reads::UNREAD_COUNTS,
    reads::COUNT_THREADS,
    reads::SEARCH_THREADS,
    lock::LOCK_STATUS,
];

pub(crate) fn is_control(method: &str) -> bool {
    CONTROL.contains(&method)
}

pub(crate) fn is_idempotent(method: &str) -> bool {
    IDEMPOTENT.contains(&method)
}

/// Every engine method plus the two service methods, for the shell label only.
pub(crate) fn allowlist() -> Allowlist {
    let mut names: Vec<&'static str> = crate::engine_api::method_table().keys().copied().collect();
    names.push(SUBSCRIBE);
    names.push(SHUTDOWN);
    Allowlist::new().allow(crate::host::host().services.shell_label, names)
}

#[cfg(test)]
mod policy_tests;
