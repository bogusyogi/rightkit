//! Group 6, workspace: Calendar, Tasks, Meet and Drive. Each moved from
//! `commands/workspace*` with the same guard class, audit action, validation
//! and error strings. Google traffic runs through `settings::block_on` on the
//! blocking pool; the refresh token comes from `ctx.remote()`.
//!
//! `drive_download` still writes through the shell's Downloads helpers
//! (`crate::downloads::downloads_dir` and friends); those are UI-free but
//! belong to the shell side of the later core split.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::settings::{block_on, guard_and_creds, workspace_creds};
use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::safety::MutationClass::{ReversibleMutation, SafeMutation};

/// A params struct that always starts with `account_id`.
macro_rules! req {
    ($name:ident { $($f:ident: $t:ty),* $(,)? }) => {
        #[derive(Deserialize)]
        struct $name {
            account_id: String,
            $($f: $t),*
        }
    };
}

mod drive;
use drive::{
    drive_attach_file, drive_create_folder, drive_download, drive_list_permissions, drive_move,
    drive_rename, drive_revoke_permission, drive_share, drive_storage_quota, drive_trash,
    drive_upload, list_drive_files,
};

macro_rules! methods_table {
    ($($konst:ident = $name:literal => $f:ident),* $(,)?) => {
        $(pub(crate) const $konst: &str = concat!("workspace.", $name);)*
        /// This group's methods; `method_table()` folds them in like the others.
        pub(super) fn methods() -> Vec<(&'static str, Handler)> {
            vec![$(($konst, $f as Handler)),*]
        }
    };
}

methods_table! {
    LIST_CALENDARS = "list_calendars" => list_calendars,
    LIST_EVENTS = "list_events" => list_events,
    LIST_TASKS = "list_tasks" => list_tasks,
    CREATE_MEET = "create_meet" => create_meet,
    CREATE_EVENT = "create_event" => create_event,
    UPDATE_EVENT = "update_event" => update_event,
    DELETE_EVENT = "delete_event" => delete_event,
    TRUNCATE_EVENT_SERIES = "truncate_event_series" => truncate_event_series,
    RSVP_EVENT = "rsvp_event" => rsvp_event,
    MESSAGE_INVITE = "message_invite" => message_invite,
    ANSWER_INVITE = "answer_invite" => answer_invite,
    CREATE_TASK = "create_task" => create_task,
    LIST_TASK_LISTS = "list_task_lists" => list_task_lists,
    CREATE_TASK_LIST = "create_task_list" => create_task_list,
    RENAME_TASK_LIST = "rename_task_list" => rename_task_list,
    DELETE_TASK_LIST = "delete_task_list" => delete_task_list,
    CLEAR_COMPLETED_TASKS = "clear_completed_tasks" => clear_completed_tasks,
    FREE_BUSY = "free_busy" => free_busy,
    CREATE_TASK_IN = "create_task_in" => create_task_in,
    SET_TASK_STATUS = "set_task_status" => set_task_status,
    DELETE_TASK = "delete_task" => delete_task,
    LIST_DRIVE_FILES = "list_drive_files" => list_drive_files,
    DRIVE_STORAGE_QUOTA = "drive_storage_quota" => drive_storage_quota,
    DRIVE_DOWNLOAD = "drive_download" => drive_download,
    DRIVE_ATTACH_FILE = "drive_attach_file" => drive_attach_file,
    DRIVE_UPLOAD = "drive_upload" => drive_upload,
    DRIVE_CREATE_FOLDER = "drive_create_folder" => drive_create_folder,
    DRIVE_RENAME = "drive_rename" => drive_rename,
    DRIVE_MOVE = "drive_move" => drive_move,
    DRIVE_TRASH = "drive_trash" => drive_trash,
    DRIVE_SHARE = "drive_share" => drive_share,
    DRIVE_LIST_PERMISSIONS = "drive_list_permissions" => drive_list_permissions,
    DRIVE_REVOKE_PERMISSION = "drive_revoke_permission" => drive_revoke_permission,
}

