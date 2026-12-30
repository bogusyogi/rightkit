//! What a stored reply keeps of its provider's own reasoning blocks, and how a resumed session
//! gets them back. The store itself is `rightkit_agent_llm_providers`'; these two functions name
//! both providers' stores, so they live beside the clients.

pub use rightkit_agent_llm_providers::agent_providers::reasoning_store::*;
use serde_json::Value;

/// The provider's own blocks for a reply `model` gave, to be stored with that reply and handed to
/// [`restore`] when the session is resumed. `None` when the provider sent none.
pub fn native_of(
    model: &str,
    reasoning: Option<&str>,
    first_call_id: Option<&str>,
    text: &str,
) -> Option<Value> {
    let signed = reasoning
        .map(str::trim)
        .filter(|reasoning| !reasoning.is_empty())
        .and_then(|reasoning| {
            let store = &super::anthropic_client::SIGNED_THINKING;
            let anchor = super::anthropic_client::reply_anchor(first_call_id, text);
            let key = super::anthropic_client::signed_thinking_key(reasoning, Some(&anchor));
            // The reply just received is the one given last, also when its key is shared:
            // storing it lets a resumed session see that the key is shared.
            let (blocks, _) = store.latest(&key).or_else(|| {
                store.latest(&super::anthropic_client::signed_thinking_key(
                    reasoning, None,
                ))
            })?;
            Some(serde_json::json!({"store": store.name, "anchor": anchor, "blocks": blocks}))
        });
    signed.or_else(|| {
        let key = super::client::codex_reasoning_key(model, first_call_id, text)?;
        let store = &super::client::CODEX_REASONING;
        store
            .recall(&key)
            .map(|blocks| serde_json::json!({"store": store.name, "key": key, "blocks": blocks}))
    })
}

/// Take back what [`native_of`] gave. Blocks a secret was taken out of are not: a provider refuses
/// thinking that does not match its signature.
pub fn restore(native: &Value) {
    let (Some(store), Some(blocks)) = (
        native.get("store").and_then(Value::as_str),
        native.get("blocks").and_then(Value::as_array),
    ) else {
        return;
    };
    if native.to_string().contains("[[CR_SECRET_") {
        return;
    }
    if store == super::anthropic_client::SIGNED_THINKING.name {
        super::anthropic_client::remember_signed_thinking(
            blocks.clone(),
            native.get("anchor").and_then(Value::as_str),
        );
    } else if store == super::client::CODEX_REASONING.name {
        if let Some(key) = native.get("key").and_then(Value::as_str) {
            super::client::CODEX_REASONING.remember(key.to_string(), blocks.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stored_reply_gives_its_signed_thinking_back_after_a_restart() {
        let blocks = vec![json!({"type": "thinking", "thinking": "native-of", "signature": "S"})];
        super::super::anthropic_client::remember_signed_thinking(blocks.clone(), Some("call:c1"));
        let native = native_of("any", Some("native-of"), Some("c1"), "").expect("kept");
        let store = &super::super::anthropic_client::SIGNED_THINKING;
        let key = "native-of\u{1f}call:c1";
        store.forget(key);
        assert!(store.recall(key).is_none());
        restore(&native);
        assert_eq!(store.recall(key), Some(blocks));
    }

    #[test]
    fn thinking_a_secret_was_taken_out_of_is_not_restored() {
        restore(&json!({"store": "signed-thinking", "blocks": [
            {"type": "thinking", "thinking": "a [[CR_SECRET_APIKEY_REDACTED]] b", "signature": "S"}
        ]}));
        assert!(super::super::anthropic_client::SIGNED_THINKING
            .recall("a [[CR_SECRET_APIKEY_REDACTED]] b")
            .is_none());
    }

    #[test]
    fn replies_that_thought_the_same_keep_their_own_signatures() {
        let signed = |signature: &str| {
            vec![json!({"type": "thinking", "thinking": "same-words", "signature": signature})]
        };
        let keep = |signature: &str, anchor: &str| {
            super::super::anthropic_client::remember_signed_thinking(
                signed(signature),
                Some(anchor),
            )
        };
        keep("ONE", "call:a");
        keep("TWO", "call:b");
        let of = |id: Option<&str>, text: &str| {
            native_of("any", Some("same-words"), id, text).expect("kept")["blocks"][0]["signature"]
                .clone()
        };
        assert_eq!(
            (of(Some("a"), ""), of(Some("b"), "")),
            (json!("ONE"), json!("TWO"))
        );
        // Two replies nothing tells apart: neither signature is replayed, in either order.
        keep("THREE", "text:done");
        keep("FOUR", "text:done");
        keep("THREE", "text:done");
        let store = &super::super::anthropic_client::SIGNED_THINKING;
        assert!(store.recall("same-words\u{1f}text:done").is_none());
        // What is stored with the newest of them still says that the key is shared.
        assert_eq!(of(None, "done"), json!("THREE"));

        // A reply asked for that is not known takes a signature only when there is one to take.
        assert!(store.recall_only("same-words").is_none());
        super::super::anthropic_client::remember_signed_thinking(
            vec![json!({"type": "thinking", "thinking": "thought-once", "signature": "S"})],
            Some("call:x"),
        );
        assert!(store.recall_only("thought-once").is_some());
    }
}
