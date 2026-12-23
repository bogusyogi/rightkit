//! Pro continuity across Apple devices (macOS) — drives the
//! app's Apple credential helper (a Swift login item) through
//! `rightkit_credentials::apple_helper::AppleHelper` (one JSON request line on
//! stdin, one reply line on stdout) to reach the synchronizable iCloud Keychain, and
//! the licence host's `/v1/licenses/bridge/*` endpoints, to let a
//! Pro user get Pro automatically on their next Apple device
//! without re-entering a key.
//!
//! The same state machine as the suite's other desktop apps.
//! Rust cannot call the Security framework's synchronizable-item APIs
//! directly, so this module never touches Keychain itself — it only
//! locates/spawns the helper and translates its JSON. The licence half of the
//! bridge (the `from-activation` and `exchange` calls, the lease envelope and
//! entitlement verification, the stored record) is `rightkit-license`'s
//! `LicenseClient::{bridge_publish, bridge_exchange}`.
//!
//! The wire contract to the licensing backend and the security rules for
//! what may and may not be synchronized are FROZEN by the iOS side — see
//! `ios-native/Shared/ProBridge.swift` (HTTP contract) and
//! `ios-native/Shared/AppleSyncedCredentialStore.swift` (Keychain rules).
//! This module is the macOS mirror of those two files combined; it does not
//! edit them.
//!
//! **The bridge token is not an entitlement.** It means only "this Apple
//! Account owns a valid Pro source and may request device
//! activation" — it unlocks nothing by itself and is never verified here.
//! The raw license key, the activation token, and the signed device
//! entitlement are never written to the synchronizable item; only the opaque
//! bridge token is. Once exchanged, the resulting lease is stored by the
//! licence client in the same device-only record a key-activated device uses,
//! after the same envelope, device, clock and signature verification a forged
//! exchange response cannot bypass.
#![cfg(target_os = "macos")]

use rightkit_credentials::apple_helper::{
    resolve_bundled_login_item, AppleHelper, HelperTrust, Scope,
};
use rightkit_credentials::Secret;
use rightkit_license::{BridgePlatform, SecretString};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// Local Keychain calls, not network calls, so this is far tighter than
/// the cloud-sync poll budget — bounded defense against a wedged helper
/// process, not a real expected duration.
const HELPER_TIMEOUT: Duration = Duration::from_secs(15);

const STATE_FILE: &str = "pro-bridge-state.json";
const ACCOUNT_PRO_BRIDGE: &str = "pro.bridge";
const ACCOUNT_SYNC_CONSENT: &str = "sync.consent";

// ---------------------------------------------------------------------------
// Local (device-only, NEVER synced) toggle state
// ---------------------------------------------------------------------------

/// HR-SYNC-002 (ported): iCloud transcript sync, synchronized Keychain
/// credentials, and backend Pro resolution are never treated as one store or
/// one state machine. This module owns the LATTER TWO — the
/// synchronizable-Keychain CREDENTIAL channel (`keychain_sync_enabled`,
/// whether this device's opaque Pro-bootstrap token is read/written through
/// iCloud Keychain at all) and the backend Pro-RESOLUTION channel
/// (`pro_resolution_enabled`, whether this device attempts to publish/consume
/// Pro through it) — as two genuinely independent preference bits with their
/// own reported status (`ProBridgeStatus.keychainReady` vs
/// `.proResolutionStatus`). One can be on while the other is off, and one's
/// failure is never reported as, or inferred from, the other's.
///
/// Absent state (no prior informed choice — first launch on a build carrying
/// this feature) defaults BOTH flags OFF: nothing is published or consumed
/// until the user explicitly opts in. Not itself synchronized, mirroring the
/// iOS `AppleSyncedCredentialStore.syncEnabledDefaultsKey` shape.
///
/// `suppress_consumption` belongs to the Pro-resolution half only: it is set
/// right before the frontend deactivates this device's license (see
/// `pro_bridge_suppress_consumption`) so a bridge-consuming launch cannot
/// race a deactivation and instantly re-activate the seat that was just
/// freed. It is cleared only by an explicit activation or an explicit
/// reconnect of Pro resolution, never implicitly by time or launch, and
/// never by the Keychain channel's own on/off state.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProBridgeState {
    v: u8,
    keychain_sync_enabled: bool,
    pro_resolution_enabled: bool,
    suppress_consumption: bool,
}

