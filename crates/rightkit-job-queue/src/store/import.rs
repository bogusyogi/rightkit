//! Atomic import of jobs that already finished: [`JobStore::import_terminal`].
//!
//! A legacy import that does `submit` and then `transition` makes two commits; a crash between
//! them leaves a queued row that a runner would pick up. This inserts the row directly in its
//! terminal state, with its error, result, extension values and artifact rows, in one
//! transaction. The job is never queued and never handed to a handler: there is no queue in the
//! store, `non_terminal_ids` and the runner's recovery do not list it, and no event is written
//! (in particular no `started`).

use std::collections::HashSet;

use rightkit_db::rusqlite::types::Value as SqlValue;
use rightkit_db::rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use rightkit_db::write_txn;
use serde_json::Value;

use super::{artifact_row, format_utc, Artifact, JobRecord, JobStore, COMPLETE, FAILED};
use crate::config::{Ext, StatusModel};
use crate::error::{JobError, JobResult, JOB_EXISTS};

/// Most records one [`JobStore::import_terminal_batch`] call accepts. A larger import is sent in
/// several calls (each is atomic on its own; make them idempotent to re-run an interrupted one).
pub const MAX_IMPORT_BATCH: usize = 1000;

/// A finished job to insert as it is. Build it with [`ImportRecord::complete`],
/// [`ImportRecord::failed`] or [`ImportRecord::cancelled`] and the setters; every field is also
/// public to assign.
///
/// The record is inserted exactly as given: no attempt is counted, no transition runs, the
/// attempt generation is 0, and `created_at` / `updated_at` are the values supplied. Import
/// oldest first: rows with the same `created_at` list in insertion order.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ImportRecord {
    /// The job id to store the row under (a single path-safe token: no `/`, `\`, `:` or control
    /// character). `None` generates one. An idempotent import recognises an earlier import by
    /// this id, or by `request_id` when there is no id.
    pub id: Option<String>,
    /// The caller's own key (`NewJob::request_id`); unique in the table.
    pub request_id: Option<String>,
    pub kind: String,
    /// The job's payload (`NewJob::request`); `Value::Null` for none.
    pub request: Value,
    /// `complete`, `failed` or `cancelled`. Anything else is refused.
    pub status: String,
    /// Attempts the job used (recorded as is; the hook is not called).
    pub attempts: i64,
    /// A `failed` job needs its error; a `complete` job has none; a `cancelled` job may have one
    /// (a superseded job carries `superseded`).
    pub error: Option<JobError>,
    /// The result of a `complete` job.
    pub result: Option<Value>,
    /// `YYYY-MM-DDTHH:MM:SSZ` (UTC), the format the store writes and sorts by. `None`: the time
    /// of the import, or `updated_at` when that is given.
    pub created_at: Option<String>,
    /// Same format. `None`: `created_at`.
    pub updated_at: Option<String>,
    /// Extension column values, validated against the store's [`crate::StoreConfig`] exactly as
    /// a submit validates them: unknown columns, wrongly typed values and missing required
    /// columns are refused.
    pub ext: Ext,
    /// Artifact rows of the job. An artifact's `job_id` may be left empty or must equal `id`.
    pub artifacts: Vec<Artifact>,
}

impl ImportRecord {
    /// A record in `status`. [`JobStore::import_terminal`] refuses anything but `complete`,
    /// `failed` and `cancelled`.
    pub fn new(kind: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            id: None,
            request_id: None,
            kind: kind.into(),
            request: Value::Null,
            status: status.into(),
            attempts: 0,
            error: None,
            result: None,
            created_at: None,
            updated_at: None,
            ext: Ext::new(),
            artifacts: Vec::new(),
        }
    }
    /// A `complete` job with its result.
    pub fn complete(kind: impl Into<String>, result: Value) -> Self {
        let mut r = Self::new(kind, COMPLETE);
        r.result = Some(result);
        r
    }
    /// A `failed` job with its error.
    pub fn failed(kind: impl Into<String>, error: JobError) -> Self {
        let mut r = Self::new(kind, FAILED);
        r.error = Some(error);
        r
    }
    /// A `cancelled` job.
    pub fn cancelled(kind: impl Into<String>) -> Self {
        Self::new(kind, super::CANCELLED)
    }
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }
    pub fn request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }
    pub fn request(mut self, request: Value) -> Self {
        self.request = request;
        self
    }
    pub fn attempts(mut self, attempts: i64) -> Self {
        self.attempts = attempts;
        self
    }
    /// The error of a `cancelled` job (or replace a `failed` job's).
    pub fn error(mut self, error: JobError) -> Self {
        self.error = Some(error);
        self
    }
    pub fn created_at(mut self, utc: impl Into<String>) -> Self {
        self.created_at = Some(utc.into());
        self
    }
    pub fn updated_at(mut self, utc: impl Into<String>) -> Self {
        self.updated_at = Some(utc.into());
        self
    }
    /// `created_at` from Unix seconds.
    pub fn created_at_unix(self, secs: i64) -> Self {
        self.created_at(format_utc(secs))
    }
    /// `updated_at` from Unix seconds.
    pub fn updated_at_unix(self, secs: i64) -> Self {
        self.updated_at(format_utc(secs))
    }
    /// Set one extension column.
    pub fn set(mut self, column: impl Into<String>, v: impl Into<Value>) -> Self {
        self.ext.insert(column.into(), v.into());
        self
    }
    pub fn ext(mut self, ext: Ext) -> Self {
        self.ext = ext;
        self
    }
    pub fn artifact(mut self, a: Artifact) -> Self {
        self.artifacts.push(a);
        self
    }
}

