//! Legacy migration, engine construction and the sync pass.

use super::*;

impl TranscriptSync {
    pub(super) fn legacy_files(&self, binding: &ConsentScopeBinding) -> LegacyFiles {
        let scoped = |base: &str| match binding.authorized_scope.as_deref() {
            Some(scope) => self.paths.root(&self.profile.legacy_scoped_file_name(
                scope,
                binding.legacy_scope.as_deref(),
                base,
            )),
            None => self.paths.root(base),
        };
        let files = &self.profile.files;
        LegacyFiles {
            tombstones: scoped(&files.legacy_tombstones),
            pending: scoped(&files.legacy_pending),
            aliases: scoped(&files.legacy_aliases),
            acks: self.paths.root(&files.legacy_acks),
        }
    }

    /// One-time, non-destructive import of pre-engine state into the ledger. Runs only while
    /// the live account IS the consent-authorized account: legacy acknowledgements and
    /// tombstones describe one account's zone, and importing them under any other account would
    /// mark its records as already synced. The old files stay where they are as the backup; the
    /// ledger is written last, so its existence is the done marker. The ledger is created under
    /// the cross-process ledger lock and only if it still does not exist once the lock is held,
    /// so the migration never replaces a ledger another process created meanwhile. A failure
    /// aborts the engine build (the pass reports it and the scheduler retries), so a ledger is
    /// never created without the migration having been decided on proof of the account.
    pub(super) fn migrate_legacy(
        &self,
        ledger_path: &Path,
        versions_path: &Path,
    ) -> Result<(), String> {
        if !self.transport.legacy_import() || ledger_path.exists() {
            return Ok(());
        }
        let auth = self.transport.auth()?;
        auth.availability().map_err(|err| err.to_string())?;
        let live = auth
            .account_scope()
            .filter(|scope| !scope.is_empty())
            .ok_or_else(|| self.scope_unavailable_message.clone())?;
        self.consent
            .authorize_live_scope(&live, false, &|binding| self.paths.anchor_for(binding))?;
        let binding = self.consent.read().scope;
        if binding.authorized_scope.as_deref() != Some(live.as_str()) {
            return Err(
                "cloud sync authorized account does not match the live account".to_string(),
            );
        }
        let migrated = self.profile.migrate_legacy_once(
            &self.legacy_files(&binding),
            Some(live.as_str()),
            ledger_path,
            versions_path,
        )?;
        if let Some(report) = migrated {
            self.emit(
                "cloud_sync_legacy_migrated",
                &format!(
                    "tombstones={} pending_tombstones={} alias_ids={} seeded_versions={} dropped_conflicts={}",
                    report.tombstones,
                    report.pending_tombstones,
                    report.alias_ids,
                    report.seeded_versions,
                    report.dropped_conflicts
                ),
            );
        }
        Ok(())
    }

    pub(super) fn build_engine(&self) -> Result<Hosted, String> {
        let ledger_path = self.paths.env(&self.profile.files.ledger);
        let versions_path = self.paths.env(&self.profile.files.versions);
        // The existing book is validated against the effective limits BEFORE the migration may
        // touch it: a book over a cap, or one that cannot be read, fails the build here, so the
        // migration never rewrites or truncates it. A missing book starts empty.
        LocalVersions::load_capped(
            versions_path.clone(),
            MAX_VERSIONS_FILE_BYTES,
            MAX_VERSIONS_ENTRIES,
        )?;
        self.migrate_legacy(&ledger_path, &versions_path)?;
        // Loaded again after the migration, which may have seeded entries; the same limits apply,
        // and a book the migration pushed over a cap fails the build without another write.
        let versions = LocalVersions::load_capped(
            versions_path,
            MAX_VERSIONS_FILE_BYTES,
            MAX_VERSIONS_ENTRIES,
        )?;
        let local = Arc::new(HistoryLocalStore::new(
            Arc::clone(&self.host),
            self.profile.clone(),
            self.local_source.clone(),
            self.max_history_rows,
            self.event_sink,
            versions,
            Arc::clone(&self.suppressed),
        ));
        let backend: Arc<dyn Backend> = Arc::new(WindowedBackend::new(
            self.transport.backend()?,
            Arc::clone(&self.window),
        ));
        let observer: Arc<dyn SyncObserver> = Arc::new(PassObserver {
            inner: self.transport.observer(),
            deferred_uploads: Arc::clone(&self.deferred_uploads),
        });
        let engine = SyncEngineBuilder::new(
            Arc::new(TranscriptMapper::new(self.profile.clone())),
            backend,
            local.clone(),
            Box::new(BoundedLedgerStorage::new(
                ledger_path,
                Arc::clone(&self.guard),
            )),
        )
        .auth(Arc::new(ConsentAuth {
            inner: self.transport.auth()?,
            consent: Arc::clone(&self.consent),
            paths: Arc::clone(&self.paths),
            scheduler: Arc::clone(&self.scheduler),
            scope_unavailable_message: self.scope_unavailable_message.clone(),
        }))
        .observer(observer)
        .local_page_size(LOCAL_WINDOW_ROWS)
        .max_uploads_per_pass(MAX_UPLOADS_PER_PASS)
        .config(SyncConfig::default())
        .build()
        .map_err(|err| format!("build cloud sync engine: {err}"))?;
        Ok(Hosted { engine, local })
    }

