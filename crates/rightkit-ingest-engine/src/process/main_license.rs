//! Licence lookup for headless runs. Only the desktop app reads the credential store: this asks its
//! headless branch for the verified capabilities, so the engine needs no store permission of its
//! own and never sees a token or a device id. Anything but a clear answer is Free.

use rightkit_ingest_protocol::host::host;
use rightkit_ingest_protocol::{entitlements_snapshot_for_tier, EntitlementsSnapshot, LicenseTier};
use std::time::Duration;

pub(super) fn load_verified_entitlements() -> EntitlementsSnapshot {
    let tier = tier_for(host().licence.entitlements_arg, ask_desktop_app);
    // Rebuild canonical capabilities from the freshly verified tier.
    entitlements_snapshot_for_tier(tier)
}

/// A host that names no question has no paid features: nobody is asked and everything is open.
fn tier_for(question: &str, ask: impl FnOnce() -> Option<EntitlementsSnapshot>) -> LicenseTier {
    if question.is_empty() {
        return LicenseTier::Pro;
    }
    ask().map_or(LicenseTier::Free, |snapshot| snapshot.tier)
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
    let output = crate::runtime_checks::run_tied(
        app,
        &[host().licence.entitlements_arg],
        Duration::from_secs(30),
    )
    .ok()?;
    if output.timed_out || !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout.bytes).ok()
}

#[cfg(test)]
mod tests;
