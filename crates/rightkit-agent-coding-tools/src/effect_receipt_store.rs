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
//! NOTE (integration): this module must be declared with `pub mod
//! effect_receipt_store;` in `engine/crates/tools/src/lib.rs` before
//! `write_file.rs`, `edit_file.rs`, `multi_edit.rs`, and `undo_edit.rs` can
//! reference `crate::effect_receipt_store::*`. That line is outside this
//! lane's exclusive file allowlist; see the dispatch report for this lane.
//!
//! Wanted verification (not run in this lane): `rustright cargo test
//! --manifest-path engine/Cargo.toml -p host_tools effect_receipt_store`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Outcome of the mutation the receipt describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectResult {
    Success,
    Error(String),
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

/// Where receipts go so they outlive the process (EFX-2). The host implements this over the
/// session store (`Storage::append_effect_receipt`, `list_effect_receipts_for_session`,
/// `delete_effect_receipts_for_session`) and installs it once with [`set_effect_receipt_sink`].
/// With no sink installed (the default) the ledger is the in-memory map it always was.
pub trait EffectReceiptSink: Send + Sync {
    /// Store `receipt`; keep only the newest `keep` receipts of the session.
    fn append(&self, session_id: &str, receipt: &EffectReceipt, keep: usize)
        -> Result<(), String>;
    /// The newest `limit` receipts of the session, oldest first.
    fn load(&self, session_id: &str, limit: usize) -> Result<Vec<EffectReceipt>, String>;
    /// Drop every receipt of the session.
    fn retire(&self, session_id: &str) -> Result<(), String>;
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
    /// Read the session's durable receipts once, so a ledger built after a restart still knows the
    /// edits that landed before it. A failed read is retried on the next call.
    fn hydrate(&mut self, session_id: &str) {
        let Some(sink) = SINK.get() else {
            return;
        };
        if self.hydrated {
            return;
        }
        match sink.load(session_id, MAX_RECEIPTS_PER_SESSION) {
            Ok(loaded) => {
                let next = loaded.iter().map(|r| r.id + 1).max().unwrap_or(0);
                self.next_id = self.next_id.max(next);
                // Receipts recorded in memory before the first read are newer than any loaded.
                let mut merged: VecDeque<EffectReceipt> = loaded.into();
                merged.extend(self.receipts.drain(..));
                self.receipts = merged;
                while self.receipts.len() > MAX_RECEIPTS_PER_SESSION {
                    self.receipts.pop_front();
                }
                self.hydrated = true;
                self.unreadable = false;
            }
            Err(error) => {
                tracing::warn!(%error, "effect receipts could not be read from the session store");
                self.unreadable = true;
            }
        }
    }
}

fn registry() -> &'static Mutex<HashMap<String, SessionLedger>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, SessionLedger>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record one mutation attempt for `session_id` and return its receipt id.
/// The id is what a later `undo_edit` call must pass to
/// [`has_conflicting_effect_after`] to check whether anything else touched
/// the same path since.
pub fn record_effect(
    session_id: &str,
    paths: Vec<PathBuf>,
    summary: impl Into<String>,
    result: EffectResult,
) -> u64 {
    let mut guard = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let ledger = guard.entry(session_id.to_string()).or_default();
    ledger.hydrate(session_id);
    let id = ledger.next_id;
    ledger.next_id += 1;
    let recorded_at_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let receipt = EffectReceipt {
        id,
        paths,
        summary: summary.into(),
        result,
        recorded_at_ns,
    };
    if let Some(sink) = SINK.get() {
        if let Err(error) = sink.append(session_id, &receipt, MAX_RECEIPTS_PER_SESSION) {
            tracing::warn!(%error, "effect receipt was not stored; a restart will not see it");
        }
    }
    ledger.receipts.push_back(receipt);
    while ledger.receipts.len() > MAX_RECEIPTS_PER_SESSION {
        ledger.receipts.pop_front();
    }
    id
}

/// The most recent receipt touching `path` for `session_id`, if any.
pub fn latest_effect_for_path(session_id: &str, path: &Path) -> Option<EffectReceipt> {
    let mut guard = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let ledger = guard.entry(session_id.to_string()).or_default();
    ledger.hydrate(session_id);
    ledger
        .receipts
        .iter()
        .rev()
        .find(|r| r.touches(path))
        .cloned()
}

/// `true` when some receipt touching `path` was recorded strictly after
/// `after_id` — i.e. a later, potentially conflicting effect landed on this
/// path since the receipt being undone. `undo_edit` uses this to refuse an
/// undo that would silently discard that later effect.
pub fn has_conflicting_effect_after(session_id: &str, path: &Path, after_id: u64) -> bool {
    let mut guard = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let ledger = guard.entry(session_id.to_string()).or_default();
    ledger.hydrate(session_id);
    // A ledger that cannot be read refuses the undo rather than assume nothing conflicts.
    ledger.unreadable
        || ledger
            .receipts
            .iter()
            .any(|r| r.id > after_id && r.touches(path))
}

/// Drop all receipts for `session_id`. Callers should invoke this alongside
/// other per-session cleanup (see `retire_cloudflare_credential` in
/// `context.rs` for the established pattern) so a long-running daemon does
/// not accumulate one ledger per session forever.
pub fn retire_session_effects(session_id: &str) {
    registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(session_id);
    if let Some(sink) = SINK.get() {
        if let Err(error) = sink.retire(session_id) {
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
