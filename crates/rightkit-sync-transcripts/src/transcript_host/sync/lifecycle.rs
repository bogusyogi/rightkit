//! Construction, accessors, wakes and admission.

use super::*;

impl TranscriptSync {
    /// Validate `config` and build the instance. Nothing runs and no process starts until
    /// [`start`](Self::start) or the first pass.
    pub fn new(
        config: TranscriptSyncConfig,
        host: Arc<dyn TranscriptHost>,
        transport: Arc<dyn SyncTransport>,
    ) -> Result<Arc<Self>, String> {
        config.validate()?;
        let TranscriptSyncConfig {
            profile,
            consent_file,
            local_source,
            account_changed_message,
            scope_unavailable_message,
            max_history_rows,
            scheduler,
            event_sink,
            spawn,
        } = config;
        let paths = Arc::new(StatePaths {
            host: Arc::clone(&host),
            transport: Arc::clone(&transport),
            files: profile.files.clone(),
        });
        let outbox_lock = Arc::new(Mutex::new(()));
        let consent = Arc::new(ConsentStore {
            host: Arc::clone(&host),
            fence_file: fence_file_name(&consent_file),
            revocation_incomplete: AtomicBool::new(false),
            stop_unverified: AtomicBool::new(false),
            disable_requests: AtomicU64::new(0),
            stop_gate: Mutex::new(()),
            seen_epoch: AtomicU64::new(0),
            file: consent_file,
            outbox_file: paths.env(&profile.files.outbox),
            outbox_lock: Arc::clone(&outbox_lock),
            account_changed_message,
            lock: Mutex::new(()),
        });
        let guard = Arc::new(LedgerGuard::new(paths.env(&profile.files.ledger)));
        Ok(Arc::new(Self {
            profile,
            local_source,
            max_history_rows,
            event_sink,
            scope_unavailable_message,
            host,
            transport,
            paths,
            consent,
            scheduler: Arc::new(Scheduler::new(scheduler, spawn)),
            engine: Mutex::new(None),
            guard,
            window: Arc::new(RemoteWindow::new()),
            deferred_uploads: Arc::new(AtomicUsize::new(0)),
            sync_lock: tokio::sync::Mutex::new(()),
            outbox_lock,
            feed_watch: Mutex::new(FeedWatch::default()),
            not_before: Mutex::new(None),
            suppressed: Arc::new(Mutex::new(BTreeSet::new())),
            last_pass: Mutex::new(None),
            run_progress: Mutex::new(RunProgress::default()),
            recovery_flag: Mutex::new(None),
        }))
    }

    // ----- small accessors used by the scheduler and by the host -----

    pub(crate) fn emit(&self, name: &str, detail: &str) {
        (self.event_sink)(name, &super::super::safe_detail(detail));
    }

