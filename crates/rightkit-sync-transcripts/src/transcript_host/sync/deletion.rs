//! The deletion outbox: enqueue, hand-over and settlement.

use super::*;

impl TranscriptSync {
    /// Queue local deletions for propagation under the account they provably belong to, or as
    /// unverified. Always persisted, even with sync off, so a later opt-in can still tombstone
    /// them. Never takes the engine lock (callers are history delete paths). `Err` means nothing
    /// was queued.
    pub fn enqueue_deleted_ids(&self, ids: &[String]) -> Result<(), String> {
        // The account stamp is bound to THIS deletion: with sync on, the live account is observed
        // now (one transport status read, bounded by the transport's own timeout; no engine
        // lock), and only an answer that names the consented account stamps the entries. An
        // earlier observation, however recent, is never used for the stamp: it proves the account
        // at its own time, not at the deletion. Anything else leaves the deletion unverified.
        // The stamp is the account value of that one observation (`Authorized` means the consent
        // gate accepted it and it equals the consent-authorized account at that moment); it is
        // passed on as is, and neither consent nor the observation is read again afterwards.
        // The durable consent epoch is read BEFORE the observation; `enqueue_scoped` compares it
        // again under the outbox lock, so a consent change anywhere between here and the save
        // (revoke, re-authorize) leaves the deletion unverified instead of scoped.
        let before = self.consent.read_trusted();
        let stamp = if !ids.is_empty() && before.sync_enabled {
            match self.observe_live_scope() {
                LiveAccount::Authorized(live) => Some((live, before.epoch)),
                LiveAccount::Changed | LiveAccount::Unconfirmed => None,
            }
        } else {
            None
        };
        self.enqueue_scoped(ids, stamp, false).map(|_| ())
    }

    /// Queue `ids`. `stamp` is the account and the durable consent epoch captured BEFORE the
    /// observation that named the account. The final check is made under the outbox lock, after
    /// waiting for it: sync on, the durable authorized account equals the stamp's account and
    /// the durable epoch equals the stamp's epoch. Only then are the entries added scoped (and
    /// recorded with that epoch). Otherwise `strict` (`delete_everywhere`) writes nothing and
    /// returns `Ok(false)`; a non-strict (ordinary) deletion is retained in the unverified
    /// partition and returns `Ok(false)`, so a deletion is never lost and never scoped to an
    /// account whose consent moved. Scoped partitions of any other epoch are fenced into the
    /// unverified partition in the same save. `Ok(true)` = queued scoped.
    ///
    /// Lock order: the outbox lock is taken first; the consent file is then only READ (it is
    /// replaced atomically; the consent transition lock is never taken here), so there is no
    /// path from this function into a lock a transition holds. A transition that lands after the
    /// check and before the save leaves entries recorded with the older epoch, which the fence
    /// refuses to send.
    pub(super) fn enqueue_scoped(
        &self,
        ids: &[String],
        stamp: Option<(String, u64)>,
        strict: bool,
    ) -> Result<bool, String> {
        if ids.is_empty() {
            return Ok(true);
        }
        let guard = self
            .outbox_lock
            .lock()
            .map_err(|_| "deletion outbox lock poisoned".to_string())?;
        // Read only after the lock was acquired: this is the check the save is serialized with.
        // The consent epoch counts only while it is trusted (`trusted_state`): a consent file that
        // is missing, malformed or below the outbox's high-water mark stamps nothing, so the
        // deletion is retained unverified; an unreadable one is treated the same (the deletion is
        // never refused for it).
        let path = self.outbox_path();
        let mut outbox = Outbox::load(&path)?;
        let state = self.trusted_state(&outbox).unwrap_or(None);
        let holds = match (&state, &stamp) {
            (Some(state), Some((scope, epoch))) => {
                state.sync_enabled
                    && state.scope.authorized_scope.as_deref() == Some(scope.as_str())
                    && state.epoch == *epoch
            }
            _ => false,
        };
        if !holds && strict {
            return Ok(false);
        }
        if let Some(state) = &state {
            outbox.fence(state.epoch);
            outbox.note_epoch(state.epoch);
        }
        let now = self.host.now_ms();
        for raw in ids {
            let id = self.profile.logical_cloud_id(raw);
            match stamp.as_ref().filter(|_| holds) {
                Some((scope, epoch)) => outbox.add(Some(scope.as_str()), *epoch, &id, now)?,
                None => outbox.add(None, 0, &id, now)?,
            }
        }
        outbox.save(&path)?;
        drop(guard);
        if stamp.is_some() && !holds {
            self.emit(
                "cloud_sync_deletion_unverified",
                "reason=consent_epoch_moved",
            );
        }
        self.notify_local_change();
        Ok(holds)
    }

