//! A JSONL event log the user can switch off. The switch is read through the host's callback and
//! cached for one second; turning it off leaves one marker line.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use serde_json::{Map, Value};

use crate::{now_ms, read_line_tail, EventRecord, JsonlStore, Level, LineCutoff};

const FLAG_FRESH_MS: i64 = 1_000;

pub struct SwitchLog {
    store: JsonlStore,
    switch: fn() -> bool,
    off_event: &'static str,
    read_ms: AtomicI64,
    on: AtomicBool,
}

impl SwitchLog {
    pub fn new(
        path: impl Into<PathBuf>,
        max_file_bytes: u64,
        older_files: u32,
        off_event: &'static str,
        switch: fn() -> bool,
    ) -> Self {
        Self {
            store: JsonlStore::new(path, max_file_bytes).with_generations(older_files),
            switch,
            off_event,
            read_ms: AtomicI64::new(0),
            on: AtomicBool::new(true),
        }
    }

    fn enabled(&self, now_ms: i64) -> bool {
        if !flag_stale(self.read_ms.load(Ordering::Relaxed), now_ms) {
            return self.on.load(Ordering::Relaxed);
        }
        self.read_switch(now_ms)
    }

    fn read_switch(&self, now_ms: i64) -> bool {
        let on = (self.switch)();
        if self.on.swap(on, Ordering::Relaxed) && !on {
            self.mark_off(now_ms);
        }
        self.read_ms.store(now_ms.max(1), Ordering::Relaxed);
        on
    }

    fn mark_off(&self, now_ms: i64) {
        let marked = self.tail_lines(4096).is_ok_and(|tail| {
            tail.lines()
                .last()
                .is_some_and(|line| line.contains(self.off_event))
        });
        if !marked {
            self.store
                .append_best_effort(&EventRecord::new(now_ms, Level::Info, self.off_event));
        }
    }

    /// Re-reads the switch now, instead of when the cached value goes stale.
    pub fn switch_changed(&self) {
        self.read_switch(now_ms());
    }

    /// Appends one event while the switch is on. Fields that are not an object are dropped.
    pub fn write(&self, level: Level, event: &str, fields: Value) {
        let now_ms = now_ms();
        if !self.enabled(now_ms) {
            return;
        }
        let mut record = EventRecord::new(now_ms, level, event);
        let object: Map<String, Value> = match fields {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        for (key, value) in object {
            record = record.with_field(key, value);
        }
        self.store.append_best_effort(&record);
    }

    /// The last whole lines within `max_bytes`; empty when there is no log yet.
    pub fn tail_lines(&self, max_bytes: u64) -> std::io::Result<String> {
        let file = match std::fs::File::open(self.store.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
            Err(error) => return Err(error),
        };
        let tail = read_line_tail(file, max_bytes, LineCutoff::KeepAligned)?;
        Ok(String::from_utf8_lossy(&tail.bytes).into_owned())
    }

    pub fn clear(&self) -> std::io::Result<()> {
        self.store.clear()
    }

    /// The line a process leaves as it stops, with why and which process.
    pub fn stopping(&self, event: &str, reason: &str) {
        self.write(
            Level::Info,
            event,
            serde_json::json!({ "reason": reason, "pid": std::process::id() }),
        );
    }
}

fn flag_stale(read_ms: i64, now_ms: i64) -> bool {
    read_ms == 0 || now_ms < read_ms || now_ms - read_ms >= FLAG_FRESH_MS
}
