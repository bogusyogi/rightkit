//! Turning sync on and off.

use super::*;

impl TranscriptSync {
    /// Toggle consent. Turning it OFF never deletes remote or local data (deletion has its own
    /// explicit tombstone path, `enqueue_deleted_ids`); it only stops future passes. Turning it
    /// ON authorizes the live account. The consent file and the scheduler change together, or
    /// neither does.
    pub async fn set_enabled(self: &Arc<Self>, enabled: bool) -> Result<(), String> {
        // An enable captures the disable-request count NOW, before it can wait for the transition
        // lock: a disable whose front half runs after this point is a disable that arrived during
        // the enable, and wins (`persist_consent`, the check-and-start below).
        let started = self.consent.disable_requests.load(Ordering::Acquire);
        // Result of the early cancel request (disable only). It is never discarded: it feeds the
        // stop verification below, under the transition lock.
        let mut early_stop: Result<(), String> = Ok(());
        if !enabled {
            // Stop in memory FIRST, before any file work and whatever any file does: admission
            // closes (no pass can start, the epoch moves so an in-flight pass's result is
            // dropped), consent is untrusted until the fence is durable, and the transport is
            // asked to cancel an in-flight pass. The count, the sticky flag and the scheduler stop
            // are one step under `stop_gate` (no I/O under it) so an enable's final
            // check-and-start cannot slip between them.
            {
                let _gate = self
                    .consent
                    .stop_gate
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.consent.disable_requests.fetch_add(1, Ordering::AcqRel);
                self.consent
                    .revocation_incomplete
                    .store(true, Ordering::Release);
                self.scheduler.disable();
            }
            early_stop = self.transport.set_enabled(false);
            if let Some(native) = self.transport.native_observer() {
                native.set_enabled(false);
            }
        }
        // The transition lock: this async lock is held by an enable and by a disable from here to
        // the end of each (it also excludes every pass), and the consent transition guard is held
        // inside `persist_consent` across the whole file work AND the account observation.
        let _sync_guard = self.sync_lock.lock().await;
        // Disable only: `Some(reason)` when the stop could not be proven (see
        // `stop_transport_and_verify`); the durable revocation below is attempted either way.
        let stop_unproven: Option<String> = if !enabled {
            // The disable's front half may have run while an enable held the transition lock and
            // switched the transport back on afterwards: stop it again now that the enable is
            // over, and verify on the existing helper (never constructing one).
            let note = self.stop_transport_and_verify(std::mem::replace(&mut early_stop, Ok(())));
            if let Some(native) = self.transport.native_observer() {
                native.set_enabled(false);
            }
            note
        } else {
            None
        };
        let this = Arc::clone(self);
        let joined = tokio::task::spawn_blocking(move || this.persist_consent(enabled, started))
            .await
            .map_err(|err| format!("join cloud_sync_set_enabled: {err}"));
        // A disable never returns before its cleanup below, and a lost join is a failed
        // revocation (`revocation_incomplete` stays set), not an early exit that hides the stop.
        let mut result = if enabled {
            joined?
        } else {
            joined.and_then(|r| r)
        };
        if enabled && result.is_ok() {
            // The enable takes effect only here, under `stop_gate`, and only if no disable was
            // requested since it was called; otherwise the disable wins and the enable ends
            // stopped (the fence is put back to `revoked`, the transport stopped).
            //
            // Activation (rev 68) is the LAST step, in the same critical section: the transport
            // is switched on only here, after the consent is durable and re-read as current
            // (`persist_consent`), and the scheduler starts only if that succeeded. The transport
            // was never enabled before this point, so a superseded enable has nothing to undo
            // in it (the disable that won stops it itself, front and back half).
            enum Outcome {
                Started,
                Superseded,
                ActivationFailed(String),
            }
            let outcome = {
                let _gate = self
                    .consent
                    .stop_gate
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if self.consent.disable_requests.load(Ordering::Acquire) != started {
                    Outcome::Superseded
                } else {
                    match self.transport.set_enabled(true) {
                        Ok(()) => {
                            self.scheduler.enable();
                            Outcome::Started
                        }
                        Err(error) => Outcome::ActivationFailed(error),
                    }
                }
            };
            match outcome {
                Outcome::Started => {
                    self.consent.stop_unverified.store(false, Ordering::Release);
                }
                Outcome::Superseded => {
                    self.revoke_fence_best_effort();
                    result =
                        Err("cloud sync was turned off while it was being turned on".to_string());
                }
                Outcome::ActivationFailed(error) => {
                    // Durable consent says on, nothing is running. Make them agree by the
                    // normal disable commit (fence `revoked` first, outbox mark, consent off),
                    // then report. Sync is already stopped: the scheduler was never enabled
                    // and the transport refused to start.
                    self.emit("cloud_sync_activation_failed", "transport=not_started");
                    let stop_note = self.stop_transport_and_verify(Ok(()));
                    let this = Arc::clone(self);
                    let rolled_back =
                        tokio::task::spawn_blocking(move || this.persist_revocation())
                            .await
                            .map_err(|err| format!("join cloud_sync_rollback: {err}"))
                            .and_then(|r| r);
                    // "Turned back off" is said only when BOTH the stop is verified and the
                    // durable revocation was saved; otherwise the text names what is not.
                    let detail = super::super::safe_detail(&error);
                    let message = match (stop_note, rolled_back.is_err()) {
                        (None, false) => format!(
                            "cloud sync could not be started and was turned back off: {detail}"
                        ),
                        (None, true) => format!(
                            "cloud sync could not be started and is stopped, but turning it off could not be saved: {detail}"
                        ),
                        (Some(note), false) => format!(
                            "cloud sync could not be started; it is off in settings but {note}: {detail}"
                        ),
                        (Some(note), true) => format!(
                            "cloud sync could not be started; {note}, and turning it off could not be saved: {detail}"
                        ),
                    };
                    result = Err(message);
                }
            }
        }
        // Disable: preserve BOTH failures. The status shows both (`status_blocking`); the text
        // names each one that is not established.
        if !enabled {
            result = match (stop_unproven, result) {
                (None, result) => result,
                (Some(note), Ok(())) => Err(format!(
                    "cloud sync is off in settings, but {note}; sync stays off"
                )),
                (Some(note), Err(saved)) => Err(format!(
                    "{note}, and turning sync off could not be saved: {saved}"
                )),
            };
        }
        // A disable always ends stopped, whatever its files did; an enable only when it was saved.
        if result.is_ok() || !enabled {
            if !enabled {
                self.scheduler.disable();
            }
            // A new consent epoch starts without evidence of any earlier pass.
            if let Ok(mut slot) = self.last_pass.lock() {
                *slot = None;
            }
            if let Ok(mut progress) = self.run_progress.lock() {
                *progress = RunProgress::default();
            }
            self.clear_recovery_flag();
            self.reset_feed_watch();
            if let Some(native) = self.transport.native_observer() {
                native.set_enabled(enabled);
            }
        }
        result
    }

