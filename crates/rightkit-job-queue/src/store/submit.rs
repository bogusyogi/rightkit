use super::*;

impl JobStore {
    /// Insert a job in the initial status, or return the existing one for the
    /// same `request_id` (the mapping lives in the same transaction as the row).
    /// Returns `(job, deduplicated)`.
    pub fn submit(&self, n: &NewJob) -> JobResult<(Job, bool)> {
        self.submit_ext(n, &Ext::new()).map(|(r, d)| (r.job, d))
    }

    /// [`JobStore::submit`] with extension column values. `StoreHook::on_create`
    /// runs in the insert transaction; its error rolls the insert back.
    pub fn submit_ext(&self, n: &NewJob, ext: &Ext) -> JobResult<(JobRecord, bool)> {
        self.submit_with(n, ext, &SubmitOptions::default())
            .map(|s| (s.record, s.deduplicated))
    }

    /// [`JobStore::submit_ext`] with a recovery class, a single-flight key and/or a prune bound,
    /// all applied in the one submit transaction.
    ///
    /// - A repeated `request_id` returns the existing job (`deduplicated`) and does nothing else:
    ///   no prune, no supersede, and the stored class of the original stands.
    /// - `prune` runs before the insert (so it never sees the new job or the jobs this submit
    ///   supersedes) and reports what it removed in [`Submitted::pruned`].
    /// - `single_flight(key)`: every non-terminal job stored with the same key is cancelled in
    ///   this transaction, with error code `superseded` naming the new job, a `superseded` event,
    ///   and `StoreHook::on_transition`. A job that has not started will never reach a handler. A
    ///   running one is cancelled in the database at once and its in-process [`CancelToken`] is set
    ///   after the commit; its handler keeps running until it next checks, and whatever it
    ///   returns is discarded (the job is already terminal). Nothing waits for it to stop: take
    ///   the job's [`crate::JobLocks`] lock to know its runner has gone. The new job is returned
    ///   at once and may be run immediately.
    pub fn submit_with(&self, n: &NewJob, ext: &Ext, opts: &SubmitOptions) -> JobResult<Submitted> {
        self.submit_with_id(n, ext, opts, None)
    }

    /// [`JobStore::submit_with`] under a chosen job id (`None`: a new one). A held admission
    /// (see `store/deferred.rs`) lands under the id it was given when it was admitted.
    pub(crate) fn submit_with_id(
        &self,
        n: &NewJob,
        ext: &Ext,
        opts: &SubmitOptions,
        preset_id: Option<&str>,
    ) -> JobResult<Submitted> {
        let (names, vals) = self.table.encode_new_ext(ext)?;
        if opts.single_flight.as_deref() == Some("") {
            return Err(JobError::bad_input("single-flight key is empty"));
        }
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        if let Some(rid) = &n.request_id {
            let found = tx
                .query_row(
                    &format!(
                        "SELECT {} FROM {} WHERE request_id=?1",
                        self.table.select(),
                        self.jt()
                    ),
                    [rid],
                    |r| self.record_row(r),
                )
                .optional()?;
            if let Some(j) = found {
                return Ok(Submitted {
                    record: j,
                    deduplicated: true,
                    superseded: vec![],
                    pruned: PruneReport::default(),
                });
            }
        }
        let pruned = match &opts.prune {
            Some(p) => self.prune_in(&tx, p)?,
            None => PruneReport::default(),
        };
        let (rec, superseded) = self
            .table
            .insert_flow(&tx, n, opts, preset_id, &names, vals)?;
        tx.commit()?;
        drop(conn);
        for old_id in &superseded {
            self.settle(old_id, true);
        }
        for gone in &pruned.jobs {
            self.settle(gone, false);
        }
        self.after_write();
        Ok(Submitted {
            record: rec,
            deduplicated: false,
            superseded,
            pruned,
        })
    }

    /// Record a submission that was refused before it could run (for example an entitlement
    /// check the app made first) as a `failed` job carrying `error`, so it shows in the job list
    /// with its reason. The insert, `StoreHook::on_create`, the move to `failed`
    /// (`StoreHook::on_transition`) and a `rejected` event commit in one transaction: a crash
    /// never leaves a runnable job behind. A repeated `request_id` returns the existing job
    /// unchanged. Nothing is ever handed to a handler.
    pub fn submit_rejected(&self, n: &NewJob, ext: &Ext, error: &JobError) -> JobResult<JobRecord> {
        let (names, vals) = self.table.encode_new_ext(ext)?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        if let Some(rid) = &n.request_id {
            if let Some(j) = self.table.find_by_request(&tx, rid)? {
                return Ok(j);
            }
        }
        let (id, rec) = self.table.insert_new(&tx, n, &names, vals, None)?;
        let t =
            Transition::to(FAILED).error(Some(error.to_json_with(self.cfg.includes_retryable())));
        let after = self.exec(&tx, &rec, &t)?;
        add_event_on(
            &self.cfg,
            &tx,
            &id,
            None,
            "rejected",
            None,
            None,
            Some(&error.message),
        )?;
        tx.commit()?;
        drop(conn);
        self.settle(&id, false);
        self.after_write();
        Ok(after)
    }

