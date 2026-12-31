//! Session-owned file-read receipts and serialized workspace mutation.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

use crate::context::ToolContext;
use crate::tool_trait::{ToolResult, WorkspaceMutation, WorkspaceMutationKind};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use serde::Serialize;
use serde_json::{json, Value};
mod lifecycle;
pub use lifecycle::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileRevision {
    pub identity: PathBuf,
    pub size: u64,
    pub modified_ns: u128,
    /// Cheap screening hash over metadata plus bounded head/tail samples.
    /// Useful for fast rejection; NOT sufficient for conflict detection on
    /// its own - see `content_digest`.
    pub fast_hash: u64,
    /// EFF-005: authoritative content identity.
    ///
    /// `fast_hash` samples only the first and last 4 KiB, so a mutation
    /// confined to the middle of a file that preserves length and restores
    /// mtime produces an identical `size`/`modified_ns`/`fast_hash` and would
    /// be invisible to a stale-write check. A full-content SHA-256 closes
    /// that hole: any byte change alters the digest. For directories this is
    /// the digest of the walked tree fingerprint.
    pub content_digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadReceipt {
    pub revision: FileRevision,
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MutationIntentKind {
    Create,
    Replace,
    Update,
    Move,
    Delete,
    Restore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "revision", rename_all = "snake_case")]
pub enum ExpectedPreimage {
    Missing,
    Revision(FileRevision),
}

impl ExpectedPreimage {
    fn as_revision(&self) -> Option<&FileRevision> {
        match self {
            Self::Missing => None,
            Self::Revision(revision) => Some(revision),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum MutationIntent {
    Create {
        path: PathBuf,
    },
    Replace {
        path: PathBuf,
        expected: FileRevision,
    },
    Update {
        path: PathBuf,
        expected: FileRevision,
    },
    Move {
        source: PathBuf,
        destination: PathBuf,
        expected_source: FileRevision,
        expected_destination: ExpectedPreimage,
    },
    Delete {
        path: PathBuf,
        expected: FileRevision,
    },
    Restore {
        path: PathBuf,
        expected: FileRevision,
    },
}

impl MutationIntent {
    pub fn create(path: impl Into<PathBuf>) -> Self {
        Self::Create { path: path.into() }
    }

    pub fn replace(path: impl Into<PathBuf>, expected: FileRevision) -> Self {
        Self::Replace {
            path: path.into(),
            expected,
        }
    }

    pub fn update(path: impl Into<PathBuf>, expected: FileRevision) -> Self {
        Self::Update {
            path: path.into(),
            expected,
        }
    }

    pub fn move_path(
        source: impl Into<PathBuf>,
        destination: impl Into<PathBuf>,
        expected_source: FileRevision,
        expected_destination: ExpectedPreimage,
    ) -> Self {
        Self::Move {
            source: source.into(),
            destination: destination.into(),
            expected_source,
            expected_destination,
        }
    }

    pub fn delete(path: impl Into<PathBuf>, expected: FileRevision) -> Self {
        Self::Delete {
            path: path.into(),
            expected,
        }
    }

    pub fn restore(path: impl Into<PathBuf>, expected: FileRevision) -> Self {
        Self::Restore {
            path: path.into(),
            expected,
        }
    }

    pub fn kind(&self) -> MutationIntentKind {
        match self {
            Self::Create { .. } => MutationIntentKind::Create,
            Self::Replace { .. } => MutationIntentKind::Replace,
            Self::Update { .. } => MutationIntentKind::Update,
            Self::Move { .. } => MutationIntentKind::Move,
            Self::Delete { .. } => MutationIntentKind::Delete,
            Self::Restore { .. } => MutationIntentKind::Restore,
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::Create { path }
            | Self::Replace { path, .. }
            | Self::Update { path, .. }
            | Self::Delete { path, .. }
            | Self::Restore { path, .. } => path,
            Self::Move { source, .. } => source,
        }
    }

    pub fn destination(&self) -> Option<&Path> {
        match self {
            Self::Move { destination, .. } => Some(destination),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MutationReceipt {
    pub intent: MutationIntentKind,
    pub path: PathBuf,
    pub destination: Option<PathBuf>,
    pub before: Option<FileRevision>,
    pub destination_before: Option<FileRevision>,
    pub after: Option<FileRevision>,
    /// The mutation committed, but a durability step after it failed (the parent directory sync
    /// or removing a displaced old tree). Not a failed mutation: the destination holds the new
    /// content. Reported to the caller beside the receipt.
    pub durability_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationConflict {
    pub intent: MutationIntentKind,
    pub path: PathBuf,
    pub expected: ExpectedPreimage,
    pub current: ExpectedPreimage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationError {
    Conflict(Box<MutationConflict>),
    InvalidIntent(String),
    Io(String),
}

impl std::fmt::Display for MutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(conflict) => write!(
                f,
                "mutation conflict ({:?}) for '{}': expected {:?}, current {:?}",
                conflict.intent,
                conflict.path.display(),
                conflict.expected,
                conflict.current
            ),
            Self::InvalidIntent(message) | Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MutationError {}

#[derive(Debug, Clone)]
pub enum MutationBatchEntry {
    Write {
        intent: MutationIntent,
        bytes: Vec<u8>,
    },
    CreateDirectory {
        intent: MutationIntent,
    },
    Copy {
        source: PathBuf,
        expected_source: FileRevision,
        intent: MutationIntent,
    },
    Move {
        intent: MutationIntent,
    },
    Delete {
        intent: MutationIntent,
        recursive: bool,
    },
    Trash {
        intent: MutationIntent,
        destination: PathBuf,
    },
}

impl MutationBatchEntry {
    pub fn write(intent: MutationIntent, bytes: impl Into<Vec<u8>>) -> Self {
        Self::Write {
            intent,
            bytes: bytes.into(),
        }
    }

    fn intent(&self) -> &MutationIntent {
        match self {
            Self::Write { intent, .. }
            | Self::CreateDirectory { intent }
            | Self::Copy { intent, .. }
            | Self::Move { intent }
            | Self::Delete { intent, .. }
            | Self::Trash { intent, .. } => intent,
        }
    }

    fn lock_paths(&self) -> Vec<PathBuf> {
        match self {
            Self::Write { intent, .. }
            | Self::CreateDirectory { intent }
            | Self::Delete { intent, .. } => vec![intent.path().to_path_buf()],
            Self::Copy { source, intent, .. } => vec![source.clone(), intent.path().to_path_buf()],
            Self::Move { intent } => vec![
                intent.path().to_path_buf(),
                intent
                    .destination()
                    .expect("move intent has destination")
                    .to_path_buf(),
            ],
            Self::Trash {
                intent,
                destination,
            } => vec![intent.path().to_path_buf(), destination.clone()],
        }
    }

    fn journal_value(&self, index: usize) -> Value {
        match self {
            Self::Write { intent, bytes } => json!({
                "index": index,
                "intent": intent,
                "payloadBytes": bytes.len(),
            }),
            Self::Copy {
                source,
                expected_source,
                intent,
            } => json!({
                "index": index,
                "intent": intent,
                "source": source,
                "expectedSource": expected_source,
            }),
            Self::Trash {
                intent,
                destination,
            } => json!({
                "index": index,
                "intent": intent,
                "trashDestination": destination,
            }),
            Self::CreateDirectory { intent }
            | Self::Move { intent }
            | Self::Delete { intent, .. } => json!({
                "index": index,
                "intent": intent,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchEntryOutcome {
    Committed,
    Failed,
    NotAttempted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchEntryReceipt {
    pub index: usize,
    pub intent: MutationIntentKind,
    pub outcome: BatchEntryOutcome,
    pub mutation: Option<MutationReceipt>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchPathState {
    pub path: PathBuf,
    pub state: Option<ExpectedPreimage>,
    pub observation_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchMutationReceipt {
    pub journal_id: String,
    pub complete: bool,
    pub failure: Option<String>,
    pub entries: Vec<BatchEntryReceipt>,
    pub final_state: Vec<BatchPathState>,
    pub compensation_attempted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchMutationFailure {
    pub receipt: BatchMutationReceipt,
}

impl std::fmt::Display for BatchMutationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "batch mutation {} is partial: {}",
            self.receipt.journal_id,
            self.receipt
                .failure
                .as_deref()
                .unwrap_or("unspecified failure")
        )
    }
}

impl std::error::Error for BatchMutationFailure {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceRestoreProvenance {
    pub checkpoint_id: String,
    pub commit_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceGenerationRevision {
    pub generation: u64,
    pub revision: Option<u64>,
    pub observation_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceRestoreReceipt {
    pub provenance: WorkspaceRestoreProvenance,
    pub succeeded: bool,
    pub failure: Option<String>,
    pub before: WorkspaceGenerationRevision,
    pub after: WorkspaceGenerationRevision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRestoreFailure {
    pub receipt: WorkspaceRestoreReceipt,
}

impl std::fmt::Display for WorkspaceRestoreFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "workspace restore {} did not settle successfully: {}",
            self.receipt.provenance.checkpoint_id,
            self.receipt
                .failure
                .as_deref()
                .unwrap_or("unknown restore failure")
        )
    }
}

impl std::error::Error for WorkspaceRestoreFailure {}

#[derive(Debug, Clone)]
struct MutationSnapshot {
    before: Option<FileRevision>,
    destination_before: Option<FileRevision>,
}

fn canonical_path_locks() -> &'static Mutex<HashMap<PathBuf, Weak<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn canonical_workspace_gate() -> &'static RwLock<()> {
    static GATE: OnceLock<RwLock<()>> = OnceLock::new();
    GATE.get_or_init(|| RwLock::new(()))
}

fn canonical_workspace_generation() -> &'static AtomicU64 {
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    &GENERATION
}

/// 0-based half-open line ranges, sorted and disjoint, of the content with this digest.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SeenLines {
    content_digest: [u8; 32],
    spans: Vec<(usize, usize)>,
}

fn merge_spans(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.retain(|(start, end)| start < end);
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn spans_cover(spans: &[(usize, usize)], start: usize, end: usize) -> bool {
    start >= end || spans.iter().any(|(from, to)| *from <= start && end <= *to)
}

fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split_inclusive(|byte| *byte == b'\n').collect()
}

/// The spans of `before` as they stand in `after`: lines outside the changed stretch keep their
/// state and move with it. The stretch itself counts as seen when all it replaced was seen, since
/// the session then wrote it over lines it knew.
fn carried_spans(spans: &[(usize, usize)], before: &[u8], after: &[u8]) -> Vec<(usize, usize)> {
    let (old, new) = (split_lines(before), split_lines(after));
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (old.len() - suffix, new.len() - suffix);
    let mut carried = Vec::with_capacity(spans.len() + 2);
    for &(start, end) in spans {
        carried.push((start.min(prefix), end.min(prefix)));
        if end > old_end {
            carried.push((
                start.max(old_end) - old_end + new_end,
                end - old_end + new_end,
            ));
        }
    }
    if spans_cover(spans, prefix, old_end) {
        carried.push((prefix, new_end));
    }
    merge_spans(carried)
}

/// Longest run of own line edits kept for a path.
const MAX_LINE_MOVES: usize = 64;

/// One line edit: lines `start..=end` (1-based; `end == start - 1` for an insertion) of the version
/// `before` became `count` lines in the version `after`.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct LineMove {
    pub before: String,
    pub after: String,
    pub start: usize,
    pub end: usize,
    pub count: usize,
}

impl LineMove {
    fn replaced(&self) -> usize {
        self.end + 1 - self.start
    }
}

#[derive(Default)]
pub struct FileService {
    receipts: Mutex<HashMap<PathBuf, ReadReceipt>>,
    /// Per path: the revision last read and how many leading lines have been read contiguously
    /// from line 1 under it. Kept only by `record_read_window` (host option
    /// `edit_read_discipline`).
    read_prefix: Mutex<HashMap<PathBuf, (FileRevision, usize)>>,
    /// Per path: which lines of which content the session was shown. Kept only with
    /// `harness_options::line_edit`.
    seen_lines: Mutex<HashMap<PathBuf, SeenLines>>,
    /// Per path: the line edits this session made one after another, oldest first. See
    /// [`Self::moved_lines`].
    line_moves: Mutex<HashMap<PathBuf, Vec<LineMove>>>,
    /// Per path: the real places a write to it was approved for
    /// ([`crate::path_access::enforce_path_deny`]).
    approved: Mutex<HashMap<PathBuf, crate::path_access::CheckedTarget>>,
    mutation_receipts: Mutex<Vec<MutationReceipt>>,
    batch_sequence: AtomicU64,
}

impl FileService {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn approve(&self, path: &Path, checked: crate::path_access::CheckedTarget) {
        self.approved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(path.to_path_buf(), checked);
    }

    /// The places `path` was approved for; for a caller with no approval step, where it is now.
    fn approved_target(&self, path: &Path) -> crate::path_access::CheckedTarget {
        self.approved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(path)
            .cloned()
            .unwrap_or_else(|| crate::path_access::real_target(path))
    }

    /// Hold the folder `path` was approved in and name `path` through it. The name is good while the
    /// folder is held. Missing folders are created when `create` is set.
    fn pinned_entry(
        &self,
        path: &Path,
        create: bool,
    ) -> Result<(rightkit_fs::PinnedFolder, PathBuf), MutationError> {
        let folder = self.approved_target(path).folder;
        let name = path.file_name().ok_or_else(|| {
            MutationError::InvalidIntent(format!("'{}' names no file", path.display()))
        })?;
        if create {
            rightkit_fs::PinnedFolder::open_or_create(&folder)
        } else {
            rightkit_fs::PinnedFolder::open(&folder)
        }
        .and_then(|held| held.entry(name).map(|entry| (held, entry)))
        .map_err(|error| {
            MutationError::Io(format!("open the folder of '{}': {error}", path.display()))
        })
    }

    /// The real file a write to `path` was approved for; see [`Self::open_approved`].
    #[doc(hidden)]
    pub fn approved_file(&self, path: &Path) -> PathBuf {
        self.approved_target(path).target
    }

    /// Open the file a write to `path` was approved for, to read what the write is based on. Refused
    /// when the path has come to lead somewhere else.
    #[doc(hidden)]
    pub fn open_approved(&self, path: &Path) -> std::io::Result<File> {
        rightkit_fs::open_exact(&self.approved_target(path).target)
    }

    /// [`Self::open_approved`], read whole.
    #[doc(hidden)]
    pub fn read_approved(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.open_approved(path)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// [`Self::open_approved`], read whole as UTF-8 text.
    #[doc(hidden)]
    pub fn read_approved_text(&self, path: &Path) -> std::io::Result<String> {
        let mut text = String::new();
        self.open_approved(path)?.read_to_string(&mut text)?;
        Ok(text)
    }

    pub fn record_read(&self, path: &Path, complete: bool) -> Result<ReadReceipt, String> {
        let receipt = ReadReceipt {
            revision: revision(path)?,
            complete,
        };
        self.receipts
            .lock()
            .map_err(|_| "file receipt ledger is unavailable; retry read_file".to_string())?
            .insert(path.to_path_buf(), receipt.clone());
        Ok(receipt)
    }

    /// Record a text window read as 0-based lines `start..shown_end`. Reads that continue
    /// contiguously from line 1 under an unchanged revision accumulate, so reading a large file in
    /// successive windows counts as a complete read once the last window reaches end of file. A
    /// window that starts past the covered prefix never completes the read.
    pub fn record_read_window(
        &self,
        path: &Path,
        start: usize,
        shown_end: usize,
        reached_eof: bool,
    ) -> Result<ReadReceipt, String> {
        let current = revision(path)?;
        let unavailable = || "file receipt ledger is unavailable; retry read_file".to_string();
        let mut prefixes = self.read_prefix.lock().map_err(|_| unavailable())?;
        let mut covered = match prefixes.get(path) {
            Some((seen, lines)) if *seen == current => *lines,
            _ => 0,
        };
        let contiguous = start <= covered;
        if contiguous {
            covered = covered.max(shown_end);
        }
        prefixes.insert(path.to_path_buf(), (current.clone(), covered));
        drop(prefixes);
        let mut receipts = self.receipts.lock().map_err(|_| unavailable())?;
        let already_complete = receipts
            .get(path)
            .is_some_and(|prior| prior.complete && prior.revision == current);
        let receipt = ReadReceipt {
            revision: current,
            complete: already_complete || (contiguous && reached_eof),
        };
        receipts.insert(path.to_path_buf(), receipt.clone());
        Ok(receipt)
    }

    /// Note that the session was shown the 0-based lines `start..end` of the content with this
    /// digest. Lines of any other content of the path are forgotten.
    #[doc(hidden)]
    pub fn record_seen_lines(
        &self,
        path: &Path,
        content_digest: [u8; 32],
        start: usize,
        end: usize,
    ) {
        let Ok(mut ledger) = self.seen_lines.lock() else {
            return;
        };
        let mut spans = match ledger.remove(path) {
            Some(seen) if seen.content_digest == content_digest => seen.spans,
            _ => Vec::new(),
        };
        spans.push((start, end));
        ledger.insert(
            path.to_path_buf(),
            SeenLines {
                content_digest,
                spans: merge_spans(spans),
            },
        );
    }

    /// Note a line edit of this session: the file went from tag `made.before` to `made.after`.
    #[doc(hidden)]
    pub fn note_line_move(&self, path: &Path, made: LineMove) {
        let Ok(mut moves) = self.line_moves.lock() else {
            return;
        };
        let chain = moves.entry(path.to_path_buf()).or_default();
        // Anything else that changed the file in between ends the chain.
        if chain.last().is_some_and(|last| last.after != made.before) {
            chain.clear();
        }
        if chain.len() == MAX_LINE_MOVES {
            chain.remove(0);
        }
        chain.push(made);
    }

    /// Where the 1-based lines `start..=end` of the version `tag` stand in the version `current`,
    /// when only this session's own line edits lie between the two and none of them touched those
    /// lines. `None` in every other case: the tag is then stale.
    #[doc(hidden)]
    pub fn moved_lines(
        &self,
        path: &Path,
        tag: &str,
        current: &str,
        (mut start, mut end): (usize, usize),
    ) -> Option<(usize, usize)> {
        let moves = self.line_moves.lock().ok()?;
        let chain = moves.get(path)?;
        if chain.last()?.after != current {
            return None;
        }
        let from = chain.iter().rposition(|made| made.before == tag)?;
        for made in &chain[from..] {
            if start > made.end {
                start = start - made.replaced() + made.count;
                end = end + made.count - made.replaced();
            } else if end >= made.start {
                return None;
            }
        }
        Some((start, end))
    }

    /// Whether the session was shown all of the 0-based lines `start..end` of exactly this content.
    #[doc(hidden)]
    pub fn has_seen_lines(
        &self,
        path: &Path,
        content_digest: &[u8; 32],
        start: usize,
        end: usize,
    ) -> bool {
        self.seen_lines.lock().is_ok_and(|ledger| {
            ledger.get(path).is_some_and(|seen| {
                seen.content_digest == *content_digest && spans_cover(&seen.spans, start, end)
            })
        })
    }

    /// The older part of the session was replaced by a summary, and `results` are the tool results
    /// that stay. Lines none of them shows are no longer seen: a tag alone does not let the session
    /// edit text it can no longer read.
    pub fn keep_shown_lines<'a>(&self, results: impl IntoIterator<Item = &'a str>) {
        let mut shown: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
        for result in results {
            let mut tag = None;
            for line in result.lines() {
                match line.split_once('\t') {
                    Some((number, _)) => {
                        if let (Some(tag), Ok(number)) = (tag, number.parse::<usize>()) {
                            if number > 0 {
                                shown.entry(tag).or_default().push((number - 1, number));
                            }
                        }
                    }
                    // `tag 3f9a1c` heads a read, `src/a.rs:4-6 fn next tag 3f9a1c` a definition.
                    None => {
                        let mut words = line.split(' ').rev();
                        if let (Some(last), Some("tag")) = (words.next(), words.next()) {
                            tag = Some(last);
                        }
                    }
                }
            }
        }
        let Ok(mut ledger) = self.seen_lines.lock() else {
            return;
        };
        ledger.retain(|_, seen| {
            let spans = shown
                .get(crate::path_access::version_tag(&seen.content_digest).as_str())
                .map(|spans| merge_spans(spans.clone()))
                .unwrap_or_default();
            let kept = seen
                .spans
                .iter()
                .flat_map(|&(from, to)| {
                    spans
                        .iter()
                        .map(move |&(start, end)| (from.max(start), to.min(end)))
                })
                .collect();
            seen.spans = merge_spans(kept);
            !seen.spans.is_empty()
        });
    }

    /// Carry the seen lines of `path` over a write this session made. `before` is the content the
    /// write replaced; `whole` says the caller supplied every line of the new content.
    fn carry_seen_lines(&self, path: &Path, before: Option<&[u8]>, after: &[u8], whole: bool) {
        let Ok(mut ledger) = self.seen_lines.lock() else {
            return;
        };
        let prior = ledger.remove(path);
        let spans = if whole {
            merge_spans(vec![(0, split_lines(after).len())])
        } else {
            match (prior, before) {
                (Some(seen), Some(before))
                    if seen.content_digest == rightkit_crypto::sha256(before) =>
                {
                    carried_spans(&seen.spans, before, after)
                }
                _ => return,
            }
        };
        ledger.insert(
            path.to_path_buf(),
            SeenLines {
                content_digest: rightkit_crypto::sha256(after),
                spans,
            },
        );
    }

    /// Write a line-addressed edit computed from `before`, the content at `observed`. The write is
    /// refused if the file is no longer at that revision. As with the other edits, a complete read
    /// stays a complete read.
    #[doc(hidden)]
    pub fn write_line_edit(
        &self,
        path: &Path,
        observed: &FileRevision,
        before: &[u8],
        after: &[u8],
    ) -> Result<MutationReceipt, MutationError> {
        let was_complete = self.receipts.lock().is_ok_and(|receipts| {
            receipts.get(path).is_some_and(|receipt| {
                receipt.complete && receipt.revision.content_digest == observed.content_digest
            })
        });
        let receipt =
            self.apply_byte_intent(MutationIntent::update(path, observed.clone()), after)?;
        self.carry_seen_lines(path, Some(before), after, false);
        if was_complete && crate::tool_options::edit_read_discipline() {
            if let (Some(revision), Ok(mut receipts)) =
                (receipt.after.clone(), self.receipts.lock())
            {
                receipts.insert(
                    path.to_path_buf(),
                    ReadReceipt {
                        revision,
                        complete: true,
                    },
                );
            }
        }
        Ok(receipt)
    }

    /// The path's revision as it is now, when no read receipt exists for it: take it BEFORE reading
    /// the file's content for an edit that needs no read, and hand it to
    /// `write_with_receipt_intent_from`, so the write is refused if the file changed between that
    /// read and the write. `None` when a receipt exists (the receipt's revision binds the write) or
    /// the file cannot be observed.
    pub fn observe_when_unread(&self, path: &Path) -> Option<FileRevision> {
        let has_receipt = self
            .receipts
            .lock()
            .map(|receipts| receipts.contains_key(path))
            .unwrap_or(true);
        if has_receipt {
            return None;
        }
        revision(path).ok()
    }

    /// The revision the model last read in full, when the file is still at it: what an inexact edit
    /// (one that did not match the text exactly) may be applied against.
    pub fn require_read_receipt(&self, path: &Path) -> Result<FileRevision, String> {
        self.current_receipt_revision(path)
    }

    pub fn observe_preimage(&self, path: &Path) -> Result<ExpectedPreimage, MutationError> {
        match std::fs::metadata(path) {
            Ok(_) => revision(path)
                .map(ExpectedPreimage::Revision)
                .map_err(MutationError::Io),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(ExpectedPreimage::Missing)
            }
            Err(error) => Err(MutationError::Io(format!(
                "inspect '{}': {error}",
                path.display()
            ))),
        }
    }

    pub fn mutation_receipts(&self) -> Result<Vec<MutationReceipt>, String> {
        self.mutation_receipts
            .lock()
            .map(|receipts| receipts.clone())
            .map_err(|_| "mutation receipt ledger is unavailable".to_string())
    }

    /// Record a mutation of `path` that was applied outside this service (libgit2's checkout for
    /// `git_write discard`), with the state it left read from disk now. `before` is the revision
    /// the caller observed before the mutation, `None` when the file did not exist. The receipt
    /// is what `undo_edit` reads to tell that the file still holds what the agent's call left.
    pub fn record_external_mutation(
        &self,
        kind: MutationIntentKind,
        path: &Path,
        before: Option<FileRevision>,
    ) -> Result<MutationReceipt, MutationError> {
        let after = match self.observe_preimage(path)? {
            ExpectedPreimage::Missing => None,
            ExpectedPreimage::Revision(revision) => Some(revision),
        };
        let receipt = MutationReceipt {
            intent: kind,
            path: path.to_path_buf(),
            destination: None,
            before,
            destination_before: None,
            after,
            durability_warning: None,
        };
        self.mutation_receipts
            .lock()
            .map_err(|_| MutationError::Io("mutation receipt ledger is unavailable".to_string()))?
            .push(receipt.clone());
        // What the session last read of this file is no longer what it holds.
        self.receipts
            .lock()
            .map_err(|_| {
                MutationError::Io("file receipt ledger is unavailable after mutation".to_string())
            })?
            .remove(path);
        canonical_workspace_generation().fetch_add(1, Ordering::AcqRel);
        Ok(receipt)
    }

    fn recheck_intent_immediately_before_commit(
        &self,
        intent: &MutationIntent,
    ) -> Result<(), MutationError> {
        self.validate_intent(intent).map(|_| ())
    }

    /// Typed write entry point for ordinary tools that rely on the session read
    /// receipt. `Create` is the only intent that does not require an existing
    /// receipt and can never overwrite an existing path.
    pub fn write_with_receipt_intent(
        &self,
        kind: MutationIntentKind,
        path: &Path,
        bytes: &[u8],
        hashline_validated: bool,
    ) -> Result<MutationReceipt, MutationError> {
        // A caller that computed `bytes` without taking a revision first: with host option
        // `edit_read_discipline`, an anchored edit of a file with no read receipt is bound to the
        // revision as it is now (the write still fails if the file changes before it commits).
        let observed = if hashline_validated && crate::tool_options::edit_read_discipline() {
            self.observe_when_unread(path)
        } else {
            None
        };
        self.write_with_receipt_intent_from(
            kind,
            path,
            bytes,
            hashline_validated,
            observed.as_ref(),
        )
    }

    /// [`Self::write_with_receipt_intent`] for a caller that took `observed` (see
    /// [`Self::observe_when_unread`]) before computing `bytes` from the file's content. Only with
    /// host option `edit_read_discipline` on, an anchored edit (`hashline_validated`) of a file the
    /// session has no read receipt for is bound to `observed`; with none, it is refused as before.
    ///
    /// The writer knows the whole new content, so with that option a write made on top of a
    /// complete read (or a create) leaves a complete read receipt for the new revision.
    pub fn write_with_receipt_intent_from(
        &self,
        kind: MutationIntentKind,
        path: &Path,
        bytes: &[u8],
        hashline_validated: bool,
        observed: Option<&FileRevision>,
    ) -> Result<MutationReceipt, MutationError> {
        let grant_after = crate::tool_options::edit_read_discipline()
            && (kind == MutationIntentKind::Create
                || self
                    .receipts
                    .lock()
                    .ok()
                    .and_then(|receipts| receipts.get(path).map(|receipt| receipt.complete))
                    .unwrap_or(false));
        let intent = match kind {
            MutationIntentKind::Create => MutationIntent::create(path),
            MutationIntentKind::Replace => MutationIntent::replace(
                path,
                self.expected_revision_from_receipt(path, hashline_validated, observed)?,
            ),
            MutationIntentKind::Update => MutationIntent::update(
                path,
                self.expected_revision_from_receipt(path, hashline_validated, observed)?,
            ),
            MutationIntentKind::Restore => MutationIntent::restore(
                path,
                self.expected_revision_from_receipt(path, hashline_validated, observed)?,
            ),
            MutationIntentKind::Move | MutationIntentKind::Delete => {
                return Err(MutationError::InvalidIntent(format!(
                    "{:?} is not a byte-write intent",
                    kind
                )))
            }
        };
        let before = crate::harness_options::line_edit()
            .then(|| std::fs::read(path).ok())
            .flatten();
        let receipt = self.apply_byte_intent(intent, bytes)?;
        if crate::harness_options::line_edit() {
            let whole = matches!(
                kind,
                MutationIntentKind::Create | MutationIntentKind::Replace
            );
            self.carry_seen_lines(path, before.as_deref(), bytes, whole);
        }
        if grant_after {
            if let (Some(after), Ok(mut receipts)) = (receipt.after.clone(), self.receipts.lock()) {
                receipts.insert(
                    path.to_path_buf(),
                    ReadReceipt {
                        revision: after,
                        complete: true,
                    },
                );
            }
        }
        Ok(receipt)
    }

    /// Apply an explicit typed byte mutation. This is the qualification-facing
    /// primitive used by deterministic stale-preimage fixtures as well as by
    /// the read-receipt adapter above.
    pub fn apply_byte_intent(
        &self,
        intent: MutationIntent,
        bytes: &[u8],
    ) -> Result<MutationReceipt, MutationError> {
        if matches!(
            intent,
            MutationIntent::Move { .. } | MutationIntent::Delete { .. }
        ) {
            return Err(MutationError::InvalidIntent(
                "move/delete intents require their path lifecycle entry points".to_string(),
            ));
        }
        let path = intent.path().to_path_buf();
        self.with_locked_paths_typed(&[path], || self.apply_byte_intent_locked(&intent, bytes))
    }

    fn apply_byte_intent_locked(
        &self,
        intent: &MutationIntent,
        bytes: &[u8],
    ) -> Result<MutationReceipt, MutationError> {
        let path = intent.path().to_path_buf();
        let snapshot = self.validate_intent(intent)?;
        let (_held, entry) = self.pinned_entry(&path, true)?;
        self.recheck_intent_immediately_before_commit(intent)?;
        // rightkit_fs::atomic_write keeps an existing regular file's Unix mode bits
        // (Privacy::Inherit), so no local chmod restore is needed (#353).
        rightkit_fs::atomic_write(&entry, bytes).map_err(|error| {
            MutationError::Io(format!(
                "atomic workspace write '{}': {error}",
                path.display()
            ))
        })?;
        self.finish_intent(intent, snapshot)
    }

    /// Compatibility entry point for callers carrying `ObservedVersion`.
    /// The observation is translated into the same typed create/update intent
    /// consumed by the ordinary FileService mutation authority.
    pub fn write_with_observed_version(
        &self,
        path: &Path,
        observed: &crate::observed_version::ObservedVersion,
        bytes: &[u8],
    ) -> Result<crate::observed_version::ObservedVersion, crate::observed_version::VersionCheckError>
    {
        let intent = if observed.existed {
            MutationIntent::update(path, file_revision_from_observed(path, observed))
        } else {
            MutationIntent::create(path)
        };
        self.apply_byte_intent(intent, bytes)
            .map_err(|error| match error {
                MutationError::Conflict(_) => {
                    match crate::observed_version::ObservedVersion::capture(path) {
                        Ok(current) => crate::observed_version::VersionCheckError::Stale {
                            observed: observed.clone(),
                            current,
                        },
                        Err(message) => crate::observed_version::VersionCheckError::Io(message),
                    }
                }
                MutationError::InvalidIntent(message) | MutationError::Io(message) => {
                    crate::observed_version::VersionCheckError::Io(message)
                }
            })?;
        crate::observed_version::ObservedVersion::capture(path)
            .map_err(crate::observed_version::VersionCheckError::Io)
    }

    /// Backwards-compatible adapter. New mutation routes must name their
    /// semantic intent explicitly through `write_with_receipt_intent`.
    pub fn write_with_receipt(
        &self,
        path: &Path,
        bytes: &[u8],
        hashline_validated: bool,
    ) -> Result<(), String> {
        let kind = if path.exists() {
            MutationIntentKind::Update
        } else {
            MutationIntentKind::Create
        };
        self.write_with_receipt_intent(kind, path, bytes, hashline_validated)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    pub fn create_directory_with_intent(
        &self,
        intent: MutationIntent,
    ) -> Result<MutationReceipt, MutationError> {
        let path = intent.path().to_path_buf();
        self.with_locked_paths_typed(&[path], || self.create_directory_intent_locked(&intent))
    }

    fn create_directory_intent_locked(
        &self,
        intent: &MutationIntent,
    ) -> Result<MutationReceipt, MutationError> {
        if !matches!(intent, MutationIntent::Create { .. }) {
            return Err(MutationError::InvalidIntent(
                "directory creation requires a create intent".to_string(),
            ));
        }
        let path = intent.path().to_path_buf();
        let snapshot = self.validate_intent(intent)?;
        self.recheck_intent_immediately_before_commit(intent)?;
        let (_held, entry) = self.pinned_entry(&path, true)?;
        std::fs::create_dir(&entry)
            .or_else(|error| if entry.is_dir() { Ok(()) } else { Err(error) })
            .map_err(|error| MutationError::Io(format!("mkdir '{}': {error}", path.display())))?;
        self.finish_intent(intent, snapshot)
    }

    pub fn copy_with_intent(
        &self,
        source: &Path,
        expected_source: FileRevision,
        intent: MutationIntent,
        workspace_root: &Path,
    ) -> Result<MutationReceipt, MutationError> {
        let destination = intent.path().to_path_buf();
        self.with_locked_paths_typed(&[source.to_path_buf(), destination], || {
            self.copy_intent_locked(source, &expected_source, &intent, workspace_root)
        })
    }

    fn copy_intent_locked(
        &self,
        source: &Path,
        expected_source: &FileRevision,
        intent: &MutationIntent,
        workspace_root: &Path,
    ) -> Result<MutationReceipt, MutationError> {
        if !matches!(
            intent,
            MutationIntent::Create { .. } | MutationIntent::Replace { .. }
        ) {
            return Err(MutationError::InvalidIntent(
                "copy destination requires create or replace intent".to_string(),
            ));
        }
        let destination = intent.path().to_path_buf();
        self.assert_preimage(
            source,
            &ExpectedPreimage::Revision(expected_source.clone()),
            intent.kind(),
        )?;
        let snapshot = self.validate_intent(intent)?;
        let (held, destination_entry) = self.pinned_entry(&destination, true)?;
        let temporary = mutation_sibling(&destination, "copy");
        // The copy refuses every link in the source tree and stays inside the two roots: the
        // workspace when the path is in it, otherwise the path's own parent folder.
        let src_root = if source.starts_with(workspace_root) {
            workspace_root
        } else {
            source.parent().unwrap_or(source)
        };
        let dst_root = if temporary.starts_with(workspace_root) {
            workspace_root
        } else {
            temporary.parent().unwrap_or(&temporary)
        };
        if let Err(error) = rightkit_fs::copy_tree_confined(
            source,
            &temporary,
            &rightkit_fs::ConfinedCopy::new(src_root, dst_root),
        ) {
            let _ = remove_existing(&temporary);
            return Err(MutationError::Io(format!(
                "copy '{}' to '{}': {error}",
                source.display(),
                destination.display()
            )));
        }
        self.assert_preimage(
            source,
            &ExpectedPreimage::Revision(expected_source.clone()),
            intent.kind(),
        )?;
        if let Err(error) = self.recheck_intent_immediately_before_commit(intent) {
            let _ = remove_existing(&temporary);
            return Err(error);
        }
        // The copy was made by path; it is published only from and in the held folder.
        let copied = temporary
            .file_name()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))
            .and_then(|name| held.entry(name))
            .map_err(|error| MutationError::Io(format!("name the copy: {error}")))?;
        let warning = match publish_replacing(&copied, &destination_entry) {
            Ok(warning) => warning,
            Err(error) => {
                let _ = remove_existing(&temporary);
                return Err(MutationError::Io(format!(
                    "publish copy '{}': {error}",
                    destination.display()
                )));
            }
        };
        self.finish_intent_with_warning(intent, snapshot, warning)
    }

    pub fn move_with_intent(
        &self,
        intent: MutationIntent,
    ) -> Result<MutationReceipt, MutationError> {
        let (source, destination) = match &intent {
            MutationIntent::Move {
                source,
                destination,
                ..
            } => (source.clone(), destination.clone()),
            _ => {
                return Err(MutationError::InvalidIntent(
                    "move path requires a move intent".to_string(),
                ))
            }
        };
        self.with_locked_paths_typed(&[source, destination], || self.move_intent_locked(&intent))
    }

    fn move_intent_locked(
        &self,
        intent: &MutationIntent,
    ) -> Result<MutationReceipt, MutationError> {
        let (source, destination) = match intent {
            MutationIntent::Move {
                source,
                destination,
                ..
            } => (source, destination),
            _ => {
                return Err(MutationError::InvalidIntent(
                    "move path requires a move intent".to_string(),
                ))
            }
        };
        let snapshot = self.validate_intent(intent)?;
        let (_held_source, source_entry) = self.pinned_entry(source, false)?;
        let (_held_destination, destination_entry) = self.pinned_entry(destination, true)?;
        self.recheck_intent_immediately_before_commit(intent)?;
        let warning = match publish_replacing(&source_entry, &destination_entry) {
            Ok(warning) => warning,
            Err(error) => {
                return Err(MutationError::Io(format!(
                    "move '{}' to '{}': {error}",
                    source.display(),
                    destination.display()
                )));
            }
        };
        self.finish_intent_with_warning(intent, snapshot, warning)
    }

    pub fn delete_with_intent(
        &self,
        intent: MutationIntent,
        recursive: bool,
    ) -> Result<MutationReceipt, MutationError> {
        let path = intent.path().to_path_buf();
        self.with_locked_paths_typed(&[path], || self.delete_intent_locked(&intent, recursive))
    }

    fn delete_intent_locked(
        &self,
        intent: &MutationIntent,
        recursive: bool,
    ) -> Result<MutationReceipt, MutationError> {
        if !matches!(intent, MutationIntent::Delete { .. }) {
            return Err(MutationError::InvalidIntent(
                "delete path requires a delete intent".to_string(),
            ));
        }
        let path = intent.path().to_path_buf();
        let snapshot = self.validate_intent(intent)?;
        let (_held, entry) = self.pinned_entry(&path, false)?;
        self.recheck_intent_immediately_before_commit(intent)?;
        if entry.is_dir() {
            if recursive {
                std::fs::remove_dir_all(&entry)
            } else {
                std::fs::remove_dir(&entry)
            }
        } else {
            std::fs::remove_file(&entry)
        }
        .map_err(|error| MutationError::Io(format!("delete '{}': {error}", path.display())))?;
        self.finish_intent(intent, snapshot)
    }

    pub fn trash_with_intent(
        &self,
        intent: MutationIntent,
        destination: &Path,
    ) -> Result<MutationReceipt, MutationError> {
        let path = intent.path().to_path_buf();
        self.with_locked_paths_typed(&[path, destination.to_path_buf()], || {
            self.trash_intent_locked(&intent, destination)
        })
    }

    fn trash_intent_locked(
        &self,
        intent: &MutationIntent,
        destination: &Path,
    ) -> Result<MutationReceipt, MutationError> {
        if !matches!(intent, MutationIntent::Delete { .. }) {
            return Err(MutationError::InvalidIntent(
                "trash path requires a delete intent".to_string(),
            ));
        }
        let path = intent.path().to_path_buf();
        let snapshot = self.validate_intent(intent)?;
        let (_held, entry) = self.pinned_entry(&path, false)?;
        let (_held_trash, trash_entry) = self.pinned_entry(destination, true)?;
        self.recheck_intent_immediately_before_commit(intent)?;
        std::fs::rename(&entry, &trash_entry)
            .map_err(|error| MutationError::Io(format!("trash '{}': {error}", path.display())))?;
        self.finish_intent(intent, snapshot)
    }

    /// EFF-006 qualification fault hook: die for real after N committed
    /// mutations, with the journal still recording `prepared`.
    ///
    /// An in-process `Err` would only simulate the failure and still run the
    /// settlement path. The crash this atom is about kills the
    /// process BEFORE partial/complete settlement, so it must exit rather than
    /// unwind - destructors must not get a chance to settle the journal.
    ///
    /// Compiled only into `qualification` builds: a release build must not exit because an
    /// environment variable says so.
    #[cfg(not(all(feature = "host", feature = "qualification")))]
    fn eff006_qualification_fault(_committed: usize) {}

    #[cfg(all(feature = "host", feature = "qualification"))]
    fn eff006_qualification_fault(committed: usize) {
        if let Ok(spec) = std::env::var(rightkit_agent_config::env_name("QUAL_EFF006_FAULT")) {
            if let Some(threshold) = spec.strip_prefix("after_commits:") {
                if threshold.trim().parse::<usize>() == Ok(committed) {
                    std::process::exit(88);
                }
            }
        }
    }

    /// Execute a prepared multi-path mutation set under one deterministic lock
    /// set. The protocol is prepare -> revision recheck -> durable intent
    /// journal -> sequential commit. Filesystem-global atomicity is explicitly
    /// not claimed: any interruption returns an exact receipt containing every
    /// committed/not-attempted entry and the observed final state of every
    /// touched path.
    pub fn write_batch_with_receipts(
        &self,
        workspace_root: &Path,
        entries: Vec<MutationBatchEntry>,
    ) -> Result<BatchMutationReceipt, BatchMutationFailure> {
        let journal_id = self.next_batch_journal_id();
        if entries.is_empty() {
            return Err(BatchMutationFailure {
                receipt: BatchMutationReceipt {
                    journal_id,
                    complete: false,
                    failure: Some("batch requires at least one mutation".to_string()),
                    entries: Vec::new(),
                    final_state: Vec::new(),
                    compensation_attempted: false,
                },
            });
        }
        let mut lock_paths = entries
            .iter()
            .flat_map(MutationBatchEntry::lock_paths)
            .collect::<Vec<_>>();
        lock_paths.sort();
        lock_paths.dedup();

        let outer = self.with_locked_paths_typed(&lock_paths, || {
            Ok(self.execute_batch_locked(workspace_root, &journal_id, &entries, &lock_paths))
        });
        match outer {
            Ok(result) => result,
            Err(error) => Err(BatchMutationFailure {
                receipt: self.batch_receipt_before_commit(
                    journal_id,
                    &entries,
                    &lock_paths,
                    error.to_string(),
                ),
            }),
        }
    }

    fn execute_batch_locked(
        &self,
        workspace_root: &Path,
        journal_id: &str,
        entries: &[MutationBatchEntry],
        lock_paths: &[PathBuf],
    ) -> Result<BatchMutationReceipt, BatchMutationFailure> {
        // Prepare: validate the complete set only after every canonical path
        // lock has been acquired. No ordinary target has mutated yet.
        for entry in entries {
            if let Err(error) = self.validate_batch_entry(entry) {
                return Err(BatchMutationFailure {
                    receipt: self.batch_receipt_before_commit(
                        journal_id.to_string(),
                        entries,
                        lock_paths,
                        format!("batch prepare conflict: {error}"),
                    ),
                });
            }
        }
        // Explicit second revision pass before the intent record becomes
        // commit-authoritative. Individual commits still recheck immediately
        // before their target mutation (EFF-005).
        for entry in entries {
            if let Err(error) = self.validate_batch_entry(entry) {
                return Err(BatchMutationFailure {
                    receipt: self.batch_receipt_before_commit(
                        journal_id.to_string(),
                        entries,
                        lock_paths,
                        format!("batch revision recheck conflict: {error}"),
                    ),
                });
            }
        }

        if let Err(error) =
            self.persist_batch_journal(workspace_root, journal_id, "prepared", entries, None)
        {
            return Err(BatchMutationFailure {
                receipt: self.batch_receipt_before_commit(
                    journal_id.to_string(),
                    entries,
                    lock_paths,
                    format!("batch intent journal failed before commit: {error}"),
                ),
            });
        }

        let mut receipts = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| BatchEntryReceipt {
                index,
                intent: entry.intent().kind(),
                outcome: BatchEntryOutcome::NotAttempted,
                mutation: None,
                error: None,
            })
            .collect::<Vec<_>>();
        let mut committed = 0usize;

        for (index, entry) in entries.iter().enumerate() {
            // EFF-006: real process death between a durable `prepared` journal
            // and its partial/complete settlement.
            Self::eff006_qualification_fault(committed);
            match self.commit_batch_entry_locked(entry, workspace_root) {
                Ok(mutation) => {
                    receipts[index].outcome = BatchEntryOutcome::Committed;
                    receipts[index].mutation = Some(mutation);
                    committed += 1;
                }
                Err(error) => {
                    receipts[index].outcome = BatchEntryOutcome::Failed;
                    receipts[index].error = Some(error.to_string());
                    let receipt = self.finish_partial_batch_receipt(
                        journal_id,
                        receipts,
                        lock_paths,
                        format!("batch commit {index} failed: {error}"),
                    );
                    let _ = self.persist_batch_journal(
                        workspace_root,
                        journal_id,
                        "partial",
                        entries,
                        Some(&receipt),
                    );
                    return Err(BatchMutationFailure { receipt });
                }
            }
        }

        let receipt = BatchMutationReceipt {
            journal_id: journal_id.to_string(),
            complete: true,
            failure: None,
            entries: receipts,
            final_state: self.capture_batch_final_state(lock_paths),
            compensation_attempted: false,
        };
        if let Err(error) = self.persist_batch_journal(
            workspace_root,
            journal_id,
            "complete",
            entries,
            Some(&receipt),
        ) {
            let mut unsettled = receipt;
            unsettled.failure = Some(format!(
                "all intended mutations committed but journal settlement failed: {error}"
            ));
            return Err(BatchMutationFailure { receipt: unsettled });
        }
        // The receipt is returned to the caller, so a settled batch keeps no journal file.
        let _ = std::fs::remove_file(
            workspace_root
                .join(rightkit_agent_config::state_dir_name())
                .join("mutation-journal")
                .join(format!("{journal_id}.json")),
        );
        Ok(receipt)
    }

    fn validate_batch_entry(&self, entry: &MutationBatchEntry) -> Result<(), MutationError> {
        if let MutationBatchEntry::Copy {
            source,
            expected_source,
            ..
        } = entry
        {
            self.assert_preimage(
                source,
                &ExpectedPreimage::Revision(expected_source.clone()),
                entry.intent().kind(),
            )?;
        }
        self.validate_intent(entry.intent()).map(|_| ())
    }

    fn commit_batch_entry_locked(
        &self,
        entry: &MutationBatchEntry,
        workspace_root: &Path,
    ) -> Result<MutationReceipt, MutationError> {
        match entry {
            MutationBatchEntry::Write { intent, bytes } => {
                self.apply_byte_intent_locked(intent, bytes)
            }
            MutationBatchEntry::CreateDirectory { intent } => {
                self.create_directory_intent_locked(intent)
            }
            MutationBatchEntry::Copy {
                source,
                expected_source,
                intent,
            } => self.copy_intent_locked(source, expected_source, intent, workspace_root),
            MutationBatchEntry::Move { intent } => self.move_intent_locked(intent),
            MutationBatchEntry::Delete { intent, recursive } => {
                self.delete_intent_locked(intent, *recursive)
            }
            MutationBatchEntry::Trash {
                intent,
                destination,
            } => self.trash_intent_locked(intent, destination),
        }
    }

    fn next_batch_journal_id(&self) -> String {
        let sequence = self.batch_sequence.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("{:x}-{:x}-{sequence:x}", std::process::id(), nanos)
    }

    fn persist_batch_journal(
        &self,
        workspace_root: &Path,
        journal_id: &str,
        phase: &str,
        entries: &[MutationBatchEntry],
        receipt: Option<&BatchMutationReceipt>,
    ) -> Result<(), MutationError> {
        let journal_dir = workspace_root
            .join(rightkit_agent_config::state_dir_name())
            .join("mutation-journal");
        std::fs::create_dir_all(&journal_dir).map_err(|error| {
            MutationError::Io(format!(
                "create mutation journal '{}': {error}",
                journal_dir.display()
            ))
        })?;
        let path = journal_dir.join(format!("{journal_id}.json"));
        let intents = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| entry.journal_value(index))
            .collect::<Vec<_>>();
        let payload = json!({
            "schema": 1,
            "journalId": journal_id,
            "phase": phase,
            "intents": intents,
            "receipt": receipt,
        });
        let encoded = serde_json::to_vec_pretty(&payload).map_err(|error| {
            MutationError::Io(format!(
                "serialize mutation journal '{journal_id}': {error}"
            ))
        })?;
        rightkit_fs::atomic_write(&path, &encoded)
            .map(|_| ())
            .map_err(|error| {
                MutationError::Io(format!(
                    "write mutation journal '{}': {error}",
                    path.display()
                ))
            })
    }

    fn batch_receipt_before_commit(
        &self,
        journal_id: String,
        entries: &[MutationBatchEntry],
        lock_paths: &[PathBuf],
        failure: String,
    ) -> BatchMutationReceipt {
        BatchMutationReceipt {
            journal_id,
            complete: false,
            failure: Some(failure),
            entries: entries
                .iter()
                .enumerate()
                .map(|(index, entry)| BatchEntryReceipt {
                    index,
                    intent: entry.intent().kind(),
                    outcome: BatchEntryOutcome::NotAttempted,
                    mutation: None,
                    error: None,
                })
                .collect(),
            final_state: self.capture_batch_final_state(lock_paths),
            compensation_attempted: false,
        }
    }

    fn finish_partial_batch_receipt(
        &self,
        journal_id: &str,
        entries: Vec<BatchEntryReceipt>,
        lock_paths: &[PathBuf],
        failure: String,
    ) -> BatchMutationReceipt {
        BatchMutationReceipt {
            journal_id: journal_id.to_string(),
            complete: false,
            failure: Some(failure),
            entries,
            final_state: self.capture_batch_final_state(lock_paths),
            compensation_attempted: false,
        }
    }

    fn capture_batch_final_state(&self, lock_paths: &[PathBuf]) -> Vec<BatchPathState> {
        lock_paths
            .iter()
            .map(|path| match self.observe_preimage(path) {
                Ok(state) => BatchPathState {
                    path: path.clone(),
                    state: Some(state),
                    observation_error: None,
                },
                Err(error) => BatchPathState {
                    path: path.clone(),
                    state: None,
                    observation_error: Some(error.to_string()),
                },
            })
            .collect()
    }

    /// Execute one privileged whole-workspace restore while excluding every
    /// ordinary mutation that uses this FileService. Validation may happen
    /// before this call, but the privileged filesystem commit must live inside
    /// the closure. The receipt always records provenance plus before/after
    /// generation and workspace-content revision.
    pub fn with_exclusive_workspace_restore<T>(
        &self,
        workspace_root: &Path,
        provenance: WorkspaceRestoreProvenance,
        operation: impl FnOnce() -> Result<T, String>,
    ) -> Result<(T, WorkspaceRestoreReceipt), WorkspaceRestoreFailure> {
        let guard = match canonical_workspace_gate().write() {
            Ok(guard) => guard,
            Err(_) => {
                let state = self.workspace_generation_revision(workspace_root);
                return Err(WorkspaceRestoreFailure {
                    receipt: WorkspaceRestoreReceipt {
                        provenance,
                        succeeded: false,
                        failure: Some(
                            "exclusive workspace mutation lease is unavailable; retry restore"
                                .to_string(),
                        ),
                        before: state.clone(),
                        after: state,
                    },
                });
            }
        };
        let before = self.workspace_generation_revision(workspace_root);
        if let Some(error) = before.observation_error.clone() {
            drop(guard);
            return Err(WorkspaceRestoreFailure {
                receipt: WorkspaceRestoreReceipt {
                    provenance,
                    succeeded: false,
                    failure: Some(format!(
                        "refusing privileged restore without before-workspace revision: {error}"
                    )),
                    before: before.clone(),
                    after: before,
                },
            });
        }

        let outcome = operation();
        canonical_workspace_generation().fetch_add(1, Ordering::AcqRel);
        let after = self.workspace_generation_revision(workspace_root);
        drop(guard);

        match outcome {
            Ok(value) if after.observation_error.is_none() => {
                let receipt = WorkspaceRestoreReceipt {
                    provenance,
                    succeeded: true,
                    failure: None,
                    before,
                    after,
                };
                Ok((value, receipt))
            }
            Ok(_) => Err(WorkspaceRestoreFailure {
                receipt: WorkspaceRestoreReceipt {
                    provenance,
                    succeeded: true,
                    failure: Some(format!(
                        "restore committed but after-workspace revision could not be observed: {}",
                        after
                            .observation_error
                            .as_deref()
                            .unwrap_or("unknown observation failure")
                    )),
                    before,
                    after,
                },
            }),
            Err(error) => Err(WorkspaceRestoreFailure {
                receipt: WorkspaceRestoreReceipt {
                    provenance,
                    succeeded: false,
                    failure: Some(error),
                    before,
                    after,
                },
            }),
        }
    }

    pub fn workspace_generation_revision(
        &self,
        workspace_root: &Path,
    ) -> WorkspaceGenerationRevision {
        let generation = canonical_workspace_generation().load(Ordering::Acquire);
        match workspace_content_revision(workspace_root) {
            Ok(revision) => WorkspaceGenerationRevision {
                generation,
                revision: Some(revision),
                observation_error: None,
            },
            Err(error) => WorkspaceGenerationRevision {
                generation,
                revision: None,
                observation_error: Some(error),
            },
        }
    }

    fn path_lock(&self, path: &Path) -> Result<Arc<Mutex<()>>, String> {
        let key = mutation_lock_identity(path);
        let mut locks = canonical_path_locks()
            .lock()
            .map_err(|_| "file mutation lock table is unavailable".to_string())?;
        if let Some(existing) = locks.get(&key).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        // Entries whose lock has been dropped go here, so the table tracks live locks only.
        locks.retain(|_, weak| weak.strong_count() > 0);
        let lock = Arc::new(Mutex::new(()));
        locks.insert(key, Arc::downgrade(&lock));
        Ok(lock)
    }

    fn with_locked_paths_typed<T>(
        &self,
        paths: &[PathBuf],
        operation: impl FnOnce() -> Result<T, MutationError>,
    ) -> Result<T, MutationError> {
        let _workspace_guard = canonical_workspace_gate().read().map_err(|_| {
            MutationError::Io(
                "workspace mutation lease is unavailable; retry the operation".to_string(),
            )
        })?;
        let mut ordered = paths.to_vec();
        ordered.sort();
        ordered.dedup();
        let locks = ordered
            .iter()
            .map(|path| self.path_lock(path).map_err(MutationError::Io))
            .collect::<Result<Vec<_>, _>>()?;
        let mut guards = Vec::with_capacity(locks.len());
        for lock in &locks {
            guards.push(lock.lock().map_err(|_| {
                MutationError::Io(
                    "file mutation lock is unavailable; retry the operation".to_string(),
                )
            })?);
        }
        operation()
    }

    fn expected_revision_from_receipt(
        &self,
        path: &Path,
        hashline_validated: bool,
        observed: Option<&FileRevision>,
    ) -> Result<FileRevision, MutationError> {
        let discipline = crate::tool_options::edit_read_discipline();
        let receipt = self
            .receipts
            .lock()
            .map_err(|_| {
                MutationError::Io("file receipt ledger is unavailable; re-read file".to_string())
            })?
            .get(path)
            .cloned();
        let Some(expected) = receipt else {
            if !discipline {
                return Err(MutationError::InvalidIntent(format!(
                    "Refusing mutation of '{}': read the complete current file first, then retry.",
                    path.display()
                )));
            }
            // No read receipt. An anchored edit (an exact old_string match, or a HashLine anchor,
            // found in the file as the caller read it) proves the caller knows the text of the
            // span it changes, however it came to know it. The write is bound to the revision
            // observed before that content was read, so a change in between is a conflict. A
            // whole-file overwrite carries no anchor and is still refused.
            if hashline_validated {
                if let Some(observed) = observed {
                    return Ok(observed.clone());
                }
            }
            return Err(MutationError::InvalidIntent(format!(
                "Refusing mutation of '{}': read the complete current file with read_file first, then retry (a file shown by the shell or by search does not count for a whole-file write or an inexact edit). A file over 2000 lines or 128 KB is read in ranges: read_file with offset 1 and limit 2000, then offset 2001, and so on to the end. Or edit with an exact old_string, which needs no read.",
                path.display()
            )));
        };
        if !expected.complete && !hashline_validated {
            // Reading again cannot help here, so the refusal must not ask for it.
            if let Some(line) = crate::path_access::first_cut_line(path) {
                return Err(MutationError::InvalidIntent(crate::path_access::read_advice(format!(
                    "Refusing mutation of '{}': line {line} is longer than 2,000 characters, so read_file can never show this file whole. Edit it with an exact old_string, or use fresh HashLine anchors.",
                    path.display()
                ))));
            }
            if !discipline {
                return Err(MutationError::InvalidIntent(crate::path_access::read_advice(format!(
                    "Refusing mutation of '{}': current read was partial. Re-read full file or use fresh HashLine anchors.",
                    path.display()
                ))));
            }
            let covered = self
                .read_prefix
                .lock()
                .ok()
                .and_then(|prefixes| {
                    prefixes
                        .get(path)
                        .filter(|(seen, _)| *seen == expected.revision)
                        .map(|(_, lines)| *lines)
                })
                .unwrap_or(0);
            return Err(MutationError::InvalidIntent(crate::path_access::read_advice(format!(
                "Refusing mutation of '{}': the file has not been read completely. Call read_file with path '{}', offset {} and limit 2000 to read the next range (ranges from line 1 add up; a file over 2000 lines or 128 KB needs several), or use fresh HashLine anchors or an exact old_string.",
                path.display(),
                path.display(),
                covered + 1,
            ))));
        }
        Ok(expected.revision)
    }

    fn current_receipt_revision(&self, path: &Path) -> Result<FileRevision, String> {
        let expected = self
            .expected_revision_from_receipt(path, false, None)
            .map_err(|error| error.to_string())?;
        let current = revision(path)?;
        if current != expected {
            return Err(format!(
                "Conflict for '{}': file changed after read. Re-read it before retrying.",
                path.display()
            ));
        }
        Ok(expected)
    }

    fn require_current_receipt(&self, path: &Path) -> Result<(), String> {
        self.current_receipt_revision(path).map(|_| ())
    }

    fn validate_intent(&self, intent: &MutationIntent) -> Result<MutationSnapshot, MutationError> {
        match intent {
            MutationIntent::Create { path } => {
                self.assert_preimage(path, &ExpectedPreimage::Missing, intent.kind())?;
                Ok(MutationSnapshot {
                    before: None,
                    destination_before: None,
                })
            }
            MutationIntent::Replace { path, expected }
            | MutationIntent::Update { path, expected }
            | MutationIntent::Restore { path, expected } => {
                self.assert_preimage(
                    path,
                    &ExpectedPreimage::Revision(expected.clone()),
                    intent.kind(),
                )?;
                Ok(MutationSnapshot {
                    before: Some(expected.clone()),
                    destination_before: None,
                })
            }
            MutationIntent::Move {
                source,
                destination,
                expected_source,
                expected_destination,
            } => {
                self.assert_preimage(
                    source,
                    &ExpectedPreimage::Revision(expected_source.clone()),
                    MutationIntentKind::Move,
                )?;
                self.assert_preimage(destination, expected_destination, MutationIntentKind::Move)?;
                Ok(MutationSnapshot {
                    before: Some(expected_source.clone()),
                    destination_before: expected_destination.as_revision().cloned(),
                })
            }
            MutationIntent::Delete { path, expected } => {
                self.assert_preimage(
                    path,
                    &ExpectedPreimage::Revision(expected.clone()),
                    MutationIntentKind::Delete,
                )?;
                Ok(MutationSnapshot {
                    before: Some(expected.clone()),
                    destination_before: None,
                })
            }
        }
    }

    fn assert_preimage(
        &self,
        path: &Path,
        expected: &ExpectedPreimage,
        intent: MutationIntentKind,
    ) -> Result<(), MutationError> {
        let current = self.observe_preimage(path)?;
        if &current != expected {
            return Err(MutationError::Conflict(Box::new(MutationConflict {
                intent,
                path: path.to_path_buf(),
                expected: expected.clone(),
                current,
            })));
        }
        Ok(())
    }

    fn finish_intent(
        &self,
        intent: &MutationIntent,
        snapshot: MutationSnapshot,
    ) -> Result<MutationReceipt, MutationError> {
        self.finish_intent_with_warning(intent, snapshot, None)
    }

    fn finish_intent_with_warning(
        &self,
        intent: &MutationIntent,
        snapshot: MutationSnapshot,
        durability_warning: Option<String>,
    ) -> Result<MutationReceipt, MutationError> {
        let after_path = intent.destination().unwrap_or_else(|| intent.path());
        let after = match intent.kind() {
            MutationIntentKind::Delete => None,
            _ => match self.observe_preimage(after_path)? {
                ExpectedPreimage::Missing => None,
                ExpectedPreimage::Revision(revision) => Some(revision),
            },
        };
        let receipt = MutationReceipt {
            intent: intent.kind(),
            path: intent.path().to_path_buf(),
            destination: intent.destination().map(Path::to_path_buf),
            before: snapshot.before,
            destination_before: snapshot.destination_before,
            after,
            durability_warning,
        };
        self.mutation_receipts
            .lock()
            .map_err(|_| MutationError::Io("mutation receipt ledger is unavailable".to_string()))?
            .push(receipt.clone());
        self.receipts
            .lock()
            .map_err(|_| {
                MutationError::Io("file receipt ledger is unavailable after mutation".to_string())
            })?
            .remove(intent.path());
        if let Some(destination) = intent.destination() {
            self.receipts
                .lock()
                .map_err(|_| {
                    MutationError::Io(
                        "file receipt ledger is unavailable after mutation".to_string(),
                    )
                })?
                .remove(destination);
        }
        canonical_workspace_generation().fetch_add(1, Ordering::AcqRel);
        Ok(receipt)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileStat {
    path: String,
    kind: &'static str,
    size: u64,
    read_only: bool,
    modified_ns: Option<u128>,
    /// ENG-19: `Some(true)` when the file's head bytes look binary (or it
    /// exceeds [`BINARY_SNIFF_MAX_BYTES`] worth of sampling would be
    /// truncated by size caps elsewhere), `Some(false)` when it looks like
    /// text, `None` for non-file entries (directories/symlinks) where the
    /// question does not apply.
    is_binary: Option<bool>,
    /// ENG-19: `true` when the file is larger than [`LARGE_FILE_BYTES`] —
    /// callers should treat full-content reads/diffs as unsupported for
    /// this entry and fall back to a capped preview instead.
    oversized: bool,
}

/// Bytes sampled from the start of a file to decide whether it is binary.
/// Matches the sample window `revision()` already reads for fingerprinting,
/// so this sniff costs no extra I/O beyond what `stat` already touches when
/// paired with a version check.
const BINARY_SNIFF_SAMPLE_BYTES: usize = 8192;

/// Size threshold past which a file is flagged `oversized` for read/diff
/// purposes. 5 MiB comfortably covers source files while catching the
/// generated/binary artifacts (bundles, media, lockfile blobs) that should
/// route to a capped preview instead of a full diff.
pub const LARGE_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// EFF-006: what an orphaned journal entry's path looks like NOW.
///
/// A `prepared` journal proves only that the batch was about to start. It is
/// never evidence that zero mutations executed - the process may have died
/// after any number of commits. Recovery therefore reports observed state per
/// path and never infers "nothing happened" from the phase alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JournalEntryState {
    /// On-disk content still matches the recorded expected pre-image, so this
    /// mutation had not been applied when the process died.
    NotApplied,
    /// On-disk content differs from the recorded expected pre-image. Either
    /// this mutation landed, or an external writer changed the path. Both are
    /// reported the same way because they are genuinely indistinguishable
    /// after the fact; claiming otherwise would be a false guarantee.
    ChangedSincePrepare,
    /// The journal entry carried no expected pre-image to compare against
    /// (a create), so only presence/absence is observable.
    NoPreimageRecorded { exists: bool },
    /// The path could not be inspected.
    Indeterminate { reason: String },
}

/// Reconciliation of one journal that never reached partial/complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JournalReconciliation {
    pub journal_id: String,
    /// Phase recorded on disk, e.g. `prepared` for an interrupted batch.
    pub phase: String,
    pub entries: Vec<JournalEntryReconciliation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JournalEntryReconciliation {
    pub index: usize,
    pub path: PathBuf,
    pub state: JournalEntryState,
}

impl JournalReconciliation {
    /// True when at least one journaled path changed since prepare, i.e. the
    /// batch was genuinely partially applied.
    pub fn observed_partial_application(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.state, JournalEntryState::ChangedSincePrepare))
    }
}

/// Scan the workspace's mutation journal for batches that never settled and
/// report the exact resulting state of every path they intended to touch.
///
/// Nothing here repairs or replays: a partially applied non-idempotent batch
/// must not be blindly re-run. This surfaces truth for a caller to act on.
pub fn recover_mutation_journals(
    workspace_root: &Path,
) -> Result<Vec<JournalReconciliation>, String> {
    let journal_dir = workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("mutation-journal");
    let entries = match std::fs::read_dir(&journal_dir) {
        Ok(entries) => entries,
        // No journal directory means no interrupted batches.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "read mutation journal '{}': {error}",
                journal_dir.display()
            ))
        }
    };

    let mut reconciliations = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) => {
                return Err(format!("read journal '{}': {error}", path.display()));
            }
        };
        let document: Value = match serde_json::from_str(&raw) {
            Ok(document) => document,
            Err(error) => {
                return Err(format!("parse journal '{}': {error}", path.display()));
            }
        };
        let phase = document
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        // `partial` and `complete` already carry an exact receipt; only an
        // unsettled journal needs reconstructing from the filesystem.
        if phase != "prepared" {
            continue;
        }
        let journal_id = document
            .get("journalId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let mut reconciled = Vec::new();
        for intent_value in document
            .get("intents")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let index = intent_value
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or_default() as usize;
            let intent = intent_value.get("intent").cloned().unwrap_or(Value::Null);
            let target = intent
                .get("path")
                .or_else(|| intent.get("source"))
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let Some(target) = target else {
                continue;
            };
            let expected_digest = intent
                .get("expected")
                .or_else(|| intent.get("expected_source"))
                .and_then(|expected| {
                    expected.get("content_digest").or_else(|| {
                        expected
                            .get("revision")
                            .and_then(|r| r.get("content_digest"))
                    })
                })
                .and_then(Value::as_array)
                .map(|bytes| {
                    bytes
                        .iter()
                        .filter_map(Value::as_u64)
                        .map(|byte| byte as u8)
                        .collect::<Vec<u8>>()
                });

            let state = match expected_digest {
                Some(expected) if expected.len() == 32 => match revision(&target) {
                    Ok(current) => {
                        if current.content_digest.as_slice() == expected.as_slice() {
                            JournalEntryState::NotApplied
                        } else {
                            JournalEntryState::ChangedSincePrepare
                        }
                    }
                    // Recorded as present at prepare time, absent now: it changed.
                    Err(_) if !target.exists() => JournalEntryState::ChangedSincePrepare,
                    Err(reason) => JournalEntryState::Indeterminate { reason },
                },
                _ => JournalEntryState::NoPreimageRecorded {
                    exists: target.exists(),
                },
            };
            reconciled.push(JournalEntryReconciliation {
                index,
                path: target,
                state,
            });
        }
        reconciled.sort_by_key(|entry| entry.index);
        reconciliations.push(JournalReconciliation {
            journal_id,
            phase,
            entries: reconciled,
        });
    }
    reconciliations.sort_by(|a, b| a.journal_id.cmp(&b.journal_id));
    Ok(reconciliations)
}

/// Sniff whether `bytes` looks binary: a NUL byte anywhere in the sample, or
/// a high proportion of non-printable, non-whitespace control bytes, is
/// treated as binary. This is the same class of heuristic Git and most
/// editors use (NUL-byte presence is the primary signal); it deliberately
/// stays conservative rather than fully decoding as UTF-8, since tools call
/// this on a small head sample, not the whole file.
pub fn sniff_binary(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if bytes.contains(&0) {
        return true;
    }
    let control_count = bytes
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t'))
        .count();
    // More than ~3% control bytes outside common whitespace is a strong
    // binary signal for a text-editing tool's purposes.
    control_count * 100 > bytes.len() * 3
}

/// Read up to [`BINARY_SNIFF_SAMPLE_BYTES`] from the start of `path` and
/// classify it via [`sniff_binary`]. Returns `Ok(None)` for anything that
/// isn't a plain, readable file (directories, unreadable entries) — callers
/// should treat that as "not applicable", not "confirmed text".
fn sniff_binary_file(path: &Path) -> Option<bool> {
    let mut file = File::open(path).ok()?;
    let mut sample = vec![0_u8; BINARY_SNIFF_SAMPLE_BYTES];
    let read = file.read(&mut sample).ok()?;
    Some(sniff_binary(&sample[..read]))
}

/// Execute one authorized file operation. Capture any removal notes after
/// preflight and apply them to the result only when the mutation succeeded.
pub fn execute_one<N: FnOnce(&mut String, &Path)>(
    operation: &FileOperation,
    ctx: &ToolContext,
    prepare_removal: impl FnOnce(&Path) -> N,
) -> Result<(String, Vec<WorkspaceMutation>), String> {
    preflight(operation, ctx)?;
    let raw = operation.path.as_deref().expect("preflight requires path");
    let path = crate::path_access::resolve_in_workspace(raw, &ctx.workspace_root)?;
    match operation.operation.as_str() {
        "stat" => {
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|error| format!("stat '{}': {error}", path.display()))?;
            let stat = file_stat(&path, &metadata);
            Ok((serde_json::to_string(&stat).unwrap_or_default(), Vec::new()))
        }
        "mkdir" => {
            ctx.file_service
                .create_directory_with_intent(MutationIntent::create(&path))
                .map_err(|error| error.to_string())?;
            Ok((
                format!("Created directory '{}'.", path.display()),
                vec![WorkspaceMutation {
                    path,
                    kind: WorkspaceMutationKind::Created,
                    previous_content: None,
                }],
            ))
        }
        "copy" | "move" => copy_or_move(operation, path, ctx),
        "trash" | "delete" => {
            let annotate = prepare_removal(&path);
            let note_path = path.clone();
            let (mut message, mutations) = if operation.operation == "trash" {
                trash_path(path, ctx)
            } else {
                delete_path(path, operation.recursive, ctx)
            }?;
            annotate(&mut message, &note_path);
            Ok((message, mutations))
        }
        _ => Err(format!(
            "Unknown filesystem operation '{}'.",
            operation.operation
        )),
    }
}

fn check_policy(class: CapabilityClass, path: &Path, ctx: &ToolContext) -> Result<(), String> {
    let access = if class == CapabilityClass::ReadFile {
        crate::path_access::PathAccess::Read
    } else {
        crate::path_access::PathAccess::Write
    };
    crate::path_access::enforce_path_deny(ctx, path, access)?;
    if class != CapabilityClass::ReadFile {
        crate::durable_write::require_path_authorization(path, ctx)?;
    }
    let policy_path = crate::path_access::policy_target_path(path, &ctx.workspace_root);
    let verdict = PermissionEngine::new().evaluate(
        class,
        ctx.permission_mode,
        ctx.workspace_trust,
        Some(&policy_path),
        matches!(class, CapabilityClass::Destructive),
    );
    match verdict.decision {
        PermissionDecision::Allow => Ok(()),
        PermissionDecision::Ask => Err(format!(
            "Operation requires approval: {} (policy: {})",
            verdict.reason, verdict.policy_source
        )),
        PermissionDecision::Deny => Err(format!(
            "Permission denied: {} (policy: {})",
            verdict.reason, verdict.policy_source
        )),
    }
}

fn reject_symlink(path: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(format!(
            "Refusing lifecycle mutation through symlink '{}'.",
            path.display()
        ));
    }
    Ok(())
}

