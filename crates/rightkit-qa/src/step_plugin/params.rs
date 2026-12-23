use serde_json::{Map, Value};
use std::time::Duration;

pub type Params = Map<String, Value>;

pub fn str_of<'a>(p: &'a Params, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

pub fn req_str<'a>(p: &'a Params, key: &str) -> Result<&'a str, String> {
    str_of(p, key)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("the step needs the string `{key}`"))
}

pub fn u64_of(p: &Params, key: &str) -> Result<Option<u64>, String> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be a non-negative whole number")),
    }
}

pub fn bool_of(p: &Params, key: &str) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn str_list(p: &Params, key: &str) -> Result<Vec<String>, String> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| match v {
                Value::String(text) => Ok(text.clone()),
                Value::Bool(flag) => Ok(flag.to_string()),
                Value::Number(number) => Ok(number.to_string()),
                _ => Err(format!("`{key}` must be an array of strings")),
            })
            .collect(),
        Some(_) => Err(format!("`{key}` must be an array of strings")),
    }
}

pub fn budget(p: &Params, default_s: u64) -> Duration {
    match p.get("timeout_s").and_then(Value::as_f64) {
        Some(s) if s.is_finite() && s > 0.0 => Duration::from_secs_f64((s - 2.0).max(1.0)),
        _ => Duration::from_secs(default_s),
    }
}