    /// Turning sync OFF (`persist_revocation`) never fails for the state of a local file: sync is
    /// already stopped in memory, and its result only says whether the revocation is durable
    /// (`Err`: the fence could not be written; the status is `RevocationIncomplete` until a
    /// later `set_enabled(false)` writes it). Turning it ON: a consent file that cannot be read
    /// is never replaced and an outbox that cannot be read refuses the transition (before the
    /// account is even observed). The enable is wrapped: whatever refuses it, the
    /// transport is only ever switched OFF once the durable steps began
    /// (`stop_transport_after_refused_enable`); it is never switched on before the consent is
    /// durable (rev 68).
    ///
    /// A missing or malformed consent file does not block the transition (the user's explicit
    /// choice replaces it), and its epoch is never reused: the new epoch is one above every
    /// epoch seen (`ConsentStore::commit_transition`: consent file, outbox high-water mark,
    /// fence file, this process); the fence file is written FIRST as `revoked`, then the outbox
    /// mark, then the consent file, and last the fence as `enabled` (`commit_enable`).
    pub(super) fn persist_consent(&self, enabled: bool, started: u64) -> Result<(), String> {
        if !enabled {
            return self.persist_revocation();
        }
        // The transition guard is held across the whole durable enable, observation included, so
        // no other transition interleaves (a disable's file work waits for it, and its in-memory
        // stop is seen through `disable_requests`).
        let _guard = self.consent.transition_guard()?;
        self.refuse_if_disable_requested(started)?;
        self.consent.load()?;
        // Turning sync on first refuses an outbox that cannot be read, before the account is
        // observed. The authoritative read is the one under the locks.
        Outbox::peek_high_water(&self.consent.outbox_file)?;
        // (a) Observe the live account WITHOUT enabling anything (rev 68): the helper starts
        // disabled, and `auth().availability()` and `account_scope()` neither read nor set the
        // enabled flag (`rightkit-sync/src/helper/mod.rs:135-158`). A failure here (offline, no
        // helper, no scope) leaves nothing changed and nothing enabled.
        let actual = self.observe_account_for_enable()?;
        // (b) the durable steps, then (c) the admission re-check. The caller switches the
        // transport on (d), under `stop_gate`, only if this returns `Ok`.
        match self.commit_enable(&actual, started) {
            Ok(epoch) => self
                .recheck_enable_admission(epoch, started)
                .map_err(|error| self.with_transport_detail(error)),
            Err(error) => Err(self.with_transport_detail(error)),
        }
    }

