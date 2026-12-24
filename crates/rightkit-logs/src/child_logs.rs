//! The logs a host keeps about a program it starts: its standard error in a rotating text file,
//! and event records appended off the calling thread.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ChildStderr;
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{capture_stderr, AsyncWriter, EventRecord, JsonlStore, Level, RotatingTextWriter};

/// A capped JSONL file of events, opened on the first record.
pub struct EventFile {
    name: &'static str,
    cap: u64,
    queue: usize,
    writer: OnceLock<Option<AsyncWriter>>,
}

impl EventFile {
    pub const fn new(name: &'static str, cap: u64, queue: usize) -> Self {
        Self {
            name,
            cap,
            queue,
            writer: OnceLock::new(),
        }
    }

    /// Appends an info event to the file in the folder `dir` names. A file that cannot be opened
    /// on the first record stays unwritten.
    pub fn info(&self, dir: impl FnOnce() -> Option<PathBuf>, event: &str, fields: &[(&str, i64)]) {
        let writer = self.writer.get_or_init(|| {
            let dir = dir()?;
            fs::create_dir_all(&dir).ok()?;
            let store = JsonlStore::new(dir.join(self.name), self.cap);
            AsyncWriter::spawn(Arc::new(store), self.queue).ok()
        });
        if let Some(writer) = writer {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as i64);
            let mut line = EventRecord::new(now, Level::Info, event);
            for (name, value) in fields {
                line = line.with_field(*name, serde_json::Value::from(*value));
            }
            let _ = writer.append(line);
        }
    }
}

/// What copies a child's standard error into the rotating file `name` in `dir`; `None` when the
/// folder cannot be made. `failed` hears a capture that ended in an error.
pub fn stderr_sink(
    dir: &Path,
    name: &str,
    cap: u64,
    generations: u32,
    failed: fn(&io::Error),
) -> Option<Box<dyn FnOnce(ChildStderr)>> {
    fs::create_dir_all(dir).ok()?;
    let log = Arc::new(RotatingTextWriter::new(dir.join(name), cap).with_generations(generations));
    Some(Box::new(move |stderr| {
        if let Err(error) = capture_stderr(stderr, log, "") {
            failed(&error);
        }
    }))
}