impl Default for ProBridgeState {
    fn default() -> Self {
        Self {
            v: 1,
            keychain_sync_enabled: false,
            pro_resolution_enabled: false,
            suppress_consumption: false,
        }
    }
}

fn state_path() -> PathBuf {
    rightkit_ingest_protocol::app_data_root().join(STATE_FILE)
}

fn read_state() -> ProBridgeState {
    std::fs::read(state_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_state(state: &ProBridgeState) -> Result<(), String> {
    let path = state_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("create pro bridge state dir: {err}"))?;
    }
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| format!("serialize pro bridge state: {err}"))?;
    rightkit_fs::atomic_write(&path, &bytes)
        .map_err(|err| format!("commit pro bridge state: {err}"))
}

/// Serialises every read-modify-write of the state file. The unified Mac
/// control fires the Keychain and Pro-resolution setters concurrently; without
/// this lock both read the same stale state, both write the same temp path,
/// the second rename fails with "commit pro bridge state: No such file", and
/// the last writer clobbers the other's flag.
static STATE_LOCK: Mutex<()> = Mutex::new(());

fn update_state(f: impl FnOnce(&mut ProBridgeState)) -> Result<ProBridgeState, String> {
    let _guard = STATE_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let mut state = read_state();
    f(&mut state);
    write_state(&state)?;
    Ok(state)
}

fn keychain_sync_enabled() -> bool {
    read_state().keychain_sync_enabled
}

fn pro_resolution_enabled() -> bool {
    read_state().pro_resolution_enabled
}

fn consumption_suppressed() -> bool {
    read_state().suppress_consumption
}

fn publish_account_sync_consent() -> Result<(), String> {
    helper()?
        .write(
            Scope::Synced,
            ACCOUNT_SYNC_CONSENT,
            &Secret::from_string(crate::shell_config::config().sync_consent_marker),
        )
        .map_err(|err| format!("Could not publish Apple sync consent: {err}"))
}

/// Whether the user has ever made an explicit local iCloud-sync choice on
/// this device — the `icloud-sync.json` settings file exists only after the
/// cloud-sync settings store has been written (the engine owns that file).
fn has_local_sync_choice() -> bool {
    rightkit_ingest_protocol::app_data_root()
        .join("cloud-sync")
        .join(rightkit_ingest_protocol::host::host().cloud.settings_file)
        .exists()
}

/// Adopt the versioned account-scoped marker only when this Mac has no prior
/// local decision in either Apple-sync state machine. An explicit local OFF
/// therefore survives every launch.
fn adopt_account_sync_consent_if_unset() -> Result<bool, String> {
    if state_path().exists() || has_local_sync_choice() {
        return Ok(false);
    }
    // The read still has to succeed (a failure is logged by the caller), but a
    // synchronized marker is historical account state, not local consent. It
    // may be stale after app data reset/reprovisioning, so its value must never
    // silently enable Keychain or Pro resolution on this device.
    helper()?
        .read(Scope::Synced, ACCOUNT_SYNC_CONSENT)
        .map_err(|err| format!("Could not read Apple sync consent: {err}"))?;
    Ok(false)
}

// ---------------------------------------------------------------------------
// Swift helper (the app's Apple credential login item). The request/reply
// plumbing, the deadline and the kill-and-reap of the child live in
// `rightkit_credentials::apple_helper::AppleHelper`.
// ---------------------------------------------------------------------------

