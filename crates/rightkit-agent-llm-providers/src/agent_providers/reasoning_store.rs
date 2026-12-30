//! Native reasoning blocks (signed thinking, encrypted reasoning items) kept for replay.
//!
//! The normalized transcript carries only plain reasoning text, so a provider's signed or
//! encrypted blocks are looked up again by key when the next request is built. Entries live in
//! memory. A host that stores its sessions keeps each reply's blocks with the reply
//! (`native_of`) and puts them back on resume (`restore`). When the host sets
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
    /// Names the store in what `native_of` gives out, and its file.
    #[doc(hidden)]
    pub name: &'static str,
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

    /// Drop what is held under `key`.
    #[doc(hidden)]
    pub fn forget(&self, key: &str) {
        self.with(|state| state.entries.remove(key));
    }

    /// The blocks given last under `key`, and whether another reply was given the same key.
    #[doc(hidden)]
    pub fn latest(&self, key: &str) -> Option<(Vec<Value>, bool)> {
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
}