/// Parse params, run `f`, serialize: the shape every handler here shares.
fn run<P: DeserializeOwned, T: Serialize>(
    method: &str,
    ctx: &EngineCtx,
    params: Value,
    f: impl FnOnce(&EngineCtx, P) -> Result<T, String>,
) -> Result<Value, EngineError> {
    let p: P = parse(method, params)?;
    finish(f(ctx, p))
}

/// Refuse a blank required text field with the command layer's message.
fn need(text: &str, msg: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        Err(msg.to_string())
    } else {
        Ok(())
    }
}

#[derive(Deserialize)]
struct Acct {
    account_id: String,
}

req!(CalEventRef {
    calendar_id: String,
    event_id: String
});

req!(Range {
    calendar_id: String,
    time_min: String,
    time_max: String
});

#[derive(Deserialize)]
struct EventWrite {
    account_id: String,
    calendar_id: String,
    ev: crate::calendar::EventInput,
}

#[derive(Deserialize)]
struct EventEdit {
    account_id: String,
    calendar_id: String,
    event_id: String,
    ev: crate::calendar::EventPatch,
}

// ─── Calendar and Meet ─────────────────────────────────────────────────────

fn list_calendars(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(LIST_CALENDARS, ctx, params, |ctx, p: Acct| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::calendar::list_calendars(&c, &s, &r))
    })
}

fn list_events(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(LIST_EVENTS, ctx, params, |ctx, p: Range| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::calendar::list_events(
            &c,
            &s,
            &r,
            &p.calendar_id,
            &p.time_min,
            &p.time_max,
        ))
    })
}

fn create_meet(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(CREATE_MEET, ctx, params, |ctx, p: Acct| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "create_meet", &p.account_id)?;
        block_on(crate::meet::create_space(&c, &s, &r))
    })
}

fn create_event(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(CREATE_EVENT, ctx, params, |ctx, p: EventWrite| {
        need(&p.ev.summary, "event needs a title")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "create_event", &p.account_id)?;
        block_on(crate::calendar::create_event(
            &c,
            &s,
            &r,
            &p.calendar_id,
            p.ev,
        ))
    })
}

fn update_event(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(UPDATE_EVENT, ctx, params, |ctx, p: EventEdit| {
        if let Some(summary) = &p.ev.summary {
            need(summary, "event needs a title")?;
        }
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "update_event", &p.account_id)?;
        block_on(crate::calendar::update_event(
            &c,
            &s,
            &r,
            &p.calendar_id,
            &p.event_id,
            p.ev,
        ))
    })
}

fn delete_event(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DELETE_EVENT, ctx, params, |ctx, p: CalEventRef| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "delete_event", &p.account_id)?;
        block_on(crate::calendar::delete_event(
            &c,
            &s,
            &r,
            &p.calendar_id,
            &p.event_id,
        ))
    })
}

req!(Truncate {
    calendar_id: String,
    recurring_event_id: String,
    occurrence_start: String
});

fn truncate_event_series(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(TRUNCATE_EVENT_SERIES, ctx, params, |ctx, p: Truncate| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "truncate_event_series", &p.account_id)?;
        block_on(crate::calendar::truncate_series(
            &c,
            &s,
            &r,
            &p.calendar_id,
            &p.recurring_event_id,
            &p.occurrence_start,
        ))
    })
}

req!(Rsvp {
    calendar_id: String,
    event_id: String,
    self_email: String,
    response: String
});

fn rsvp_event(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(RSVP_EVENT, ctx, params, |ctx, p: Rsvp| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "rsvp_event", &p.account_id)?;
        block_on(crate::calendar::rsvp_event(
            &c,
            &s,
            &r,
            &p.calendar_id,
            &p.event_id,
            &p.self_email,
            &p.response,
        ))
    })
}

req!(MessageRef { message_id: String });
req!(InviteAnswer {
    message_id: String,
    response: String
});

fn message_invite(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(MESSAGE_INVITE, ctx, params, |ctx, p: MessageRef| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::calendar::message_invite(&c, &s, &r, &p.message_id))
    })
}

fn answer_invite(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(ANSWER_INVITE, ctx, params, |ctx, p: InviteAnswer| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "answer_invite", &p.account_id)?;
        block_on(crate::calendar::answer_invite(
            &c,
            &s,
            &r,
            &p.message_id,
            &p.response,
        ))
    })
}

