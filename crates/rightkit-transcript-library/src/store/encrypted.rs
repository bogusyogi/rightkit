//! Opening a delivery history in an encrypted database, with the rebuild, quarantine and rotation
//! rules a transcript history needs. The host supplies its key and its recovery ledger.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rightkit_db::encrypted_lifecycle::support::{lifecycle_error_text, open_store_checked};
use rightkit_db::encrypted_lifecycle::{
    EncryptedStoreConfig, Key, LegacyQuarantineJournal, LifecycleError, ProtectedKeyStore,
    QuarantineNotice, RebuildHooks, RebuildPolicy, RebuildReason, TransitionOptions,
};
use rightkit_db::{DbOptions, DurabilityProfile, JournalSelect, QuarantineStamp};

use super::{DeliveryHistoryStore, EventSink, KeyRotation, ManagedConnection};
use crate::history::HistoryError;

/// The database key, from the host's secure store.
#[derive(Clone, Copy)]
pub struct HistoryKey {
    pub store: fn() -> Result<Arc<dyn ProtectedKeyStore>, String>,
    /// Whether a key is stored; an error when the secure store could not be asked.
    pub is_stored: fn() -> Result<bool, String>,
    /// Make sure a key is stored.
    pub ensure: fn() -> Result<(), String>,
    pub mint: fn() -> Result<String, String>,
}

/// What happens to a database that no longer opens.
#[derive(Clone, Copy)]
pub struct HistoryQuarantine {
    /// The suffix of the set-aside files.
    pub suffix: fn(SystemTime) -> String,
    pub record: fn(&QuarantineNotice, Option<RebuildReason>) -> Result<(), String>,
    pub journal: fn() -> Arc<dyn LegacyQuarantineJournal>,
    /// Runs after a successful open, for example to ask for a restoring pull.
    pub after_open: fn(),
}

/// How an application opens its encrypted history.
#[derive(Clone, Copy)]
pub struct EncryptedHistory {
    pub key: HistoryKey,
    pub quarantine: HistoryQuarantine,
    /// How long an open or a rotation waits for another process.
    pub guard_wait: Duration,
    pub events: EventSink,
}

fn lifecycle_error(err: LifecycleError) -> HistoryError {
    HistoryError::new(lifecycle_error_text(
        &err,
        "credential store",
        "history database",
    ))
}

impl EncryptedHistory {
    fn config(
        &self,
        db_path: &Path,
        orphan_reason: Option<RebuildReason>,
    ) -> Result<EncryptedStoreConfig, HistoryError> {
        let key_store = (self.key.store)()
            .map_err(|err| HistoryError::new(format!("credential store: {err}")))?;
        let mut db = DbOptions::new(db_path);
        db.journal = JournalSelect::WalStrict;
        db.durability = DurabilityProfile::Normal;
        db.secure_delete = Some(true);
        let mint = self.key.mint;
        let rebuild = RebuildPolicy::new(move || mint().map(Key::new))
            .with_key_absent(true)
            .with_key_rejected(true)
            .with_quarantine_stamp(QuarantineStamp::Custom(self.quarantine.suffix));
        let record = self.quarantine.record;
        let hooks = RebuildHooks::new()
            .with_quarantine_notice(move |notice| record(notice, orphan_reason))
            .with_orphan_sidecars(true)
            .with_legacy_journal((self.quarantine.journal)());
        Ok(EncryptedStoreConfig::new(db, key_store)
            .with_create_if_missing(true)
            .with_transition(TransitionOptions {
                acquire_timeout: self.guard_wait,
                ..TransitionOptions::default()
            })
            .with_rebuild(rebuild)
            .with_rebuild_hooks(hooks))
    }

    /// Open the history at `db_path` and import a legacy JSON history once. A database whose key is
    /// absent or rejected is set aside and replaced.
    pub fn open(
        &self,
        db_path: &Path,
        legacy_json_path: &Path,
    ) -> Result<DeliveryHistoryStore<ManagedConnection>, HistoryError> {
        let events = self.events;
        let store = open_store_checked(
            db_path,
            self.key.is_stored,
            self.key.ensure,
            |orphan_reason| self.config(db_path, orphan_reason),
            HistoryError::new,
            lifecycle_error,
            |note| events("history_key_storage_degraded", note),
            self.quarantine.after_open,
        )?;
        DeliveryHistoryStore::open_managed_with_rotation(
            store,
            legacy_json_path,
            events,
            KeyRotation {
                mint_key: Box::new(self.key.mint),
                recovery_event: "history_key_rotation_recovery",
                cleanup_pending_event: "history_key_rotation_cleanup_pending",
            },
        )
    }

    /// [`EncryptedHistory::open`] on `db_file` and `legacy_json_file` in `dir`, which is created.
    pub fn open_in(
        &self,
        dir: &Path,
        db_file: &str,
        legacy_json_file: &str,
    ) -> Result<DeliveryHistoryStore<ManagedConnection>, HistoryError> {
        std::fs::create_dir_all(dir)
            .map_err(|err| HistoryError::new(format!("create data dir failed: {err}")))?;
        self.open(&dir.join(db_file), &dir.join(legacy_json_file))
    }
}
