//! What the engine needs to know about a message on every request: its size and its identity. Each
//! is read from the whole text, so a transcript keeps the answer per message instead of asking
//! again for the whole history on every turn.

use rightkit_agent_engine_protocol::TranscriptMessage;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MessageMeter {
    /// The compactor's token estimate of the message.
    pub tokens: u32,
    /// The same with inline image data blanked.
    pub tokens_without_images: u32,
    pub inline_images: u64,
    /// Length of the message as JSON with inline image data blanked.
    pub json_bytes_without_images: usize,
    /// Hash of what the provider sees of it (prompt-cache break detection).
    pub visible_hash: u64,
}

impl MessageMeter {
    pub fn of(message: &TranscriptMessage) -> Self {
        let one = std::slice::from_ref(message);
        let tokens = crate::compactor::estimate_transcript_tokens(one);
        let visible_hash = crate::prompt_cache_break::provider_visible_message_hash(message);
        let inline_images = crate::image_eviction::inline_image_count(one);
        if inline_images == 0 {
            return Self {
                tokens,
                tokens_without_images: tokens,
                inline_images,
                json_bytes_without_images: crate::image_eviction::serialized_json_bytes(message),
                visible_hash,
            };
        }
        let blanked = crate::image_eviction::without_inline_image_payloads(one);
        Self {
            tokens,
            tokens_without_images: crate::compactor::estimate_transcript_tokens(&blanked),
            inline_images,
            json_bytes_without_images: blanked
                .first()
                .map_or(0, crate::image_eviction::serialized_json_bytes),
            visible_hash,
        }
    }
}

/// Length of a JSON array of the measured messages.
pub fn json_array_bytes(meters: &[MessageMeter]) -> usize {
    let items: usize = meters
        .iter()
        .map(|meter| meter.json_bytes_without_images)
        .sum();
    items + meters.len().saturating_sub(1) + 2
}

/// Whether two messages carry the same text and the same calls. The other fields of a message are
/// set when it is made and no request projection rewrites them.
pub fn same_text(a: &TranscriptMessage, b: &TranscriptMessage) -> bool {
    use TranscriptMessage as M;
    match (a, b) {
        (M::System { content: a, .. }, M::System { content: b, .. })
        | (M::User { content: a, .. }, M::User { content: b, .. })
        | (M::Tool { summary: a, .. }, M::Tool { summary: b, .. })
        | (M::Compact { summary: a, .. }, M::Compact { summary: b, .. })
        | (M::Fold { summary: a, .. }, M::Fold { summary: b, .. }) => a == b,
        (
            M::Assistant {
                content: a,
                reasoning_content: a_reasoning,
                tool_calls: a_calls,
                ..
            },
            M::Assistant {
                content: b,
                reasoning_content: b_reasoning,
                tool_calls: b_calls,
                ..
            },
        ) => {
            a == b
                && a_reasoning == b_reasoning
                && a_calls.len() == b_calls.len()
                && a_calls.iter().zip(b_calls).all(|(a, b)| {
                    a.id == b.id && a.name == b.name && a.arguments_json == b.arguments_json
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(content: &str) -> TranscriptMessage {
        TranscriptMessage::user("u", "t", content, None, false)
    }

    #[test]
    fn the_array_length_is_the_length_of_the_json() {
        let messages = [user("a \"quoted\" line\n"), user(""), user("zażółć")];
        for count in 0..=messages.len() {
            let part = &messages[..count];
            let meters: Vec<_> = part.iter().map(MessageMeter::of).collect();
            assert_eq!(
                json_array_bytes(&meters),
                serde_json::to_string(part).unwrap().len()
            );
        }
    }

    #[test]
    fn an_inline_image_is_counted_and_its_data_is_not() {
        let data = "A".repeat(10_000);
        let content = serde_json::json!([
            { "type": "text", "text": "look" },
            { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{data}") } },
        ])
        .to_string();
        let meter = MessageMeter::of(&user(&content));
        assert_eq!(meter.inline_images, 1);
        assert!(meter.tokens > 2_000);
        assert!(meter.tokens_without_images < 100);
        assert!(meter.json_bytes_without_images < 500);
    }
}
