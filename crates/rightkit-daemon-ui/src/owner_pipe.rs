//! Commands from a child the host started itself. The host hands the child a fresh key over its
//! standard input; each command then carries a counter, a time and an HMAC over all three, so
//! only that child can speak with the owner's authority, and nothing it sent can be replayed.

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

/// How old or early a command's time may be.
const FRESH_MS: u64 = 60_000;
/// The largest envelope read.
const MAX_ENVELOPE_BYTES: usize = 256 * 1024;
const MAX_DEPTH: usize = 12;
const MAX_ITEMS: usize = 512;

fn within_bounds(value: &Value, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match value {
        Value::Array(items) => {
            items.len() <= MAX_ITEMS && items.iter().all(|item| within_bounds(item, depth + 1))
        }
        Value::Object(members) => {
            members.len() <= MAX_ITEMS
                && members.values().all(|item| within_bounds(item, depth + 1))
        }
        _ => true,
    }
}

/// A document read once, noting whether any object repeats a field. A reader that keeps one of
/// two equal names would otherwise let two readers act on different values.
struct Document {
    value: Value,
    repeated: bool,
}

impl Document {
    fn plain(value: Value) -> Self {
        Self {
            value,
            repeated: false,
        }
    }
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Any;
        impl<'de> Visitor<'de> for Any {
            type Value = Document;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Document, A::Error> {
                let mut members = Map::new();
                let mut repeated = false;
                while let Some(key) = map.next_key::<String>()? {
                    let member = map.next_value::<Document>()?;
                    repeated |= member.repeated;
                    repeated |= members.insert(key, member.value).is_some();
                }
                Ok(Document {
                    value: Value::Object(members),
                    repeated,
                })
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Document, A::Error> {
                let mut items = Vec::new();
                let mut repeated = false;
                while let Some(item) = seq.next_element::<Document>()? {
                    repeated |= item.repeated;
                    items.push(item.value);
                }
                Ok(Document {
                    value: Value::Array(items),
                    repeated,
                })
            }

            fn visit_bool<E>(self, value: bool) -> Result<Document, E> {
                Ok(Document::plain(Value::Bool(value)))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Document, E> {
                Ok(Document::plain(Value::Number(value.into())))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Document, E> {
                Ok(Document::plain(Value::Number(value.into())))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Document, E> {
                Ok(Document::plain(
                    Number::from_f64(value).map_or(Value::Null, Value::Number),
                ))
            }

            fn visit_str<E>(self, value: &str) -> Result<Document, E> {
                Ok(Document::plain(Value::String(value.to_string())))
            }

            fn visit_unit<E>(self) -> Result<Document, E> {
                Ok(Document::plain(Value::Null))
            }
        }
        deserializer.deserialize_any(Any)
    }
}

struct Channel {
    key: [u8; 32],
    last: u64,
}

/// The one channel a host holds open to its current child.
pub struct OwnerPipe {
    /// Separates this host's signatures from any other use of HMAC.
    domain: &'static str,
    channel: std::sync::Mutex<Option<Channel>>,
}

impl OwnerPipe {
    pub const fn new(domain: &'static str) -> Self {
        Self {
            domain,
            channel: std::sync::Mutex::new(None),
        }
    }

    fn channel(&self) -> std::sync::MutexGuard<'_, Option<Channel>> {
        self.channel
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A new random key, or `None` when the system gives no randomness.
    pub fn fresh_key() -> Option<[u8; 32]> {
        let mut key = [0u8; 32];
        rightkit_crypto::random_fill(&mut key).ok().map(|()| key)
    }

    /// Forgets the current child's key.
    pub fn close(&self) {
        *self.channel() = None;
    }

    /// Accepts commands signed with `key`, once it has reached the child.
    pub fn open_with(&self, key: [u8; 32]) {
        *self.channel() = Some(Channel { key, last: 0 });
    }

    /// Reads `bytes` as a signed command. `None` when they are no envelope (the command is a
    /// plain one); `Some(None)` when any object in it repeats a field, or the envelope is stale,
    /// replayed or wrongly signed;
    /// `Some(Some(text))` when it is the child's.
    pub fn open(&self, bytes: &[u8], now_ms: u64) -> Option<Option<String>> {
        if bytes.len() > MAX_ENVELOPE_BYTES {
            return None;
        }
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let Document {
            value: envelope,
            repeated,
        } = serde_json::from_slice(bytes).ok()?;
        if repeated {
            return Some(None);
        }
        if !within_bounds(&envelope, 0) {
            return None;
        }
        let text = envelope.get("signed")?.as_str()?.to_string();
        let whole = |name: &str| {
            envelope
                .get(name)
                .and_then(Value::as_f64)
                .filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n < 9.0e15)
                .map(|n| n as u64)
        };
        let (Some(counter), Some(ts), Some(mac)) = (
            whole("counter"),
            whole("ts"),
            envelope.get("mac").and_then(Value::as_str),
        ) else {
            return Some(None);
        };
        if now_ms.abs_diff(ts) >= FRESH_MS {
            return Some(None);
        }
        let mut guard = self.channel();
        let Some(channel) = guard.as_mut().filter(|channel| counter > channel.last) else {
            return Some(None);
        };
        let message = format!("{}\n{counter}\n{ts}\n{text}", self.domain);
        let expected = rightkit_crypto::hex_encode(&rightkit_crypto::hmac_sha256(
            &channel.key,
            message.as_bytes(),
        ));
        if !rightkit_crypto::ct_eq(expected.as_bytes(), mac.as_bytes()) {
            return Some(None);
        }
        channel.last = counter;
        Some(Some(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KEY: [u8; 32] = [7; 32];

    fn envelope(domain: &str, counter: u64, ts: u64, text: &str) -> Vec<u8> {
        let message = format!("{domain}\n{counter}\n{ts}\n{text}");
        let mac =
            rightkit_crypto::hex_encode(&rightkit_crypto::hmac_sha256(&KEY, message.as_bytes()));
        json!({"signed": text, "counter": counter, "ts": ts, "mac": mac})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn a_command_is_taken_once_and_only_while_fresh_and_signed_for_this_host() {
        let pipe = OwnerPipe::new("test.v1");
        let signed = envelope("test.v1", 1, 1_000, "go");
        assert_eq!(pipe.open(&signed, 1_000), Some(None));
        pipe.open_with(KEY);
        assert_eq!(pipe.open(&signed, 61_000), Some(None));
        assert_eq!(
            pipe.open(&envelope("other", 1, 1_000, "go"), 1_000),
            Some(None)
        );
        assert_eq!(pipe.open(&signed, 1_000), Some(Some("go".into())));
        assert_eq!(pipe.open(&signed, 1_000), Some(None));
        assert_eq!(pipe.open(b"{\"name\":\"set\"}", 1_000), None);
    }

    #[test]
    fn a_repeated_field_is_refused_wherever_it_is_and_spends_no_counter() {
        let pipe = OwnerPipe::new("test.v1");
        pipe.open_with(KEY);
        let signed = String::from_utf8(envelope("test.v1", 1, 1_000, "go")).expect("utf8");
        let body = signed.strip_prefix('{').expect("object");
        for first in [
            r#"{"signed":"stop","#,
            r#"{"counter":9,"#,
            r#"{"ts":1,"#,
            r#"{"mac":"00","#,
            r#"{"extra":{"a":1,"a":2},"#,
            r#"{"extra":[{"a":1,"a":2}],"#,
        ] {
            let repeated = format!("{first}{body}");
            assert_eq!(pipe.open(repeated.as_bytes(), 1_000), Some(None), "{first}");
        }
        let last = signed.strip_suffix('}').expect("object");
        let repeated = format!(r#"{last},"signed":"go"}}"#);
        assert_eq!(pipe.open(repeated.as_bytes(), 1_000), Some(None));
        assert_eq!(pipe.open(signed.as_bytes(), 1_000), Some(Some("go".into())));
    }

    #[test]
    fn a_command_altered_after_signing_or_signed_with_an_earlier_key_is_refused() {
        let pipe = OwnerPipe::new("test.v1");
        pipe.open_with(KEY);
        let signed = envelope("test.v1", 1, 1_000, "go");
        for (field, value) in [
            ("signed", json!("stop")),
            ("counter", json!(2)),
            ("ts", json!(1_001)),
        ] {
            let mut altered: Value = serde_json::from_slice(&signed).expect("json");
            altered[field] = value;
            let altered = altered.to_string();
            assert_eq!(pipe.open(altered.as_bytes(), 1_000), Some(None), "{field}");
        }
        pipe.open_with([8; 32]);
        assert_eq!(pipe.open(&signed, 1_000), Some(None));
    }
}
