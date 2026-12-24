//! The sync pass. One `run_pass` mirrors the iOS `sync()` actor method and the
//! desktop `Coordinator::sync_pass`; see API.md for the shared contract.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::backoff::BackoffPolicy;
use crate::error::{SyncError, SyncResult};
use crate::ledger::{ConsentRequest, LedgerStore, RemoteVersion};
use crate::record::{field, read_tombstone, write_tombstone, FieldValue, RawRecord};
use crate::storage::LedgerStorage;
use crate::traits::*;

#[derive(Debug, Clone)]
pub struct SyncConfig {
    /// Upload chunk size for edits to records that already exist remotely.
    pub batch_size: usize,
    /// Tombstone write chunk size.
    pub tombstone_batch: usize,
    /// Publish never-seen items one record per save, oldest first, and stop
    /// new publication for the pass after the first failure (preserves
    /// history order: CloudKit gives no ordering inside one operation).
    pub ordered_new_publication: bool,
    /// Treat a known-published item that vanished from the local store as a
    /// local deletion (desktop). Apps with explicit `note_deleted` calls
    /// (iOS) leave this off. Only an item this store itself listed in an
    /// earlier pass counts, and only against a complete listing: an error
    /// fails the pass. When none of the listed items is left, the store is
    /// taken for lost or emptied, not for deleted by the user: nothing is
    /// inferred (event `local_deletions_held`), and only `note_deleted`
    /// deletes those items elsewhere.
    ///
    /// With it on, the store is also listed just before queued deletions are
    /// written: a queued id it lists was made again, so its deletion is
    /// withdrawn and not written. A store that cannot be listed gets none
    /// written. So call `note_deleted` only after the item is gone.
    pub infer_local_deletions: bool,
    /// When the signed-in account or scope differs from the one the ledger is bound to, pause
    /// instead of resetting the ledger and publishing local history into the new account. The
    /// pass reports [`PassOutcome::ConsentRequired`] and uploads, downloads and writes nothing
    /// until the app calls [`SyncEngine::grant_consent`]. Default `false` (the earlier silent
    /// reset), so existing apps keep their behaviour.
    pub require_consent_on_scope_change: bool,
    pub backoff: BackoffPolicy,
}

/// The app's answer to a [`PassOutcome::ConsentRequired`] pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentChoice {
    /// Publish this device's local items into the new account (and download its content).
    Merge,
    /// Keep this device's existing local items local: they are never published to the new
    /// account. The new account's content is still downloaded; items created or received after
    /// consent sync normally. Nothing local is deleted.
    StartFresh,
}

/// Keeps an error that stops only the writes; any other one ends the pass.
fn hold_write_error(held: &mut Option<SyncError>, error: SyncError) -> SyncResult<()> {
    if !error.stops_only_writes() {
        return Err(error);
    }
    *held = Some(error);
    Ok(())
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            batch_size: 200,
            tombstone_batch: 50,
            ordered_new_publication: true,
            infer_local_deletions: false,
            require_consent_on_scope_change: false,
            backoff: BackoffPolicy::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PassOutcome {
    /// Everything applied; token advanced; no pending work.
    Synced,
    /// Token advanced but some uploads/tombstones/applies remain queued.
    Pending(String),
    /// Backoff window still open; nothing was attempted.
    Deferred {
        secs: f64,
    },
    Unavailable(String),
    Disabled,
    /// The signed-in account or scope changed and the app has not consented. Nothing was
    /// uploaded, downloaded or written. Call [`SyncEngine::grant_consent`] with `to`.
    ConsentRequired(ConsentRequest),
    /// Auth generation changed or sync was switched off mid-pass.
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PassReport {
    pub outcome: PassOutcome,
    pub uploaded: usize,
    pub downloaded: usize,
    pub tombstones_applied: usize,
    pub tombstones_written: usize,
    pub quarantined: usize,
    pub blocked_reuploads: usize,
    /// Seconds until the next pass should run, when one is scheduled.
    pub retry_after_secs: Option<f64>,
}

impl PassReport {
    fn new() -> Self {
        Self {
            outcome: PassOutcome::Synced,
            uploaded: 0,
            downloaded: 0,
            tombstones_applied: 0,
            tombstones_written: 0,
            quarantined: 0,
            blocked_reuploads: 0,
            retry_after_secs: None,
        }
    }
}

/// Cumulative engine counters and current ledger queue sizes, from [`SyncEngine::metrics`].
/// Queue sizes are the figures that grow resident memory: the ledger keeps one remote
/// version per record and is serialized in full on every durable write.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncMetrics {
    /// Passes run since the engine was built (including deferred ones).
    pub passes: u64,
    /// Passes that ended `Failed` or `Unavailable`.
    pub failed_passes: u64,
    /// Wall-clock duration of the most recent pass, in milliseconds.
    pub last_pass_ms: u64,
    pub downloaded_total: u64,
    pub uploaded_total: u64,
    pub tombstones_applied_total: u64,
    pub tombstones_written_total: u64,
    /// Remote versions cached in the ledger (one per known record).
    pub remote_versions: u64,
    /// Tombstones the ledger blocks re-import of, forever.
    pub tombstones: u64,
    pub pending_uploads: u64,
    pub pending_tombstones: u64,
    /// Downloaded records whose local apply was deferred.
    pub pending_apply: u64,
}

/// Runtime figures of the engine, computed on call by [`SyncEngine::status`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncStatus {
    /// Pass counters and the ledger queue sizes (`pending_*`, `remote_versions`).
    pub metrics: SyncMetrics,
    /// Resident memory, CPU time and I/O counters of the whole process (the engine runs in it and
    /// has no thread of its own), or `None` when the host cannot report them. See
    /// `rightkit_child_process::ProcessUsage`.
    #[cfg(feature = "process-usage")]
    pub process: Option<rightkit_child_process::ProcessUsage>,
}

#[derive(Debug, Default)]
struct Counters {
    passes: u64,
    failed_passes: u64,
    last_pass_ms: u64,
    downloaded: u64,
    uploaded: u64,
    tombstones_applied: u64,
    tombstones_written: u64,
}

const MAX_CONFLICT_ROUNDS: usize = 4;
/// Local items fetched per `LocalStore::list_page` call during a pass.
const LOCAL_PAGE_SIZE: usize = 1000;
/// Downloaded items decoded and handed to `LocalStore::apply_remote` per call.
const APPLY_CHUNK: usize = 1000;

enum Resolved {
    /// Re-saved on top of the server's version.
    Saved,
    /// The server version stands (applied locally, tombstoned, or equal).
    RemoteWon,
    Failed(String),
    /// The server record cannot be decoded. It stays as it is and does not stop newer items.
    Undecodable(String),
}

enum RemoteState {
    /// Header of the decoded record; the body is re-decoded from `record` when needed, so
    /// decoded items are never held for the whole delta.
    Live(ItemHeader),
    Tombstone,
}

struct RemoteEntry {
    id: String,
    record_name: String,
    /// updatedAt for live records, deletedAt for tombstones.
    version_ms: i64,
    state: RemoteState,
    record: RawRecord,
}

impl RemoteEntry {
    fn is_tombstone(&self) -> bool {
        matches!(self.state, RemoteState::Tombstone)
    }
    /// Total order for alias reduction: tombstone > live, then newer
    /// version, then larger record name (deterministic on every device).
    fn rank(&self) -> (bool, i64, &str) {
        (
            self.is_tombstone(),
            self.version_ms,
            self.record_name.as_str(),
        )
    }
}

pub struct SyncEngine<M: RecordMapper> {
    mapper: Arc<M>,
    backend: Arc<dyn Backend>,
    auth: Arc<dyn AuthProvider>,
    local: Arc<dyn LocalStore<M::Item>>,
    policy: Box<dyn ConflictPolicy<M::Item>>,
    clock: Arc<dyn Clock>,
    observer: Arc<dyn SyncObserver>,
    hooks: Arc<dyn PassHooks>,
    config: SyncConfig,
    store: LedgerStore,
    replay_flags: Vec<String>,
    counters: Counters,
    /// Set by `bind_account` for the pass in flight when it stopped on a consent gate.
    gate: Option<ConsentRequest>,
    local_page_size: usize,
    /// Most uploads one pass holds and sends; 0 = no limit.
    max_uploads: usize,
}

