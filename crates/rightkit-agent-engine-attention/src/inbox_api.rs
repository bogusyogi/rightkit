//! The owner's reads and dismiss/snooze of the Inbox from a client's JSON params.
use serde_json::{json, Value};

use crate::act_plan::{id_param, opt_i64, ActRefusal};
use crate::inbox::{
    dismiss as dismiss_item, find_item, is_list_state, list_view, snooze as snooze_item, state_at,
    state_word, InboxItem, InboxStore, Transition,
};

pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
pub const MAX_SNOOZE_SECS: i64 = 366 * 24 * 3600;

#[derive(Debug)]
pub enum ApiError {
    Refused(ActRefusal),
    Storage(String),
}

impl From<ActRefusal> for ApiError {
    fn from(refusal: ActRefusal) -> ApiError {
        ApiError::Refused(refusal)
    }
}

fn bad_input(message: &str) -> ApiError {
    ApiError::Refused(ActRefusal {
        code: String::new(),
        message: message.to_string(),
        bad_input: true,
    })
}

fn refused(code: &str, message: &str) -> ApiError {
    ApiError::Refused(ActRefusal {
        code: code.to_string(),
        message: message.to_string(),
        bad_input: false,
    })
}

fn not_found() -> ApiError {
    refused("not_found", "no inbox item has that id")
}

pub fn load<S: InboxStore>(store: &S, id: &str) -> Result<InboxItem, ApiError> {
    find_item(store, id)
        .map_err(ApiError::Storage)?
        .ok_or_else(not_found)
}

/// `summary` shapes each listed item.
pub fn list<S: InboxStore>(
    store: &S,
    params: &Value,
    now: i64,
    summary: impl Fn(&InboxItem, i64) -> Value,
) -> Result<Value, ApiError> {
    let which = params
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("active");
    if !is_list_state(which) {
        return Err(bad_input("param `state` is not a known state"));
    }
    let limit = opt_i64(params, "limit")?
        .map_or(DEFAULT_LIMIT, |n| usize::try_from(n).unwrap_or(0))
        .clamp(1, MAX_LIMIT);
    let items = store
        .update(|items| items.clone())
        .map_err(ApiError::Storage)?;
    let (items, truncated) = list_view(items, which, limit, now);
    Ok(json!({
        "items": items.iter().map(|i| summary(i, now)).collect::<Vec<_>>(),
        "count": items.len(),
        "truncated": truncated,
    }))
}

pub fn get<S: InboxStore>(store: &S, params: &Value, now: i64) -> Result<Value, ApiError> {
    let id = id_param(params, "id")?;
    let item = load(store, &id)?;
    let state = state_word(state_at(&item, now));
    let item = serde_json::to_value(&item).map_err(|e| bad_input(&e.to_string()))?;
    Ok(json!({ "item": item, "state": state }))
}

/// What a change did: the reply, and the id when something changed.
#[derive(Debug)]
pub struct Changed {
    pub reply: Value,
    pub id: Option<String>,
}

pub fn dismiss<S: InboxStore>(store: &S, params: &Value, now: i64) -> Result<Changed, ApiError> {
    let id = id_param(params, "id")?;
    let transition = store
        .update(|items| dismiss_item(items, &id, now))
        .map_err(ApiError::Storage)?;
    match transition {
        Transition::NotFound => Err(not_found()),
        Transition::Applied => Ok(Changed {
            reply: json!({ "id": id, "state": "dismissed", "changed": true }),
            id: Some(id),
        }),
        Transition::NoChange => {
            let state = state_word(state_at(&load(store, &id)?, now));
            Ok(Changed {
                reply: json!({ "id": id, "state": state, "changed": false }),
                id: None,
            })
        }
    }
}

/// The reply, and the id and end time of the snooze.
pub fn snooze<S: InboxStore>(
    store: &S,
    params: &Value,
    now: i64,
) -> Result<(Value, String, i64), ApiError> {
    let id = id_param(params, "id")?;
    let until = match (opt_i64(params, "until")?, opt_i64(params, "forSeconds")?) {
        (Some(until), None) => until,
        (None, Some(secs)) => now.saturating_add(secs),
        _ => return Err(bad_input("give exactly one of `until` and `forSeconds`")),
    };
    if until <= now || until > now.saturating_add(MAX_SNOOZE_SECS) {
        return Err(bad_input("the snooze must end after now and within a year"));
    }
    let transition = store
        .update(|items| snooze_item(items, &id, until, now))
        .map_err(ApiError::Storage)?;
    match transition {
        Transition::NotFound => Err(not_found()),
        Transition::NoChange => Err(refused(
            "not_snoozable",
            "that item is already dismissed, handled or expired",
        )),
        Transition::Applied => Ok((
            json!({ "id": id, "state": "snoozed", "snoozeUntil": until }),
            id,
            until,
        )),
    }
}
