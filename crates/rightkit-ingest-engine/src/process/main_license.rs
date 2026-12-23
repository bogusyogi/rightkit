//! Licence lookup for headless runs. Only the desktop app reads the credential store: this asks its
//! headless branch for the verified capabilities, so the engine needs no store permission of its
//! own and never sees a token or a device id. Anything but a clear answer is Free.

use rightkit_ingest_protocol::host::host;
use rightkit_ingest_protocol::{entitlements_snapshot_for_tier, EntitlementsSnapshot, LicenseTier};
use std::time::Duration;

pub(super) fn load_verified_entitlements() -> EntitlementsSnapshot {
    let tier = ask_desktop_app().map_or(LicenseTier::Free, |snapshot| snapshot.tier);
    // Rebuild canonical capabilities from the freshly verified tier.
    entitlements_snapshot_for_tier(tier)
}

fn ask_desktop_app() -> Option<EntitlementsSnapshot> {
    let engine = std::env::current_exe().ok()?;
    let directory = engine.parent()?.canonicalize().ok()?;
    // Installed resources stay installer-owned; never resolve this via PATH.
    let app = directory
        .join(rightkit_ingest_protocol::exe_name(host().app_binary))
        .canonicalize()
        .ok()?;
    if app.parent() != Some(directory.as_path()) {
        return None;
    }
    let options = rightkit_child_process::RunOptions::new(Duration::from_secs(30));
    let output =
        rightkit_child_process::run(app, [host().licence.entitlements_arg], &options).ok()?;
    if output.timed_out || !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout.bytes).ok()
}

#[cfg(test)]
mod tests;
