//! Run history: the typed, durable record of Legion and Gate runs, read from their journals.
//!
//! It has a database file of its own, apart from the memory store and every rebuildable search
//! index, so ordinary memory search never reads it. Journals are only read, never changed or
//! removed. Rows and the read position of a journal file are committed in one transaction. A
//! record whose id is known with the same content is ignored; with other content, or as a second
//! start or end of a run, it is quarantined. Runs, problems and totals are worked out from the
//! stored records, so the order in which they arrived does not matter.

mod report;
mod view;

pub use report::{compare, summarize, CheckTime, DeviceSummary, ParityReport};
pub use view::{signature, Check, Devices, Row};

use rightkit_db::rusqlite::{self, params, Connection, OptionalExtension, Transaction};
use rightkit_fs::digest::sha256_bytes;
use serde::Deserialize;
use serde_json::Value;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS run_events(
 event_id TEXT PRIMARY KEY, digest TEXT NOT NULL, origin TEXT NOT NULL,
 run_id TEXT NOT NULL, phase TEXT NOT NULL, line TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS run_events_run ON run_events(origin, run_id, phase);
CREATE TABLE IF NOT EXISTS run_conflicts(
 event_id TEXT NOT NULL, digest TEXT NOT NULL, line TEXT NOT NULL,
 PRIMARY KEY(event_id, digest));
CREATE TABLE IF NOT EXISTS run_unread(
 journal TEXT NOT NULL, file TEXT NOT NULL, generation INTEGER NOT NULL, at INTEGER NOT NULL,
 why TEXT NOT NULL, PRIMARY KEY(journal, file, generation, at));
CREATE TABLE IF NOT EXISTS run_cursors(
 journal TEXT NOT NULL, file TEXT NOT NULL, generation INTEGER NOT NULL, size INTEGER NOT NULL,
 head TEXT NOT NULL, before TEXT NOT NULL, PRIMARY KEY(journal, file));
";

/// Version of the event record that is read.
const RECORD_VERSION: i64 = 1;
/// Most bytes of one file that one transaction takes.
const BATCH: u64 = 4 << 20;
const HEAD: usize = 256;
const BACK: u64 = 64;

/// Why the run history could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum RunHistoryError {
    #[error("run history database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("run history database: {0}")]
    Open(#[from] rightkit_db::DbError),
    #[error("run journal: {0}")]
    Io(#[from] std::io::Error),
    #[error("run history row: {0}")]
    Json(#[from] serde_json::Error),
}

/// What one import added.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    pub events: u64,
    pub duplicates: u64,
    pub quarantined: u64,
    pub unread: u64,
}

#[derive(Deserialize)]
pub(crate) struct Record {
    pub schema_version: i64,
    pub producer: String,
    pub producer_version: String,
    #[serde(default)]
    pub origin_id: String,
    pub event_id: String,
    pub kind: String,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub parent_run_id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub duration_ms: Option<f64>,
    #[serde(default)]
    pub outcome: String,
    pub evidence: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub gate_run_id: String,
    #[serde(default)]
    pub data: Value,
}

impl Record {
    fn usable(&self) -> bool {
        self.schema_version == RECORD_VERSION
            && ![&self.producer, &self.producer_version, &self.event_id]
                .iter()
                .any(|s| s.is_empty())
            && !self.kind.is_empty()
            && !(self.run_id.is_empty() && self.session_id.is_empty())
            && ["observed", "pattern", "inferred"].contains(&self.evidence.as_str())
            && (self.outcome.is_empty()
                || self.outcome == "unknown"
                || view::FINAL.contains(&self.outcome.as_str()))
    }

    fn phase(&self) -> &'static str {
        match self.kind.rsplit('.').next() {
            Some("started") => "start",
            Some("finished") => "end",
            Some("handed") => "handed",
            Some("handed-back") => "handed-back",
            _ => "other",
        }
    }
}

struct Cursor {
    generation: i64,
    size: u64,
    head: String,
    before: String,
}

/// The durable store of run records.
pub struct RunHistory {
    connection: Connection,
}

impl RunHistory {
    /// Opens or makes the database at `path`. It must not be a rebuildable index file.
    pub fn open(path: &Path) -> Result<Self, RunHistoryError> {
        let mut options = rightkit_db::DbOptions::new(path);
        options.durability = rightkit_db::DurabilityProfile::Full;
        let connection = options.open_writer()?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self { connection })
    }

    /// The journals under `home` that exist, with the names [`RunHistory::import`] takes. Legion
    /// writes `.legion/telemetry/journal`; Gate writes no event journal yet.
    pub fn default_journals(home: &Path) -> Vec<(&'static str, PathBuf)> {
        let legion = home.join(".legion").join("telemetry").join("journal");
        if legion.is_dir() {
            vec![("legion", legion)]
        } else {
            Vec::new()
        }
    }

    /// The reader's devices when every imported journal is this computer's own.
    pub fn this_device(&self) -> Result<Devices<'static>, RunHistoryError> {
        let mut statement = self
            .connection
            .prepare("SELECT DISTINCT origin FROM run_events")?;
        let local = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        Ok(Devices {
            local,
            ..Devices::default()
        })
    }

    /// Reads what is new in a journal folder (`<day>/<session>.ndjson`). `journal` is a stable
    /// name for the producer's journal, such as `legion` or `gate`.
    pub fn import(&mut self, journal: &str, dir: &Path) -> Result<Imported, RunHistoryError> {
        let mut total = Imported::default();
        for (name, path) in files(dir)? {
            while self.import_step(journal, &name, &path, &mut total)? {}
        }
        Ok(total)
    }

    /// One transaction of one file. True when the file has more.
    fn import_step(
        &mut self,
        journal: &str,
        name: &str,
        path: &Path,
        total: &mut Imported,
    ) -> Result<bool, RunHistoryError> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let tx = rightkit_db::write_txn(&mut self.connection)?;
        let was = tx
            .query_row(
                "SELECT generation, size, head, before FROM run_cursors
                 WHERE journal=?1 AND file=?2",
                [journal, name],
                |row| {
                    Ok(Cursor {
                        generation: row.get(0)?,
                        size: row.get::<_, i64>(1)? as u64,
                        head: row.get(2)?,
                        before: row.get(3)?,
                    })
                },
            )
            .optional()?;
        let length = file.metadata()?.len();
        let head = read_at(&mut file, 0, HEAD)?;
        let first = head
            .iter()
            .position(|b| !matches!(b, b'\r' | b'\n'))
            .map_or(&head[..0], |start| &head[start..]);
        let first_end = first.iter().position(|&b| b == b'\n');
        let fresh = was.as_ref().is_none_or(|c| c.size == 0);
        if first_end.is_none() && head.len() < HEAD && fresh {
            return Ok(false);
        }
        let digest = sha256_bytes(&first[..first_end.unwrap_or(first.len())]);
        let mut cursor = match was {
            Some(c)
                if c.head == digest
                    && length >= c.size
                    && before(&mut file, c.size)? == c.before =>
            {
                c
            }
            was => Cursor {
                generation: was.map_or(0, |c| c.generation) + 1,
                size: 0,
                head: digest,
                before: String::new(),
            },
        };
        let left = length - cursor.size;
        let mut raw = read_at(&mut file, cursor.size, left.min(BATCH) as usize)?;
        let Some(end) = raw.iter().rposition(|&b| b == b'\n') else {
            return Ok(false);
        };
        raw.truncate(end + 1);
        let mut offset = cursor.size;
        for line in raw.split_inclusive(|&b| b == b'\n') {
            let text = line.trim_ascii();
            if !text.is_empty() {
                if let Some(why) = take(&tx, text, total)? {
                    total.unread += tx.execute(
                        "INSERT OR IGNORE INTO run_unread VALUES(?1,?2,?3,?4,?5)",
                        params![journal, name, cursor.generation, offset as i64, why],
                    )? as u64;
                }
            }
            offset += line.len() as u64;
        }
        cursor.size = offset;
        cursor.before = before(&mut file, offset)?;
        tx.execute(
            "INSERT OR REPLACE INTO run_cursors VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                journal,
                name,
                cursor.generation,
                cursor.size as i64,
                cursor.head,
                cursor.before
            ],
        )?;
        tx.commit()?;
        Ok(left > BATCH)
    }
}

