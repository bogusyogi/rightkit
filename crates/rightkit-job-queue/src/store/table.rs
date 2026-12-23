//! The job table without the store: every operation runs on a connection or transaction the
//! caller supplies, so a job write can commit together with the app's own writes (a quota row, a
//! rate-limit row) or roll back with them.
//!
//! [`JobTable`] holds only the configuration (table name, columns, status model, hook). It owns
//! no connection and takes no lock. [`JobStore`](super::JobStore) is built on the same code and
//! keeps its own mutex-guarded connection; the two read and write the same rows.
//!
//! What stays with `JobStore` because it is process state, not table state: cancel tokens,
//! coalesced progress ticks, write-behind of refused writes, delivery pins and pruning. A
//! transaction the caller rolls back leaves none of it behind, and a transaction it commits
//! triggers none of it: after a commit that cancelled or superseded a running job, the caller
//! sets that job's [`CancelToken`](super::CancelToken) itself if it holds one.

use rightkit_db::rusqlite::{self, params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::Value;

use super::{
    add_event_on, artifact_row, check_fence, init_schema as init_core_schema, row, Adoption, Job,
    JobRecord, LifecycleEvent, NewJob, PruneReport, Recovery, Resolution, Submission,
    SubmitOptions, Submitted, Transition, CANCELLED, COLS, COMPLETE, FAILED, NCORE,
};
use crate::config::{Ext, StatusModel, StoreConfig};
use crate::error::{JobError, JobResult, JOB_EXISTS};

/// Which jobs [`JobTable::delete`] may remove.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeleteMode {
    /// Only `complete`, `failed` and `cancelled`; any other status is refused with
    /// `illegal_transition` and nothing is written.
    #[default]
    Terminal,
    /// Whatever the status.
    AnyStatus,
}

/// Preconditions of one write: the attempt generation it belongs to and/or the row revision it
/// was read at. `Expect::default()` (or [`Expect::new`]) checks nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Expect {
    /// Reject with `stale_attempt` (nothing written) unless the job's attempt generation is
    /// exactly this.
    pub fence: Option<i64>,
    /// Reject with `revision_conflict` (nothing written) unless the job row's revision is
    /// exactly this. Needs [`StoreConfig::row_revision`].
    pub revision: Option<i64>,
}

impl Expect {
    pub fn new() -> Self {
        Self::default()
    }
    /// Require the attempt generation `generation`.
    pub fn fenced(mut self, generation: i64) -> Self {
        self.fence = Some(generation);
        self
    }
    /// Require the row revision `revision` (compare-and-swap).
    pub fn revision(mut self, revision: i64) -> Self {
        self.revision = Some(revision);
        self
    }
    pub(crate) fn fence_only(fence: Option<i64>) -> Self {
        Self {
            fence,
            revision: None,
        }
    }
}

/// Runs between the preconditions and the write of an operation, on the same connection. The
/// store uses it to land its coalesced progress tick in the same commit; a caller has no use
/// for it.
pub(super) type Pre<'a> = &'a dyn Fn(&Connection, &str) -> JobResult<()>;

/// Run `f` inside a savepoint on `conn`: on an autocommit connection the savepoint is the
/// transaction (released = committed), inside a caller transaction it nests. An `Err` rolls
/// every write of the operation back, so a rejecting hook never leaves a committed job.
pub(super) fn atomic<T>(conn: &Connection, f: impl FnOnce() -> JobResult<T>) -> JobResult<T> {
    conn.execute_batch("SAVEPOINT rk_job_op")?;
    match f() {
        Ok(v) => match conn.execute_batch("RELEASE rk_job_op") {
            Ok(()) => Ok(v),
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK TO rk_job_op; RELEASE rk_job_op");
                Err(e.into())
            }
        },
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO rk_job_op; RELEASE rk_job_op");
            Err(e)
        }
    }
}

pub(super) fn nop(_: &Connection, _: &str) -> JobResult<()> {
    Ok(())
}

/// The job table's operations on a caller-supplied connection or transaction. Build one from a
/// [`StoreConfig`] (`JobTable::new`) or take the one a store uses ([`JobStore::table`]).
/// Pass a `&rusqlite::Transaction` (it derefs to `&Connection`) to commit with other writes.
///
/// Atomicity: every public operation runs in a savepoint, so an operation that fails leaves
/// none of its writes behind, on an autocommit connection (where the savepoint is the
/// transaction) as well as inside a caller transaction. Take the transaction with
/// `TransactionBehavior::Immediate` (as `rightkit_db::write_txn` does) so reads and writes of
/// one operation see one snapshot; revision checks are additionally guarded in the `UPDATE`
/// itself, so a stale check is refused even on a deferred transaction.
///
/// [`JobStore::table`]: super::JobStore::table
#[derive(Clone)]
pub struct JobTable {
    cfg: StoreConfig,
    select: String,
}

impl JobTable {
    /// Validate `cfg` and build the table operations. Creates nothing: call
    /// [`JobTable::init_schema`] on the connection first.
    pub fn new(cfg: &StoreConfig) -> JobResult<Self> {
        cfg.validate()?;
        Ok(Self::from_validated(cfg))
    }

    pub(super) fn from_validated(cfg: &StoreConfig) -> Self {
        let mut select = COLS.to_string();
        for c in &cfg.columns {
            select.push_str(", ");
            select.push_str(&c.name);
        }
        Self {
            cfg: cfg.clone(),
            select,
        }
    }

    /// The job table name.
    pub fn name(&self) -> &str {
        &self.cfg.jobs_table
    }
    pub fn config(&self) -> &StoreConfig {
        &self.cfg
    }
    pub(super) fn select(&self) -> &str {
        &self.select
    }
    /// The revision of `rec` (0 for a row that has never been written), when the table keeps one.
    pub fn revision_of(&self, rec: &JobRecord) -> Option<i64> {
        let col = self.cfg.revision.as_deref()?;
        Some(rec.ext.get(col).and_then(Value::as_i64).unwrap_or(0))
    }
    /// `, <rev>=<rev>+1` for an `UPDATE ... SET` list, or nothing without a revision column.
    pub(super) fn rev_bump(&self) -> String {
        match self.cfg.revision.as_deref() {
            Some(c) => format!(", {c}={c}+1"),
            None => String::new(),
        }
    }

    /// Create or additively adopt the schema on `conn`: the job table (named by
    /// [`StoreConfig::jobs_table`], with the declared extension columns), its unique
    /// constraints and indexes, the crate-owned side tables, then the app DDL of
    /// [`StoreConfig::app_schema`] in order (so app tables with foreign keys to the job table
    /// can be declared there). Idempotent; never drops or rewrites data. Does not set
    /// `user_version`.
    pub fn init_schema(&self, conn: &Connection) -> JobResult<Adoption> {
        let adoption = init_core_schema(conn, &self.cfg)??;
        for sql in &self.cfg.app_schema {
            conn.execute_batch(sql)?;
        }
        Ok(adoption)
    }

    // ------------------------------------------------------------------ rows ----

    pub(super) fn record_row(&self, r: &Row) -> rusqlite::Result<JobRecord> {
        let mut job = row(r)?;
        if !self.cfg.includes_retryable() {
            if let Some(Value::Object(o)) = &mut job.error {
                o.remove("retryable");
            }
        }
        let mut ext = Ext::new();
        for (i, c) in self.cfg.columns.iter().enumerate() {
            let v: rusqlite::types::Value = r.get(NCORE + i)?;
            ext.insert(c.name.clone(), c.decode(v));
        }
        Ok(JobRecord { job, ext })
    }

    pub(super) fn load(&self, conn: &Connection, job_id: &str) -> JobResult<JobRecord> {
        conn.query_row(
            &format!(
                "SELECT {} FROM {} WHERE job_id=?1",
                self.select,
                self.name()
            ),
            [job_id],
            |r| self.record_row(r),
        )
        .optional()?
        .ok_or_else(|| JobError::new("job_not_found", format!("no such job: {job_id}")))
    }

    /// The job `job_id`, or `job_not_found`.
    pub fn record(&self, conn: &Connection, job_id: &str) -> JobResult<JobRecord> {
        self.load(conn, job_id)
    }

    /// [`JobTable::record`] without the extension columns.
    pub fn get(&self, conn: &Connection, job_id: &str) -> JobResult<Job> {
        self.load(conn, job_id).map(|r| r.job)
    }