    /// The consent state the outbox may be judged against: a readable, well-formed consent file
    /// whose epoch is not below `outbox`'s high-water mark and not below the sync fence's epoch
    /// (`ConsentStore::consent_trusted`: the fence file must be present and valid, and no
    /// revocation may be incomplete). `Ok(None)`: the file is missing, is malformed, or carries
    /// an epoch lower than one the outbox or the fence already used (the counter was lost or
    /// rolled back, or an older enabled consent was restored), so its epoch proves nothing: nothing is fenced, handed over or
    /// held back on its word, and every ledger-queued deletion is unproven. The next consent
    /// transition moves to `max(consent epoch, high-water) + 1`. `Err`: the file cannot be read
    /// now.
    pub(super) fn trusted_state(
        &self,
        outbox: &Outbox,
    ) -> Result<Option<TranscriptSyncState>, String> {
        Ok(match self.consent.load()? {
            ConsentRead::Valid(state)
                if state.epoch >= outbox.high_water() && self.consent.consent_trusted(&state) =>
            {
                Some(state)
            }
            _ => None,
        })
    }

    /// In-memory fence for counting only (nothing is saved).
    pub(super) fn fence_in_memory(&self, outbox: &mut Outbox) {
        if let Ok(Some(state)) = self.trusted_state(outbox) {
            outbox.fence(state.epoch);
        }
    }