pub struct SyncEngineBuilder<M: RecordMapper> {
    mapper: Arc<M>,
    backend: Arc<dyn Backend>,
    local: Arc<dyn LocalStore<M::Item>>,
    storage: Box<dyn LedgerStorage>,
    auth: Arc<dyn AuthProvider>,
    policy: Box<dyn ConflictPolicy<M::Item>>,
    clock: Arc<dyn Clock>,
    observer: Arc<dyn SyncObserver>,
    hooks: Arc<dyn PassHooks>,
    config: SyncConfig,
    local_page_size: usize,
    max_uploads: usize,
}

impl<M: RecordMapper + 'static> SyncEngineBuilder<M> {
    pub fn new(
        mapper: Arc<M>,
        backend: Arc<dyn Backend>,
        local: Arc<dyn LocalStore<M::Item>>,
        storage: Box<dyn LedgerStorage>,
    ) -> Self
    where
        M::Item: 'static,
    {
        Self {
            mapper,
            backend,
            local,
            storage,
            auth: Arc::new(AlwaysAvailable),
            policy: Box::new(LastWriterWins),
            clock: Arc::new(SystemClock),
            observer: Arc::new(NullObserver),
            hooks: Arc::new(NoHooks),
            config: SyncConfig::default(),
            local_page_size: LOCAL_PAGE_SIZE,
            max_uploads: 0,
        }
    }
    /// Items requested per `LocalStore::list_page` call during a pass (default 1000, minimum 1).
    pub fn local_page_size(mut self, n: usize) -> Self {
        self.local_page_size = n.max(1);
        self
    }
    /// Most items one pass keeps in memory to upload (default 0 = no limit). The pass keeps the
    /// `n` that sort first by (origin time, record name), the order uploads already use, and
    /// leaves the rest for a later pass: they are not marked as published, so the next scan finds
    /// them again. When any were left, the pass reports the event `uploads_deferred` with their
    /// count, so the host can run another pass at once. Without a limit a first sync of a large
    /// store holds every item to publish at the same time.
    pub fn max_uploads_per_pass(mut self, n: usize) -> Self {
        self.max_uploads = n;
        self
    }
    pub fn auth(mut self, v: Arc<dyn AuthProvider>) -> Self {
        self.auth = v;
        self
    }
    pub fn policy(mut self, v: Box<dyn ConflictPolicy<M::Item>>) -> Self {
        self.policy = v;
        self
    }
    pub fn clock(mut self, v: Arc<dyn Clock>) -> Self {
        self.clock = v;
        self
    }
    pub fn observer(mut self, v: Arc<dyn SyncObserver>) -> Self {
        self.observer = v;
        self
    }
    pub fn hooks(mut self, v: Arc<dyn PassHooks>) -> Self {
        self.hooks = v;
        self
    }
    pub fn config(mut self, v: SyncConfig) -> Self {
        self.config = v;
        self
    }
    pub fn build(self) -> SyncResult<SyncEngine<M>> {
        let store = LedgerStore::open(self.storage)?;
        if store.recovered_from_corruption {
            self.observer
                .event("ledger_recovered", "ledger unreadable; full replay");
        }
        Ok(SyncEngine {
            mapper: self.mapper,
            backend: self.backend,
            auth: self.auth,
            local: self.local,
            policy: self.policy,
            clock: self.clock,
            observer: self.observer,
            hooks: self.hooks,
            config: self.config,
            store,
            replay_flags: Vec::new(),
            counters: Counters::default(),
            gate: None,
            local_page_size: self.local_page_size,
            max_uploads: self.max_uploads,
        })
    }
}

struct Fetched {
    records: Vec<RawRecord>,
    deleted: Vec<String>,
    token: Option<Vec<u8>>,
    /// The ledger's set-aside records as this feed leaves them.
    unreadable: BTreeMap<String, UnreadableRecord>,
}

