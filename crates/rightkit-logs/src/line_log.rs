//! A size-capped JSONL log of free-text lines, each stored as one event's `message` field.

use std::path::PathBuf;

use crate::{EventRecord, JsonlStore, Level};

pub struct LineLog {
    store: JsonlStore,
    max_chars: usize,
    event: &'static str,
}

impl LineLog {
    pub fn new(
        path: impl Into<PathBuf>,
        max_file_bytes: u64,
        max_chars: usize,
        event: &'static str,
    ) -> Self {
        Self {
            store: JsonlStore::new(path, max_file_bytes),
            max_chars,
            event,
        }
    }

    /// Appends `line`, cut to the line cap. `with_id` adds a random `event_id`, for lines a
    /// reader must tell apart.
    pub fn append(&self, line: &str, with_id: bool) -> std::io::Result<()> {
        let message: String = line.chars().take(self.max_chars).collect();
        let mut record = EventRecord::new(crate::now_ms(), Level::Info, self.event)
            .with_field("message", serde_json::Value::String(message));
        if with_id {
            record = record.with_field(
                "event_id",
                serde_json::Value::String(crate::identity::random_uuid()),
            );
        }
        self.store.append(&record)
    }
}
