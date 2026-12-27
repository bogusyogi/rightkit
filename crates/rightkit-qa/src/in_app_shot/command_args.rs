//! Argument reading for typed QA commands.
//!
//! A QA command takes its arguments as one JSON object text and reads them with these helpers.
//! Empty or malformed text reads as an empty object, so every argument is absent. Nothing here
//! names a command, a key or a product.

use serde_json::{json, Value};

/// The command's arguments: one JSON object text, or nothing.
pub fn parse(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| json!({}))
}

/// Like [`parse`], but text that is not a JSON object is refused. Use it when a
/// typo must not silently drop an argument; empty text is still no arguments.
pub fn parse_object(raw: &str) -> Result<Value, String> {
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err("arguments must be a JSON object".to_string()),
        Err(error) => Err(format!("arguments are not valid JSON: {error}")),
    }
}

/// A string argument, if present and a string.
pub fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

/// A non-blank string argument.
pub fn non_blank(args: &Value, key: &str) -> Option<String> {
    text(args, key).filter(|value| !value.trim().is_empty())
}

/// A boolean argument, as `true` or as the text `1`/`true`/`yes`.
pub fn flag(args: &Value, key: &str) -> bool {
    match args.get(key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => {
            matches!(value.trim(), "1" | "true" | "TRUE" | "yes" | "YES")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_object_refuses_malformed_or_non_object_text() {
        assert!(parse_object("{\"confirm\":true").is_err());
        assert!(parse_object("[1]").is_err());
        assert_eq!(parse_object("").expect("empty"), json!({}));
        assert_eq!(
            parse_object("{\"confirm\":true}").expect("object")["confirm"],
            json!(true)
        );
    }
}
