//! Hooks as host callbacks: registered in `initialize`, received as `hook_callback` control
//! requests and answered by the host.
//!
//! Unverified: the wire names follow the Agent SDK's type file, not a recorded session.

use serde_json::{json, Map, Value};

use super::{control_success_frame, rebuild_permission_update, str_field};

/// One hook registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookMatcher {
    /// Hook event name, for example `PreToolUse` or `Stop`.
    pub event: String,
    /// Tool name pattern. `None` matches everything.
    pub matcher: Option<String>,
    /// The host's own id for this callback; [`HookCallback::callback_id`] echoes it.
    pub callback_id: String,
    /// Seconds the CLI waits for the answer. `None` uses the CLI default.
    pub timeout_secs: Option<u32>,
}

/// A `hook_callback` request.
#[derive(Debug, Clone, PartialEq)]
pub struct HookCallback {
    pub request_id: String,
    pub callback_id: String,
    /// The hook input, with `hook_event_name` among its fields.
    pub input: Value,
    pub tool_use_id: Option<String>,
}

/// The `hooks` value of `initialize` (see [`super::initialize_frame`]).
pub fn hooks_value(matchers: &[HookMatcher]) -> Result<Value, String> {
    let mut events = Map::new();
    for hook in matchers {
        if hook.event.is_empty() || !hook.event.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("hook event must be a hook event name".into());
        }
        if hook.callback_id.trim().is_empty() {
            return Err("hook callback id must not be empty".into());
        }
        let mut entry = json!({"hookCallbackIds": [hook.callback_id]});
        if let Some(matcher) = &hook.matcher {
            entry["matcher"] = json!(matcher);
        }
        if let Some(timeout) = hook.timeout_secs {
            entry["timeout"] = json!(timeout);
        }
        if let Some(list) = events
            .entry(hook.event.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
        {
            list.push(entry);
        }
    }
    Ok(Value::Object(events))
}

/// Parse a `hook_callback` control request. `None` for any other message and for a request
/// without an id, which cannot be answered.
pub fn parse_hook_callback(value: &Value) -> Option<HookCallback> {
    if value.get("type").and_then(Value::as_str) != Some("control_request") {
        return None;
    }
    let request = value.get("request")?;
    if request.get("subtype").and_then(Value::as_str) != Some("hook_callback") {
        return None;
    }
    Some(HookCallback {
        request_id: str_field(value, "request_id").filter(|id| !id.is_empty())?,
        callback_id: str_field(request, "callback_id")?,
        input: request.get("input").cloned().unwrap_or(Value::Null),
        tool_use_id: str_field(request, "tool_use_id"),
    })
}

/// The answer to a [`HookCallback`], without a line break. `output` is the hook's JSON output
/// (`{}` lets the run continue). Permission updates in a `PermissionRequest` decision pass
/// [`rebuild_permission_update`], so a hook cannot turn on a refused permission mode.
pub fn hook_reply_frame(request_id: &str, output: &Value) -> Result<String, String> {
    if !output.is_object() {
        return Err("hook output must be a JSON object".into());
    }
    let mut output = output.clone();
    if let Some(updates) = output.pointer_mut("/hookSpecificOutput/decision/updatedPermissions") {
        let rebuilt = updates
            .as_array()
            .ok_or_else(|| "permission update is refused by the host".to_string())?
            .iter()
            .map(rebuild_permission_update)
            .collect::<Result<Vec<_>, _>>()?;
        *updates = Value::Array(rebuilt);
    }
    Ok(control_success_frame(request_id, output))
}
