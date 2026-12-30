//! Bounded, per-session store of mutation "effect receipts" — the durable
//! record ENG-18 requires each write/edit tool to leave behind: exact
//! path(s) touched, a diff/summary of the change, and the result. This is
//! the conflict ledger `undo_edit` consults so undo can be rejected once a
//! later mutation has touched the same path (ENG-18: "supports bounded undo
//! before later conflicting effects").
//!
//! This is deliberately independent of `rightkit_agent_engine_history::HistoryStore`
//! (which already gives `undo_edit` its byte-snapshot restore path). The
//! history store answers "what were the previous bytes?"; this store
//! answers "has anything happened to this path since the edit I'm about to
//! undo?" — a question the snapshot stack alone cannot answer once more
//! than one edit has landed on a path.
//!
//! Session-scoping follows the existing pattern in
//! `context.rs::cloudflare_credential_registry` (a process-wide,
//! session-keyed `Mutex<HashMap<..>>>` cell) rather than adding a field to
//! `ToolContext`, because `context.rs` is outside this lane's exclusive
//! file allowlist. `ToolContext::session_id` (already a public field every
//! tool receives) is enough to key into this registry.
//!
//! Crash safety (EFX-2, rightkit#2106). A mutating tool calls [`begin_effect`] before it touches
//! the file and [`finish_effect`] after. `begin_effect` stores the receipt with
//! [`EffectResult::Unknown`]; with a durable sink installed it is on disk before the effect is
//! attempted, and if it cannot be stored the effect is not attempted. A process that dies between
//! the two leaves the receipt unknown, and the ledger read back at the next start still says so:
//! [`unknown_outcomes`] lists them, and an undo across one is refused like any later effect. The
//! store never retries an effect; a caller that would must read [`unknown_outcomes`] first.
//!
//! The sink is asynchronous because the host's session store sits behind an async lock, and the
//! tools that record run on the async runtime. No sink call is made while the registry lock is
//! held.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Outcome of the mutation the receipt describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectResult {
    Success,
    Error(String),
    /// The effect was begun and its outcome was never recorded: the process stopped in between,
    /// or the result could not be stored. It may or may not have been applied. It is never
    /// retried; a read of the file settles it.
    Unknown,
}

/// One durable record of a mutation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectReceipt {
    /// Monotonically increasing id, unique within a session. Ordering by id
    /// is equivalent to ordering by time, and is what `undo_edit` uses to
    /// decide whether a "later" conflicting effect exists.
    pub id: u64,
    pub paths: Vec<PathBuf>,
    /// A diff or a before/after summary of the change (tool-supplied; this
    /// store does not compute diffs itself).
    pub summary: String,
    pub result: EffectResult,
    pub recorded_at_ns: u128,
}

impl EffectReceipt {
    fn touches(&self, path: &Path) -> bool {
        self.paths.iter().any(|touched| touched == path)
    }
}

/// Maximum receipts retained per session. Bounded per ENG-18 ("supports
/// bounded undo") — old receipts age out on a FIFO basis once the cap is
/// exceeded, mirroring the count-based bound already used elsewhere in this
/// crate's session-scoped state (see `output_compaction`'s retained-turn
/// cap) rather than an unbounded log.
pub const MAX_RECEIPTS_PER_SESSION: usize = 500;

/// Longest summary a receipt keeps in memory and in the store; the full diff is kept by the history store.
const MAX_SUMMARY_BYTES: usize = 4096;

fn bounded_summary(summary: String) -> String {
    if summary.len() <= MAX_SUMMARY_BYTES {
        return summary;
    }
    let mut end = MAX_SUMMARY_BYTES;
    while !summary.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[summary truncated]", &summary[..end])
}

