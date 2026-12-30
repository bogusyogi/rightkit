//! Pass bookkeeping, the public status and delete results, and the host struct.

use super::*;

/// How one automatic pass turn ended.
pub(crate) enum PassTurn {
    /// The turn ran (or was skipped: consent off, host busy, stale on completion): the same
    /// meaning as the `Option<PassReport>` of [`TranscriptSync::pass`].
    Done(Option<PassReport>),
    /// Admission was closed when the turn got `sync_lock` (a pass that ran while it waited
    /// installed `not_before`). Nothing ran, nothing was cleared and no engine work was done;
    /// the scheduler requeues the work and waits the remaining time.
    NotBefore(Duration),
}

/// What `prepare_pass_outbox` decided for one pass.
pub(super) struct PassOutbox {
    /// Ids the ledger queues without current-epoch hand-over evidence: already retained in the
    /// outbox's unverified partition; the pass withdraws them from the ledger before the engine
    /// runs. Of these, `lift` are the ids the hand-over record proves had no tombstone before
    /// (the withdrawal lifts their tombstone) and `keep` all the others (ambiguous legacy
    /// evidence: the withdrawal keeps their tombstone; they are marked unproven in the outbox).
    pub(super) stale: Vec<String>,
    pub(super) lift: Vec<String>,
    pub(super) keep: Vec<String>,
    /// The eligible ids marked unproven: their ledger tombstone is not confirmed.
    pub(super) unproven: BTreeSet<String>,
    /// Deletions that may be handed to the engine now (the live account's partition in the
    /// durable epoch).
    pub(super) eligible: BTreeSet<String>,
    /// The ids of that partition: pulled copies of them are held back.
    pub(super) held: BTreeSet<String>,
    /// The durable consent epoch `eligible` was read in; `None` when nothing may be handed over.
    pub(super) epoch: Option<u64>,
}

/// Reports the engine's `uploads_deferred` event to the instance (the engine had more uploads
/// than one pass keeps) and passes every event on to the transport's observer.
pub(super) struct PassObserver {
    pub(super) inner: Arc<dyn SyncObserver>,
    pub(super) deferred_uploads: Arc<AtomicUsize>,
}

impl SyncObserver for PassObserver {
    fn event(&self, name: &'static str, detail: &str) {
        if name == "uploads_deferred" {
            if let Ok(count) = detail.trim().parse::<usize>() {
                self.deferred_uploads.store(count, Ordering::Release);
            }
        }
        self.inner.event(name, detail);
    }
}

/// Clears the account the ledger guard expects when the pass ends, however it ends.
pub(super) struct ExpectedScope<'a>(pub(super) &'a LedgerGuard);

impl Drop for ExpectedScope<'_> {
    fn drop(&mut self) {
        self.0.set_expected(None);
    }
}

/// What `settle_outbox` found after it changed the outbox.
pub(super) struct Settled {
    /// Deletions waiting for the account.
    pub(super) waiting: usize,
    /// Unverified deletions moved into the account's partition by proof.
    pub(super) promoted: usize,
    /// Deletions still unverified.
    pub(super) unverified: usize,
    /// Deletions that belong to other accounts.
    pub(super) other_accounts: usize,
}

/// The deletions the outbox keeps, as counts. None of them is deleted silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeletionBacklog {
    /// Deletions whose account was never established (version 1 entries, deletions made while
    /// sync was off or while another account was live). They are never sent unless proof is found
    /// that the authorized account holds the record.
    pub unverified: usize,
    /// Deletions made under another account. They wait until that account is authorized again.
    pub other_accounts: usize,
    /// Deletions waiting for the authorized account.
    pub waiting: usize,
}

// ---------------------------------------------------------------------------
// Public result types
// ---------------------------------------------------------------------------

