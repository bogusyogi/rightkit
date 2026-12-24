//! What was already announced, kept across restarts: the reset time a spent limit was raised
//! for, and the level each drive last reached. The caller names the file.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A reset time this close to the announced one is the same limit.
const SAME_RESET_SECONDS: u64 = 120;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Levels(BTreeMap<String, u64>);

impl Levels {
    /// Reads `{"levels":{key: whole number}}`; anything else is empty.
    pub fn parse(text: &str) -> Self {
        let Some(root) = crate::sessions::parse_bounded(text.as_bytes(), text.len()) else {
            return Self::default();
        };
        let Some(members) = root.get("levels").and_then(|v| v.as_object()) else {
            return Self::default();
        };
        Self(
            members
                .iter()
                .filter_map(|(key, value)| {
                    let number = value.as_f64().filter(|n| *n >= 0.0 && n.fract() == 0.0)?;
                    Some((key.clone(), number as u64))
                })
                .collect(),
        )
    }

    /// The text [`Levels::parse`] reads.
    pub fn format(&self) -> String {
        let mut text = serde_json::json!({ "levels": self.0 }).to_string();
        text.push('\n');
        text
    }

    pub fn get(&self, key: &str) -> Option<u64> {
        self.0.get(key).copied()
    }

    /// Returns whether the value changed, so the file needs writing.
    pub fn set(&mut self, key: &str, value: u64) -> bool {
        self.0.insert(key.to_string(), value) != Some(value)
    }
}

/// Whether the limit under `key` was already raised for this reset; records it when not.
/// `set` stores a value. A limit with no reset time is never remembered.
pub fn already_raised(stored: Option<u64>, resets_at: Option<u64>, set: impl FnOnce(u64)) -> bool {
    let Some(resets_at) = resets_at else {
        return false;
    };
    if stored.is_some_and(|raised| raised.abs_diff(resets_at) <= SAME_RESET_SECONDS) {
        return true;
    }
    set(resets_at);
    false
}

/// [`Levels`] kept in a file, read at first use and written when a value changes.
pub struct FileLevels {
    /// The file, or `None` to keep the levels in memory only.
    path: fn() -> Option<PathBuf>,
    not_written: fn(&rightkit_fs::FsError),
    levels: Mutex<Option<Levels>>,
}

impl FileLevels {
    pub const fn new(
        path: fn() -> Option<PathBuf>,
        not_written: fn(&rightkit_fs::FsError),
    ) -> Self {
        Self {
            path,
            not_written,
            levels: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Levels>> {
        self.levels.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LevelStore for FileLevels {
    fn stored(&self, key: &str) -> Option<u64> {
        self.lock()
            .get_or_insert_with(|| {
                (self.path)()
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .map(|text| Levels::parse(&text))
                    .unwrap_or_default()
            })
            .get(key)
    }

    fn store(&self, key: &str, value: u64) {
        if self.stored(key) == Some(value) {
            return;
        }
        let failed = {
            let mut guard = self.lock();
            let levels = guard.get_or_insert_with(Levels::default);
            levels.set(key, value);
            (self.path)()
                .and_then(|path| rightkit_fs::atomic_write(&path, levels.format().as_bytes()).err())
        };
        if let Some(error) = failed {
            (self.not_written)(&error);
        }
    }
}

/// A drive that newly reads worse than before.
#[derive(Debug, PartialEq, Eq)]
pub enum DriveRise<'a> {
    Volume {
        /// Index into the volumes given.
        index: usize,
        /// The root without its trailing backslash.
        name: &'a str,
        full: bool,
        percent: u32,
    },
    /// A drive whose own health check warns.
    Health { name: &'a str },
}

/// While the hub's drive health check is on and the hub runs, the hub owns the health warnings
/// and the notch raises none.
pub fn drop_hub_owned_warnings<T>(
    warnings: &mut Vec<T>,
    hub_check_on: bool,
    hub_running: impl FnOnce() -> bool,
) {
    if !warnings.is_empty() && hub_check_on && hub_running() {
        warnings.clear();
    }
}

/// One pass over the volumes (root and used share) and the failing drives. A share of `full` or
/// more is full, of `filling` or more is filling.
pub fn drive_rises<'a>(
    rise: &mut LevelRise,
    store: &dyn LevelStore,
    volumes: &[(&'a str, f32)],
    failing: &'a [String],
    filling: f32,
    full: f32,
) -> Vec<DriveRise<'a>> {
    let mut out = Vec::new();
    let mut pass = rise.pass(store);
    for (index, &(root, fraction)) in volumes.iter().enumerate() {
        let level = if fraction >= full {
            2
        } else if fraction >= filling {
            1
        } else {
            0
        };
        let name = root.trim_end_matches('\\');
        if let Some(level) = pass.rise(&format!("volume|{name}"), level) {
            out.push(DriveRise::Volume {
                index,
                name,
                full: level >= 2,
                percent: (fraction * 100.0).round() as u32,
            });
        }
    }
    for name in failing {
        if pass.rise(&format!("smart|{name}"), 2).is_some() {
            out.push(DriveRise::Health { name });
        }
    }
    out
}

/// A drive's level as last seen: 0 fine, 1 filling, 2 full.
#[derive(Debug, Default)]
pub struct LevelRise {
    levels: BTreeMap<String, u8>,
    seeded: bool,
}

/// The stored levels [`LevelRise`] reads and writes.
pub trait LevelStore {
    fn stored(&self, key: &str) -> Option<u64>;
    fn store(&self, key: &str, value: u64);
}

/// One pass over everything watched: each [`LevelPass::rise`] names a thing still there.
pub struct LevelPass<'a> {
    rise: &'a mut LevelRise,
    store: &'a dyn LevelStore,
    seen: Vec<String>,
}

impl LevelRise {
    pub fn pass<'a>(&'a mut self, store: &'a dyn LevelStore) -> LevelPass<'a> {
        LevelPass {
            rise: self,
            store,
            seen: Vec::new(),
        }
    }
}

impl LevelPass<'_> {
    /// Returns `level` when it is higher than before. A first pass with nothing stored takes
    /// "filling" as already known. The level falls back only when the thing is fine again.
    pub fn rise(&mut self, key: &str, level: u8) -> Option<u8> {
        self.seen.push(key.to_string());
        let stored_key = format!("drive|{key}");
        let before = self.rise.levels.get(key).copied().unwrap_or_else(|| {
            self.store
                .stored(&stored_key)
                .map(|level| level as u8)
                .unwrap_or(if self.rise.seeded { 0 } else { 1 })
        });
        let kept = if level == 0 { 0 } else { level.max(before) };
        self.rise.levels.insert(key.to_string(), kept);
        self.store.store(&stored_key, u64::from(kept));
        (level > before).then_some(level)
    }
}

impl Drop for LevelPass<'_> {
    fn drop(&mut self) {
        let seen = std::mem::take(&mut self.seen);
        self.rise.levels.retain(|key, _| seen.contains(key));
        self.rise.seeded = true;
    }
}

#[cfg(test)]
mod hub_owned_tests {
    use super::drop_hub_owned_warnings;

    #[test]
    fn the_hub_owns_warnings_only_when_its_check_is_on_and_it_runs() {
        for (on, running, kept) in [(true, true, 0), (true, false, 1), (false, true, 1)] {
            let mut warnings = vec!["disk"];
            drop_hub_owned_warnings(&mut warnings, on, || running);
            assert_eq!(warnings.len(), kept);
        }
    }
}