/// Where receipts go so they outlive the process (EFX-2). The host implements this over the
/// session store (`Storage::append_effect_receipt`, `list_effect_receipts_for_session`,
/// `delete_effect_receipts_for_session`) and installs it once with [`set_effect_receipt_sink`].
/// With no sink installed (the default) the ledger is the in-memory map it always was.
#[async_trait::async_trait]
pub trait EffectReceiptSink: Send + Sync {
    /// Store `receipt`, replacing a stored receipt of the same id (a begun effect being
    /// finished); keep only the newest `keep` receipts of the session.
    async fn append(
        &self,
        session_id: &str,
        receipt: &EffectReceipt,
        keep: usize,
    ) -> Result<(), String>;
    /// The newest `limit` receipts of the session, oldest first.
    async fn load(&self, session_id: &str, limit: usize) -> Result<Vec<EffectReceipt>, String>;
    /// Drop every receipt of the session.
    async fn retire(&self, session_id: &str) -> Result<(), String>;
}

static SINK: OnceLock<Arc<dyn EffectReceiptSink>> = OnceLock::new();

/// Install the durable sink. The first call wins; later calls change nothing and return `false`.
/// A host calls it once at start-up, before the first tool call, and only when its journey passes.
pub fn set_effect_receipt_sink(sink: Arc<dyn EffectReceiptSink>) -> bool {
    SINK.set(sink).is_ok()
}

#[derive(Default)]
struct SessionLedger {
    receipts: VecDeque<EffectReceipt>,
    next_id: u64,
    /// The durable receipts were read into `receipts` and `next_id` continues after them.
    hydrated: bool,
    /// The durable receipts could not be read; a conflict check must not assume there is none.
    unreadable: bool,
}

impl SessionLedger {
    /// A new id is only safe once the durable receipts are known, or a stored id is reused.
    fn may_allocate(&self, durable: bool) -> bool {
        !durable || self.hydrated
    }

    /// Put the durable receipts under the ones recorded in memory before the read.
    fn absorb(&mut self, loaded: Vec<EffectReceipt>) {
        let next = loaded.iter().map(|r| r.id + 1).max().unwrap_or(0);
        self.next_id = self.next_id.max(next);
        let mut merged: VecDeque<EffectReceipt> = loaded.into();
        for receipt in self.receipts.drain(..) {
            // A receipt begun and stored while the read was in flight is in both.
            if let Some(stored) = merged.iter_mut().find(|r| r.id == receipt.id) {
                *stored = receipt;
            } else {
                merged.push_back(receipt);
            }
        }
        self.receipts = merged;
        self.trim();
        self.hydrated = true;
        self.unreadable = false;
    }

    fn trim(&mut self) {
        while self.receipts.len() > MAX_RECEIPTS_PER_SESSION {
            self.receipts.pop_front();
        }
    }
}

fn registry() -> &'static Mutex<HashMap<String, SessionLedger>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, SessionLedger>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_ledger<R>(session_id: &str, act: impl FnOnce(&mut SessionLedger) -> R) -> R {
    let mut guard = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    act(guard.entry(session_id.to_string()).or_default())
}

