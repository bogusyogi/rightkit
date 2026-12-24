//! The circle's state folder and lock.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rightkit_mesh::devicelink::host::{
    CircleLock, CircleMigration, LEGACY_PULSE_CIRCLE_DIR, ServiceHostStatus, circle_host,
    circle_state_root, migrate_legacy_circle,
};
use serde_json::json;

use crate::log::{self, HostLog};

fn shared_root_on(switch: &str) -> bool {
    rightkit_env::non_empty(switch).is_some_and(|value| matches!(value.trim(), "1" | "on" | "true"))
}

/// The circle's state folder, resolved once per process. It stays the legacy folder under
/// `legacy_base` unless the environment variable `switch` turns the shared root on.
pub fn circle_root(legacy_base: &Path, switch: &str, log: HostLog) -> PathBuf {
    log::install(log);
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let legacy = legacy_base.join(LEGACY_PULSE_CIRCLE_DIR);
        if !shared_root_on(switch) {
            return legacy;
        }
        let Some(target) = circle_state_root() else {
            log::warn("device.circle_root_unresolved", json!({}));
            return legacy;
        };
        match migrate_legacy_circle(&legacy, &target) {
            Ok(CircleMigration::LeftInPlace) => {
                log::warn("device.circle_root_left_in_place", json!({}));
                legacy
            }
            Ok(outcome) => {
                log::info(
                    "device.circle_root",
                    json!({ "outcome": format!("{outcome:?}") }),
                );
                target
            }
            Err(error) => {
                log::warn(
                    "device.circle_root_migration_failed",
                    json!({ "error": error.to_string() }),
                );
                legacy
            }
        }
    })
    .clone()
}

/// The circle lock for `me`, or who holds it. Neither while the shared root is off or the lock
/// cannot be tried.
pub fn take_circle_lock(
    root: &Path,
    switch: &str,
    me: ServiceHostStatus,
) -> (Option<CircleLock>, Option<ServiceHostStatus>) {
    if !shared_root_on(switch) {
        return (None, None);
    }
    match CircleLock::try_acquire(root, me.host, me.persistent) {
        Ok(Some(held)) => (Some(held), None),
        Ok(None) => (None, Some(circle_host(root))),
        Err(error) => {
            log::warn(
                "device.circle_lock_failed",
                json!({ "error": error.to_string() }),
            );
            (None, None)
        }
    }
}
