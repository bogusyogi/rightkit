//! Control requests that change or manage a running session: effort and thinking, settings and
//! reloads, file rewind, background tasks, the message queue and the session name. Read-only
//! queries stay in [`super::ControlQuery`].
//!
//! Unverified: the request and answer field names follow the Agent SDK's type file, not a
//! recorded session.
//!
//! Not offered: `update_settings`, a free-form `apply_flag_settings` and `mcp_set_servers`.
//! Each would let a running session load permissions or servers past the launch argv.

use serde_json::{json, Value};

use super::{control_request_frame, str_field, string_array, EFFORT_LEVELS};
use crate::event::ParseError;

/// Values `--thinking-display` and `thinking_display` accept.
pub const THINKING_DISPLAYS: &[&str] = &["summarized", "omitted"];

/// A typed control request that acts on the running session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionControl {
    /// `apply_flag_settings` with only `effortLevel`. `None` clears the override.
    SetEffort {
        level: Option<String>,
    },
    /// `set_max_thinking_tokens`. `None` tokens sends `null`.
    SetThinking {
        max_tokens: Option<u32>,
        display: Option<String>,
    },
    GetSettings,
    ReloadPlugins,
    ReloadSkills,
    /// `rewind_files`: restore files to their state at a user message. The session must be
    /// launched with file checkpointing. `dry_run` reports the changes without making them.
    RewindFiles {
        user_message_id: String,
        dry_run: bool,
    },
    StopTask {
        task_id: String,
    },
    /// `background_tasks`: move running foreground work to the background.
    BackgroundTasks {
        tool_use_id: Option<String>,
    },
    /// `cancel_async_message`: drop one queued user message.
    CancelQueuedMessage {
        message_uuid: String,
    },
    RenameSession {
        title: String,
    },
}

/// What `rewind_files` did, or would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewindOutcome {
    pub can_rewind: bool,
    pub error: Option<String>,
    pub files_changed: Vec<String>,
    pub insertions: Option<u64>,
    pub deletions: Option<u64>,
}

/// The parsed answer to a [`SessionControl`].
#[derive(Debug, Clone, PartialEq)]
pub enum SessionReply {
    Done,
    /// As sent.
    Settings(Value),
    /// As sent.
    Plugins(Value),
    /// As sent.
    Skills(Value),
    Rewind(RewindOutcome),
    /// Whether the queued message was removed.
    Cancelled(bool),
}

/// The control request frame of `control`, without a line break.
pub fn session_control_frame(request_id: &str, control: &SessionControl) -> Result<String, String> {
    let named = |field: &str, value: &str| {
        if value.trim().is_empty() || value.len() > 256 {
            Err(format!("{field} must be 1 to 256 bytes"))
        } else {
            Ok(())
        }
    };
    let request = match control {
        SessionControl::SetEffort { level } => {
            if level
                .as_deref()
                .is_some_and(|level| !EFFORT_LEVELS.contains(&level))
            {
                return Err(format!(
                    "effort must be one of {}",
                    EFFORT_LEVELS.join(", ")
                ));
            }
            json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": level}})
        }
        SessionControl::SetThinking {
            max_tokens,
            display,
        } => {
            if *max_tokens == Some(0) {
                return Err("max_thinking_tokens must not be zero".into());
            }
            let mut request = json!({
                "subtype": "set_max_thinking_tokens",
                "max_thinking_tokens": max_tokens
            });
            if let Some(display) = display {
                if !THINKING_DISPLAYS.contains(&display.as_str()) {
                    return Err(format!(
                        "thinking display must be one of {}",
                        THINKING_DISPLAYS.join(", ")
                    ));
                }
                request["thinking_display"] = json!(display);
            }
            request
        }
        SessionControl::GetSettings => json!({"subtype": "get_settings"}),
        SessionControl::ReloadPlugins => json!({"subtype": "reload_plugins"}),
        SessionControl::ReloadSkills => json!({"subtype": "reload_skills"}),
        SessionControl::RewindFiles {
            user_message_id,
            dry_run,
        } => {
            named("user_message_id", user_message_id)?;
            json!({
                "subtype": "rewind_files",
                "user_message_id": user_message_id,
                "dry_run": dry_run
            })
        }
        SessionControl::StopTask { task_id } => {
            named("task_id", task_id)?;
            json!({"subtype": "stop_task", "task_id": task_id})
        }
        SessionControl::BackgroundTasks { tool_use_id } => {
            let mut request = json!({"subtype": "background_tasks"});
            if let Some(tool_use_id) = tool_use_id {
                named("tool_use_id", tool_use_id)?;
                request["tool_use_id"] = json!(tool_use_id);
            }
            request
        }
        SessionControl::CancelQueuedMessage { message_uuid } => {
            named("message_uuid", message_uuid)?;
            json!({"subtype": "cancel_async_message", "message_uuid": message_uuid})
        }
        SessionControl::RenameSession { title } => {
            let title = crate::claude_sessions::session_title(title)
                .ok_or_else(|| "title must be 1 to 256 bytes on one line".to_string())?;
            json!({"subtype": "rename_session", "title": title})
        }
    };
    Ok(control_request_frame(request_id, request))
}

/// Parse the success payload that answers `control`. A missing required field is an error.
pub fn parse_session_reply(
    control: &SessionControl,
    payload: &Value,
) -> Result<SessionReply, ParseError> {
    let flag = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_bool)
            .ok_or_else(|| ParseError(format!("control answer: missing {key}")))
    };
    Ok(match control {
        SessionControl::SetEffort { .. }
        | SessionControl::SetThinking { .. }
        | SessionControl::StopTask { .. }
        | SessionControl::BackgroundTasks { .. }
        | SessionControl::RenameSession { .. } => SessionReply::Done,
        SessionControl::GetSettings => SessionReply::Settings(payload.clone()),
        SessionControl::ReloadPlugins => SessionReply::Plugins(payload.clone()),
        SessionControl::ReloadSkills => SessionReply::Skills(payload.clone()),
        SessionControl::RewindFiles { .. } => SessionReply::Rewind(RewindOutcome {
            can_rewind: flag("canRewind")?,
            error: str_field(payload, "error"),
            files_changed: string_array(payload, "filesChanged"),
            insertions: payload.get("insertions").and_then(Value::as_u64),
            deletions: payload.get("deletions").and_then(Value::as_u64),
        }),
        SessionControl::CancelQueuedMessage { .. } => SessionReply::Cancelled(flag("cancelled")?),
    })
}

/// [`super::interrupt_frame`] that also drops the queued user messages (`cancel_queued`).
pub fn interrupt_cancel_queued_frame(request_id: &str) -> String {
    control_request_frame(
        request_id,
        json!({"subtype": "interrupt", "cancel_queued": true}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_title_with_a_line_break_is_refused() {
        let control = SessionControl::RenameSession {
            title: "a\nb".into(),
        };
        assert!(session_control_frame("id", &control).is_err());
    }
}