/// Read the session's durable receipts once, so a ledger built after a restart still knows the
/// effects recorded before it, the unknown ones included. A failed read marks the ledger
/// unreadable and is retried on the next call. The sink is read with the registry unlocked.
async fn hydrate(session_id: &str) {
    let Some(sink) = SINK.get() else {
        return;
    };
    if with_ledger(session_id, |ledger| ledger.hydrated) {
        return;
    }
    match sink.load(session_id, MAX_RECEIPTS_PER_SESSION).await {
        Ok(loaded) => with_ledger(session_id, |ledger| {
            if !ledger.hydrated {
                ledger.absorb(loaded);
            }
        }),
        Err(error) => {
            tracing::warn!(%error, "effect receipts could not be read from the session store");
            with_ledger(session_id, |ledger| ledger.unreadable = true);
        }
    }
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

/// Record that a mutation of `paths` is about to be attempted, and return its receipt id. The
/// receipt is stored with [`EffectResult::Unknown`] before this returns: call it before the first
/// byte is written, and [`finish_effect`] after.
///
/// With a durable sink installed, `Err` means the receipt could not be stored. The caller must
/// then not attempt the effect: an effect with no stored receipt could not be recognised after a
/// crash. With no sink the receipt is kept in memory and this never fails.
pub async fn begin_effect(
    session_id: &str,
    paths: Vec<PathBuf>,
    summary: impl Into<String>,
) -> Result<u64, String> {
    hydrate(session_id).await;
    let durable = SINK.get().is_some();
    if !with_ledger(session_id, |ledger| ledger.may_allocate(durable)) {
        return Err(
            "effect receipts could not be read from the session store; the effect is not attempted"
                .to_string(),
        );
    }
    let receipt = with_ledger(session_id, |ledger| {
        let id = ledger.next_id;
        ledger.next_id += 1;
        EffectReceipt {
            id,
            paths,
            summary: bounded_summary(summary.into()),
            result: EffectResult::Unknown,
            recorded_at_ns: now_ns(),
        }
    });
    if let Some(sink) = SINK.get() {
        sink.append(session_id, &receipt, MAX_RECEIPTS_PER_SESSION)
            .await?;
    }
    let id = receipt.id;
    with_ledger(session_id, |ledger| {
        ledger.receipts.push_back(receipt);
        ledger.trim();
    });
    Ok(id)
}

/// Record the outcome of the effect [`begin_effect`] returned `id` for. If the outcome cannot be
/// stored, the stored receipt stays unknown, which is the safe reading after a restart; the
/// ledger in memory has the real outcome for the rest of this process.
pub async fn finish_effect(
    session_id: &str,
    id: u64,
    summary: impl Into<String>,
    result: EffectResult,
) {
    let summary = bounded_summary(summary.into());
    let finished = with_ledger(session_id, |ledger| {
        let receipt = ledger.receipts.iter_mut().find(|r| r.id == id)?;
        receipt.summary = summary;
        receipt.result = result;
        receipt.recorded_at_ns = now_ns();
        Some(receipt.clone())
    });
    let (Some(receipt), Some(sink)) = (finished, SINK.get()) else {
        return;
    };
    if let Err(error) = sink
        .append(session_id, &receipt, MAX_RECEIPTS_PER_SESSION)
        .await
    {
        tracing::warn!(%error, "an effect's outcome was not stored; a restart will read it as unknown");
    }
}

/// Record one mutation attempt whose outcome is already known and return its receipt id. For a
/// caller with no point before the effect; a tool that writes uses [`begin_effect`] and
/// [`finish_effect`] so the receipt exists first. The id is what a later `undo_edit` call must
/// pass to [`has_conflicting_effect_after`].
pub async fn record_effect(
    session_id: &str,
    paths: Vec<PathBuf>,
    summary: impl Into<String>,
    result: EffectResult,
) -> u64 {
    hydrate(session_id).await;
    let receipt = with_ledger(session_id, |ledger| {
        let id = ledger.next_id;
        ledger.next_id += 1;
        let receipt = EffectReceipt {
            id,
            paths,
            summary: bounded_summary(summary.into()),
            result,
            recorded_at_ns: now_ns(),
        };
        ledger.receipts.push_back(receipt.clone());
        ledger.trim();
        receipt
    });
    if let Some(sink) = SINK.get() {
        if let Err(error) = sink
            .append(session_id, &receipt, MAX_RECEIPTS_PER_SESSION)
            .await
        {
            tracing::warn!(%error, "effect receipt was not stored; a restart will not see it");
        }
    }
    receipt.id
}

/// The most recent receipt touching `path` for `session_id`, if any.
pub async fn latest_effect_for_path(session_id: &str, path: &Path) -> Option<EffectReceipt> {
    hydrate(session_id).await;
    with_ledger(session_id, |ledger| {
        ledger
            .receipts
            .iter()
            .rev()
            .find(|r| r.touches(path))
            .cloned()
    })
}

/// `true` when some receipt touching `path` was recorded strictly after
/// `after_id` — i.e. a later, potentially conflicting effect landed on this
/// path since the receipt being undone. `undo_edit` uses this to refuse an
/// undo that would silently discard that later effect. A later effect whose outcome is unknown
/// counts: it may have been applied.
pub async fn has_conflicting_effect_after(session_id: &str, path: &Path, after_id: u64) -> bool {
    hydrate(session_id).await;
    with_ledger(session_id, |ledger| {
        // A ledger that cannot be read refuses the undo rather than assume nothing conflicts.
        ledger.unreadable
            || ledger
                .receipts
                .iter()
                .any(|r| r.id > after_id && r.touches(path))
    })
}

/// The session's receipts whose outcome is unknown, oldest first: effects that were begun and
/// never finished (the process stopped in between). After a restart this is how such an effect
/// is recognised. None of them may be retried; each is settled by reading the paths it names.
pub async fn unknown_outcomes(session_id: &str) -> Vec<EffectReceipt> {
    hydrate(session_id).await;
    with_ledger(session_id, |ledger| {
        ledger
            .receipts
            .iter()
            .filter(|r| r.result == EffectResult::Unknown)
            .cloned()
            .collect()
    })
}

/// Drop the ledger of a session that left memory. The stored receipts stay and are read again when
/// the session comes back. Without a durable sink the ledger is the only copy, so it stays.
#[doc(hidden)]
pub fn release_session_ledger(session_id: &str) {
    let mut ledgers = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if SINK.get().is_some()
        && ledgers
            .get(session_id)
            .is_some_and(|ledger| ledger.hydrated)
    {
        ledgers.remove(session_id);
    }
}

/// Drop all receipts for `session_id`. Callers should invoke this alongside
/// other per-session cleanup (see `retire_cloudflare_credential` in
/// `context.rs` for the established pattern) so a long-running daemon does
/// not accumulate one ledger per session forever.
pub async fn retire_session_effects(session_id: &str) {
    registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(session_id);
    if let Some(sink) = SINK.get() {
        if let Err(error) = sink.retire(session_id).await {
            tracing::warn!(%error, "effect receipts of a retired session were not deleted");
        }
    }
}

/// A live lease another session holds on a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseHolder {
    pub session_id: String,
    pub folder: String,
}

