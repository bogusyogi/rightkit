//! The core of `rightkit-sync`: the engine, its record, ledger and adapter types, the schedule and
//! the helper-process backend. Hosts depend on `rightkit-sync`, which re-exports all of it.

pub mod backoff;
pub mod engine;
pub mod error;
#[cfg(feature = "helper")]
pub mod helper;
pub mod ledger;
pub mod record;
pub mod schedule;
pub mod storage;
pub mod traits;
pub mod wire;
pub mod zone_copy;

pub use backoff::BackoffPolicy;
pub use engine::{
    ConsentChoice, PassOutcome, PassReport, SyncConfig, SyncEngine, SyncEngineBuilder, SyncMetrics,
    SyncStatus,
};
pub use error::{SyncError, SyncResult};
pub use ledger::{ConsentRequest, Ledger, LedgerStore, RemoteVersion};
pub use record::{field, read_tombstone, write_tombstone, FieldValue, RawRecord};
pub use schedule::{
    next_delay, should_continue, sync_once, work_outcome, SchedulePolicy, SyncBudget, SyncReport,
    WorkOutcome,
};
pub use storage::{FileStorage, LedgerStorage};
pub use traits::*;
pub use zone_copy::{copy_zone, ZoneCopy};