    /// Enable step (a): the live account, read through the existing `auth()` (which constructs
    /// the helper DISABLED if needed). Never calls `set_enabled`. An unavailable account or an
    /// empty scope is an error, and no durable state exists yet.
    pub(super) fn observe_account_for_enable(&self) -> Result<String, String> {
        let auth = self.transport.auth()?;
        auth.availability().map_err(|err| err.to_string())?;
        auth.account_scope()
            .filter(|scope| !scope.is_empty())
            .ok_or_else(|| "cloud sync scope check returned no scope".to_string())
    }

    /// Enable step (c): under `transition_guard`, after the last durable write, confirm the
    /// transition is still the current one: no disable was requested, the fence reads `enabled`
    /// at `epoch` and the consent file reads enabled at `epoch`. Only then may the caller
    /// activate the transport.
    pub(super) fn recheck_enable_admission(&self, epoch: u64, started: u64) -> Result<(), String> {
        self.refuse_if_disable_requested(started)?;
        let stale = || "cloud sync consent changed while it was being turned on".to_string();
        match self.consent.load_fence() {
            Ok(FenceRead::Valid(FenceState::Enabled, fence)) if fence == epoch => {}
            _ => return Err(stale()),
        }
        match self.consent.load() {
            Ok(ConsentRead::Valid(state)) if state.sync_enabled && state.epoch == epoch => Ok(()),
            _ => Err(stale()),
        }
    }

    /// Pass-time activation (start-up and every later pass, rev 68): the helper is turned on only
    /// when the pass was admitted on trusted consent (`pass_gated`) and no disable or consent
    /// change has happened since (the scheduler's consent epoch is unchanged), under `stop_gate`
    /// (no I/O: the helper already exists after `prepare`). Already enabled is a no-op.
    pub(super) fn activate_transport_for_pass(
        &self,
        consent_generation: u64,
    ) -> Result<(), String> {
        if self.transport.confirmed_stopped() == Some(false) {
            return Ok(());
        }
        let _gate = self
            .consent
            .stop_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.scheduler.consent_generation() != consent_generation
            || self.consent.revocation_incomplete.load(Ordering::Acquire)
        {
            return Err("cloud sync was turned off before the sync helper started".to_string());
        }
        self.transport
            .set_enabled(true)
            .map_err(|_| "the sync helper could not be started".to_string())
    }

    /// `error` plus, when the transport could not be confirmed stopped, a note saying so (sync
    /// itself stays off: consent is not trusted, and the engine's auth gate needs both).
    pub(super) fn with_transport_detail(&self, error: String) -> String {
        match self.stop_transport_after_refused_enable() {
            Some(detail) => format!("{error}; {detail}"),
            None => error,
        }
    }

    pub(super) fn refuse_if_disable_requested(&self, started: u64) -> Result<(), String> {
        if self.consent.disable_requests.load(Ordering::Acquire) != started {
            return Err("cloud sync was turned off while it was being turned on".to_string());
        }
        Ok(())
    }

    /// After an enable refused once its durable steps began: when the durable consent is no
    /// longer trusted-on, make sure the transport is stopped and verify it WITHOUT creating
    /// anything (`confirmed_stopped`: the existing helper only). A trusted-on old consent leaves
    /// the transport as it was (this enable never switched it on). An unknown answer (no helper,
    /// unreadable state) is not a stop: it sets `stop_unverified` (status
    /// `NotConfirmed("stop_unverified")`). `Some(note)` when a stop could not be confirmed.
    pub(super) fn stop_transport_after_refused_enable(&self) -> Option<String> {
        if self.consent.enabled() {
            return None;
        }
        let set = self.transport.set_enabled(false);
        if set.is_ok() && self.transport.confirmed_stopped() == Some(true) {
            self.consent.stop_unverified.store(false, Ordering::Release);
            return None;
        }
        self.consent.stop_unverified.store(true, Ordering::Release);
        Some("the sync helper could not be confirmed stopped; sync stays off".to_string())
    }