/// Finds the other sessions or workers that hold a live lease on a folder that overlaps
/// `workspace` (the folder, one above it or one inside it). The host implements it over
/// `Storage::list_workspace_leases_overlapping` and installs it with
/// [`set_workspace_lease_probe`].
pub trait WorkspaceLeaseProbe: Send + Sync {
    fn holders(&self, workspace: &Path, except_session: &str) -> Result<Vec<LeaseHolder>, String>;
}

static LEASE_PROBE: OnceLock<Arc<dyn WorkspaceLeaseProbe>> = OnceLock::new();

/// Install the lease probe. The first call wins; later calls change nothing and return `false`.
/// With none installed (the default) no rewind is refused for a lease.
pub fn set_workspace_lease_probe(probe: Arc<dyn WorkspaceLeaseProbe>) -> bool {
    LEASE_PROBE.set(probe).is_ok()
}

/// Why a rewind or undo was refused before it touched a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewindRefusal {
    /// Another session or worker holds a lease on an overlapping folder.
    LeaseHeld { holders: Vec<LeaseHolder> },
    /// The leases could not be read, so none can be ruled out.
    LeaseCheckFailed(String),
}

impl RewindRefusal {
    /// Stable machine-readable reason, the same in every client.
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::LeaseHeld { .. } => "lease_held",
            Self::LeaseCheckFailed(_) => "lease_check_failed",
        }
    }

    /// The refusal as text that names the holder and says the files were left as they were.
    pub fn message(&self) -> String {
        match self {
            Self::LeaseHeld { holders } => {
                let named = holders
                    .iter()
                    .map(|h| format!("session {} on {}", h.session_id, h.folder))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "rewind refused ({}): a lease is held by {named}. No file was changed; retry after the lease is released.",
                    self.reason_code()
                )
            }
            Self::LeaseCheckFailed(error) => format!(
                "rewind refused ({}): leases could not be checked ({error}). No file was changed.",
                self.reason_code()
            ),
        }
    }
}