    /// The name of the full replay a history recovery asked for. It stays the same across the
    /// passes of one recovery: the engine stores the name in the ledger when a pass ends, so a
    /// replay that takes several passes continues from its cursor instead of starting over.
    pub(super) fn recovery_flag_name(&self) -> String {
        let fresh = || format!("history-recovery-{}", self.host.now_ms());
        match self.recovery_flag.lock() {
            Ok(mut flag) => flag.get_or_insert_with(fresh).clone(),
            Err(_) => fresh(),
        }
    }

    pub(super) fn clear_recovery_flag(&self) {
        if let Ok(mut flag) = self.recovery_flag.lock() {
            *flag = None;
        }
    }

    /// One engine pass, and a record of how it ended for `status`: a pass that fails before or
    /// after the engine ran is recorded as not synced.
    pub(super) fn run_engine_pass(
        &self,
        consent_generation: u64,
        expect: Option<&DeleteToken>,
    ) -> Result<PassReport, String> {
        let result = self.run_engine_pass_inner(consent_generation, expect);
        let record = match &result {
            Ok(done) => {
                let synced = done.report.outcome == PassOutcome::Synced;
                let halted = synced && done.halt.is_some();
                let run = match self.run_progress.lock() {
                    Ok(mut progress) => {
                        if synced && (done.partial || halted) {
                            progress.passes = progress.passes.saturating_add(1);
                            progress.downloaded = progress.downloaded.saturating_add(
                                u64::try_from(done.report.downloaded).unwrap_or(u64::MAX),
                            );
                            progress.uploaded = progress.uploaded.saturating_add(
                                u64::try_from(done.report.uploaded).unwrap_or(u64::MAX),
                            );
                            Some(progress.clone())
                        } else {
                            if synced {
                                *progress = RunProgress::default();
                            }
                            None
                        }
                    }
                    // Counts unavailable: still never Ready after a pass that left work over.
                    Err(_) => (synced && (done.partial || halted)).then(RunProgress::default),
                };
                PassRecord {
                    ledger_scope: done.ledger_scope.clone(),
                    synced,
                    partial: run,
                    consent_generation,
                    halt: if synced { done.halt } else { None },
                    paused: if synced { done.paused } else { None },
                }
            }
            Err(_) => PassRecord {
                ledger_scope: None,
                synced: false,
                partial: None,
                consent_generation,
                halt: None,
                paused: None,
            },
        };
        if let Ok(mut slot) = self.last_pass.lock() {
            *slot = Some(record);
        }
        result.map(|done| done.report)
    }

