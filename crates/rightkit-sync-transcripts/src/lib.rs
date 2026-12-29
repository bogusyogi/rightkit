//! Transcript sync for `rightkit-sync`: the transcript records and migration, the recovery marker,
//! the encrypted-history recovery ledger and the running transcript host. Hosts depend on
//! `rightkit-sync`, which re-exports all of it behind its transcript features.

#[cfg(feature = "history-recovery")]
pub mod history_recovery;
pub mod recovery_marker;
mod swift_observer;
#[cfg(feature = "transcript-host")]
pub mod transcript_host;
pub mod transcripts;

pub use recovery_marker::{RecoveryConsent, ReplayReceipt};

// The modules name the engine's items as `crate::X`.
#[cfg(all(feature = "transcript-host", target_os = "macos"))]
use rightkit_sync_core::helper;
use rightkit_sync_core::{field, storage, FieldValue, ItemHeader, Ledger, RawRecord, RecordMapper};
#[cfg(feature = "transcript-host")]
use rightkit_sync_core::{
    ApplyOutcome, AuthProvider, Backend, ChangePage, FileStorage, LedgerStorage, LocalStore,
    PassOutcome, PassReport, RecordOutcome, SavePolicy, SyncConfig, SyncEngine, SyncEngineBuilder,
    SyncError, SyncObserver, SyncResult, UnreadableKey, UnreadableRecord,
};
