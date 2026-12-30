//! Native reasoning blocks (signed thinking, encrypted reasoning items) kept for replay.
//!
//! The normalized transcript carries only plain reasoning text, so a provider's signed or
//! encrypted blocks are looked up again by key when the next request is built. Entries live in
//! memory. A host that stores its sessions keeps each reply's blocks with the reply
//! ([`native_of`]) and puts them back on resume ([`restore`]). When the host sets
//! `persist_reasoning`, they are also kept in an append-only file under the state root. Nothing
//! here is authoritative: a miss means the block is simply not replayed.

use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Blocks of about this many bytes are held; the ones not sent for the longest go first. An open
/// session sends all of its blocks with every request, so they stay.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Entries read back from the file, newest first.
const FILE_ENTRIES: usize = 256;

struct Entry {
    blocks: Vec<Value>,
    bytes: usize,
    used: u64,
    /// Two different replies were given this key: neither may be replayed, since there is no
    /// telling which one is asked for.
    shared: bool,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    bytes: usize,
    clock: u64,
    loaded: bool,
}

impl State {
    fn put(&mut self, key: String, blocks: Vec<Value>, one_per_key: bool) {
        let shared = one_per_key
            && self
                .entries
                .get(&key)
                .is_some_and(|old| old.shared || old.blocks != blocks);
        let bytes = key.len() + blocks.iter().map(size_of_text).sum::<usize>();
        self.clock += 1;
        let entry = Entry {
            blocks,
            bytes,
            used: self.clock,
            shared,
        };
        self.bytes += bytes;
        if let Some(old) = self.entries.insert(key, entry) {
            self.bytes -= old.bytes;
        }
        if self.bytes > MAX_BYTES {
            // Down to three quarters, so that a full store is not sorted for every reply.
            let mut oldest: Vec<_> = self
                .entries
                .iter()
                .map(|(key, entry)| (entry.used, key.clone()))
                .collect();
            oldest.sort_unstable();
            for (_, key) in oldest {
                if self.bytes <= MAX_BYTES / 4 * 3 {
                    break;
                }
                if let Some(entry) = self.entries.remove(&key) {
                    self.bytes -= entry.bytes;
                }
            }
        }
    }
}

/// The text a value holds, close enough to weigh it.
fn size_of_text(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().map(size_of_text).sum(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| key.len() + size_of_text(value))
            .sum(),
        _ => 8,
    }
}

pub struct ReasoningStore {
    /// Names the store in what [`native_of`] gives out, and its file.
    name: &'static str,
    /// A key stands for one reply; see [`Entry::shared`].
    one_per_key: bool,
    state: Mutex<Option<State>>,
}

impl ReasoningStore {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            one_per_key: false,
            state: Mutex::new(None),
        }
    }

    pub const fn one_per_key(name: &'static str) -> Self {
        Self {
            name,
            one_per_key: true,
            state: Mutex::new(None),
        }
    }

    fn path(&self) -> Option<PathBuf> {
        if !super::host::host_options().persist_reasoning {
            return None;
        }
        let dir = rightkit_agent_config::state_root()?;
        Some(dir.join(format!("{}.jsonl", self.name)))
    }

    fn with<T>(&self, run: impl FnOnce(&mut State) -> T) -> Option<T> {
        let mut state = self.state.lock().ok()?;
        let state = state.get_or_insert_with(State::default);
        if !state.loaded {
            state.loaded = true;
            if let Some(text) = self
                .path()
                .and_then(|path| std::fs::read_to_string(path).ok())
            {
                let lines: Vec<_> = text.lines().collect();
                for line in &lines[lines.len().saturating_sub(FILE_ENTRIES)..] {
                    let Ok(Value::Object(mut row)) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    if let (Some(Value::String(key)), Some(Value::Array(blocks))) =
                        (row.remove("k"), row.remove("b"))
                    {
                        state.put(key, blocks, self.one_per_key);
                    }
                }
            }
        }
        Some(run(state))
    }

    pub fn remember(&self, key: String, blocks: Vec<Value>) {
        // Best effort: a failed write only loses replay after a restart.
        if let Some(path) = self.path() {
            let row = serde_json::json!({"k": key, "b": blocks});
            let _ = write_private(&path, format!("{row}\n").as_bytes(), true);
        }
        self.with(|state| state.put(key, blocks, self.one_per_key));
    }

    pub fn recall(&self, key: &str) -> Option<Vec<Value>> {
        self.latest(key)
            .and_then(|(blocks, shared)| (!shared).then_some(blocks))
    }

    /// The blocks kept for `text`, under it or under `text` and a reply, when they are all the
    /// same: `None` when two replies were given different ones.
    pub fn recall_only(&self, text: &str) -> Option<Vec<Value>> {
        let with_reply = format!("{text}\u{1f}");
        self.with(|state| {
            state.clock += 1;
            let clock = state.clock;
            let mut found: Option<Vec<Value>> = None;
            for (key, entry) in state.entries.iter_mut() {
                if key != text && !key.starts_with(&with_reply) {
                    continue;
                }
                if entry.shared || found.as_ref().is_some_and(|blocks| *blocks != entry.blocks) {
                    return None;
                }
                entry.used = clock;
                found = Some(entry.blocks.clone());
            }
            found
        })?
    }

    pub fn holds(&self, key: &str) -> bool {
        self.with(|state| state.entries.contains_key(key))
            .unwrap_or(false)
    }

    /// The blocks given last under `key`, and whether another reply was given the same key.
    fn latest(&self, key: &str) -> Option<(Vec<Value>, bool)> {
        self.with(|state| {
            state.clock += 1;
            let clock = state.clock;
            state.entries.get_mut(key).map(|entry| {
                entry.used = clock;
                (entry.blocks.clone(), entry.shared)
            })
        })?
    }
}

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

/// Write `bytes` to `path`, owner-only on Unix: reasoning text is session content.
fn write_private(path: &std::path::Path, bytes: &[u8], append: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    if append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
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
        store.with(|state| state.entries.remove(key));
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
    fn a_full_store_drops_what_was_not_sent_for_the_longest() {
        let mut state = State::default();
        let block = |n: usize| vec![json!("x".repeat(MAX_BYTES / 10 + n))];
        for n in 0..9 {
            state.put(n.to_string(), block(n), false);
        }
        state.clock += 1;
        state.entries.get_mut("0").expect("first").used = state.clock;
        state.put("9".into(), block(9), false);
        state.put("10".into(), block(10), false);
        assert!(state.bytes <= MAX_BYTES);
        assert!(state.entries.contains_key("0") && state.entries.contains_key("10"));
        assert!(!state.entries.contains_key("1"));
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
