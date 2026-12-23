//! Workspace group (Calendar, Tasks, Meet, Drive). Fakes only: the temp database and fake
//! credential store from the settings tests; the network is never reached. Each command runs up
//! to the point where Google traffic would start: the error text, the guard's audit row and the
//! input validation.

use super::creds::{embedded_client_id, embedded_client_secret};
use super::settings_tests::{audit_rows, ctx, ACCT};
use super::*;
use serde_json::json;

fn ev(summary: &str) -> Value {
    json!({ "summary": summary, "startRfc3339": "2026-01-01T10:00:00Z",
        "endRfc3339": "2026-01-01T11:00:00Z", "timeZone": "UTC", "reminderMinutes": null,
        "recurrence": null })
}

fn with_account(extra: Value) -> Value {
    let mut v = json!({ "account_id": ACCT });
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v
}

/// Method, params, and the audit action the guard records (None = read-only).
fn calls() -> Vec<(&'static str, Value, Option<&'static str>)> {
    let a = with_account;
    let range = json!({ "calendar_id": "c1", "time_min": "a", "time_max": "b" });
    vec![
        ("workspace.list_calendars", a(json!({})), None),
        ("workspace.list_events", a(range), None),
        (
            "workspace.list_tasks",
            a(json!({ "show_completed": true })),
            None,
        ),
        ("workspace.create_meet", a(json!({})), Some("create_meet")),
        (
            "workspace.create_event",
            a(json!({ "calendar_id": "c1", "ev": ev("Lunch") })),
            Some("create_event"),
        ),
        (
            "workspace.update_event",
            a(json!({ "calendar_id": "c1", "event_id": "e1", "ev": ev("Lunch") })),
            Some("update_event"),
        ),
        (
            "workspace.delete_event",
            a(json!({ "calendar_id": "c1", "event_id": "e1" })),
            Some("delete_event"),
        ),
        (
            "workspace.truncate_event_series",
            a(json!({ "calendar_id": "c1", "recurring_event_id": "r1",
                "occurrence_start": "2026-01-01T10:00:00Z" })),
            Some("truncate_event_series"),
        ),
        (
            "workspace.rsvp_event",
            a(json!({ "calendar_id": "c1", "event_id": "e1",
                "self_email": ACCT, "response": "accepted" })),
            Some("rsvp_event"),
        ),
        (
            "workspace.message_invite",
            a(json!({ "message_id": "m1" })),
            None,
        ),
        (
            "workspace.answer_invite",
            a(json!({ "message_id": "m1", "response": "accepted" })),
            Some("answer_invite"),
        ),
        (
            "workspace.create_task",
            a(json!({ "title": "T", "notes": "" })),
            Some("create_task"),
        ),
        ("workspace.list_task_lists", a(json!({})), None),
        (
            "workspace.create_task_list",
            a(json!({ "title": "L" })),
            Some("create_task_list"),
        ),
        (
            "workspace.rename_task_list",
            a(json!({ "list_id": "l1", "title": "L2" })),
            Some("rename_task_list"),
        ),
        (
            "workspace.delete_task_list",
            a(json!({ "list_id": "l1" })),
            Some("delete_task_list"),
        ),
        (
            "workspace.clear_completed_tasks",
            a(json!({ "list_id": "l1" })),
            Some("clear_completed_tasks"),
        ),
        (
            "workspace.free_busy",
            a(json!({ "calendar_ids": ["c1"], "time_min": "a", "time_max": "b" })),
            None,
        ),
        (
            "workspace.create_task_in",
            a(json!({ "list_id": "l1", "title": "T", "notes": "", "due": "" })),
            Some("create_task_in"),
        ),
        (
            "workspace.set_task_status",
            a(json!({ "list_id": "l1", "task_id": "t1", "completed": true })),
            Some("set_task_status"),
        ),
        (
            "workspace.delete_task",
            a(json!({ "list_id": "l1", "task_id": "t1" })),
            Some("delete_task"),
        ),
        (
            "workspace.list_drive_files",
            a(
                json!({ "folder_id": null, "query": null, "page_token": null,
                "shelf": null, "mime_filter": null }),
            ),
            None,
        ),
        ("workspace.drive_storage_quota", a(json!({})), None),
        (
            "workspace.drive_download",
            a(json!({ "file_id": "f1", "mime_type": "text/plain", "filename": "x.txt" })),
            None,
        ),
        (
            "workspace.drive_attach_file",
            a(json!({ "file_id": "f1", "mime_type": "text/plain", "filename": "x.txt" })),
            None,
        ),
        (
            "workspace.drive_upload",
            a(
                json!({ "filename": "x.txt", "mime_type": "", "data_b64": "AQID",
                "parent_id": null }),
            ),
            Some("drive_upload"),
        ),
        (
            "workspace.drive_create_folder",
            a(json!({ "name": "F", "parent_id": null })),
            Some("drive_create_folder"),
        ),
        (
            "workspace.drive_rename",
            a(json!({ "file_id": "f1", "new_name": "N" })),
            Some("drive_rename"),
        ),
        (
            "workspace.drive_move",
            a(json!({ "file_id": "f1", "new_parent": "p", "old_parent": null })),
            Some("drive_move"),
        ),
        (
            "workspace.drive_trash",
            a(json!({ "file_id": "f1" })),
            Some("drive_trash"),
        ),
        (
            "workspace.drive_share",
            a(json!({ "file_id": "f1", "email": "b@example.com", "role": "reader" })),
            Some("drive_share"),
        ),
        (
            "workspace.drive_list_permissions",
            a(json!({ "file_id": "f1" })),
            None,
        ),
        (
            "workspace.drive_revoke_permission",
            a(json!({ "file_id": "f1", "permission_id": "p1" })),
            Some("drive_revoke_permission"),
        ),
    ]
}