    pub(crate) fn busy_reason(&self) -> Option<&'static str> {
        self.host.busy_reason()
    }

    pub(crate) fn native_observer(&self) -> Option<Arc<dyn NativeObserver>> {
        self.transport.native_observer()
    }

    pub(crate) fn notify_downloaded(&self, count: u32) {
        self.host.downloaded(count);
    }

    /// Whether the user has opted in on this device. Reads the consent file (one bounded read).
    pub fn sync_enabled(&self) -> bool {
        self.consent.enabled()
    }

    /// The account scope the consent was authorized for.
    pub fn authorized_scope(&self) -> Option<String> {
        self.consent.authorized_scope()
    }

    /// Whether a consent file exists, i.e. the user has made a choice either way.
    pub fn has_local_choice(&self) -> bool {
        self.consent.path().exists()
    }

    /// The in-process consent epoch: moves on every enable, disable and stop. The DURABLE epoch
    /// (consent file) is separate and fences the outbox.
    pub fn consent_generation(&self) -> u64 {
        self.scheduler.consent_generation()
    }

    /// Trusted durable recovery provenance. Unlike `consent_generation`, this epoch survives
    /// restart and changes with every durable consent/account transition.
    pub fn recovery_consent(&self) -> Option<crate::recovery_marker::RecoveryConsent> {
        let _guard = self.consent.transition_guard().ok()?;
        let state = self.consent.recovery_state().ok()??;
        Some(crate::recovery_marker::RecoveryConsent {
            scope: state.scope.authorized_scope?,
            epoch: state.epoch,
        })
    }

    /// Admit a recovery marker commit against both its durable provenance and this pull's
    /// runtime receipt. The consent transition lock orders admitted marker I/O before durable
    /// revoke/account writes. `stop_gate` protects only admission: cancellation remains immediate
    /// while an already-admitted marker commit finishes. The callback must only commit its marker;
    /// replacement verification and any store reopen must happen before calling this method.
    pub fn commit_recovery_if_authorized(
        &self,
        receipt: &crate::recovery_marker::ReplayReceipt,
        consent: &crate::recovery_marker::RecoveryConsent,
        commit: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        self.consent
            .commit_recovery_if_authorized(&self.scheduler, receipt, consent, commit)
    }

    /// Durable local work exists. Any thread; does not touch the disk or any lock but a latch.
    pub fn notify_local_change(&self) {
        self.scheduler.request(PUSH);
    }

    /// Remote work may exist (native event, history recovery).
    pub fn notify_remote_change(&self) {
        self.scheduler.request(PULL);
    }

    pub(crate) fn notify_reconcile(&self) {
        self.scheduler.request(PUSH | PULL);
    }

    /// Wake a deferred cycle after the host's activity gate ended.
    pub fn wake(&self) {
        self.scheduler.wake();
    }

    /// Start the event-driven coordinator. Startup, local durable changes, native notifications
    /// and lifecycle recovery all wake the one coordinator. Calling it again requests a
    /// reconcile. Needs the host runtime to be running (see `Spawner`).
    pub fn start(self: &Arc<Self>) {
        self.scheduler.start(self);
    }

    /// Stop the coordinator and disable the transport so an in-flight pass cancels itself.
    /// Non-blocking: it does not wait for a pass (a pass can be inside a helper call for up to
    /// the transport's request timeout) and does not touch the consent file. Idempotent.
    pub fn shutdown(&self) {
        {
            let _gate = self
                .consent
                .stop_gate
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.scheduler.stop();
        }
        // Not verifiable here (no transition lock, non-blocking): a failed stop request is
        // recorded so the status never reads as a verified stop.
        if self.transport.set_enabled(false).is_err() {
            self.consent.stop_unverified.store(true, Ordering::Release);
        }
        if let Some(native) = self.transport.native_observer() {
            native.set_enabled(false);
        }
    }

    // ----- deletion outbox -----
    //
    // The outbox file (`outbox.rs`) is the durable owner of every local deletion until the remote
    // acknowledged it. The engine ledger only carries the active account's in-flight copy.
    //
    // Write order for one deletion, and what a crash leaves behind:
    //   1. `enqueue_deleted_ids`: outbox file replaced atomically with the entry, under the
    //      account the deletion provably belongs to, or in the unverified partition. Crash
    //      before: the delete command failed and the caller saw `Err`; after: the entry is
    //      durable.
    //   2a. pass start, before anything is handed over: every id the ledger already queues
    //      without current-epoch hand-over evidence is saved into the outbox's unverified
    //      partition (one save), then withdrawn from the ledger (`withdraw_pending_tombstones`).
    //      Crash between: the next pass finds the id still queued and unproven, and repeats.
    //   2. pass, only when the ledger on disk is bound to the live consented account: an id the
    //      ledger already holds as buried and confirmed is not queued (nothing to send; it is
    //      acknowledged in step 4); for the rest the hand-over record (account, epoch, ids, and
    //      which of them had no tombstone: `fresh`) is saved into the outbox file, THEN one
    //      `engine.note_deleted_many` writes the ledger (tombstones + pending) through the
    //      ledger guard. Crash between: a record without a queued id (dropped by the next pass);
    //      crash after: entry in both files and the record names it with the bit it had; the
    //      next pass repeats this step (idempotent).
    //   3. engine: tombstone record saved to the remote, then the ledger (bound to the same scope)
    //      drops the id from `pending_tombstones` and is written durably. This is the
    //      acknowledgement. Crash between the two: the next pass saves the same tombstone record
    //      again (an overwrite of the same record name, so harmless on the remote).
    //   4. `settle_outbox`: outbox file replaced atomically without the acknowledged entries.
    //      Crash before: the entry is still there, step 2 repeats and step 3 saves the tombstone
    //      once more. Nothing is ever removed before step 3 is durable.
    // A consent transition (`ConsentStore::commit_transition`) writes in this order, holding the
    // consent transition lock and then the outbox lock: (T0) the sync fence file as `revoked`
    // with the new epoch; (T1) the outbox file with its high-water mark raised to that epoch;
    // (T2) the consent file; an enable then adds (T3) the fence as `enabled`, its last durable
    // step. A disable first stops the scheduler and transport in memory and then attempts T0 to
    // T2 whatever any of them does; an enable stops at the first failure. Crash or failure
    // before T3: the fence says `revoked`, so no consent is trusted (no hand-over, no stamp,
    // status `consent_untrusted`) until the next enable. If T0 failed on a disable:
    // `revocation_incomplete` (sticky, status `RevocationIncomplete`). See
    // HANDOFF.md, item 12 of "Deletion outbox", for the full failure table and the residual.
    // An unverified entry is never handed to the engine; `settle_outbox` moves it into the
    // account's partition only with proof (the id is a remote version of the ledger bound to that
    // account), and step 2 then applies to it.

    pub(super) fn outbox_path(&self) -> PathBuf {
        self.paths.env(&self.profile.files.outbox)
    }

    /// Whether sync is on, the consent-authorized account is exactly `scope` and the consent epoch
    /// is exactly `generation`. Reads the consent file and the scheduler's epoch now; the caller
    /// supplies the `scope` and `generation` it captured, so a changed account or epoch is a
    /// `false`, never silently adopted. The consent file's account alone never proves the live
    /// account: callers pair this with an observation (`observe_live_scope`) made for the
    /// operation.
    pub(super) fn scope_holds(&self, scope: &str, generation: u64) -> bool {
        let state = self.consent.read_trusted();
        state.sync_enabled
            && state.scope.authorized_scope.as_deref() == Some(scope)
            && self.scheduler.consent_generation() == generation
    }

    /// Observe the live account NOW and check the captured `scope` and `generation` against it
    /// and against consent. `true` only when the observation is `Authorized(scope)` and the
    /// token holds before and after the observation. Blocking (one transport status read).
    pub(super) fn reobserve_holds(&self, scope: &str, generation: u64) -> bool {
        self.scope_holds(scope, generation)
            && matches!(self.observe_live_scope(), LiveAccount::Authorized(live) if live == scope)
            && self.scope_holds(scope, generation)
    }

    /// The token for one `delete_everywhere`: the epoch is read BEFORE the observation, so an
    /// epoch change during it fails the final check. Only a positive observation of the live
    /// account made now, equal to the consent-authorized account, yields a token. Blocking.
    pub(super) fn capture_delete_token(&self) -> Result<DeleteToken, DeleteOutcome> {
        let generation = self.scheduler.consent_generation();
        let epoch = self.consent.read().epoch;
        match self.observe_live_scope() {
            LiveAccount::Authorized(scope) if self.scope_holds(&scope, generation) => {
                Ok(DeleteToken {
                    scope,
                    generation,
                    epoch,
                })
            }
            LiveAccount::Authorized(_) => Err(DeleteOutcome::Incomplete("scope_changed")),
            LiveAccount::Changed => Err(DeleteOutcome::Incomplete("account_changed")),
            LiveAccount::Unconfirmed => Err(DeleteOutcome::Incomplete("account_unconfirmed")),
        }
    }

    /// Admission rule for every AUTOMATIC pass (the scheduler's: scheduled, retry, remote-event
    /// wake, local-change wake, status wake). `Some(remaining)` means do not run a pass now and
    /// re-arm for `remaining`; `None` means admitted. An expired instant is cleared here, at the
    /// admission that lets a pass run. Never cleared by a pass starting. Monotonic clock.
    pub(crate) fn admission_wait(&self) -> Option<Duration> {
        let mut slot = self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let until = (*slot)?;
        match until.checked_duration_since(Instant::now()) {
            Some(remaining) if !remaining.is_zero() => Some(remaining),
            _ => {
                *slot = None;
                None
            }
        }
    }

    /// Close admission to automatic passes for `wait` from now. The later instant wins, so a
    /// pause is never shortened by a later one; an instant that cannot be represented takes the
    /// longest backoff.
    pub(super) fn set_not_before(&self, wait: Duration) {
        let now = Instant::now();
        let target = now
            .checked_add(wait)
            .or_else(|| now.checked_add(Duration::from_secs(FEED_BACKOFF_MAX_SECS)))
            .unwrap_or(now);
        let mut slot = self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_none_or(|held| target > held) {
            *slot = Some(target);
        }
    }

    /// An explicit user action (consent change, delete everywhere) forgets the cursor record and
    /// the streaks, so the next pass starts with the full immediate-retry allowance.
    /// It also clears `not_before` (these are the explicit entry points) and wakes the scheduler
    /// so a waiting automatic pass re-checks admission now.
    pub(super) fn reset_feed_watch(&self) {
        if let Ok(mut watch) = self.feed_watch.lock() {
            *watch = FeedWatch::default();
        }
        *self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.scheduler.wake();
    }
}