    /// The recovery class stored with the job (`Resume` for any job without one).
    pub fn recovery(&self, job_id: &str) -> JobResult<Recovery> {
        Ok(self.run_class(job_id)?.0)
    }

    /// `(recovery class, attempt generation)`; generation 0 means no attempt ever began.
    pub(crate) fn run_class(&self, job_id: &str) -> JobResult<(Recovery, i64)> {
        self.c()
            .query_row(
                &format!(
                    "SELECT j.attempt_gen, m.recovery FROM {} j \
                     LEFT JOIN rk_job_meta m ON m.job_id=j.job_id WHERE j.job_id=?1",
                    self.jt()
                ),
                [job_id],
                |r| {
                    let gen: i64 = r.get(0)?;
                    let rec: Option<String> = r.get(1)?;
                    Ok((
                        rec.as_deref().map_or(Recovery::Resume, Recovery::parse),
                        gen,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| JobError::new("job_not_found", format!("no such job: {job_id}")))
    }

    /// Fail a started `Recovery::Never` job whose runner is gone: terminal `failed` with the
    /// `interrupted` error and an `interrupted` event, in one transaction with the hook.
    /// `Ok(None)` when the job is already terminal.
    pub(crate) fn interrupt(&self, job_id: &str) -> JobResult<Option<(Job, Event)>> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let before = self.load(&tx, job_id)?;
        if before.job.is_terminal() || self.cfg.statuses.is_held(&before.job.status) {
            return Ok(None);
        }
        let class: Option<String> = tx
            .query_row(
                "SELECT recovery FROM rk_job_meta WHERE job_id=?1",
                [job_id],
                |r| r.get(0),
            )
            .optional()?;
        let uncertain = class.as_deref().map(Recovery::parse) == Some(Recovery::Uncertain);
        let (err, to, stage) = if uncertain {
            (JobError::uncertain(job_id), UNCERTAIN, "uncertain")
        } else {
            (JobError::interrupted(job_id), FAILED, "interrupted")
        };
        let t = Transition::to(to).error(Some(err.to_json_with(self.cfg.includes_retryable())));
        let after = self.exec(&tx, &before, &t)?;
        let ev = add_event_on(
            &self.cfg,
            &tx,
            job_id,
            None,
            stage,
            None,
            None,
            Some(&err.message),
        )?;
        tx.commit()?;
        drop(conn);
        if !uncertain {
            self.settle(job_id, false);
        }
        Ok(Some((after.job, ev)))
    }

    /// Claim the next owner epoch (`StoreConfig::owner_epochs`) in one committed transaction and
    /// return it; see [`JobTable::claim_owner_epoch`]. Call it once when the process that owns
    /// the store starts, before any runner leases a job: every attempt of an older owner is
    /// fenced out with `stale_attempt`.
    pub fn claim_owner_epoch(&self) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let epoch = self.table.claim_owner_epoch(&tx)?;
        tx.commit()?;
        Ok(epoch)
    }

    /// The current owner epoch (0 before the first claim).
    pub fn owner_epoch(&self) -> JobResult<i64> {
        self.table.owner_epoch(&self.c())
    }

    /// Append an outbox event in its own transaction (`StoreConfig::outbox`). To commit it with
    /// other writes, use [`JobTable::outbox_append`] on your own transaction.
    pub fn outbox_append(
        &self,
        topic: &str,
        job_id: Option<&str>,
        payload: &Value,
    ) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let seq = self.table.outbox_append(&tx, topic, job_id, payload)?;
        tx.commit()?;
        Ok(seq)
    }

    /// Entries past `after`, oldest first; see [`JobTable::outbox_read`].
    pub fn outbox_read(&self, after: i64, limit: usize) -> JobResult<Vec<OutboxEntry>> {
        self.table.outbox_read(&self.c(), after, limit)
    }

    /// Entries `consumer` has not yet published; see [`JobTable::outbox_pending`].
    pub fn outbox_pending(&self, consumer: &str, limit: usize) -> JobResult<Vec<OutboxEntry>> {
        self.table.outbox_pending(&self.c(), consumer, limit)
    }

