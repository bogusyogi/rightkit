//! Command execution, generic over the key source and the link so it is
//! testable without the OS store or a running app. Input limits are checked here
//! before anything is read or sent.

use crate::cli::Command;
use crate::envelope::{map_gate_value, map_service_error, EngineError};
use crate::keystore::KeySource;
use crate::link::Link;
use serde_json::{json, Value};
use std::io::Read;

/// Largest draft input accepted (the app caps the body at 200,000 characters).
pub const DRAFT_JSON_MAX: usize = 1024 * 1024;
const QUERY_MAX: usize = 500;
const ID_MAX: usize = 200;
/// Most threads one `label`, `archive` or `move` may name (the app enforces it too).
const MAX_THREADS: usize = 50;

fn check_len(name: &str, v: &str, max: usize) -> Result<(), EngineError> {
    if v.trim().is_empty() || v.chars().count() > max {
        return Err(EngineError::bad_usage(format!(
            "{name} must be 1 to {max} characters"
        )));
    }
    Ok(())
}

/// Largest `send`, `delete`, `attachment` or `approval` input accepted (short ids).
pub const SMALL_JSON_MAX: usize = 4 * 1024;

/// Largest `forward` input accepted: the app's own request cap, which covers
/// 50 recipients and a note of 10,000 characters.
pub const FORWARD_JSON_MAX: usize = 64 * 1024;

/// Largest `label`, `archive` or `move` input accepted (up to 50
/// thread ids of at most 200 characters, a few label ids).
pub const MUTATE_JSON_MAX: usize = 32 * 1024;

/// A command that takes a JSON object without `--json` takes it from `input`
/// (stdin). Every other command passes through unchanged and reads nothing.
pub fn fill_stdin(cmd: Command, input: &mut dyn Read) -> Result<Command, EngineError> {
    type Make = fn(Option<String>) -> Command;
    let (name, max, make): (&str, usize, Make) = match cmd {
        Command::Draft { json: None } => ("draft", DRAFT_JSON_MAX, |json| Command::Draft { json }),
        Command::Send { json: None } => ("send", SMALL_JSON_MAX, |json| Command::Send { json }),
        Command::Forward { json: None } => ("forward", FORWARD_JSON_MAX, |json| Command::Forward {
            json,
        }),
        Command::Delete { json: None } => {
            ("delete", SMALL_JSON_MAX, |json| Command::Delete { json })
        }
        Command::Approval { json: None } => ("approval", SMALL_JSON_MAX, |json| {
            Command::Approval { json }
        }),
        Command::Label { json: None } => ("label", MUTATE_JSON_MAX, |json| Command::Label { json }),
        Command::Archive { json: None } => {
            ("archive", MUTATE_JSON_MAX, |json| Command::Archive { json })
        }
        Command::Move { json: None } => ("move", MUTATE_JSON_MAX, |json| Command::Move { json }),
        Command::Attachment { json: None } => ("attachment", SMALL_JSON_MAX, |json| {
            Command::Attachment { json }
        }),
        other => return Ok(other),
    };
    let mut text = String::new();
    let mut limited = input.take(max as u64 + 1);
    limited
        .read_to_string(&mut text)
        .map_err(|_| EngineError::bad_usage(format!("{name} input must be UTF-8 JSON")))?;
    if text.trim().is_empty() {
        return Err(EngineError::bad_usage(format!(
            "{name} needs a JSON object: pass --json or pipe it on stdin"
        )));
    }
    Ok(make(Some(text)))
}

fn object_params(name: &str, json_text: &Option<String>, max: usize) -> Result<Value, EngineError> {
    let text = json_text.as_deref().unwrap_or_default();
    if text.len() > max {
        return Err(EngineError::bad_usage(format!("{name} input is too large")));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(EngineError::bad_usage(format!(
            "{name} input must be one JSON object"
        ))),
    }
}

/// A required string field of a small JSON object.
fn require_id(p: &Value, field: &str) -> Result<(), EngineError> {
    match p.get(field).and_then(Value::as_str) {
        Some(v) => check_len(field, v, ID_MAX),
        None => Err(EngineError::bad_usage(format!(
            "`{field}` is required (a string)"
        ))),
    }
}

