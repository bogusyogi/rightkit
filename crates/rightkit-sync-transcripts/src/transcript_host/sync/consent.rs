//! The consent switch, its fence file and the consent-gated auth provider.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct TranscriptSyncState {
    pub(super) v: u8,
    #[serde(default)]
    pub(super) sync_enabled: bool,
    /// The durable consent epoch. Increases by one, in the same atomic file write, on every
    /// enable, every disable and every change of the authorized account; never decreases. A file
    /// without the field (written before it existed) reads as 0 and is bumped by the first
    /// transition. Scoped outbox entries record the epoch they were stamped in and are sent only
    /// while it is still the current one. The counter lives in this file only as long as the file
    /// does: the outbox file keeps a high-water mark of every epoch it carried, a transition moves
    /// to one above the larger of the two, and an epoch below the high-water mark is not trusted
    /// (`TranscriptSync::trusted_state`).
    #[serde(default)]
    pub(super) epoch: u64,
    #[serde(flatten)]
    pub(super) scope: ConsentScopeBinding,
}

impl Default for TranscriptSyncState {
    fn default() -> Self {
        Self {
            v: 1,
            sync_enabled: false,
            epoch: 0,
            scope: ConsentScopeBinding::default(),
        }
    }
}

/// The fence file's name: the consent file's name with `.fence` before its extension
/// (`sync.json` -> `sync.fence.json`; no extension -> `.fence` appended), so it sits beside it.
pub(super) fn fence_file_name(consent_file: &str) -> String {
    match consent_file.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.contains(['/', '\\']) => {
            format!("{stem}.fence.{ext}")
        }
        _ => format!("{consent_file}.fence"),
    }
}

/// What the consent file holds.
pub(super) enum ConsentRead {
    /// No file: sync is off and there is no epoch to speak of.
    Missing,
    /// A file that does not decode: an error state, never read as epoch 0.
    Malformed,
    Valid(TranscriptSyncState),
}

/// The state the fence file records. `Revoked` overrides EVERY enabled consent file, whatever its
/// epoch (even one that was unreadable when the revocation was written and is readable later);
/// only `Enabled` with an epoch equal to the consent file's epoch lets an enabled consent count.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum FenceState {
    Revoked,
    Enabled,
}

/// The sync fence file: the revocation fence, independent of the outbox and of the consent file.
/// `{"v":2,"state":"revoked"|"enabled","epoch":<n>}`. A disable writes `revoked`; an enable
/// writes `revoked` with its new epoch first and `enabled` as its LAST durable step. A v1 file
/// (`{"v":1,"epoch":<n>}`, no state) reads as `revoked`: this code has never shipped, so the
/// strict rule applies (unknown state is revoked until an explicit enable rewrites the file).
#[derive(Serialize, Deserialize)]
pub(super) struct SyncFence {
    pub(super) v: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) state: Option<FenceState>,
    pub(super) epoch: u64,
}

/// What the fence file holds.
pub(super) enum FenceRead {
    /// No file. Untrusted (an enabled consent needs a fence that says `enabled`).
    Missing,
    /// A file that does not decode or has another version: untrusted.
    Malformed,
    Valid(FenceState, u64),
}

pub(super) struct ConsentStore {
    pub(super) host: Arc<dyn TranscriptHost>,
    pub(super) file: String,
    /// The sync fence file name (beside the consent file): see `SyncFence`.
    pub(super) fence_file: String,
    /// Sticky, in memory only: a disable began and its fence is not durable yet (or its fence
    /// write failed). While set no consent is trusted (`enabled`, every pass admission), the
    /// status is `RevocationIncomplete`, and only a successful write of the fence as `revoked`
    /// (a disable's, or the first step of an enable that no disable has overtaken) clears it.
    pub(super) revocation_incomplete: AtomicBool,
    /// Sticky, in memory only (rev 68): a refused enable could not confirm that the transport is
    /// stopped (the existing helper's state was unknown). Sync itself stays off (consent is not
    /// trusted); the status says `NotConfirmed("stop_unverified")` while it is set. Cleared by a
    /// confirmed stop and by an enable that took effect. A missing helper is unknown, and is
    /// reported as unknown, never as a verified stop.
    pub(super) stop_unverified: AtomicBool,
    /// Counts every disable request, bumped by the disable's in-memory front half (under
    /// `stop_gate`). An enable captures it when it is called and gives up, stopping the
    /// transport, if it has moved by the time the enable would take effect: a disable that
    /// arrives during an enable wins.
    pub(super) disable_requests: AtomicU64,
    /// Held briefly (no I/O under it) by the disable's front half (count, sticky flag, scheduler
    /// stop) and by the enable's final check-and-start, so the two cannot interleave: either the
    /// enable starts before the disable's stop (which then stops it) or it sees the disable and
    /// does not start.
    pub(super) stop_gate: Mutex<()>,
    /// The highest epoch this process has read from or written to the fence, consent or outbox.
    pub(super) seen_epoch: AtomicU64,
    /// The deletion outbox file: every consent transition raises its epoch high-water mark and
    /// saves it before the consent file is written (`commit_transition`).
    pub(super) outbox_file: PathBuf,
    /// The outbox lock, shared with `TranscriptSync`: a transition holds it from the outbox load
    /// to the consent write.
    pub(super) outbox_lock: Arc<Mutex<()>>,
    pub(super) account_changed_message: String,
    pub(super) lock: Mutex<()>,
}

