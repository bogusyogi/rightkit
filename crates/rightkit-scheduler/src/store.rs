//! The schedules file of a workspace: a JSON object of schedule records by id. The `schedule_cron`
//! tool and the daemon both write it, and an older build may share it with a newer one, so there is
//! one way to change it: [`ScheduleStore::update`] holds a lock across the read, the change and the
//! write, and a record keeps every field this build does not know.

use crate::model::{ScheduleEntry, ScheduleSpec};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a writer waits for another one.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// The records as stored, by schedule id.
pub type ScheduleRecords = Map<String, Value>;

/// Why the schedules file could not be used. The file is as it was in every case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleStoreError {
    /// It is there and could not be read.
    Read(String),
    /// Its content is not a set of schedule records.
    Invalid(String),
    /// Another writer held it too long.
    Locked(String),
    /// The new content could not be written.
    Write(String),
}

impl std::fmt::Display for ScheduleStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (what, detail) = match self {
            Self::Read(detail) => ("failed to read schedules", detail),
            Self::Invalid(detail) => ("invalid schedules", detail),
            Self::Locked(detail) => ("schedules are in use", detail),
            Self::Write(detail) => ("failed to write schedules", detail),
        };
        write!(f, "{what} {detail}")
    }
}

impl std::error::Error for ScheduleStoreError {}

impl From<ScheduleStoreError> for String {
    fn from(error: ScheduleStoreError) -> Self {
        error.to_string()
    }
}

/// One workspace's schedules file.
pub struct ScheduleStore {
    path: PathBuf,
}

impl ScheduleStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the workspace has a schedules file. [`update`](Self::update) makes its directory,
    /// so a caller that only changes what is there asks first.
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// Every record as stored; none when there is no file.
    pub fn records(&self) -> Result<ScheduleRecords, ScheduleStoreError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ScheduleRecords::new())
            }
            Err(error) => return Err(ScheduleStoreError::Read(self.detail(&error))),
        };
        serde_json::from_str(&text)
            .map_err(|error| ScheduleStoreError::Invalid(self.detail(&error)))
    }

    /// Every schedule, typed.
    pub fn entries(&self) -> Result<HashMap<String, ScheduleEntry>, ScheduleStoreError> {
        self.records()?
            .into_iter()
            .map(|(id, record)| match serde_json::from_value(record) {
                Ok(entry) => Ok((id, entry)),
                Err(error) => Err(ScheduleStoreError::Invalid(
                    self.detail(&format!("schedule '{id}': {error}")),
                )),
            })
            .collect()
    }

    /// Change the records under the lock. The outer error is the store's, the inner one is
    /// `change`'s own; after either nothing is written.
    pub fn update<T, E>(
        &self,
        change: impl FnOnce(&mut ScheduleRecords) -> Result<T, E>,
    ) -> Result<Result<T, E>, ScheduleStoreError> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|error| ScheduleStoreError::Write(self.detail(&error)))?;
        }
        let mut lock = self.path.as_os_str().to_os_string();
        lock.push(".lock");
        let mut options = rightkit_fs::LockOptions::wait(LOCK_WAIT).labeled("schedules");
        // It is held for one small file's read and write, so a short poll is cheap.
        options.poll = Duration::from_millis(10);
        let _held = rightkit_fs::FileLock::acquire(Path::new(&lock), &options)
            .map_err(|error| ScheduleStoreError::Locked(self.detail(&error)))?;
        let mut records = self.records()?;
        let before = records.clone();
        let value = match change(&mut records) {
            Ok(value) => value,
            Err(error) => return Ok(Err(error)),
        };
        if records != before {
            self.write(&records)?;
        }
        Ok(Ok(value))
    }

    fn write(&self, records: &ScheduleRecords) -> Result<(), ScheduleStoreError> {
        let text = serde_json::to_string_pretty(records)
            .map_err(|error| ScheduleStoreError::Write(self.detail(&error)))?;
        rightkit_fs::atomic_write_with(&self.path, rightkit_fs::AtomicOptions::default(), |file| {
            std::io::Write::write_all(file, text.as_bytes())
        })
        .map_err(|error| ScheduleStoreError::Write(self.detail(&error)))
    }

    fn detail(&self, error: &dyn std::fmt::Display) -> String {
        format!("'{}': {error}", self.path.display())
    }
}

/// The typed part of a stored record.
pub fn entry_of(record: &Value) -> Result<ScheduleEntry, String> {
    serde_json::from_value(record.clone()).map_err(|error| error.to_string())
}

/// Store `entry` in `record`: only the fields that differ are written, and fields this build does
/// not know stay. A changed expression or time zone also changes the record's `trigger`, which the
/// runner reads first.
pub fn set_entry(record: &mut Value, entry: &ScheduleEntry) {
    let old = entry_of(record).ok();
    let known = |entry: &ScheduleEntry| match serde_json::to_value(entry) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    };
    let before = old.as_ref().map(known).unwrap_or_default();
    let after = known(entry);
    if !record.is_object() {
        *record = Value::Object(Map::new());
    }
    let Some(fields) = record.as_object_mut() else {
        return;
    };
    for name in before.keys() {
        if !after.contains_key(name) {
            fields.remove(name);
        }
    }
    for (name, value) in after {
        if before.get(&name) != Some(&value) {
            fields.insert(name, value);
        }
    }
    let moved =
        old.is_some_and(|old| old.cron_expr != entry.cron_expr || old.time_zone != entry.time_zone);
    if moved && fields.contains_key("trigger") {
        let trigger = ScheduleSpec::from_legacy(&entry.cron_expr, &entry.time_zone)
            .ok()
            .and_then(|spec| serde_json::to_value(spec).ok());
        match trigger {
            Some(trigger) => fields.insert("trigger".into(), trigger),
            None => fields.remove("trigger"),
        };
    }
}