    /// Stop the transport and PROVE it, under the transition lock. `earlier` is the result of any
    /// earlier stop call of the same transition (never discarded). The final `set_enabled(false)`
    /// result is captured, then `confirmed_stopped()` asks the EXISTING helper only (it never
    /// constructs one). Only `Some(true)` after every stop call succeeded is a verified stop
    /// (clears `stop_unverified`); an error from any stop call, `Some(false)`, `None` or a
    /// poisoned lock sets `stop_unverified` (status `NotConfirmed("stop_unverified")`) and returns
    /// the reason. It never re-enables anything, and the caller still attempts the durable
    /// revocation independently of this result.
    pub(super) fn stop_transport_and_verify(&self, earlier: Result<(), String>) -> Option<String> {
        let last = self.transport.set_enabled(false);
        let proof = self.transport.confirmed_stopped();
        let note = if earlier.is_err() || last.is_err() {
            "a request to stop the sync helper failed, so the stop could not be confirmed"
        } else if proof == Some(false) {
            "the sync helper still reports running"
        } else if proof.is_none() {
            "the sync helper could not be confirmed stopped"
        } else {
            self.consent.stop_unverified.store(false, Ordering::Release);
            return None;
        };
        self.consent.stop_unverified.store(true, Ordering::Release);
        self.emit("cloud_sync_stop_unverified", "stop=not_proven");
        Some(note.to_string())
    }

    /// Put the fence back to `revoked` (best effort) after an enable lost to a disable.
    pub(super) fn revoke_fence_best_effort(&self) {
        if let Ok(_guard) = self.consent.transition_guard() {
            if let Ok(FenceRead::Valid(_, epoch)) = self.consent.load_fence() {
                let _ = self.consent.write_fence(FenceState::Revoked, epoch);
            }
        }
    }

    /// The durable part of an enable, in this order: (1) fence `revoked` with the new epoch,
    /// (2) the outbox's high-water mark, (3) the consent file, (4) fence `enabled` with the same
    /// epoch, the LAST durable step. Between steps a requested disable aborts it. Holds
    /// `transition_guard` (the caller).
    pub(super) fn commit_enable(&self, actual: &str, started: u64) -> Result<u64, String> {
        let mut state = match self.consent.load()? {
            ConsentRead::Valid(state) => state,
            ConsentRead::Missing | ConsentRead::Malformed => TranscriptSyncState::default(),
        };
        let acknowledged = self.paths.anchor_for(&state.scope)?;
        sync_core::authorize_scope(
            &mut state.scope.authorized_scope,
            &mut state.scope.legacy_scope,
            acknowledged.as_deref(),
            actual,
            true,
            &self.consent.account_changed_message,
        )?;
        state.sync_enabled = true;
        self.refuse_if_disable_requested(started)?;
        // Steps 1 to 3. A successful step 1 is also the retry of a failed revocation (the durable
        // fence now says `revoked`).
        self.consent
            .commit_transition(&mut state, false, true, started)?;
        // Step 4, the last durable step, only if no disable arrived meanwhile.
        self.refuse_if_disable_requested(started)?;
        self.consent.finish_enable(state.epoch)?;
        Ok(state.epoch)
    }

    /// The disable transition: every file write is attempted in the order fence, outbox mark,
    /// consent (unless the epoch is exhausted); none can fail the disable except by leaving
    /// the independent fence undone, which is reported
    /// as `Err` (durable revocation incomplete).
    pub(super) fn persist_revocation(&self) -> Result<(), String> {
        // Fail closed first: set again here so a caller that skipped the async front half still
        // starts from "not durable"; only a successful fence write clears it.
        self.consent
            .revocation_incomplete
            .store(true, Ordering::Release);
        // The mutex protects only serialization, not mutable data: recover exclusion on
        // poison so a previous panic cannot suppress this independent revocation attempt.
        let _guard = self
            .consent
            .lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (mut state, write_consent) = match self.consent.load() {
            Ok(ConsentRead::Valid(state)) => (state, true),
            Ok(ConsentRead::Missing | ConsentRead::Malformed) => {
                (TranscriptSyncState::default(), true)
            }
            // An unreadable consent file is never replaced (it already reads as off); the fence
            // is still written.
            Err(_) => (TranscriptSyncState::default(), false),
        };
        state.sync_enabled = false;
        match self
            .consent
            .commit_transition(&mut state, true, write_consent, 0)
        {
            Ok(issues) => {
                if !write_consent || !issues.is_empty() {
                    self.emit(
                        "cloud_sync_revocation_partial",
                        &format!(
                            "fence=written other_failures={}",
                            issues.len() + usize::from(!write_consent)
                        ),
                    );
                }
                Ok(())
            }
            Err(error) => {
                self.emit("cloud_sync_revocation_incomplete", "fence=not_written");
                Err(error)
            }
        }
    }
}
