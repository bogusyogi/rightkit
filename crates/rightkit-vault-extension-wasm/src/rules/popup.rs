//! What the popup shows for a state the background reports, and the message each choice sends. TypeScript draws it.

use serde_json::{json, Map, Value};

use super::routing::types;

/// The view for a state: `{kind, ...}`. In a "ready" view every choice carries the message it sends.
pub fn view(state: &Value, tab_id: &Value) -> Value {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().to_string();
    let lock = state.get("lock").and_then(Value::as_str);
    let flag = |name: &str| state.get(name).and_then(Value::as_bool) == Some(true);
    match lock {
        Some("unpaired") => return json!({ "kind": "unpaired", "code": text(state.get("code")) }),
        Some("open") => {}
        Some("locked") => return json!({ "kind": "locked" }),
        _ => return json!({ "kind": "unconfirmed" }),
    }
    if !flag("exists") {
        return json!({ "kind": "noVault" });
    }
    if !flag("unlocked") {
        let mut view = json!({ "kind": "appLocked" });
        if state.get("deviceUnlock") == Some(&Value::Bool(false)) {
            view["deviceUnlock"] = false.into();
        }
        return view;
    }
    let document = state.get("documentId").and_then(Value::as_str);
    let message = |kind: &str, extra: Vec<(&str, Value)>| {
        let mut out = Map::new();
        out.insert("type".into(), kind.into());
        out.insert("tabId".into(), tab_id.clone());
        for (name, value) in extra {
            out.insert(name.into(), value);
        }
        Value::Object(out)
    };
    // A fill names the document the popup was opened on, where there is one.
    let fill = |kind: &str, mut extra: Vec<(&str, Value)>| {
        if let Some(id) = document {
            extra.push(("documentId", id.into()));
        }
        message(kind, extra)
    };
    let list = |name: &str| {
        state
            .get(name)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let get = |item: &Value, name: &str| item.get(name).cloned().unwrap_or(Value::Null);
    let logins: Vec<Value> = list("matches")
        .iter()
        .map(|i| {
            json!({ "id": get(i, "id"), "title": get(i, "title"), "username": get(i, "username"),
                "send": fill(types::FILL, vec![("itemId", get(i, "id"))]) })
        })
        .collect();
    let cards: Vec<Value> = list("cards")
        .iter()
        .map(|c| {
            let send = |with: bool| {
                fill(
                    types::CARD,
                    vec![("itemId", get(c, "id")), ("withCode", with.into())],
                )
            };
            json!({ "id": get(c, "id"), "title": get(c, "title"), "label": get(c, "label"),
                "send": send(false), "sendWithCode": send(true) })
        })
        .collect();
    let addresses: Vec<Value> = list("addresses")
        .iter()
        .map(|a| {
            json!({ "id": get(a, "id"), "title": get(a, "title"), "label": get(a, "label"),
                "send": fill(types::ADDRESS, vec![("itemId", get(a, "id")), ("addressId", get(a, "address"))]) })
        })
        .collect();
    let pending = match state.get("pending") {
        Some(waiting) if !waiting.is_null() => {
            let never = waiting.get("never").and_then(Value::as_bool) == Some(true);
            // Every answer names the capture that was drawn.
            let answer = |kind: &str, mut extra: Vec<(&str, Value)>| {
                if let Some(id) = waiting.get("captureId") {
                    extra.push(("captureId", id.clone()));
                }
                message(kind, extra)
            };
            let mut pending = json!({
                "username": get(waiting, "username"),
                "update": !get(waiting, "updateId").is_null(),
                "updateTitle": text(waiting.get("updateTitle")),
                "save": answer(types::SAVE, vec![("updateId", get(waiting, "updateId"))]),
                "never": if never { answer(types::NEVER, vec![]) } else { Value::Null },
                "dismiss": answer(types::DISMISS, vec![]),
            });
            // The logins the person may pick; `save` above then saves a new one.
            let choices: Vec<Value> = waiting
                .get("choices")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .map(|c| {
                            json!({ "id": get(c, "id"), "title": get(c, "title"), "username": get(c, "username"),
                                "send": answer(types::SAVE, vec![("choiceId", get(c, "id"))]) })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let (false, Some(pending)) = (choices.is_empty(), pending.as_object_mut()) {
                pending.insert("choices".into(), choices.into());
            }
            pending
        }
        _ => Value::Null,
    };
    json!({
        "kind": "ready",
        "origin": state.get("origin").and_then(Value::as_str),
        "pending": pending,
        "logins": logins,
        "cards": cards,
        "addresses": addresses,
    })
}

/// A background reply: its result, or the code it was refused with.
pub fn reply(reply: &Value) -> Result<Value, String> {
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(reply
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("failed")
            .to_string());
    }
    Ok(reply.get("result").cloned().unwrap_or(Value::Null))
}
