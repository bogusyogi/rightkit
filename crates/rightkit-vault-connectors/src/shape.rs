//! Response shaping and redaction. Allow-list only: a field survives when its dotted path is listed
//! and its value is a scalar. Strings are cut to a bound and scrubbed of the secret by value (raw and
//! percent-encoded). A response that is not JSON, or does not have the declared shape, is refused
//! without quoting a byte of it.

use rightkit_http::percent_encode_component;
use serde_json::{Map, Value};

use crate::action::ResponseShape;
use crate::error::ConnectorError;
use crate::plan::REDACTED;

/// Longest string kept, in characters.
pub const MAX_STRING_CHARS: usize = 2048;

/// What the agent receives: allow-listed fields only, secret-free by construction and by check.
#[derive(Debug, Clone, PartialEq)]
pub struct RedactedResult {
    value: Value,
    truncated: bool,
    http_status: u16,
    source_bytes: usize,
}

impl RedactedResult {
    pub fn value(&self) -> &Value {
        &self.value
    }

    /// True when a list was cut at `max_items`.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn http_status(&self) -> u16 {
        self.http_status
    }

    /// Size of the service's response body, before shaping.
    pub fn source_bytes(&self) -> usize {
        self.source_bytes
    }

    pub fn to_json(&self) -> String {
        self.value.to_string()
    }
}

/// Replace the secret, raw and percent-encoded, with `[redacted]`.
pub fn scrub(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(secret, REDACTED);
    let encoded = percent_encode_component(secret);
    if encoded != secret {
        out = out.replace(encoded.as_str(), REDACTED);
    }
    out
}

fn get_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path.split('.') {
        cur = cur.as_object()?.get(seg)?;
    }
    Some(cur)
}

fn insert_path(out: &mut Map<String, Value>, path: &str, value: Value) {
    match path.split_once('.') {
        None => {
            out.insert(path.to_string(), value);
        }
        Some((head, rest)) => {
            let entry = out
                .entry(head.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(inner) = entry {
                insert_path(inner, rest, value);
            }
        }
    }
}

fn clean_scalar(v: &Value, secret: &str) -> Option<Value> {
    match v {
        Value::String(s) => {
            let cut: String = s.chars().take(MAX_STRING_CHARS).collect();
            Some(Value::String(scrub(&cut, secret)))
        }
        Value::Number(_) | Value::Bool(_) | Value::Null => Some(v.clone()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

fn project(item: &Value, fields: &[String], secret: &str) -> Result<Value, ConnectorError> {
    if !item.is_object() {
        return Err(ConnectorError::ResponseRejected("unexpected shape"));
    }
    let mut out = Map::new();
    for path in fields {
        if let Some(found) = get_path(item, path) {
            if let Some(clean) = clean_scalar(found, secret) {
                insert_path(&mut out, path, clean);
            }
        }
    }
    Ok(Value::Object(out))
}

/// Shape a 2xx response body. `status` is recorded in the result for the receipt.
pub fn shape_response(
    shape: &ResponseShape,
    status: u16,
    body: &[u8],
    secret: &str,
) -> Result<RedactedResult, ConnectorError> {
    let root: Value =
        serde_json::from_slice(body).map_err(|_| ConnectorError::ResponseRejected("not JSON"))?;

    let (value, truncated) = if shape.list {
        let list = match &shape.items_path {
            Some(p) => get_path(&root, p),
            None => Some(&root),
        };
        let list = list
            .and_then(Value::as_array)
            .ok_or(ConnectorError::ResponseRejected("unexpected shape"))?;
        let mut items = Vec::new();
        for item in list.iter().take(shape.max_items) {
            items.push(project(item, &shape.fields, secret)?);
        }
        let mut out = Map::new();
        out.insert("items".to_string(), Value::Array(items));
        if !shape.top_fields.is_empty() {
            if let Value::Object(top) = project(&root, &shape.top_fields, secret)? {
                for (k, v) in top {
                    if k != "items" {
                        out.insert(k, v);
                    }
                }
            }
        }
        (Value::Object(out), list.len() > shape.max_items)
    } else {
        (project(&root, &shape.fields, secret)?, false)
    };

    // Last line: the serialised result must not contain the secret in any form we know.
    let text = value.to_string();
    if !secret.is_empty()
        && (text.contains(secret) || text.contains(percent_encode_component(secret).as_str()))
    {
        return Err(ConnectorError::ResponseRejected("credential in response"));
    }

    Ok(RedactedResult {
        value,
        truncated,
        http_status: status,
        source_bytes: body.len(),
    })
}
