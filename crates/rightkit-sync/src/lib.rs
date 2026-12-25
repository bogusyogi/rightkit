//! Brand-neutral cloud sync engine. See `API.md` for the adapter traits and
//! the record/conflict contract shared with the iOS CloudKit implementation.

#[cfg(feature = "cipher")]
pub mod adapter;
mod backoff;
#[cfg(feature = "cipher")]
pub mod cipher;
#[cfg(feature = "drive")]
pub mod drive;
pub mod duty_lease;
mod engine;
mod error;
#[cfg(feature = "cipher")]
pub mod families;
#[cfg(feature = "helper")]
pub mod helper;
#[cfg(feature = "history-recovery")]
pub mod history_recovery;
#[cfg(feature = "http")]
pub mod http;
mod ledger;
#[cfg(feature = "memory-rows")]
pub mod memory_rows;
mod record;
#[cfg(feature = "transcripts")]
pub mod recovery_marker;
#[cfg(all(feature = "cipher", feature = "drive"))]
pub mod runtime;
mod schedule;
#[cfg(any(feature = "drive", feature = "http"))]
pub mod scope;
mod storage;
mod swift_observer;
mod traits;
#[cfg(feature = "transcript-host")]
pub mod transcript_host;
#[cfg(feature = "transcripts")]
pub mod transcripts;
#[cfg(feature = "vault")]
pub mod vault;
pub mod wire;
mod zone_copy;

pub use backoff::BackoffPolicy;
pub use engine::{
    ConsentChoice, PassOutcome, PassReport, SyncConfig, SyncEngine, SyncEngineBuilder, SyncMetrics,
    SyncStatus,
};
pub use error::{SyncError, SyncResult};
pub use ledger::{ConsentRequest, Ledger, LedgerStore, RemoteVersion};
pub use record::{field, read_tombstone, write_tombstone, FieldValue, RawRecord};
#[cfg(feature = "transcripts")]
pub use recovery_marker::{RecoveryConsent, ReplayReceipt};
pub use schedule::{
    next_delay, should_continue, sync_once, work_outcome, SchedulePolicy, SyncBudget, SyncReport,
    WorkOutcome,
};
pub use storage::{FileStorage, LedgerStorage};
pub use traits::*;
pub use zone_copy::{copy_zone, ZoneCopy};

// Check branch only: selects this crate for a hosted run; never merged.
