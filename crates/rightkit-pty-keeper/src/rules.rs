use std::collections::{BTreeMap, VecDeque};
use std::fmt;

/// Most sessions kept at once.
pub const MAX_SESSIONS: usize = 8;
/// Most output kept per session; the oldest bytes are dropped.
pub const SCROLLBACK: usize = 512 * 1024;

/// Why a request was not carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Off,
    Exists,
    Missing,
    Full,
    BadName,
    BadRequest,
    Failed,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "the terminal is not allowed on this computer",
            Self::Exists => "a session with that name already exists",
            Self::Missing => "no such session",
            Self::Full => "too many sessions; close one first",
            Self::BadName => "session names are 1 to 64 letters, digits, '_' or '-'",
            Self::BadRequest => "bad request",
            Self::Failed => "the shell could not be started",
        })
    }
}

/// The named sessions. Only `add` creates one; `get` never does.
pub struct Table<T>(BTreeMap<String, T>);

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

fn plain(name: &str) -> bool {
    let allowed = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
    (1..=64).contains(&name.len()) && !name.starts_with('-') && name.bytes().all(allowed)
}

impl<T> Table<T> {
    /// Adds what `start` makes under a new name. `start` runs only if the name may be added.
    pub fn add(
        &mut self,
        name: &str,
        start: impl FnOnce() -> Result<T, Refusal>,
    ) -> Result<&mut T, Refusal> {
        if !plain(name) {
            return Err(Refusal::BadName);
        }
        if self.0.contains_key(name) {
            return Err(Refusal::Exists);
        }
        if self.0.len() >= MAX_SESSIONS {
            return Err(Refusal::Full);
        }
        Ok(self.0.entry(name.to_owned()).or_insert(start()?))
    }

    /// The existing session of that name.
    pub fn get(&mut self, name: &str) -> Result<&mut T, Refusal> {
        self.0.get_mut(name).ok_or(Refusal::Missing)
    }

    pub fn remove(&mut self, name: &str) -> Option<T> {
        self.0.remove(name)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}

/// The newest [`SCROLLBACK`] bytes of a session's output.
#[derive(Default)]
pub struct Scrollback(VecDeque<u8>);

impl Scrollback {
    pub fn push(&mut self, bytes: &[u8]) {
        let bytes = &bytes[bytes.len().saturating_sub(SCROLLBACK)..];
        let over = (self.0.len() + bytes.len()).saturating_sub(SCROLLBACK);
        self.0.drain(..over);
        self.0.extend(bytes);
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.0.iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_never_creates_and_new_never_replaces() {
        let mut table = Table::default();
        assert_eq!(table.get("work"), Err(Refusal::Missing));
        assert!(table.names().is_empty());
        table.add("work", || Ok(1)).unwrap();
        assert_eq!(table.add("work", || Ok(2)), Err(Refusal::Exists));
        assert_eq!(table.get("work"), Ok(&mut 1));
        for n in 1..MAX_SESSIONS {
            table.add(&format!("s{n}"), || Ok(0)).unwrap();
        }
        assert_eq!(table.add("more", || Ok(0)), Err(Refusal::Full));
    }

    #[test]
    fn scrollback_keeps_only_the_newest_bytes() {
        let mut back = Scrollback::default();
        back.push(&vec![b'a'; SCROLLBACK]);
        back.push(b"end");
        let kept = back.snapshot();
        assert_eq!(kept.len(), SCROLLBACK);
        assert!(kept.ends_with(b"aend"));
    }
}
