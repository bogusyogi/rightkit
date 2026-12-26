//! iCloud-sync (phone → Mac queue) command surface — the Settings toggle that
//! drives `CloudSyncHandle`. Sync defaults OFF and only runs a worker while
//! enabled; a real CloudKit transport exists only on macOS and only in a build that carries the
//! helper, so `supported` lets the UI say so instead of offering a switch that cannot work.

use serde::Serialize;
use std::sync::Arc;
use tauri::Manager;

use crate::cloud_sync::{CloudSyncHandle, SupervisorEngine, SyncState};
use crate::queue::Queue;

/// Wire shape for the Settings row.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CloudSyncStatus {
    pub enabled: bool,
    /// `off` | `syncing` | `ready` | `unavailable` | `consent_needed`
    /// (the iCloud account changed; answer with `cloud_sync_grant_consent`)
    pub state: String,
    /// Human-readable reason when `state == "unavailable"` (no transport).
    pub detail: Option<String>,
    /// Whether this build can reach CloudKit at all (macOS with the helper in the app).
    pub supported: bool,
}

fn status_of(handle: &CloudSyncHandle) -> CloudSyncStatus {
    let (state, detail) = match handle.state() {
        SyncState::Off => ("off".to_string(), None),
        SyncState::Syncing => ("syncing".to_string(), None),
        SyncState::Ready => ("ready".to_string(), None),
        SyncState::Unavailable(message) => ("unavailable".to_string(), Some(message)),
        SyncState::ConsentNeeded => ("consent_needed".to_string(), None),
    };
    CloudSyncStatus {
        enabled: handle.is_enabled(),
        state,
        detail,
        supported: crate::cloud_sync::supported(),
    }
}

#[tauri::command]
pub fn cloud_sync_status(handle: tauri::State<CloudSyncHandle>) -> CloudSyncStatus {
    status_of(&handle)
}

/// Flip the Settings → General iCloud-sync switch. Enabling spawns the sync
/// worker bound to the live engine; disabling kills it before returning — an
/// off toggle means nothing touches iCloud, by construction.
#[tauri::command]
pub async fn set_cloud_sync_enabled(
    enabled: bool,
    app: tauri::AppHandle,
) -> Result<CloudSyncStatus, String> {
    // Waits for the engine, so not on the main thread, where a sync command runs.
    crate::commands::run_blocking_free(move || {
        let handle = app.state::<CloudSyncHandle>();
        let engine = SupervisorEngine::new(app.state::<Queue>().supervisor());
        handle.set_enabled(enabled, Arc::new(engine));
        Ok(status_of(&handle))
    })
    .await
}

/// "Sync now" nudge — wakes the worker out of its poll sleep. Refused when
/// sync is off so the UI can't prod a dead worker.
#[tauri::command]
pub async fn cloud_sync_now(app: tauri::AppHandle) -> Result<(), String> {
    crate::commands::run_blocking_free(move || {
        let handle = app.state::<CloudSyncHandle>();
        if !handle.is_enabled() {
            return Err(crate::text().sync.off.to_string());
        }
        handle.sync_now();
        Ok(())
    })
    .await
}

/// Answer the "You switched iCloud accounts" question once (status state
/// `consent_needed`): `merge = true` uploads this Mac's transcripts to the new
/// account, `false` ("start fresh") keeps every transcript that exists now on
/// this Mac only. Nothing is deleted locally or tombstoned remotely either way.
#[tauri::command]
pub async fn cloud_sync_grant_consent(
    merge: bool,
    app: tauri::AppHandle,
) -> Result<CloudSyncStatus, String> {
    crate::commands::run_blocking_free(move || {
        let handle = app.state::<CloudSyncHandle>();
        handle.grant_consent(merge)?;
        Ok(status_of(&handle))
    })
    .await
}