/// Options for [`JobStore::import_terminal_with`] and [`JobStore::import_terminal_batch`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImportOptions {
    /// An existing job that is identical to the record counts as success (nothing is written and
    /// [`Imported::existed`] is true), so an interrupted import can be run again. A job that
    /// exists and differs is still refused with `job_exists`. The record needs an `id` or a
    /// `request_id` to be recognised by. Identical means every field the record states equals
    /// the stored one: kind, request id, payload, status, attempts, error, result, the extension
    /// columns it names, its artifacts, and its timestamps when it gives them.
    pub idempotent: bool,
}

impl ImportOptions {
    pub fn new() -> Self {
        Self::default()
    }
    /// See [`ImportOptions::idempotent`] (the field).
    pub fn idempotent(mut self) -> Self {
        self.idempotent = true;
        self
    }
}

/// What one imported record became.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Imported {
    /// The stored job.
    pub record: JobRecord,
    /// An identical job was already stored (idempotent import); nothing was written for it.
    pub existed: bool,
}

/// A record that passed validation, with its extension values encoded.
struct Prepared<'a> {
    rec: &'a ImportRecord,
    names: Vec<String>,
    vals: Vec<SqlValue>,
    /// The extension values as a read gives them back, for the idempotent comparison.
    canon: Vec<(String, Value)>,
    error: Option<Value>,
}

impl JobStore {
    /// Insert one finished job in a single transaction and return it. Refuses a non-terminal
    /// status and any invalid field with `bad_input`, and an id (or request id) that is already
    /// stored with `job_exists` ([`crate::JOB_EXISTS`]); nothing is written then.
    ///
    /// The insert, the extension values, the artifact rows and [`crate::StoreHook::on_import`]
    /// commit together or not at all. The job is never queued or run, no event is written and
    /// none of `on_create`, `on_attempt`, `on_transition` is called. See [`ImportRecord`].
    pub fn import_terminal(&self, rec: &ImportRecord) -> JobResult<JobRecord> {
        let mut out =
            self.import_many(std::slice::from_ref(rec), &ImportOptions::default(), false)?;
        out.pop()
            .map(|i| i.record)
            .ok_or_else(|| JobError::new("db", "import stored no record"))
    }

    /// [`JobStore::import_terminal`] with options; `ImportOptions::new().idempotent()` makes it
    /// safe to run again after an interruption.
    pub fn import_terminal_with(
        &self,
        rec: &ImportRecord,
        o: &ImportOptions,
    ) -> JobResult<Imported> {
        let mut out = self.import_many(std::slice::from_ref(rec), o, false)?;
        out.pop()
            .ok_or_else(|| JobError::new("db", "import stored no record"))
    }

    /// Import up to [`MAX_IMPORT_BATCH`] records in ONE transaction, in the order given (so give
    /// them oldest first). Every record is validated before anything is written, then the whole
    /// batch commits or none of it does: a failure of any record (a duplicate, a hook error, a
    /// database error) leaves the store as it was. The error names the record by position and id.
    /// A batch over the bound is refused (`bad_input`); an empty batch returns an empty list.
    pub fn import_terminal_batch(
        &self,
        recs: &[ImportRecord],
        o: &ImportOptions,
    ) -> JobResult<Vec<Imported>> {
        self.import_many(recs, o, true)
    }

    fn import_many(
        &self,
        recs: &[ImportRecord],
        o: &ImportOptions,
        label: bool,
    ) -> JobResult<Vec<Imported>> {
        if recs.is_empty() {
            return Ok(Vec::new());
        }
        if recs.len() > MAX_IMPORT_BATCH {
            return Err(JobError::bad_input(format!(
                "import batch of {} records exceeds MAX_IMPORT_BATCH ({MAX_IMPORT_BATCH})",
                recs.len()
            )));
        }
        let mut prepared = Vec::with_capacity(recs.len());
        for (i, r) in recs.iter().enumerate() {
            prepared.push(self.prepare_import(r, o).map_err(|e| at(e, i, r, label))?);
        }
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let mut out = Vec::with_capacity(prepared.len());
        for (i, p) in prepared.iter().enumerate() {
            out.push(
                self.import_one(&tx, p, o)
                    .map_err(|e| at(e, i, p.rec, label))?,
            );
        }
        tx.commit()?;
        Ok(out)
    }