/// Pause or resume a stored record: the entry's own switch and the one of its lifecycle, since
/// either of them holds the schedule.
pub fn set_paused(record: &mut Value, paused: bool) {
    if let Some(fields) = record.as_object_mut() {
        fields.insert("paused".into(), paused.into());
        if let Some(lifecycle) = fields.get_mut("lifecycle").and_then(Value::as_object_mut) {
            lifecycle.insert("paused".into(), paused.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store_with(content: &str) -> (tempfile::TempDir, ScheduleStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ScheduleStore::new(dir.path().join("state").join("schedules.json"));
        std::fs::create_dir_all(store.path().parent().expect("dir")).expect("state dir");
        std::fs::write(store.path(), content).expect("schedules");
        (dir, store)
    }

    fn bot() -> Value {
        json!({
            "id": "bot-1", "cron_expr": "0 9 * * *", "prompt": "p", "time_zone": "UTC",
            "skills": [], "delivery": [{"kind": "webhook", "target": "t", "fromTomorrow": 1}],
            "botProfile": {"id": "b", "enabled": true},
            "trigger": {"kind": "cron", "expression": "0 9 * * *", "time_zone": "UTC"},
            "lifecycle": {"paused": true, "overlap": "skip", "misfire": "skip", "retryLimit": 2},
            "fromTomorrow": {"a": [1, 2]}
        })
    }

    #[test]
    fn changing_one_schedule_leaves_the_others_as_they_were() {
        let (_dir, store) = store_with(&json!({"bot-1": bot(), "odd": {"id": 7}}).to_string());
        store
            .update(|records| {
                records.insert("new".into(), json!({"id": "new"}));
                Ok::<(), String>(())
            })
            .expect("store")
            .expect("change");
        let records = store.records().expect("records");
        assert_eq!(records["bot-1"], bot());
        assert_eq!(records["odd"], json!({"id": 7}));
        assert_eq!(records.len(), 3);
    }

    #[test]
    fn a_file_that_does_not_parse_is_reported_and_left_alone() {
        let (_dir, store) = store_with("{\"bot-1\": ");
        let result = store.update(|records| {
            records.clear();
            Ok::<(), String>(())
        });
        assert!(matches!(result, Err(ScheduleStoreError::Invalid(_))));
        assert_eq!(
            std::fs::read_to_string(store.path()).expect("file"),
            "{\"bot-1\": "
        );
    }

    #[test]
    fn a_refused_change_writes_nothing() {
        let (_dir, store) = store_with(&json!({"bot-1": bot()}).to_string());
        let before = std::fs::read(store.path()).expect("file");
        let result = store.update(|records| {
            records.clear();
            Err::<(), _>("no")
        });
        assert_eq!(result, Ok(Err("no")));
        assert_eq!(std::fs::read(store.path()).expect("file"), before);
    }

    #[test]
    fn an_edited_record_keeps_what_this_build_does_not_know() {
        let mut record = bot();
        let mut entry = entry_of(&record).expect("entry");
        entry.prompt = "q".into();
        entry.max_runtime_seconds = Some(5);
        set_entry(&mut record, &entry);
        let mut expected = bot();
        expected["prompt"] = "q".into();
        expected["max_runtime_seconds"] = 5.into();
        assert_eq!(record, expected);
        entry.max_runtime_seconds = None;
        set_entry(&mut record, &entry);
        expected
            .as_object_mut()
            .expect("record")
            .remove("max_runtime_seconds");
        assert_eq!(record, expected);
    }

    #[test]
    fn a_new_expression_reaches_the_trigger_the_runner_reads() {
        let mut record = bot();
        let mut entry = entry_of(&record).expect("entry");
        entry.cron_expr = "30 7 * * *".into();
        set_entry(&mut record, &entry);
        assert_eq!(record["trigger"]["expression"], "30 7 * * *");
        assert_eq!(record["trigger"]["time_zone"], "UTC");
    }

    #[test]
    fn a_new_time_zone_keeps_an_interval_without_a_start() {
        let mut record = bot();
        record["cron_expr"] = "interval:300:".into();
        record["trigger"] =
            json!({"kind": "interval", "every_seconds": 300, "start_unix_ms": null});
        let trigger = record["trigger"].clone();
        let mut entry = entry_of(&record).expect("entry");
        entry.time_zone = "Asia/Kolkata".into();
        set_entry(&mut record, &entry);
        assert_eq!(record["time_zone"], "Asia/Kolkata");
        assert_eq!(record["trigger"], trigger);
    }

    #[test]
    fn resume_opens_both_switches() {
        let mut record = bot();
        set_paused(&mut record, false);
        assert_eq!(record["paused"], false);
        assert_eq!(record["lifecycle"]["paused"], false);
        assert_eq!(record["lifecycle"]["retryLimit"], 2);
    }

    #[test]
    fn writers_at_the_same_time_lose_nothing() {
        let (_dir, store) = store_with("{}");
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let store = &store;
                scope.spawn(move || {
                    for turn in 0..10 {
                        store
                            .update(|records| {
                                records.insert(format!("{writer}-{turn}"), json!({}));
                                Ok::<(), String>(())
                            })
                            .expect("store")
                            .expect("change");
                    }
                });
            }
        });
        assert_eq!(store.records().expect("records").len(), 40);
    }
}