    /// Everything a pass needs from the outbox before the engine runs, read, decided and saved in
    /// ONE load and ONE save under the outbox lock:
    ///
    /// 1. `stale`: every id the ledger queues (`pending`, the engine's `pending_tombstones`)
    ///    that has no hand-over evidence for the ledger's account and the current durable epoch
    ///    (`Outbox::handed_at`). Older epoch, another account, no record at all (a ledger or an
    ///    outbox from before the record existed, a lost outbox) and an untrusted consent epoch
    ///    all make an id stale. Each is added to the unverified partition (retained, inert,
    ///    counted) in this save, split into `lift` (the record proves the hand-over created the
    ///    id's tombstone) and `keep` (no such proof: marked unproven). The caller withdraws them
    ///    from the ledger only after this returned, so a crash between the two repeats the
    ///    withdrawal and loses no intent.
    /// 2. The hand-over record keeps only ids that are still queued by the ledger (a stale id
    ///    stays, with its fresh bit, until the ledger no longer queues it).
    /// 3. Scoped partitions of any other epoch are fenced into the unverified partition.
    /// 4. `eligible` (at most the drain budget left after the ledger's queue) and `held`: the live
    ///    account's own partition in the durable epoch, only while consent is on for exactly that
    ///    account. The unverified partition is never returned.
    pub(super) fn prepare_pass_outbox(
        &self,
        live: Option<&str>,
        ledger_scope: Option<&str>,
        pending: &BTreeSet<String>,
    ) -> Result<PassOutbox, String> {
        let _guard = self
            .outbox_lock
            .lock()
            .map_err(|_| "deletion outbox lock poisoned".to_string())?;
        let path = self.outbox_path();
        let mut outbox = Outbox::load(&path)?;
        let state = self.trusted_state(&outbox)?;
        let proof: Option<(&str, u64)> = match (&state, ledger_scope) {
            (Some(state), Some(scope))
                if state.sync_enabled && state.scope.authorized_scope.as_deref() == Some(scope) =>
            {
                Some((scope, state.epoch))
            }
            _ => None,
        };
        let stale: Vec<String> = pending
            .iter()
            .filter(|id| {
                !proof.is_some_and(|(scope, epoch)| outbox.handed_at(scope, epoch, id.as_str()))
            })
            .cloned()
            .collect();
        // The record proves a prior state only for an id it lists as fresh for the ledger's own
        // account (in any epoch); every other stale id has an unknown prior state.
        let (lift, keep): (Vec<String>, Vec<String>) = stale.iter().cloned().partition(|id| {
            ledger_scope.is_some_and(|scope| outbox.handed_fresh(scope, id.as_str()))
        });
        let mut changed = false;
        if !stale.is_empty() {
            let now = self.host.now_ms();
            for id in &stale {
                outbox.add(None, 0, id, now)?;
            }
            let keep_set: BTreeSet<String> = keep.iter().cloned().collect();
            // A mark is evidence about the ledger's own account: with no bound ledger account
            // there is nothing to bind it to, so none is made (an unbound ledger is reset on its
            // first bind, which drops its tombstones and queue anyway).
            if let Some(scope) = ledger_scope {
                let marked_in = state
                    .as_ref()
                    .map_or_else(|| outbox.high_water(), |state| state.epoch);
                outbox.mark_unproven(scope, marked_in, &keep_set);
            }
            changed = true;
        }
        // The record keeps a stale id (and its fresh bit) for as long as the ledger queues it, so
        // a crash between this save and the ledger withdrawal repeats the same decision.
        changed |= outbox.retain_handed(|id| pending.contains(id));
        let mut epoch = None;
        let mut eligible = BTreeSet::new();
        let mut held = BTreeSet::new();
        let mut unproven = BTreeSet::new();
        let mut fenced = 0;
        if let Some(state) = &state {
            fenced = outbox.fence(state.epoch);
            changed |= fenced > 0;
            changed |= outbox.note_epoch(state.epoch);
            if let Some(live) = live {
                if state.sync_enabled && state.scope.authorized_scope.as_deref() == Some(live) {
                    let queued = pending.len().saturating_sub(stale.len());
                    let budget = MAX_DRAIN_PER_PASS.saturating_sub(queued);
                    eligible = outbox.eligible(live, state.epoch, budget);
                    held = outbox.held_ids(live, state.epoch);
                    unproven = outbox.unproven_among(live, &eligible);
                    epoch = Some(state.epoch);
                }
            }
        }
        if changed {
            outbox.save(&path)?;
        }
        if fenced > 0 {
            self.emit(
                "cloud_sync_deletions_fenced",
                &format!("count={fenced} reason=consent_epoch_moved"),
            );
        }
        if !stale.is_empty() {
            self.emit(
                "cloud_sync_pending_quarantined",
                &format!(
                    "count={} kept_local={} reason={}",
                    stale.len(),
                    keep.len(),
                    if state.is_some() {
                        "no_current_epoch_evidence"
                    } else {
                        "consent_epoch_untrusted"
                    }
                ),
            );
        }
        Ok(PassOutbox {
            stale,
            lift,
            keep,
            unproven,
            eligible,
            held,
            epoch,
        })
    }

    /// Record, durably and BEFORE the ledger write, that `ids` are handed to the engine under
    /// `scope` in consent epoch `epoch`. The consent file is read again under the outbox lock:
    /// sync on, authorized account exactly `scope`, durable epoch exactly `epoch` and trusted.
    /// `Ok(false)`: it no longer holds; nothing was recorded and nothing may be handed over.
    pub(super) fn record_handover(
        &self,
        scope: &str,
        epoch: u64,
        ids: &BTreeSet<String>,
        fresh: &BTreeSet<String>,
    ) -> Result<bool, String> {
        if ids.is_empty() {
            return Ok(true);
        }
        let _guard = self
            .outbox_lock
            .lock()
            .map_err(|_| "deletion outbox lock poisoned".to_string())?;
        let path = self.outbox_path();
        let mut outbox = Outbox::load(&path)?;
        let holds = self.trusted_state(&outbox)?.is_some_and(|state| {
            state.sync_enabled
                && state.scope.authorized_scope.as_deref() == Some(scope)
                && state.epoch == epoch
        });
        if !holds {
            self.emit(
                "cloud_sync_drain_deferred",
                &format!("count={} reason=consent_epoch_moved", ids.len()),
            );
            return Ok(false);
        }
        outbox.hand_over(scope, epoch, ids, fresh)?;
        outbox.save(&path)?;
        Ok(true)
    }