/// Publish `from` at `to`, replacing what is there, through RightKit: `publish_dir` for a directory
/// (old tree kept until the new one is in place, restored on failure), `publish_file` for a file
/// (one atomic replace). A failure before the replace leaves `to` as it was, so no local backup is
/// needed; a destination of the other kind (file over directory or the reverse) is refused, never
/// replaced.
///
/// A failure AFTER the replace (`FsError::target_replaced()`: the parent directory sync or the
/// displaced old tree's removal) is a committed mutation: it returns `Ok(Some(message))` so the
/// caller finishes the intent and reports the durability problem separately.
fn publish_replacing(from: &Path, to: &Path) -> Result<Option<String>, String> {
    let is_dir = std::fs::symlink_metadata(from)
        .map(|meta| meta.is_dir())
        .unwrap_or(false);
    let published = if is_dir {
        rightkit_fs::publish_dir(from, to).map(|_| ())
    } else {
        rightkit_fs::publish_file(from, to)
    };
    match published {
        Ok(()) => Ok(None),
        Err(error) if error.target_replaced() => Ok(Some(error.to_string())),
        Err(error) => Err(error.to_string()),
    }
}

/// Undo keeps a replaced file's text only when it is UTF-8 and at most 8 MiB.
const MAX_PREVIOUS_DESTINATION_BYTES: u64 = 8 * 1024 * 1024;

