//! An encrypted history database whose key is lost, wrong, unreachable or half rotated, over an
//! in-memory key store and a temporary folder. Never the OS credential store.
#![cfg(all(
    feature = "encrypted-lifecycle",
    any(feature = "sqlcipher-libtomcrypt", feature = "sqlcipher-system")
))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_db::encrypted_lifecycle::support::{
    lifecycle_error_text, open_store_checked, unix_millis_suffix,
};
use rightkit_db::encrypted_lifecycle::{
    EncryptedStore, EncryptedStoreConfig, Key, KeyStoreError, PendingKey, PendingRevision,
    ProtectedKeySession, ProtectedKeyStore, RebuildHooks, RebuildPolicy, RotationReport,
    RotationRequest,
};
use rightkit_db::rusqlite::Connection;
use rightkit_db::{
    DbError, DbOptions, DurabilityProfile, JournalSelect, QuarantineStamp, StoreLock, Zeroizing,
};
use rightkit_fs::LockOptions;

const KEY_A: &str = "dGhyb3dhd2F5LXRlc3Qta2V5LW9ubHk9PQ==";
const KEY_B: &str = "b3RoZXIta2V5LW5vdC10aGUtcmlnaHQ=";
const KEY_MINTED: &str = "bWludGVkLXJlcGxhY2VtZW50LWtleQ==";

#[derive(Default)]
struct Slots {
    primary: Option<String>,
    pending: Option<String>,
    recovery: Option<String>,
    unreachable: bool,
    fail_promote: bool,
    /// Told once, at the next read of the pending slot.
    on_pending_read: Option<Sender<()>>,
}

#[derive(Clone, Default)]
struct MemoryKeys(Arc<Mutex<Slots>>);

impl MemoryKeys {
    fn holding(key: &str) -> Self {
        let keys = Self::default();
        keys.slots().primary = Some(key.to_string());
        keys
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn primary(&self) -> Option<String> {
        self.slots().primary.clone()
    }
}

fn key(value: &str) -> Key {
    Zeroizing::new(value.to_string())
}

impl ProtectedKeyStore for MemoryKeys {
    fn lock_rotation(
        &self,
        _: Duration,
    ) -> Result<Box<dyn ProtectedKeySession + Send + 'static>, KeyStoreError> {
        Ok(Box::new(self.clone()))
    }
}

impl ProtectedKeySession for MemoryKeys {
    fn read_primary(&mut self) -> Result<Option<Key>, KeyStoreError> {
        let slots = self.slots();
        if slots.unreachable {
            return Err(KeyStoreError::unavailable("locked"));
        }
        Ok(slots.primary.as_deref().map(key))
    }

    fn read_pending(&mut self) -> Result<Option<PendingKey>, KeyStoreError> {
        let mut slots = self.slots();
        if let Some(told) = slots.on_pending_read.take() {
            let _ = told.send(());
        }
        Ok(slots.pending.as_deref().map(|value| PendingKey {
            key: key(value),
            revision: PendingRevision(value.to_string()),
        }))
    }

    fn write_pending(&mut self, value: &Key) -> Result<PendingRevision, KeyStoreError> {
        self.slots().pending = Some(value.to_string());
        Ok(PendingRevision(value.to_string()))
    }

    fn promote_pending(&mut self, revision: &PendingRevision) -> Result<(), KeyStoreError> {
        let mut slots = self.slots();
        if slots.fail_promote {
            return Err(KeyStoreError::other("injected promotion failure"));
        }
        slots.primary = Some(revision.0.clone());
        slots.pending = None;
        Ok(())
    }

    fn discard_pending(&mut self, revision: &PendingRevision) -> Result<(), KeyStoreError> {
        let mut slots = self.slots();
        if slots.pending.as_deref() == Some(revision.0.as_str()) {
            slots.pending = None;
        }
        Ok(())
    }

    fn read_legacy_staging(&mut self, _: &str) -> Result<Option<Key>, KeyStoreError> {
        Ok(None)
    }

    fn delete_legacy_staging(&mut self, _: &str) -> Result<(), KeyStoreError> {
        Ok(())
    }

    fn read_recovery(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(self.slots().recovery.as_deref().map(key))
    }

    fn write_recovery(&mut self, value: &Key) -> Result<(), KeyStoreError> {
        self.slots().recovery = Some(value.to_string());
        Ok(())
    }

