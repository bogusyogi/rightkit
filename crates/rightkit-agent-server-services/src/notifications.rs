//! Persist desktop notifications with the host quiet-hours policy.
use rightkit_agent_server_contract::{host_options, store_write};
use serde::{Deserialize, Serialize};
use std::path::{Path as FsPath, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationRow {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub read: bool,
    /// Unix seconds before which the row is held back (quiet hours); absent when delivered at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_at: Option<u64>,
}

pub fn append_desktop_notification(
    workspace_root: &FsPath,
    source: &str,
    schedule_id: Option<&str>,
    session_id: Option<&str>,
    title: impl Into<String>,
    body: impl Into<String>,
) -> Result<(NotificationRow, bool), String> {
    let now_seconds = current_unix_seconds();
    append_desktop_notification_at(
        workspace_root,
        source,
        schedule_id,
        session_id,
        title.into(),
        body.into(),
        now_seconds,
    )
}

/// Live attention-routing gate. Where the host sets `notifications_dropped_in_quiet_hours`, a
/// desktop notification is suppressed (not persisted) while the project's quiet hours are
/// active, so the operator is not interrupted, and the result says so (`false`). Otherwise the
/// notification is HELD, not dropped: it is persisted at once with `release_at` set to the Unix
/// second the quiet hours end (each window read in its own zone, the inbox's rules), the list
/// route and the attention list leave it out until then, and it appears when the time passes.
/// Quiet hours that never end hold nothing (deliver at once). The flag says whether the
/// notification is shown now (`true`) or held for later or dropped (`false`). `now_seconds` is
/// injected so the routing decision is deterministic.
fn append_desktop_notification_at(
    workspace_root: &FsPath,
    source: &str,
    schedule_id: Option<&str>,
    session_id: Option<&str>,
    title: String,
    body: String,
    now_seconds: u64,
) -> Result<(NotificationRow, bool), String> {
    let row = NotificationRow {
        id: format!("notification-{}", current_epoch_nanos()),
        kind: "desktopNotification".to_string(),
        title: truncate_notification_text(&title, 140),
        body: truncate_notification_text(&body, 4_000),
        source: source.to_string(),
        schedule_id: schedule_id.map(str::to_string),
        session_id: session_id.map(str::to_string),
        created_at: current_unix_timestamp(),
        read: false,
        release_at: None,
    };
    let root_str = workspace_root.to_string_lossy();
    let row = if host_options::notifications_dropped_in_quiet_hours() {
        if rightkit_agent_engine_attention::quiet_hours_active_in_zones(
            root_str.as_ref(),
            now_seconds,
            &rightkit_agent_engine_attention::zone_offset_secs,
        ) {
            // Quiet hours active: the notification is suppressed, and the caller is told so (R12).
            return Ok((row, false));
        }
        row
    } else {
        NotificationRow {
            release_at: rightkit_agent_engine_attention::quiet_hours_release_for_workspace(
                root_str.as_ref(),
                now_seconds,
            ),
            ..row
        }
    };
    let _guard = rightkit_agent_engine_attention::lock_attention_state();
    let path = notifications_store_path(workspace_root);
    let mut rows = load_notifications(workspace_root)?;
    rows.push(row.clone());
    save_notifications(&path, &rows)?;
    let shown = row.release_at.is_none();
    Ok((row, shown))
}

pub fn notifications_store_path(workspace_root: &FsPath) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("notifications.json")
}

pub fn load_notifications(workspace_root: &FsPath) -> Result<Vec<NotificationRow>, String> {
    let path = notifications_store_path(workspace_root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read notifications '{}': {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| {
        // A file that does not parse is kept aside, so the next write cannot
        // replace the only copy from an empty default (orchestration rule 23).
        let kept = store_write::set_aside_damaged(&path)
            .map(|to| format!("; kept as '{}'", to.display()))
            .unwrap_or_default();
        format!(
            "failed to parse notifications '{}': {e}{kept}",
            path.display()
        )
    })
}

pub fn save_notifications(path: &FsPath, rows: &[NotificationRow]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create notifications dir '{}': {e}",
                parent.display()
            )
        })?;
    }
    let raw = serde_json::to_string_pretty(rows)
        .map_err(|e| format!("failed to encode notifications: {e}"))?;
    store_write::write_store_file(path, raw.as_bytes())
        .map_err(|e| format!("failed to write notifications '{}': {e}", path.display()))
}

fn truncate_notification_text(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    value
        .chars()
        .take(max_chars.saturating_sub(16))
        .collect::<String>()
        + "...[truncated]"
}

fn current_epoch_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default()
}

fn current_unix_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    format!("unix:{secs}")
}

pub fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}
