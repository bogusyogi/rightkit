//! The last secret mask before a request leaves this process.
//!
//! A session masks its own transcript with a reversible redactor, so tool calls can carry the
//! real value again. That mask sits around one client; a caller that builds its own client or its
//! own messages (recap, titles, planning, advisor) goes past it. This one runs where the body of
//! every agent provider request is made final, so no caller can forget it.
//!
//! It is one way (`[[CR_SECRET_<KIND>_REDACTED]]`, never a number, so it cannot be taken for one
//! of the session's placeholders) and leaves text a session already masked as it is.
//!
//! Tool definitions are not touched: they are code and schemas, not conversation.

use rightkit_agent_engine_protocol::secret_scan::{redacted_placeholder, replace_json_secrets};
use serde_json::Value;
use std::collections::HashSet;

/// Body members that carry conversation text, across chat completions, Responses and Messages.
const CONVERSATION: [&str; 4] = ["system", "instructions", "messages", "input"];

/// Mask every secret in the conversation part of a provider request body. Returns whether
/// anything changed.
pub fn mask_request_secrets(body: &mut Value) -> bool {
    mask_unrendered_secrets(body, &HashSet::new())
}

/// [`mask_request_secrets`], but texts in `rendered` stay as they are. Tool emulation writes calls
/// that were already masked as JSON inside text. Read again as text, an escaped line break looks
/// like part of a value, and the mask would leave a placeholder nobody can restore. A text that
/// was changed since, such as by a request authority, is not in the set and is read again.
pub(crate) fn mask_unrendered_secrets(body: &mut Value, rendered: &HashSet<String>) -> bool {
    let mut changed = false;
    for slot in CONVERSATION {
        match body.get_mut(slot) {
            Some(Value::Array(items)) => changed |= mask_turns(items, rendered),
            Some(other) if is_rendered(other, rendered) => {}
            Some(other) => changed |= mask_value("", other),
            None => {}
        }
    }
    changed
}

/// [`mask_request_secrets`] for messages that are not in a body yet: tool emulation writes a
/// call's arguments into text, where a value is harder to find than in the call.
pub(crate) fn mask_message_secrets(messages: &mut [Value]) -> bool {
    mask_turns(messages, &HashSet::new())
}

/// The texts of messages that tool emulation wrote from masked ones.
pub(crate) fn rendered_texts(messages: &[Value]) -> HashSet<String> {
    messages
        .iter()
        .filter_map(|message| message.get("content")?.as_str())
        .map(str::to_string)
        .collect()
}

/// A rendered text itself, or a content block that holds one.
fn is_rendered(value: &Value, rendered: &HashSet<String>) -> bool {
    !rendered.is_empty()
        && value
            .as_str()
            .or_else(|| value.get("text")?.as_str())
            .is_some_and(|text| rendered.contains(text))
}

fn mask_turns(turns: &mut [Value], rendered: &HashSet<String>) -> bool {
    turns
        .iter_mut()
        .fold(false, |changed, turn| mask_turn(turn, rendered) | changed)
}

fn mask_turn(turn: &mut Value, rendered: &HashSet<String>) -> bool {
    let sealed = turn
        .get("encrypted_content")
        .and_then(Value::as_str)
        .is_some_and(|content| !content.is_empty());
    if sealed && is_kind(turn, &["reasoning"]) {
        return false;
    }
    let assistant = turn.get("role").and_then(Value::as_str) == Some("assistant");
    let Value::Object(members) = turn else {
        return mask_value("", turn);
    };
    let mut changed = false;
    for (name, value) in members {
        match value {
            value if name == "content" && is_rendered(value, rendered) => {}
            // The provider signed its own thinking blocks and refuses a changed one. It wrote
            // them, so they tell it nothing new.
            Value::Array(blocks) if name == "content" => {
                for block in blocks {
                    let signed = assistant && is_kind(block, &["thinking", "redacted_thinking"]);
                    if signed {
                        continue;
                    }
                    if is_rendered(block, rendered) {
                        // Only the text itself was masked before.
                        for (name, value) in block.as_object_mut().into_iter().flatten() {
                            if name != "text" {
                                changed |= mask_value(name, value);
                            }
                        }
                    } else {
                        changed |= mask_value("", block);
                    }
                }
            }
            value => changed |= mask_value(name, value),
        }
    }
    changed
}