/// Stores one line, or says why it cannot be read.
fn take(
    tx: &Transaction<'_>,
    line: &[u8],
    total: &mut Imported,
) -> Result<Option<&'static str>, RunHistoryError> {
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        return Ok(Some("torn"));
    };
    if value["schema_version"].as_i64() > Some(RECORD_VERSION) {
        return Ok(Some("newer"));
    }
    let Ok(record) = Record::deserialize(&value) else {
        return Ok(Some("torn"));
    };
    if !record.usable() {
        return Ok(Some("torn"));
    }
    let digest = sha256_bytes(line);
    let known: Option<String> = tx
        .query_row(
            "SELECT digest FROM run_events WHERE event_id=?1",
            [&record.event_id],
            |row| row.get(0),
        )
        .optional()?;
    if known.as_ref() == Some(&digest) {
        total.duplicates += 1;
        return Ok(None);
    }
    let phase = record.phase();
    let taken = known.is_some()
        || (matches!(phase, "start" | "end")
            && !record.run_id.is_empty()
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run_events
                 WHERE origin=?1 AND run_id=?2 AND phase=?3)",
                params![record.origin_id, record.run_id, phase],
                |row| row.get(0),
            )?);
    let stored = redacted(value)?;
    if taken {
        total.quarantined += tx.execute(
            "INSERT OR IGNORE INTO run_conflicts VALUES(?1,?2,?3)",
            [&record.event_id, &digest, &stored],
        )? as u64;
    } else {
        tx.execute(
            "INSERT INTO run_events VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                record.event_id,
                digest,
                record.origin_id,
                record.run_id,
                phase,
                stored
            ],
        )?;
        total.events += 1;
    }
    Ok(None)
}

