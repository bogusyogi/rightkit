//! The native host's wire: request bodies, the replies that are not secrets, and the one-time-code field choice. Host
//! replies and page messages are data: each field is checked by type before use.

use serde::Serialize;
use serde_json::{json, Map, Value};

use super::forms::{self, autocomplete_tokens};
use super::frames::{FillTarget, Summary};
use super::js_len;
use super::login::{self, PageReport};
use super::plan::{check_binding, FormBinding};

#[derive(Debug, Serialize)]
pub struct ProfileChoice {
    pub id: String,
    pub title: String,
    pub label: String,
    pub address: Option<String>,
}

pub fn page_params(target: &FillTarget) -> Value {
    json!({ "origin": target.origin, "top_origin": target.top_origin, "frame_id": target.frame_id })
}

/// The body of a page fill's click token: bound to this item on this page load.
pub fn gesture_params(target: &FillTarget, item: &str) -> Value {
    json!({ "origin": target.origin, "item_id": item, "document_id": target.document_id, "frame_id": target.frame_id })
}

/// The body of a password fill. It asks for no secret. With a click token it also names the document the token is for.
pub fn fill_params(target: &FillTarget, item: &str, token: Option<&Value>) -> Value {
    let mut params = page_params(target);
    if let Some(map) = params.as_object_mut() {
        map.insert("item_id".into(), item.into());
        if let Some(token) = token {
            map.insert("document_id".into(), target.document_id.clone().into());
            map.insert("token".into(), token.clone());
        }
    }
    params
}

pub fn valid_item_id(value: &Value, max: usize) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty() && js_len(s) <= max)
}

/// `String(value ?? "")` for the scalar kinds a host reply holds.
fn text_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
        _ => String::new(),
    }
}

/// The value when it is text, else empty.
pub fn text_of(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn items(found: &Value, max: usize) -> impl Iterator<Item = &Value> {
    found
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(max)
}

pub fn summaries_of(found: &Value, max: usize) -> Vec<Summary> {
    items(found, max)
        .map(|i| Summary {
            id: text_or_empty(i.get("id")),
            title: text_or_empty(i.get("title")),
            username: text_or_empty(i.get("username")),
        })
        .collect()
}

pub fn profile_choices_of(found: &Value, max: usize) -> Vec<ProfileChoice> {
    items(found, max)
        .map(|i| ProfileChoice {
            id: text_or_empty(i.get("id")),
            title: text_or_empty(i.get("title")),
            label: text_or_empty(i.get("label")),
            address: i.get("address").and_then(Value::as_str).map(str::to_string),
        })
        .collect()
}

/// The user name of the chosen item out of the host's `matches` for this page, as the answer of a name step. The host
/// lists only the logins that fill on the page.
pub fn username_of(found: &Value, item_id: &str, max: usize) -> Result<Value, &'static str> {
    summaries_of(found, max)
        .into_iter()
        .find(|summary| summary.id == item_id)
        .map(|summary| json!({ "username": summary.username }))
        .ok_or("no_match")
}

/// The body of a capture request: a new login, or an update of the item the owner was offered.
pub fn capture_params(
    target: &FillTarget,
    username: &str,
    password: &str,
    update: &Value,
) -> Value {
    let mut params = page_params(target);
    if let Some(map) = params.as_object_mut() {
        map.insert("username".into(), username.into());
        map.insert("password".into(), password.into());
        if let Some(id) = update.as_str().filter(|s| !s.is_empty()) {
            map.insert("item_id".into(), id.into());
        }
    }
    params
}

/// The user name of a submitted login from a judged description (`{viewport, fields, documentOrder, passwordKey,
/// values}`). A malformed description or value refuses the capture.
pub fn captured_username(message: &Value) -> Result<String, &'static str> {
    const BAD: &str = "bad_message";
    let get = |name: &str| message.get(name).cloned().unwrap_or(Value::Null);
    let report = json!({
        "viewport": get("viewport"),
        "forms": [{ "formId": "submitted", "formAction": null, "fields": get("fields") }],
        "documentOrder": get("documentOrder"),
    });
    let report = login::parse_page_report(&report).ok_or(BAD)?;
    let key = message
        .get("passwordKey")
        .and_then(Value::as_str)
        .ok_or(BAD)?;
    let values: &Map<String, Value> = message
        .get("values")
        .and_then(Value::as_object)
        .ok_or(BAD)?;
    Ok(super::page::captured_username(&report, key, values))
}

pub struct CodeField {
    pub form_id: String,
    pub field_key: String,
}

/// The one field of the page that declares itself a one-time code, and its form. Two or none is no answer.
pub fn code_field(page: &PageReport, target: &FillTarget) -> Result<CodeField, &'static str> {
    let mut found = page.forms.iter().flat_map(|form| {
        forms::fill_targets(&form.fields, page.viewport)
            .into_iter()
            .filter(|f| {
                autocomplete_tokens(&f.autocomplete)
                    .iter()
                    .any(|t| t == "one-time-code")
            })
            .map(move |f| (form, f))
    });
    let (Some((form, field)), None) = (found.next(), found.next()) else {
        return Err("no_login_form");
    };
    let binding: FormBinding = login::binding_for(form, target);
    if let Some(bad) = check_binding(&binding) {
        return Err(bad);
    }
    Ok(CodeField {
        form_id: form.form_id.clone(),
        field_key: field.key.clone(),
    })
}