/// The helper client, or the reason it is unavailable. The helper ships as its OWN nested .app
/// under `Contents/Library/LoginItems` (`keychain-access-groups` is only honoured for a binary
/// whose bundle carries a matching provisioning profile); `rightkit-credentials` resolves and
/// contains it and verifies its signature against the team before every exchange.
fn helper() -> Result<AppleHelper, String> {
    let name = crate::shell_config::config().apple_credential_helper;
    let path = resolve_bundled_login_item(name).map_err(|err| {
        format!("{name} helper not bundled ({err}) — Apple device continuity unavailable")
    })?;
    let trust = HelperTrust::team(crate::shell_config::config().apple_team_id)
        .map_err(|err| err.to_string())?;
    // A wedged helper must not be able to hang a Tauri command forever.
    Ok(AppleHelper::new_trusted(path, trust).timeout(HELPER_TIMEOUT))
}

/// The licence client the bridge calls through, or why it is unavailable.
fn license_client() -> Result<rightkit_license::LicenseClient, String> {
    crate::license::client().ok_or_else(|| "licensing is unavailable".to_string())
}

/// Publish this Mac's existing activation as a bridge, if it is Pro. The client mints the
/// bridge token from the stored activation and never changes the stored licence, so a failed
/// or offline attempt can never downgrade a valid local entitlement (the invariant the frozen
/// spec requires of both halves of this feature). `Ok(None)` means nothing can be published:
/// no licence granting access, or no activation credential.
fn publish_inner() -> Result<(), String> {
    let Some(bridge_token) = license_client()?
        .bridge_publish()
        .map_err(|err| err.to_string())?
    else {
        return Ok(());
    };
    helper()?
        .write(
            Scope::Synced,
            ACCOUNT_PRO_BRIDGE,
            &Secret::from_string(bridge_token.expose()),
        )
        .map_err(|err| format!("Could not store the synced Pro bridge: {err}"))
}

/// Consume an existing bridge from iCloud Keychain and, if it is still
/// valid, activate this device through it. The client stores a NEW lease only
/// on a fully verified success and never mutates or clears an existing
/// licence, so a missing bridge, an offline backend, or a rejected exchange
/// leaves this Mac exactly as Free (or Pro) as it already was.
fn consume_inner() -> Result<(), String> {
    if consumption_suppressed() {
        // This device just suppressed itself ahead of a deactivation (or has
        // not yet explicitly reconnected after doing so). A suppressed
        // device must never consume the shared bridge, no matter how many
        // launches happen while suppression is set.
        return Ok(());
    }
    let read = helper()?
        .read(Scope::Synced, ACCOUNT_PRO_BRIDGE)
        .map_err(|err| format!("Could not read the synced Pro bridge: {err}"))?;
    let bridge_token = read
        .as_ref()
        .map(Secret::expose_str)
        .transpose()
        .map_err(|err| format!("Could not read the synced Pro bridge: {err}"))?
        .filter(|value| !value.trim().is_empty());
    let Some(bridge_token) = bridge_token else {
        // No bridge yet — this Apple Account has never had a Pro source
        // reach iCloud Keychain, or it just hasn't propagated here yet. Not
        // an error: the normal license-entry UI stays the fallback.
        return Ok(());
    };
    license_client()?
        .bridge_exchange(SecretString::new(bridge_token), BridgePlatform::MacOs)
        .map_err(|err| err.to_string())?;
    // A fresh, fully verified activation through the bridge is itself an
    // explicit activation — clear any standing suppression so this device
    // does not stay locked out of future launch-time consumption.
    let _ = update_state(|state| state.suppress_consumption = false);
    Ok(())
}