fn failed(msg: &str) -> EngineError {
    EngineError::Failed(msg.to_string())
}

#[test]
fn commands_stop_at_missing_credentials_and_audit_only_mutations() {
    if embedded_client_id().is_some() && embedded_client_secret().is_some() {
        return; // a host with embedded Google credentials always resolves them
    }
    let listed = calls();
    // A new workspace method must be added here, with its audit action.
    assert_eq!(listed.len(), workspace::methods().len(), "calls() is stale");
    for (method, params, action) in listed {
        // No Google client credentials: refused before any network call.
        let (_dir, c) = ctx(Some("rt"), false);
        let e = InProcess::shared(Arc::new(c));
        assert_eq!(
            e.call(method, params.clone()).unwrap_err(),
            failed("no Google credentials configured"),
            "{method}"
        );
        // Client credentials but no stored refresh token.
        let (_dir, c) = ctx(None, true);
        let e = InProcess::shared(Arc::new(c));
        assert_eq!(
            e.call(method, params).unwrap_err(),
            failed("no stored refresh token for account"),
            "{method}"
        );
        // The guard audits mutations before the credential lookup, never reads.
        let rows = audit_rows(&e.ctx);
        match action {
            Some(a) => {
                assert_eq!(rows.len(), 1, "{method}: {rows:?}");
                assert!(rows[0].starts_with("mutation:a@example.com:"), "{rows:?}");
                assert!(
                    rows[0].ends_with(&format!("action: {a}")),
                    "{method}: {rows:?}"
                );
            }
            None => assert!(rows.is_empty(), "{method}: {rows:?}"),
        }
    }
}

#[test]
fn guard_classes_match_the_command_layer() {
    // These four can be undone and are audited as reversible; the rest as safe.
    for (method, params, action) in calls() {
        let Some(action) = action else { continue };
        let (_dir, c) = ctx(None, true);
        let e = InProcess::shared(Arc::new(c));
        let _ = e.call(method, params);
        let row = audit_rows(&e.ctx).remove(0);
        let want = if matches!(
            action,
            "delete_task_list"
                | "clear_completed_tasks"
                | "drive_trash"
                | "drive_revoke_permission"
        ) {
            "reversible"
        } else {
            "safe"
        };
        assert!(row.contains(&format!("{want} action: {action}")), "{row}");
    }
}

#[test]
fn blank_inputs_are_refused_before_the_guard() {
    let a = with_account;
    let cases = [
        (
            "workspace.create_event",
            a(json!({ "calendar_id": "c", "ev": ev("  ") })),
            "event needs a title",
        ),
        (
            "workspace.update_event",
            a(json!({ "calendar_id": "c", "event_id": "e", "ev": ev("") })),
            "event needs a title",
        ),
        (
            "workspace.create_task",
            a(json!({ "title": " ", "notes": "" })),
            "task needs a title",
        ),
        (
            "workspace.create_task_in",
            a(json!({ "list_id": "l", "title": "", "notes": "", "due": "" })),
            "task needs a title",
        ),
        (
            "workspace.drive_upload",
            a(json!({ "filename": " ", "mime_type": "", "data_b64": "", "parent_id": null })),
            "file needs a name",
        ),
        (
            "workspace.drive_create_folder",
            a(json!({ "name": "", "parent_id": null })),
            "folder needs a name",
        ),
        (
            "workspace.drive_rename",
            a(json!({ "file_id": "f", "new_name": " " })),
            "name cannot be empty",
        ),
        (
            "workspace.drive_share",
            a(json!({ "file_id": "f", "email": " ", "role": "reader" })),
            "an email address is required to share",
        ),
    ];
    let (_dir, c) = ctx(Some("rt"), true);
    let e = InProcess::shared(Arc::new(c));
    for (method, params, msg) in cases {
        assert_eq!(e.call(method, params).unwrap_err(), failed(msg), "{method}");
    }
    assert!(audit_rows(&e.ctx).is_empty());
}
