//! What a chat route turned out not to accept, learned from its own answer.
//!
//! OpenAI-compatible servers differ in the optional fields they take, and no list of hosts or
//! models stays right. The request is sent in its full form; when a server answers 400 or 422 and
//! its message names an optional field of that request, the request is sent once more without the
//! field (nothing was generated, so nothing is billed). Only when a later form is accepted is the
//! change kept for the route, so an unrelated error teaches nothing.

use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock, PoisonError};

/// One change to a request body.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Change {
    /// Leave this field out wherever it occurs.
    Drop(&'static str),
    /// `reasoning: {effort}` becomes the flat `reasoning_effort`.
    FlatEffort,
    /// Leave this one reasoning setting out; the others are still sent.
    DropSetting(String),
}

/// Fields a request works without.
const OPTIONAL: &[&str] = &[
    "cache_control",
    "prompt_cache_key",
    "prompt_cache_retention",
    "parallel_tool_calls",
    "extra_content",
];

type Learned = BTreeMap<(String, String), Vec<Change>>;

fn learned() -> &'static Mutex<Learned> {
    static LEARNED: OnceLock<Mutex<Learned>> = OnceLock::new();
    LEARNED.get_or_init(Default::default)
}

/// The changes known to be needed for `model` on `base_url`.
pub(crate) fn known(base_url: &str, model: &str) -> Vec<Change> {
    learned()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(base_url.to_string(), model.to_string()))
        .cloned()
        .unwrap_or_default()
}

/// Keep `changes` for the route: a request with them was accepted.
pub(crate) fn keep(base_url: &str, model: &str, changes: &[Change]) {
    let mut all = learned().lock().unwrap_or_else(PoisonError::into_inner);
    let kept = all
        .entry((base_url.to_string(), model.to_string()))
        .or_default();
    for change in changes {
        if !kept.contains(change) {
            kept.push(change.clone());
        }
    }
}

/// The change that answers this refusal, when its message names an optional field of `sent`.
pub(crate) fn answer_to(status: u16, message: &str, sent: &Value) -> Option<Change> {
    if !matches!(status, 400 | 422) {
        return None;
    }
    if let Some(field) = OPTIONAL
        .iter()
        .find(|field| message.contains(**field) && contains_key(sent, field))
    {
        return Some(Change::Drop(field));
    }
    // `reasoning_content` in a message is about the history, not about this setting.
    let named = message
        .replace("reasoning_content", "")
        .contains("reasoning")
        || message.contains("Thinking")
        || message.contains("thinking");
    if !named {
        return None;
    }
    let setting = setting(sent)?;
    let off = setting.contains("\"none\"");
    if sent
        .get("reasoning")
        .is_some_and(|r| r.get("effort").is_some())
        && !off
    {
        return Some(Change::FlatEffort);
    }
    Some(Change::DropSetting(setting))
}

/// What to tell the person about `change`: a reasoning setting they chose is not in effect.
pub(crate) fn notice(change: &Change) -> Option<String> {
    match change {
        Change::DropSetting(setting) if !setting.contains("\"none\"") => Some(format!(
            "this model refuses the reasoning setting {setting}; it is asked without one"
        )),
        _ => None,
    }
}

/// `body` with `changes` made.
pub(crate) fn apply(body: &mut Value, changes: &[Change]) {
    for change in changes {
        match change {
            Change::Drop(field) => remove_key(body, field),
            Change::FlatEffort => {
                let effort = body.pointer("/reasoning/effort").cloned();
                if let (Some(effort), Some(map)) = (effort, body.as_object_mut()) {
                    map.remove("reasoning");
                    map.insert("reasoning_effort".to_string(), effort);
                }
            }
            Change::DropSetting(which) => {
                if setting(body).as_ref() == Some(which) {
                    if let Some(map) = body.as_object_mut() {
                        map.remove("reasoning");
                        map.remove("reasoning_effort");
                    }
                }
            }
        }
    }
}

fn setting(body: &Value) -> Option<String> {
    body.get("reasoning")
        .or_else(|| body.get("reasoning_effort"))
        .map(Value::to_string)
}

/// Request structure only: tool parameters and call arguments are the caller's own data.
fn contains_key(value: &Value, key: &str) -> bool {
    match value {
        Value::Object(map) => {
            map.contains_key(key)
                || map
                    .iter()
                    .any(|(name, inner)| name != "parameters" && contains_key(inner, key))
        }
        Value::Array(items) => items.iter().any(|inner| contains_key(inner, key)),
        _ => false,
    }
}

fn remove_key(value: &mut Value, key: &str) {
    match value {
        Value::Object(map) => {
            map.remove(key);
            for (name, inner) in map.iter_mut() {
                if name != "parameters" {
                    remove_key(inner, key);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|inner| remove_key(inner, key)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request() -> Value {
        json!({
            "model": "m",
            "messages": [{"role": "system", "content": [{"type": "text", "text": "s", "cache_control": {"type": "ephemeral"}}]}],
            "tools": [{"function": {"name": "t", "parameters": {"properties": {"cache_control": {"type": "string"}}}}, "cache_control": {"type": "ephemeral"}}],
            "reasoning": {"effort": "high"},
            "parallel_tool_calls": true
        })
    }

    #[test]
    fn a_named_field_is_dropped_and_tool_parameters_are_left_alone() {
        let mut body = request();
        let change = answer_to(400, "Unknown name \"cache_control\" at 'tools[6]'", &body).unwrap();
        assert_eq!(change, Change::Drop("cache_control"));
        apply(&mut body, &[change]);
        assert!(!contains_key(&body, "cache_control"));
        assert!(
            body["tools"][0]["function"]["parameters"]["properties"]["cache_control"].is_object()
        );
        assert_eq!(body["parallel_tool_calls"], true);
    }

    #[test]
    fn effort_moves_to_the_flat_field_and_only_then_is_dropped() {
        let mut body = request();
        let first = answer_to(400, "Unknown name \"reasoning\"", &body).unwrap();
        assert_eq!(first, Change::FlatEffort);
        apply(&mut body, &[first]);
        assert_eq!(body["reasoning_effort"], "high");
        let second = answer_to(400, "reasoning_effort is not supported", &body).unwrap();
        apply(&mut body, &[second]);
        assert!(body.get("reasoning_effort").is_none() && body.get("reasoning").is_none());
    }

    #[test]
    fn a_refused_off_setting_does_not_cost_the_other_efforts() {
        let mut off = json!({"reasoning": {"effort": "none"}});
        let change = answer_to(400, "Thinking cannot be disabled for this model.", &off).unwrap();
        apply(&mut off, std::slice::from_ref(&change));
        assert!(off.get("reasoning").is_none());
        let mut high = request();
        apply(&mut high, &[change]);
        assert_eq!(high["reasoning"]["effort"], "high");
    }

    #[test]
    fn other_errors_and_absent_fields_teach_nothing() {
        let body = request();
        assert_eq!(answer_to(500, "cache_control", &body), None);
        assert_eq!(answer_to(400, "prompt_cache_key is unknown", &body), None);
        assert_eq!(answer_to(400, "context length exceeded", &body), None);
        assert_eq!(answer_to(400, "reasoning_content is missing", &body), None);
    }

    #[test]
    fn changes_are_kept_per_route_and_model() {
        keep("http://a.example/v1", "m", &[Change::FlatEffort]);
        keep("http://a.example/v1", "m", &[Change::FlatEffort]);
        assert_eq!(known("http://a.example/v1", "m"), [Change::FlatEffort]);
        assert!(known("http://a.example/v1", "other").is_empty());
    }
}
