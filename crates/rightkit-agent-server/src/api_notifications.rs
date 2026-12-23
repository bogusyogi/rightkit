use axum::{
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path as FsPath, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;

pub fn notification_routes() -> Router<DaemonState> {
    Router::new()
        .route("/notifications", get(list_notifications_handler))
        .route(
            "/notifications/{id}/dismiss",
            post(dismiss_notification_handler),
        )
        .route(
            "/notifications/push-events/{id}",
            get(get_push_event_handler),
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotificationWorkspaceQuery {
    #[serde(default)]
    workspace_root: String,
}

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

pub(crate) fn notifications_openapi_components() -> Map<String, Value> {
    let mut schemas = Map::new();
    schemas.insert(
        "NotificationRow".to_string(),
        json!({
            "type": "object",
            "required": ["id", "kind", "title", "body", "source", "createdAt", "read"],
            "properties": {
                "id": {"type": "string"},
                "kind": {"type": "string"},
                "title": {"type": "string"},
                "body": {"type": "string"},
                "source": {"type": "string"},
                "scheduleId": {"type": ["string", "null"]},
                "sessionId": {"type": ["string", "null"]},
                "createdAt": {"type": "string"},
                "read": {"type": "boolean"},
                "releaseAt": {"type": "integer", "minimum": 0}
            },
            "additionalProperties": false
        }),
    );
    if crate::host_options::notifications_dropped_in_quiet_hours() {
        // Quiet hours drop a notification, so no row is ever held with a release time.
        if let Some(properties) = schemas
            .get_mut("NotificationRow")
            .and_then(|schema| schema.get_mut("properties"))
            .and_then(Value::as_object_mut)
        {
            properties.remove("releaseAt");
        }
    }
    schemas.insert(
        "NotificationsResponse".to_string(),
        json!({
            "type": "object",
            "required": ["workspaceRoot", "notificationStorePath", "unreadCount", "notifications"],
            "properties": {
                "workspaceRoot": {"type": "string"},
                "notificationStorePath": {"type": "string"},
                "unreadCount": {"type": "integer", "minimum": 0},
                "notifications": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/NotificationRow"}
                }
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "DismissNotificationRequest".to_string(),
        json!({
            "type": "object",
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "DismissNotificationResponse".to_string(),
        json!({
            "type": "object",
            "required": ["dismissed", "notification"],
            "properties": {
                "dismissed": {"type": "boolean"},
                "notification": {"$ref": "#/components/schemas/NotificationRow"}
            },
            "additionalProperties": false
        }),
    );
    schemas
}

pub(crate) fn notifications_response_schema() -> Value {
    json!({"$ref": "#/components/schemas/NotificationsResponse"})
}

pub(crate) fn dismiss_notification_request_schema() -> Value {
    json!({"$ref": "#/components/schemas/DismissNotificationRequest"})
}

pub(crate) fn dismiss_notification_response_schema() -> Value {
    json!({"$ref": "#/components/schemas/DismissNotificationResponse"})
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
    let row = if crate::host_options::notifications_dropped_in_quiet_hours() {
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

async fn list_notifications_handler(
    Query(query): Query<NotificationWorkspaceQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let root = notification_workspace_root(&query);
    let mut rows = load_notifications(&root).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // Rows held through quiet hours stay out of the list until their release time.
    let now = current_unix_seconds();
    rows.retain(|row| row.release_at.is_none_or(|release_at| release_at <= now));
    rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    let unread_count = rows.iter().filter(|row| !row.read).count();
    Ok(Json(serde_json::json!({
        "workspaceRoot": root,
        "notificationStorePath": notifications_store_path(&root),
        "unreadCount": unread_count,
        "notifications": rows,
    })))
}

async fn dismiss_notification_handler(
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<NotificationWorkspaceQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let root = notification_workspace_root(&query);
    let path = notifications_store_path(&root);
    let mut rows = load_notifications(&root).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some(row) = rows.iter_mut().find(|row| row.id == id) else {
        return Err(StatusCode::NOT_FOUND);
    };
    row.read = true;
    let notification = row.clone();
    save_notifications(&path, &rows).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::json!({
        "dismissed": true,
        "notification": notification,
    })))
}

fn notification_workspace_root(query: &NotificationWorkspaceQuery) -> PathBuf {
    if query.workspace_root.trim().is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        PathBuf::from(query.workspace_root.trim())
    }
}

pub fn notifications_store_path(workspace_root: &FsPath) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("notifications.json")
}

fn load_notifications(workspace_root: &FsPath) -> Result<Vec<NotificationRow>, String> {
    let path = notifications_store_path(workspace_root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read notifications '{}': {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| {
        // A file that does not parse is kept aside, so the next write cannot
        // replace the only copy from an empty default (orchestration rule 23).
        let kept = crate::store_write::set_aside_damaged(&path)
            .map(|to| format!("; kept as '{}'", to.display()))
            .unwrap_or_default();
        format!(
            "failed to parse notifications '{}': {e}{kept}",
            path.display()
        )
    })
}

fn save_notifications(path: &FsPath, rows: &[NotificationRow]) -> Result<(), String> {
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
    crate::store_write::write_store_file(path, raw.as_bytes())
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

fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Push to a sleeping phone (work order PSH-3), daemon side.
//
// When a session waits on an approval or an answer, fails or completes, the daemon asks the
// shared push gateway to notify the paired phone. The payload is generic: it names the app and
// carries one opaque event id, never the command, the diff or the session's words. Opening the
// notification calls `GET /notifications/push-events/{eventId}`, which says which session the id
// belongs to; the phone then loads the current state from the computer through the routes it
// already has. Nothing is approved from a notification: the route reads, and an approval still
// needs the device proof of `approvals.rs`.
//
// Off until a host turns it on with `set_push_notifications(true)` and installs a gateway with
// `set_push_gateway`. THE GATEWAY ITSELF IS PRANA'S (SRV-2, shared Apple push key); this file
// holds only the seam it plugs into. Nothing here opens a connection or holds a key.
// ---------------------------------------------------------------------------------------------

static PUSH_NOTIFICATIONS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Turns daemon push on or off. Off by default; a host turns it on once the push journey passes
/// (work order PSH-3, journey CJ-24).
pub fn set_push_notifications(on: bool) {
    PUSH_NOTIFICATIONS.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Whether the daemon asks the push gateway to notify the phone.
pub fn push_notifications() -> bool {
    PUSH_NOTIFICATIONS.load(std::sync::atomic::Ordering::SeqCst)
}

/// The four moments that reach a sleeping phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PushEventKind {
    WaitingOnApproval,
    WaitingOnAnswer,
    Failed,
    Completed,
}

/// What the gateway is asked to deliver. Generic by construction: there is no field for session
/// content, so none can leak into a push.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushNotification {
    /// Opaque id the phone presents when it opens the notification.
    pub event_id: String,
    /// The product name shown as the notification title.
    pub title: String,
    /// One fixed sentence, the same for every event.
    pub body: String,
}

/// The shared push gateway's client side, installed by the host once Prana's gateway (SRV-2) is
/// available. A failure is logged and never reaches the session.
pub trait PushGateway: Send + Sync {
    fn notify(
        &self,
        push: PushNotification,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + '_>>;
}

static PUSH_GATEWAY: std::sync::OnceLock<std::sync::Arc<dyn PushGateway>> =
    std::sync::OnceLock::new();

/// Installs the gateway client, once per process. Returns `false` when one is installed already.
pub fn set_push_gateway(gateway: std::sync::Arc<dyn PushGateway>) -> bool {
    PUSH_GATEWAY.set(gateway).is_ok()
}

#[derive(Clone, Debug)]
struct PushEventRecord {
    event_id: String,
    session_id: String,
    kind: PushEventKind,
    created_ms: u64,
}

/// How many recent push events can be opened. An id older than this, or from before a restart,
/// answers `404 push_event_unknown`; the phone then lists the session's pending work instead.
const PUSH_EVENTS_KEPT: usize = 512;

fn push_events() -> &'static std::sync::Mutex<std::collections::VecDeque<PushEventRecord>> {
    static EVENTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::VecDeque<PushEventRecord>>,
    > = std::sync::OnceLock::new();
    EVENTS.get_or_init(Default::default)
}

/// Asks the push gateway to notify the paired phone that `session_id` needs it. Returns the
/// opaque event id, or `None` when push is off, no gateway is installed or no async runtime is
/// running (nothing is sent in any of those cases). Delivery runs in the background.
///
/// Call it where the daemon learns a session is waiting on an approval or an answer, failed or
/// completed; the call sites are the engine's event hooks, not this file.
pub fn push_session_event(session_id: &str, kind: PushEventKind) -> Option<String> {
    if !push_notifications() {
        return None;
    }
    let gateway = PUSH_GATEWAY.get()?.clone();
    let runtime = tokio::runtime::Handle::try_current().ok()?;
    let event_id = rightkit_agent_engine_protocol::uuid_v7();
    {
        let mut events = crate::api::lock_recover(push_events(), "notifications.push_events");
        events.push_back(PushEventRecord {
            event_id: event_id.clone(),
            session_id: session_id.to_string(),
            kind,
            created_ms: current_unix_seconds().saturating_mul(1000),
        });
        while events.len() > PUSH_EVENTS_KEPT {
            events.pop_front();
        }
    }
    let push = PushNotification {
        event_id: event_id.clone(),
        title: rightkit_agent_config::app_name().to_string(),
        body: "Open to see what needs you.".to_string(),
    };
    runtime.spawn(async move {
        if let Err(error) = gateway.notify(push).await {
            tracing::warn!(event = "push_gateway_failed", %error, "push notification not delivered");
        }
    });
    Some(event_id)
}

/// `GET /notifications/push-events/{eventId}`: which session a push event id belongs to, and the
/// routes that load its current state. It carries no session content and decides nothing.
async fn get_push_event_handler(
    Path(event_id): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if !push_notifications() {
        return Err(StatusCode::NOT_FOUND);
    }
    let record = crate::api::lock_recover(push_events(), "notifications.push_events")
        .iter()
        .find(|record| record.event_id == event_id)
        .cloned();
    let Some(record) = record else {
        return Err(StatusCode::NOT_FOUND);
    };
    let encoded = rightkit_http::percent_encode_component(&record.session_id);
    Ok(Json(serde_json::json!({
        "eventId": record.event_id,
        "sessionId": record.session_id,
        "kind": record.kind,
        "createdAtMs": record.created_ms,
        "session": format!("/sessions/{encoded}"),
        "pending": format!("/sessions/{encoded}/pending"),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_openapi_components_cover_notification_routes() {
        let components = notifications_openapi_components();
        for name in [
            "NotificationRow",
            "NotificationsResponse",
            "DismissNotificationRequest",
            "DismissNotificationResponse",
        ] {
            assert!(components.contains_key(name), "missing {name}");
        }
        assert_eq!(
            notifications_response_schema()["$ref"],
            "#/components/schemas/NotificationsResponse"
        );
        assert_eq!(
            dismiss_notification_request_schema()["$ref"],
            "#/components/schemas/DismissNotificationRequest"
        );
        assert_eq!(
            dismiss_notification_response_schema()["$ref"],
            "#/components/schemas/DismissNotificationResponse"
        );
        assert_eq!(
            components["NotificationsResponse"]["properties"]["notifications"]["items"]["$ref"],
            "#/components/schemas/NotificationRow"
        );
    }

    #[test]
    fn quiet_hours_gate_holds_desktop_notification_until_quiet_hours_end() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let attention = root
            .join(rightkit_agent_config::state_dir_name())
            .join("attention");
        std::fs::create_dir_all(&attention).unwrap();
        let policy = json!({
            "workspaceRoot": root.to_string_lossy(),
            "enabled": true,
            "windows": [{"start": "22:00", "end": "07:00", "timezone": null}]
        });
        std::fs::write(
            attention.join("quiet-hours.json"),
            serde_json::to_string_pretty(&policy).unwrap(),
        )
        .unwrap();

        // 23:30 is inside the midnight-crossing quiet window: held until 07:00 next day.
        let (held, shown) = append_desktop_notification_at(
            root,
            "schedule",
            None,
            None,
            "title".to_string(),
            "body".to_string(),
            seconds_for_hhmm(23, 30),
        )
        .unwrap();
        assert!(
            !shown,
            "notification must not be shown during quiet hours"
        );
        assert_eq!(held.release_at, Some(seconds_for_hhmm(24 + 7, 0)));
        let stored = std::fs::read_to_string(notifications_store_path(root)).unwrap();
        assert!(stored.contains("releaseAt"), "the held row is stored");

        // 09:00 is outside the quiet window: delivered at once.
        let (delivered, shown) = append_desktop_notification_at(
            root,
            "schedule",
            None,
            None,
            "title".to_string(),
            "body".to_string(),
            seconds_for_hhmm(9, 0),
        )
        .unwrap();
        assert!(shown, "notification must be shown outside quiet hours");
        assert_eq!(delivered.release_at, None);
    }

    fn seconds_for_hhmm(hours: u64, minutes: u64) -> u64 {
        hours * 3_600 + minutes * 60
    }
}