req!(FreeBusy { calendar_ids: Vec<String>, time_min: String, time_max: String });

fn free_busy(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(FREE_BUSY, ctx, params, |ctx, p: FreeBusy| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::calendar::free_busy(
            &c,
            &s,
            &r,
            p.calendar_ids,
            &p.time_min,
            &p.time_max,
        ))
    })
}

// ─── Tasks ─────────────────────────────────────────────────────────────────

req!(ListTasks { show_completed: Option<bool> });

fn list_tasks(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(LIST_TASKS, ctx, params, |ctx, p: ListTasks| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::tasks::list_tasks(
            &c,
            &s,
            &r,
            p.show_completed.unwrap_or(false),
        ))
    })
}

req!(NewTask {
    title: String,
    notes: String
});

fn create_task(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(CREATE_TASK, ctx, params, |ctx, p: NewTask| {
        need(&p.title, "task needs a title")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "create_task", &p.account_id)?;
        block_on(crate::tasks::create_task(&c, &s, &r, &p.title, &p.notes))
    })
}

fn list_task_lists(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(LIST_TASK_LISTS, ctx, params, |ctx, p: Acct| {
        let (c, s, r) = workspace_creds(ctx, &p.account_id)?;
        block_on(crate::tasks::list_task_lists(&c, &s, &r))
    })
}

req!(NewList { title: String });

fn create_task_list(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(CREATE_TASK_LIST, ctx, params, |ctx, p: NewList| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "create_task_list", &p.account_id)?;
        block_on(crate::tasks::create_task_list(&c, &s, &r, &p.title))
    })
}

req!(RenameList {
    list_id: String,
    title: String
});

fn rename_task_list(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(RENAME_TASK_LIST, ctx, params, |ctx, p: RenameList| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "rename_task_list", &p.account_id)?;
        block_on(crate::tasks::rename_task_list(
            &c, &s, &r, &p.list_id, &p.title,
        ))
    })
}

req!(ListRef { list_id: String });

fn delete_task_list(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DELETE_TASK_LIST, ctx, params, |ctx, p: ListRef| {
        let (c, s, r) =
            guard_and_creds(ctx, ReversibleMutation, "delete_task_list", &p.account_id)?;
        block_on(crate::tasks::delete_task_list(&c, &s, &r, &p.list_id))
    })
}

fn clear_completed_tasks(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(CLEAR_COMPLETED_TASKS, ctx, params, |ctx, p: ListRef| {
        let (c, s, r) = guard_and_creds(
            ctx,
            ReversibleMutation,
            "clear_completed_tasks",
            &p.account_id,
        )?;
        block_on(crate::tasks::clear_completed(&c, &s, &r, &p.list_id))
    })
}

req!(NewTaskIn {
    list_id: String,
    title: String,
    notes: String,
    due: String
});

fn create_task_in(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(CREATE_TASK_IN, ctx, params, |ctx, p: NewTaskIn| {
        need(&p.title, "task needs a title")?;
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "create_task_in", &p.account_id)?;
        block_on(crate::tasks::create_task_in(
            &c, &s, &r, &p.list_id, &p.title, &p.notes, &p.due,
        ))
    })
}

req!(TaskStatus {
    list_id: String,
    task_id: String,
    completed: bool
});

fn set_task_status(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(SET_TASK_STATUS, ctx, params, |ctx, p: TaskStatus| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "set_task_status", &p.account_id)?;
        block_on(crate::tasks::set_task_status(
            &c,
            &s,
            &r,
            &p.list_id,
            &p.task_id,
            p.completed,
        ))
    })
}

req!(TaskRef {
    list_id: String,
    task_id: String
});

fn delete_task(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    run(DELETE_TASK, ctx, params, |ctx, p: TaskRef| {
        let (c, s, r) = guard_and_creds(ctx, SafeMutation, "delete_task", &p.account_id)?;
        block_on(crate::tasks::delete_task(
            &c, &s, &r, &p.list_id, &p.task_id,
        ))
    })
}
