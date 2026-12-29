use super::*;

impl JobStore {
    /// Record a non-fatal error without changing status (paused, recoverable).
    pub fn record_error(&self, job_id: &str, error: &JobError) -> JobResult<()> {
        self.record_error_in(job_id, None, error, false)?;
        Ok(())
    }

    /// [`JobStore::record_error`] for the attempt holding `generation` (fenced).
    pub fn record_error_fenced(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
    ) -> JobResult<()> {
        self.record_error_in(job_id, Some(generation), error, false)?;
        Ok(())
    }

    /// The error of a run about to pause: like [`JobStore::record_error_fenced`], but a job that
    /// is already terminal (cancelled meanwhile) is left as it is, decided in the same
    /// transaction as the write. `false` when nothing was written for that reason.
    pub(crate) fn record_pause_error(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
    ) -> JobResult<bool> {
        self.record_error_in(job_id, Some(generation), error, true)
    }

    pub(super) fn record_error_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
        unless_terminal: bool,
    ) -> JobResult<bool> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, fence)?;
        if unless_terminal && self.load(&tx, job_id)?.job.is_terminal() {
            return Ok(false);
        }
        self.flush_pending_in(&tx, job_id)?;
        tx.execute(
            &format!(
                "UPDATE {} SET error_json=?2, updated_at=?3{} WHERE job_id=?1",
                self.jt(),
                self.table.rev_bump()
            ),
            params![
                job_id,
                error
                    .to_json_with(self.cfg.includes_retryable())
                    .to_string(),
                self.cfg.now()
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.after_write();
        Ok(true)
    }

    pub fn fail(&self, job_id: &str, error: &JobError) -> JobResult<bool> {
        self.fail_in(job_id, None, error)
    }

    /// [`JobStore::fail`] for the attempt holding `generation` (fenced).
    pub fn fail_fenced(&self, job_id: &str, generation: i64, error: &JobError) -> JobResult<bool> {
        self.fail_in(job_id, Some(generation), error)
    }

    pub(super) fn fail_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
    ) -> JobResult<bool> {
        Ok(self
            .transition_in(
                job_id,
                fence,
                &Transition::to(FAILED)
                    .error(Some(error.to_json_with(self.cfg.includes_retryable()))),
            )?
            .is_some())
    }

    /// Complete with a result. False if the job went terminal (cancelled) first.
    pub fn complete(&self, job_id: &str, result: &Value) -> JobResult<bool> {
        self.complete_in(job_id, None, result)
    }

    /// [`JobStore::complete`] for the attempt holding `generation` (fenced).
    pub fn complete_fenced(
        &self,
        job_id: &str,
        generation: i64,
        result: &Value,
    ) -> JobResult<bool> {
        self.complete_in(job_id, Some(generation), result)
    }

    pub(super) fn complete_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        result: &Value,
    ) -> JobResult<bool> {
        Ok(self
            .transition_in(
                job_id,
                fence,
                &Transition::to(COMPLETE).result(result.clone()).error(None),
            )?
            .is_some())
    }

    /// Cancel a job. A terminal job and a held job (see [`StatusModel::hold`]) are returned
    /// unchanged: a held job waits for [`JobStore::resolve`].
    pub fn cancel(&self, job_id: &str) -> JobResult<Job> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let before = self.load(&tx, job_id)?;
        if before.job.is_terminal() || self.cfg.statuses.is_held(&before.job.status) {
            return Ok(before.job);
        }
        self.flush_pending_in(&tx, job_id)?;
        let after = self.exec(&tx, &before, &Transition::to(CANCELLED))?;
        tx.commit()?;
        drop(conn);
        self.settle(job_id, true);
        self.after_write();
        Ok(after.job)
    }

    pub fn is_cancelled(&self, job_id: &str) -> JobResult<bool> {
        Ok(self.get(job_id)?.status == CANCELLED)
    }

    // ------------------------------------------------ external submissions ----

    pub(super) fn external_col(&self) -> JobResult<&str> {
        self.table.external_col()
    }

    /// Decide, in one write transaction, how to drive the job's external
    /// submission so a crash or restart never double-submits:
    ///
    /// - stored external id: [`Submission::Resume`] (poll; never resubmit);
    /// - the current attempt was counted but never accepted or failed (the
    ///   process died mid-submit): [`Submission::Submit`] with `replay: true`
    ///   and the SAME idempotency key, no new attempt, no hook;
    /// - attempts used up: [`Submission::Exhausted`];
    /// - otherwise count a new attempt (`StoreHook::on_attempt`, e.g. a spend
    ///   reservation, in the same transaction) and record it `pending`.
    ///
    /// `Ok(None)` when the job is terminal.
    pub fn begin_submission(
        &self,
        job_id: &str,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        self.begin_submission_in(job_id, None, max_attempts)
    }

    /// [`JobStore::begin_submission`] for the attempt holding `generation` (fenced).
    pub fn begin_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        self.begin_submission_in(job_id, Some(generation), max_attempts)
    }

    pub(super) fn begin_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out =
            self.table
                .begin_submission(&tx, job_id, Expect::fence_only(fence), max_attempts)?;
        tx.commit()?;
        Ok(out)
    }

    /// The external system accepted the current attempt: store its id (and
    /// optionally move, e.g. `submitted -> running`) in one transaction.
    pub fn accept_submission(
        &self,
        job_id: &str,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.accept_submission_in(job_id, None, external_id, to)
    }

    /// [`JobStore::accept_submission`] for the attempt holding `generation` (fenced).
    pub fn accept_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.accept_submission_in(job_id, Some(generation), external_id, to)
    }

    pub(super) fn accept_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = self.table.accept_submission(
            &tx,
            job_id,
            Expect::fence_only(fence),
            external_id,
            to,
        )?;
        tx.commit()?;
        Ok(out)
    }

    /// The current attempt is confirmed failed (or was rejected): forget the
    /// external id so the next [`JobStore::begin_submission`] counts a new
    /// attempt, record the error, and optionally move (e.g. `running -> submitted`).
    pub fn fail_submission(
        &self,
        job_id: &str,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.fail_submission_in(job_id, None, error, to)
    }

    /// [`JobStore::fail_submission`] for the attempt holding `generation` (fenced).
    pub fn fail_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.fail_submission_in(job_id, Some(generation), error, to)
    }

    pub(super) fn fail_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = self
            .table
            .fail_submission(&tx, job_id, Expect::fence_only(fence), error, to)?;
        tx.commit()?;
        Ok(out)
    }

    pub(super) fn refuse_held(&self, rec: &JobRecord) -> JobResult<()> {
        self.table.refuse_held(rec)
    }

    /// The outcome of the current submission attempt is unknown (the request may or may not
    /// have reached the outside system): record `error` and park the job in the held status
    /// `to` (declared with [`StatusModel::hold`]), in one transaction with
    /// `StoreHook::on_transition` and a `held` event. The submission row stays `pending` (with
    /// the error stored on it), so the attempt and anything the hook reserved for it stay
    /// counted. The status model's `allow` table is not consulted: any non-held, non-terminal
    /// job may be held. From here only [`JobStore::resolve`] moves the job. `Ok(None)` when the
    /// job is terminal; `illegal_transition` when it is already held.
    pub fn hold_submission(
        &self,
        job_id: &str,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        self.hold_submission_in(job_id, None, error, to)
    }

    /// [`JobStore::hold_submission`] for the attempt holding `generation` (fenced).
    pub fn hold_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        self.hold_submission_in(job_id, Some(generation), error, to)
    }

    pub(super) fn hold_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = self.table.hold_submission_on(
            &tx,
            job_id,
            &Expect::fence_only(fence),
            error,
            to,
            &|c, id| self.flush_pending_in(c, id),
        )?;
        if out.is_some() {
            tx.commit()?;
        }
        Ok(out)
    }

    /// Settle a held job, in one transaction with `StoreHook::on_transition` and
    /// `StoreHook::on_resolve` (so an app ledger keeps or releases its reservation atomically)
    /// and a `resolved` event. `illegal_transition` unless the job is in a held status.
    ///
    /// - [`Resolution::Resubmit`]: the current submission row becomes `failed`, the external id
    ///   is cleared and the job moves to `to`, which is required (`bad_input` without it) and
    ///   must be a known, non-terminal, non-held status; the next
    ///   [`JobStore::begin_submission`] counts one new attempt.
    /// - [`Resolution::Abandon`]: the job ends `failed` with that error; the submission row
    ///   becomes `failed`.
    /// - [`Resolution::Adopt`]: the job ends `complete` with that result and no error; the
    ///   submission row becomes `accepted`.
    ///
    /// `to` is ignored by the last two. A hook error rolls everything back and the job stays held.
    pub fn resolve(&self, job_id: &str, r: &Resolution, to: Option<&str>) -> JobResult<JobRecord> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let after = self
            .table
            .resolve_on(&tx, job_id, &Expect::default(), r, to, &|c, id| {
                self.flush_pending_in(c, id)
            })?;
        tx.commit()?;
        drop(conn);
        if after.job.is_terminal() {
            self.settle(job_id, false);
        }
        Ok(after)
    }

    /// Submission attempts recorded for a job, oldest first.
    pub fn submissions(&self, job_id: &str) -> JobResult<Vec<SubmissionRecord>> {
        self.external_col()?;
        let conn = self.c();
        let mut st = conn.prepare(
            "SELECT job_id, attempt, idempotency_key, state, external_id FROM rk_job_submissions WHERE job_id=?1 ORDER BY attempt",
        )?;
        let v = st
            .query_map([job_id], |r| {
                Ok(SubmissionRecord {
                    job_id: r.get(0)?,
                    attempt: r.get(1)?,
                    idempotency_key: r.get(2)?,
                    state: r.get(3)?,
                    external_id: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// A consumer confirms it has taken a completed job's result. The first consumer wins: a
    /// later or concurrent call changes nothing, and the returned `acked_by` names the winner.
    pub fn ack(&self, job_id: &str, consumer: &str) -> JobResult<Job> {
        let j = self.get(job_id)?;
        if j.status != COMPLETE {
            return Err(JobError::new(
                "not_complete",
                format!(
                    "job {job_id} is {}, only complete jobs can be acknowledged",
                    j.status
                ),
            ));
        }
        if j.acked_by.is_none() {
            self.c().execute(
                &format!(
                    "UPDATE {} SET acked_by=?2, acked_at=?3, updated_at=?3{} \
                     WHERE job_id=?1 AND acked_by IS NULL",
                    self.jt(),
                    self.table.rev_bump()
                ),
                params![job_id, consumer, self.cfg.now()],
            )?;
        }
        self.get(job_id)
    }

    /// Append a progress event (oldest beyond [`MAX_EVENTS`] are dropped).
    /// Status and attempt are read from the job row.
    pub fn add_event(
        &self,
        job_id: &str,
        stage: &str,
        progress: Option<f64>,
        message: Option<&str>,
    ) -> JobResult<Event> {
        self.add_event_with(job_id, None, stage, None, progress, message)
    }

    /// [`JobStore::add_event`] for the attempt holding `generation` (fenced):
    /// a stale attempt's progress never reaches the event stream.
    pub fn add_event_fenced(
        &self,
        job_id: &str,
        generation: i64,
        stage: &str,
        progress: Option<f64>,
        message: Option<&str>,
    ) -> JobResult<Event> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, Some(generation))?;
        self.flush_pending_in(&tx, job_id)?;
        let ev = add_event_on(&self.cfg, &tx, job_id, None, stage, None, progress, message)?;
        tx.commit()?;
        drop(conn);
        self.after_write();
        Ok(ev)
    }
}
