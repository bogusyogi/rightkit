//! The tools an agent run on the owner's computer may be offered: names, effect flags, argument schemas, the
//! owner switch that opens each one and the refusal codes that prove nothing happened.

use serde_json::{Value, json};

use crate::settings::Settings;
use crate::unlock::tool_switch;

pub const NEEDS_METHOD: &str = "needs.request";

/// One tool an agent run may be offered. The sentence that describes it to the model is the host's.
pub struct Row {
    pub name: &'static str,
    pub effect: bool,
    pub schema: fn() -> Value,
}

impl Row {
    pub fn method(&self) -> String {
        method_of(self.name)
    }
}

/// The engine method behind a tool name (`files_read` is `files.read`).
pub fn method_of(name: &str) -> String {
    name.replacen('_', ".", 1)
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

/// An object that takes no other property. `required` is left out when nothing is.
fn closed_object(properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema["additionalProperties"] = json!(false);
    schema
}

fn text() -> Value {
    json!({"type": "string"})
}

fn number() -> Value {
    json!({"type": "integer", "minimum": 0})
}

fn mail_schema() -> Value {
    closed_object(
        json!({
            "to": {"type": "string", "maxLength": 2000},
            "cc": {"type": "string", "maxLength": 2000},
            "bcc": {"type": "string", "maxLength": 2000},
            "subject": {"type": "string", "minLength": 1, "maxLength": 300},
            "body": {"type": "string", "minLength": 1, "maxLength": 20000},
            "replyToId": {"type": "string", "maxLength": 64},
        }),
        &["to", "subject", "body"],
    )
}

pub const CATALOG: &[Row] = &[
    Row {
        name: "files_info",
        effect: false,
        schema: || object(json!({"path": text()}), &["path"]),
    },
    Row {
        name: "files_read",
        effect: false,
        schema: || {
            object(
                json!({"path": text(), "offset": number(), "limit": number()}),
                &["path"],
            )
        },
    },
    Row {
        name: "files_find",
        effect: false,
        schema: || {
            object(
                json!({"query": text(), "root": text(), "ext": {"type": "array", "items": text()}, "limit": number()}),
                &["query"],
            )
        },
    },
    Row {
        name: "files_image",
        effect: false,
        schema: || object(json!({"path": text(), "maxPixel": number()}), &["path"]),
    },
    Row {
        name: "docs_read",
        effect: false,
        schema: || {
            object(
                json!({"path": text(), "pages": text(), "maxChars": number()}),
                &["path"],
            )
        },
    },
    Row {
        name: "chat_read",
        effect: false,
        schema: || object(json!({"chat": text(), "limit": number()}), &["chat"]),
    },
    Row {
        name: "files_patch",
        effect: true,
        schema: || {
            object(
                json!({
                    "path": text(),
                    "create": text(),
                    "edits": {"type": "array", "items": object(json!({"old": text(), "new": text()}), &["old", "new"])},
                    "expectSha256": text(),
                }),
                &["path"],
            )
        },
    },
    Row {
        name: "files_manage",
        effect: true,
        schema: || {
            object(
                json!({"op": {"type": "string", "enum": ["mkdir", "move", "copy", "trash"]}, "path": text(), "to": text()}),
                &["op", "path"],
            )
        },
    },
    Row {
        name: "term_exec",
        effect: true,
        schema: || {
            object(
                json!({"command": text(), "cwd": text(), "waitMs": number(), "maxBytes": number()}),
                &["command"],
            )
        },
    },
    Row {
        name: "term_write",
        effect: true,
        schema: || {
            object(
                json!({"session": text(), "input": text(), "closeInput": {"type": "boolean"}}),
                &["session"],
            )
        },
    },
    Row {
        name: "term_read",
        effect: false,
        schema: || object(json!({"session": text(), "cursor": number()}), &["session"]),
    },
    Row {
        name: "term_stop",
        effect: true,
        schema: || object(json!({"session": text()}), &["session"]),
    },
    Row {
        name: "procs_list",
        effect: false,
        schema: || object(json!({"query": text(), "limit": number()}), &[]),
    },
    Row {
        name: "procs_stop",
        effect: true,
        schema: || {
            object(
                json!({"pid": number(), "startTime": number(), "force": {"type": "boolean"}}),
                &["pid", "startTime"],
            )
        },
    },
    Row {
        name: "screen_observe",
        effect: false,
        schema: || {
            object(
                json!({"window": number(), "screenshot": {"type": "boolean"}, "maxNodes": number(), "maxDepth": number()}),
                &[],
            )
        },
    },
    Row {
        name: "screen_act",
        effect: true,
        schema: || {
            object(
                json!({"snapshot": text(), "element": text(), "action": {"type": "object"}}),
                &["snapshot", "action"],
            )
        },
    },
    Row {
        name: "apps_launch",
        effect: true,
        schema: || {
            closed_object(
                json!({"app": {"type": "string", "minLength": 1, "maxLength": 140}}),
                &["app"],
            )
        },
    },
    Row {
        name: "media_control",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "verb": {"type": "string", "enum": ["play", "pause", "next", "previous", "search_play", "now_playing"]},
                    "app": {"type": "string", "enum": ["spotify", "music"]},
                    "query": {"type": "string", "maxLength": 200},
                }),
                &["verb"],
            )
        },
    },
    Row {
        name: "login_fill",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "field": {"type": "string", "enum": ["username", "password", "totp"]},
                    "manager": {"type": "string", "maxLength": 64},
                    "account": {"type": "string", "maxLength": 64},
                    "session": {"type": "string", "maxLength": 64},
                    "ref": {"type": "string", "maxLength": 24},
                }),
                &[],
            )
        },
    },
    Row {
        name: "payment_fill",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "field": {"type": "string", "enum": ["number", "expMonth", "expYear", "exp", "cvv", "name", "zip"]},
                    "fields": {
                        "type": "array",
                        "items": {"type": "string", "enum": ["number", "expMonth", "expYear", "exp", "cvv", "name", "zip"]},
                        "minItems": 1,
                        "maxItems": 7,
                    },
                    "amountCents": {"type": "integer", "minimum": 1},
                    "currency": {"type": "string", "enum": ["USD"]},
                    "merchant": {"type": "string", "maxLength": 80},
                    "card": {"type": "string", "maxLength": 64},
                    "session": {"type": "string", "maxLength": 64},
                    "ref": {"type": "string", "maxLength": 24},
                }),
                &["field", "fields", "amountCents"],
            )
        },
    },
    Row {
        name: "google_mail_list",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "label": {"type": "string", "maxLength": 64},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 25},
                    "cursor": {"type": "string", "maxLength": 20},
                }),
                &[],
            )
        },
    },
    Row {
        name: "google_mail_read",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "id": {"type": "string", "minLength": 1, "maxLength": 64},
                    "maxChars": {"type": "integer", "minimum": 200, "maximum": 12000},
                }),
                &["id"],
            )
        },
    },
    Row {
        name: "google_calendar_list",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "what": {"type": "string", "enum": ["events", "calendars"]},
                    "calendarId": {"type": "string", "maxLength": 200},
                    "timeMin": {"type": "string", "maxLength": 40},
                    "timeMax": {"type": "string", "maxLength": 40},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200},
                }),
                &[],
            )
        },
    },
    Row {
        name: "google_mail_draft",
        effect: true,
        schema: mail_schema,
    },
    Row {
        name: "google_mail_label",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "ids": {"type": "array", "items": {"type": "string", "maxLength": 64}, "minItems": 1, "maxItems": 50},
                    "add": {"type": "array", "items": {"type": "string", "maxLength": 64}, "maxItems": 50},
                    "remove": {"type": "array", "items": {"type": "string", "maxLength": 64}, "maxItems": 50},
                }),
                &["ids"],
            )
        },
    },
    Row {
        name: "google_mail_archive",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "ids": {"type": "array", "items": {"type": "string", "maxLength": 64}, "minItems": 1, "maxItems": 50},
                }),
                &["ids"],
            )
        },
    },
    Row {
        name: "google_mail_send",
        effect: true,
        schema: mail_schema,
    },
    Row {
        name: "browser_start",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "sites": {"type": "array", "items": {"type": "string", "maxLength": 253}, "minItems": 1, "maxItems": 8},
                    "reason": {"type": "string", "maxLength": 500},
                    "request": {"type": "string", "maxLength": 64},
                }),
                &[],
            )
        },
    },
    Row {
        name: "browser_go",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "session": {"type": "string", "minLength": 1, "maxLength": 64},
                    "url": {"type": "string", "minLength": 1, "maxLength": 2048},
                }),
                &["session", "url"],
            )
        },
    },
    Row {
        name: "browser_look",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "session": {"type": "string", "minLength": 1, "maxLength": 64},
                    "text": {"type": "boolean"},
                    "screenshot": {"type": "boolean"},
                }),
                &["session"],
            )
        },
    },
    Row {
        name: "browser_do",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "session": {"type": "string", "minLength": 1, "maxLength": 64},
                    "action": closed_object(
                        json!({
                            "type": {"type": "string", "enum": ["click", "hover", "fill", "select", "press", "scroll"]},
                            "ref": {"type": "string", "maxLength": 24},
                            "text": {"type": "string", "maxLength": 1000},
                            "clear": {"type": "boolean"},
                            "value": {"type": "string", "maxLength": 1000},
                            "key": {"type": "string", "maxLength": 40},
                            "dy": {"type": "number"},
                        }),
                        &["type"],
                    ),
                }),
                &["session", "action"],
            )
        },
    },
    Row {
        name: "browser_handoff",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "session": {"type": "string", "minLength": 1, "maxLength": 64},
                    "url": {"type": "string", "maxLength": 2048},
                    "op": {"type": "string", "enum": ["start", "wait"]},
                }),
                &["session"],
            )
        },
    },
    Row {
        name: "browser_stop",
        effect: true,
        schema: || {
            closed_object(
                json!({"session": {"type": "string", "minLength": 1, "maxLength": 64}}),
                &["session"],
            )
        },
    },
    Row {
        name: "browser_read",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "url": {"type": "string", "minLength": 1, "maxLength": 2048},
                    "maxChars": {"type": "integer", "minimum": 500, "maximum": 12000},
                }),
                &["url"],
            )
        },
    },
    Row {
        name: "google_calendar_add",
        effect: true,
        schema: || {
            closed_object(
                json!({
                    "summary": {"type": "string", "minLength": 1, "maxLength": 120},
                    "start": {"type": "string", "minLength": 10, "maxLength": 40},
                    "end": {"type": "string", "minLength": 10, "maxLength": 40},
                    "allDay": {"type": "boolean"},
                    "location": {"type": "string", "maxLength": 120},
                    "timeZone": {"type": "string", "maxLength": 64},
                }),
                &["summary", "start", "end"],
            )
        },
    },
    Row {
        name: "inbox_list",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "state": {"type": "string", "enum": ["active", "all", "open", "snoozed", "dismissed", "handled", "expired"]},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200},
                }),
                &[],
            )
        },
    },
    Row {
        name: "inbox_get",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "id": {"type": "string", "minLength": 1, "maxLength": 128},
                }),
                &["id"],
            )
        },
    },
    Row {
        name: "needs_request",
        effect: false,
        schema: || {
            closed_object(
                json!({
                    "kind": {"type": "string", "enum": ["question", "structured-input", "artifact-input", "manual-action"]},
                    "purpose": {"type": "string", "minLength": 1, "maxLength": 400},
                    "fields": {
                        "type": "array",
                        "maxItems": 8,
                        "items": closed_object(
                            json!({
                                "name": {"type": "string", "minLength": 1, "maxLength": 64},
                                "label": {"type": "string", "minLength": 1, "maxLength": 200},
                                "type": {"type": "string", "enum": ["text", "number", "boolean", "date", "date-time", "choice", "file"]},
                                "required": {"type": "boolean"},
                                "choices": {"type": "array", "items": {"type": "string"}},
                            }),
                            &["name"],
                        ),
                    },
                    "stepId": {"type": "string", "minLength": 1, "maxLength": 64},
                }),
                &["kind", "purpose"],
            )
        },
    },
];