    fn clear_recovery(&mut self) -> Result<(), KeyStoreError> {
        self.slots().recovery = None;
        Ok(())
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rightkit-db-history-recovery-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn db(&self) -> PathBuf {
        self.0.join("history.sqlite")
    }

    fn set_aside(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(".unreadable-")
            })
            .collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn options(path: &Path) -> DbOptions {
    let mut db = DbOptions::new(path);
    db.journal = JournalSelect::WalStrict;
    db.durability = DurabilityProfile::Normal;
    db.secure_delete = Some(true);
    db
}

/// Open the way an application does; `notice_fails` is a durable record that cannot be written.
fn open(folder: &Folder, keys: &MemoryKeys, notice_fails: bool) -> Result<EncryptedStore, String> {
    let db = folder.db();
    let store_keys = keys.clone();
    let stored = keys.clone();
    let ensured = keys.clone();
    open_store_checked(
        &db,
        move || {
            let slots = stored.slots();
            if slots.unreachable {
                return Err("locked".to_string());
            }
            Ok(slots.primary.is_some())
        },
        move || {
            ensured
                .slots()
                .primary
                .get_or_insert_with(|| KEY_MINTED.to_string());
            Ok(())
        },
        |_| {
            let rebuild = RebuildPolicy::new(|| Ok(key(KEY_MINTED)))
                .with_key_absent(true)
                .with_key_rejected(true)
                .with_quarantine_stamp(QuarantineStamp::Custom(|now| {
                    unix_millis_suffix(".unreadable-", now)
                }));
            let hooks = RebuildHooks::new().with_quarantine_notice(move |_| {
                if notice_fails {
                    Err("record not durable".to_string())
                } else {
                    Ok(())
                }
            });
            Ok::<_, String>(
                EncryptedStoreConfig::new(options(&db), Arc::new(store_keys))
                    .with_create_if_missing(true)
                    .with_rebuild(rebuild)
                    .with_rebuild_hooks(hooks),
            )
        },
        |text| text,
        |err| lifecycle_error_text(&err, "credential store", "history database"),
        |_| {},
        || {},
    )
}

fn write(store: &EncryptedStore, value: &str) {
    store
        .with_writer(|conn| {
            conn.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS probe (v TEXT NOT NULL);
                 INSERT INTO probe VALUES ('{value}');"
            ))
            .unwrap();
        })
        .unwrap();
}

/// The rows of `probe`; none when a rebuilt database has no such table.
fn rows(store: &EncryptedStore) -> Vec<String> {
    store
        .with_writer(|conn| {
            let Ok(mut statement) = conn.prepare("SELECT v FROM probe") else {
                return Vec::new();
            };
            let found: Vec<String> = statement
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            found
        })
        .unwrap()
}

/// A database written under `keys`, then closed.
fn seeded(folder: &Folder, keys: &MemoryKeys) {
    let store = open(folder, keys, false).expect("seed open");
    write(&store, "kept");
}

#[test]
fn migrated_db_with_absent_key_is_quarantined_and_rebuilt() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    // The new machine: the credential did not move with the file.
    keys.slots().primary = None;

    let store = open(&folder, &keys, false).expect("rebuild");
    assert!(rows(&store).is_empty());
    assert_eq!(folder.set_aside().len(), 1);
    assert!(folder.db().exists());
    let minted = keys.primary().expect("minted key persisted");
    assert_ne!(minted, KEY_A, "lost key is replaced, not reused");

    write(&store, "after recovery");
    drop(store);
    let reopened = open(&folder, &keys, false).expect("reopen");
    assert_eq!(rows(&reopened), ["after recovery"]);
    assert_eq!(folder.set_aside().len(), 1);
}

#[test]
fn stored_key_rejected_quarantines_and_rebuilds_with_same_key() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    keys.slots().primary = Some(KEY_B.to_string());

    let store = open(&folder, &keys, false).expect("rebuild");
    assert!(rows(&store).is_empty());
    assert_eq!(
        keys.primary().as_deref(),
        Some(KEY_B),
        "existing credential is reused, not overwritten"
    );
    assert_eq!(folder.set_aside().len(), 1);
    drop(store);

    let reopened = open(&folder, &keys, false).expect("reopen");
    assert!(rows(&reopened).is_empty());
    assert_eq!(folder.set_aside().len(), 1);
}

