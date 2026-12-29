//! The transcript sync host: the consent switch and the account gate in front of the engine, the
//! engine's lifetime, the durable deletion outbox, the history adapter and the pass.
//!
//! Everything product-specific (names, file names, wording, timings) comes in through
//! [`TranscriptSyncConfig`]; the app's history store, clock and activity gate come in through
//! [`TranscriptHost`]; the backend comes in through [`SyncTransport`].

use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

use super::history::{scan_keys, HistoryLocalStore, LOCAL_WINDOW_ROWS};
use super::ledger_guard::{scope_of_head, Disk, LedgerGuard, ScopeState};
use super::outbox::{Outbox, MAX_OUTBOX_ENTRIES};
use super::remote_window::{RemoteWindow, WindowedBackend};
use super::scheduler::{Scheduler, SchedulerPolicy, PULL, PUSH};
use super::traits::{NativeObserver, Spawner, SyncTransport, TranscriptHost};
use crate::transcripts::{
    self as sync_core, ConsentScopeBinding, LegacyFiles, LocalVersions, StateFileNames,
    TranscriptMapper, TranscriptSyncProfile,
};
use crate::{
    AuthProvider, Backend, FileStorage, LedgerStorage, PassOutcome, PassReport, SyncConfig,
    SyncEngine, SyncEngineBuilder, SyncError, SyncObserver, SyncResult,
};

mod config;
mod consent;
mod deletion;
mod enable;
mod feed;
mod files;
mod lifecycle;
mod pass;
#[cfg(test)]
mod recovery_commit_tests;
mod status;
mod types;

pub use config::TranscriptSyncConfig;
use config::*;
use consent::*;
use feed::*;
use files::*;
pub(super) use files::{open_state_file, read_capped, replace_file_atomically, too_large};
pub(super) use types::PassTurn;
use types::*;
pub use types::{DeleteOutcome, DeletionBacklog, StatusReport, TranscriptSync};

/// The consent file is a fixed-field struct of a few dozen bytes; a larger file is not ours.
pub(super) const MAX_CONSENT_FILE_BYTES: u64 = 1024 * 1024;
/// The sync fence file is `{"v":2,"state":"revoked"|"enabled","epoch":<n>}`, a few dozen bytes
/// (a v1 file `{"v":1,"epoch":<n>}` reads as state revoked); one no-follow read capped at
/// 4 KiB. A larger file is not ours and reads as untrusted.
pub(super) const MAX_FENCE_FILE_BYTES: u64 = 4096;
/// Largest ledger file read or written. The ledger holds one remote version and one alias per
/// record (about 124 and 80 bytes), the tombstones (about 53 bytes) and the stashed records whose
/// local apply was deferred. 1,000,000 records are about 204 MB, so the cap leaves room for the
/// largest supported history and its tombstones. The engine holds the ledger in memory and writes
/// it whole on every change (see "Unproven" in HANDOFF.md for what that costs).
pub(in crate::transcript_host) const MAX_LEDGER_FILE_BYTES: u64 = 384 * 1024 * 1024;
/// Most elements across the ledger's collections (tombstones, pending tombstones, remote
/// versions, aliases, pending uploads, stashed records, flags, withheld ids, extras). Every
/// element the engine writes is at least 38 bytes (a quoted 36-character id), so a ledger the
/// engine wrote within the byte cap is never over this count (384 MiB / 38 B is about 10.59
/// million); the element cap only stops a foreign file made of very small elements.
pub(super) const MAX_LEDGER_ENTRIES: usize = 10_600_000;
/// Largest legacy acknowledgement file read, only to learn its scope.
pub(super) const MAX_LEGACY_ACKS_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Upper bound `TranscriptSyncConfig::max_history_rows` may have: the largest history the earlier
/// HeardRight code supported. History is not loaded whole: it is walked in windows of keys and
/// read by id in windows of rows (`history.rs`); this bound is the size of the key index one pass
/// keeps (about 150 bytes per row, estimated, not measured), so a history above the host's limit
/// fails the operation that walks it and nothing is deleted.
pub(super) const MAX_HISTORY_ROWS_LIMIT: usize = 1_000_000;
/// Largest local version book read (about 146 bytes per entry; 1,100,000 entries are about
/// 160 MB).
pub(super) const MAX_VERSIONS_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Most entries the version book may hold when it is read. The book keeps an entry per history
/// row, and rows are capped at `MAX_HISTORY_ROWS_LIMIT`; the rest is slack for ids of rows
/// deleted since the book was last pruned.
pub(super) const MAX_VERSIONS_ENTRIES: usize = 1_100_000;
/// Most deletions one pass hands to the engine (one ledger write for all of them). The rest stay
/// in the outbox and the pass asks for another one. It also bounds the tombstones the engine
/// holds to write: a pass hands over no more than this many minus what is still pending.
pub(super) const MAX_DRAIN_PER_PASS: usize = 20_000;
/// Most items one pass keeps in memory to upload (`SyncEngineBuilder::max_uploads_per_pass`,
/// crate patch 0006); the rest are left for the next pass.
pub(super) const MAX_UPLOADS_PER_PASS: usize = 5_000;
/// How long `TranscriptSync::status` waits for the account check before it reports
/// `NotConfirmed("check_timed_out")`. The blocking call itself ends when the helper answers or
/// its request timeout passes; it holds no lock the pass needs.
pub(super) const STATUS_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// Most consecutive passes that each left work over (feed cut, uploads left, or deletions
/// continuing) and were rescheduled immediately, whatever cursors they ended on and whatever they
/// applied. At this count the immediate reschedule stops and one `FEED_BACKOFF_BASE_SECS` wait is
/// taken (`StatusReport::Paused`), so a cycle longer than `FEED_RECENT_CURSORS` with positive
/// counts cannot spin. Independent of the cursor record and of `halt_streak`.
pub(super) const FEED_MAX_IMMEDIATE_PARTIAL_PASSES: u32 = 16;
/// Pass-ending cursors remembered per process (as 64-bit digests) to spot a cycle across passes.
pub(super) const FEED_RECENT_CURSORS: usize = 64;
/// Consecutive cut passes without real progress (a never-seen cursor AND at least one record
/// applied) after which the immediate reschedule stops.
pub(super) const FEED_MAX_CUT_PASSES_WITHOUT_PROGRESS: u32 = 4;
/// Backoff after a halted pass: 60 s doubling per consecutive halt, clamped to 3,600 s.
pub(super) const FEED_BACKOFF_BASE_SECS: u64 = 60;
pub(super) const FEED_BACKOFF_MAX_SECS: u64 = 3_600;
