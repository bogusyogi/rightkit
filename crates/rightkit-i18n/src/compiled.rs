//! Translation tables compiled into a native host: which of its languages the system asks for,
//! the one a person picked, and the lookup.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The id of `ids` for a system locale name such as `zh-TW`: the one of the same primary
/// language, and for Chinese the one of the name's script. `None` when the host has none.
pub fn system_tag<'a>(name: &str, ids: &[&'a str]) -> Option<&'a str> {
    let lower = name.to_ascii_lowercase();
    let (primary, rest) = lower.split_once('-').unwrap_or((lower.as_str(), ""));
    if primary == "zh" {
        let traditional = rest.contains("hant")
            || ["tw", "hk", "mo"]
                .iter()
                .any(|region| rest.starts_with(region));
        let script = if traditional { "zh-hant" } else { "zh-hans" };
        if let Some(id) = ids
            .iter()
            .copied()
            .find(|id| id.eq_ignore_ascii_case(script))
        {
            return Some(id);
        }
    }
    ids.iter().copied().find(|id| {
        id.split('-')
            .next()
            .is_some_and(|own| own.eq_ignore_ascii_case(primary))
    })
}

/// `key`'s text in `column` of a `table` sorted by key; the key itself without a column, without
/// the key, or where its text is empty.
pub fn lookup<'k, const N: usize>(
    table: &[(&'static str, [&'static str; N])],
    column: Option<usize>,
    key: &'k str,
) -> &'k str {
    column
        .and_then(|column| {
            let found = table.binary_search_by(|entry| entry.0.cmp(key)).ok()?;
            table[found].1.get(column).copied()
        })
        .filter(|text| !text.is_empty())
        .unwrap_or(key)
}

/// The language a person picked from the host's list, whose first entry follows the system.
/// The system is asked once.
pub struct Picked<L: 'static> {
    all: &'static [L],
    index: AtomicUsize,
    system: OnceLock<L>,
}

impl<L: Copy + PartialEq + 'static> Picked<L> {
    pub const fn new(all: &'static [L]) -> Self {
        Picked {
            all,
            index: AtomicUsize::new(0),
            system: OnceLock::new(),
        }
    }

    /// Picks `language`; one the list lacks follows the system.
    pub fn set(&self, language: L) {
        let index = self.all.iter().position(|one| *one == language);
        self.index.store(index.unwrap_or(0), Ordering::Relaxed);
    }

    /// The picked language, or what `system` answers while following it.
    pub fn current(&self, system: impl FnOnce() -> L) -> L {
        match self.index.load(Ordering::Relaxed) {
            0 => *self.system.get_or_init(system),
            index => self.all[index],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 5] = ["system", "en", "pt-BR", "zh-Hans", "zh-Hant"];

    #[test]
    fn a_system_locale_picks_by_language_and_chinese_by_script() {
        let tag = |name| system_tag(name, &IDS);
        assert_eq!(tag("pt-PT"), Some("pt-BR"));
        assert_eq!(tag("zh-CN"), Some("zh-Hans"));
        assert_eq!(tag("zh-TW"), Some("zh-Hant"));
        assert_eq!(tag("zh-Hant-SG"), Some("zh-Hant"));
        assert_eq!(tag("ar-EG"), None);
        assert_eq!(tag(""), None);
    }

    #[test]
    fn a_key_stands_in_for_text_that_is_not_there() {
        let table = [("a", ["un", ""]), ("b", ["deux", "zwei"])];
        assert_eq!(lookup(&table, Some(1), "b"), "zwei");
        assert_eq!(lookup(&table, Some(1), "a"), "a");
        assert_eq!(lookup(&table, Some(0), "c"), "c");
        assert_eq!(lookup(&table, None, "a"), "a");
    }

    #[test]
    fn the_system_is_followed_until_one_is_picked() {
        static PICKED: Picked<u8> = Picked::new(&[0, 1, 2]);
        assert_eq!(PICKED.current(|| 2), 2);
        assert_eq!(PICKED.current(|| 1), 2);
        PICKED.set(1);
        assert_eq!(PICKED.current(|| 2), 1);
        PICKED.set(9);
        assert_eq!(PICKED.current(|| 1), 2);
    }
}