#[test]
fn transient_credential_failure_never_touches_the_db() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    keys.slots().unreachable = true;

    let error = open(&folder, &keys, false)
        .map(|_| ())
        .expect_err("transient credential failure must surface");
    assert!(error.contains("credential store"), "{error}");
    assert!(folder.set_aside().is_empty());
    assert_eq!(keys.primary().as_deref(), Some(KEY_A));

    keys.slots().unreachable = false;
    let store = open(&folder, &keys, false).expect("open again");
    assert_eq!(rows(&store), ["kept"]);
    assert!(folder.set_aside().is_empty());
}

#[test]
fn first_run_mints_key_without_recovery_machinery() {
    let folder = Folder::new();
    let keys = MemoryKeys::default();
    let store = open(&folder, &keys, false).expect("first run");
    assert!(rows(&store).is_empty());
    assert!(
        keys.primary().is_some(),
        "first run minted and stored a key"
    );
    assert!(folder.db().exists());
    assert!(folder.set_aside().is_empty());
}

#[test]
fn matching_key_opens_normally() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    let store = open(&folder, &keys, false).expect("open");
    assert_eq!(rows(&store), ["kept"]);
    assert!(folder.set_aside().is_empty());
}

#[test]
fn concurrent_opens_perform_exactly_one_recovery() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    keys.slots().primary = None;

    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| open(&folder, &keys, false).map(drop)))
            .collect();
        for handle in handles {
            handle
                .join()
                .unwrap()
                .expect("every concurrent opener lands on the rebuilt store");
        }
    });
    assert_eq!(folder.set_aside().len(), 1);
    assert_ne!(keys.primary().as_deref(), Some(KEY_A));
}

/// Another opener restored the primary key (no file or journal changes) and keeps its store open.
#[test]
fn waiting_opener_sees_a_key_only_recovery_behind_an_open_store() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    let (told, waiting) = channel();
    {
        let mut slots = keys.slots();
        slots.primary = None;
        slots.on_pending_read = Some(told);
    }
    let open_store_guard = StoreLock::shared(&folder.db(), &LockOptions::default()).unwrap();

    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| open(&folder, &keys, false).map(|store| rows(&store)));
        // With no primary key, the pending slot is first read once the opener has to recover.
        waiting
            .recv_timeout(Duration::from_secs(30))
            .expect("the opener reaches recovery");
        keys.slots().primary = Some(KEY_A.to_string());
        assert_eq!(
            waiter.join().unwrap().expect("opens beside the open store"),
            ["kept"]
        );
    });
    drop(open_store_guard);
    assert!(folder.set_aside().is_empty());
}

#[test]
fn marker_write_fault_never_moves_files() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    seeded(&folder, &keys);
    keys.slots().primary = None;

    open(&folder, &keys, true)
        .map(|_| ())
        .expect_err("open must fail when the record cannot be made durable");
    assert!(folder.db().exists(), "DB never moved when the record fails");
    assert!(folder.set_aside().is_empty());

    let store = open(&folder, &keys, false).expect("recovery completes");
    assert!(rows(&store).is_empty());
    assert_eq!(folder.set_aside().len(), 1);
}

fn opens_with(path: &Path, value: &str) -> bool {
    let mut db = options(path);
    db.key = Some(key(value));
    db.open_writer().is_ok()
}

#[test]
fn rotation_rekeys_then_promotes_and_clears_staging() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    let store = open(&folder, &keys, false).expect("open");
    write(&store, "kept");

    let report = store.rotate_key(RotationRequest::new(KEY_B));
    assert!(matches!(report, RotationReport::Committed), "{report:?}");
    assert_eq!(keys.primary().as_deref(), Some(KEY_B));
    assert!(keys.slots().pending.is_none());
    drop(store);
    assert!(!opens_with(&folder.db(), KEY_A));
    assert!(opens_with(&folder.db(), KEY_B));
}

#[test]
fn rotation_refused_without_old_key() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    let store = open(&folder, &keys, false).expect("open");
    keys.slots().primary = None;

    let report = store.rotate_key(RotationRequest::new(KEY_B));
    assert!(
        matches!(report, RotationReport::NotCommitted { .. }),
        "{report:?}"
    );
    assert!(keys.slots().pending.is_none());
    drop(store);
    assert!(opens_with(&folder.db(), KEY_A));
}