    /// Everything that can be checked without the database.
    fn prepare_import<'a>(
        &self,
        rec: &'a ImportRecord,
        o: &ImportOptions,
    ) -> JobResult<Prepared<'a>> {
        if !StatusModel::is_terminal(&rec.status) {
            return Err(JobError::bad_input(format!(
                "an import needs a terminal status (complete, failed or cancelled), not {:?}",
                rec.status
            )));
        }
        if rec.kind.is_empty() {
            return Err(JobError::bad_input("import kind is empty"));
        }
        if let Some(id) = &rec.id {
            check_job_id(id)?;
        }
        if rec.request_id.as_deref() == Some("") {
            return Err(JobError::bad_input("import request_id is empty"));
        }
        if o.idempotent && rec.id.is_none() && rec.request_id.is_none() {
            return Err(JobError::bad_input(
                "an idempotent import needs an id or a request_id to recognise the record by",
            ));
        }
        if rec.attempts < 0 {
            return Err(JobError::bad_input("import attempts is negative"));
        }
        match rec.status.as_str() {
            COMPLETE if rec.error.is_some() => {
                return Err(JobError::bad_input("a complete job carries no error"))
            }
            FAILED if rec.error.is_none() => {
                return Err(JobError::bad_input("a failed job needs its error"))
            }
            _ => {}
        }
        for ts in [&rec.created_at, &rec.updated_at].into_iter().flatten() {
            check_timestamp(ts)?;
        }
        if let (Some(c), Some(u)) = (&rec.created_at, &rec.updated_at) {
            if u < c {
                return Err(JobError::bad_input(
                    "import updated_at is earlier than created_at",
                ));
            }
        }
        let (names, vals) = self.table.encode_new_ext(&rec.ext)?;
        let mut canon = Vec::with_capacity(names.len());
        for (k, v) in &rec.ext {
            if let Some(c) = self.cfg.column_named(k) {
                canon.push((k.clone(), c.decode(c.encode(v)?)));
            }
        }
        let mut seen = HashSet::new();
        for a in &rec.artifacts {
            if a.artifact_id.is_empty() || a.path.is_empty() {
                return Err(JobError::bad_input(
                    "import artifact needs an id and a path",
                ));
            }
            if a.bytes < 0 {
                return Err(JobError::bad_input(format!(
                    "import artifact {} has negative bytes",
                    a.artifact_id
                )));
            }
            if !a.job_id.is_empty() && rec.id.as_deref() != Some(a.job_id.as_str()) {
                return Err(JobError::bad_input(format!(
                    "import artifact {} names job {}, not the imported job",
                    a.artifact_id, a.job_id
                )));
            }
            if !seen.insert(a.artifact_id.as_str()) {
                return Err(JobError::bad_input(format!(
                    "import artifact id {} is repeated",
                    a.artifact_id
                )));
            }
        }
        Ok(Prepared {
            rec,
            names,
            vals,
            canon,
            error: rec
                .error
                .as_ref()
                .map(|e| e.to_json_with(self.cfg.includes_retryable())),
        })
    }

    /// The stored job an import of `rec` would collide with: the same id, else the same
    /// request id (which is unique in the table).
    fn find_import_target(
        &self,
        tx: &Connection,
        rec: &ImportRecord,
    ) -> JobResult<Option<JobRecord>> {
        if let Some(id) = &rec.id {
            let found = tx
                .query_row(
                    &format!(
                        "SELECT {} FROM {} WHERE job_id=?1",
                        self.table.select(),
                        self.jt()
                    ),
                    [id],
                    |r| self.record_row(r),
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        if let Some(rid) = &rec.request_id {
            return Ok(tx
                .query_row(
                    &format!(
                        "SELECT {} FROM {} WHERE request_id=?1",
                        self.table.select(),
                        self.jt()
                    ),
                    [rid],
                    |r| self.record_row(r),
                )
                .optional()?);
        }
        Ok(None)
    }

    fn import_one(
        &self,
        tx: &Connection,
        p: &Prepared<'_>,
        o: &ImportOptions,
    ) -> JobResult<Imported> {
        let rec = p.rec;
        if let Some(existing) = self.find_import_target(tx, rec)? {
            let held_id = existing.job.job_id.clone();
            if !o.idempotent {
                let by = if rec.id.as_deref() == Some(held_id.as_str()) {
                    "id"
                } else {
                    "request_id"
                };
                return Err(JobError::new(
                    JOB_EXISTS,
                    format!("job {held_id} already exists (same {by}); nothing was imported"),
                ));
            }
            return match self.import_diff(tx, &existing, p)? {
                None => Ok(Imported {
                    record: existing,
                    existed: true,
                }),
                Some(field) => Err(JobError::new(
                    JOB_EXISTS,
                    format!(
                        "job {held_id} already exists and differs from the imported record in {field}"
                    ),
                )),
            };
        }

        let id = rec
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let (created, updated) = resolve_times(rec, &self.cfg.now());
        let mut cols = String::from(
            "job_id, request_id, kind, request_json, status, attempts, error_json, result_json, \
             created_at, updated_at, attempt_gen",
        );
        let mut ph = String::from("?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0");
        let mut all: Vec<SqlValue> = vec![
            id.clone().into(),
            rec.request_id.clone().into(),
            rec.kind.clone().into(),
            rec.request.to_string().into(),
            rec.status.clone().into(),
            rec.attempts.into(),
            p.error.as_ref().map(|v| v.to_string()).into(),
            rec.result.as_ref().map(|v| v.to_string()).into(),
            created.into(),
            updated.clone().into(),
        ];
        for (i, name) in p.names.iter().enumerate() {
            cols.push_str(", ");
            cols.push_str(name);
            ph.push_str(&format!(",?{}", 11 + i));
        }
        all.extend(p.vals.iter().cloned());
        tx.execute(
            &format!("INSERT INTO {} ({cols}) VALUES ({ph})", self.jt()),
            params_from_iter(all),
        )?;

        let n = &self.cfg.artifacts;
        for a in &rec.artifacts {
            let owner: Option<String> = tx
                .query_row(
                    &format!("SELECT job_id FROM {} WHERE {}=?1", n.table, n.id_column),
                    [&a.artifact_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(other) = owner {
                return Err(JobError::bad_input(format!(
                    "import artifact {} is already recorded by job {other}",
                    a.artifact_id
                )));
            }
            tx.execute(
                &format!(
                    "INSERT INTO {} ({}, job_id, path, sha256, bytes, mime, created_at) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7)",
                    n.table, n.id_column
                ),
                params![
                    a.artifact_id,
                    id,
                    a.path,
                    a.sha256,
                    a.bytes,
                    a.mime,
                    updated
                ],
            )?;
        }

        let after = self.load(tx, &id)?;
        if let Some(h) = &self.cfg.hook {
            h.on_import(tx, &after)?;
        }
        Ok(Imported {
            record: after,
            existed: false,
        })
    }

    /// The first field in which the stored job differs from what the record states, or `None`
    /// when they are identical (see [`ImportOptions::idempotent`]).
    fn import_diff(
        &self,
        tx: &Connection,
        ex: &JobRecord,
        p: &Prepared<'_>,
    ) -> JobResult<Option<String>> {
        let (r, j) = (p.rec, &ex.job);
        let differs = |name: &str| Ok(Some(name.to_string()));
        if r.id.as_deref().is_some_and(|id| id != j.job_id) {
            return differs("id");
        }
        if r.request_id != j.request_id {
            return differs("request_id");
        }
        if r.kind != j.kind {
            return differs("kind");
        }
        if r.request != j.request {
            return differs("request");
        }
        if r.status != j.status {
            return differs("status");
        }
        if r.attempts != j.attempts {
            return differs("attempts");
        }
        if p.error != j.error {
            return differs("error");
        }
        if r.result != j.result {
            return differs("result");
        }
        if r.created_at.as_deref().is_some_and(|c| c != j.created_at) {
            return differs("created_at");
        }
        if r.updated_at.as_deref().is_some_and(|u| u != j.updated_at) {
            return differs("updated_at");
        }
        for (k, v) in &p.canon {
            if ex.ext.get(k) != Some(v) {
                return Ok(Some(format!("ext.{k}")));
            }
        }
        let mut have = {
            let mut st = tx.prepare(&self.art_sql("WHERE job_id=?1 ORDER BY created_at, rowid"))?;
            let rows = st
                .query_map([&j.job_id], artifact_row)?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        let mut want: Vec<Artifact> = r
            .artifacts
            .iter()
            .map(|a| Artifact {
                job_id: j.job_id.clone(),
                ..a.clone()
            })
            .collect();
        have.sort_by(|a, b| a.artifact_id.cmp(&b.artifact_id));
        want.sort_by(|a, b| a.artifact_id.cmp(&b.artifact_id));
        if have != want {
            return differs("artifacts");
        }
        Ok(None)
    }
}

/// Name the record in an error from a batch (a single import keeps the plain message).
fn at(mut e: JobError, index: usize, rec: &ImportRecord, label: bool) -> JobError {
    if label {
        let who = rec
            .id
            .as_deref()
            .or(rec.request_id.as_deref())
            .unwrap_or("(no id)");
        e.message = format!("import record {index} ({who}): {}", e.message);
    }
    e
}

/// `(created_at, updated_at)` as stored: what the record states, else one from the other, else
/// the time of the import (`at`).
fn resolve_times(rec: &ImportRecord, at: &str) -> (String, String) {
    match (&rec.created_at, &rec.updated_at) {
        (Some(c), Some(u)) => (c.clone(), u.clone()),
        (Some(c), None) => (c.clone(), c.clone()),
        (None, Some(u)) => (u.clone(), u.clone()),
        (None, None) => (at.to_string(), at.to_string()),
    }
}

/// A job id is used as a file name by the lock directory and the scratch layout, so it must be a
/// single, portable path component.
pub(super) fn check_job_id(id: &str) -> JobResult<()> {
    let bad = id.is_empty()
        || id.len() > 255
        || id == "."
        || id == ".."
        || id
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'));
    if bad {
        return Err(JobError::bad_input(format!(
            "import id {id:?} must be a single file-name-safe token (no '/', '\\', ':' or control characters)"
        )));
    }
    Ok(())
}

/// `YYYY-MM-DDTHH:MM:SSZ`: the store compares timestamps as text, so only this shape sorts
/// correctly beside the ones it writes itself.
fn check_timestamp(s: &str) -> JobResult<()> {
    let b = s.as_bytes();
    let digits = [0usize, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];
    let shaped = b.len() == 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z'
        && digits.iter().all(|&i| b[i].is_ascii_digit());
    let ok = shaped && {
        let part = |from: usize, to: usize| s[from..to].parse::<u32>().unwrap_or(u32::MAX);
        (1..=12).contains(&part(5, 7))
            && (1..=31).contains(&part(8, 10))
            && part(11, 13) < 24
            && part(14, 16) < 60
            && part(17, 19) < 61
    };
    if ok {
        Ok(())
    } else {
        Err(JobError::bad_input(format!(
            "timestamp {s:?} is not YYYY-MM-DDTHH:MM:SSZ (UTC)"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_have_the_stores_shape() {
        for ok in [
            "2026-01-02T03:04:05Z",
            "1970-01-01T00:00:00Z",
            "2099-12-31T23:59:59Z",
        ] {
            assert!(check_timestamp(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "2026-01-02 03:04:05",
            "2026-01-02T03:04:05",
            "2026-01-02T03:04:05.123Z",
            "2026-13-02T03:04:05Z",
            "2026-01-32T03:04:05Z",
            "2026-01-02T24:04:05Z",
            "2026-01-02T03:60:05Z",
            "2026-01-02T03:04:0xZ",
            "2026-01-02T03:04:05+00:00",
        ] {
            assert_eq!(
                check_timestamp(bad).unwrap_err().code,
                "bad_input",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn job_ids_are_single_file_name_tokens() {
        for ok in ["job-1", "0d6c2a5e-6f6e-4c3e-9b0b-4f1d4c1a0e11", "a.b_c"] {
            assert!(check_job_id(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "C:x", "a\nb", "a\0b"] {
            assert_eq!(check_job_id(bad).unwrap_err().code, "bad_input", "{bad:?}");
        }
        assert!(check_job_id(&"x".repeat(256)).is_err());
    }

    #[test]
    fn times_fill_in_from_each_other() {
        let r = ImportRecord::cancelled("k");
        let (c, u) = resolve_times(&r, "2026-03-04T05:06:07Z");
        assert_eq!(c, u);
        let r = ImportRecord::cancelled("k").created_at("2026-01-01T00:00:00Z");
        assert_eq!(
            resolve_times(&r, "2026-03-04T05:06:07Z").1,
            "2026-01-01T00:00:00Z"
        );
        let r = ImportRecord::cancelled("k").updated_at("2026-01-02T00:00:00Z");
        assert_eq!(
            resolve_times(&r, "2026-03-04T05:06:07Z").0,
            "2026-01-02T00:00:00Z"
        );
    }
}

#[cfg(test)]
mod import_terminal_tests {
    #![cfg(feature = "store")]
    // `JobStore::import_terminal`, `import_terminal_with`, `import_terminal_batch`.

    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::rusqlite::Connection;
    use crate::{
        Artifact, ExtColumn, ImportOptions, ImportRecord, JobControl, JobError, JobHandler,
        JobLocks, JobRecord, JobResult, JobStore, ListFilter, NewJob, Runner, StoreConfig,
        StoreHook, CANCELLED, COMPLETE, FAILED, JOB_EXISTS, MAX_IMPORT_BATCH,
    };
    use serde_json::{json, Value};

    #[derive(Default)]
    struct Spy {
        created: AtomicUsize,
        attempts: AtomicUsize,
        moves: AtomicUsize,
        imported: Mutex<Vec<(String, String)>>,
        fail_on: Mutex<Option<String>>,
    }

    impl StoreHook for Spy {
        fn on_create(&self, _c: &Connection, _j: &JobRecord) -> JobResult<()> {
            self.created.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_attempt(&self, _c: &Connection, _j: &JobRecord, _n: i64) -> JobResult<()> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_transition(&self, _c: &Connection, _b: &JobRecord, _a: &JobRecord) -> JobResult<()> {
            self.moves.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_import(&self, _c: &Connection, job: &JobRecord) -> JobResult<()> {
            if self.fail_on.lock().unwrap().as_deref() == Some(job.job.job_id.as_str()) {
                return Err(JobError::new("hook_refused", "the ledger said no"));
            }
            self.imported
                .lock()
                .unwrap()
                .push((job.job.job_id.clone(), job.job.status.clone()));
            Ok(())
        }
    }

    impl Spy {
        fn untouched(&self) -> bool {
            self.created.load(Ordering::SeqCst) == 0
                && self.attempts.load(Ordering::SeqCst) == 0
                && self.moves.load(Ordering::SeqCst) == 0
        }
    }

    fn config() -> StoreConfig {
        StoreConfig::new()
            .column(ExtColumn::json("info"))
            .column(ExtColumn::text("owner").not_null())
            .column(ExtColumn::real("cost"))
    }

    fn open(dir: &Path) -> JobStore {
        JobStore::open_configured(dir.join("j.db"), config()).unwrap()
    }

    fn open_spied(dir: &Path) -> (JobStore, Arc<Spy>) {
        let spy = Arc::new(Spy::default());
        let store =
            JobStore::open_configured(dir.join("j.db"), config().hook(spy.clone())).unwrap();
        (store, spy)
    }

    fn count(store: &JobStore, table: &str) -> i64 {
        store
            .read(|c| Ok(c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?))
            .unwrap()
    }

    fn artifact(id: &str) -> Artifact {
        Artifact {
            artifact_id: id.into(),
            job_id: String::new(),
            path: format!("/data/out/{id}.png"),
            sha256: "ab".repeat(32),
            bytes: 9,
            mime: "image/png".into(),
        }
    }

    /// A finished job as a legacy store would hand it over.
    fn rec(id: &str) -> ImportRecord {
        ImportRecord::complete("scan", json!({"pages": 3}))
            .id(id)
            .request_id(format!("legacy-{id}"))
            .request(json!({"url": "https://example.test/a"}))
            .attempts(1)
            .created_at("2026-01-02T03:04:05Z")
            .updated_at("2026-01-02T03:05:06Z")
            .set("info", json!({"stage": "done", "pct": 100}))
            .set("owner", "adrian")
            .set("cost", 0.25)
    }

    /// The smallest record the test config accepts.
    fn bare(r: ImportRecord) -> ImportRecord {
        r.set("owner", "x")
    }

    #[test]
    fn imports_a_finished_job_in_one_write() {
        let dir = tempfile::tempdir().unwrap();
        let (store, spy) = open_spied(dir.path());
        let art = artifact("a-1");
        let stored = store
            .import_terminal(&rec("job-1").artifact(art.clone()))
            .unwrap();

        let j = &stored.job;
        assert_eq!(j.job_id, "job-1");
        assert_eq!(j.status, COMPLETE);
        assert!(j.is_terminal());
        assert_eq!(j.request_id.as_deref(), Some("legacy-job-1"));
        assert_eq!(j.kind, "scan");
        assert_eq!(j.request, json!({"url": "https://example.test/a"}));
        assert_eq!(j.attempts, 1);
        assert_eq!(j.result, Some(json!({"pages": 3})));
        assert_eq!(j.error, None);
        assert_eq!(j.created_at, "2026-01-02T03:04:05Z");
        assert_eq!(j.updated_at, "2026-01-02T03:05:06Z");
        assert_eq!(stored.ext["info"], json!({"stage": "done", "pct": 100}));
        assert_eq!(stored.ext_str("owner"), Some("adrian"));
        assert_eq!(stored.ext_f64("cost"), Some(0.25));

        // Read back from the table, not just from the return value.
        assert_eq!(
            store.get_by_request("legacy-job-1").unwrap().job_id,
            "job-1"
        );
        let again = store.record("job-1").unwrap();
        assert_eq!(again.ext, stored.ext);
        assert_eq!(
            store.artifacts("job-1").unwrap(),
            vec![Artifact {
                job_id: "job-1".into(),
                ..art
            }]
        );
        assert_eq!(store.generation("job-1").unwrap(), 0);

        // Never queued, never started: no runnable row, no event of any kind.
        assert!(store.non_terminal_ids().unwrap().is_empty());
        assert!(store.events_after("job-1", 0).unwrap().is_empty());
        assert_eq!(count(&store, "job_events"), 0);

        // The hook heard of the import and of nothing else.
        assert!(spy.untouched());
        assert_eq!(
            *spy.imported.lock().unwrap(),
            vec![("job-1".to_string(), COMPLETE.to_string())]
        );
    }

    #[test]
    fn an_imported_job_is_never_handed_to_a_handler() {
        struct Never(AtomicUsize);
        impl JobHandler for Never {
            fn run(&self, _job: &crate::Job, _ctl: &JobControl) -> JobResult<Value> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(json!({}))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(open(dir.path()));
        let handler = Arc::new(Never(AtomicUsize::new(0)));
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            handler.clone(),
        );
        store.import_terminal(&rec("job-1")).unwrap();
        store
            .import_terminal(&bare(ImportRecord::cancelled("scan")).id("job-2"))
            .unwrap();

        assert!(runner.recoverable_ids().unwrap().is_empty());
        assert!(runner.resume_recoverable().unwrap().is_empty());
        assert_eq!(handler.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn failed_and_cancelled_keep_their_error_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());

        let failed = store
            .import_terminal(
                &bare(ImportRecord::failed(
                    "scan",
                    JobError::retryable("net_down", "the network went away"),
                ))
                .id("f-1"),
            )
            .unwrap();
        assert_eq!(failed.job.status, FAILED);
        let e = failed.job.error.unwrap();
        assert_eq!(e["code"], "net_down");
        assert_eq!(e["message"], "the network went away");
        assert_eq!(e["retryable"], true);
        assert_eq!(failed.job.result, None);

        let superseded = store
            .import_terminal(
                &bare(ImportRecord::cancelled("scan").error(JobError::superseded("job-9")))
                    .id("c-1"),
            )
            .unwrap();
        assert_eq!(superseded.job.status, CANCELLED);
        assert_eq!(superseded.job.error.unwrap()["code"], "superseded");

        let plain = store
            .import_terminal(&bare(ImportRecord::cancelled("scan")).id("c-2"))
            .unwrap();
        assert_eq!(plain.job.status, CANCELLED);
        assert_eq!(plain.job.error, None);
        assert!(store.non_terminal_ids().unwrap().is_empty());

        // A store that keeps `{code, message}` errors keeps them so on import too.
        let dir2 = tempfile::tempdir().unwrap();
        let quiet =
            JobStore::open_configured(dir2.path().join("j.db"), config().include_retryable(false))
                .unwrap();
        let f = quiet
            .import_terminal(&bare(ImportRecord::failed(
                "scan",
                JobError::retryable("x", "y"),
            )))
            .unwrap();
        assert_eq!(f.job.error.unwrap(), json!({"code": "x", "message": "y"}));
    }

    #[test]
    fn refuses_a_non_terminal_status() {
        let dir = tempfile::tempdir().unwrap();
        let (store, spy) = open_spied(dir.path());
        for status in ["queued", "running", "bogus", ""] {
            let e = store
                .import_terminal(&bare(ImportRecord::new("scan", status)).id("n-1"))
                .unwrap_err();
            assert_eq!(e.code, "bad_input", "{status:?}");
        }
        assert_eq!(count(&store, "jobs"), 0);
        assert!(spy.imported.lock().unwrap().is_empty());
    }

    #[test]
    fn refuses_an_existing_id_with_a_typed_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let first = store.import_terminal(&rec("job-1")).unwrap();

        // The same record again, and a different one under the same id.
        let again = store.import_terminal(&rec("job-1")).unwrap_err();
        assert_eq!(again.code, JOB_EXISTS);
        let other = store
            .import_terminal(&rec("job-1").request_id("other-key"))
            .unwrap_err();
        assert_eq!(other.code, JOB_EXISTS);
        // A new id with a request id the table already holds.
        let by_request = store
            .import_terminal(&rec("job-2").request_id("legacy-job-1"))
            .unwrap_err();
        assert_eq!(by_request.code, JOB_EXISTS);
        assert!(
            by_request.message.contains("request_id"),
            "{}",
            by_request.message
        );

        // A live job's id is just as taken, and the job is left alone.
        let mut ext = crate::Ext::new();
        ext.insert("owner".into(), json!("adrian"));
        let live = store
            .submit_ext(
                &NewJob {
                    request_id: None,
                    kind: "scan".into(),
                    request: json!({}),
                },
                &ext,
            )
            .unwrap()
            .0
            .job
            .job_id;
        let e = store.import_terminal(&bare(ImportRecord::cancelled("scan")).id(live.clone()));
        assert_eq!(e.unwrap_err().code, JOB_EXISTS);
        assert_eq!(store.get(&live).unwrap().status, "queued");

        // Nothing of the refused imports was written.
        assert_eq!(count(&store, "jobs"), 2);
        let kept = store.record("job-1").unwrap();
        assert_eq!(kept.job.updated_at, first.job.updated_at);
        assert_eq!(kept.job.request_id.as_deref(), Some("legacy-job-1"));
    }

    #[test]
    fn an_idempotent_import_accepts_the_identical_record_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (store, spy) = open_spied(dir.path());
        let o = ImportOptions::new().idempotent();
        let r = rec("job-1").artifact(artifact("a-1"));

        let first = store.import_terminal_with(&r, &o).unwrap();
        assert!(!first.existed);
        let again = store.import_terminal_with(&r, &o).unwrap();
        assert!(again.existed);
        assert_eq!(again.record.job.job_id, "job-1");
        assert_eq!(again.record.job.updated_at, first.record.job.updated_at);
        assert_eq!(count(&store, "jobs"), 1);
        assert_eq!(count(&store, "artifacts"), 1);
        assert_eq!(spy.imported.lock().unwrap().len(), 1, "the hook ran once");

        // A record that differs is still refused, and the message names where.
        let mut result = r.clone();
        result.result = Some(json!({"pages": 4}));
        let owner = r.clone().set("owner", "bob");
        let mut files = r.clone();
        files.artifacts.clear();
        let mut stamp = r.clone();
        stamp.updated_at = Some("2026-01-02T03:05:07Z".into());
        for (changed, field) in [
            (result, "result"),
            (owner, "ext.owner"),
            (files, "artifacts"),
            (stamp, "updated_at"),
        ] {
            let e = store.import_terminal_with(&changed, &o).unwrap_err();
            assert_eq!(e.code, JOB_EXISTS);
            assert!(e.message.contains(field), "{field}: {}", e.message);
        }
        // Without the option, even the identical record is refused.
        assert_eq!(store.import_terminal(&r).unwrap_err().code, JOB_EXISTS);
        assert_eq!(count(&store, "jobs"), 1);
        assert_eq!(
            store.get("job-1").unwrap().result,
            Some(json!({"pages": 3})),
            "the stored job is untouched"
        );
    }

    #[test]
    fn an_idempotent_import_can_key_on_the_request_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let o = ImportOptions::new().idempotent();
        // No id, no timestamps: the store picks the id and the time.
        let r = bare(ImportRecord::failed(
            "scan",
            JobError::new("job_failed", "boom"),
        ))
        .request_id("legacy-77");

        let a = store.import_terminal_with(&r, &o).unwrap();
        assert!(!a.existed);
        assert!(!a.record.job.job_id.is_empty());
        let b = store.import_terminal_with(&r, &o).unwrap();
        assert!(b.existed, "an interrupted import can be run again");
        assert_eq!(b.record.job.job_id, a.record.job.job_id);
        assert_eq!(count(&store, "jobs"), 1);

        let mut other = r.clone();
        other.kind = "other".into();
        let e = store.import_terminal_with(&other, &o).unwrap_err();
        assert_eq!(e.code, JOB_EXISTS);
        assert!(e.message.contains("kind"), "{}", e.message);

        // Nothing to recognise it by: refused up front.
        let anon = bare(ImportRecord::cancelled("scan"));
        assert_eq!(
            store.import_terminal_with(&anon, &o).unwrap_err().code,
            "bad_input"
        );
        assert_eq!(count(&store, "jobs"), 1);
    }

    #[test]
    fn extension_columns_are_validated_against_the_store_config() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let cases: [(ImportRecord, &str); 4] = [
            (rec("x-1").set("nope", 1), "unknown ext column"),
            (rec("x-2").set("owner", 5), "ext.owner"),
            (rec("x-3").set("cost", "free"), "ext.cost"),
            (
                ImportRecord::complete("scan", json!({})).id("x-4"),
                "ext.owner required",
            ),
        ];
        for (r, why) in cases {
            let e = store.import_terminal(&r).unwrap_err();
            assert_eq!(e.code, "bad_input", "{why}");
            assert!(e.message.contains(why), "{why}: {}", e.message);
        }
        assert_eq!(count(&store, "jobs"), 0);
    }

    #[test]
    fn the_rest_of_the_record_is_validated_too() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        store
            .import_terminal(
                &bare(ImportRecord::cancelled("scan"))
                    .id("held")
                    .artifact(artifact("a-1")),
            )
            .unwrap();
        let mut bad_job = bare(ImportRecord::cancelled("scan")).id("y-0");
        bad_job.attempts = -1;
        let mut owned_elsewhere = bare(ImportRecord::cancelled("scan")).id("y-9");
        owned_elsewhere.artifacts.push(artifact("a-1"));
        let mut wrong_job = artifact("a-2");
        wrong_job.job_id = "someone-else".into();
        let mut no_path = artifact("a-3");
        no_path.path.clear();
        let mut negative = artifact("a-4");
        negative.bytes = -1;

        let cases: Vec<(ImportRecord, &str)> = vec![
            (
                bare(ImportRecord::cancelled("scan")).created_at("2026-01-02 03:04:05"),
                "timestamp",
            ),
            (
                bare(ImportRecord::cancelled("scan"))
                    .created_at("2026-01-02T03:04:05Z")
                    .updated_at("2026-01-02T03:04:04Z"),
                "earlier",
            ),
            (
                bare(ImportRecord::complete("scan", json!({}))).error(JobError::new("x", "y")),
                "no error",
            ),
            (bare(ImportRecord::new("scan", FAILED)), "needs its error"),
            (bare(ImportRecord::cancelled("")), "kind"),
            (bad_job, "attempts"),
            (
                bare(ImportRecord::cancelled("scan")).id("a/b"),
                "file-name-safe",
            ),
            (
                bare(ImportRecord::cancelled("scan")).id(".."),
                "file-name-safe",
            ),
            (
                bare(ImportRecord::cancelled("scan")).request_id(""),
                "request_id",
            ),
            (
                bare(ImportRecord::cancelled("scan"))
                    .id("y-1")
                    .artifact(wrong_job),
                "not the imported job",
            ),
            (
                bare(ImportRecord::cancelled("scan"))
                    .id("y-2")
                    .artifact(no_path),
                "id and a path",
            ),
            (
                bare(ImportRecord::cancelled("scan"))
                    .id("y-3")
                    .artifact(negative),
                "negative",
            ),
            (
                bare(ImportRecord::cancelled("scan"))
                    .id("y-4")
                    .artifact(artifact("a-5"))
                    .artifact(artifact("a-5")),
                "repeated",
            ),
            (owned_elsewhere, "already recorded by job held"),
        ];
        for (r, why) in cases {
            let e = store.import_terminal(&r).unwrap_err();
            assert_eq!(e.code, "bad_input", "{why}: {}", e.message);
            assert!(e.message.contains(why), "{why}: {}", e.message);
        }
        assert_eq!(count(&store, "jobs"), 1, "only the first, valid import");
        assert_eq!(count(&store, "artifacts"), 1);
    }

    #[test]
    fn a_batch_fails_whole_when_the_last_record_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let (store, spy) = open_spied(dir.path());
        let batch = vec![
            rec("b-1").artifact(artifact("a-1")),
            rec("b-2"),
            ImportRecord::complete("scan", json!({})).id("b-3"), // no `owner`
        ];
        let e = store
            .import_terminal_batch(&batch, &ImportOptions::new())
            .unwrap_err();
        assert_eq!(e.code, "bad_input");
        assert!(e.message.contains("import record 2 (b-3)"), "{}", e.message);
        assert_eq!(count(&store, "jobs"), 0);
        assert_eq!(count(&store, "artifacts"), 0);
        assert!(spy.imported.lock().unwrap().is_empty());
    }

    #[test]
    fn a_batch_rolls_back_when_it_fails_in_the_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let (store, spy) = open_spied(dir.path());
        let batch = vec![
            rec("b-1").artifact(artifact("a-1")),
            rec("b-2").artifact(artifact("a-2")),
            rec("b-3"),
        ];

        // The hook refuses the last record after the first two (and their artifacts) were written.
        *spy.fail_on.lock().unwrap() = Some("b-3".into());
        let e = store
            .import_terminal_batch(&batch, &ImportOptions::new())
            .unwrap_err();
        assert_eq!(e.code, "hook_refused");
        assert!(e.message.contains("import record 2 (b-3)"), "{}", e.message);
        assert_eq!(count(&store, "jobs"), 0);
        assert_eq!(count(&store, "artifacts"), 0);
        assert!(store.get("b-1").is_err());
        // The single form rolls back the same way.
        assert_eq!(
            store.import_terminal(&rec("b-3")).unwrap_err().code,
            "hook_refused"
        );
        assert_eq!(count(&store, "jobs"), 0);

        // A duplicate found in the transaction undoes the records before it.
        *spy.fail_on.lock().unwrap() = None;
        store.import_terminal(&rec("b-2")).unwrap();
        let e = store
            .import_terminal_batch(&batch, &ImportOptions::new())
            .unwrap_err();
        assert_eq!(e.code, JOB_EXISTS);
        assert!(e.message.contains("import record 1 (b-2)"), "{}", e.message);
        assert_eq!(count(&store, "jobs"), 1, "only the earlier import of b-2");
        assert_eq!(count(&store, "artifacts"), 0);

        // Idempotent, the identical b-2 is skipped and the other two are written together.
        let done = store
            .import_terminal_batch(
                &[rec("b-1"), rec("b-2"), rec("b-3")],
                &ImportOptions::new().idempotent(),
            )
            .unwrap();
        assert_eq!(
            done.iter().map(|i| i.existed).collect::<Vec<_>>(),
            vec![false, true, false]
        );
        assert_eq!(count(&store, "jobs"), 3);
    }

    #[test]
    fn a_batch_written_in_one_second_lists_newest_insertion_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let batch: Vec<ImportRecord> = (1..=3)
            .map(|i| rec(&format!("b-{i}")).created_at("2026-01-02T03:04:05Z"))
            .collect();
        let out = store
            .import_terminal_batch(&batch, &ImportOptions::new())
            .unwrap();
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|i| !i.existed));

        // Same second: rows list in insertion order, newest first.
        let page = store.list_page(&ListFilter::default(), None).unwrap();
        let ids: Vec<&str> = page.records.iter().map(|r| r.job.job_id.as_str()).collect();
        assert_eq!(ids, vec!["b-3", "b-2", "b-1"]);
    }

    #[test]
    fn a_batch_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let make = |n: usize| -> Vec<ImportRecord> {
            (0..n)
                .map(|i| bare(ImportRecord::cancelled("scan")).id(format!("n-{i:05}")))
                .collect()
        };

        let e = store
            .import_terminal_batch(&make(MAX_IMPORT_BATCH + 1), &ImportOptions::new())
            .unwrap_err();
        assert_eq!(e.code, "bad_input");
        assert!(e.message.contains("MAX_IMPORT_BATCH"), "{}", e.message);
        assert_eq!(count(&store, "jobs"), 0);

        assert!(store
            .import_terminal_batch(&[], &ImportOptions::new())
            .unwrap()
            .is_empty());

        let ok = store
            .import_terminal_batch(&make(MAX_IMPORT_BATCH), &ImportOptions::new())
            .unwrap();
        assert_eq!(ok.len(), MAX_IMPORT_BATCH);
        assert_eq!(count(&store, "jobs"), MAX_IMPORT_BATCH as i64);
    }

    #[test]
    fn imported_rows_sort_beside_native_ones() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let mut ext = crate::Ext::new();
        ext.insert("owner".into(), json!("adrian"));
        let native = store
            .submit_ext(
                &NewJob {
                    request_id: None,
                    kind: "scan".into(),
                    request: json!({}),
                },
                &ext,
            )
            .unwrap()
            .0
            .job
            .job_id;
        store
            .import_terminal(
                &rec("old-1")
                    .created_at("2026-01-02T03:04:05Z")
                    .updated_at("2026-01-02T03:04:05Z"),
            )
            .unwrap();
        store
            .import_terminal(
                &rec("old-2")
                    .created_at("2026-02-02T03:04:05Z")
                    .updated_at("2026-02-02T03:04:05Z"),
            )
            .unwrap();

        let page = store.list_page(&ListFilter::default(), None).unwrap();
        let ids: Vec<&str> = page.records.iter().map(|r| r.job.job_id.as_str()).collect();
        assert_eq!(ids, vec![native.as_str(), "old-2", "old-1"]);
    }
}