    /// The pass, in this order. Nothing is written into the ledger (cached or on disk) before
    /// step 3 has verified the DURABLE ledger's account against the live consented account.
    ///
    /// 1. Establish the live account (`observe_live_scope`): transport available, scope present,
    ///    consent gate accepted, authorized scope equals live. Writes only the consent file.
    /// 2. Tell the ledger guard which account this pass may bind the ledger to (that one, or
    ///    none), and make sure the engine's cached ledger still equals the file (else rebuild the
    ///    engine from the file).
    /// 3. Read the durable ledger's account through the guard (same locks as a write).
    /// 4. Hand over deletions:
    ///    - (a) Whatever the ledger already queues (`pending_tombstones`) must have hand-over evidence
    ///      for the ledger's account and the current durable epoch (`Outbox::handed_at`); every
    ///      other id is kept in the unverified partition and withdrawn from the ledger (queue; the
    ///      local tombstone too only when the hand-over record proves the hand-over created it; one
    ///      guarded write; crate patch 0007) before the engine runs. A
    ///      withdrawal that cannot be written ends the pass.
    ///    - (b) Only if the ledger is bound to the live account in the cache AND on disk: record the
    ///      hand-over (outbox save), then hand over the deletions of that account in the current
    ///      epoch (one ledger write). Otherwise hand over nothing: the engine's
    ///      own pass binds (or resets) the ledger to the live account, the next pass hands over.
    /// 5. Engine pass; every ledger write goes through the guard.
    /// 6. Settle the outbox (remove acknowledged ids; unverified deletions are not promoted), and ask for another pass when
    ///    work was left over.
    ///
    /// `expect` is set only for a pass `delete_everywhere` drives: the pass then proceeds only
    /// when its own step-1 observation names the token's account in the token's consent epoch,
    /// and otherwise returns `PASS_TOKEN_MISMATCH` before the ledger guard is set, the engine is
    /// touched or anything is handed over (no scoped write).
    pub(super) fn run_engine_pass_inner(
        &self,
        consent_generation: u64,
        expect: Option<&DeleteToken>,
    ) -> Result<PassResult, String> {
        self.transport.prepare()?;
        let mut slot = self
            .engine
            .lock()
            .map_err(|_| "cloud sync engine lock poisoned".to_string())?;

        // 1.
        let account = self.observe_live_scope();
        self.emit(
            "cloud_sync_live_account",
            &format!("state={}", account.tag()),
        );
        let live: Option<String> = match account {
            LiveAccount::Authorized(scope) => Some(scope),
            LiveAccount::Changed | LiveAccount::Unconfirmed => None,
        };
        if let Some(token) = expect {
            if live.as_deref() != Some(token.scope.as_str())
                || !self.scope_holds(&token.scope, token.generation)
            {
                return Err(PASS_TOKEN_MISMATCH.to_string());
            }
        }
        let live = live.as_deref();

        // 2.
        self.guard.set_expected(live.map(str::to_string));
        let _expected = ExpectedScope(&self.guard);
        let mut checked: Option<Disk> = if slot.is_some() {
            Some(self.guard.check()?)
        } else {
            None
        };
        let rebuild = match &checked {
            None => true,
            Some(Disk::Matches(_)) => false,
            Some(Disk::Differs) => {
                self.emit("cloud_sync_ledger_rebuilt", "reason=disk_changed");
                true
            }
        };
        if rebuild {
            *slot = None;
            *slot = Some(self.build_engine()?);
            checked = None;
        }
        let hosted = slot
            .as_mut()
            .ok_or_else(|| "cloud sync engine unavailable".to_string())?;
        hosted.local.begin_pass();
        self.window.begin_pass();
        self.deferred_uploads.store(0, Ordering::Release);

        // 3. A cached engine was compared with the file in step 2; an engine built just now is
        // compared here, so the answer always comes from the file read through the guard.
        let scope_before = hosted.engine.ledger().scope.clone();
        let disk = match checked {
            Some(disk) => disk,
            None => self.guard.check()?,
        };
        let durable = match disk {
            Disk::Matches(state) => Some(state),
            Disk::Differs => None,
        };
        let drain_ok = match (live, durable.as_ref()) {
            (Some(live), Some(ScopeState::Bound(on_disk))) => {
                on_disk.as_str() == live && scope_before.as_deref() == Some(live)
            }
            _ => false,
        };

        // 4a. Deletions the ledger already queues. The engine writes whatever its ledger queues
        // (`pending_tombstones`) to the remote in this pass, so nothing may stay there without
        // evidence that it was handed over under THIS account in THIS consent epoch
        // (`Outbox::handed_at`). `prepare_pass_outbox` decides this and, in one save, moves every
        // unproven id into the unverified partition; only then are they withdrawn from the
        // ledger (`SyncEngine::withdraw_pending_tombstones`, crate patch 0007): the id leaves
        // `pending_tombstones`; its local tombstone is lifted only when the hand-over record
        // proves the hand-over created it (`lift`) and is kept otherwise (`keep`), in one ledger
        // write through the guard. The engine is not running (it runs at step 5). A refused write, or a ledger on
        // disk that differs from the engine's view (the guard would refuse the write), ends the
        // pass here with nothing flushed.
        let ledger_pending = hosted.engine.ledger().pending_tombstones.clone();
        let prepared = self.prepare_pass_outbox(live, scope_before.as_deref(), &ledger_pending)?;
        if !prepared.stale.is_empty() {
            if durable.is_none() {
                return Err(
                    "cloud sync ledger changed; queued deletions are not verified".to_string(),
                );
            }
            hosted
                .engine
                .withdraw_pending_tombstones(&prepared.lift, &prepared.keep)
                .map_err(|err| format!("withdraw cloud tombstones: {err}"))?;
        }

        // 4b. Hand over the live account's deletions of the durable epoch. The hand-over record is
        // saved first; the ledger write follows.
        let mut batch: BTreeSet<String> = BTreeSet::new();
        if let Some(live) = live {
            if drain_ok {
                if let Some(epoch) = prepared.epoch {
                    // An id the ledger holds as buried and confirmed (a tombstone, not queued)
                    // is not queued again: the remote already holds the deletion, and the
                    // tombstone is left exactly as it is. That holds only for a tombstone this
                    // account's ledger confirmed: an id with an unproven mark for this account,
                    // or with a legacy unscoped mark (provenance unknown), is queued anyway and
                    // its remote write performed (`unconfirmed`), with the existing tombstone
                    // value preserved; it is acknowledged only after that write is confirmed. `fresh` are the ids with no
                    // tombstone yet: the hand-over creates it, and only those may lose it in a
                    // withdrawal. Read under the engine lock, before the record is saved.
                    let mut queue: BTreeSet<String> = BTreeSet::new();
                    let mut fresh: BTreeSet<String> = BTreeSet::new();
                    let mut unconfirmed: BTreeSet<String> = BTreeSet::new();
                    {
                        let ledger = hosted.engine.ledger();
                        for id in &prepared.eligible {
                            let buried = ledger.tombstones.contains_key(id);
                            let queued = ledger.pending_tombstones.contains(id);
                            let doubtful = prepared.unproven.contains(id);
                            if buried && !queued && !doubtful {
                                continue;
                            }
                            queue.insert(id.clone());
                            if doubtful {
                                unconfirmed.insert(id.clone());
                            }
                            if !buried {
                                fresh.insert(id.clone());
                            }
                        }
                    }
                    if self.record_handover(live, epoch, &queue, &fresh)? {
                        // Every eligible id counts as handed: a confirmed one is acknowledged
                        // below without having been queued.
                        batch = prepared.eligible;
                        let ids: Vec<String> = queue.iter().cloned().collect();
                        hosted
                            .engine
                            .note_deleted_many(&ids, &unconfirmed)
                            .map_err(|err| format!("queue cloud tombstones: {err}"))?;
                    }
                }
            } else if !prepared.eligible.is_empty() {
                let why = if scope_before.as_deref() == Some(live) {
                    "disk_unverified"
                } else {
                    "ledger_not_bound"
                };
                self.emit(
                    "cloud_sync_drain_deferred",
                    &format!("count={} reason={why}", prepared.eligible.len()),
                );
            }
            if let Ok(mut suppressed) = self.suppressed.lock() {
                *suppressed = prepared.held;
            }
        }
        // Store-rebuild recovery: a rebuilt history needs the full zone, not the cursor the old
        // install had. Runs only for the consent-authorized scope the host's marker is bound to.
        let scope = self.consent.authorized_scope();
        let recovery = scope
            .as_deref()
            .is_some_and(|scope| self.host.recovery_pending(scope));
        if recovery {
            let flag = self.recovery_flag_name();
            hosted.engine.request_full_replay_once(&flag);
        } else {
            self.clear_recovery_flag();
        }

        // Activation (rev 68). The helper starts DISABLED; the account was observed above without
        // enabling it. Only now, with trusted consent admitted by `pass_gated` (and no disable
        // since), is it turned on, under `stop_gate`, so a disable either stops it afterwards or
        // is seen here and nothing starts. On failure nothing was transferred: the pass fails and
        // the next one tries again (durable consent is untouched).
        self.activate_transport_for_pass(consent_generation)?;

        // 5.
        let report = hosted.engine.run_pass();
        let held = self
            .suppressed
            .lock()
            .map(|mut suppressed| std::mem::take(&mut *suppressed))
            .unwrap_or_default();

        // The acknowledgement evidence: the ledger was bound to this same account on disk and in
        // memory before the pass (so no bind or reset happened, which would clear
        // `pending_tombstones` without any remote write) and no longer queues the id while still
        // holding its tombstone. The engine writes the ledger only after the remote saved the
        // record. The proof of ownership for an unverified id: it is a remote version of a ledger
        // that is bound to the live account now, in memory and on disk. A remote version is
        // recorded only from a record fetched from, or saved to, the zone of the account the
        // ledger is bound to, and an account switch resets the ledger, so the record exists in
        // that account's zone.
        let (bound_now, acknowledged, proven) = {
            let ledger = hosted.engine.ledger();
            let bound_now = ledger.scope.clone();
            let acknowledged: BTreeSet<String> = if drain_ok {
                batch
                    .iter()
                    .filter(|id| {
                        ledger.tombstones.contains_key(*id)
                            && !ledger.pending_tombstones.contains(*id)
                    })
                    .cloned()
                    .collect()
            } else {
                BTreeSet::new()
            };
            // No unverified deletion is promoted here. That an id is a remote version of the
            // bound account's ledger proves that account's zone holds the record; it does not
            // prove an unscoped deletion of that id was made for that account. Promotion needs
            // independent provenance of the account, which nothing in this module has, so the
            // set is empty and unverified deletions stay retained and counted.
            let proven: BTreeSet<String> = BTreeSet::new();
            (bound_now, acknowledged, proven)
        };
        drop(held);
        let metrics = hosted.engine.metrics();
        self.emit(
            "cloud_sync_pass",
            &format!(
                "{} remote_versions={} tombstones={} pending_uploads={} pending_tombstones={} pending_apply={}",
                pass_summary(&report),
                metrics.remote_versions,
                metrics.tombstones,
                metrics.pending_uploads,
                metrics.pending_tombstones,
                metrics.pending_apply
            ),
        );
        hosted.local.end_pass();
        let window_totals = self.window.finish_pass();
        if window_totals.stalled {
            self.emit("cloud_sync_feed_stalled", "reason=no_progressing_cursor");
        }
        let feed_cut = window_totals.truncated;
        let uploads_left = self.deferred_uploads.swap(0, Ordering::AcqRel);
        drop(slot);

        // 6.
        let mut drain_continues = false;
        if let Some(live) = live {
            if bound_now.as_deref() == Some(live) {
                match self.settle_outbox(live, &acknowledged, &proven) {
                    Ok(settled) => {
                        if settled.promoted > 0 {
                            self.emit(
                                "cloud_sync_deletions_proven",
                                &format!("count={}", settled.promoted),
                            );
                        }
                        if settled.unverified > 0 || settled.other_accounts > 0 {
                            self.emit(
                                "cloud_sync_deletion_backlog",
                                &format!(
                                    "unverified={} other_accounts={}",
                                    settled.unverified, settled.other_accounts
                                ),
                            );
                        }
                        // Another pass can hand over what waits: it bound the ledger just now,
                        // or this pass made progress (acknowledged or proven some) and more
                        // remain. A pass that made none asks for nothing, so this cannot loop.
                        let just_bound = !drain_ok && scope_before.as_deref() != Some(live);
                        drain_continues = settled.waiting > 0
                            && (just_bound || !acknowledged.is_empty() || settled.promoted > 0);
                    }
                    // Nothing was lost: the entries stay and the next pass repeats the write.
                    Err(err) => self.emit("cloud_sync_outbox_settle_failed", &err),
                }
            }
        }
        let synced = report.outcome == PassOutcome::Synced;
        // The feed verdict. Only a Synced pass read the feed to a conclusion; any other outcome
        // leaves the cross-pass record as it was (the scheduler's own retry rules apply to it).
        let mut halt: Option<&'static str> = None;
        if synced {
            let facts = FeedFacts {
                stalled: window_totals.stalled,
                cut: feed_cut,
                end_token: window_totals.end_token.as_deref(),
                applied: report.downloaded > 0 || report.tombstones_applied > 0,
            };
            let (verdict, backoff) = match self.feed_watch.lock() {
                Ok(mut watch) => {
                    let verdict = watch.judge(&facts);
                    (verdict, watch.backoff())
                }
                // The record cannot be read: treated as a halt at the longest backoff.
                Err(_) => (
                    FeedVerdict::Halt("watch_unavailable"),
                    Duration::from_secs(FEED_BACKOFF_MAX_SECS),
                ),
            };
            if let FeedVerdict::Halt(reason) = verdict {
                halt = Some(reason);
                self.emit(
                    "cloud_sync_feed_halted",
                    &format!("reason={reason} backoff_secs={}", backoff.as_secs()),
                );
                // No automatic pass is admitted before this instant, whoever ran this pass (the
                // scheduler or `delete_everywhere`). The request guarantees a next pass exists;
                // the scheduler's admission check holds it back until the instant.
                self.set_not_before(backoff);
                self.scheduler.request(PULL);
            }
        }
        let partial = feed_cut || uploads_left > 0 || drain_continues;
        let mut paused: Option<&'static str> = None;
        if !partial || halt.is_some() {
            // Nothing left over (or a halt, which takes its own backoff): the immediate count
            // starts again.
            if let Ok(mut watch) = self.feed_watch.lock() {
                watch.immediate_streak = 0;
            }
        }
        if partial {
            self.emit(
                "cloud_sync_pass_partial",
                &format!(
                    "feed_cut={feed_cut} uploads_left={uploads_left} deletions_continue={drain_continues}"
                ),
            );
            // Only a pass that ended Synced and made progress asks for the next one at once (the
            // feed advanced, or something was uploaded, downloaded, tombstoned or handed over),
            // so this cannot spin; any other outcome keeps the scheduler's own retry and backoff.
            let progressed = feed_cut
                || drain_continues
                || report.uploaded > 0
                || report.downloaded > 0
                || report.tombstones_written > 0
                || report.tombstones_applied > 0;
            // A halted pass never asks for an immediate next one (the backoff above governs).
            if synced && progressed && halt.is_none() {
                // The immediate reschedule is bounded on its own: whatever the cursors and the
                // counts were, `FEED_MAX_IMMEDIATE_PARTIAL_PASSES` immediate passes in a row end
                // in one backoff wait. This is not a feed failure: work continues afterwards,
                // the recovery stays unfinished and the status says `Paused`, never `Ready`. An
                // unreadable record takes the limit (it cannot prove the count).
                let limit_taken = self
                    .feed_watch
                    .lock()
                    .map_or(true, |mut watch| watch.note_immediate());
                if limit_taken {
                    paused = Some("pass_budget");
                    let wait = Duration::from_secs(FEED_BACKOFF_BASE_SECS);
                    self.emit(
                        "cloud_sync_pass_budget_pause",
                        &format!(
                            "limit={FEED_MAX_IMMEDIATE_PARTIAL_PASSES} backoff_secs={}",
                            wait.as_secs()
                        ),
                    );
                    // A next pass is guaranteed to exist (also when this pass did not come from
                    // the scheduler); admission holds it back until the instant.
                    self.set_not_before(wait);
                    self.scheduler.request(PULL);
                } else {
                    self.scheduler.request(PULL | PUSH);
                }
            }
        }
        // Recovery completes only after a FULLY synced pass: the replay reached the end of the
        // feed (not stalled, not cycling), and nothing is left over, stashed or queued. A halted
        // pass leaves the recovery flag and the host's marker as they are.
        if recovery && synced && !partial && halt.is_none() && paused.is_none() {
            if let Some(scope) = scope {
                self.host.recovery_complete(&scope, consent_generation)?;
            }
            self.clear_recovery_flag();
        }
        Ok(PassResult {
            paused,
            halt,
            report,
            ledger_scope: bound_now,
            partial,
        })
    }