fn read_previous_destination(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut content = String::new();
    file.take(MAX_PREVIOUS_DESTINATION_BYTES + 1)
        .read_to_string(&mut content)
        .ok()?;
    ((content.len() as u64) <= MAX_PREVIOUS_DESTINATION_BYTES).then_some(content)
}

fn undo_note(replaced_unrecorded: bool) -> &'static str {
    if replaced_unrecorded {
        " Undo cannot restore the replaced destination: it is not UTF-8 or is over 8 MiB."
    } else {
        ""
    }
}

/// A separate sentence for a committed mutation whose durability step failed.
fn durability_note(receipt: &MutationReceipt) -> String {
    receipt
        .durability_warning
        .as_ref()
        .map(|warning| format!(" Committed, but a durability step failed: {warning}."))
        .unwrap_or_default()
}

fn mutation_sibling(destination: &Path, label: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    destination.with_file_name(format!(
        "{}-{label}-{}-{nonce}",
        rightkit_agent_config::state_dir_name(),
        std::process::id()
    ))
}

fn trash_path(
    path: PathBuf,
    ctx: &ToolContext,
) -> Result<(String, Vec<WorkspaceMutation>), String> {
    if !path.exists() {
        return Err(format!("Path '{}' does not exist.", path.display()));
    }
    reject_symlink(&path)?;
    let expected = match ctx
        .file_service
        .observe_preimage(&path)
        .map_err(|error| error.to_string())?
    {
        ExpectedPreimage::Revision(revision) => revision,
        ExpectedPreimage::Missing => {
            return Err(format!(
                "Path '{}' disappeared before trash.",
                path.display()
            ))
        }
    };
    let trash_root = ctx
        .workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("trash");
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("item");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let destination = trash_root.join(format!("{nonce}-{}-{name}", std::process::id()));
    crate::path_access::enforce_path_deny(
        ctx,
        &destination,
        crate::path_access::PathAccess::Write,
    )?;
    ctx.file_service
        .trash_with_intent(MutationIntent::delete(&path, expected), &destination)
        .map_err(|error| error.to_string())?;
    Ok((
        json!({"trashed": path, "trashPath": destination}).to_string(),
        vec![WorkspaceMutation {
            path,
            kind: WorkspaceMutationKind::Deleted,
            previous_content: None,
        }],
    ))
}