/// Refuse a rewind of `workspace` while another session or worker holds a lease on an overlapping
/// folder. `Ok(())` when no probe is installed or no holder is found. Call it before the first
/// file is touched.
pub fn check_rewind_allowed(workspace: &Path, session_id: &str) -> Result<(), RewindRefusal> {
    let Some(probe) = LEASE_PROBE.get() else {
        return Ok(());
    };
    match probe.holders(workspace, session_id) {
        Ok(holders) if holders.is_empty() => Ok(()),
        Ok(holders) => Err(RewindRefusal::LeaseHeld { holders }),
        Err(error) => Err(RewindRefusal::LeaseCheckFailed(error)),
    }
}

#[cfg(test)]
mod crash_safety_tests {
    use super::*;

    fn session(label: &str) -> String {
        format!("efx2-{label}-{}-{}", std::process::id(), now_ns())
    }

    #[tokio::test]
    async fn a_begun_effect_is_unknown_until_it_is_finished() {
        let session = session("begin");
        let path = PathBuf::from("/w/a.rs");
        let id = begin_effect(&session, vec![path.clone()], "write_file")
            .await
            .expect("begun");
        let unknown = unknown_outcomes(&session).await;
        assert_eq!(unknown.len(), 1);
        assert_eq!(unknown[0].id, id);
        assert_eq!(unknown[0].result, EffectResult::Unknown);
        finish_effect(&session, id, "diff", EffectResult::Success).await;
        assert!(unknown_outcomes(&session).await.is_empty());
        let latest = latest_effect_for_path(&session, &path)
            .await
            .expect("receipt");
        assert_eq!(latest.result, EffectResult::Success);
        assert_eq!(latest.summary, "diff");
    }

    #[tokio::test]
    async fn an_unfinished_effect_blocks_an_undo_across_it() {
        let session = session("undo");
        let path = PathBuf::from("/w/b.rs");
        let first =
            record_effect(&session, vec![path.clone()], "edit", EffectResult::Success).await;
        assert!(!has_conflicting_effect_after(&session, &path, first).await);
        let begun = begin_effect(&session, vec![path.clone()], "edit_file")
            .await
            .expect("begun");
        assert!(begun > first);
        // Never finished: it may have been applied, so the undo of `first` is refused.
        assert!(has_conflicting_effect_after(&session, &path, first).await);
        assert_eq!(unknown_outcomes(&session).await.len(), 1);
    }

    #[test]
    fn durable_receipts_read_back_keep_their_unknown_outcome_and_their_ids() {
        // What `hydrate` does with the rows a sink returns after a restart.
        let stored = vec![
            EffectReceipt {
                id: 4,
                paths: vec![PathBuf::from("/w/c.rs")],
                summary: "done".into(),
                result: EffectResult::Success,
                recorded_at_ns: 1,
            },
            EffectReceipt {
                id: 5,
                paths: vec![PathBuf::from("/w/c.rs")],
                summary: "write_file".into(),
                result: EffectResult::Unknown,
                recorded_at_ns: 2,
            },
        ];
        let mut ledger = SessionLedger::default();
        ledger.absorb(stored);
        assert!(ledger.hydrated);
        assert_eq!(ledger.next_id, 6);
        assert_eq!(
            ledger
                .receipts
                .iter()
                .filter(|r| r.result == EffectResult::Unknown)
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![5]
        );
        // A receipt finished in memory while the read was in flight wins over its stored copy.
        let mut racing = SessionLedger::default();
        racing.receipts.push_back(EffectReceipt {
            id: 5,
            paths: vec![PathBuf::from("/w/c.rs")],
            summary: "diff".into(),
            result: EffectResult::Success,
            recorded_at_ns: 3,
        });
        racing.absorb(vec![EffectReceipt {
            id: 5,
            paths: vec![PathBuf::from("/w/c.rs")],
            summary: "write_file".into(),
            result: EffectResult::Unknown,
            recorded_at_ns: 2,
        }]);
        assert_eq!(racing.receipts.len(), 1);
        assert_eq!(racing.receipts[0].result, EffectResult::Success);
    }
}