fn is_kind(value: &Value, kinds: &[&str]) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kinds.contains(&kind))
}

fn mask_value(name: &str, value: &mut Value) -> bool {
    replace_json_secrets(name, value, &mut |kind, _| redacted_placeholder(kind))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NAMED_VALUE_REDACTED: &str = "[[CR_SECRET_ASSIGNED_REDACTED]]";

    fn fake_key() -> String {
        format!("sk-{}", "FAKE".repeat(8))
    }

    #[test]
    fn every_conversation_slot_is_masked() {
        let key = fake_key();
        for mut body in [
            json!({"messages": [{"role": "user", "content": format!("use {key}")}]}),
            json!({"messages": [{"role": "user", "content": [{"type": "text", "text": key}]}]}),
            json!({"messages": [{"role": "tool", "tool_call_id": "c", "content": key}]}),
            json!({"messages": [{"role": "assistant", "content": "", "reasoning_content": key}]}),
            json!({"system": [{"type": "text", "text": key}], "messages": []}),
            json!({"system": key, "messages": []}),
            json!({"instructions": key, "input": []}),
            json!({"input": [{"type": "function_call_output", "call_id": "c", "output": key}]}),
            json!({"input": [{"type": "reasoning", "encrypted_content": null, "summary": [{"type": "summary_text", "text": key}]}]}),
        ] {
            assert!(mask_request_secrets(&mut body), "{body}");
            assert!(!body.to_string().contains("FAKE"), "{body}");
            let once = body.clone();
            assert!(
                !mask_request_secrets(&mut body),
                "a second pass changes nothing"
            );
            assert_eq!(body, once);
        }
    }

    #[test]
    fn tool_arguments_stay_json_and_lose_named_values() {
        let arguments =
            json!({"password": "correct horse battery", "command": "export TOKEN=\"fakevalue1\"\nls"})
                .to_string();
        let mut chat = json!({"messages": [{"role": "assistant", "tool_calls": [
            {"id": "c", "type": "function", "function": {"name": "bash", "arguments": arguments}}]}]});
        assert!(mask_request_secrets(&mut chat));
        let masked = chat["messages"][0]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        let masked: Value = serde_json::from_str(masked).expect("still JSON");
        assert_eq!(masked["password"], NAMED_VALUE_REDACTED);
        assert_eq!(
            masked["command"],
            "export TOKEN=\"[[CR_SECRET_ASSIGNED_REDACTED]]\"\nls"
        );

        let mut native = json!({"messages": [{"role": "assistant", "content": [
            {"type": "tool_use", "id": "c", "name": "login", "input": {"password": "correct horse battery"}}]}]});
        assert!(mask_request_secrets(&mut native));
        assert_eq!(
            native["messages"][0]["content"][0]["input"]["password"],
            NAMED_VALUE_REDACTED
        );
    }

    #[test]
    fn session_placeholders_signed_thinking_and_images_are_left_alone() {
        let mut body = json!({
            "messages": [
                {"role": "user", "content": "API_KEY=[[CR_SECRET_ASSIGNED_1]] and [[CR_SECRET_APIKEY_2]]"},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "the password: something123", "signature": "SIG"},
                    {"type": "redacted_thinking", "data": "RED"}]},
                {"role": "user", "content": [
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}]}
            ],
            "tools": [{"name": "login", "description": "password: required, a string"}]
        });
        let before = body.clone();
        assert!(!mask_request_secrets(&mut body));
        assert_eq!(body, before);
    }

    #[test]
    fn only_the_assistant_and_a_real_image_are_exempt() {
        let key = fake_key();
        for mut body in [
            json!({"messages": [{"role": "user", "content": [{"type": "thinking", "thinking": key}]}]}),
            json!({"messages": [{"role": "user", "content": format!("data:image/png;base64,{key}")}]}),
        ] {
            assert!(mask_request_secrets(&mut body));
            assert!(!body.to_string().contains("FAKE"), "{body}");
        }
    }
}
