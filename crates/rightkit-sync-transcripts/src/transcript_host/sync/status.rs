//! The status report and delete-everywhere.

use super::*;

impl TranscriptSync {
    /// The sync state for the settings screen. `Ready` only when every condition on
    /// [`StatusReport`] holds; the answer is read from the consent file, the transport, the
    /// ledger file and the last pass record at call time, never from an earlier answer. Never
    /// queues behind a running pass (`Syncing`), writes no file (observing a different live
    /// account only forgets the in-memory record of the last pass), and gives up waiting for the
    /// account check after 15 seconds (`NotConfirmed("check_timed_out")`).
    pub async fn status(self: &Arc<Self>) -> Result<StatusReport, String> {
        let this = Arc::clone(self);
        let check = tokio::task::spawn_blocking(move || this.status_blocking());
        match tokio::time::timeout(STATUS_CHECK_TIMEOUT, check).await {
            Ok(Ok(report)) => Ok(report),
            Ok(Err(err)) => Err(format!("cloud_sync_status task join: {err}")),
            Err(_) => Ok(StatusReport::NotConfirmed("check_timed_out")),
        }
    }

    pub(super) fn status_blocking(&self) -> StatusReport {
        // A disable whose fence is not durable (sync is stopped in memory) is its own state,
        // whatever the consent file says.
        // Both failures of one disable stay visible: the combined tag names both, and each flag
        // is still queryable alone once the other is cleared (a verified stop, a saved fence).
        let revocation_incomplete = self.consent.revocation_incomplete.load(Ordering::Acquire);
        let stop_unverified = self.consent.stop_unverified.load(Ordering::Acquire);
        if revocation_incomplete && stop_unverified {
            return StatusReport::NotConfirmed("stop_unverified_revocation_incomplete");
        }
        if revocation_incomplete {
            return StatusReport::RevocationIncomplete;
        }
        // A stop that could not be proven (a disable, an activation rollback or a refused
        // enable) is never `Disabled` and never `Ready`, whatever the consent file says.
        if stop_unverified {
            return StatusReport::NotConfirmed("stop_unverified");
        }
        let state = match self.consent.read_checked() {
            Ok(state) => state,
            Err(_) => return StatusReport::NotConfirmed("consent_unreadable"),
        };
        if !state.sync_enabled {
            return StatusReport::Disabled;
        }
        // The revocation fence: it must say `enabled` with exactly the consent epoch. A fence that
        // says `revoked` (a disable, or an enable that did not finish), has another epoch, or is
        // missing or unreadable, trusts nothing.
        match self.consent.load_fence() {
            Ok(FenceRead::Valid(FenceState::Enabled, fence)) if state.epoch == fence => {}
            Ok(_) => return StatusReport::NotConfirmed("consent_untrusted"),
            Err(_) => return StatusReport::NotConfirmed("fence_unreadable"),
        }
        // A consent epoch below one the outbox already used cannot be trusted (the counter was
        // lost or rolled back): nothing is handed over until the next consent transition.
        match Outbox::peek_high_water(&self.consent.outbox_file) {
            Ok(high) if state.epoch >= high => {}
            Ok(_) => return StatusReport::NotConfirmed("consent_epoch_invalid"),
            Err(_) => return StatusReport::NotConfirmed("outbox_unreadable"),
        }
        let Some(authorized) = state.scope.authorized_scope else {
            return StatusReport::NotConfirmed("not_authorized");
        };
        match self.engine.try_lock() {
            Err(TryLockError::WouldBlock) => return StatusReport::Syncing,
            Err(TryLockError::Poisoned(_)) => {
                return StatusReport::NotConfirmed("engine_unavailable");
            }
            Ok(guard) => drop(guard),
        }
        let auth = match self.transport.auth() {
            Ok(auth) => auth,
            Err(detail) => {
                return StatusReport::Unavailable(super::super::safe_detail(&detail));
            }
        };
        if let Err(error) = auth.availability() {
            return StatusReport::Unavailable(super::super::safe_detail(&error.to_string()));
        }
        let live = match auth.account_scope() {
            Some(scope) if !scope.is_empty() => scope,
            _ => {
                return StatusReport::NotConfirmed("account_unknown");
            }
        };
        if live != authorized {
            // A different account is signed in. The record of the last pass belongs to the
            // account consent was given for; forget it, so coming back to that account is not
            // Ready until a pass under it has ended `Synced` again.
            if let Ok(mut slot) = self.last_pass.lock() {
                *slot = None;
            }
            if let Ok(mut progress) = self.run_progress.lock() {
                *progress = RunProgress::default();
            }
            return StatusReport::AccountChanged(self.consent.account_changed_message.clone());
        }
        match read_scope(
            &self.paths.env(&self.profile.files.ledger),
            MAX_LEDGER_FILE_BYTES,
        ) {
            Err(_) => return StatusReport::NotConfirmed("ledger_unreadable"),
            Ok(scope) if scope.as_deref() != Some(authorized.as_str()) => {
                return StatusReport::NotConfirmed("ledger_unbound");
            }
            Ok(_) => {}
        }
        let Ok(record) = self.last_pass.lock() else {
            return StatusReport::NotConfirmed("engine_unavailable");
        };
        match record.as_ref() {
            Some(pass) if pass.consent_generation == self.scheduler.consent_generation() => {
                if pass.synced && pass.ledger_scope.as_deref() == Some(authorized.as_str()) {
                    // A halted feed outranks Partial and Ready: a stalled or cycling feed is
                    // never reported as synced or as work in progress.
                    if let Some(reason) = pass.halt {
                        let run = pass.partial.clone().unwrap_or_default();
                        return StatusReport::FeedStalled {
                            reason,
                            passes: run.passes,
                            downloaded: run.downloaded,
                            uploaded: run.uploaded,
                        };
                    }
                    // A pass that hit the immediate-reschedule bound is waiting out a backoff;
                    // work continues later. Not a failure, not Ready.
                    if let Some(reason) = pass.paused {
                        let run = pass.partial.clone().unwrap_or_default();
                        return StatusReport::Paused {
                            reason,
                            passes: run.passes,
                            downloaded: run.downloaded,
                            uploaded: run.uploaded,
                        };
                    }
                    match &pass.partial {
                        Some(run) => StatusReport::Partial {
                            passes: run.passes,
                            downloaded: run.downloaded,
                            uploaded: run.uploaded,
                        },
                        None => StatusReport::Ready,
                    }
                } else {
                    StatusReport::NotConfirmed("last_pass_not_synced")
                }
            }
            _ => {
                // The account is confirmed and the ledger is bound to it, but nothing proves the
                // last pass. Ask the scheduler for one (coalesced with any request already
                // pending). A pass that runs leaves a record, so the request stops once one ran;
                // while the host is busy the scheduler defers it until `wake`.
                self.scheduler.request(PULL);
                StatusReport::NotConfirmed("no_pass_yet")
            }
        }
    }