/// Account and sync state for the settings screen. `Ready` is the only success state, and
/// `TranscriptSync::status` reports it only when all of these hold at the time of the call:
/// consent is on and authorizes account A; the transport says the account is available; the live
/// account is A; the ledger file is bound to A; the last pass of this consent epoch ended
/// `Synced` with the ledger bound to A and had nothing left over for a following pass. Every other
/// answer names what is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusReport {
    /// The user has not opted in on this device (the default).
    Disabled,
    /// Success: every condition above holds.
    Ready,
    /// Sync is stopped (no pass runs, the transport is off), but turning it off could not be made
    /// durable: the sync fence file could not be written. Nothing on disk records the
    /// revocation until a later write of the fence succeeds. Restarting can restore the earlier
    /// setting (sync on), and the host must say so. The user retries saving OFF by calling
    /// `set_enabled(false)` again when storage recovers. Not a success state.
    RevocationIncomplete,
    /// A pass is running (the engine lock is held). Not a success state: it says nothing about the
    /// account, because asking the helper would queue behind the pass.
    Syncing,
    /// The account and the ledger are confirmed and the last pass ended `Synced`, but it did not
    /// reach the end of the work: the remote change feed was cut at the size one pass holds, more
    /// local rows were left to upload than one pass holds, or both. Another pass follows at once;
    /// the history is not dropped, it is being processed across passes. Not a success state. The
    /// counts are of this run of passes since it began (it begins at the first pass that leaves
    /// work over and ends at the first pass that does not, or when consent or the account
    /// changes): `passes` ran, they downloaded `downloaded` and uploaded `uploaded` records.
    Partial {
        passes: u32,
        downloaded: u64,
        uploaded: u64,
    },
    /// Like `Partial`, but the immediate reschedule hit its own bound
    /// (`FEED_MAX_IMMEDIATE_PARTIAL_PASSES` immediate passes in a row, whatever the cursors and
    /// counts) and the host is waiting out one backoff (`FEED_BACKOFF_BASE_SECS`) before the next
    /// pass. `reason` is `pass_budget`. Work continues later: this is not a feed failure, the
    /// recovery stays unfinished, and it is never `Ready`. The counts are of the run so far, as
    /// for `Partial`. It clears when a later pass leaves nothing over (`Ready`), or by the next
    /// `Partial`/`Paused`/`FeedStalled` answer a later pass gives.
    Paused {
        reason: &'static str,
        passes: u32,
        downloaded: u64,
        uploaded: u64,
    },
    /// The account and the ledger are confirmed, but the remote change feed cannot be read to its
    /// end: the last pass met a page that says more is coming without a new cursor (`stalled`), the
    /// feed's cursors went round across passes (`cycle`), or `FEED_MAX_CUT_PASSES_WITHOUT_PROGRESS`
    /// cut passes in a row applied nothing new (`no_progress`). Failure state, never success:
    /// the unfinished state is kept (a recovery replay stays pending, the cursor is not moved past
    /// unapplied pages, `delete_everywhere` reports `Incomplete("feed_stalled")`), automatic retries
    /// run only with backoff (60 s doubling to 3,600 s). The counts are of the run of passes so
    /// far, as for `Partial`. It clears at the first pass that makes real progress or reaches the
    /// end of the feed, or when consent changes.
    FeedStalled {
        reason: &'static str,
        passes: u32,
        downloaded: u64,
        uploaded: u64,
    },
    /// The live account is not the one consent was given for. The text is
    /// `TranscriptSyncConfig::account_changed_message`. Sync stays stopped until the user turns it
    /// on again.
    AccountChanged(String),
    /// Sync is on, but the evidence for `Ready` is incomplete or could not be checked. The tag is
    /// one of:
    /// * `consent_unreadable`: the consent file cannot be read (over its cap, a link, an I/O
    ///   error).
    /// * `not_authorized`: consent is on but holds no authorized account.
    /// * `engine_unavailable`: an internal lock is poisoned.
    /// * `account_unknown`: the transport gave no account scope.
    /// * `ledger_unreadable`: the ledger file cannot be read, is over its cap or does not decode.
    /// * `ledger_unbound`: no ledger file yet, or it is bound to another account.
    /// * `no_pass_yet`: no pass has ended in this consent epoch.
    /// * `last_pass_not_synced`: the last pass failed, was incomplete, or ended with the ledger
    ///   bound to another account.
    /// * `check_timed_out`: the account check did not answer in time.
    NotConfirmed(&'static str),
    /// The transport's own detail (see [`SyncTransport`]), path-like tokens removed: the account
    /// is signed out, restricted or the helper is missing. No user content.
    Unavailable(String),
}