/// The record as it is kept: free text of checks loses what looks like a secret.
fn redacted(mut value: Value) -> Result<String, serde_json::Error> {
    fn scrub(value: &mut Value) {
        match value {
            Value::String(text) => {
                let found = rightkit_logs::secrets::find(text.as_bytes(), |_, _| true);
                if !found.is_empty() {
                    *text = rightkit_logs::secrets::replace(text, &found, true, |_| "[redacted]");
                }
            }
            Value::Array(all) => all.iter_mut().for_each(scrub),
            Value::Object(all) => all.values_mut().for_each(scrub),
            _ => {}
        }
    }
    if let Some(data) = value.get_mut("data") {
        scrub(data);
    }
    serde_json::to_string(&value)
}

fn read_at(file: &mut File, at: u64, most: usize) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at))?;
    let mut out = Vec::new();
    file.take(most as u64).read_to_end(&mut out)?;
    Ok(out)
}

/// A digest of the bytes just before a place in a file, empty at its start.
fn before(file: &mut File, at: u64) -> std::io::Result<String> {
    let back = at.min(BACK);
    if back == 0 {
        return Ok(String::new());
    }
    Ok(sha256_bytes(&read_at(file, at - back, back as usize)?))
}

/// The journal's files, oldest day first. Links are not followed.
fn files(dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let days = match std::fs::read_dir(dir) {
        Ok(days) => days,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut out = Vec::new();
    for day in days {
        let day = day?;
        if !day.file_type()?.is_dir() {
            continue;
        }
        let day_name = day.file_name().to_string_lossy().into_owned();
        for entry in std::fs::read_dir(day.path())? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_file() && name.ends_with(".ndjson") {
                out.push((format!("{day_name}/{name}"), entry.path()));
            }
        }
    }
    out.sort();
    Ok(out)
}