/// The Mac launch algorithm (frozen order):
///  1. The local signed entitlement is authoritative — `pro_granted()`
///     verifies it offline against the compiled-in public key.
///  2. Pro + resolution on → publish this device's own activation as a bridge.
///  3. Free + resolution on → try to consume an existing bridge.
///  4. Otherwise: no-op, and the normal license-entry UI is the fallback the
///     frontend already renders whenever Pro is false.
///
/// Every failure here is logged and swallowed, never propagated as a hard
/// error — an offline Mac or an unreachable backend must boot exactly like
/// today, not block or degrade on this feature.
///
/// HR-SYNC-002: this is the BACKEND-resolution half only, gated on
/// `pro_resolution_enabled()` — the user's own stated preference for that
/// channel — never on `keychain_sync_enabled()` directly. The Keychain
/// channel being off is a runtime precondition (nothing to read/write), not
/// a second gate on the same flag, so it is reported through its own
/// `pro_bridge_resolution_blocked` warning and surfaced via
/// `ProBridgeStatus.proResolutionStatus`, never silently folded into "off".
fn run_launch_algorithm_inner() {
    if !pro_resolution_enabled() {
        return;
    }
    if !keychain_sync_enabled() {
        tracing::warn!(
            target: "rightkit_ingest_tauri::pro_bridge",
            "pro_bridge_resolution_blocked: Pro resolution is enabled but Keychain credential sync is off"
        );
        return;
    }
    if crate::license::pro_granted() {
        if let Err(err) = publish_inner() {
            tracing::warn!(
                target: "rightkit_ingest_tauri::pro_bridge",
                error = %err,
                "pro_bridge_publish_error"
            );
        }
    } else if let Err(err) = consume_inner() {
        tracing::warn!(
            target: "rightkit_ingest_tauri::pro_bridge",
            error = %err,
            "pro_bridge_consume_error"
        );
    }
}

/// Turning sync OFF: keep what this device needs in a device-only item and
/// leave the synced copy alone (deleting it would propagate to every device).
fn copy_synced_to_device_only() -> Result<bool, String> {
    helper()?
        .copy_synced_to_device_only(ACCOUNT_PRO_BRIDGE)
        .map_err(|err| err.to_string())
}

/// Runs the launch algorithm once, off the Tauri main thread. Called once
/// from `setup()` (see `main.rs`), mirroring `cloud_sync::start`'s call
/// shape but without a periodic loop — this is a launch-time check, not a
/// continuous sync. The engine learns of a bridge activation through the
/// licence client's change signal (`license::install`).
pub fn start() {
    tauri::async_runtime::spawn(async move {
        let _ = tauri::async_runtime::spawn_blocking(move || {
            // `adopt_account_sync_consent_if_unset` always resolves to
            // `false` today (see its body) — it is kept for its read of the
            // synced consent marker and the failure warning below, not for
            // its return value.
            if let Err(err) = adopt_account_sync_consent_if_unset() {
                tracing::warn!(
                    target: "rightkit_ingest_tauri::pro_bridge",
                    error = %err,
                    "apple_sync_consent_adopt_failed"
                );
            }
            run_launch_algorithm_inner();
        })
        .await;
    });
}

// ---------------------------------------------------------------------------
// Tauri commands. HR-SYNC-002: the CREDENTIAL half (Keychain sync) and the
// BACKEND half (Pro resolution) are two independent state machines from here
// down — independent setters, independent status fields, independent
// failure modes. The Settings control for a single "Pro on Apple devices"
// switch calls both setters. No "Sync now" for either half — publish/consume
// stay launch-driven only.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProBridgeStatus {
    keychain_ready: bool,
    keychain_detail: Option<String>,
    /// True while this device must not consume the shared bridge (set
    /// immediately before a frontend-driven deactivation; cleared only by an
    /// explicit activation or explicit reconnect of Pro resolution).
    consumption_suppressed: bool,

    // --- HR-SYNC-002: a status display must be able to show one half
    // succeeding while the other fails.
    keychain_sync_enabled: bool,
    pro_resolution_enabled: bool,
    /// `"off"` (resolution disabled), `"blocked_no_keychain"` (resolution
    /// enabled but the Keychain channel it depends on is off — its own
    /// distinct failure mode, never reported as plain "off"), or `"ok"`
    /// (resolution is eligible to run; this module never learns
    /// synchronously whether the last launch-driven publish/consume
    /// actually succeeded — that is reported only via warnings).
    pro_resolution_status: &'static str,
}

