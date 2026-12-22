//! Workspace command surface: Calendar, Tasks, Drive, Meet. Extracted from the
//! commands monolith (M6).

pub(crate) mod drive;
use tauri::State;

/// All calendars in the account's calendarList.
#[tauri::command]
pub async fn list_calendars(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.list_calendars",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Calendar events for one calendar in a time range.
#[tauri::command]
pub async fn list_events(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_id: String,
    time_min: String,
    time_max: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.list_events",
        serde_json::json!({ "account_id": account_id, "calendar_id": calendar_id, "time_min": time_min, "time_max": time_max }),
    )
    .await
}

/// Google Tasks across the account's lists. `show_completed` surfaces completed
/// (hidden) tasks too.
#[tauri::command]
pub async fn list_tasks(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    show_completed: Option<bool>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.list_tasks",
        serde_json::json!({ "account_id": account_id, "show_completed": show_completed }),
    )
    .await
}

/// Create an instant Google Meet space for this account (explicit user
/// action, a button) — routes through the guard as a SafeMutation + audit.
#[tauri::command]
pub async fn create_meet(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.create_meet",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Create a calendar event (explicit user action). SafeMutation.
#[tauri::command]
pub async fn create_event(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_id: String,
    ev: serde_json::Value,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.create_event",
        serde_json::json!({ "account_id": account_id, "calendar_id": calendar_id, "ev": ev }),
    )
    .await
}

/// Update an existing calendar event (explicit user action). SafeMutation.
#[tauri::command]
pub async fn update_event(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_id: String,
    event_id: String,
    ev: serde_json::Value,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.update_event",
        serde_json::json!({ "account_id": account_id, "calendar_id": calendar_id, "event_id": event_id, "ev": ev }),
    )
    .await
    .map(|_| ())
}

/// Delete a calendar event (explicit user action). SafeMutation.
#[tauri::command]
pub async fn delete_event(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_id: String,
    event_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.delete_event",
        serde_json::json!({ "account_id": account_id, "calendar_id": calendar_id, "event_id": event_id }),
    )
    .await
    .map(|_| ())
}

/// Truncate a recurring series at an occurrence — "delete this and following
/// events" (sets the master's RRULE UNTIL to just before `occurrence_start`).
/// SafeMutation.
#[tauri::command]
pub async fn truncate_event_series(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_id: String,
    recurring_event_id: String,
    occurrence_start: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.truncate_event_series",
        serde_json::json!({ "account_id": account_id, "calendar_id": calendar_id, "recurring_event_id": recurring_event_id, "occurrence_start": occurrence_start }),
    )
    .await
    .map(|_| ())
}

/// RSVP to a calendar event (explicit user action). SafeMutation.
/// `response`: accepted | declined | tentative.
#[tauri::command]
pub async fn rsvp_event(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_id: String,
    event_id: String,
    self_email: String,
    response: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.rsvp_event",
        serde_json::json!({ "account_id": account_id, "calendar_id": calendar_id, "event_id": event_id, "self_email": self_email, "response": response }),
    )
    .await
    .map(|_| ())
}

/// The calendar invite carried by a mail, or null. ReadOnly.
#[tauri::command]
pub async fn message_invite(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.message_invite",
        serde_json::json!({ "account_id": account_id, "message_id": message_id }),
    )
    .await
}

/// Answer a mail's invite (explicit user action). SafeMutation.
/// `response`: accepted | declined | tentative.
#[tauri::command]
pub async fn answer_invite(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
    response: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.answer_invite",
        serde_json::json!({ "account_id": account_id, "message_id": message_id, "response": response }),
    )
    .await
}

/// Create a task in the default list (explicit user action). SafeMutation.
#[tauri::command]
pub async fn create_task(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    title: String,
    notes: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.create_task",
        serde_json::json!({ "account_id": account_id, "title": title, "notes": notes }),
    )
    .await
    .map(|_| ())
}

/// All task lists for an account (id + title). ReadOnly.
#[tauri::command]
pub async fn list_task_lists(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.list_task_lists",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Create a new task list (explicit user action). SafeMutation.
#[tauri::command]
pub async fn create_task_list(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    title: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.create_task_list",
        serde_json::json!({ "account_id": account_id, "title": title }),
    )
    .await
}

/// Rename a task list. SafeMutation.
#[tauri::command]
pub async fn rename_task_list(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    list_id: String,
    title: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.rename_task_list",
        serde_json::json!({ "account_id": account_id, "list_id": list_id, "title": title }),
    )
    .await
    .map(|_| ())
}

/// Delete a task list and its tasks (explicit user action + UI confirm). SafeMutation.
#[tauri::command]
pub async fn delete_task_list(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    list_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.delete_task_list",
        serde_json::json!({ "account_id": account_id, "list_id": list_id }),
    )
    .await
    .map(|_| ())
}

/// Clear all completed tasks from a list. SafeMutation.
#[tauri::command]
pub async fn clear_completed_tasks(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    list_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.clear_completed_tasks",
        serde_json::json!({ "account_id": account_id, "list_id": list_id }),
    )
    .await
    .map(|_| ())
}

/// Free/busy for a set of calendar ids / attendee emails over a window. ReadOnly.
#[tauri::command]
pub async fn free_busy(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    calendar_ids: Vec<String>,
    time_min: String,
    time_max: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.free_busy",
        serde_json::json!({ "account_id": account_id, "calendar_ids": calendar_ids, "time_min": time_min, "time_max": time_max }),
    )
    .await
}

/// Create a task in an explicit task list (explicit user action). SafeMutation.
#[tauri::command]
pub async fn create_task_in(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    list_id: String,
    title: String,
    notes: String,
    due: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.create_task_in",
        serde_json::json!({ "account_id": account_id, "list_id": list_id, "title": title, "notes": notes, "due": due }),
    )
    .await
    .map(|_| ())
}

/// Mark a task completed or restore it to needsAction. SafeMutation.
#[tauri::command]
pub async fn set_task_status(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    list_id: String,
    task_id: String,
    completed: bool,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.set_task_status",
        serde_json::json!({ "account_id": account_id, "list_id": list_id, "task_id": task_id, "completed": completed }),
    )
    .await
    .map(|_| ())
}

/// Permanently delete a task from a list. SafeMutation.
#[tauri::command]
pub async fn delete_task(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    list_id: String,
    task_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.delete_task",
        serde_json::json!({ "account_id": account_id, "list_id": list_id, "task_id": task_id }),
    )
    .await
    .map(|_| ())
}