    /// Run one engine pass (pull, merge, push, tombstones). `Ok(None)` = skipped (consent off,
    /// the host is busy, or the result was stale on completion). Needs a running tokio runtime.
    /// This is an explicit pass: it is not held back by the admission rule (`admission_wait`).
    /// The scheduler's automatic passes go through `pass_automatic`.
    pub async fn pass(self: &Arc<Self>) -> Result<Option<PassReport>, String> {
        self.pass_for(None).await
    }

    /// `pass`, optionally bound to a `delete_everywhere` token: the pass runs in the token's
    /// consent epoch (not a fresh read of it) and stops with `PASS_TOKEN_MISMATCH` before any
    /// scoped write when the live account or consent no longer equals the token. Explicit: never
    /// deferred by `not_before`.
    pub(super) async fn pass_for(
        self: &Arc<Self>,
        expect: Option<DeleteToken>,
    ) -> Result<Option<PassReport>, String> {
        Ok(match self.pass_gated(expect, false).await? {
            PassTurn::Done(report) => report,
            // Only an automatic pass is deferred by the admission rule.
            PassTurn::NotBefore(_) => None,
        })
    }

    /// An AUTOMATIC pass (the scheduler's: scheduled, retry, remote-event wake, local-change
    /// wake, status wake). Admission is checked again here, under `sync_lock`, before any engine
    /// work; see [`PassTurn::NotBefore`].
    pub(crate) async fn pass_automatic(self: &Arc<Self>) -> Result<PassTurn, String> {
        self.pass_gated(None, true).await
    }