/// Whether the owner's switches open `method`. `inbox_built` is whether this build has an Inbox; `requests_on` is the
/// host's switch for agent requests, read only for [`NEEDS_METHOD`].
pub fn tool_on(
    settings: &Settings,
    method: &str,
    inbox_built: bool,
    requests_on: impl Fn() -> bool,
) -> bool {
    let folders = settings.enabled && !settings.roots.is_empty();
    match method {
        "files.info" | "files.read" | "files.find" | "files.image" => folders,
        "docs.read" => folders && settings.require_docs().is_ok(),
        "chat.read" => settings.enabled && !settings.chat_read.is_empty(),
        "google.mail_list" | "google.mail_read" | "google.calendar_list" => {
            settings.require_assistant_google().is_ok()
        }
        "google.mail_draft"
        | "google.mail_label"
        | "google.mail_archive"
        | "google.mail_send"
        | "google.calendar_add" => settings.require_assistant_google_write().is_ok(),
        "inbox.list" | "inbox.get" => inbox_built && settings.require_assistant_google().is_ok(),
        "files.patch" | "files.manage" => folders && tool_switch(settings, method).is_ok(),
        "term.exec" | "term.write" | "term.read" | "term.stop" | "procs.stop" | "screen.act"
        | "apps.launch" | "media.control" | "login.fill" | "payment.fill" => {
            tool_switch(settings, method).is_ok()
        }
        "procs.list" => settings.require_terminals().is_ok(),
        "screen.observe" => settings.require_screen_observe().is_ok(),
        NEEDS_METHOD => inbox_built && requests_on(),
        "browser.start" | "browser.go" | "browser.look" | "browser.do" | "browser.handoff"
        | "browser.stop" | "browser.read" => settings.require_agent_browser().is_ok(),
        _ => false,
    }
}

/// Refusal codes that prove a call changed nothing.
pub const NO_EFFECT_CODES: &[&str] = &[
    "approval_required",
    "approval_pending",
    "approval_invalid",
    "approval_denied",
    "approval_expired",
    "approval_unreadable",
    "approval_busy",
    "approval_unavailable",
    "invalid_request",
    "remote_off",
    "files_write_off",
    "terminals_off",
    "screen_act_off",
    "screen_observe_off",
    "launch_off",
    "media_off",
    "app_not_allowed",
    "request_not_allowed",
    "app_blocked",
    "window_not_approved",
    "snapshot_expired",
    "stale_ref",
    "ambiguous_target",
    "sensitive_input",
    "no_roots",
    "outside_roots",
    "cancelled",
    "tool_off",
];

/// Further codes the effect ledger takes as proof that nothing happened.
pub const DEFINITE_REFUSALS: &[&str] = &[
    "send_limit",
    "send_log_unavailable",
    "message_too_long_to_approve",
    "label_not_allowed",
];
