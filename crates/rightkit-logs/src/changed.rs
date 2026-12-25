use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

/// The last line kept under each key, so a repeated state is logged once.
#[derive(Default)]
pub struct ChangedLines {
    last: Mutex<BTreeMap<String, String>>,
}

impl ChangedLines {
    pub const fn new() -> Self {
        Self {
            last: Mutex::new(BTreeMap::new()),
        }
    }

    /// Writes `line` with `write` when it differs from the last one kept under `key`.
    pub fn log(&self, key: &str, line: &str, write: impl FnOnce(&str)) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.get(key).map(String::as_str) != Some(line) {
            write(line);
            last.insert(key.to_string(), line.to_string());
        }
    }
}
