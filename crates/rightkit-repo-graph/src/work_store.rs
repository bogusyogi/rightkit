//! The durable work store: a second SQLite file beside the graph that no upgrade or rollback wipes.
//!
//! It holds what cannot be recomputed: per-change baselines, conditions, waivers, the typed event
//! journal, per-subscriber cursors and the event ids each consumer has shown. Tables are only ever
//! created if missing and only gain columns. The store records the oldest reader that may pass
//! work against it, and a build older than that refuses to pass or to write.

use std::path::Path;

use rightkit_db::rusqlite::{params, Connection, OptionalExtension};
use rightkit_db::DbOptions;
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::change_baseline::{ChangeBaseline, ChangeRecord};
use crate::delivery_event::{DeliveryEvent, JournalEntry};
use crate::work_condition::{
    pass_verdict, CloseEvidence, Condition, ConditionStatus, PassVerdict, ReaderGate, Waiver,
    CONDITION_FORMAT, MIN_READER_FORMAT,
};

pub const WAIVER_AUTHORITY: &str = "rightkit";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS changes(
    change_id TEXT PRIMARY KEY, repository TEXT NOT NULL, work_id TEXT NOT NULL,
    at_ms INTEGER NOT NULL, body TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS changes_by_repository ON changes(repository, at_ms);
CREATE TABLE IF NOT EXISTS baselines(
    change_id TEXT PRIMARY KEY, repository TEXT NOT NULL, work_id TEXT NOT NULL,
    taken_at_ms INTEGER NOT NULL, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS conditions(
    condition_id TEXT PRIMARY KEY, work_id TEXT NOT NULL, repository TEXT NOT NULL,
    fingerprint TEXT NOT NULL, status TEXT NOT NULL, format INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL, body TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS conditions_by_work ON conditions(work_id, status);
CREATE TABLE IF NOT EXISTS waivers(
    waiver_id TEXT PRIMARY KEY, condition_id TEXT NOT NULL, at_ms INTEGER NOT NULL,
    body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS journal(
    seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE,
    repository TEXT NOT NULL, kind TEXT NOT NULL, at_ms INTEGER NOT NULL, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS cursors(
    subscriber TEXT PRIMARY KEY, seq INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS shown(
    subscriber TEXT NOT NULL, event_id TEXT NOT NULL, epoch INTEGER NOT NULL,
    shown_at_ms INTEGER NOT NULL, PRIMARY KEY(subscriber, event_id));
";

#[derive(Debug, thiserror::Error)]
pub enum WorkStoreError {
    #[error("work store database: {0}")]
    Db(#[from] rightkit_db::DbError),
    #[error("work store sql: {0}")]
    Sql(#[from] rightkit_db::rusqlite::Error),
    #[error("work store record: {0}")]
    Json(#[from] serde_json::Error),
    #[error("work store file: {0}")]
    Io(#[from] std::io::Error),
    #[error("work store needs reader format {required}, this build reads {have}")]
    ReaderRefused { required: u32, have: u32 },
    #[error("a waiver is granted by rightkit only")]
    WaiverRefused,
    #[error("no condition {0}")]
    NoCondition(String),
}

pub type Result<T> = std::result::Result<T, WorkStoreError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendOutcome {
    pub seq: u64,
    pub duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionRead {
    pub readable: Vec<Condition>,
    pub unreadable: usize,
}

pub struct WorkStore {
    conn: Connection,
    gate: ReaderGate,
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn decode<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

impl WorkStore {
    /// Opens or creates the store. A store that needs a newer reader opens, but refuses every write
    /// and every pass.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = DbOptions::new(path).open_writer()?;
        conn.execute_batch(SCHEMA)?;
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_reader'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let stored = stored
            .and_then(|text| text.parse::<u32>().ok())
            .unwrap_or(0);
        let gate = ReaderGate::check(stored, CONDITION_FORMAT);
        if gate == ReaderGate::Ready && stored < MIN_READER_FORMAT {
            conn.execute(
                "INSERT INTO meta(key, value) VALUES('min_reader', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![MIN_READER_FORMAT.to_string()],
            )?;
        }
        Ok(Self { conn, gate })
    }

    pub fn reader_gate(&self) -> &ReaderGate {
        &self.gate
    }

    fn writable(&self) -> Result<()> {
        match &self.gate {
            ReaderGate::Ready => Ok(()),
            ReaderGate::Refuse { required, have } => Err(WorkStoreError::ReaderRefused {
                required: *required,
                have: *have,
            }),
        }
    }

    pub fn record_change(&self, record: &ChangeRecord, baseline: &ChangeBaseline) -> Result<()> {
        self.writable()?;
        let tx = rightkit_db::write_txn_unchecked(&self.conn)?;
        tx.execute(
            "INSERT OR REPLACE INTO changes(change_id, repository, work_id, at_ms, body)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                record.change_id,
                record.repository,
                record.work_id,
                signed(record.at_ms),
                encode(record)?
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO baselines(change_id, repository, work_id, taken_at_ms, body)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                baseline.change_id,
                baseline.repository,
                baseline.work_id,
                signed(baseline.taken_at_ms),
                encode(baseline)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn change(&self, change_id: &str) -> Result<Option<(ChangeRecord, ChangeBaseline)>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT c.body, b.body FROM changes c JOIN baselines b ON b.change_id = c.change_id
                 WHERE c.change_id = ?1",
                params![change_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(change, baseline)| Some((decode(&change)?, decode(&baseline)?))))
    }

    /// The changes of one repository made at or after `since_ms`, oldest first, with their baselines.
    pub fn window(
        &self,
        repository: &str,
        since_ms: u64,
    ) -> Result<Vec<(ChangeRecord, ChangeBaseline)>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT c.body, b.body FROM changes c JOIN baselines b ON b.change_id = c.change_id
             WHERE c.repository = ?1 AND c.at_ms >= ?2 ORDER BY c.at_ms, c.change_id",
        )?;
        let rows = statement.query_map(params![repository, signed(since_ms)], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (change, baseline) = row?;
            if let (Some(change), Some(baseline)) = (decode(&change), decode(&baseline)) {
                out.push((change, baseline));
            }
        }
        Ok(out)
    }

    /// Stores a condition. A recurrence reopens a resolved or reverted condition; a waived one stays waived.
    pub fn upsert_condition(&self, condition: &Condition) -> Result<()> {
        self.writable()?;
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT status FROM conditions WHERE condition_id = ?1",
                params![condition.condition_id],
                |row| row.get(0),
            )
            .optional()?;
        if condition.is_open() && existing.as_deref() == Some(ConditionStatus::Waived.as_str()) {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO conditions(condition_id, work_id, repository, fingerprint, status, format,
                                    updated_at_ms, body)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(condition_id) DO UPDATE SET status = excluded.status,
                format = excluded.format, updated_at_ms = excluded.updated_at_ms,
                body = excluded.body",
            params![
                condition.condition_id,
                condition.work_id,
                condition.repository,
                condition.fingerprint,
                condition.status.as_str(),
                condition.format,
                signed(condition.closed_at_ms.unwrap_or(condition.opened_at_ms)),
                encode(condition)?
            ],
        )?;
        Ok(())
    }

    fn read_conditions(&self, sql: &str, key: &str) -> Result<ConditionRead> {
        let mut statement = self.conn.prepare_cached(sql)?;
        let rows = statement.query_map(params![key], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut readable = Vec::new();
        let mut unreadable = 0;
        for row in rows {
            let (format, body) = row?;
            match decode::<Condition>(&body) {
                Some(condition) if format <= CONDITION_FORMAT => readable.push(condition),
                _ => unreadable += 1,
            }
        }
        Ok(ConditionRead {
            readable,
            unreadable,
        })
    }

    pub fn conditions_for_work(&self, work_id: &str) -> Result<ConditionRead> {
        self.read_conditions(
            "SELECT format, body FROM conditions WHERE work_id = ?1 ORDER BY updated_at_ms",
            work_id,
        )
    }

    pub fn open_conditions(&self, repository: &str) -> Result<ConditionRead> {
        self.read_conditions(
            "SELECT format, body FROM conditions WHERE repository = ?1 AND status = 'open'
             ORDER BY updated_at_ms",
            repository,
        )
    }

    pub fn has_open_condition(&self, work_id: &str, fingerprint: &str) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM conditions WHERE work_id = ?1 AND fingerprint = ?2
                 AND status = 'open'",
                params![work_id, fingerprint],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Whether work may be accepted. Open, unreadable and unverified conditions all refuse.
    pub fn pass_verdict(&self, work_id: &str) -> Result<PassVerdict> {
        let read = self.conditions_for_work(work_id)?;
        Ok(pass_verdict(&self.gate, &read.readable, read.unreadable))
    }

    /// Records a waiver and closes the condition it names. Only RightKit grants one.
    pub fn record_waiver(&self, waiver: &Waiver) -> Result<Condition> {
        self.writable()?;
        if waiver.granted_by != WAIVER_AUTHORITY {
            return Err(WorkStoreError::WaiverRefused);
        }
        let body: Option<String> = self
            .conn
            .query_row(
                "SELECT body FROM conditions WHERE condition_id = ?1",
                params![waiver.condition_id],
                |row| row.get(0),
            )
            .optional()?;
        let mut condition = body
            .and_then(|text| decode::<Condition>(&text))
            .ok_or_else(|| WorkStoreError::NoCondition(waiver.condition_id.clone()))?;
        condition.apply(&CloseEvidence::Waiver(waiver.clone()), waiver.at_ms);
        let tx = rightkit_db::write_txn_unchecked(&self.conn)?;
        tx.execute(
            "INSERT OR REPLACE INTO waivers(waiver_id, condition_id, at_ms, body)
             VALUES(?1, ?2, ?3, ?4)",
            params![
                waiver.waiver_id,
                waiver.condition_id,
                signed(waiver.at_ms),
                encode(waiver)?
            ],
        )?;
        tx.execute(
            "UPDATE conditions SET status = ?2, updated_at_ms = ?3, body = ?4
             WHERE condition_id = ?1",
            params![
                condition.condition_id,
                condition.status.as_str(),
                signed(waiver.at_ms),
                encode(&condition)?
            ],
        )?;
        tx.commit()?;
        Ok(condition)
    }

    /// Appends an event to the journal. An id already in the journal is not added a second time.
    pub fn append_event(&self, event: &DeliveryEvent) -> Result<AppendOutcome> {
        self.writable()?;
        let changed = self.conn.execute(
            "INSERT OR IGNORE INTO journal(event_id, repository, kind, at_ms, body)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                event.id,
                event.repository,
                event.kind.as_str(),
                signed(event.at_ms),
                encode(event)?
            ],
        )?;
        let seq: i64 = self.conn.query_row(
            "SELECT seq FROM journal WHERE event_id = ?1",
            params![event.id],
            |row| row.get(0),
        )?;
        Ok(AppendOutcome {
            seq: unsigned(seq),
            duplicate: changed == 0,
        })
    }

    pub fn cursor(&self, subscriber: &str) -> Result<u64> {
        let seq: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM cursors WHERE subscriber = ?1",
                params![subscriber],
                |row| row.get(0),
            )
            .optional()?;
        Ok(seq.map_or(0, unsigned))
    }

    /// The events after a subscriber's acknowledged cursor, oldest first. Reading does not advance
    /// the cursor, so an event whose acknowledgement never arrives is sent again with the same id.
    pub fn read_after(&self, subscriber: &str, limit: usize) -> Result<Vec<JournalEntry>> {
        let cursor = self.cursor(subscriber)?;
        let mut statement = self
            .conn
            .prepare_cached("SELECT seq, body FROM journal WHERE seq > ?1 ORDER BY seq LIMIT ?2")?;
        let rows = statement.query_map(
            params![signed(cursor), i64::try_from(limit).unwrap_or(i64::MAX)],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, body) = row?;
            if let Some(event) = decode::<DeliveryEvent>(&body) {
                out.push(JournalEntry {
                    seq: unsigned(seq),
                    event,
                });
            }
        }
        Ok(out)
    }

    /// Moves a subscriber's cursor forward; it never moves back.
    pub fn acknowledge(&self, subscriber: &str, seq: u64, now_ms: u64) -> Result<()> {
        self.writable()?;
        self.conn.execute(
            "INSERT INTO cursors(subscriber, seq, updated_at_ms) VALUES(?1, ?2, ?3)
             ON CONFLICT(subscriber) DO UPDATE SET seq = MAX(cursors.seq, excluded.seq),
                updated_at_ms = excluded.updated_at_ms",
            params![subscriber, signed(seq), signed(now_ms)],
        )?;
        Ok(())
    }

    pub fn shown_epoch(&self, subscriber: &str, event_id: &str) -> Result<Option<u64>> {
        let epoch: Option<i64> = self
            .conn
            .query_row(
                "SELECT epoch FROM shown WHERE subscriber = ?1 AND event_id = ?2",
                params![subscriber, event_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(epoch.map(unsigned))
    }

    pub fn record_shown(
        &self,
        subscriber: &str,
        event_id: &str,
        epoch: u64,
        now_ms: u64,
    ) -> Result<()> {
        self.writable()?;
        self.conn.execute(
            "INSERT INTO shown(subscriber, event_id, epoch, shown_at_ms) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(subscriber, event_id) DO UPDATE SET epoch = excluded.epoch,
                shown_at_ms = excluded.shown_at_ms",
            params![subscriber, event_id, signed(epoch), signed(now_ms)],
        )?;
        Ok(())
    }
}