#[tauri::command]
pub async fn pro_bridge_status() -> Result<ProBridgeStatus, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let state = read_state();
        let keychain_sync_enabled = state.keychain_sync_enabled;
        let pro_resolution_enabled = state.pro_resolution_enabled;
        let suppressed = state.suppress_consumption;
        let pro_resolution_status: &'static str = if !pro_resolution_enabled {
            "off"
        } else if !keychain_sync_enabled {
            "blocked_no_keychain"
        } else {
            "ok"
        };
        let (keychain_ready, keychain_detail) =
            match helper().and_then(|helper| helper.status().map_err(|err| err.to_string())) {
                Ok(status) => (
                    status.ready,
                    if status.ready { None } else { status.detail },
                ),
                Err(err) => (false, Some(err)),
            };
        ProBridgeStatus {
            keychain_ready,
            keychain_detail,
            consumption_suppressed: suppressed,
            keychain_sync_enabled,
            pro_resolution_enabled,
            pro_resolution_status,
        }
    })
    .await
    .map_err(|err| format!("join pro_bridge_status: {err}"))
}

/// CREDENTIAL half only. Independent of Pro resolution: turning this off
/// never touches `pro_resolution_enabled`, and turning it on does not by
/// itself retry a Pro resolution attempt unless resolution is already on.
#[tauri::command]
pub async fn pro_bridge_set_keychain_sync_enabled(enabled: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = update_state(|state| state.keychain_sync_enabled = enabled)?;
        if !enabled {
            // Turning the Keychain channel OFF must never delete the synced
            // item — Apple propagates that deletion to every other device
            // signed into this Apple Account. Copy what this device still
            // needs into a device-only item, then simply stop touching the
            // synced scope; publish/consume are already gated on
            // `keychain_sync_enabled()` via `run_launch_algorithm_inner`.
            if let Err(err) = copy_synced_to_device_only() {
                tracing::warn!(
                    target: "rightkit_ingest_tauri::pro_bridge",
                    error = %err,
                    "pro_bridge_copy_local_error"
                );
            }
        } else {
            if let Err(err) = publish_account_sync_consent() {
                tracing::warn!(
                    target: "rightkit_ingest_tauri::pro_bridge",
                    error = %err,
                    "apple_sync_consent_publish_failed"
                );
            }
            if state.pro_resolution_enabled {
                // The Keychain channel just became available again and Pro
                // resolution already wants to run — worth an immediate retry
                // rather than waiting for the next launch.
                run_launch_algorithm_inner();
            }
        }
        Ok(())
    })
    .await
    .map_err(|err| format!("join pro_bridge_set_keychain_sync_enabled: {err}"))?
}

/// BACKEND (Pro-resolution) half only. Independent of the Keychain channel:
/// enabling this when Keychain sync is off persists the preference and
/// reports `proResolutionStatus: "blocked_no_keychain"` rather than
/// silently doing nothing or forcing the Keychain flag on.
#[tauri::command]
pub async fn pro_bridge_set_pro_resolution_enabled(enabled: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        update_state(|state| {
            state.pro_resolution_enabled = enabled;
            if enabled {
                // Turning resolution back ON is an explicit reconnect —
                // clears any standing consumption suppression left over from
                // a prior deactivation on this device.
                state.suppress_consumption = false;
            }
        })?;
        if enabled {
            // Best-effort immediate attempt so a user flipping this on sees
            // it take effect without relaunching. Failure here is exactly as
            // safe as any other launch-algorithm failure: nothing local is
            // mutated except on a fully verified success.
            run_launch_algorithm_inner();
        }
        Ok(())
    })
    .await
    .map_err(|err| format!("join pro_bridge_set_pro_resolution_enabled: {err}"))?
}

/// Set (or clear) consumption suppression. The frontend calls this with
/// `true` BEFORE it deactivates this device's license, so no launch-time
/// consume can race the deactivation and instantly re-activate the seat that
/// is about to be freed, and with `false` after an explicit activation. It
/// never itself touches the shared bridge or any license record — it only
/// flips the local, device-only flag `consume_inner` checks. An explicit
/// reconnect (`pro_bridge_set_pro_resolution_enabled(true)`), an explicit
/// activation or a fresh verified bridge activation (`consume_inner`'s own
/// success path) clears it; nothing else does.
#[tauri::command]
pub async fn pro_bridge_suppress_consumption(suppressed: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        update_state(|state| state.suppress_consumption = suppressed).map(|_| ())
    })
    .await
    .map_err(|err| format!("join pro_bridge_suppress_consumption: {err}"))?
}