    /// The job stored for `request_id`, if any.
    pub fn find_by_request(
        &self,
        conn: &Connection,
        request_id: &str,
    ) -> JobResult<Option<JobRecord>> {
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {} FROM {} WHERE request_id=?1",
                    self.select,
                    self.name()
                ),
                [request_id],
                |r| self.record_row(r),
            )
            .optional()?)
    }

    /// Jobs that are due at `now`: the due column (see [`StoreConfig::due_column`]) is not NULL
    /// and `<= now`, in a non-terminal, non-held status, oldest due first (ties by creation).
    /// `now` is injected and compared as the column's own type: an ISO-8601 UTC string for a
    /// TEXT column, epoch seconds for an INTEGER one. At most `limit` rows. Changes nothing;
    /// claiming a job is a separate [`JobTable::transition`] that moves it or clears its due
    /// time.
    pub fn due(&self, conn: &Connection, now: &Value, limit: usize) -> JobResult<Vec<JobRecord>> {
        self.due_with(conn, now, limit, None)
    }

    /// [`JobTable::due`] limited to the named statuses (each a known, non-terminal, non-held
    /// status of the model; `bad_input` otherwise).
    pub fn due_with(
        &self,
        conn: &Connection,
        now: &Value,
        limit: usize,
        statuses: Option<&[&str]>,
    ) -> JobResult<Vec<JobRecord>> {
        let col = self.cfg.due.as_deref().ok_or_else(|| {
            JobError::new(
                "not_configured",
                "store has no due column (StoreConfig::due_column)",
            )
        })?;
        let c = self
            .cfg
            .column_named(col)
            .ok_or_else(|| JobError::new("config", format!("due column {col} is not declared")))?;
        if now.is_null() {
            return Err(JobError::bad_input("now must not be null"));
        }
        let now_v = c.encode(now)?;
        let model = &self.cfg.statuses;
        let set = match statuses {
            None => model.sql_set_unheld(),
            Some(list) => {
                let mut items = Vec::new();
                for s in list {
                    if !model.is_known(s) || StatusModel::is_terminal(s) || model.is_held(s) {
                        return Err(JobError::bad_input(format!(
                            "{s} is not a runnable status of this model"
                        )));
                    }
                    items.push(format!("'{s}'"));
                }
                if items.is_empty() {
                    return Ok(vec![]);
                }
                format!("({})", items.join(","))
            }
        };
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut st = conn.prepare(&format!(
            "SELECT {sel} FROM {t} WHERE {col} IS NOT NULL AND {col} <= ?1 AND status IN {set} \
             ORDER BY {col}, created_at, rowid LIMIT ?2",
            sel = self.select,
            t = self.name(),
        ))?;
        let rows = st
            .query_map(params![now_v, limit], |r| self.record_row(r))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // --------------------------------------------------------------- guards ----

    fn check_revision(&self, before: &JobRecord, expect: &Expect) -> JobResult<()> {
        let Some(want) = expect.revision else {
            return Ok(());
        };
        let have = self.revision_of(before).ok_or_else(|| {
            JobError::bad_input("a revision check needs StoreConfig::row_revision")
        })?;
        if have == want {
            Ok(())
        } else {
            Err(JobError::revision_conflict(&before.job.job_id, want, have))
        }
    }

    fn check_expect(&self, conn: &Connection, job_id: &str, expect: &Expect) -> JobResult<()> {
        check_fence(self.name(), conn, job_id, expect.fence)
    }

    pub(super) fn external_col(&self) -> JobResult<&str> {
        self.cfg.external_id.as_deref().ok_or_else(|| {
            JobError::new(
                "not_configured",
                "store has no external id column (StoreConfig::external_id)",
            )
        })
    }

    pub(super) fn refuse_held(&self, rec: &JobRecord) -> JobResult<()> {
        if self.cfg.statuses.is_held(&rec.job.status) {
            return Err(JobError::new(
                "illegal_transition",
                format!(
                    "job {} is held in {}; only resolve can move it",
                    rec.job.job_id, rec.job.status
                ),
            ));
        }
        Ok(())
    }

    // ---------------------------------------------------------------- insert ----

    /// Validate and encode the ext values of a new job: `(column names, encoded values)`.
    pub(super) fn encode_new_ext(
        &self,
        ext: &Ext,
    ) -> JobResult<(Vec<String>, Vec<rusqlite::types::Value>)> {
        let mut names = Vec::new();
        let mut vals: Vec<rusqlite::types::Value> = Vec::new();
        for (k, v) in ext {
            if self.cfg.revision.as_deref() == Some(k.as_str()) {
                return Err(JobError::bad_input(format!(
                    "ext.{k} is the row revision and is managed by the store"
                )));
            }
            let c = self
                .cfg
                .column_named(k)
                .ok_or_else(|| JobError::bad_input(format!("unknown ext column: {k}")))?;
            names.push(c.name.clone());
            vals.push(c.encode(v)?);
        }
        if let Some(c) = self
            .cfg
            .columns
            .iter()
            .find(|c| c.required() && !ext.contains_key(&c.name))
        {
            return Err(JobError::bad_input(format!("ext.{} required", c.name)));
        }
        Ok((names, vals))
    }

    /// Insert a job in the initial status on `tx` and run `StoreHook::on_create`.
    pub(super) fn insert_new(
        &self,
        tx: &Connection,
        n: &NewJob,
        names: &[String],
        vals: Vec<rusqlite::types::Value>,
        preset_id: Option<&str>,
    ) -> JobResult<(String, JobRecord)> {
        let id = preset_id
            .map(str::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let t = self.cfg.now();
        let mut cols =
            "job_id, request_id, kind, request_json, status, attempts, created_at, updated_at"
                .to_string();
        let mut ph = "?1,?2,?3,?4,?5,0,?6,?6".to_string();
        for (i, name) in names.iter().enumerate() {
            cols.push_str(&format!(", {name}"));
            ph.push_str(&format!(",?{}", 7 + i));
        }
        let mut all: Vec<rusqlite::types::Value> = vec![
            id.clone().into(),
            n.request_id.clone().into(),
            n.kind.clone().into(),
            n.request.to_string().into(),
            self.cfg.statuses.initial().to_string().into(),
            t.into(),
        ];
        all.extend(vals);
        tx.execute(
            &format!("INSERT INTO {} ({cols}) VALUES ({ph})", self.name()),
            params_from_iter(all),
        )?;
        let rec = self.load(tx, &id)?;
        if let Some(h) = &self.cfg.hook {
            h.on_create(tx, &rec)?;
        }
        Ok((id, rec))
    }

    /// The part of a submit that follows the request-id and prune steps: insert the job, store
    /// its recovery class and single-flight key, and supersede the older jobs of the same key.
    /// Returns the new record and the ids it superseded.
    pub(super) fn insert_flow(
        &self,
        tx: &Connection,
        n: &NewJob,
        opts: &SubmitOptions,
        preset_id: Option<&str>,
        names: &[String],
        vals: Vec<rusqlite::types::Value>,
    ) -> JobResult<(JobRecord, Vec<String>)> {
        if let Some(chosen) = &opts.job_id {
            super::import::check_job_id(chosen)?;
            let taken = tx
                .query_row(
                    &format!("SELECT 1 FROM {} WHERE job_id=?1", self.name()),
                    [chosen],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if taken {
                return Err(JobError::new(
                    JOB_EXISTS,
                    format!("job {chosen} already exists; nothing was written"),
                ));
            }
        }
        let (id, rec) =
            self.insert_new(tx, n, names, vals, preset_id.or(opts.job_id.as_deref()))?;
        let class = match opts.recovery {
            Recovery::Resume => self.cfg.kind_recovery(&n.kind).unwrap_or(Recovery::Resume),
            other => other,
        };
        if class == Recovery::Uncertain && !self.cfg.statuses.is_held(super::UNCERTAIN) {
            return Err(JobError::bad_input(
                "Recovery::Uncertain needs the held `uncertain` status (StatusModel::with_uncertain)",
            ));
        }
        if class != Recovery::default() || opts.single_flight.is_some() {
            tx.execute(
                "INSERT INTO rk_job_meta (job_id, recovery, flight_key) VALUES (?1,?2,?3)",
                params![id, class.as_str(), opts.single_flight],
            )?;
        }
        let mut superseded = Vec::new();
        if let Some(key) = &opts.single_flight {
            let old: Vec<String> = {
                let mut st = tx.prepare(&format!(
                    "SELECT j.job_id FROM rk_job_meta m JOIN {} j ON j.job_id=m.job_id \
                     WHERE m.flight_key=?1 AND m.job_id<>?2 AND j.status IN {} \
                     ORDER BY j.created_at, j.rowid",
                    self.name(),
                    // A held job waits for a person: a newer submit never replaces it.
                    self.cfg.statuses.sql_set_unheld()
                ))?;
                let rows = st
                    .query_map(params![key, id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                rows
            };
            for old_id in old {
                let before = self.load(tx, &old_id)?;
                let err = JobError::superseded(&id);
                let t = Transition::to(CANCELLED)
                    .error(Some(err.to_json_with(self.cfg.includes_retryable())));
                self.exec(tx, &before, &t)?;
                add_event_on(
                    &self.cfg,
                    tx,
                    &old_id,
                    None,
                    "superseded",
                    None,
                    None,
                    Some(&err.message),
                )?;
                superseded.push(old_id);
            }
        }
        Ok((rec, superseded))
    }

    /// Insert a job in the initial status, or return the existing one for the same
    /// `request_id` (`deduplicated`), on the caller's connection. `StoreHook::on_create` runs
    /// on it, and its error is returned for the caller to roll back. The recovery class and
    /// single-flight key of `opts` apply as in [`JobStore::submit_with`](super::JobStore::submit_with);
    /// a superseded job is cancelled in the table (the caller sets any in-process cancel token
    /// after its commit). `opts.prune` is refused (`bad_input`): prune through the store.
    pub fn enqueue(
        &self,
        conn: &Connection,
        n: &NewJob,
        ext: &Ext,
        opts: &SubmitOptions,
    ) -> JobResult<Submitted> {
        atomic(conn, || {
            if opts.prune.is_some() {
                return Err(JobError::bad_input(
                    "prune is not available on a caller connection; call JobStore::prune",
                ));
            }
            if opts.single_flight.as_deref() == Some("") {
                return Err(JobError::bad_input("single-flight key is empty"));
            }
            let (names, vals) = self.encode_new_ext(ext)?;
            if let Some(rid) = &n.request_id {
                if let Some(j) = self.find_by_request(conn, rid)? {
                    return Ok(Submitted {
                        record: j,
                        deduplicated: true,
                        superseded: vec![],
                        pruned: PruneReport::default(),
                    });
                }
            }
            let (record, superseded) = self.insert_flow(conn, n, opts, None, &names, vals)?;
            Ok(Submitted {
                record,
                deduplicated: false,
                superseded,
                pruned: PruneReport::default(),
            })
        })
    }

    // ------------------------------------------------------------ transitions ----

    pub(super) fn exec(
        &self,
        conn: &Connection,
        before: &JobRecord,
        t: &Transition,
    ) -> JobResult<JobRecord> {
        self.exec_in(conn, before, t, false)
    }

    /// Apply `t` to `before` on `conn` and fire hooks. `force` skips the status model's move
    /// check (hold and resolve, which check their own preconditions). With a revision column the
    /// row's revision rises by one, and the `UPDATE` only matches the revision `before` was read
    /// at.
    pub(super) fn exec_in(
        &self,
        conn: &Connection,
        before: &JobRecord,
        t: &Transition,
        force: bool,
    ) -> JobResult<JobRecord> {
        let model = &self.cfg.statuses;
        if let Some(to) = &t.to {
            if !force && !model.can_move(&before.job.status, to) {
                return Err(JobError::new(
                    "illegal_transition",
                    format!(
                        "job {} cannot move from {} to {to}",
                        before.job.job_id, before.job.status
                    ),
                ));
            }
        }
        let mut sets = vec!["updated_at=?2".to_string()];
        let mut vals: Vec<rusqlite::types::Value> =
            vec![before.job.job_id.clone().into(), self.cfg.now().into()];
        let mut bind = |sets: &mut Vec<String>, col: &str, v: rusqlite::types::Value| {
            vals.push(v);
            sets.push(format!("{col}=?{}", vals.len()));
        };
        if let Some(to) = &t.to {
            bind(&mut sets, "status", to.clone().into());
        }
        if t.count_attempt {
            sets.push("attempts=attempts+1".into());
        }
        for (k, v) in &t.ext {
            if self.cfg.revision.as_deref() == Some(k.as_str()) {
                return Err(JobError::bad_input(format!(
                    "ext.{k} is the row revision and is managed by the store"
                )));
            }
            let c = self
                .cfg
                .column_named(k)
                .ok_or_else(|| JobError::bad_input(format!("unknown ext column: {k}")))?;
            bind(&mut sets, &c.name, c.encode(v)?);
        }
        if let Some(e) = &t.error {
            bind(
                &mut sets,
                "error_json",
                e.as_ref().map(|v| v.to_string()).into(),
            );
        }
        if let Some(r) = &t.result {
            bind(&mut sets, "result_json", r.to_string().into());
        }
        let mut guard = String::new();
        let mut guarded = None;
        if let (Some(col), Some(have)) = (self.cfg.revision.as_deref(), self.revision_of(before)) {
            sets.push(format!("{col}={col}+1"));
            vals.push(have.into());
            guard = format!(" AND {col}=?{}", vals.len());
            guarded = Some(have);
        }
        let changed = conn.execute(
            &format!(
                "UPDATE {} SET {} WHERE job_id=?1{guard}",
                self.name(),
                sets.join(", ")
            ),
            params_from_iter(vals),
        )?;
        if let Some(have) = guarded {
            if changed != 1 {
                let actual = self
                    .load(conn, &before.job.job_id)
                    .ok()
                    .and_then(|r| self.revision_of(&r))
                    .unwrap_or(have);
                return Err(JobError::revision_conflict(
                    &before.job.job_id,
                    have,
                    actual,
                ));
            }
        }
        let after = self.load(conn, &before.job.job_id)?;
        if let Some(h) = &self.cfg.hook {
            if t.count_attempt {
                h.on_attempt(conn, &after, after.job.attempts)?;
            }
            if after.job.status != before.job.status {
                h.on_transition(conn, before, &after)?;
            }
        }
        Ok(after)
    }

    /// The shared body of every transition: preconditions, `pre`, the write and an optional
    /// lifecycle event. `Ok(None)` when the job is already terminal.
    pub(super) fn transition_on(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: &Expect,
        t: &Transition,
        event: Option<&LifecycleEvent>,
        pre: Pre<'_>,
    ) -> JobResult<Option<(JobRecord, Option<super::Event>)>> {
        self.check_expect(conn, job_id, expect)?;
        let before = self.load(conn, job_id)?;
        if before.job.is_terminal() {
            return Ok(None);
        }
        self.check_revision(&before, expect)?;
        pre(conn, job_id)?;
        let after = self.exec(conn, &before, t)?;
        let ev = match event {
            Some(e) => Some(add_event_on(
                &self.cfg,
                conn,
                job_id,
                None,
                &e.stage,
                None,
                e.progress,
                e.message.as_deref(),
            )?),
            None => None,
        };
        Ok(Some((after, ev)))
    }

    /// Validate and apply `t` to `job_id` with the hook, on the caller's connection.
    /// `Ok(None)` when the job is already terminal (nothing changes);
    /// `Err(illegal_transition)` for a move the status model forbids; `stale_attempt` or
    /// `revision_conflict` when `expect` does not hold; a hook error is returned for the
    /// caller to roll back.
    pub fn transition(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        t: &Transition,
    ) -> JobResult<Option<JobRecord>> {
        atomic(conn, || {
            Ok(self
                .transition_on(conn, job_id, &expect, t, None, &nop)?
                .map(|(after, _)| after))
        })
    }

    /// Set extension columns without changing status. Unlike [`JobTable::transition`] it
    /// also writes a terminal job's columns (a final cost, a last outcome note).
    pub fn set_ext(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        ext: &Ext,
    ) -> JobResult<JobRecord> {
        atomic(conn, || {
            let t = Transition {
                ext: ext.clone(),
                ..Transition::default()
            };
            self.check_expect(conn, job_id, &expect)?;
            let before = self.load(conn, job_id)?;
            self.check_revision(&before, &expect)?;
            self.exec(conn, &before, &t)
        })
    }

    /// Complete with a result. `Ok(false)` if the job is already terminal.
    pub fn complete(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        result: &Value,
    ) -> JobResult<bool> {
        Ok(self
            .transition(
                conn,
                job_id,
                expect,
                &Transition::to(COMPLETE).result(result.clone()).error(None),
            )?
            .is_some())
    }

    /// Fail with `error`. `Ok(false)` if the job is already terminal.
    pub fn fail(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        error: &JobError,
    ) -> JobResult<bool> {
        Ok(self
            .transition(
                conn,
                job_id,
                expect,
                &Transition::to(FAILED)
                    .error(Some(error.to_json_with(self.cfg.includes_retryable()))),
            )?
            .is_some())
    }

    // ---------------------------------------------------------------- delete ----

    /// Delete the terminal job `job_id` and every crate-owned side row keyed by it, on the
    /// caller's connection, in one nested savepoint: the job row, its `job_events` rows, its
    /// `rk_job_submissions` rows (only when the table declares
    /// [`StoreConfig::external_id`], the condition under which that table exists), its
    /// artifact rows (the configured [`StoreConfig::artifacts`] table), its `rk_job_meta` row
    /// and its `rk_job_deleting` mark; the job row goes last. Rolling back the caller's
    /// transaction restores the job and all of them. Tables the app declared itself
    /// (`StoreConfig::app_schema`) are never touched: an app row that references the job
    /// (a foreign key with enforcement on) makes the delete fail and roll back whole.
    ///
    /// Only a terminal job (`complete`, `failed`, `cancelled`) is deleted. A job in any other
    /// status of the model is refused with `illegal_transition` and nothing is written; that
    /// includes a held job and a non-terminal status the app named like a failure (for
    /// example a retryable `send_failed`), because only `complete`, `failed` and `cancelled`
    /// are terminal. `job_not_found` when there is no such job; `stale_attempt` or
    /// `revision_conflict` when `expect` does not hold.
    ///
    /// This is rows only. No file, scratch or work directory is touched, no delivery pin or
    /// cancel token is involved and `StoreHook` is not called (a hook has no delete callback).
    /// The returned [`PruneReport`] names the removed rows; `artifacts` carries the file paths
    /// of the removed artifact rows, which the caller removes itself if it wants them gone
    /// (see [`JobStore::delete`](super::JobStore::delete) for a delete that owns the files).
    pub fn delete_terminal(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
    ) -> JobResult<PruneReport> {
        self.delete(conn, job_id, DeleteMode::Terminal, expect)
    }

    /// [`JobTable::delete_terminal`] with a choice of which jobs may go. With
    /// [`DeleteMode::Terminal`] it is exactly `delete_terminal`. With [`DeleteMode::AnyStatus`]
    /// the job is removed whatever its status (queued, running, held, a retryable status the app
    /// named like a failure, or terminal), together with the same crate-owned side rows, in the
    /// same nested savepoint on the caller's connection, so an erase can run inside the caller's
    /// own transaction (with foreign-key checks deferred to its commit) and roll back with it.
    ///
    /// A non-terminal job is removed, not cancelled: no transition is written and no
    /// `StoreHook` callback runs. A runner that still holds the job (in this or another process)
    /// finds it gone: its next fenced write fails and it stops, and nothing it returns is stored.
    /// Setting an in-process [`CancelToken`](super::CancelToken) for a running job, and removing
    /// files, stay with the caller, as for `delete_terminal`. `Expect` applies in both modes.
    pub fn delete(
        &self,
        conn: &Connection,
        job_id: &str,
        mode: DeleteMode,
        expect: Expect,
    ) -> JobResult<PruneReport> {
        atomic(conn, || {
            self.check_expect(conn, job_id, &expect)?;
            let before = self.load(conn, job_id)?;
            self.check_revision(&before, &expect)?;
            if mode == DeleteMode::Terminal && !before.job.is_terminal() {
                return Err(JobError::new(
                    "illegal_transition",
                    format!(
                        "job {job_id} is {}, not terminal; only a terminal job can be deleted",
                        before.job.status
                    ),
                ));
            }
            let a = &self.cfg.artifacts;
            let mut report = PruneReport::default();
            {
                let mut st = conn.prepare(&format!(
                    "SELECT {}, job_id, path, sha256, bytes, mime FROM {} \
                     WHERE job_id=?1 ORDER BY created_at, rowid",
                    a.id_column, a.table
                ))?;
                let rows = st
                    .query_map([job_id], artifact_row)?
                    .collect::<Result<Vec<_>, _>>()?;
                report.artifacts = rows;
            }
            report.events = conn.execute("DELETE FROM job_events WHERE job_id=?1", [job_id])?;
            if self.cfg.external_id.is_some() {
                report.submissions =
                    conn.execute("DELETE FROM rk_job_submissions WHERE job_id=?1", [job_id])?;
            }
            conn.execute(
                &format!("DELETE FROM {} WHERE job_id=?1", a.table),
                [job_id],
            )?;
            conn.execute("DELETE FROM rk_job_meta WHERE job_id=?1", [job_id])?;
            if self.cfg.outbox {
                conn.execute("DELETE FROM rk_outbox WHERE job_id=?1", [job_id])?;
            }
            conn.execute("DELETE FROM rk_job_deleting WHERE job_id=?1", [job_id])?;
            let mut guard = String::new();
            let mut vals: Vec<rusqlite::types::Value> = vec![job_id.to_string().into()];
            let mut have = None;
            if let (Some(col), Some(rev)) =
                (self.cfg.revision.as_deref(), self.revision_of(&before))
            {
                vals.push(rev.into());
                guard = format!(" AND {col}=?2");
                have = Some(rev);
            }
            let changed = conn.execute(
                &format!("DELETE FROM {} WHERE job_id=?1{guard}", self.name()),
                params_from_iter(vals),
            )?;
            if changed != 1 {
                return Err(match have {
                    Some(rev) => {
                        let actual = self
                            .load(conn, job_id)
                            .ok()
                            .and_then(|r| self.revision_of(&r))
                            .unwrap_or(rev);
                        JobError::revision_conflict(job_id, rev, actual)
                    }
                    None => JobError::new("job_not_found", format!("no such job: {job_id}")),
                });
            }
            report.jobs = vec![job_id.to_string()];
            Ok(report)
        })
    }

    // ------------------------------------------------- external submissions ----

    /// [`JobStore::begin_submission`](super::JobStore::begin_submission) on the caller's
    /// connection: decide how to drive the job's external submission so a crash or restart
    /// never double-submits. `Ok(None)` when the job is terminal.
    pub fn begin_submission(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        atomic(conn, || {
            let col = self.external_col()?.to_string();
            self.check_expect(conn, job_id, &expect)?;
            let before = self.load(conn, job_id)?;
            if before.job.is_terminal() {
                return Ok(None);
            }
            self.check_revision(&before, &expect)?;
            // Counting an attempt on a held job would reserve spend for a submission nobody may make.
            self.refuse_held(&before)?;
            if let Some(x) = before.ext_str(&col) {
                return Ok(Some(Submission::Resume {
                    external_id: x.to_string(),
                    attempt: before.job.attempts,
                }));
            }
            let pending: Option<String> = conn
                .query_row(
                    "SELECT idempotency_key FROM rk_job_submissions WHERE job_id=?1 AND attempt=?2 AND state='pending'",
                    params![job_id, before.job.attempts],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(key) = pending {
                return Ok(Some(Submission::Submit {
                    attempt: before.job.attempts,
                    idempotency_key: key,
                    replay: true,
                }));
            }
            if before.job.attempts >= max_attempts.max(1) {
                return Ok(Some(Submission::Exhausted {
                    attempts: before.job.attempts,
                }));
            }
            let after = self.exec(conn, &before, &Transition::keep().count_attempt())?;
            let attempt = after.job.attempts;
            let key = format!("{job_id}:{attempt}");
            let t = self.cfg.now();
            conn.execute(
                "INSERT OR REPLACE INTO rk_job_submissions (job_id, attempt, idempotency_key, state, created_at, updated_at) VALUES (?1,?2,?3,'pending',?4,?4)",
                params![job_id, attempt, key, t],
            )?;
            Ok(Some(Submission::Submit {
                attempt,
                idempotency_key: key,
                replay: false,
            }))
        })
    }

    /// [`JobStore::accept_submission`](super::JobStore::accept_submission) on the caller's
    /// connection: store the external id of the current attempt (and optionally move).
    pub fn accept_submission(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        atomic(conn, || {
            let col = self.external_col()?.to_string();
            self.check_expect(conn, job_id, &expect)?;
            let before = self.load(conn, job_id)?;
            if before.job.is_terminal() {
                return Ok(None);
            }
            self.check_revision(&before, &expect)?;
            let t = Transition {
                to: to.map(Into::into),
                ..Transition::default()
            }
            .set(col, external_id);
            let after = self.exec(conn, &before, &t)?;
            conn.execute(
                "UPDATE rk_job_submissions SET state='accepted', external_id=?3, updated_at=?4 WHERE job_id=?1 AND attempt=?2",
                params![job_id, after.job.attempts, external_id, self.cfg.now()],
            )?;
            Ok(Some(after))
        })
    }

    /// [`JobStore::fail_submission`](super::JobStore::fail_submission) on the caller's
    /// connection: the current attempt is confirmed failed; forget the external id, record the
    /// error and optionally move.
    pub fn fail_submission(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        atomic(conn, || {
            let col = self.external_col()?.to_string();
            self.check_expect(conn, job_id, &expect)?;
            let before = self.load(conn, job_id)?;
            if before.job.is_terminal() {
                return Ok(None);
            }
            self.check_revision(&before, &expect)?;
            let t = Transition {
                to: to.map(Into::into),
                ..Transition::default()
            }
            .set(col, Value::Null)
            .error(Some(error.to_json_with(self.cfg.includes_retryable())));
            let after = self.exec(conn, &before, &t)?;
            conn.execute(
                "UPDATE rk_job_submissions SET state='failed', error_json=?3, updated_at=?4 WHERE job_id=?1 AND attempt=?2",
                params![job_id, before.job.attempts, error.to_json_with(self.cfg.includes_retryable()).to_string(), self.cfg.now()],
            )?;
            Ok(Some(after))
        })
    }

    pub(super) fn hold_submission_on(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: &Expect,
        error: &JobError,
        to: &str,
        pre: Pre<'_>,
    ) -> JobResult<Option<JobRecord>> {
        self.external_col()?;
        if !self.cfg.statuses.is_held(to) {
            return Err(JobError::bad_input(format!("{to} is not a held status")));
        }
        self.check_expect(conn, job_id, expect)?;
        let before = self.load(conn, job_id)?;
        if before.job.is_terminal() {
            return Ok(None);
        }
        self.check_revision(&before, expect)?;
        self.refuse_held(&before)?;
        pre(conn, job_id)?;
        let ej = error.to_json_with(self.cfg.includes_retryable());
        let t = Transition::to(to).error(Some(ej.clone()));
        let after = self.exec_in(conn, &before, &t, true)?;
        conn.execute(
            "UPDATE rk_job_submissions SET error_json=?3, updated_at=?4 WHERE job_id=?1 AND attempt=?2",
            params![job_id, before.job.attempts, ej.to_string(), self.cfg.now()],
        )?;
        add_event_on(
            &self.cfg,
            conn,
            job_id,
            None,
            "held",
            None,
            None,
            Some(&error.message),
        )?;
        Ok(Some(after))
    }

    /// [`JobStore::hold_submission`](super::JobStore::hold_submission) on the caller's
    /// connection: record `error` and park the job in the held status `to`, in the caller's
    /// transaction with `StoreHook::on_transition` and a `held` event. `Ok(None)` when the job
    /// is terminal; `illegal_transition` when it is already held.
    pub fn hold_submission(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        atomic(conn, || {
            self.hold_submission_on(conn, job_id, &expect, error, to, &nop)
        })
    }

    pub(super) fn resolve_on(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: &Expect,
        r: &Resolution,
        to: Option<&str>,
        pre: Pre<'_>,
    ) -> JobResult<JobRecord> {
        let model = &self.cfg.statuses;
        if matches!(r, Resolution::Resubmit) {
            match to {
                Some(t)
                    if model.is_known(t) && !StatusModel::is_terminal(t) && !model.is_held(t) => {}
                _ => {
                    return Err(JobError::bad_input(
                        "resubmit needs a known, non-terminal, non-held target status",
                    ))
                }
            }
        }
        self.check_expect(conn, job_id, expect)?;
        let before = self.load(conn, job_id)?;
        if !model.is_held(&before.job.status) {
            return Err(JobError::new(
                "illegal_transition",
                format!(
                    "job {job_id} is {}, not held; only a held job can be resolved",
                    before.job.status
                ),
            ));
        }
        self.check_revision(&before, expect)?;
        pre(conn, job_id)?;
        let includes = self.cfg.includes_retryable();
        let (t, sub_state, label) = match r {
            Resolution::Resubmit => {
                let mut t = Transition::to(to.unwrap_or_default());
                if let Some(col) = self.cfg.external_id.as_deref() {
                    t = t.set(col, Value::Null);
                }
                (t, "failed", "resubmit")
            }
            Resolution::Abandon(e) => (
                Transition::to(FAILED).error(Some(e.to_json_with(includes))),
                "failed",
                "abandon",
            ),
            Resolution::Adopt(v) => (
                Transition::to(COMPLETE).result(v.clone()).error(None),
                "accepted",
                "adopt",
            ),
        };
        let after = self.exec_in(conn, &before, &t, true)?;
        if matches!(r, Resolution::Resubmit) {
            // Running it again is the operator's decision: an uncertain job returns to `resume`.
            conn.execute(
                "UPDATE rk_job_meta SET recovery='resume' WHERE job_id=?1 AND recovery='uncertain'",
                [job_id],
            )?;
        }
        if self.cfg.external_id.is_some() {
            conn.execute(
                "UPDATE rk_job_submissions SET state=?3, updated_at=?4 WHERE job_id=?1 AND attempt=?2",
                params![job_id, before.job.attempts, sub_state, self.cfg.now()],
            )?;
        }
        add_event_on(
            &self.cfg,
            conn,
            job_id,
            None,
            "resolved",
            None,
            None,
            Some(label),
        )?;
        if let Some(h) = &self.cfg.hook {
            h.on_resolve(conn, &after, after.job.attempts, r)?;
        }
        Ok(after)
    }

    /// [`JobStore::resolve`](super::JobStore::resolve) on the caller's connection: settle a
    /// held job in the caller's transaction with `StoreHook::on_transition`,
    /// `StoreHook::on_resolve` and a `resolved` event. `illegal_transition` unless the job is
    /// in a held status.
    pub fn resolve(
        &self,
        conn: &Connection,
        job_id: &str,
        expect: Expect,
        r: &Resolution,
        to: Option<&str>,
    ) -> JobResult<JobRecord> {
        atomic(conn, || self.resolve_on(conn, job_id, &expect, r, to, &nop))
    }
}

#[cfg(test)]
mod restored_table_tests {
    #![cfg(feature = "store")]
    //! `JobTable` on a caller's connection or transaction: a caller-named table with extra unique
    //! constraints, the due-time query and the revision compare-and-swap.

    use std::sync::Arc;

    use crate::rusqlite::Connection;
    use crate::{
        Expect, Ext, ExtColumn, JobError, JobRecord, JobResult, JobStore, JobTable, NewJob,
        Resolution, StatusModel, StoreConfig, StoreHook, Submission, SubmitOptions, Transition,
        FAILED, REVISION_CONFLICT,
    };
    use serde_json::json;

    /// An app ledger that writes in the same transaction as each new job.
    struct Quota;

    impl StoreHook for Quota {
        fn on_create(&self, c: &Connection, j: &JobRecord) -> JobResult<()> {
            c.execute(
                "INSERT INTO quota (venture, used) VALUES (?1, 1) \
                 ON CONFLICT(venture) DO UPDATE SET used = used + 1",
                [j.ext_str("venture").unwrap_or("")],
            )?;
            Ok(())
        }
    }

    fn cfg(hook: bool) -> StoreConfig {
        let model = StatusModel::new("queued", ["queued", "publishing", "held"])
            .allow("queued", "publishing")
            .run_status(Some("publishing"))
            .hold("held");
        let mut c = StoreConfig::new()
            .jobs_table("publish_jobs")
            .column(ExtColumn::text("venture").not_null())
            .column(ExtColumn::text("channel").not_null())
            .column(ExtColumn::text("entry_id").not_null())
            .column(ExtColumn::text("provider_id"))
            .column(ExtColumn::text("next_attempt_at"))
            .unique(["venture", "channel", "entry_id"])
            .row_revision("revision")
            .due_column("next_attempt_at")
            .external_id("provider_id")
            .statuses(model)
            .app_schema("CREATE TABLE IF NOT EXISTS quota (venture TEXT PRIMARY KEY, used INTEGER NOT NULL);")
            .app_schema(
                "CREATE TABLE IF NOT EXISTS post_log (job_id TEXT NOT NULL REFERENCES publish_jobs(job_id), note TEXT NOT NULL);",
            );
        if hook {
            c = c.hook(Arc::new(Quota));
        }
        c
    }

    fn open(hook: bool) -> (tempfile::TempDir, Connection, JobTable) {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("app.sqlite")).unwrap();
        let table = JobTable::new(&cfg(hook)).unwrap();
        table.init_schema(&conn).unwrap();
        (dir, conn, table)
    }

    fn job(rid: &str) -> NewJob {
        NewJob {
            request_id: Some(rid.to_string()),
            kind: "publish".into(),
            request: json!({"rid": rid}),
        }
    }

    fn ext(venture: &str, channel: &str, entry: &str, next: Option<&str>) -> Ext {
        let mut x = Ext::new();
        x.insert("venture".into(), json!(venture));
        x.insert("channel".into(), json!(channel));
        x.insert("entry_id".into(), json!(entry));
        if let Some(n) = next {
            x.insert("next_attempt_at".into(), json!(n));
        }
        x
    }

    fn add(
        table: &JobTable,
        conn: &Connection,
        rid: &str,
        entry: &str,
        next: Option<&str>,
    ) -> JobResult<JobRecord> {
        table
            .enqueue(
                conn,
                &job(rid),
                &ext("v", "bluesky", entry, next),
                &SubmitOptions::default(),
            )
            .map(|s| s.record)
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn named_table_with_extra_unique_constraint() {
        let (_d, conn, table) = open(false);
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='jobs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0, "the default table is not created");
        assert_eq!(table.name(), "publish_jobs");

        add(&table, &conn, "r1", "e1", None).unwrap();
        add(&table, &conn, "r2", "e2", None).unwrap();
        // Same (venture, channel, entry_id) under another request id: the unique constraint refuses.
        assert!(add(&table, &conn, "r3", "e1", None).is_err());
        assert_eq!(count(&conn, "publish_jobs"), 2);
        // Same request id: deduplicated, not an error.
        let again = table
            .enqueue(
                &conn,
                &job("r1"),
                &ext("v", "bluesky", "e1", None),
                &SubmitOptions::default(),
            )
            .unwrap();
        assert!(again.deduplicated);
        // Schema init is idempotent.
        table.init_schema(&conn).unwrap();
        assert_eq!(count(&conn, "publish_jobs"), 2);
    }

    #[test]
    fn caller_transaction_rolls_back_job_and_app_row() {
        let (_d, mut conn, table) = open(false);
        {
            let tx = conn.transaction().unwrap();
            let rec = add(&table, &tx, "r1", "e1", None).unwrap();
            let id = rec.job.job_id.clone();
            table
                .transition(&tx, &id, Expect::new(), &Transition::to("publishing"))
                .unwrap()
                .unwrap();
            tx.execute("INSERT INTO quota (venture, used) VALUES ('v', 5)", [])
                .unwrap();
            tx.execute(
                "INSERT INTO post_log (job_id, note) VALUES (?1, 'queued')",
                [&id],
            )
            .unwrap();
            assert_eq!(count(&tx, "publish_jobs"), 1);
            // Dropped without commit: everything goes.
        }
        assert_eq!(count(&conn, "publish_jobs"), 0);
        assert_eq!(count(&conn, "quota"), 0);
        assert_eq!(count(&conn, "post_log"), 0);
        assert_eq!(count(&conn, "job_events"), 0);

        {
            let tx = conn.transaction().unwrap();
            let rec = add(&table, &tx, "r1", "e1", None).unwrap();
            assert_eq!(rec.job.status, "queued");
            table
                .transition(
                    &tx,
                    &rec.job.job_id,
                    Expect::new(),
                    &Transition::to("publishing"),
                )
                .unwrap()
                .unwrap();
            tx.execute("INSERT INTO quota (venture, used) VALUES ('v', 5)", [])
                .unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(count(&conn, "publish_jobs"), 1);
        assert_eq!(count(&conn, "quota"), 1);
        let rec = table.find_by_request(&conn, "r1").unwrap().unwrap();
        assert_eq!(rec.job.status, "publishing");
    }

    #[test]
    fn hook_writes_in_the_caller_transaction() {
        let (_d, mut conn, table) = open(true);
        {
            let tx = conn.transaction().unwrap();
            add(&table, &tx, "r1", "e1", None).unwrap();
            let used: i64 = tx
                .query_row("SELECT used FROM quota WHERE venture='v'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(used, 1, "the hook ran on the caller's transaction");
        }
        assert_eq!(count(&conn, "quota"), 0);
        assert_eq!(count(&conn, "publish_jobs"), 0);

        let tx = conn.transaction().unwrap();
        add(&table, &tx, "r1", "e1", None).unwrap();
        add(&table, &tx, "r2", "e2", None).unwrap();
        tx.commit().unwrap();
        let used: i64 = conn
            .query_row("SELECT used FROM quota WHERE venture='v'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(used, 2);
    }

    #[test]
    fn complete_fail_hold_and_resolve_on_a_caller_connection() {
        let (_d, mut conn, table) = open(false);

        let a = add(&table, &conn, "r1", "e1", None).unwrap();
        assert!(table
            .complete(&conn, &a.job.job_id, Expect::new(), &json!({"ok": true}))
            .unwrap());
        // Already terminal: nothing written.
        assert!(!table
            .complete(&conn, &a.job.job_id, Expect::new(), &json!({"ok": false}))
            .unwrap());
        assert_eq!(table.get(&conn, &a.job.job_id).unwrap().status, "complete");

        let b = add(&table, &conn, "r2", "e2", None).unwrap();
        assert!(table
            .fail(
                &conn,
                &b.job.job_id,
                Expect::new(),
                &JobError::new("boom", "failed")
            )
            .unwrap());
        assert_eq!(table.get(&conn, &b.job.job_id).unwrap().status, FAILED);

        let c = add(&table, &conn, "r3", "e3", None).unwrap();
        let id = c.job.job_id.clone();
        let sub = table
            .begin_submission(&conn, &id, Expect::new(), 3)
            .unwrap()
            .unwrap();
        assert!(matches!(
            sub,
            Submission::Submit {
                attempt: 1,
                replay: false,
                ..
            }
        ));

        // A hold that rolls back leaves the job where it was.
        {
            let tx = conn.transaction().unwrap();
            let held = table
                .hold_submission(
                    &tx,
                    &id,
                    Expect::new(),
                    &JobError::new("unknown", "outcome unknown"),
                    "held",
                )
                .unwrap()
                .unwrap();
            assert_eq!(held.job.status, "held");
        }
        assert_eq!(table.get(&conn, &id).unwrap().status, "queued");

        {
            let tx = conn.transaction().unwrap();
            table
                .hold_submission(
                    &tx,
                    &id,
                    Expect::new(),
                    &JobError::new("unknown", "outcome unknown"),
                    "held",
                )
                .unwrap()
                .unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(table.get(&conn, &id).unwrap().status, "held");
        // A held job leaves only through resolve.
        let err = table
            .transition(&conn, &id, Expect::new(), &Transition::to("publishing"))
            .unwrap_err();
        assert_eq!(err.code, "illegal_transition");

        let tx = conn.transaction().unwrap();
        let done = table
            .resolve(
                &tx,
                &id,
                Expect::new(),
                &Resolution::Abandon(JobError::new("gave_up", "not published")),
                None,
            )
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(done.job.status, FAILED);
    }

    #[test]
    fn due_query_orders_and_filters_with_injected_now() {
        let (_d, conn, table) = open(false);
        add(&table, &conn, "r1", "late", Some("2026-01-03T00:00:00Z")).unwrap();
        add(&table, &conn, "r2", "early", Some("2026-01-01T00:00:00Z")).unwrap();
        add(&table, &conn, "r3", "future", Some("2026-03-01T00:00:00Z")).unwrap();
        add(&table, &conn, "r4", "unset", None).unwrap();
        let done = add(&table, &conn, "r5", "done", Some("2026-01-02T00:00:00Z")).unwrap();
        table
            .complete(&conn, &done.job.job_id, Expect::new(), &json!({}))
            .unwrap();

        let now = json!("2026-01-31T00:00:00Z");
        let due = table.due(&conn, &now, 10).unwrap();
        let ids: Vec<&str> = due.iter().map(|r| r.ext_str("entry_id").unwrap()).collect();
        assert_eq!(ids, ["early", "late"]);

        let one = table.due(&conn, &now, 1).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].ext_str("entry_id"), Some("early"));

        // Nothing is due before the earliest time.
        assert!(table
            .due(&conn, &json!("2025-12-31T00:00:00Z"), 10)
            .unwrap()
            .is_empty());

        assert_eq!(
            table
                .due_with(&conn, &now, 10, Some(&["queued"]))
                .unwrap()
                .len(),
            2
        );
        assert!(table
            .due_with(&conn, &now, 10, Some(&["publishing"]))
            .unwrap()
            .is_empty());
        // A held or terminal status is never a runnable filter.
        assert_eq!(
            table
                .due_with(&conn, &now, 10, Some(&["held"]))
                .unwrap_err()
                .code,
            "bad_input"
        );
    }

    #[test]
    fn revision_compare_and_swap_returns_a_typed_conflict() {
        let (_d, conn, table) = open(false);
        let rec = add(&table, &conn, "r1", "e1", None).unwrap();
        let id = rec.job.job_id.clone();
        assert_eq!(table.revision_of(&rec), Some(0));

        let moved = table
            .transition(
                &conn,
                &id,
                Expect::new().revision(0),
                &Transition::to("publishing"),
            )
            .unwrap()
            .unwrap();
        assert_eq!(table.revision_of(&moved), Some(1));

        // A writer that still holds revision 0 is refused and nothing is written.
        let err = table
            .transition(
                &conn,
                &id,
                Expect::new().revision(0),
                &Transition::keep().set("provider_id", "stale"),
            )
            .unwrap_err();
        assert!(err.is_revision_conflict());
        assert_eq!(err.code, REVISION_CONFLICT);
        let now = table.record(&conn, &id).unwrap();
        assert_eq!(now.ext_str("provider_id"), None);
        assert_eq!(table.revision_of(&now), Some(1));

        let next = table
            .transition(
                &conn,
                &id,
                Expect::new().revision(1),
                &Transition::keep().set("provider_id", "p1"),
            )
            .unwrap()
            .unwrap();
        assert_eq!(next.ext_str("provider_id"), Some("p1"));
        assert_eq!(table.revision_of(&next), Some(2));

        // A write without a revision check still bumps it.
        let bumped = table
            .set_ext(&conn, &id, Expect::new(), &Ext::new())
            .unwrap();
        assert_eq!(table.revision_of(&bumped), Some(3));

        // The revision column is the store's own.
        let mut bad = Ext::new();
        bad.insert("revision".into(), json!(99));
        assert_eq!(
            table
                .set_ext(&conn, &id, Expect::new(), &bad)
                .unwrap_err()
                .code,
            "bad_input"
        );
    }

    #[test]
    fn store_and_table_share_the_same_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open_configured(dir.path().join("jobs.sqlite"), cfg(false)).unwrap();
        let (rec, _) = store
            .submit_ext(
                &job("r1"),
                &ext("v", "bluesky", "e1", Some("2026-01-01T00:00:00Z")),
            )
            .unwrap();
        let id = rec.job.job_id.clone();
        store
            .transition(&id, &Transition::to("publishing"))
            .unwrap()
            .unwrap();

        let seen = store.read(|c| store.table().record(c, &id)).unwrap();
        assert_eq!(seen.job.status, "publishing");
        assert_eq!(store.table().revision_of(&seen), Some(1));

        // Due, and in an unheld non-terminal status.
        let due = store.due(&json!("2026-02-01T00:00:00Z"), 5).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].job.job_id, id);

        // A compare-and-swap complete on the store's own connection, through the table.
        let done = store
            .write(|c| {
                store
                    .table()
                    .complete(c, &id, Expect::new().revision(1), &json!({"ok": true}))
            })
            .unwrap();
        assert!(done);
        assert_eq!(store.get(&id).unwrap().status, "complete");
    }

    /// A hook that rejects every new job, as a quota ledger over its limit would.
    struct Reject;

    impl StoreHook for Reject {
        fn on_create(&self, _: &Connection, _: &JobRecord) -> JobResult<()> {
            Err(JobError::new("quota_exceeded", "over quota"))
        }
    }

    #[test]
    fn rejected_on_create_leaves_no_committed_job_on_an_autocommit_connection() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("app.sqlite")).unwrap();
        let table = JobTable::new(&cfg(false).hook(Arc::new(Reject))).unwrap();
        table.init_schema(&conn).unwrap();
        assert!(conn.is_autocommit());

        let err = add(&table, &conn, "r1", "e1", None).unwrap_err();
        assert_eq!(err.code, "quota_exceeded");
        assert_eq!(count(&conn, "publish_jobs"), 0);
        assert!(conn.is_autocommit());
    }

    #[test]
    fn begin_run_fenced_returns_the_current_revision() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open_configured(dir.path().join("jobs.sqlite"), cfg(false)).unwrap();
        let (rec, _) = store
            .submit_ext(&job("r1"), &ext("v", "bluesky", "e1", None))
            .unwrap();
        let id = rec.job.job_id.clone();
        let (run, _) = store.begin_run_fenced(&id, true).unwrap().unwrap();
        let stored = store.read(|c| store.table().record(c, &id)).unwrap();
        assert_eq!(
            store.table().revision_of(&run),
            store.table().revision_of(&stored)
        );
        // The returned revision is usable for a compare-and-swap without a competing writer.
        let rev = store.table().revision_of(&run).unwrap();
        store
            .write(|c| {
                store.table().set_ext(
                    c,
                    &id,
                    Expect::new().revision(rev),
                    &ext("v", "bluesky", "e1", None),
                )
            })
            .unwrap();
    }
}

/// `JobTable::delete_terminal`: a terminal job and its crate-owned side rows go together on the
/// caller's connection; anything not terminal is refused; the caller's rollback restores it all;
/// no file is touched. Databases and files live in a temporary directory.
#[cfg(test)]
mod restored_table_delete_tests {
    #![cfg(feature = "store")]
    use std::path::{Path, PathBuf};

    use crate::rusqlite::Connection;
    use crate::{
        Expect, Ext, ExtColumn, JobError, JobTable, NewJob, Recovery, StatusModel, StoreConfig,
        SubmitOptions, Transition, CANCELLED, REVISION_CONFLICT, STALE_ATTEMPT,
    };
    use serde_json::json;

    fn cfg() -> StoreConfig {
        // `send_failed` is retryable (it can go back to `queued`): it is NOT terminal, whatever its
        // name suggests. Only complete, failed and cancelled are.
        let model = StatusModel::new("queued", ["queued", "sending", "send_failed", "held"])
            .allow("queued", "sending")
            .allow("sending", "send_failed")
            .allow("send_failed", "queued")
            .run_status(Some("sending"))
            .hold("held");
        StoreConfig::new()
            .jobs_table("mail_jobs")
            .column(ExtColumn::text("account").not_null())
            .column(ExtColumn::text("provider_id"))
            .external_id("provider_id")
            .row_revision("revision")
            .app_schema(
                "CREATE TABLE IF NOT EXISTS mail_note \
                 (job_id TEXT NOT NULL REFERENCES mail_jobs(job_id), note TEXT NOT NULL);",
            )
            .statuses(model)
    }

    fn open() -> (tempfile::TempDir, Connection, JobTable) {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("app.sqlite")).unwrap();
        let table = JobTable::new(&cfg()).unwrap();
        table.init_schema(&conn).unwrap();
        (dir, conn, table)
    }

    fn new_job(rid: &str) -> NewJob {
        NewJob {
            request_id: Some(rid.to_string()),
            kind: "mail".into(),
            request: json!({"rid": rid}),
        }
    }

    /// A queued job with one row in every crate-owned side table; its artifact points at a real
    /// file under `dir`. Returns the job id and that file.
    fn make_job(table: &JobTable, conn: &Connection, dir: &Path, rid: &str) -> (String, PathBuf) {
        let mut ext = Ext::new();
        ext.insert("account".into(), json!("acct"));
        let rec = table
            .enqueue(
                conn,
                &new_job(rid),
                &ext,
                &SubmitOptions::new().recovery(Recovery::Never),
            )
            .unwrap()
            .record;
        let id = rec.job.job_id;
        table
            .begin_submission(conn, &id, Expect::new(), 3)
            .unwrap()
            .unwrap();
        let file = dir.join(format!("{rid}.eml"));
        std::fs::write(&file, b"body").unwrap();
        conn.execute(
            "INSERT INTO job_events (job_id, at, status, stage, attempt) \
             VALUES (?1, '2026-01-01T00:00:00Z', 'queued', 'test', 0)",
            [&id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifacts (artifact_id, job_id, path, sha256, bytes, mime, created_at) \
             VALUES (?1, ?2, ?3, 'abc', 4, 'message/rfc822', '2026-01-01T00:00:00Z')",
            crate::rusqlite::params![format!("art-{rid}"), id, file.to_string_lossy().to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO rk_job_deleting (job_id, keep_files, started_at) VALUES (?1, 0, 'x')",
            [&id],
        )
        .unwrap();
        (id, file)
    }

    /// Row counts keyed by `job_id`: job, events, submissions, artifacts, meta, deleting mark.
    fn sides(conn: &Connection, id: &str) -> [i64; 6] {
        let n = |t: &str| -> i64 {
            conn.query_row(
                &format!("SELECT count(*) FROM {t} WHERE job_id=?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        [
            n("mail_jobs"),
            n("job_events"),
            n("rk_job_submissions"),
            n("artifacts"),
            n("rk_job_meta"),
            n("rk_job_deleting"),
        ]
    }

    fn finish(table: &JobTable, conn: &Connection, id: &str, how: &str) {
        match how {
            "complete" => assert!(table
                .complete(conn, id, Expect::new(), &json!({"ok": true}))
                .unwrap()),
            "failed" => assert!(table
                .fail(conn, id, Expect::new(), &JobError::new("boom", "failed"))
                .unwrap()),
            "cancelled" => {
                table
                    .transition(conn, id, Expect::new(), &Transition::to(CANCELLED))
                    .unwrap()
                    .unwrap();
            }
            other => panic!("unknown ending {other}"),
        }
    }

    #[test]
    fn a_terminal_job_goes_with_every_side_row_and_no_file() {
        for how in ["complete", "failed", "cancelled"] {
            let (dir, conn, table) = open();
            let (id, file) = make_job(&table, &conn, dir.path(), "r1");
            let (other, other_file) = make_job(&table, &conn, dir.path(), "r2");
            finish(&table, &conn, &id, how);
            assert_eq!(sides(&conn, &id), [1, 1, 1, 1, 1, 1], "{how}: seeded");

            let report = table.delete_terminal(&conn, &id, Expect::new()).unwrap();
            assert_eq!(report.jobs, vec![id.clone()], "{how}");
            assert_eq!(report.events, 1);
            assert_eq!(report.submissions, 1);
            assert_eq!(report.artifacts.len(), 1);
            assert_eq!(report.artifacts[0].job_id, id);
            assert_eq!(report.artifacts[0].path, file.to_string_lossy());

            assert_eq!(
                sides(&conn, &id),
                [0; 6],
                "{how}: job and every side row gone"
            );
            assert_eq!(
                sides(&conn, &other),
                [1; 6],
                "{how}: another job is untouched"
            );
            assert!(file.exists(), "{how}: the artifact file is left alone");
            assert!(other_file.exists());
            assert_eq!(
                table.get(&conn, &id).unwrap_err().code,
                "job_not_found",
                "{how}"
            );

            // Deleting it again is a not-found, not a silent success.
            assert_eq!(
                table
                    .delete_terminal(&conn, &id, Expect::new())
                    .unwrap_err()
                    .code,
                "job_not_found"
            );
        }
    }

    #[test]
    fn a_job_that_is_not_terminal_is_refused_and_nothing_is_written() {
        for status in ["queued", "sending", "send_failed", "held"] {
            let (dir, conn, table) = open();
            let (id, _file) = make_job(&table, &conn, dir.path(), "r1");
            let err = JobError::new("smtp", "temporary failure");
            match status {
                "queued" => {}
                "sending" => {
                    table
                        .transition(&conn, &id, Expect::new(), &Transition::to("sending"))
                        .unwrap()
                        .unwrap();
                }
                "send_failed" => {
                    for to in ["sending", "send_failed"] {
                        table
                            .transition(&conn, &id, Expect::new(), &Transition::to(to))
                            .unwrap()
                            .unwrap();
                    }
                }
                "held" => {
                    table
                        .hold_submission(&conn, &id, Expect::new(), &err, "held")
                        .unwrap()
                        .unwrap();
                }
                _ => unreachable!(),
            }
            assert_eq!(table.get(&conn, &id).unwrap().status, status);
            let before = sides(&conn, &id);
            let record = table.record(&conn, &id).unwrap();

            let refused = table
                .delete_terminal(&conn, &id, Expect::new())
                .unwrap_err();
            assert_eq!(refused.code, "illegal_transition", "{status}");
            assert!(refused.message.contains(status), "{}", refused.message);
            assert_eq!(sides(&conn, &id), before, "{status}: nothing was deleted");
            assert_eq!(
                table.record(&conn, &id).unwrap().to_value(),
                record.to_value(),
                "{status}"
            );
        }
    }

    #[test]
    fn the_fence_and_the_revision_are_checked() {
        let (dir, conn, table) = open();
        let (id, _file) = make_job(&table, &conn, dir.path(), "r1");
        finish(&table, &conn, &id, "complete");
        let rev = table
            .revision_of(&table.record(&conn, &id).unwrap())
            .unwrap();

        let stale = table
            .delete_terminal(&conn, &id, Expect::new().fenced(99))
            .unwrap_err();
        assert_eq!(stale.code, STALE_ATTEMPT);
        let conflict = table
            .delete_terminal(&conn, &id, Expect::new().revision(rev + 1))
            .unwrap_err();
        assert_eq!(conflict.code, REVISION_CONFLICT);
        assert_eq!(sides(&conn, &id), [1; 6], "refused deletes wrote nothing");

        table
            .delete_terminal(&conn, &id, Expect::new().revision(rev))
            .unwrap();
        assert_eq!(sides(&conn, &id), [0; 6]);
    }

    #[test]
    fn rolling_back_the_callers_transaction_restores_the_job_and_its_sides() {
        let (dir, mut conn, table) = open();
        let (id, file) = make_job(&table, &conn, dir.path(), "r1");
        finish(&table, &conn, &id, "complete");
        let record = table.record(&conn, &id).unwrap();

        {
            let tx = conn.transaction().unwrap();
            table.delete_terminal(&tx, &id, Expect::new()).unwrap();
            assert_eq!(sides(&tx, &id), [0; 6], "gone inside the transaction");
            // Dropped without commit.
        }
        assert_eq!(
            sides(&conn, &id),
            [1; 6],
            "rolled back: job and every side row are back"
        );
        assert_eq!(
            table.record(&conn, &id).unwrap().to_value(),
            record.to_value()
        );
        assert!(file.exists());

        {
            let tx = conn.transaction().unwrap();
            table.delete_terminal(&tx, &id, Expect::new()).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(sides(&conn, &id), [0; 6], "committed: gone");
        assert!(file.exists(), "still no file effect after the commit");
    }

    #[test]
    fn a_failing_delete_leaves_the_callers_transaction_usable_and_the_rows_intact() {
        let (dir, mut conn, table) = open();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        let (id, _file) = make_job(&table, &conn, dir.path(), "r1");
        finish(&table, &conn, &id, "complete");
        // An app row that references the job: the job-row delete fails after the side rows went.
        conn.execute(
            "INSERT INTO mail_note (job_id, note) VALUES (?1, 'keep me')",
            [&id],
        )
        .unwrap();

        let tx = conn.transaction().unwrap();
        assert!(table.delete_terminal(&tx, &id, Expect::new()).is_err());
        assert_eq!(
            sides(&tx, &id),
            [1; 6],
            "the nested savepoint rolled the side rows back with the failed job delete"
        );
        // The transaction is still open and writable.
        tx.execute("DELETE FROM mail_note WHERE job_id=?1", [&id])
            .unwrap();
        table.delete_terminal(&tx, &id, Expect::new()).unwrap();
        tx.commit().unwrap();
        assert_eq!(sides(&conn, &id), [0; 6]);
    }

    #[test]
    fn a_table_without_an_external_id_has_no_submissions_table_and_still_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("app.sqlite")).unwrap();
        let table = JobTable::new(&StoreConfig::new()).unwrap();
        table.init_schema(&conn).unwrap();
        let rec = table
            .enqueue(&conn, &new_job("r1"), &Ext::new(), &SubmitOptions::new())
            .unwrap()
            .record;
        let id = rec.job.job_id;
        let has_submissions: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='rk_job_submissions'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_submissions, 0);
        assert!(table
            .complete(&conn, &id, Expect::new(), &json!({}))
            .unwrap());
        let report = table.delete_terminal(&conn, &id, Expect::new()).unwrap();
        assert_eq!(report.jobs, vec![id.clone()]);
        assert_eq!(report.submissions, 0);
        assert_eq!(table.get(&conn, &id).unwrap_err().code, "job_not_found");
    }
}