    /// Ids this device knows: every local history row, plus the ids the ledger lists on the
    /// remote when the ledger is bound to the token's account BOTH on disk and in the engine's
    /// memory (an engine not built yet, or bound elsewhere, is not bound). `zone_listed` says
    /// whether the remote ids were included. The account is `token.scope`; `authorized_scope` is
    /// not read here. A ledger that cannot be read, is over its cap or does not decode is an
    /// `Err`; it is never read as an empty zone.
    pub(super) fn known_ids(&self, token: &DeleteToken) -> Result<KnownIds, String> {
        let mut history = self.host.open_history()?;
        let mut ids: BTreeSet<String> = BTreeSet::new();
        scan_keys(&mut *history, self.max_history_rows, |key| {
            ids.insert(self.profile.logical_cloud_id(&key.delivery_id));
        })?;
        // Only the ledger of the token's account: another account's remote ids are not this
        // account's to delete. Bound on disk (the file read here) and in memory (the engine's
        // cached ledger; `None` when no engine was built yet).
        let ledger = read_ledger_ids(&self.paths.env(&self.profile.files.ledger))
            .map_err(|error| format!("read cloud sync ledger: {error}"))?;
        let memory_scope: Option<String> = self
            .engine
            .lock()
            .map_err(|_| "cloud sync engine lock poisoned".to_string())?
            .as_ref()
            .and_then(|hosted| hosted.engine.ledger().scope.clone());
        let bound = Some(token.scope.clone());
        let zone_listed = ledger.scope == bound && memory_scope == bound;
        if zone_listed {
            ids.extend(ledger.remote_ids);
        }
        Ok(KnownIds {
            ids: ids.into_iter().collect(),
            zone_listed,
        })
    }

