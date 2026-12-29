//! Brand-neutral cloud sync engine. See `API.md` for the adapter traits and
//! the record/conflict contract shared with the iOS CloudKit implementation.

#[cfg(feature = "cipher")]
pub mod adapter;
#[cfg(feature = "archive")]
pub mod archive;
#[cfg(feature = "cipher")]
pub mod cipher;
#[cfg(feature = "drive")]
pub mod drive;
pub mod duty_lease;
#[cfg(feature = "cipher")]
pub mod families;
#[cfg(feature = "http")]
pub mod http;
#[cfg(feature = "memory-rows")]
pub mod memory_rows;
#[cfg(all(feature = "cipher", feature = "drive"))]
pub mod runtime;
#[cfg(any(feature = "drive", feature = "http"))]
pub mod scope;
#[cfg(feature = "vault")]
pub mod vault;

#[cfg(feature = "helper")]
pub use rightkit_sync_core::helper;
pub use rightkit_sync_core::traits::*;
pub use rightkit_sync_core::wire;
pub use rightkit_sync_core::{
    copy_zone, field, next_delay, read_tombstone, should_continue, sync_once, work_outcome,
    write_tombstone, BackoffPolicy, ConsentChoice, ConsentRequest, FieldValue, FileStorage, Ledger,
    LedgerStorage, LedgerStore, PassOutcome, PassReport, RawRecord, RemoteVersion, SchedulePolicy,
    SyncBudget, SyncConfig, SyncEngine, SyncEngineBuilder, SyncError, SyncMetrics, SyncReport,
    SyncResult, SyncStatus, WorkOutcome, ZoneCopy,
};

#[cfg(feature = "history-recovery")]
pub use rightkit_sync_transcripts::history_recovery;
#[cfg(feature = "transcripts")]
pub use rightkit_sync_transcripts::{recovery_marker, transcripts, RecoveryConsent, ReplayReceipt};
#[cfg(feature = "transcript-host")]
pub use rightkit_sync_transcripts::{swift_native_observer, transcript_host};

// The modules name the core's items as `crate::engine::X` and the like.
#[cfg(feature = "vault")]
use rightkit_sync_core::storage;
#[cfg(any(feature = "cipher", feature = "drive", feature = "http"))]
use rightkit_sync_core::{engine, error, record, traits};