fn delete_path(
    path: PathBuf,
    recursive: bool,
    ctx: &ToolContext,
) -> Result<(String, Vec<WorkspaceMutation>), String> {
    if !path.exists() {
        return Err(format!("Path '{}' does not exist.", path.display()));
    }
    reject_symlink(&path)?;
    let expected = match ctx
        .file_service
        .observe_preimage(&path)
        .map_err(|error| error.to_string())?
    {
        ExpectedPreimage::Revision(revision) => revision,
        ExpectedPreimage::Missing => {
            return Err(format!(
                "Path '{}' disappeared before delete.",
                path.display()
            ))
        }
    };
    ctx.file_service
        .delete_with_intent(MutationIntent::delete(&path, expected), recursive)
        .map_err(|error| error.to_string())?;
    Ok((
        format!("Deleted '{}'.", path.display()),
        vec![WorkspaceMutation {
            path,
            kind: WorkspaceMutationKind::Deleted,
            previous_content: None,
        }],
    ))
}

fn remove_existing(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
    .map_err(|error| format!("remove existing '{}': {error}", path.display()))
}

fn file_stat(path: &Path, metadata: &Metadata) -> FileStat {
    let kind = if metadata.file_type().is_symlink() {
        "symlink"
    } else if metadata.is_dir() {
        "directory"
    } else if metadata.is_file() {
        "file"
    } else {
        "other"
    };
    let is_binary = (kind == "file").then(|| sniff_binary_file(path)).flatten();
    FileStat {
        path: path.display().to_string(),
        kind,
        size: metadata.len(),
        read_only: metadata.permissions().readonly(),
        modified_ns: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos()),
        is_binary,
        oversized: metadata.len() > LARGE_FILE_BYTES,
    }
}