/// The gate method and params for a command, plus whether `account` is still
/// unresolved (a search that omitted it).
fn plan(cmd: &Command) -> Result<(&'static str, Value, bool), EngineError> {
    Ok(match cmd {
        Command::Doctor => return Err(EngineError::internal()),
        Command::Accounts => ("accounts", json!({}), false),
        Command::Search {
            query,
            account,
            cursor,
        } => {
            check_len("query", query, QUERY_MAX)?;
            let mut p = json!({"query": query});
            if let Some(a) = account {
                check_len("--account", a, ID_MAX)?;
                p["account"] = json!(a);
            }
            if let Some(c) = cursor {
                check_len("--cursor", c, ID_MAX * 2)?;
                p["cursor"] = json!(c);
            }
            ("search", p, account.is_none())
        }
        Command::Thread { thread_id, account } => {
            check_len("thread id", thread_id, ID_MAX)?;
            check_len("--account", account, ID_MAX)?;
            (
                "thread",
                json!({"account": account, "thread_id": thread_id}),
                false,
            )
        }
        Command::Labels { account } => {
            check_len("--account", account, ID_MAX)?;
            ("labels", json!({"account": account}), false)
        }
        Command::Draft { json } => {
            let p = object_params("draft", json, DRAFT_JSON_MAX)?;
            let needs = p.get("account").is_none();
            ("draft", p, needs)
        }
        Command::Send { json } => {
            let p = object_params("send", json, SMALL_JSON_MAX)?;
            require_id(&p, "draft_id")?;
            let needs = p.get("account").is_none();
            ("send", p, needs)
        }
        Command::Forward { json } => {
            let p = object_params("forward", json, FORWARD_JSON_MAX)?;
            require_id(&p, "message_id")?;
            match p.get("to").and_then(Value::as_array) {
                Some(to) if !to.is_empty() && to.iter().all(Value::is_string) => {}
                _ => {
                    return Err(EngineError::bad_usage(
                        "`to` is required (an array of email addresses)",
                    ))
                }
            }
            let needs = p.get("account").is_none();
            ("forward", p, needs)
        }
        Command::Delete { json } => {
            let p = object_params("delete", json, SMALL_JSON_MAX)?;
            require_id(&p, "thread_id")?;
            // One thread per request, Trash only: nothing else is accepted.
            let extra = p
                .as_object()
                .is_some_and(|o| o.keys().any(|k| k != "account" && k != "thread_id"));
            if extra {
                return Err(EngineError::bad_usage(
                    "delete takes only `account` and `thread_id` (one thread; it moves to Trash)",
                ));
            }
            let needs = p.get("account").is_none();
            ("delete", p, needs)
        }
        Command::Label { json } => mutate_plan("label", json)?,
        Command::Archive { json } => mutate_plan("archive", json)?,
        Command::Move { json } => mutate_plan("move", json)?,
        Command::Attachment { json } => {
            let p = object_params("attachment", json, SMALL_JSON_MAX)?;
            require_id(&p, "message_id")?;
            let needs = p.get("account").is_none();
            ("attachment", p, needs)
        }
        Command::Approval { json } => {
            let p = object_params("approval", json, SMALL_JSON_MAX)?;
            require_id(&p, "approval_id")?;
            ("approval", p, false)
        }
    })
}

/// `label`, `archive` and `move`: one object with a `thread_ids` array.
fn mutate_plan(
    name: &'static str,
    json: &Option<String>,
) -> Result<(&'static str, Value, bool), EngineError> {
    let p = object_params(name, json, MUTATE_JSON_MAX)?;
    match p.get("thread_ids").and_then(Value::as_array) {
        Some(ids) if !ids.is_empty() && ids.len() <= MAX_THREADS => {
            for id in ids {
                match id.as_str() {
                    Some(id) => check_len("each of `thread_ids`", id, ID_MAX)?,
                    None => {
                        return Err(EngineError::bad_usage(
                            "`thread_ids` must hold only strings",
                        ))
                    }
                }
            }
        }
        _ => {
            return Err(EngineError::bad_usage(format!(
                "`thread_ids` is required (an array of 1 to {MAX_THREADS} thread ids)"
            )))
        }
    }
    let needs = p.get("account").is_none();
    Ok((name, p, needs))
}

fn send(
    link: &dyn Link,
    key: &str,
    method: &str,
    params: Value,
    product: &str,
) -> Result<Value, EngineError> {
    let raw = link
        .call(method, key, params)
        .map_err(|e| map_service_error(&e, product))?;
    map_gate_value(raw, product)
}

/// The single permitted account, or a clear refusal.
fn only_account(link: &dyn Link, key: &str, product: &str) -> Result<String, EngineError> {
    let v = send(link, key, "accounts", json!({}), product)?;
    let list = v["accounts"].as_array().cloned().unwrap_or_default();
    match list.as_slice() {
        [one] => one["id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(EngineError::internal),
        _ => Err(EngineError::new(
            "bad_request",
            "--account is required unless exactly one account is permitted.",
        )),
    }
}

pub fn execute(
    cmd: &Command,
    dry_run: bool,
    keys: &dyn KeySource,
    link: &dyn Link,
    product: &str,
) -> Result<Value, EngineError> {
    let (method, mut params, needs_account) = plan(cmd)?;
    if dry_run {
        return Ok(json!({"dry_run": true, "would_call": {"method": method, "params": params}}));
    }
    let key = match keys.pairing_key() {
        Ok(Some(k)) => k,
        Ok(None) => return Err(EngineError::not_paired(product)),
        Err(_) => {
            return Err(EngineError::new(
                "internal",
                "The credential store is unavailable.",
            ))
        }
    };
    if needs_account {
        params["account"] = json!(only_account(link, &key, product)?);
    }
    send(link, &key, method, params, product)
}