    /// The one pass entry. `automatic` passes re-check the admission rule after `sync_lock` is
    /// acquired: the scheduler checked it before it waited for the lock, and a pass that ran in
    /// between (a direct pass, `delete_everywhere`) may have set `not_before` meanwhile. The
    /// re-check and the engine work are in the same critical section, so no pass can install a
    /// pause between them.
    pub(super) async fn pass_gated(
        self: &Arc<Self>,
        expect: Option<DeleteToken>,
        automatic: bool,
    ) -> Result<PassTurn, String> {
        if !self.consent.enabled() {
            return Ok(PassTurn::Done(None));
        }
        let consent_generation = match &expect {
            Some(token) => {
                if !self.scope_holds(&token.scope, token.generation) {
                    return Err(PASS_TOKEN_MISMATCH.to_string());
                }
                token.generation
            }
            None => self.scheduler.consent_generation(),
        };
        if let Some(reason) = self.host.busy_reason() {
            self.emit(
                "cloud_sync_deferred",
                &format!("phase=pass reason={reason}"),
            );
            self.notify_local_change();
            return Ok(PassTurn::Done(None));
        }
        let _sync_guard = self.sync_lock.lock().await;
        if let Some(reason) = self.host.busy_reason() {
            self.emit(
                "cloud_sync_deferred",
                &format!("phase=pass reason={reason}_after_lock"),
            );
            self.notify_local_change();
            return Ok(PassTurn::Done(None));
        }
        if automatic {
            if let Some(remaining) = self.admission_wait() {
                self.emit(
                    "cloud_sync_deferred",
                    "phase=pass reason=not_before_after_lock",
                );
                return Ok(PassTurn::NotBefore(remaining));
            }
        }
        let this = Arc::clone(self);
        let report = tokio::task::spawn_blocking(move || {
            this.run_engine_pass(consent_generation, expect.as_ref())
        })
        .await
        .map_err(|err| format!("cloud_sync_pass task join: {err}"))??;
        if !self.consent.enabled() || self.scheduler.consent_generation() != consent_generation {
            self.emit("cloud_sync_stale_completion_dropped", "phase=pass");
            return Ok(PassTurn::Done(None));
        }
        Ok(PassTurn::Done(Some(report)))
    }

    // ----- consent commands -----
}