fn mutation_lock_identity(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map(|canonical| canonical.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

fn workspace_content_revision(workspace_root: &Path) -> Result<u64, String> {
    let metadata = std::fs::symlink_metadata(workspace_root)
        .map_err(|error| format!("inspect workspace '{}': {error}", workspace_root.display()))?;
    if !metadata.is_dir() {
        return Err(format!(
            "workspace '{}' is not a directory",
            workspace_root.display()
        ));
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_workspace_revision_dir(workspace_root, workspace_root, &mut hasher)?;
    Ok(hasher.finish())
}

fn hash_workspace_revision_dir(
    workspace_root: &Path,
    directory: &Path,
    hasher: &mut std::collections::hash_map::DefaultHasher,
) -> Result<(), String> {
    let mut entries = std::fs::read_dir(directory)
        .map_err(|error| {
            format!(
                "read workspace directory '{}': {error}",
                directory.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("read workspace entry in '{}': {error}", directory.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let relative = path.strip_prefix(workspace_root).unwrap_or(&path);
        if relative.components().count() == 1
            && (entry.file_name() == ".git"
                || entry.file_name().to_str() == Some(rightkit_agent_config::state_dir_name()))
        {
            continue;
        }
        relative.to_string_lossy().replace('\\', "/").hash(hasher);
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| format!("inspect workspace entry '{}': {error}", path.display()))?;
        metadata.file_type().is_file().hash(hasher);
        metadata.file_type().is_dir().hash(hasher);
        metadata.file_type().is_symlink().hash(hasher);
        if metadata.file_type().is_symlink() {
            std::fs::read_link(&path)
                .map_err(|error| format!("read workspace symlink '{}': {error}", path.display()))?
                .hash(hasher);
        } else if metadata.is_dir() {
            hash_workspace_revision_dir(workspace_root, &path, hasher)?;
        } else if metadata.is_file() {
            metadata.len().hash(hasher);
            let mut file = File::open(&path)
                .map_err(|error| format!("open workspace file '{}': {error}", path.display()))?;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let read = file.read(&mut buffer).map_err(|error| {
                    format!("read workspace file '{}': {error}", path.display())
                })?;
                if read == 0 {
                    break;
                }
                buffer[..read].hash(hasher);
            }
        }
    }
    Ok(())
}

fn file_revision_from_observed(
    path: &Path,
    observed: &crate::observed_version::ObservedVersion,
) -> FileRevision {
    FileRevision {
        identity: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
        size: observed.size,
        modified_ns: observed.modified_ns,
        fast_hash: observed.fast_hash,
        // The observed version carries the digest captured when it was read;
        // recomputing here would read CURRENT content and always compare
        // equal, defeating the check.
        content_digest: observed.content_digest,
    }
}

fn hash_file_samples(
    path: &Path,
    metadata: &Metadata,
    hasher: &mut std::collections::hash_map::DefaultHasher,
) -> Result<(), String> {
    let mut file =
        File::open(path).map_err(|error| format!("open '{}': {error}", path.display()))?;
    let mut sample = [0_u8; 4096];
    let first = file
        .read(&mut sample)
        .map_err(|error| format!("read '{}': {error}", path.display()))?;
    metadata.len().hash(hasher);
    sample[..first].hash(hasher);
    if metadata.len() > sample.len() as u64 {
        file.seek(SeekFrom::End(-(sample.len() as i64)))
            .map_err(|error| format!("seek '{}': {error}", path.display()))?;
        let last = file
            .read(&mut sample)
            .map_err(|error| format!("read '{}': {error}", path.display()))?;
        sample[..last].hash(hasher);
    }
    Ok(())
}

fn hash_directory_tree(
    path: &Path,
    hasher: &mut std::collections::hash_map::DefaultHasher,
) -> Result<(), String> {
    let mut entries = std::fs::read_dir(path)
        .map_err(|error| format!("read directory '{}': {error}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("read directory entry in '{}': {error}", path.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        entry.file_name().hash(hasher);
        let entry_path = entry.path();
        let metadata = std::fs::symlink_metadata(&entry_path)
            .map_err(|error| format!("inspect '{}': {error}", entry_path.display()))?;
        metadata.len().hash(hasher);
        metadata.file_type().is_file().hash(hasher);
        metadata.file_type().is_dir().hash(hasher);
        metadata.file_type().is_symlink().hash(hasher);
        if metadata.file_type().is_symlink() {
            std::fs::read_link(&entry_path)
                .map_err(|error| format!("read symlink '{}': {error}", entry_path.display()))?
                .hash(hasher);
        } else if metadata.is_dir() {
            hash_directory_tree(&entry_path, hasher)?;
        } else if metadata.is_file() {
            hash_file_contents(&entry_path)?.hash(hasher);
        }
    }
    Ok(())
}

/// EFF-005: stream the whole file through SHA-256. This is the authoritative
/// preimage identity; nothing about a mutation decision may rely on sampling
/// alone.
fn hash_file_contents(path: &Path) -> Result<[u8; 32], String> {
    let mut file =
        File::open(path).map_err(|error| format!("open '{}': {error}", path.display()))?;
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("read '{}': {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize_bytes())
}

fn revision(path: &Path) -> Result<FileRevision, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("inspect '{}': {error}", path.display()))?;
    let modified_ns = metadata
        .modified()
        .map_err(|error| format!("read modification time for '{}': {error}", path.display()))?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            format!(
                "invalid modification time for '{}': {error}",
                path.display()
            )
        })?
        .as_nanos();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let content_digest = if metadata.is_file() {
        // Preserve the original FileRevision / ObservedVersion fingerprint
        // contract for ordinary files; directory support must not perturb it.
        hash_file_samples(path, &metadata, &mut hasher)?;
        // EFF-005: the authoritative identity reads EVERY byte, so a
        // same-size middle-of-file edit with a restored mtime cannot pass as
        // unchanged.
        hash_file_contents(path)?
    } else if metadata.is_dir() {
        "directory".hash(&mut hasher);
        hash_directory_tree(path, &mut hasher)?;
        let mut tree = std::collections::hash_map::DefaultHasher::new();
        hash_directory_tree(path, &mut tree)?;
        let mut digest = [0_u8; 32];
        digest[..8].copy_from_slice(&tree.finish().to_le_bytes());
        digest
    } else {
        metadata.len().hash(&mut hasher);
        let mut digest = [0_u8; 32];
        digest[..8].copy_from_slice(&metadata.len().to_le_bytes());
        digest
    };
    Ok(FileRevision {
        identity: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
        size: metadata.len(),
        modified_ns,
        fast_hash: hasher.finish(),
        content_digest,
    })
}

/// Observe a path's current authoritative revision.
///
/// Exposed so a consumer crate can construct a journal fixture with genuine
/// pre-images rather than fabricated ones.
pub fn observe_revision_for_tests(path: &Path) -> Result<FileRevision, String> {
    revision(path)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod seen_lines_tests {
    use super::*;

    #[test]
    fn seen_lines_move_with_an_edit_and_unseen_ones_stay_unseen() {
        let before = b"a\nb\nc\nd\ne\n";
        // Lines 2-3 were read and line 2 became two lines.
        let after = b"a\nB1\nB2\nc\nd\ne\n";
        assert_eq!(carried_spans(&[(1, 3)], before, after), vec![(1, 4)]);
        // The replaced line was never read, so its replacement is not licensed either.
        assert_eq!(carried_spans(&[(2, 3)], before, after), vec![(3, 4)]);
        assert_eq!(carried_spans(&[], before, before), Vec::new());
    }

    #[test]
    fn a_deletion_joins_what_was_seen_on_both_sides() {
        let carried = carried_spans(&[(0, 4)], b"a\nb\nc\nd\n", b"a\nd\n");
        assert_eq!(carried, vec![(0, 2)]);
    }

    #[test]
    fn seen_lines_belong_to_one_content() {
        let service = FileService::new();
        let path = Path::new("/w/a");
        service.record_seen_lines(path, [1; 32], 0, 5);
        service.record_seen_lines(path, [1; 32], 5, 9);
        assert!(service.has_seen_lines(path, &[1; 32], 2, 9));
        assert!(!service.has_seen_lines(path, &[1; 32], 2, 10));
        assert!(!service.has_seen_lines(path, &[2; 32], 2, 3));
        service.record_seen_lines(path, [2; 32], 0, 1);
        assert!(!service.has_seen_lines(path, &[1; 32], 2, 3));
    }

    #[test]
    fn after_a_compaction_only_lines_still_shown_are_seen() {
        let service = FileService::new();
        let (kept, gone) = (Path::new("/w/kept"), Path::new("/w/gone"));
        service.record_seen_lines(kept, [0xab; 32], 0, 9);
        service.record_seen_lines(gone, [0xcd; 32], 0, 9);
        service.keep_shown_lines([
            "<t source=\"tool:read_file\">\ntag ababab\n3\tlet a = 1;\n4\t}\n</t>",
            "src/a.rs:7-7 fn b tag ababab\n7\tfn b() {}",
            "1\ta table without a tag",
        ]);
        assert!(service.has_seen_lines(kept, &[0xab; 32], 2, 4));
        assert!(service.has_seen_lines(kept, &[0xab; 32], 6, 7));
        assert!(!service.has_seen_lines(kept, &[0xab; 32], 2, 5));
        assert!(!service.has_seen_lines(gone, &[0xcd; 32], 0, 1));
    }
}

#[cfg(test)]
mod eff006_crash_honesty_tests;