    /// Record `consumer` as published up to `seq`; see [`JobTable::outbox_advance`].
    pub fn outbox_advance(&self, consumer: &str, seq: i64) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let at = self.table.outbox_advance(&tx, consumer, seq)?;
        tx.commit()?;
        Ok(at)
    }

    /// Remove what every consumer has published; see [`JobTable::outbox_prune`].
    pub fn outbox_prune(&self) -> JobResult<usize> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let n = self.table.outbox_prune(&tx)?;
        tx.commit()?;
        Ok(n)
    }

    /// The in-memory cancel flag of `job_id` (created on first use). [`JobStore::cancel`], a
    /// single-flight supersede and [`crate::JobControl::is_cancelled`] set it; it is dropped from
    /// the registry when the job reaches a terminal state (clones stay valid).
    pub fn cancel_token(&self, job_id: &str) -> CancelToken {
        self.cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(job_id.to_string())
            .or_default()
            .clone()
    }

    pub(crate) fn release_cancel_token(&self, job_id: &str) {
        self.cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
    }

    /// A job reached a terminal state (or was removed): set its cancel flag when it was
    /// cancelled, forget its in-memory bookkeeping.
    pub(super) fn settle(&self, job_id: &str, cancelled: bool) {
        let flag = self
            .cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
        if let (true, Some(t)) = (cancelled, flag) {
            t.set();
        }
        self.prog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
    }

    // ------------------------------------------------------------- prune ----

    /// Remove terminal jobs matching `policy` (older than `older_than`, or beyond the
    /// `keep_latest` newest) with their events, artifact rows, submission rows and recovery
    /// metadata, in one transaction; the job row and its result go last. Non-terminal jobs are
    /// never touched. Artifact files are not deleted: see [`PruneReport`]. A policy with no limit
    /// is refused (`bad_input`) rather than meaning "everything".
    ///
    /// A terminal row is kept while the runner that wrote its terminal state is still announcing
    /// it (the lifecycle event and the sink call of `Runner::run`), so a prune made from a sink
    /// callback, another thread or a store hook cannot remove a row before its terminal
    /// notification has gone out. This guard lives in the process that runs the job; another
    /// process pruning the same file is not held back.
    pub fn prune(&self, policy: &PrunePolicy) -> JobResult<PruneReport> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let report = self.prune_in(&tx, policy)?;
        tx.commit()?;
        drop(conn);
        for id in &report.jobs {
            self.settle(id, false);
        }
        Ok(report)
    }

    /// Terminal rows only: an active job is never listed, counted or removed. A terminal row
    /// whose runner is still announcing it (a [`DeliveryPin`] is held) stays, but still counts
    /// toward `keep_latest` and `keep_total` so the newest rows keep their place.
    pub(super) fn prune_in(
        &self,
        conn: &Connection,
        policy: &PrunePolicy,
    ) -> JobResult<PruneReport> {
        if policy.older_than.is_none()
            && policy.keep_latest.is_none()
            && policy.keep_total.is_none()
        {
            return Err(JobError::bad_input(
                "prune policy needs older_than, keep_latest and/or keep_total",
            ));
        }
        let announcing = self.delivering_ids();
        let cutoff = policy.older_than.map(|d| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|n| n.as_secs() as i64)
                .unwrap_or(0);
            format_utc(secs.saturating_sub(d.as_secs().min(i64::MAX as u64) as i64))
        });
        let doomed: Vec<String> = {
            let mut st = conn.prepare(&format!(
                "SELECT job_id, updated_at FROM {} WHERE status IN ('complete','failed','cancelled') \
                 ORDER BY created_at DESC, rowid DESC",
                self.jt()
            ))?;
            let rows = st
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .enumerate()
                .filter(|(rank, (_, updated))| {
                    policy.keep_latest.is_some_and(|k| *rank >= k)
                        || policy.keep_total.is_some_and(|k| *rank >= k)
                        || cutoff.as_deref().is_some_and(|c| updated.as_str() < c)
                })
                .map(|(_, (id, _))| id)
                .filter(|id| !announcing.contains(id))
                .collect()
        };
        self.remove_jobs(conn, doomed)
    }

    /// Delete `doomed` jobs with their events, artifact rows, submission rows and recovery
    /// metadata on `conn`, reporting what went; the job rows go last.
    pub(super) fn remove_jobs(
        &self,
        conn: &Connection,
        doomed: Vec<String>,
    ) -> JobResult<PruneReport> {
        let mut report = PruneReport::default();
        for id in &doomed {
            let mut st =
                conn.prepare(&self.art_sql("WHERE job_id=?1 ORDER BY created_at, rowid"))?;
            let rows = st
                .query_map([id], artifact_row)?
                .collect::<Result<Vec<_>, _>>()?;
            report.artifacts.extend(rows);
        }
        for id in &doomed {
            report.events += conn.execute("DELETE FROM job_events WHERE job_id=?1", [id])?;
            if self.cfg.external_id.is_some() {
                report.submissions +=
                    conn.execute("DELETE FROM rk_job_submissions WHERE job_id=?1", [id])?;
            }
            conn.execute(
                &format!("DELETE FROM {} WHERE job_id=?1", self.cfg.artifacts.table),
                [id],
            )?;
            conn.execute("DELETE FROM rk_job_meta WHERE job_id=?1", [id])?;
            if self.cfg.outbox {
                conn.execute("DELETE FROM rk_outbox WHERE job_id=?1", [id])?;
            }
            conn.execute("DELETE FROM rk_job_deleting WHERE job_id=?1", [id])?;
        }
        for id in &doomed {
            conn.execute(&format!("DELETE FROM {} WHERE job_id=?1", self.jt()), [id])?;
        }
        report.jobs = doomed;
        Ok(report)
    }
}