#[test]
fn rotation_promote_failure_rolls_db_back_to_old_key() {
    let folder = Folder::new();
    let keys = MemoryKeys::holding(KEY_A);
    let store = open(&folder, &keys, false).expect("open");
    keys.slots().fail_promote = true;

    let report = store.rotate_key(RotationRequest::new(KEY_B));
    assert!(
        matches!(report, RotationReport::NotCommitted { .. }),
        "{report:?}"
    );
    assert_eq!(keys.primary().as_deref(), Some(KEY_A));
    assert!(keys.slots().pending.is_none());
    drop(store);
    assert!(opens_with(&folder.db(), KEY_A));
}

#[test]
fn open_recovers_interrupted_rotation_from_staging_key() {
    let folder = Folder::new();
    // The file was already rekeyed to B; the primary slot still holds A.
    seeded(&folder, &MemoryKeys::holding(KEY_B));
    let keys = MemoryKeys::holding(KEY_A);
    keys.slots().pending = Some(KEY_B.to_string());

    let store = open(&folder, &keys, false).expect("recover");
    assert_eq!(rows(&store), ["kept"]);
    assert!(
        folder.set_aside().is_empty(),
        "history must not be quarantined"
    );
    assert_eq!(keys.primary().as_deref(), Some(KEY_B));
    assert!(
        keys.slots().pending.is_none(),
        "staging cleared after promotion"
    );
}

/// The pre-`rightkit-db` open path, reproduced literally: key first, then the old pragma list.
fn legacy_open(path: &Path, value: &str) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(&format!("PRAGMA key = '{value}';"))
        .unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA busy_timeout=5000;
         PRAGMA synchronous=NORMAL;
         PRAGMA journal_size_limit=67108864;
         PRAGMA temp_store=MEMORY;
         PRAGMA secure_delete=ON;
         PRAGMA optimize=0x10002;",
    )
    .unwrap();
    conn
}

fn new_open(path: &Path, value: &str) -> Result<Connection, DbError> {
    let mut db = options(path);
    db.key = Some(key(value));
    db.open_writer()
}

const SEED: &str = "CREATE TABLE probe (k INTEGER PRIMARY KEY, v TEXT NOT NULL);";

fn value_of(conn: &Connection) -> String {
    conn.query_row("SELECT v FROM probe WHERE k = 1", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn database_written_by_old_open_path_opens_through_new_path() {
    let folder = Folder::new();
    {
        let conn = legacy_open(&folder.db(), KEY_A);
        conn.execute_batch(SEED).unwrap();
        conn.execute_batch("INSERT INTO probe VALUES (1, 'old-path');")
            .unwrap();
    }
    let conn = new_open(&folder.db(), KEY_A).unwrap();
    assert_eq!(value_of(&conn), "old-path");
}

#[test]
fn database_written_by_new_path_opens_through_old_path() {
    let folder = Folder::new();
    {
        let conn = new_open(&folder.db(), KEY_A).unwrap();
        conn.execute_batch(SEED).unwrap();
        conn.execute_batch("INSERT INTO probe VALUES (1, 'new-path');")
            .unwrap();
    }
    assert_eq!(value_of(&legacy_open(&folder.db(), KEY_A)), "new-path");
}

#[test]
fn wrong_key_is_unreadable_and_file_untouched() {
    let folder = Folder::new();
    {
        let conn = new_open(&folder.db(), KEY_A).unwrap();
        conn.execute_batch(SEED).unwrap();
    }
    let before = std::fs::read(folder.db()).unwrap();
    let error = new_open(&folder.db(), KEY_B)
        .map(|_| ())
        .expect_err("wrong key must fail");
    assert!(error.to_string().contains("not a database"), "{error}");
    assert_eq!(std::fs::read(folder.db()).unwrap(), before);
}

#[test]
fn malformed_key_is_rejected_before_touching_disk() {
    let folder = Folder::new();
    for bad in ["", "abc'def", "abc\\def", "abc;PRAGMA user_version=1"] {
        let error = new_open(&folder.db(), bad)
            .map(|_| ())
            .expect_err("must fail");
        assert!(matches!(error, DbError::InvalidSqlcipherKey), "{error}");
        assert!(!folder.db().exists());
    }
}

#[test]
fn sqlcipher_pragma_key_accepts_base64_secret() {
    let folder = Folder::new();
    new_open(
        &folder.db(),
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=",
    )
    .expect("base64 key");
}
