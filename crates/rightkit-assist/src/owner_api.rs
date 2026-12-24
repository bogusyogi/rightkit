//! The owner's reads and edits over the loop's records, taking a client's JSON params: signals,
//! facts, the sender lists and the owner's own addresses.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::methods::{
    FACTS, OWNER_ADD, OWNER_LIST, OWNER_REMOVE, SENDERS, SENDER_REMOVE, SENDER_SET, SIGNALS,
};
use crate::poll::{category_of, category_word, state_word};
use crate::signal::{SettledBy, Signal};
use crate::state::{AssistState, AssistStore};

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const MAX_NOTE_CHARS: usize = 200;

/// A refused request. `Storage` carries the store's own message, which the host logs and does not
/// show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    BadInput(String),
    Refused { code: &'static str, message: String },
    Storage(String),
}

pub type ApiResult<T> = Result<T, ApiError>;

pub(crate) fn bad(message: impl Into<String>) -> ApiError {
    ApiError::BadInput(message.into())
}

fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// The owner's reads and edits by method name: signals, facts, the sender lists and the owner's
/// addresses. `None` for any other method. A change is told to `log`.
pub fn call<S: AssistStore>(
    store: &S,
    method: &str,
    params: &Value,
    log: impl FnOnce(&str, Value),
) -> Option<ApiResult<Value>> {
    Some(match method {
        SIGNALS => signals(store, params),
        FACTS => facts(store, params),
        SENDERS => senders(store),
        SENDER_SET => sender_set(store, params).inspect(|reply| {
            log(
                "assist.sender_set",
                json!({ "category": reply["category"] }),
            )
        }),
        SENDER_REMOVE => sender_remove(store, params).inspect(|reply| {
            log(
                "assist.sender_removed",
                json!({ "removed": reply["removed"] }),
            )
        }),
        OWNER_LIST => owner_list(store),
        OWNER_ADD => owner_add(store, params).inspect(|_| log("assist.owner_added", json!({}))),
        OWNER_REMOVE => owner_remove(store, params),
        _ => return None,
    })
}

pub fn id_param(params: &Value, key: &str) -> ApiResult<String> {
    match params.get(key).and_then(Value::as_str) {
        Some(id) if plain_id(id) => Ok(id.to_string()),
        Some(_) => Err(bad(format!("param `{key}` is not a plain id"))),
        None => Err(bad(format!("missing param `{key}`"))),
    }
}

fn limit_param(params: &Value) -> ApiResult<usize> {
    match params.get("limit") {
        None | Some(Value::Null) => Ok(DEFAULT_LIMIT),
        Some(value) => value
            .as_u64()
            .map(|n| usize::try_from(n).unwrap_or(MAX_LIMIT).clamp(1, MAX_LIMIT))
            .ok_or_else(|| bad("param `limit` must be a whole number")),
    }
}

fn snapshot<S: AssistStore>(store: &S) -> ApiResult<AssistState> {
    store.snapshot().map_err(ApiError::Storage)
}

/// How many signals are in each state.
pub fn signals_by_state(state: &AssistState) -> BTreeMap<&'static str, usize> {
    let mut by_state: BTreeMap<&'static str, usize> = BTreeMap::new();
    for signal in state.signals.values() {
        *by_state.entry(state_word(signal.state)).or_insert(0) += 1;
    }
    by_state
}

fn signal_summary(signal: &Signal, fact_count: usize) -> Value {
    json!({
        "id": signal.id,
        "source": signal.source.as_str(),
        "messageId": signal.message_id,
        "seenAt": signal.seen_at,
        "state": state_word(signal.state),
        "category": signal.category.map(category_word),
        "senderKnown": signal.sender_known,
        "settledBy": signal.settled_by.map(|s| match s {
            SettledBy::Code => "code",
            SettledBy::Model => "model",
        }),
        "triageAttempts": signal.triage_attempts,
        "lastError": signal.last_error,
        "factCount": fact_count,
    })
}

pub fn signals<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let which = params.get("state").and_then(Value::as_str).unwrap_or("all");
    if !matches!(
        which,
        "all" | "new" | "sorted" | "triaged" | "no_work" | "triage_failed"
    ) {
        return Err(bad("param `state` is not a known state"));
    }
    let limit = limit_param(params)?;
    let state = snapshot(store)?;
    let mut rows: Vec<&Signal> = state
        .signals
        .values()
        .filter(|s| which == "all" || state_word(s.state) == which)
        .collect();
    rows.sort_by(|a, b| b.seen_at.cmp(&a.seen_at).then(a.id.cmp(&b.id)));
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    let items: Vec<Value> = rows
        .iter()
        .map(|s| signal_summary(s, state.facts_of(&s.id).len()))
        .collect();
    Ok(json!({ "signals": items, "count": items.len(), "truncated": truncated }))
}

pub fn facts<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let signal = match params.get("signal") {
        None | Some(Value::Null) => None,
        Some(_) => Some(id_param(params, "signal")?),
    };
    let limit = limit_param(params)?;
    let state = snapshot(store)?;
    let mut rows: Vec<_> = state
        .facts
        .values()
        .filter(|f| signal.as_deref().is_none_or(|id| f.signal_id == id))
        .collect();
    rows.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    let items: Vec<Value> = rows
        .iter()
        .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
        .collect();
    Ok(json!({
        "facts": items,
        "count": items.len(),
        "truncated": truncated,
        "untrustedText": true,
    }))
}