    /// Delete-everywhere for the TRANSCRIPT data class only: tombstone every transcript this
    /// device knows about (local history plus every id in the engine ledger) and run a pass
    /// immediately so the deletion reaches every device on this account. A separate, explicit,
    /// confirmed action; confirmation is the caller's. Requires sync to be enabled: with sync
    /// off there is no live channel, so there is nothing to propagate.
    ///
    /// The whole operation runs under one `DeleteToken` (account and consent epoch) captured at
    /// entry from a positive observation of the live account made for this operation. Listing
    /// the ids, the ledger check, the enqueue, the pass and the reported completion all use that
    /// token and nothing re-reads `authorized_scope`. Before the enqueue, inside the pass and
    /// before success is reported the token is checked again (and the live account re-observed
    /// before the enqueue and before success); a mismatch ends the operation with
    /// `Incomplete` and no further scoped write.
    pub async fn delete_everywhere(self: &Arc<Self>) -> Result<DeleteOutcome, String> {
        if !self.consent.enabled() {
            return Err("cloud sync is disabled".to_string());
        }
        // Capture: one positive observation of the live account, equal to the consented account.
        let this = Arc::clone(self);
        let token = match tokio::task::spawn_blocking(move || this.capture_delete_token())
            .await
            .map_err(|err| format!("cloud_sync_delete_everywhere task join: {err}"))?
        {
            Ok(token) => token,
            Err(outcome) => return Ok(outcome),
        };
        // List (reads only), bound to the token's account.
        let this = Arc::clone(self);
        let listing = token.clone();
        let KnownIds { ids, zone_listed } =
            tokio::task::spawn_blocking(move || this.known_ids(&listing))
                .await
                .map_err(|err| format!("cloud_sync_delete_everywhere task join: {err}"))??;
        if ids.is_empty() {
            // "Nothing" is a completion claim: the account is observed again first.
            let this = Arc::clone(self);
            let check = token.clone();
            let holds = tokio::task::spawn_blocking(move || {
                this.reobserve_holds(&check.scope, check.generation)
            })
            .await
            .map_err(|err| format!("cloud_sync_delete_everywhere task join: {err}"))?;
            return Ok(if !holds {
                DeleteOutcome::Incomplete("scope_changed")
            } else if zone_listed {
                DeleteOutcome::Nothing
            } else {
                DeleteOutcome::Incomplete("zone_not_listed")
            });
        }
        let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        // First scoped write: the token is re-checked and the live account observed again, then
        // the ids are queued under the TOKEN's account (never a re-read one). Should the account
        // change right after this check the entries still sit in the token account's partition,
        // which no pass under another account hands to the engine.
        let this = Arc::clone(self);
        let writing = token.clone();
        let queued = tokio::task::spawn_blocking(move || {
            if !this.reobserve_holds(&writing.scope, writing.generation) {
                return Ok(false);
            }
            // Strict: the final check against the durable epoch and account is made under the
            // outbox lock; a mismatch writes nothing and ends the operation as `scope_changed`.
            this.enqueue_scoped(&ids, Some((writing.scope.clone(), writing.epoch)), true)
        })
        .await
        .map_err(|err| format!("cloud_sync_delete_everywhere task join: {err}"))??;
        if !queued {
            return Ok(DeleteOutcome::Incomplete("scope_changed"));
        }
        // An explicit user action: the cursor record and the streaks start again.
        self.reset_feed_watch();
        let report = match self.pass_for(Some(token.clone())).await {
            Ok(report) => report,
            Err(err) if err == PASS_TOKEN_MISMATCH => {
                return Ok(DeleteOutcome::Incomplete("scope_changed"));
            }
            Err(err) => return Err(err),
        };
        match report {
            Some(report) if report.outcome == PassOutcome::Synced => {
                // Synced is the pass outcome; the deletions are done only once the outbox no
                // longer holds them (the pass that binds an account cannot write them).
                // A pass that left work over (the feed cut, uploads left, deletions continuing)
                // has not finished; a record that cannot be read counts as not finished. A pass
                // whose feed stalled or cycled has not finished either, whatever the outbox says.
                // The record must be of a pass in the token's epoch with the ledger bound to the
                // token's account; anything else is a changed scope, not a completion.
                let (partial, halted, paused, same_scope) = self
                    .last_pass
                    .lock()
                    .ok()
                    .and_then(|slot| {
                        slot.as_ref().map(|record| {
                            (
                                record.partial.is_some(),
                                record.halt.is_some(),
                                record.paused.is_some(),
                                record.consent_generation == token.generation
                                    && record.ledger_scope.as_deref() == Some(token.scope.as_str()),
                            )
                        })
                    })
                    .unwrap_or((true, false, false, true));
                if !same_scope {
                    return Ok(DeleteOutcome::Incomplete("scope_changed"));
                }
                if halted {
                    return Ok(DeleteOutcome::Incomplete("feed_stalled"));
                }
                if paused {
                    return Ok(DeleteOutcome::Incomplete("paused"));
                }
                if self.queued_deletions(&token.scope) > 0 {
                    return Ok(DeleteOutcome::Incomplete("queued"));
                }
                if partial {
                    return Ok(DeleteOutcome::Incomplete("partial"));
                }
                // Reported completion: the live account is observed again and the token must
                // still hold, or nothing is claimed.
                let this = Arc::clone(self);
                let check = token.clone();
                let holds = tokio::task::spawn_blocking(move || {
                    this.reobserve_holds(&check.scope, check.generation)
                })
                .await
                .map_err(|err| format!("cloud_sync_delete_everywhere task join: {err}"))?;
                Ok(if !holds {
                    DeleteOutcome::Incomplete("scope_changed")
                } else if !zone_listed {
                    // The ledger was not bound to this account when the ids were listed, so
                    // records only the remote holds were not among them. The pass has bound the
                    // ledger now; running delete-everywhere again lists them.
                    DeleteOutcome::Incomplete("zone_not_listed")
                } else {
                    DeleteOutcome::Synced(count)
                })
            }
            Some(report) => Ok(DeleteOutcome::Incomplete(outcome_tag(&report.outcome))),
            None => Ok(DeleteOutcome::Deferred),
        }
    }
}
