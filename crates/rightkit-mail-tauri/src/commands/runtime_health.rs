// `runtime_health` Tauri command. Returns a `RuntimeHealthSnapshot` for the
// Settings → About / Diagnostics panel. The snapshot shape is stable; each
// subsystem reports either live state or `Unwired` with a reason when runtime
// has not taken ownership yet.
//
// Current behaviour: the command is registered in the crate's command list, and
// the snapshot is assembled from a mix of the live runtime host and the
// engine's `runtime.health` answer.

use tauri::{AppHandle, Manager, State};

use rightkit_mail_engine::health::{OutboxHealth, RuntimeHost, SubsystemStatus};

/// Tauri command. Accepts no arguments beyond the AppHandle + injected
/// state. The host is `Send + Sync` because it owns only
/// `Vec<Arc<dyn RuntimeService>>`.
///
/// The per-service `services` array follows `SERVICE_NAMES` order; a service
/// that is not registered appears as a stub `unwired` row.
///
/// The database, sync and outbox halves describe the core's database, so
/// they come from the `runtime.health` engine method, as do the sync and outbox service rows; the
/// webview, OAuth and app-lock halves are the shell's. The command returns the snapshot as JSON,
/// which is the shape the Settings panel already reads.
#[tauri::command]
pub async fn runtime_health(
    app: AppHandle,
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    let core_parts =
        rightkit_mail_engine::engine::forward(&engine, "runtime.health", serde_json::json!({}))
            .await?;
    // The snapshot is assembled on the blocking pool.
    let snapshot = super::run_blocking("runtime_health", move || {
        let host = app.state::<RuntimeHost>();
        // The db, sync and outbox halves are overwritten from `core_parts` below,
        // as are their service rows, so the shell supplies unwired placeholders here.
        let db = RuntimeHost::db_health_unwired(String::new());
        let sync = RuntimeHost::sync_health_unwired();
        let outbox = OutboxHealth {
            status: SubsystemStatus::Unwired,
            reason: None,
            pending: 0,
            queued: 0,
            retryable_failed: 0,
            stuck: 0,
        };
        let webview = crate::bridge::read_shell_webview(&app);
        // The active flow is held inside `oauth::run_flow`; nothing reports it yet.
        let oauth = RuntimeHost::oauth_health_unwired();
        // The host's `health_snapshot` walks SERVICE_NAMES order and folds any
        // registered services' health into the output. Unregistered services
        // surface as stub `unwired` rows.
        host.health_snapshot(db, sync, outbox, webview, oauth)
    })
    .await?;
    let mut value = serde_json::to_value(&snapshot).map_err(|e| format!("runtime_health: {e}"))?;
    for key in ["db", "sync", "outbox"] {
        if let Some(part) = core_parts.get(key) {
            value[key] = part.clone();
        }
    }
    if let (Some(rows), Some(core_rows)) = (
        value["services"].as_array_mut(),
        core_parts["services"].as_array(),
    ) {
        for row in rows {
            if let Some(core_row) = core_rows.iter().find(|r| r["name"] == row["name"]) {
                *row = core_row.clone();
            }
        }
    }
    Ok(value)
}