/// What [`TranscriptSync::delete_everywhere`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteOutcome {
    /// There was nothing to delete: no local row, and the ledger bound to the authorized account
    /// lists no remote record.
    Nothing,
    /// Every one of this many ids (local rows and the remote records the ledger of the authorized
    /// account lists) was tombstoned, the pass ended `Synced`, had nothing left over and the
    /// outbox holds none of them.
    Synced(u32),
    /// The pass ended in the state named by the tag (`pending`, `failed`, ...), or the tag is
    /// `queued`: the pass was the one that bound this account, or it handed over only as many
    /// deletions as one pass takes, so the deletions wait in the outbox for the next pass, which
    /// the scheduler runs; they stay in the outbox until the remote has acknowledged them. Or the
    /// tag is `partial`: the pass left work over and another follows. Or the tag is
    /// `zone_not_listed`: the ledger was not bound to the authorized account when the ids were
    /// listed, so records only the remote holds were not among them; run it again. Or the tag is
    /// `feed_stalled`: the remote change feed could not be read to its end (see
    /// `StatusReport::FeedStalled`), so nothing is claimed done. Or the tag is `paused`: the pass
    /// hit the immediate-reschedule bound (`StatusReport::Paused`); work continues after one
    /// backoff. Or the operation is bound to one captured account and consent epoch and aborted:
    /// `account_changed` (the live account at entry is not the consented one), `account_unconfirmed`
    /// (no positive observation of the live account), `scope_changed` (the account or the consent
    /// epoch changed after the capture, or the live account no longer matched at a re-check).
    /// None of these three performs a scoped write after the mismatch was seen.
    Incomplete(&'static str),
    /// A recording owns the history boundary, or consent changed during the pass. Queued.
    Deferred,
}

/// The ids `delete_everywhere` acts on.
pub(super) struct KnownIds {
    pub(super) ids: Vec<String>,
    /// The ledger was bound to the authorized account, so its remote ids are in `ids`.
    pub(super) zone_listed: bool,
}

pub(super) fn outcome_tag(outcome: &PassOutcome) -> &'static str {
    match outcome {
        PassOutcome::Synced => "synced",
        PassOutcome::Disabled => "disabled",
        PassOutcome::Pending(_) => "pending",
        PassOutcome::Deferred { .. } => "deferred",
        PassOutcome::Cancelled => "cancelled",
        PassOutcome::ConsentRequired(_) => "consent_required",
        PassOutcome::Unavailable(_) => "unavailable",
        PassOutcome::Failed(_) => "failed",
    }
}

pub(super) fn pass_summary(report: &PassReport) -> String {
    let retry = match report.retry_after_secs {
        Some(secs) if secs.is_finite() => format!("{secs:.0}"),
        _ => "none".to_string(),
    };
    format!(
        "outcome={} uploaded={} downloaded={} tombstones_applied={} tombstones_written={} quarantined={} blocked_reuploads={} retry_after_secs={retry}",
        outcome_tag(&report.outcome),
        report.uploaded,
        report.downloaded,
        report.tombstones_applied,
        report.tombstones_written,
        report.quarantined,
        report.blocked_reuploads,
    )
}

// ---------------------------------------------------------------------------
// The host
// ---------------------------------------------------------------------------