    /// After an engine pass whose ledger is bound to `scope`: remove the acknowledged ids.
    /// `proven` is always empty today (no unverified deletion is promoted; see the caller).
    pub(super) fn settle_outbox(
        &self,
        scope: &str,
        acknowledged: &BTreeSet<String>,
        proven: &BTreeSet<String>,
    ) -> Result<Settled, String> {
        let _guard = self
            .outbox_lock
            .lock()
            .map_err(|_| "deletion outbox lock poisoned".to_string())?;
        let path = self.outbox_path();
        let mut outbox = Outbox::load(&path)?;
        let mut changed = outbox.remove(scope, acknowledged);
        let mut promoted = 0;
        if !proven.is_empty() {
            if let Ok(Some(state)) = self.trusted_state(&outbox) {
                promoted = outbox.promote(scope, state.epoch, proven);
            }
        }
        changed |= promoted > 0;
        if changed {
            outbox.save(&path)?;
        }
        // A partition of another epoch no longer waits (the next pass or enqueue saves the fence).
        self.fence_in_memory(&mut outbox);
        Ok(Settled {
            waiting: outbox.count_for(scope),
            promoted,
            unverified: outbox.count_unverified(),
            other_accounts: outbox.count_other_accounts(Some(scope)),
        })
    }

    /// Deletions still waiting for `scope`; an unreadable outbox counts as waiting.
    pub(super) fn queued_deletions(&self, scope: &str) -> usize {
        let Ok(_guard) = self.outbox_lock.lock() else {
            return 1;
        };
        Outbox::load(&self.outbox_path()).map_or(1, |mut outbox| {
            self.fence_in_memory(&mut outbox);
            outbox.count_for(scope)
        })
    }

    /// How many deletions the outbox keeps without sending them, and how many wait for the
    /// authorized account. An unreadable outbox is an `Err`, never zero.
    pub fn deletion_backlog(&self) -> Result<DeletionBacklog, String> {
        let _guard = self
            .outbox_lock
            .lock()
            .map_err(|_| "deletion outbox lock poisoned".to_string())?;
        let mut outbox = Outbox::load(&self.outbox_path())?;
        // In memory only: what the next pass would fence is counted as unverified now (nothing
        // is fenced while the consent epoch is untrusted).
        self.fence_in_memory(&mut outbox);
        let authorized = self.consent.authorized_scope();
        Ok(DeletionBacklog {
            unverified: outbox.count_unverified(),
            other_accounts: outbox.count_other_accounts(authorized.as_deref()),
            waiting: authorized
                .as_deref()
                .map_or(0, |scope| outbox.count_for(scope)),
        })
    }

    /// The live account, read from the transport before the pass touches the engine, held against
    /// the account consent authorizes. Three answers, never merged: only `Authorized` lets queued
    /// deletions reach the engine; `Changed` and `Unconfirmed` hand it nothing (the engine pass
    /// itself reports why it cannot run).
    pub(super) fn observe_live_scope(&self) -> LiveAccount {
        // No answer is kept: every caller that needs the account at a moment observes it then.
        let Ok(auth) = self.transport.auth() else {
            return LiveAccount::Unconfirmed;
        };
        if auth.availability().is_err() {
            return LiveAccount::Unconfirmed;
        }
        let Some(live) = auth.account_scope().filter(|scope| !scope.is_empty()) else {
            return LiveAccount::Unconfirmed;
        };
        let gate = self
            .consent
            .authorize_live_scope(&live, false, &|binding| self.paths.anchor_for(binding));
        let authorized = self.consent.authorized_scope();
        match (gate, authorized) {
            (Ok(()), Some(scope)) if scope == live => LiveAccount::Authorized(live),
            (_, Some(scope)) if scope != live => LiveAccount::Changed,
            _ => LiveAccount::Unconfirmed,
        }
    }

    // ----- engine hosting -----
}