impl ConsentStore {
    pub(super) fn path(&self) -> PathBuf {
        self.host.data_file(&self.file)
    }

    pub(super) fn fence_path(&self) -> PathBuf {
        self.host.data_file(&self.fence_file)
    }

    /// One no-follow read capped at `MAX_FENCE_FILE_BYTES`. `Err` only when the file cannot be
    /// read now (an I/O error, a link, over its cap).
    pub(super) fn load_fence(&self) -> Result<FenceRead, String> {
        match read_capped(&self.fence_path(), MAX_FENCE_FILE_BYTES) {
            Ok(bytes) => Ok(match serde_json::from_slice::<SyncFence>(&bytes) {
                Ok(fence) => {
                    let state = match (fence.v, fence.state) {
                        (1, None) => Some(FenceState::Revoked),
                        (2, Some(state)) => Some(state),
                        _ => None,
                    };
                    match state {
                        Some(state) => {
                            self.seen_epoch.fetch_max(fence.epoch, Ordering::AcqRel);
                            FenceRead::Valid(state, fence.epoch)
                        }
                        None => FenceRead::Malformed,
                    }
                }
                Err(_) => FenceRead::Malformed,
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(FenceRead::Missing),
            Err(error) => Err(format!("read cloud sync fence: {error}")),
        }
    }

    /// Atomic whole-file replacement of the fence.
    pub(super) fn write_fence(&self, state: FenceState, epoch: u64) -> Result<(), String> {
        let bytes = serde_json::to_vec(&SyncFence {
            v: 2,
            state: Some(state),
            epoch,
        })
        .map_err(|err| format!("serialize cloud sync fence: {err}"))?;
        replace_file_atomically(&self.fence_path(), &bytes)
            .map_err(|err| format!("write cloud sync fence: {err}"))
    }

    /// The trust rule for a VALID consent file that says enabled: no revocation is incomplete in
    /// this process, and the fence file is present, readable, valid, says `enabled` and carries
    /// EXACTLY the consent epoch (not merely at or below it). A fence that says `revoked`, is
    /// missing (beside a consent file or an outbox), unreadable or malformed trusts nothing: an
    /// old enabled consent that was unreadable when a disable was written cannot become trusted
    /// by turning readable later, whatever its epoch. The last part of the rule,
    /// `consent.epoch >= outbox.high` while the outbox is readable, is applied where the outbox is
    /// at hand (`TranscriptSync::trusted_state`, `status_blocking`).
    pub(super) fn consent_trusted(&self, state: &TranscriptSyncState) -> bool {
        if self.revocation_incomplete.load(Ordering::Acquire) {
            return false;
        }
        matches!(
            self.load_fence(),
            Ok(FenceRead::Valid(FenceState::Enabled, fence)) if state.epoch == fence
        )
    }

    /// `read()` with consent turned off when it is not trusted (`consent_trusted`).
    pub(super) fn read_trusted(&self) -> TranscriptSyncState {
        let mut state = self.read();
        if state.sync_enabled && !self.consent_trusted(&state) {
            state.sync_enabled = false;
        }
        state
    }

    /// One bounded read. `Err` only when the file cannot be read now (an I/O error, a link, over
    /// its cap): the caller retries and never replaces it.
    pub(super) fn load(&self) -> Result<ConsentRead, String> {
        match read_capped(&self.path(), MAX_CONSENT_FILE_BYTES) {
            Ok(bytes) => Ok(match serde_json::from_slice(&bytes) {
                Ok(state) => ConsentRead::Valid(state),
                Err(_) => ConsentRead::Malformed,
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ConsentRead::Missing),
            Err(error) => Err(format!("read cloud sync state: {error}")),
        }
    }

    /// A missing file is the default (sync off, no scope, epoch 0). A file that cannot be read,
    /// is a link, is over its cap or does not decode is an `Err`: a malformed file is an error
    /// state, and its epoch is never taken to be 0.
    pub(super) fn read_checked(&self) -> Result<TranscriptSyncState, String> {
        match self.load()? {
            ConsentRead::Valid(state) => Ok(state),
            ConsentRead::Missing => Ok(TranscriptSyncState::default()),
            ConsentRead::Malformed => Err("cloud sync state is not valid".to_string()),
        }
    }

    /// For decisions that only ever act on a positive answer: anything `read_checked` refuses
    /// reads as the default, sync off with no scope, so no pass runs and nothing is written.
    pub(super) fn read(&self) -> TranscriptSyncState {
        self.read_checked().unwrap_or_default()
    }

    /// Take the transition lock. Every read-modify-write of the consent file (a transition) holds
    /// it from the read to the write, so two transitions cannot lose each other's epoch bump.
    /// Readers never take it: the file is replaced atomically. Lock order: this lock is taken
    /// first and the outbox lock (`commit_transition`) second; no code holds the outbox lock
    /// and then waits for this one (every outbox-lock holder only READS the consent file), and
    /// nothing that waits on the sync lock or the engine lock runs while either is held.
    pub(super) fn transition_guard(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.lock
            .lock()
            .map_err(|_| "cloud sync scope state lock poisoned".to_string())
    }

    /// Recovery callers hold `transition_guard`; include the outbox high-water mark so a restored
    /// older consent file cannot supply durable provenance for a newer marker.
    pub(super) fn recovery_state(&self) -> Result<Option<TranscriptSyncState>, String> {
        let _outbox = self
            .outbox_lock
            .lock()
            .map_err(|_| "deletion outbox lock poisoned".to_string())?;
        let high = Outbox::peek_high_water(&self.outbox_file)?;
        Ok(match self.load()? {
            ConsentRead::Valid(state)
                if state.sync_enabled && state.epoch >= high && self.consent_trusted(&state) =>
            {
                Some(state)
            }
            _ => None,
        })
    }

    pub(super) fn commit_recovery_if_authorized(
        &self,
        scheduler: &Scheduler,
        receipt: &crate::recovery_marker::ReplayReceipt,
        consent: &crate::recovery_marker::RecoveryConsent,
        commit: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<bool, String> {
        let _transition = self.transition_guard()?;
        let Some(state) = self.recovery_state()? else {
            return Ok(false);
        };
        if !receipt.cursor_committed
            || receipt.scope != consent.scope
            || state.epoch != consent.epoch
            || state.scope.authorized_scope.as_deref() != Some(consent.scope.as_str())
        {
            return Ok(false);
        }
        {
            let _gate = self
                .stop_gate
                .lock()
                .map_err(|_| "cloud sync stop gate poisoned".to_string())?;
            if scheduler.consent_generation() != receipt.consent_generation
                || self.revocation_incomplete.load(Ordering::Acquire)
            {
                return Ok(false);
            }
        }
        commit()?;
        Ok(true)
    }

    /// The next epoch: one above both the consent file's own epoch and `floor`, the outbox's
    /// high-water mark, so the number is never one an older stamp already used even when the
    /// consent file was lost, replaced or rolled back. A state whose epoch cannot grow refuses
    /// the transition.
    pub(super) fn bump(state: &mut TranscriptSyncState, floor: u64) -> Result<(), String> {
        state.epoch = state
            .epoch
            .max(floor)
            .checked_add(1)
            .ok_or_else(|| "cloud sync consent epoch exhausted".to_string())?;
        Ok(())
    }

    /// The one way a consent transition becomes durable. The caller holds `transition_guard` and
    /// has changed `state` (not yet its epoch). Under the outbox lock the new epoch is one above
    /// every epoch seen (the consent file's own, the outbox's high-water mark, the fence's and
    /// this process's), and the three files are written in this order:
    ///
    /// 1. the SYNC FENCE file (its own file, independent of the outbox) with the new epoch;
    /// 2. the outbox's high-water mark raised to it and the outbox saved (nothing else in the
    ///    outbox is touched);
    /// 3. the consent file.
    ///
    /// Once the fence says `revoked`, no consent file is trusted as enabled, whatever its epoch
    /// (an old enabled consent that was unreadable at disable time and readable later included);
    /// only `finish_enable` (fence `enabled`, same epoch as the consent file) ends that.
    ///
    /// Enable and account change (`revoke == false`) stop at the first failure and return it; a
    /// failure after the fence leaves consent untrusted (fail closed) until the next transition.
    ///
    /// Disable (`revoke == true`) always attempts the independent fence, including after a
    /// poisoned outbox lock or exhausted epoch. A poisoned or unreadable outbox stays untouched;
    /// an exhausted epoch skips outbox & consent writes without issuing another consent epoch. `write_consent == false`
    /// (the consent file cannot be read, so it is never replaced) skips step 3. It returns
    /// `Err` only when the fence could not be written (the revocation is then incomplete and
    /// `revocation_incomplete` stays set); otherwise `Ok` with one line per failed secondary
    /// write (the fence already excludes the old consent, so none of them permits a replay).
    ///
    /// Both kinds write the fence with state `revoked`; the transition never writes `enabled`.
    /// The caller of an enable (`revoke == false`) finishes with `finish_enable`, the LAST durable
    /// step, only after its own final checks. A crash or failure before that leaves `revoked`:
    /// sync stays off. A successful `revoked` write clears `revocation_incomplete` for a disable
    /// (the revocation is durable); for an enable only when no disable was requested since
    /// `started` (the disable-request count the enable captured).
    pub(super) fn commit_transition(
        &self,
        state: &mut TranscriptSyncState,
        revoke: bool,
        write_consent: bool,
        started: u64,
    ) -> Result<Vec<String>, String> {
        // Revocation must reach its independent fence even if the outbox mutex was poisoned.
        // Never recover or touch the potentially inconsistent outbox in that case. Enables
        // still refuse: they cannot safely issue an epoch without its high-water mark.
        let mut issues: Vec<String> = Vec::new();
        let outbox_guard = match self.outbox_lock.lock() {
            Ok(guard) => Some(guard),
            Err(_) if revoke => {
                issues.push("outbox left untouched: deletion outbox lock poisoned".to_string());
                None
            }
            Err(_) => return Err("deletion outbox lock poisoned".to_string()),
        };
        let mut outbox = if outbox_guard.is_some() {
            match Outbox::load(&self.outbox_file) {
                Ok(outbox) => Some(outbox),
                Err(error) if revoke => {
                    issues.push(format!("outbox left untouched: {error}"));
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let fence_floor = match self.load_fence() {
            Ok(FenceRead::Valid(_, epoch)) => epoch,
            _ => 0,
        };
        let floor = outbox
            .as_ref()
            .map_or(0, Outbox::high_water)
            .max(fence_floor)
            .max(self.seen_epoch.load(Ordering::Acquire));
        let epoch_advanced = match Self::bump(state, floor) {
            Ok(()) => true,
            Err(error) if revoke => {
                // A revoked fence excludes EVERY enabled consent regardless of epoch. Reuse
                // only its revocation marker; never issue a consent epoch or rewrite outbox
                // state when the monotonic counter is exhausted. A later enable still refuses.
                state.epoch = state.epoch.max(floor);
                issues.push(error);
                false
            }
            Err(error) => return Err(error),
        };
        // 1. The fence, first, as `revoked` (even if the epoch could not advance). Normally
        // its epoch is one above the
        // consent file's (when readable), the fence's, the outbox's and this process's: when
        // none is readable the state alone carries the revocation.
        let fence_error = match self.write_fence(FenceState::Revoked, state.epoch) {
            Ok(()) => {
                self.seen_epoch.fetch_max(state.epoch, Ordering::AcqRel);
                if revoke {
                    self.revocation_incomplete.store(false, Ordering::Release);
                } else {
                    let _gate = self.stop_gate.lock().unwrap_or_else(|e| e.into_inner());
                    if self.disable_requests.load(Ordering::Acquire) == started {
                        self.revocation_incomplete.store(false, Ordering::Release);
                    }
                }
                None
            }
            Err(error) if revoke => Some(error),
            Err(error) => return Err(error),
        };
        // 2. The outbox's high-water mark (nothing else in the outbox changes).
        if let Some(outbox) = outbox.as_mut().filter(|_| epoch_advanced) {
            outbox.note_epoch(state.epoch);
            if let Err(error) = outbox.save(&self.outbox_file) {
                if revoke {
                    issues.push(error);
                } else {
                    return Err(error);
                }
            }
        }
        // 3. The consent file.
        if write_consent && epoch_advanced {
            if let Err(error) = self.write_locked(state) {
                if revoke {
                    issues.push(error);
                } else {
                    return Err(error);
                }
            }
        }
        match fence_error {
            Some(error) => {
                issues.insert(0, format!("durable revocation incomplete: {error}"));
                Err(issues.join("; "))
            }
            None => Ok(issues),
        }
    }

    /// The LAST durable step of an enable (or of an account change that keeps sync on): the fence
    /// says `enabled` with the epoch the transition wrote. The caller holds `transition_guard`.
    pub(super) fn finish_enable(&self, epoch: u64) -> Result<(), String> {
        self.write_fence(FenceState::Enabled, epoch)?;
        self.seen_epoch.fetch_max(epoch, Ordering::AcqRel);
        Ok(())
    }

    /// A transition that keeps sync on (an account change): `commit_transition`, then
    /// `finish_enable` unless a disable was requested meanwhile (then the fence stays `revoked`).
    pub(super) fn commit_enabled_transition(
        &self,
        state: &mut TranscriptSyncState,
    ) -> Result<(), String> {
        let started = self.disable_requests.load(Ordering::Acquire);
        self.commit_transition(state, false, true, started)?;
        if self.disable_requests.load(Ordering::Acquire) != started {
            return Err("cloud sync was turned off during the change".to_string());
        }
        self.finish_enable(state.epoch)
    }

    /// Write the consent file. The caller holds `transition_guard` (and, for a transition, the
    /// outbox lock: `commit_transition`).
    pub(super) fn write_locked(&self, state: &TranscriptSyncState) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|err| format!("serialize cloud sync state: {err}"))?;
        replace_file_atomically(&self.path(), &bytes)
            .map_err(|err| format!("commit cloud sync state: {err}"))
    }

    pub(super) fn enabled(&self) -> bool {
        self.read_trusted().sync_enabled
    }

    pub(super) fn authorized_scope(&self) -> Option<String> {
        self.read().scope.authorized_scope
    }

    /// The engine binds its ledger to an account but carries no consent: on a scope change it
    /// would reset its ledger and publish local history into the NEW account's zone. This gate
    /// stays in front of the engine: a different live account is refused until the user turns
    /// sync on again (`explicit`), which re-authorizes the current account. (The engine's own
    /// `require_consent_on_scope_change` pause is not used.) `acknowledged` is evaluated only
    /// after the disabled check; an `Err` from it refuses the account.
    pub(super) fn authorize_live_scope(
        &self,
        actual: &str,
        explicit: bool,
        acknowledged: &dyn Fn(&ConsentScopeBinding) -> Result<Option<String>, String>,
    ) -> Result<(), String> {
        let _guard = self.transition_guard()?;
        let mut state = self.read();
        if !explicit && !(state.sync_enabled && self.consent_trusted(&state)) {
            return Err("cloud sync is disabled".to_string());
        }
        let before = state.clone();
        let acknowledged = acknowledged(&state.scope)?;
        let outcome = sync_core::authorize_scope(
            &mut state.scope.authorized_scope,
            &mut state.scope.legacy_scope,
            acknowledged.as_deref(),
            actual,
            explicit,
            &self.account_changed_message,
        );
        if state != before {
            // A change of the authorized account is a consent transition: the outbox mark moves
            // first and the epoch in the same consent write (`commit_transition`).
            if state.scope.authorized_scope != before.scope.authorized_scope {
                self.commit_enabled_transition(&mut state)?;
            } else {
                self.write_locked(&state)?;
            }
        }
        outcome
    }
}

/// Engine auth: consent switch + transport account state + consent-authorized account. Its
/// generation also moves with the scheduler's consent epoch, so toggling consent cancels an
/// in-flight pass.
pub(super) struct ConsentAuth {
    pub(super) inner: Arc<dyn AuthProvider>,
    pub(super) consent: Arc<ConsentStore>,
    pub(super) paths: Arc<StatePaths>,
    pub(super) scheduler: Arc<Scheduler>,
    pub(super) scope_unavailable_message: String,
}

impl AuthProvider for ConsentAuth {
    fn enabled(&self) -> bool {
        self.consent.enabled() && self.inner.enabled()
    }

    fn availability(&self) -> SyncResult<()> {
        self.inner.availability()?;
        let live = self
            .inner
            .account_scope()
            .ok_or_else(|| SyncError::Unavailable(self.scope_unavailable_message.clone()))?;
        self.consent
            .authorize_live_scope(&live, false, &|binding| self.paths.anchor_for(binding))
            .map_err(SyncError::Unavailable)
    }

    fn generation(&self) -> u64 {
        self.inner
            .generation()
            .wrapping_add(self.scheduler.consent_generation())
    }

    fn account_scope(&self) -> Option<String> {
        self.inner.account_scope()
    }
}

// ---------------------------------------------------------------------------
// Pass helpers
// ---------------------------------------------------------------------------