/// One transcript sync instance. Build it once per process with [`TranscriptSync::new`]; every
/// piece of state (engine, locks, scheduler, consent epoch) belongs to the instance, so a late
/// callback holding an old instance can never act on a newer one.
pub struct TranscriptSync {
    pub(super) profile: TranscriptSyncProfile,
    pub(super) local_source: String,
    pub(super) max_history_rows: usize,
    pub(super) event_sink: fn(&str, &str),
    pub(super) scope_unavailable_message: String,
    pub(super) host: Arc<dyn TranscriptHost>,
    pub(super) transport: Arc<dyn SyncTransport>,
    pub(super) paths: Arc<StatePaths>,
    pub(super) consent: Arc<ConsentStore>,
    pub(crate) scheduler: Arc<Scheduler>,
    pub(super) engine: Mutex<Option<Hosted>>,
    /// The ledger guard: the one place the ledger file is compared with this process's view and
    /// written through (see `ledger_guard.rs`).
    pub(super) guard: Arc<LedgerGuard>,
    /// How much of the remote change feed the pass in flight has taken (`remote_window.rs`).
    pub(super) window: Arc<RemoteWindow>,
    /// Uploads the engine left for a later pass, from its `uploads_deferred` event.
    pub(super) deferred_uploads: Arc<AtomicUsize>,
    pub(super) sync_lock: tokio::sync::Mutex<()>,
    pub(super) outbox_lock: Arc<Mutex<()>>,
    /// Cursors and streaks across passes (`FeedWatch`); in memory only.
    pub(super) feed_watch: Mutex<FeedWatch>,
    /// The monotonic instant before which no AUTOMATIC pass is admitted (`admission_wait`). Set
    /// (never shortened) by any pass, foreground or scheduled, that ends with a feed halt or the
    /// pass-budget pause. A pass starting does not clear it. Cleared only when it has expired at
    /// an admission, or by an explicit user action (`reset_feed_watch`). In memory only.
    pub(super) not_before: Mutex<Option<Instant>>,
    /// Shared with the history adapter; see `HistoryLocalStore::suppressed`.
    pub(super) suppressed: Arc<Mutex<BTreeSet<String>>>,
    /// How the last pass ended; the evidence `status` needs for `Ready`. Cleared on every consent
    /// change.
    pub(super) last_pass: Mutex<Option<PassRecord>>,
    /// The run of passes that each left work over; reset by the first pass that does not.
    pub(super) run_progress: Mutex<RunProgress>,
    /// The name of the full replay a history recovery asked for, kept until that recovery has
    /// completed, so a replay that takes several passes continues instead of restarting.
    pub(super) recovery_flag: Mutex<Option<String>>,
}

/// The engine and the history adapter it reads, kept together so the host can start and end the
/// adapter's per-pass state.
pub(super) struct Hosted {
    pub(super) engine: SyncEngine<TranscriptMapper>,
    pub(super) local: Arc<HistoryLocalStore>,
}

/// Counts of a run of passes that each left work over (`StatusReport::Partial`).
#[derive(Debug, Clone, Default)]
pub(super) struct RunProgress {
    pub(super) passes: u32,
    pub(super) downloaded: u64,
    pub(super) uploaded: u64,
}

/// What the account read before a pass established.
pub(super) enum LiveAccount {
    /// The live account is the one consent authorizes and the gate accepted it.
    Authorized(String),
    /// The live account is a different one than consent authorizes.
    Changed,
    /// The account could not be established: transport error, no scope, no consent, or an
    /// unreadable anchor.
    Unconfirmed,
}

impl LiveAccount {
    pub(super) fn tag(&self) -> &'static str {
        match self {
            Self::Authorized(_) => "authorized",
            Self::Changed => "changed",
            Self::Unconfirmed => "unconfirmed",
        }
    }
}

/// How one engine pass ended.
#[derive(Debug, Clone)]
pub(super) struct PassRecord {
    /// The account the ledger was bound to when the pass ended; `None` when the pass failed before
    /// the engine ran or the ledger was unbound.
    pub(super) ledger_scope: Option<String>,
    /// The pass outcome was `Synced`.
    pub(super) synced: bool,
    /// The pass ended `Synced` but left work over for the next one (the run so far).
    pub(super) partial: Option<RunProgress>,
    /// The consent epoch the pass started in.
    pub(super) consent_generation: u64,
    /// The pass ended `Synced` but the feed could not be read to its end (reason tag).
    pub(super) halt: Option<&'static str>,
    /// The pass ended `Synced` and left work over, but the immediate-reschedule limit
    /// (`FEED_MAX_IMMEDIATE_PARTIAL_PASSES`) stopped the immediate next pass: work continues after
    /// the backoff wait (reason tag `pass_budget`).
    pub(super) paused: Option<&'static str>,
}

/// What one engine pass returns to `run_engine_pass`.
pub(super) struct PassResult {
    /// `Some("pass_budget")` when the immediate-reschedule limit was taken after this pass.
    pub(super) paused: Option<&'static str>,
    /// The feed-halt reason (`stalled`, `cycle`, `no_progress`) of a Synced pass, else `None`.
    pub(super) halt: Option<&'static str>,
    pub(super) report: PassReport,
    /// The account the ledger was bound to when the pass ended.
    pub(super) ledger_scope: Option<String>,
    /// The pass left work over: the remote feed was cut, or uploads were left, or deletions
    /// remain that a following pass hands over.
    pub(super) partial: bool,
}
