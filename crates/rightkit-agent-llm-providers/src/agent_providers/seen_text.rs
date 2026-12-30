//! Work remembered between requests. Every request carries the whole conversation again, so a
//! check of the whole body costs more on each turn. Most of the body is what the last request
//! had, and these two stores let a request pay only for what is new.
//!
//! Keys are 128-bit hashes under keys drawn once per process, so a text cannot be made to match
//! another one. Both stores are bounded, and nothing but hashes and counts is kept.

use serde_json::Value;
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::{LazyLock, Mutex, PoisonError};

/// Entries per store. Full means empty it and start again: the next request pays once.
const MAX_ENTRIES: usize = 65_536;

static KEYS: LazyLock<(RandomState, RandomState)> =
    LazyLock::new(|| (RandomState::new(), RandomState::new()));
static COUNTS: LazyLock<Mutex<HashMap<u128, u32>>> = LazyLock::new(Default::default);
static CLEAN: LazyLock<Mutex<HashSet<u128>>> = LazyLock::new(Default::default);

fn key(write: impl Fn(&mut dyn Hasher)) -> u128 {
    let mut first = KEYS.0.build_hasher();
    let mut second = KEYS.1.build_hasher();
    write(&mut first);
    write(&mut second);
    (u128::from(first.finish()) << 64) | u128::from(second.finish())
}

fn hash_value(value: &Value, mut state: &mut dyn Hasher) {
    match value {
        Value::Null => state.write_u8(0),
        Value::Bool(flag) => state.write(&[1, u8::from(*flag)]),
        Value::Number(number) => {
            state.write_u8(2);
            number.to_string().hash(&mut state);
        }
        Value::String(text) => {
            state.write_u8(3);
            text.hash(&mut state);
        }
        Value::Array(items) => {
            state.write_u8(4);
            state.write_usize(items.len());
            for item in items {
                hash_value(item, state);
            }
        }
        Value::Object(members) => {
            state.write_u8(5);
            state.write_usize(members.len());
            for (name, item) in members {
                name.hash(&mut state);
                hash_value(item, state);
            }
        }
    }
}

/// The key of a message, for [`is_clean`] and [`remember_clean`].
pub(crate) fn message_key(message: &Value) -> u128 {
    key(|state| hash_value(message, state))
}

/// Whether this exact message was scanned before and held no secret.
pub(crate) fn is_clean(message: u128) -> bool {
    CLEAN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&message)
}

pub(crate) fn remember_clean(message: u128) {
    let mut clean = CLEAN.lock().unwrap_or_else(PoisonError::into_inner);
    if clean.len() >= MAX_ENTRIES {
        clean.clear();
    }
    clean.insert(message);
}

/// The pieces of a JSON body between which no token can reach. A piece ends after `},{"` when a
/// letter follows: the tokenizer's splitter takes that run of punctuation as one word, and a
/// letter after it always starts the next. Inside a JSON text a quote is written `\"`, so the
/// mark only appears between two objects.
fn pieces(body: &str) -> impl Iterator<Item = &str> {
    const MARK: &str = "},{\"";
    const MIN_PIECE: usize = 256;
    let mut rest = body;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut from = 0;
        while let Some(at) = rest[from..].find(MARK) {
            let end = from + at + MARK.len();
            let letter = rest[end..].starts_with(|next: char| next.is_ascii_alphabetic());
            if letter && end >= MIN_PIECE {
                let (piece, tail) = rest.split_at(end);
                rest = tail;
                return Some(piece);
            }
            from = end;
        }
        Some(std::mem::take(&mut rest))
    })
}

/// `count` of `body`, taken piece by piece and remembered. Equal to `count(body)`.
pub(crate) fn counted(body: &str, count: impl Fn(&str) -> u64) -> u64 {
    pieces(body)
        .map(|piece| {
            let piece_key = key(|mut state| piece.hash(&mut state));
            let known = COUNTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&piece_key)
                .copied();
            if let Some(known) = known {
                return u64::from(known);
            }
            let counted = count(piece);
            if let Ok(small) = u32::try_from(counted) {
                let mut counts = COUNTS.lock().unwrap_or_else(PoisonError::into_inner);
                if counts.len() >= MAX_ENTRIES {
                    counts.clear();
                }
                counts.insert(piece_key, small);
            }
            counted
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_providers::client::capacity::measure_o200k_base;
    use serde_json::json;

    fn body(messages: usize) -> String {
        let messages: Vec<Value> = (0..messages)
            .map(|i| {
                json!({"role": if i % 2 == 0 { "user" } else { "tool" }, "content": format!(
                    "line {i}: let x = vec![(\"a\", {i}), (\"b\", 2)]; // }},{{\"role\" é 日本 \n\t}}{}",
                    "fn f() {}\n".repeat(i % 40)
                )})
            })
            .collect();
        json!({"model": "m", "messages": messages, "tools": [{"type": "function"}, {"type": "function"}]})
            .to_string()
    }

    #[test]
    fn the_pieces_add_up_to_the_whole_count() {
        for messages in [0, 1, 2, 7, 60] {
            let text = body(messages);
            assert_eq!(pieces(&text).collect::<String>(), text);
            let whole = measure_o200k_base(&text);
            assert_eq!(counted(&text, measure_o200k_base), whole);
            // Again from memory.
            assert_eq!(counted(&text, |_| panic!("counted twice")), whole);
        }
    }

    #[test]
    fn a_changed_message_has_another_key() {
        let message = json!({"role": "user", "content": "plain"});
        let known = message_key(&message);
        remember_clean(known);
        assert!(is_clean(message_key(&message)));
        assert!(!is_clean(message_key(
            &json!({"role": "user", "content": "plain "})
        )));
        assert!(!is_clean(message_key(
            &json!({"role": "tool", "content": "plain"})
        )));
    }
}
