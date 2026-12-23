//! What was already announced, kept across restarts: the reset time a spent limit was raised
//! for, and the level each drive last reached. The caller reads and writes the file.

use std::collections::BTreeMap;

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
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Memory(RefCell<Levels>);

    impl LevelStore for Memory {
        fn stored(&self, key: &str) -> Option<u64> {
            self.0.borrow().get(key)
        }

        fn store(&self, key: &str, value: u64) {
            self.0.borrow_mut().set(key, value);
        }
    }

    #[test]
    fn the_file_round_trips() {
        let mut levels = Levels::default();
        assert!(levels.set("a", 3));
        assert!(!levels.set("a", 3));
        assert_eq!(Levels::parse(&levels.format()), levels);
        assert_eq!(Levels::parse("nonsense"), Levels::default());
    }

    #[test]
    fn a_level_is_announced_once_until_it_falls() {
        let store = Memory::default();
        let mut rise = LevelRise::default();
        assert_eq!(rise.pass(&store).rise("c", 1), None);
        assert_eq!(rise.pass(&store).rise("c", 2), Some(2));
        assert_eq!(rise.pass(&store).rise("c", 2), None);
        assert_eq!(rise.pass(&store).rise("c", 0), None);
        assert_eq!(rise.pass(&store).rise("c", 1), Some(1));
    }
}
