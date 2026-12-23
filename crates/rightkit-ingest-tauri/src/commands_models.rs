//! WS-13 shared Right Suite model store + first-run completion flag.
//!
//! The store lives outside the app: `<RightSuite>/models/<id>` with a
//! manifest, per-file sha256, cross-process locks, resumable downloads, and a
//! per-app `refs/` registry. The store work (status, ensure/download with
//! `model-store://progress` events, uninstall pruning) runs in the engine sidecar; the
//! commands here are thin forwarders to it. The app holds no speech model (speech runs in the
//! speech service), so the store carries the OCR model alone. The onboarding completion flag stays
//! in the shell.

use rightkit_ingest_protocol::{EngineRequest, ModelStoreStatusDto};
use rightkit_models::suite as ms;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

use crate::contract::app_data_root;
use crate::queue::Queue;

/// Frontend event carrying download progress (and the terminal error marker).
pub const PROGRESS_EVENT: &str = "model-store://progress";

/// Model ids of model commands that have not returned yet (one entry per
/// command and id). The engine writes a command's events before its response,
/// but the event forwarder is a separate thread, so a late event could reach
/// the frontend after the command resolved and the UI re-read status. The
/// forwarder drops events for models not listed here.
static IN_FLIGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn in_flight() -> std::sync::MutexGuard<'static, Vec<String>> {
    IN_FLIGHT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Registers a command's model ids until dropped (when the command returns).
struct InFlightGuard(Vec<String>);

impl InFlightGuard {
    fn begin(ids: Vec<String>) -> Self {
        in_flight().extend(ids.iter().cloned());
        Self(ids)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut listed = in_flight();
        for id in &self.0 {
            if let Some(at) = listed.iter().position(|listed_id| listed_id == id) {
                listed.swap_remove(at);
            }
        }
    }
}

/// True while a model command for `model_id` has not returned; the event
/// forwarder re-emits `model-store://progress` only then.
pub fn model_event_in_flight(model_id: &str) -> bool {
    in_flight().iter().any(|id| id == model_id)
}

#[derive(Debug, Serialize, Deserialize)]
struct OnboardingFlag {
    version: u32,
    completed_at: String,
    /// "completed" | "skipped_after_model" — informational only (the latter is legacy).
    outcome: String,
}

// ------------------------------------------------------------------ commands

/// Store status for every catalog model. `deep` upgrades the verify pass to
/// full SHA-256 (the Settings "verify" action); the default is the size-check
/// fast path used by the engine lookup.
#[tauri::command]
pub async fn model_store_status(
    queue: tauri::State<'_, Queue>,
    deep: Option<bool>,
) -> Result<ModelStoreStatusDto, String> {
    let supervisor = queue.supervisor();
    let deep = deep.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let request = EngineRequest::ModelStoreStatus { deep };
        // A full-hash verify can outlast the ordinary RPC deadline.
        let result = if deep {
            supervisor.call_long::<ModelStoreStatusDto>(request)
        } else {
            supervisor.call::<ModelStoreStatusDto>(request)
        };
        result.map_err(|error| error.message)
    })
    .await
    .map_err(|e| format!("model status task failed: {e}"))?
}

/// Download/repair one model (or every catalog model when `model_id` is
/// null) into the shared store. Emits `model-store://progress`. Single-flight:
/// a second call while a download runs fails fast with a clear message.
#[tauri::command]
pub async fn model_store_ensure(
    queue: tauri::State<'_, Queue>,
    model_id: Option<String>,
) -> Result<ModelStoreStatusDto, String> {
    // The engine validates the id and refuses an unknown one with the store's text.
    let ids: Vec<String> = match model_id.as_deref() {
        Some(id) => vec![id.to_string()],
        None => ms::catalog::catalog()
            .iter()
            .map(|spec| spec.id.to_string())
            .collect(),
    };
    let supervisor = queue.supervisor();
    tauri::async_runtime::spawn_blocking(move || -> Result<ModelStoreStatusDto, String> {
        let _in_flight = InFlightGuard::begin(ids);
        supervisor
            .call_long::<ModelStoreStatusDto>(EngineRequest::ModelStoreEnsure { model_id })
            .map_err(|error| error.message)
    })
    .await
    .map_err(|e| format!("model download task failed: {e}"))?
}

/// Uninstall hook: drop this app's ref file and delete models no remaining
/// app references. Returns the removed model ids.
#[tauri::command]
pub async fn model_store_unregister(queue: tauri::State<'_, Queue>) -> Result<Vec<String>, String> {
    let supervisor = queue.supervisor();
    tauri::async_runtime::spawn_blocking(move || {
        supervisor
            .call::<Vec<String>>(EngineRequest::ModelStoreUnregister)
            .map_err(|error| error.message)
    })
    .await
    .map_err(|e| format!("model unregister task failed: {e}"))?
}

// ------------------------------------------------------------- onboarding

fn onboarding_flag_path() -> PathBuf {
    app_data_root().join("onboarding.json")
}

/// Mark onboarding finished.
#[tauri::command]
pub fn onboarding_complete(skipped: Option<bool>) -> Result<(), String> {
    let path = onboarding_flag_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create app data: {e}"))?;
    }
    let flag = OnboardingFlag {
        version: 1,
        completed_at: completed_at_now(),
        outcome: if skipped.unwrap_or(false) {
            "skipped_after_model"
        } else {
            "completed"
        }
        .to_string(),
    };
    let json = serde_json::to_string_pretty(&flag).map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write(&path, json.as_bytes())
        .map_err(|e| format!("commit onboarding flag: {e}"))
}

/// UTC RFC 3339 time of now for the onboarding flag's informational `completed_at`.
fn completed_at_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    rightkit_time::DateTime::from_unix(secs, 0)
        .map(|time| time.format_rfc3339())
        .unwrap_or_default()
}