impl<M: RecordMapper + 'static> SyncEngine<M>
where
    M::Item: 'static,
{
    pub fn ledger(&self) -> &crate::ledger::Ledger {
        self.store.ledger()
    }

    /// The scope change currently awaiting consent, if any. Durable: it survives a restart and
    /// is also reported by [`PassOutcome::ConsentRequired`].
    pub fn consent_request(&self) -> Option<ConsentRequest> {
        self.store.ledger().pending_consent.clone()
    }

    /// Record explicit consent to sync into the new account `to` (the `to` of the pending
    /// [`ConsentRequest`]). Resets the ledger for the new scope (the old account's cursor,
    /// versions and queued deletions never reach it) and lets the next pass run. Refused when
    /// nothing is pending, when `to` is not the pending target, or when the signed-in scope has
    /// since moved on (the next pass then raises a fresh request).
    pub fn grant_consent(&mut self, to: &str, choice: ConsentChoice) -> SyncResult<()> {
        let Some(req) = self.store.ledger().pending_consent.clone() else {
            return Err(SyncError::Transient(
                "no scope change is awaiting consent".into(),
            ));
        };
        if req.to != to {
            return Err(SyncError::Transient(
                "consent names a different account than the one pending".into(),
            ));
        }
        if let Some(current) = self.auth.account_scope() {
            if current != req.to {
                return Err(SyncError::Transient(
                    "the signed-in account changed again; consent is stale".into(),
                ));
            }
        }
        let withheld: BTreeSet<String> = match choice {
            ConsentChoice::Merge => BTreeSet::new(),
            ConsentChoice::StartFresh => {
                let mut ids = BTreeSet::new();
                self.scan_local(|i| {
                    ids.insert(self.mapper.header(&i).id);
                    Ok(())
                })?;
                ids
            }
        };
        self.hooks.on_account_switch(&req.from, &req.to);
        let scope = req.to.clone();
        self.store.mutate(|l| {
            *l = crate::ledger::Ledger::default();
            l.scope = Some(scope);
            l.withheld = withheld;
        })?;
        self.gate = None;
        self.observer.event(
            "consent_granted",
            match choice {
                ConsentChoice::Merge => "merge",
                ConsentChoice::StartFresh => "start_fresh",
            },
        );
        Ok(())
    }

    /// Visit every local item once, a page at a time through `LocalStore::list_page` (falling
    /// back to one `all()` call for stores that do not page), so only one page is resident.
    /// The visitor must not call back into the local store.
    fn scan_local(&self, mut each: impl FnMut(M::Item) -> SyncResult<()>) -> SyncResult<()> {
        let size = self.local_page_size.max(1);
        let mut cursor: Option<String> = None;
        loop {
            let (page, last) = match self.local.list_page(cursor.as_deref(), size)? {
                Some(p) => {
                    let last = p.len() < size;
                    (p, last)
                }
                None => (self.local.all()?, true),
            };
            let next = if last {
                None
            } else {
                page.last().map(|i| self.mapper.header(i).id)
            };
            if let (Some(n), Some(c)) = (next.as_ref(), cursor.as_ref()) {
                if n <= c {
                    return Err(SyncError::Persistence(
                        "LocalStore::list_page did not advance past its cursor".into(),
                    ));
                }
            }
            for item in page {
                each(item)?;
            }
            match next {
                Some(n) => cursor = Some(n),
                None => return Ok(()),
            }
        }
    }

    /// Offline queue: record that `id` changed locally. Durable immediately.
    pub fn note_changed(&mut self, id: &str) -> SyncResult<()> {
        let id = id.to_string();
        self.store.mutate(|l| {
            if !l.tombstones.contains_key(&id) {
                l.pending_uploads.insert(id);
            }
        })
    }

    /// Local deletion: block the id and queue a tombstone write. Durable.
    pub fn note_deleted(&mut self, id: &str) -> SyncResult<()> {
        let now = self.clock.now_ms();
        let id = id.to_string();
        self.store.mutate(|l| {
            l.bury(&id, now);
            l.pending_tombstones.insert(id);
        })
    }

    /// [`SyncEngine::note_deleted`] for many ids with one durable ledger write. The ledger is
    /// serialized and replaced in full on every write, so a caller with many deletions must not
    /// call `note_deleted` in a loop. Nothing is written when no id is queued.
    ///
    /// An id is in one of three states: (a) not buried; (b) buried and confirmed (in
    /// `tombstones`, not in `pending_tombstones`: the remote already holds the deletion); (c)
    /// buried and pending. A state (b) id is a no-op: it is not queued again and its tombstone
    /// value is not rewritten, so a later withdrawal can never lift a confirmed deletion. The one
    /// exception is an id in `unconfirmed`, which the caller cannot vouch the remote holds (a
    /// tombstone kept after its queued write was withdrawn without proof); it is queued again.
    /// An id that already has a tombstone keeps that tombstone's value; only an id with none is
    /// buried (now). Returns how many ids were queued.
    pub fn note_deleted_many(
        &mut self,
        ids: &[String],
        unconfirmed: &BTreeSet<String>,
    ) -> SyncResult<usize> {
        let now = self.clock.now_ms();
        let queue: Vec<String> = {
            let ledger = self.store.ledger();
            ids.iter()
                .filter(|id| {
                    let confirmed = ledger.tombstones.contains_key(*id)
                        && !ledger.pending_tombstones.contains(*id);
                    !confirmed || unconfirmed.contains(*id)
                })
                .cloned()
                .collect()
        };
        if queue.is_empty() {
            return Ok(0);
        }
        self.store.mutate(|l| {
            for id in &queue {
                if !l.tombstones.contains_key(id) {
                    l.bury(id, now);
                }
                l.pending_tombstones.insert(id.clone());
            }
        })?;
        Ok(queue.len())
    }

    /// Withdraw queued tombstones the caller can no longer vouch for. Every id of `lift` and
    /// `keep` that is in `pending_tombstones` leaves the queue, so it is not written to the
    /// zone. `lift` names ids whose tombstone the caller proves it created (no tombstone existed
    /// before it queued them): that local tombstone is lifted with the queue entry, so the stale
    /// deletion neither reaches the remote nor keeps suppressing the record. `keep` names every
    /// other queued id (prior state unknown): its tombstone stays, so local suppression is not
    /// lifted; an id in both lists is kept. Ids that are not queued are left alone: a tombstone
    /// the remote already acknowledged (in `tombstones`, not in `pending_tombstones`) is never
    /// touched, so a confirmed deletion survives a requeue followed by a withdrawal. One durable
    /// ledger write; nothing is written when no id is queued. Returns how many ids left the
    /// queue. A failed write rolls the change back.
    pub fn withdraw_pending_tombstones(
        &mut self,
        lift: &[String],
        keep: &[String],
    ) -> SyncResult<usize> {
        let (queued, lifted): (BTreeSet<String>, BTreeSet<String>) = {
            let ledger = self.store.ledger();
            let kept: BTreeSet<&String> = keep.iter().collect();
            let queued: BTreeSet<String> = lift
                .iter()
                .chain(keep.iter())
                .filter(|id| ledger.pending_tombstones.contains(*id))
                .cloned()
                .collect();
            let lifted: BTreeSet<String> = lift
                .iter()
                .filter(|id| queued.contains(*id) && !kept.contains(id))
                .cloned()
                .collect();
            (queued, lifted)
        };
        if queued.is_empty() {
            return Ok(0);
        }
        self.store.mutate(|l| {
            for id in &queued {
                l.pending_tombstones.remove(id);
            }
            for id in &lifted {
                l.tombstones.remove(id);
            }
        })?;
        Ok(queued.len())
    }

    /// Replay the whole zone once for `flag` (one-shot repair migrations).
    pub fn request_full_replay_once(&mut self, flag: &str) {
        if !self.store.ledger().flags.contains(flag) {
            self.replay_flags.push(flag.to_string());
        }
    }

    /// Runs one sync pass and records it in [`SyncEngine::metrics`].
    pub fn run_pass(&mut self) -> PassReport {
        let started = Instant::now();
        let rep = self.run_pass_once();
        self.record_pass(&rep, started.elapsed());
        rep
    }

    fn record_pass(&mut self, rep: &PassReport, elapsed: Duration) {
        let c = &mut self.counters;
        c.passes += 1;
        if matches!(
            rep.outcome,
            PassOutcome::Failed(_) | PassOutcome::Unavailable(_)
        ) {
            c.failed_passes += 1;
        }
        c.last_pass_ms = elapsed.as_millis() as u64;
        c.downloaded += rep.downloaded as u64;
        c.uploaded += rep.uploaded as u64;
        c.tombstones_applied += rep.tombstones_applied as u64;
        c.tombstones_written += rep.tombstones_written as u64;
    }

    /// Pass counters, ledger queue sizes and process resource usage, read now. No polling thread
    /// runs for this.
    pub fn status(&self) -> SyncStatus {
        SyncStatus {
            metrics: self.metrics(),
            #[cfg(feature = "process-usage")]
            process: rightkit_child_process::process_usage().ok(),
        }
    }

    /// Cumulative pass counters and current ledger queue sizes.
    pub fn metrics(&self) -> SyncMetrics {
        let l = self.store.ledger();
        let c = &self.counters;
        SyncMetrics {
            passes: c.passes,
            failed_passes: c.failed_passes,
            last_pass_ms: c.last_pass_ms,
            downloaded_total: c.downloaded,
            uploaded_total: c.uploaded,
            tombstones_applied_total: c.tombstones_applied,
            tombstones_written_total: c.tombstones_written,
            remote_versions: l.remote_versions.len() as u64,
            tombstones: l.tombstones.len() as u64,
            pending_uploads: l.pending_uploads.len() as u64,
            pending_tombstones: l.pending_tombstones.len() as u64,
            pending_apply: l.pending_apply.len() as u64,
        }
    }

    fn run_pass_once(&mut self) -> PassReport {
        let mut rep = PassReport::new();
        if !self.auth.enabled() {
            rep.outcome = PassOutcome::Disabled;
            return rep;
        }
        let now = self.clock.now_ms();
        if let Some(until) = self.store.ledger().retry_after_ms {
            if until > now {
                let secs = (until - now) as f64 / 1000.0;
                rep.outcome = PassOutcome::Deferred { secs };
                rep.retry_after_secs = Some(secs);
                return rep;
            }
        }
        let generation = self.auth.generation();
        self.gate = None;
        let result = self.pass_inner(generation, &mut rep);
        if let Some(req) = self.gate.take() {
            if result.is_ok() {
                rep.outcome = PassOutcome::ConsentRequired(req);
                return rep;
            }
        }
        match result {
            Ok(pending) => {
                let result = self.store.mutate(|l| {
                    if pending.is_none() {
                        l.consecutive_failures = 0;
                        l.retry_after_ms = None;
                    }
                });
                match (result, pending) {
                    (Err(e), _) => self.fail(e, &mut rep),
                    (Ok(()), None) => rep.outcome = PassOutcome::Synced,
                    (Ok(()), Some(why)) => {
                        let secs = self.config.backoff.pending_floor_secs;
                        let until = self.clock.now_ms() + (secs * 1000.0) as i64;
                        let _ = self.store.mutate(|l| l.retry_after_ms = Some(until));
                        rep.retry_after_secs = Some(secs);
                        rep.outcome = PassOutcome::Pending(why);
                    }
                }
            }
            Err(e) => self.fail(e, &mut rep),
        }
        rep
    }

    fn fail(&mut self, e: SyncError, rep: &mut PassReport) {
        if e == SyncError::Cancelled {
            rep.outcome = PassOutcome::Cancelled;
            return;
        }
        self.observer.event("pass_failed", &e.to_string());
        let failures = self.store.ledger().consecutive_failures.saturating_add(1);
        let secs = self
            .config
            .backoff
            .delay_secs(failures, e.retry_hint_secs());
        let until = self.clock.now_ms() + (secs * 1000.0) as i64;
        let _ = self.store.mutate(|l| {
            l.consecutive_failures = failures;
            l.retry_after_ms = Some(until);
        });
        rep.retry_after_secs = Some(secs);
        rep.outcome = match e {
            SyncError::Unavailable(d) => PassOutcome::Unavailable(d),
            other => PassOutcome::Failed(other.to_string()),
        };
    }

    /// Takes ids off `listed` before the zone's version is written over them. An item that is there
    /// afterwards then proves nothing about the others, however the pass ends.
    fn unlist(&mut self, ids: &[&str]) -> SyncResult<()> {
        if ids
            .iter()
            .any(|id| self.store.ledger().listed.contains(*id))
        {
            self.store.mutate(|l| {
                for id in ids {
                    l.listed.remove(*id);
                }
            })?;
        }
        Ok(())
    }

    /// A conditional save lost a race. Read the server record, decide with
    /// the conflict policy (tombstone always wins) and either re-save on top
    /// of the server's change tag, take the remote, or keep both unchanged.
    /// Bounded: a record that keeps changing under us stays pending.
    fn resolve_conflict(
        &mut self,
        header: &ItemHeader,
        item: &M::Item,
        name: &str,
        mut server: Option<RawRecord>,
        generation: u64,
        rep: &mut PassReport,
    ) -> SyncResult<Resolved> {
        for _ in 0..MAX_CONFLICT_ROUNDS {
            self.check_current(generation)?;
            let server_rec = match server.take() {
                Some(r) => r,
                None => match self.backend.fetch_record(name)? {
                    Some(r) => r,
                    None => return Ok(Resolved::Failed("conflicting record vanished".into())),
                },
            };
            self.observer.event("save_conflict", name);
            if let Some((id, deleted_at)) = read_tombstone(&server_rec) {
                self.local.remove(&id)?;
                self.store.mutate(|l| l.bury(&id, deleted_at))?;
                rep.tombstones_applied += 1;
                return Ok(Resolved::RemoteWon);
            }
            let remote_item = match self.mapper.decode(&server_rec) {
                Ok(i) => i,
                Err(e) => {
                    rep.quarantined += 1;
                    return Ok(Resolved::Undecodable(format!(
                        "server record undecodable: {e}"
                    )));
                }
            };
            let rh = self.mapper.header(&remote_item);
            if self
                .policy
                .upload_local_over_remote(header, item, &rh, &remote_item)
            {
                let mut rec = server_rec;
                rec.set(field::ID, FieldValue::Text(header.id.clone()));
                rec.set(field::CREATED_AT, FieldValue::Date(header.created_at_ms));
                rec.set(field::UPDATED_AT, FieldValue::Date(header.updated_at_ms));
                rec.fields.remove(field::DELETED_AT);
                self.mapper.encode(item, &mut rec);
                let outcomes = self
                    .backend
                    .save_records(&[rec], SavePolicy::IfServerUnchanged)?;
                let Some(o) = outcomes.into_iter().next() else {
                    return Ok(Resolved::Failed("no save outcome".into()));
                };
                match o.result {
                    Ok(()) => return Ok(Resolved::Saved),
                    Err(SyncError::Conflict) => server = o.server_record,
                    Err(e) => return Ok(Resolved::Failed(e.to_string())),
                }
                continue;
            }
            let version = RemoteVersion {
                record_name: name.to_string(),
                updated_at_ms: rh.updated_at_ms,
            };
            if self.policy.accept_remote_over_local(header, &rh) {
                self.check_current(generation)?;
                self.unlist(&[header.id.as_str()])?;
                match self.local.apply_remote(&[remote_item])?.into_iter().next() {
                    Some(ApplyOutcome::Deferred(_)) => {
                        let id = header.id.clone();
                        self.store.mutate(|l| {
                            l.pending_apply.insert(id, server_rec);
                        })?;
                    }
                    _ => rep.downloaded += 1,
                }
            }
            let id = header.id.clone();
            self.store.mutate(|l| {
                l.pending_uploads.remove(&id);
                l.remote_versions.insert(id, version);
            })?;
            return Ok(Resolved::RemoteWon);
        }
        Ok(Resolved::Failed("conflict retries exhausted".into()))
    }

    /// Bind the ledger to the signed-in account scope; reset it when the
    /// scope changed so one account's cursor, versions and queued deletions
    /// are never applied to another.
    ///
    /// With `require_consent_on_scope_change` a switch from a bound scope is not applied: the
    /// ledger is left untouched, the request is persisted and `self.gate` is set so the pass
    /// stops before any I/O.
    fn bind_account(&mut self, generation: u64) -> SyncResult<()> {
        self.check_current(generation)?;
        let Some(scope) = self.auth.account_scope() else {
            return Ok(());
        };
        match self.store.ledger().scope.clone() {
            Some(bound) if bound == scope => {
                if self.store.ledger().pending_consent.is_some() {
                    // The account went back to the bound one: the request is moot.
                    self.store.mutate(|l| l.pending_consent = None)?;
                }
                Ok(())
            }
            Some(bound) if self.config.require_consent_on_scope_change => {
                let req = ConsentRequest {
                    from: bound,
                    to: scope,
                };
                if self.store.ledger().pending_consent.as_ref() != Some(&req) {
                    let stored = req.clone();
                    self.store.mutate(|l| l.pending_consent = Some(stored))?;
                    self.observer
                        .event("consent_required", &format!("{} -> {}", req.from, req.to));
                }
                self.gate = Some(req);
                Ok(())
            }
            None => {
                // Ledger from before scoping: keep tombstones (they only
                // suppress local copies); never import its cursor, versions,
                // aliases or queued deletions into this account.
                let dropped = {
                    let l = self.store.ledger();
                    l.change_token.is_some()
                        || !l.remote_versions.is_empty()
                        || !l.aliases.is_empty()
                        || !l.pending_tombstones.is_empty()
                };
                self.store.mutate(|l| {
                    l.scope = Some(scope);
                    l.change_token = None;
                    l.remote_versions.clear();
                    l.aliases.clear();
                    l.listed.clear();
                    l.unreadable.clear();
                    l.pending_tombstones.clear();
                    l.has_synced = false;
                })?;
                if dropped {
                    self.observer
                        .event("legacy_ledger_unscoped", "pre-scope ledger state dropped");
                }
                Ok(())
            }
            Some(bound) => {
                self.hooks.on_account_switch(&bound, &scope);
                self.store.mutate(|l| {
                    *l = crate::ledger::Ledger::default();
                    l.scope = Some(scope.clone());
                })?;
                self.observer.event("account_switched", "ledger reset");
                Ok(())
            }
        }
    }

    /// Where each key of the set-aside records stands, asked once per key.
    fn unreadable_keys(&self) -> SyncResult<BTreeMap<(u32, Option<String>), UnreadableKey>> {
        let mut keys = BTreeMap::new();
        for record in self.store.ledger().unreadable.values() {
            let key = (record.key_version, record.key_id.clone());
            if let std::collections::btree_map::Entry::Vacant(slot) = keys.entry(key) {
                slot.insert(self.backend.unreadable_key(record)?);
            }
        }
        Ok(keys)
    }

    /// Whether the zone's record of `id` is one set aside as unreadable.
    fn is_unreadable(&self, id: &str) -> bool {
        let l = self.store.ledger();
        l.unreadable.contains_key(&self.mapper.record_name(id))
            || l.remote_versions
                .get(id)
                .is_some_and(|v| l.unreadable.contains_key(&v.record_name))
    }

    fn check_current(&self, generation: u64) -> SyncResult<()> {
        if self.auth.enabled() && self.auth.generation() == generation {
            Ok(())
        } else {
            Err(SyncError::Cancelled)
        }
    }

    /// Returns `Some(reason)` when the pass finished with queued work left.
    fn pass_inner(&mut self, generation: u64, rep: &mut PassReport) -> SyncResult<Option<String>> {
        self.auth.availability()?;
        // `availability` refreshes the account identity, which may bump the
        // generation; the pass belongs to the generation observed after it.
        let generation = self.auth.generation().max(generation);
        self.bind_account(generation)?;
        if self.gate.is_some() {
            return Ok(None);
        }
        self.backend.prepare()?;
        self.check_current(generation)?;

        // A write the zone refuses for now (a full drive) ends the writing, not the receiving: the
        // error is kept, nothing more is sent, and the pass ends with it.
        let mut write_error: Option<SyncError> = None;

        // Domain announce-style records go first; failure fails the pass.
        let mut extras = self.store.ledger().extras.clone();
        let outbound = self.hooks.outbound(&mut extras);
        if !outbound.is_empty() {
            self.check_current(generation)?;
            if let Err(e) = self.write_required(&outbound) {
                hold_write_error(&mut write_error, e)?;
            }
        }
        self.check_current(generation)?;
        if write_error.is_none() {
            self.store.mutate(|l| l.extras = extras)?;
        }

        // One-shot full replays (repair migrations) reset only the cursor.
        if !self.replay_flags.is_empty() {
            self.store.mutate(|l| l.change_token = None)?;
        }

        // The key of a set-aside record has arrived: the whole zone is asked for again.
        let keys = self.unreadable_keys()?;
        if keys.values().any(|k| *k == UnreadableKey::Arrived) {
            self.store.mutate(|l| {
                l.unreadable.retain(|_, r| {
                    keys.get(&(r.key_version, r.key_id.clone())) != Some(&UnreadableKey::Arrived)
                });
                l.change_token = None;
            })?;
        }

        let fetched = self.fetch_all(generation)?;
        // Set aside durably before the cursor can pass them.
        let known = &self.store.ledger().unreadable;
        rep.quarantined += fetched
            .unreadable
            .keys()
            .filter(|name| !known.contains_key(*name))
            .count();
        if *known != fetched.unreadable {
            let unreadable = fetched.unreadable;
            self.store.mutate(|l| l.unreadable = unreadable)?;
        }
        let set_aside = self.store.ledger().unreadable.len();
        if set_aside > 0 {
            self.observer
                .event("records_unreadable", &set_aside.to_string());
        }
        // A device behind a rotation would seal with the key that was rotated away, which a
        // revoked device still holds: it receives, and sends nothing.
        let newer = self
            .unreadable_keys()?
            .into_iter()
            .filter(|(_, state)| *state == UnreadableKey::Newer)
            .map(|((version, _), _)| version)
            .max();
        if let Some(version) = newer {
            write_error.get_or_insert_with(|| {
                SyncError::Unavailable(format!(
                    "records are sealed with key version {version}, which this device does not hold yet; nothing is sent"
                ))
            });
        }
        let mapper_type = self.mapper.record_type().to_string();
        let mut entries: Vec<RemoteEntry> = Vec::new();
        let mut foreign: Vec<RawRecord> = Vec::new();
        for record in fetched.records {
            if record.record_type != mapper_type {
                foreign.push(record);
                continue;
            }
            if let Some((id, deleted_at)) = read_tombstone(&record) {
                entries.push(RemoteEntry {
                    id,
                    record_name: record.record_name.clone(),
                    version_ms: deleted_at,
                    state: RemoteState::Tombstone,
                    record,
                });
                continue;
            }
            match self.mapper.decode(&record) {
                Ok(item) => {
                    let h = self.mapper.header(&item);
                    entries.push(RemoteEntry {
                        id: h.id.clone(),
                        record_name: record.record_name.clone(),
                        version_ms: h.updated_at_ms,
                        state: RemoteState::Live(h),
                        record,
                    });
                }
                Err(why) => {
                    // A bad record never blocks the page (both platforms).
                    rep.quarantined += 1;
                    self.observer.event(
                        "record_quarantined",
                        &format!("{}: {why}", record.record_name),
                    );
                }
            }
        }
        // Server-side hard deletions of records we know behave as tombstones.
        for name in &fetched.deleted {
            let known = self
                .store
                .ledger()
                .aliases
                .iter()
                .find(|(_, names)| names.contains(name))
                .map(|(id, _)| id.clone())
                .or_else(|| {
                    self.store
                        .ledger()
                        .remote_versions
                        .contains_key(name)
                        .then(|| name.clone())
                });
            if let Some(id) = known {
                if !entries.iter().any(|e| e.id == id && e.is_tombstone()) {
                    let mut record = RawRecord::new(&mapper_type, name);
                    let now = self.clock.now_ms();
                    write_tombstone(&mut record, &id, now, &[]);
                    entries.push(RemoteEntry {
                        id,
                        record_name: name.clone(),
                        version_ms: now,
                        state: RemoteState::Tombstone,
                        record,
                    });
                }
            }
        }
        if rep.quarantined > 0 {
            let n = rep.quarantined as u64;
            self.store.mutate(|l| l.quarantined_total += n)?;
        }

        // Aliases: every record name ever seen for a logical id.
        self.store.mutate(|l| {
            for e in &entries {
                l.aliases
                    .entry(e.id.clone())
                    .or_default()
                    .insert(e.record_name.clone());
            }
        })?;

        // Reduce duplicate records of one logical id.
        let mut canonical: BTreeMap<String, RemoteEntry> = BTreeMap::new();
        for entry in entries {
            match canonical.get(&entry.id) {
                Some(cur) if cur.rank() >= entry.rank() => {}
                _ => {
                    canonical.insert(entry.id.clone(), entry);
                }
            }
        }

        // Domain-owned record types (queue requests etc.).
        let mut unanswered = false;
        if !foreign.is_empty() {
            let mut extras = self.store.ledger().extras.clone();
            let responses = self.hooks.on_foreign_records(&foreign, &mut extras);
            // Responses are durable on the zone BEFORE the extras that record
            // them are persisted, and after a failed write the change token
            // never passes the request: the delta replays and the idempotent
            // hook answers again. Never acknowledge a request whose response
            // never landed.
            if !responses.is_empty() {
                self.check_current(generation)?;
                if write_error.is_none() {
                    if let Err(e) = self.write_required(&responses) {
                        self.observer.event("foreign_write_failed", &e.to_string());
                        hold_write_error(&mut write_error, e)?;
                    }
                }
                unanswered = write_error.is_some();
            }
            self.check_current(generation)?;
            if !unanswered {
                self.store.mutate(|l| l.extras = extras)?;
            }
        }

        // Remote tombstones are authoritative: delete locally, block id.
        let tombs: Vec<(String, i64)> = canonical
            .values()
            .filter(|e| e.is_tombstone())
            .map(|e| (e.id.clone(), e.version_ms))
            .collect();
        for (id, at) in &tombs {
            self.check_current(generation)?;
            self.local.remove(id)?;
            let (id, at) = (id.clone(), *at);
            self.store.mutate(|l| {
                l.bury(&id, at);
                l.pending_tombstones.remove(&id);
            })?;
        }
        rep.tombstones_applied = tombs.len();
        self.check_current(generation)?;

        let mut pending: Vec<String> = Vec::new();

        // Our own queued deletions.
        if write_error.is_none() {
            match self.flush_tombstones(&canonical, generation, rep) {
                Ok(true) => {}
                Ok(false) => pending.push("tombstones pending".into()),
                Err(e) => hold_write_error(&mut write_error, e)?,
            }
        }

        // ---- Local scan ----
        // One paged pass over the local store feeds the inferred deletions, the stale-queue
        // check, the upload plan and the download comparison, so at most one page of local
        // items is resident; only items that must upload are kept, and only the headers of
        // items that also have a live remote entry or a deferred download.
        struct Upload<I> {
            header: ItemHeader,
            item: I,
            base: Option<RawRecord>,
            is_new: bool,
        }
        /// An upload with the key uploads are ordered by, so that a bounded queue keeps the
        /// same items a full sort would put first.
        struct Queued<I> {
            key: (i64, String),
            upload: Upload<I>,
        }
        impl<I> PartialEq for Queued<I> {
            fn eq(&self, other: &Self) -> bool {
                self.key == other.key
            }
        }
        impl<I> Eq for Queued<I> {}
        impl<I> PartialOrd for Queued<I> {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }
        impl<I> Ord for Queued<I> {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                self.key.cmp(&other.key)
            }
        }
        /// At most `cap` uploads (0 = no limit): a max-heap on the key, so the top is the newest
        /// kept and is the one a newcomer replaces.
        struct UploadQueue<I> {
            cap: usize,
            heap: std::collections::BinaryHeap<Queued<I>>,
            held_back: usize,
        }
        impl<I> UploadQueue<I> {
            fn offer(&mut self, key: (i64, String), upload: Upload<I>) {
                if self.cap == 0 || self.heap.len() < self.cap {
                    self.heap.push(Queued { key, upload });
                    return;
                }
                self.held_back += 1;
                let replaces = self.heap.peek().is_some_and(|top| key < top.key);
                if replaces {
                    self.heap.pop();
                    self.heap.push(Queued { key, upload });
                }
            }
        }
        let infer = self.config.infer_local_deletions;
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut queued_unseen: HashSet<String> = self
            .store
            .ledger()
            .pending_uploads
            .iter()
            .cloned()
            .collect();
        let mut matched: HashMap<String, ItemHeader> = HashMap::new();
        let mut queue: UploadQueue<M::Item> = UploadQueue {
            cap: self.max_uploads,
            heap: std::collections::BinaryHeap::new(),
            held_back: 0,
        };
        let mut failed_uploads = 0usize;
        self.scan_local(|item| {
            let header = self.mapper.header(&item);
            queued_unseen.remove(&header.id);
            let canon = canonical.get(&header.id);
            let live = matches!(
                canon,
                Some(RemoteEntry {
                    state: RemoteState::Live(_),
                    ..
                })
            );
            if live || self.store.ledger().pending_apply.contains_key(&header.id) {
                matched
                    .entry(header.id.clone())
                    .or_insert_with(|| header.clone());
            }
            if self.store.ledger().tombstones.contains_key(&header.id) {
                rep.blocked_reuploads += 1;
                return Ok(());
            }
            if infer {
                seen.insert(header.id.clone());
            }
            if self.store.ledger().withheld.contains(&header.id) {
                return Ok(());
            }
            // Never written over, and the items after this one do not wait for it.
            if self.is_unreadable(&header.id) {
                return Ok(());
            }
            let queued = self.store.ledger().pending_uploads.contains(&header.id);
            match canon {
                Some(RemoteEntry {
                    state: RemoteState::Live(rh),
                    record,
                    ..
                }) => {
                    if self.policy.accept_remote_over_local(&header, rh) {
                        // The zone holds a newer version: a queued upload of this one is over.
                        queued_unseen.insert(header.id.clone());
                    }
                    if let Ok(remote_item) = self.mapper.decode(record) {
                        if self
                            .policy
                            .upload_local_over_remote(&header, &item, rh, &remote_item)
                        {
                            let key = (header.created_at_ms, self.mapper.record_name(&header.id));
                            queue.offer(
                                key,
                                Upload {
                                    header,
                                    item,
                                    base: Some(record.clone()),
                                    is_new: false,
                                },
                            );
                        }
                    }
                }
                Some(_) => {}
                None => {
                    if let Some(known) =
                        self.store.ledger().remote_versions.get(&header.id).cloned()
                    {
                        // Cursor delta did not include it: unchanged remotely.
                        if known.updated_at_ms < header.updated_at_ms || queued {
                            match self.backend.fetch_record(&known.record_name) {
                                Ok(base) => {
                                    let key =
                                        (header.created_at_ms, self.mapper.record_name(&header.id));
                                    queue.offer(
                                        key,
                                        Upload {
                                            header,
                                            item,
                                            base,
                                            is_new: false,
                                        },
                                    );
                                }
                                Err(e) => {
                                    failed_uploads += 1;
                                    self.observer.event("record_fetch_failed", &e.to_string());
                                }
                            }
                        }
                    } else {
                        let key = (header.created_at_ms, self.mapper.record_name(&header.id));
                        queue.offer(
                            key,
                            Upload {
                                header,
                                item,
                                base: None,
                                is_new: true,
                            },
                        );
                    }
                }
            }
            Ok(())
        })?;
        let held_back_uploads = queue.held_back;
        let mut uploads: Vec<Upload<M::Item>> =
            queue.heap.into_iter().map(|queued| queued.upload).collect();

        // Inferred deletions (desktop): a published item this store listed before is gone from it.
        // What is inferred is not downloaded by this pass, also when the flush finds it made again.
        let mut inferred: BTreeSet<String> = BTreeSet::new();
        if infer {
            let l = self.store.ledger();
            let mut gone: Vec<String> = l
                .listed
                .difference(&seen)
                .filter(|id| l.remote_versions.contains_key(*id) || canonical.contains_key(*id))
                .cloned()
                .collect();
            if !gone.is_empty() && l.listed.is_disjoint(&seen) {
                self.observer
                    .event("local_deletions_held", &gone.len().to_string());
                gone.clear();
            }
            if l.listed != seen {
                let now = self.clock.now_ms();
                self.store.mutate(|l| {
                    for id in &gone {
                        l.bury(id, now);
                        l.pending_tombstones.insert(id.clone());
                    }
                    l.listed = seen;
                })?;
            }
            if !gone.is_empty() && write_error.is_none() {
                match self.flush_tombstones(&canonical, generation, rep) {
                    Ok(true) => {}
                    Ok(false) => pending.push("tombstones pending".into()),
                    Err(e) => hold_write_error(&mut write_error, e)?,
                }
            }
            inferred.extend(gone);
        }

        // ---- Uploads ----
        // Drop queued ids whose item no longer exists locally or has a newer version in the zone.
        let stale: Vec<String> = queued_unseen
            .into_iter()
            .filter(|id| self.store.ledger().pending_uploads.contains(id))
            .collect();
        if !stale.is_empty() {
            self.store.mutate(|l| {
                for id in stale {
                    l.pending_uploads.remove(&id);
                }
            })?;
        }
        // Oldest origin first, ties by record name: deterministic history.
        uploads.sort_by(|a, b| {
            (
                a.header.created_at_ms,
                self.mapper.record_name(&a.header.id),
            )
                .cmp(&(
                    b.header.created_at_ms,
                    self.mapper.record_name(&b.header.id),
                ))
        });
        let (new_ones, existing): (Vec<_>, Vec<_>) = uploads.into_iter().partition(|u| u.is_new);
        let size = self.config.batch_size.min(self.backend.max_batch()).max(1);
        let mut chunks: Vec<(bool, Vec<Upload<M::Item>>)> = Vec::new();
        if self.config.ordered_new_publication {
            chunks.extend(new_ones.into_iter().map(|u| (true, vec![u])));
            let mut it = existing.into_iter().peekable();
            while it.peek().is_some() {
                chunks.push((false, it.by_ref().take(size).collect()));
            }
        } else {
            let mut it = new_ones.into_iter().chain(existing).peekable();
            while it.peek().is_some() {
                chunks.push((false, it.by_ref().take(size).collect()));
            }
        }

        let mut blocked_new = false;
        // Changed items that were not sent. The change token moves on without them, so they are
        // queued; an item that is new to the zone is found again without that.
        let mut unsent: Vec<String> = Vec::new();
        let changed_ids = |chunk: &[Upload<M::Item>]| -> Vec<String> {
            let changed = chunk.iter().filter(|u| !u.is_new);
            changed.map(|u| u.header.id.clone()).collect()
        };
        for (ordered_new, chunk) in chunks {
            if write_error.is_some() {
                unsent.extend(changed_ids(&chunk));
                continue;
            }
            if ordered_new && blocked_new {
                continue;
            }
            self.check_current(generation)?;
            let mut records = Vec::with_capacity(chunk.len());
            let mut by_name: BTreeMap<String, (String, i64)> = BTreeMap::new();
            for u in &chunk {
                let name = self.mapper.record_name(&u.header.id);
                let mut rec = u
                    .base
                    .clone()
                    .unwrap_or_else(|| RawRecord::new(self.mapper.record_type(), &name));
                rec.set(field::ID, FieldValue::Text(u.header.id.clone()));
                rec.set(field::CREATED_AT, FieldValue::Date(u.header.created_at_ms));
                rec.set(field::UPDATED_AT, FieldValue::Date(u.header.updated_at_ms));
                rec.fields.remove(field::DELETED_AT);
                self.mapper.encode(&u.item, &mut rec);
                by_name.insert(
                    rec.record_name.clone(),
                    (u.header.id.clone(), u.header.updated_at_ms),
                );
                records.push(rec);
            }
            // Conditional: an edit based on a stale change tag (or an insert of
            // a name that now exists) is refused, never overwritten.
            let outcomes = match self
                .backend
                .save_records(&records, SavePolicy::IfServerUnchanged)
            {
                Ok(outcomes) => outcomes,
                Err(e) => {
                    hold_write_error(&mut write_error, e)?;
                    unsent.extend(changed_ids(&chunk));
                    continue;
                }
            };
            let mut saved: Vec<(String, String, i64)> = Vec::new();
            let mut chunk_failed = false;
            for o in outcomes {
                let Some((id, version)) = by_name.get(&o.record_name) else {
                    continue;
                };
                match o.result {
                    Ok(()) => saved.push((id.clone(), o.record_name.clone(), *version)),
                    Err(SyncError::Conflict) if write_error.is_some() => unsent.push(id.clone()),
                    Err(SyncError::Conflict) => {
                        let upload = chunk
                            .iter()
                            .find(|u| self.mapper.record_name(&u.header.id) == o.record_name)
                            .expect("outcome names an upload of this chunk");
                        let (header, item) = (upload.header.clone(), upload.item.clone());
                        match self.resolve_conflict(
                            &header,
                            &item,
                            &o.record_name,
                            o.server_record,
                            generation,
                            rep,
                        ) {
                            Ok(Resolved::Saved) => {
                                saved.push((id.clone(), o.record_name.clone(), *version))
                            }
                            Ok(Resolved::RemoteWon) => {}
                            Err(e) => {
                                hold_write_error(&mut write_error, e)?;
                                unsent.push(id.clone());
                            }
                            Ok(Resolved::Failed(why)) => {
                                chunk_failed = true;
                                failed_uploads += 1;
                                self.observer.event(
                                    "record_save_failed",
                                    &format!("{}: {why}", o.record_name),
                                );
                            }
                            Ok(Resolved::Undecodable(why)) => {
                                failed_uploads += 1;
                                self.observer.event(
                                    "record_save_failed",
                                    &format!("{}: {why}", o.record_name),
                                );
                            }
                        }
                    }
                    Err(e) => {
                        chunk_failed = true;
                        failed_uploads += 1;
                        self.observer
                            .event("record_save_failed", &format!("{}: {e}", o.record_name));
                    }
                }
            }
            if ordered_new && chunk_failed {
                blocked_new = true;
            }
            // Persist progress per chunk: a crash resumes from here.
            rep.uploaded += saved.len();
            self.store.mutate(|l| {
                for (id, name, version) in saved {
                    l.pending_uploads.remove(&id);
                    l.aliases
                        .entry(id.clone())
                        .or_default()
                        .insert(name.clone());
                    l.remote_versions.insert(
                        id,
                        RemoteVersion {
                            record_name: name,
                            updated_at_ms: version,
                        },
                    );
                }
            })?;
        }
        unsent.retain(|id| !self.store.ledger().pending_uploads.contains(id));
        if !unsent.is_empty() {
            self.store.mutate(|l| l.pending_uploads.extend(unsent))?;
        }
        if failed_uploads > 0 {
            pending.push(format!("{failed_uploads} upload(s) pending"));
        }
        if held_back_uploads > 0 {
            self.observer
                .event("uploads_deferred", &held_back_uploads.to_string());
        }

        // ---- Downloads ----
        // Plan first with ids and sort keys only (the global (created, id) order is kept), then
        // decode and apply a bounded chunk at a time so item bodies are never all resident.
        enum Source {
            Remote,
            Stash(RawRecord),
        }
        struct Planned {
            created: i64,
            id: String,
            source: Source,
        }
        let stash_ids: HashSet<String> =
            self.store.ledger().pending_apply.keys().cloned().collect();
        let mut taken_stash_ids: HashSet<String> = HashSet::new();
        let mut plan: Vec<Planned> = Vec::new();
        for entry in canonical.values() {
            let RemoteState::Live(rh) = &entry.state else {
                continue;
            };
            if self.store.ledger().tombstones.contains_key(&entry.id)
                || inferred.contains(&entry.id)
            {
                continue;
            }
            let take = match matched.get(&entry.id) {
                None => true,
                Some(lh) => self.policy.accept_remote_over_local(lh, rh),
            };
            if take {
                if stash_ids.contains(&entry.id) {
                    taken_stash_ids.insert(entry.id.clone());
                }
                plan.push(Planned {
                    created: rh.created_at_ms,
                    id: entry.id.clone(),
                    source: Source::Remote,
                });
            }
        }
        // Retry records whose local apply was deferred earlier, unless the local item has overtaken
        // them meanwhile: its edit may not have reached the zone.
        let mut overtaken: Vec<String> = Vec::new();
        let stashed: Vec<(String, RawRecord)> = self
            .store
            .ledger()
            .pending_apply
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (id, record) in stashed {
            if taken_stash_ids.contains(&id) || self.store.ledger().tombstones.contains_key(&id) {
                continue;
            }
            if let Ok(item) = self.mapper.decode(&record) {
                let h = self.mapper.header(&item);
                if matched
                    .get(&id)
                    .is_some_and(|lh| !self.policy.accept_remote_over_local(lh, &h))
                {
                    overtaken.push(id);
                    continue;
                }
                plan.push(Planned {
                    created: h.created_at_ms,
                    id: h.id,
                    source: Source::Stash(record),
                });
            }
        }
        drop(matched);
        if !overtaken.is_empty() {
            self.store
                .mutate(|l| l.pending_apply.retain(|id, _| !overtaken.contains(id)))?;
        }
        plan.sort_by(|a, b| (a.created, a.id.as_str()).cmp(&(b.created, b.id.as_str())));
        let mut deferred = 0usize;
        for chunk in plan.chunks(APPLY_CHUNK) {
            self.check_current(generation)?;
            let mut items: Vec<M::Item> = Vec::with_capacity(chunk.len());
            let mut decoded_at: Vec<usize> = Vec::with_capacity(chunk.len());
            for (i, p) in chunk.iter().enumerate() {
                let decoded = match &p.source {
                    Source::Remote => canonical.get(&p.id).map(|e| self.mapper.decode(&e.record)),
                    Source::Stash(rec) => Some(self.mapper.decode(rec)),
                };
                if let Some(Ok(item)) = decoded {
                    items.push(item);
                    decoded_at.push(i);
                }
            }
            if items.is_empty() {
                continue;
            }
            let ids: Vec<&str> = decoded_at.iter().map(|i| chunk[*i].id.as_str()).collect();
            self.unlist(&ids)?;
            let outcomes = self.local.apply_remote(&items)?;
            if outcomes.len() != items.len() {
                return Err(SyncError::Persistence(
                    "apply_remote returned wrong outcome count".into(),
                ));
            }
            drop(items);
            let mut applied_ids: Vec<String> = Vec::new();
            let mut stash: Vec<(String, RawRecord)> = Vec::new();
            for (i, out) in decoded_at.into_iter().zip(outcomes) {
                let p = &chunk[i];
                match out {
                    ApplyOutcome::Applied => {
                        rep.downloaded += 1;
                        applied_ids.push(p.id.clone());
                    }
                    ApplyOutcome::Deferred(why) => {
                        deferred += 1;
                        self.observer
                            .event("apply_deferred", &format!("{}: {why}", p.id));
                        let record = match &p.source {
                            Source::Remote => canonical.get(&p.id).map(|e| e.record.clone()),
                            Source::Stash(rec) => Some(rec.clone()),
                        };
                        if let Some(record) = record {
                            stash.push((p.id.clone(), record));
                        }
                    }
                }
            }
            let touches_ledger = !stash.is_empty()
                || applied_ids
                    .iter()
                    .any(|id| self.store.ledger().pending_apply.contains_key(id));
            if touches_ledger {
                self.store.mutate(|l| {
                    for id in applied_ids {
                        l.pending_apply.remove(&id);
                    }
                    for (id, rec) in stash {
                        l.pending_apply.insert(id, rec);
                    }
                })?;
            }
        }
        drop(plan);
        if deferred > 0 {
            pending.push(format!("{deferred} download(s) deferred"));
        }
        // List what has just landed, so that its deletion before the next pass is seen too. Without
        // this second listing (an error) the next pass lists it.
        let mut landed: Vec<String> = Vec::new();
        if infer && (rep.downloaded > 0 || deferred > 0) {
            let listing = self.scan_local(|item| {
                landed.push(self.mapper.header(&item).id);
                Ok(())
            });
            if let Err(error) = listing {
                landed.clear();
                self.observer.event("relist_failed", &error.to_string());
            }
        }

        // Remote versions + advance the token: only now, after everything
        // above applied (or was durably queued).
        // Final guard: a pass whose account/enable generation changed during
        // I/O must not advance the cursor or mark the ledger synced.
        self.check_current(generation)?;
        let flags = std::mem::take(&mut self.replay_flags);
        let token = fetched.token;
        self.store.mutate(|l| {
            for e in canonical.values() {
                // A local upload this pass may already hold a newer version.
                let keep = l
                    .remote_versions
                    .get(&e.id)
                    .is_some_and(|k| k.updated_at_ms > e.version_ms);
                if !keep {
                    l.remote_versions.insert(
                        e.id.clone(),
                        RemoteVersion {
                            record_name: e.record_name.clone(),
                            updated_at_ms: e.version_ms,
                        },
                    );
                }
            }
            if token.is_some() && !unanswered {
                l.change_token = token;
            }
            l.has_synced = true;
            // Only what this pass brought is there: the store was lost during it, and what it listed
            // before was not deleted.
            if !landed.is_empty() && !landed.iter().any(|id| l.listed.contains(id)) {
                l.listed.clear();
            }
            for id in landed {
                if !l.tombstones.contains_key(&id) {
                    l.listed.insert(id);
                }
            }
            for f in flags {
                l.flags.insert(f);
            }
        })?;
        if rep.blocked_reuploads > 0 {
            self.observer
                .event("blocked_reupload", &rep.blocked_reuploads.to_string());
        }
        if let Some(e) = write_error {
            return Err(e);
        }
        Ok(if pending.is_empty() {
            None
        } else {
            Some(pending.join("; "))
        })
    }

    /// Fetch every page; reset the token once on expiry and re-prepare the
    /// zone once if it vanished.
    fn fetch_all(&mut self, generation: u64) -> SyncResult<Fetched> {
        let mut reset_token = false;
        let mut recreated = false;
        'restart: loop {
            let mut token = self.store.ledger().change_token.clone();
            let mut out = Fetched {
                records: Vec::new(),
                deleted: Vec::new(),
                token: None,
                unreadable: self.store.ledger().unreadable.clone(),
            };
            loop {
                self.check_current(generation)?;
                match self.backend.fetch_readable_changes(token.as_deref()) {
                    Ok((page, unreadable)) => {
                        let seen = page.records.iter().map(|r| &r.record_name);
                        for name in seen.chain(&page.deleted_record_names) {
                            out.unreadable.remove(name);
                        }
                        out.unreadable
                            .extend(unreadable.into_iter().map(|r| (r.record_name.clone(), r)));
                        out.records.extend(page.records);
                        out.deleted.extend(page.deleted_record_names);
                        if page.new_token.is_some() {
                            token = page.new_token.clone();
                            out.token = page.new_token;
                        }
                        if !page.more_coming {
                            return Ok(out);
                        }
                    }
                    Err(SyncError::TokenExpired) if !reset_token && token.is_some() => {
                        reset_token = true;
                        self.observer
                            .event("token_reset", "change token expired; full replay");
                        self.store.mutate(|l| l.change_token = None)?;
                        continue 'restart;
                    }
                    Err(SyncError::ZoneMissing) if !recreated => {
                        recreated = true;
                        self.observer
                            .event("zone_recreated", "zone missing; re-preparing");
                        // Every remote record is gone: what the ledger believes is
                        // published no longer exists, so local items must
                        // re-publish (donor: acknowledgements are invalidated).
                        self.store.mutate(|l| {
                            l.change_token = None;
                            l.remote_versions.clear();
                            l.aliases.clear();
                            l.unreadable.clear();
                        })?;
                        self.backend.prepare()?;
                        continue 'restart;
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }

    /// Write queued tombstones to every alias record. Returns true when the
    /// queue drained.
    fn flush_tombstones(
        &mut self,
        canonical: &BTreeMap<String, RemoteEntry>,
        generation: u64,
        rep: &mut PassReport,
    ) -> SyncResult<bool> {
        let ids: Vec<String> = self
            .store
            .ledger()
            .pending_tombstones
            .iter()
            .cloned()
            .collect();
        if ids.is_empty() {
            return Ok(true);
        }
        struct Write {
            id: String,
            record: RawRecord,
        }
        let mut writes: Vec<Write> = Vec::new();
        let mut never_remote: Vec<String> = Vec::new();
        // Deletions that wait because a record of theirs cannot be read.
        let mut held: BTreeSet<String> = BTreeSet::new();
        for id in &ids {
            let mut names: BTreeSet<String> = self
                .store
                .ledger()
                .aliases
                .get(id)
                .cloned()
                .unwrap_or_default();
            let known =
                self.store.ledger().remote_versions.contains_key(id) || canonical.contains_key(id);
            if names.is_empty() && !known && !self.is_unreadable(id) {
                never_remote.push(id.clone());
                continue;
            }
            names.insert(self.mapper.record_name(id));
            let at = self
                .store
                .ledger()
                .tombstones
                .get(id)
                .copied()
                .unwrap_or_else(|| self.clock.now_ms());
            for name in names {
                if self.store.ledger().unreadable.contains_key(&name) {
                    held.insert(id.clone());
                    continue;
                }
                let mut record = match canonical.get(id).filter(|e| e.record_name == name) {
                    Some(e) => e.record.clone(),
                    None => self
                        .backend
                        .fetch_record(&name)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| RawRecord::new(self.mapper.record_type(), &name)),
                };
                write_tombstone(&mut record, id, at, self.mapper.tombstone_keep_fields());
                writes.push(Write {
                    id: id.clone(),
                    record,
                });
            }
        }
        // With deletions inferred from the store, an item it lists again was made after its deletion was
        // queued, possibly while this pass was fetching: it stands. Listed here, after the reads of the zone
        // above, so little time is left before the writes. An error listing writes nothing.
        if self.config.infer_local_deletions {
            let queued = &self.store.ledger().pending_tombstones;
            let mut back: BTreeSet<String> = BTreeSet::new();
            self.scan_local(|item| {
                let id = self.mapper.header(&item).id;
                if queued.contains(&id) {
                    back.insert(id);
                }
                Ok(())
            })?;
            if !back.is_empty() {
                writes.retain(|w| !back.contains(&w.id));
                let back: Vec<String> = back.into_iter().collect();
                self.withdraw_pending_tombstones(&back, &[])?;
            }
        }
        if !never_remote.is_empty() {
            // Created and deleted before ever reaching the zone: nothing to write.
            self.store.mutate(|l| {
                for id in never_remote {
                    l.pending_tombstones.remove(&id);
                }
            })?;
        }
        let mut failed: BTreeSet<String> = BTreeSet::new();
        let size = self
            .config
            .tombstone_batch
            .min(self.backend.max_batch())
            .max(1);
        for chunk in writes.chunks(size) {
            self.check_current(generation)?;
            let records: Vec<RawRecord> = chunk.iter().map(|w| w.record.clone()).collect();
            let outcomes = self.backend.save_records(&records, SavePolicy::Overwrite)?;
            for w in chunk {
                let ok = outcomes
                    .iter()
                    .find(|o| o.record_name == w.record.record_name)
                    .is_some_and(|o| o.result.is_ok());
                if !ok {
                    failed.insert(w.id.clone());
                    self.observer
                        .event("tombstone_save_failed", &w.record.record_name);
                }
            }
        }
        let acked: Vec<String> = writes
            .iter()
            .map(|w| w.id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|id| !failed.contains(id) && !held.contains(id))
            .collect();
        rep.tombstones_written += acked.len();
        self.store.mutate(|l| {
            for id in &acked {
                l.pending_tombstones.remove(id);
            }
        })?;
        Ok(failed.is_empty())
    }

    /// Save records whose failure must fail the pass.
    fn write_required(&self, records: &[RawRecord]) -> SyncResult<()> {
        for chunk in records.chunks(self.backend.max_batch().max(1)) {
            for o in self.backend.save_records(chunk, SavePolicy::Overwrite)? {
                o.result?;
            }
        }
        Ok(())
    }
}