pub fn senders<S: AssistStore>(store: &S) -> ApiResult<Value> {
    let state = snapshot(store)?;
    serde_json::to_value(&state.sender_lists)
        .map_err(|e| bad(e.to_string()))
        .map(|lists| json!({ "senders": lists }))
}

fn pattern_of(value: Option<&Value>) -> ApiResult<String> {
    let raw = value
        .and_then(Value::as_str)
        .ok_or_else(|| bad("missing param `pattern`"))?;
    let pattern = raw.trim().to_ascii_lowercase();
    let ok_chars = pattern
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '-' | '_' | '+'));
    let (_, domain) = pattern
        .split_once('@')
        .ok_or_else(|| bad("`pattern` is an address or a domain starting with @"))?;
    let one_at = !domain.contains('@');
    let domain_ok = domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.');
    if pattern.len() > 254 || !ok_chars || !one_at || !domain_ok {
        return Err(bad(
            "`pattern` is an address (desk@hotel.example) or a domain (@hotel.example)",
        ));
    }
    Ok(pattern)
}

/// The reply names the stored `pattern` and `category`.
pub fn sender_set<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let pattern = pattern_of(params.get("pattern"))?;
    let category = params
        .get("category")
        .and_then(Value::as_str)
        .and_then(category_of)
        .ok_or_else(|| bad("`category` is travel, customer, bill or bulk"))?;
    let note = match params.get("note") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.trim().to_string(),
        Some(_) => return Err(bad("`note` is text")),
    };
    if note.chars().count() > MAX_NOTE_CHARS || note.chars().any(char::is_control) {
        return Err(bad(format!(
            "`note` is plain text of at most {MAX_NOTE_CHARS} characters"
        )));
    }
    store
        .update(|state| state.sender_lists.upsert(&pattern, category, &note))
        .map_err(ApiError::Storage)?;
    Ok(json!({ "pattern": pattern, "category": category_word(category) }))
}

pub fn sender_remove<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let pattern = pattern_of(params.get("pattern"))?;
    let removed = store
        .update(|state| state.sender_lists.remove(&pattern))
        .map_err(ApiError::Storage)?;
    Ok(json!({ "pattern": pattern, "removed": removed }))
}

fn owner_address(params: &Value) -> ApiResult<String> {
    let pattern = pattern_of(params.get("address"))?;
    if pattern.starts_with('@') {
        return Err(bad("`address` is one address, not a domain"));
    }
    Ok(pattern)
}

pub fn owner_list<S: AssistStore>(store: &S) -> ApiResult<Value> {
    let state = snapshot(store)?;
    Ok(json!({ "addresses": state.sender_lists.owner_addresses }))
}

pub fn owner_add<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let address = owner_address(params)?;
    store
        .update(|state| {
            if !state.sender_lists.owner_addresses.contains(&address) {
                state.sender_lists.owner_addresses.push(address.clone());
            }
        })
        .map_err(ApiError::Storage)?;
    Ok(json!({ "address": address }))
}

pub fn owner_remove<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let address = owner_address(params)?;
    let removed = store
        .update(|state| {
            let before = state.sender_lists.owner_addresses.len();
            state.sender_lists.owner_addresses.retain(|a| *a != address);
            state.sender_lists.owner_addresses.len() != before
        })
        .map_err(ApiError::Storage)?;
    Ok(json!({ "address": address, "removed": removed }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::MemoryAssistStore;

    #[test]
    fn a_sender_is_stored_lowercase_and_removed() {
        let store = MemoryAssistStore::default();
        let set = sender_set(
            &store,
            &json!({ "pattern": " Desk@Hotel.example ", "category": "travel" }),
        );
        assert!(matches!(set, Ok(reply) if reply["pattern"] == "desk@hotel.example"));
        let removed = sender_remove(&store, &json!({ "pattern": "desk@hotel.example" }));
        assert!(matches!(removed, Ok(reply) if reply["removed"] == true));
    }

    #[test]
    fn an_owner_address_is_not_a_domain() {
        let store = MemoryAssistStore::default();
        assert!(owner_add(&store, &json!({ "address": "@hotel.example" })).is_err());
        assert!(owner_add(&store, &json!({ "address": "me@home.example" })).is_ok());
        assert!(matches!(owner_list(&store), Ok(reply)
            if reply["addresses"] == json!(["me@home.example"])));
    }

    #[test]
    fn a_call_answers_the_owners_methods_and_tells_a_change() {
        let store = MemoryAssistStore::default();
        let mut told = Vec::new();
        let params = json!({ "address": "me@home.example" });
        let added = call(&store, OWNER_ADD, &params, |event, _| {
            told.push(event.to_string())
        });
        assert!(matches!(added, Some(Ok(_))));
        assert_eq!(told, ["assist.owner_added"]);
        assert!(call(&store, "assist.status", &params, |_, _| unreachable!()).is_none());
    }

    #[test]
    fn a_read_refuses_an_unknown_state() {
        let store = MemoryAssistStore::default();
        assert!(signals(&store, &json!({ "state": "nope" })).is_err());
        assert!(facts(&store, &json!({ "limit": "x" })).is_err());
    }
}