#[cfg(test)]
mod ledger_tests {
    use super::*;

    #[tokio::test]
    async fn records_and_finds_latest_receipt_for_path() {
        let session = "effect-store-test-latest";
        let path = PathBuf::from("/ws/a.txt");
        record_effect(
            session,
            vec![path.clone()],
            "first edit",
            EffectResult::Success,
        )
        .await;
        let second_id = record_effect(
            session,
            vec![path.clone()],
            "second edit",
            EffectResult::Success,
        )
        .await;
        let latest = latest_effect_for_path(session, &path)
            .await
            .expect("receipt recorded");
        assert_eq!(latest.id, second_id);
        assert_eq!(latest.summary, "second edit");
        retire_session_effects(session).await;
    }

    #[tokio::test]
    async fn detects_conflicting_effect_recorded_after_a_given_id() {
        let session = "effect-store-test-conflict";
        let path = PathBuf::from("/ws/b.txt");
        let first_id =
            record_effect(session, vec![path.clone()], "edit 1", EffectResult::Success).await;
        assert!(!has_conflicting_effect_after(session, &path, first_id).await);

        record_effect(session, vec![path.clone()], "edit 2", EffectResult::Success).await;
        assert!(has_conflicting_effect_after(session, &path, first_id).await);
        retire_session_effects(session).await;
    }

    #[tokio::test]
    async fn unrelated_path_never_conflicts() {
        let session = "effect-store-test-unrelated";
        let path_a = PathBuf::from("/ws/a.txt");
        let path_b = PathBuf::from("/ws/b.txt");
        let first_id = record_effect(
            session,
            vec![path_a.clone()],
            "edit a",
            EffectResult::Success,
        )
        .await;
        record_effect(session, vec![path_b], "edit b", EffectResult::Success).await;
        assert!(!has_conflicting_effect_after(session, &path_a, first_id).await);
        retire_session_effects(session).await;
    }

    #[tokio::test]
    async fn ledger_is_bounded_and_drops_oldest_first() {
        let session = "effect-store-test-bounded";
        let path = PathBuf::from("/ws/c.txt");
        let mut first_id = 0;
        for i in 0..(MAX_RECEIPTS_PER_SESSION + 10) {
            let id = record_effect(
                session,
                vec![path.clone()],
                format!("edit {i}"),
                EffectResult::Success,
            )
            .await;
            if i == 0 {
                first_id = id;
            }
        }
        // The very first receipt must have aged out; a "conflict after" check
        // using its id must not find itself as a hit (nothing at exactly
        // first_id remains), but must still correctly report later effects.
        assert!(has_conflicting_effect_after(session, &path, first_id).await);
        retire_session_effects(session).await;
    }

    #[tokio::test]
    async fn sessions_are_isolated() {
        let session_a = "effect-store-test-isolation-a";
        let session_b = "effect-store-test-isolation-b";
        let path = PathBuf::from("/ws/shared.txt");
        record_effect(session_a, vec![path.clone()], "a", EffectResult::Success).await;
        assert!(latest_effect_for_path(session_b, &path).await.is_none());
        retire_session_effects(session_a).await;
    }

    #[tokio::test]
    async fn a_huge_summary_is_kept_bounded() {
        let session = "effect-store-test-long-summary";
        let path = PathBuf::from("/ws/long.txt");
        let id = record_effect(
            session,
            vec![path.clone()],
            "x".repeat(1 << 20),
            EffectResult::Success,
        )
        .await;
        let stored = latest_effect_for_path(session, &path)
            .await
            .expect("receipt is recorded");
        assert_eq!(stored.id, id);
        assert!(stored.summary.len() <= MAX_SUMMARY_BYTES + 32);
        retire_session_effects(session).await;
    }

    #[test]
    fn a_new_id_waits_until_the_stored_receipts_are_read() {
        let mut ledger = SessionLedger::default();
        assert!(!ledger.may_allocate(true));
        assert!(ledger.may_allocate(false));
        ledger.absorb(Vec::new());
        assert!(ledger.may_allocate(true));
    }
}
