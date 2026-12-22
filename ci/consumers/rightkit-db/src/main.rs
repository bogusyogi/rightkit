// rightkit-db 0.5.1 registry consumer, outside the workspace.
//
// Exercises the plain-SQLite public API with the `bundled` feature: DbOptions::open_writer_migrated
// applies two versioned migrations once and a second open applies none; write_txn commits an insert
// that open_read_only reads back; open_existing_writer refuses a missing file without creating it;
// a read-only ReadPool serves the migrated file; open_in_memory answers a query.
// Encrypted lifecycle: EncryptedStore::open_detached returns the writer, key and shared guard for a
// store keyed from an in-memory ProtectedKeyStore, reopens it, and refuses a missing file.
// Not covered: rotation and relocation.
// State: a temp directory removed on exit. No network, no OS keychain, no real user data.
use rightkit_db::encrypted_lifecycle::{
    EncryptedStore, EncryptedStoreConfig, Key, KeySource, KeyStoreError, LifecycleError,
    PendingKey, PendingRevision, ProtectedKeySession, ProtectedKeyStore,
};
use rightkit_db::{
    open_existing_writer, open_in_memory, open_read_only, user_version, write_txn, DbOptions,
    MigrateOptions, Migration, ReadPoolOptions,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

type Failure = Box<dyn std::error::Error>;

const MIGRATIONS: &[Migration] = &[
    Migration::sql(
        1,
        "create_items",
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
    ),
    Migration::sql(2, "add_note", "ALTER TABLE items ADD COLUMN note TEXT"),
];

const KEY: &str = "Y29uc3VtZXIta2V5";

/// A read-only store: a fixed primary and recovery key, no pending key, writes refused.
#[derive(Clone, Copy)]
struct FixedKey {
    primary: &'static str,
    recovery: Option<&'static str>,
}

impl ProtectedKeyStore for FixedKey {
    fn lock_rotation(
        &self,
        _timeout: Duration,
    ) -> Result<Box<dyn ProtectedKeySession + Send + 'static>, KeyStoreError> {
        Ok(Box::new(*self))
    }
}

impl ProtectedKeySession for FixedKey {
    fn ensure_writable(&mut self) -> Result<(), KeyStoreError> {
        Err(KeyStoreError::other("read-only"))
    }
    fn read_primary(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(Some(Key::new(self.primary.to_string())))
    }
    fn read_pending(&mut self) -> Result<Option<PendingKey>, KeyStoreError> {
        Ok(None)
    }
    fn write_pending(&mut self, _key: &Key) -> Result<PendingRevision, KeyStoreError> {
        Err(KeyStoreError::other("read-only"))
    }
    fn promote_pending(&mut self, _revision: &PendingRevision) -> Result<(), KeyStoreError> {
        Err(KeyStoreError::other("read-only"))
    }
    fn discard_pending(&mut self, _revision: &PendingRevision) -> Result<(), KeyStoreError> {
        Err(KeyStoreError::other("read-only"))
    }
    fn read_legacy_staging(&mut self, _alias: &str) -> Result<Option<Key>, KeyStoreError> {
        Ok(None)
    }
    fn delete_legacy_staging(&mut self, _alias: &str) -> Result<(), KeyStoreError> {
        Ok(())
    }
    fn read_recovery(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(self.recovery.map(|key| Key::new(key.to_string())))
    }
    fn write_recovery(&mut self, _key: &Key) -> Result<(), KeyStoreError> {
        Err(KeyStoreError::other("read-only"))
    }
    fn clear_recovery(&mut self) -> Result<(), KeyStoreError> {
        Ok(())
    }
}

fn detached(dir: &Path) -> Result<(), Failure> {
    let config = EncryptedStoreConfig::new(
        DbOptions::new(dir.join("encrypted.sqlite")),
        std::sync::Arc::new(FixedKey {
            primary: KEY,
            recovery: None,
        }),
    );
    assert!(
        matches!(
            EncryptedStore::open_detached(config.clone()),
            Err(LifecycleError::StoreMissing { .. })
        ),
        "a missing store is not created by default"
    );
    let config = config.with_create_if_missing(true);
    let created = EncryptedStore::open_detached(config.clone())?;
    assert_eq!(created.source, KeySource::Primary);
    created
        .writer
        .execute_batch("CREATE TABLE marker(v); INSERT INTO marker VALUES (1);")?;
    drop(created);
    let reopened = EncryptedStore::open_detached(config)?;
    reopened.writer.execute_batch("SELECT v FROM marker;")?;
    assert!(reopened.degraded.is_none() && reopened.guard.path().exists());
    println!("ok: open_detached returns the writer, key and guard");
    drop(reopened);

    let path = dir.join("encrypted.sqlite");
    let before = std::fs::read(&path)?;
    let recovery_only = EncryptedStoreConfig::new(
        DbOptions::new(path.clone()),
        std::sync::Arc::new(FixedKey {
            primary: "d3Jvbmcta2V5",
            recovery: Some(KEY),
        }),
    );
    assert!(
        matches!(
            EncryptedStore::open_detached(recovery_only),
            Err(LifecycleError::KeyStore { .. })
        ),
        "a read-only key store refuses recovery"
    );
    assert!(
        std::fs::read(&path)? == before,
        "the refused file is unchanged"
    );
    println!("ok: a read-only key store opens with its primary key and refuses recovery");
    Ok(())
}

fn main() -> Result<(), Failure> {
    let dir: PathBuf = std::env::temp_dir().join(format!("rk-db-consumer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let result = exercise(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn exercise(dir: &Path) -> Result<(), Failure> {
    detached(dir)?;
    let path = dir.join("items.sqlite");
    let options = DbOptions::new(path.clone());
    let migrate = MigrateOptions {
        backup: false,
        ..MigrateOptions::default()
    };

    let (mut conn, first) = options.open_writer_migrated(MIGRATIONS, &migrate)?;
    assert_eq!(
        first.applied,
        vec![1, 2],
        "both migrations apply on a fresh file"
    );
    assert_eq!(user_version(&conn)?, 2, "schema version after migrations");
    {
        let tx = write_txn(&mut conn)?;
        tx.execute(
            "INSERT INTO items (id, name, note) VALUES (?1, ?2, ?3)",
            rightkit_db::rusqlite::params![1_i64, "alpha", "first"],
        )?;
        tx.commit()?;
    }
    drop(conn);

    let reader = open_read_only(&path)?;
    let name: String =
        reader.query_row("SELECT name FROM items WHERE id = 1", [], |row| row.get(0))?;
    assert_eq!(
        name, "alpha",
        "committed row reads back through open_read_only"
    );
    drop(reader);

    let (_again, second) = options.open_writer_migrated(MIGRATIONS, &migrate)?;
    assert!(
        second.applied.is_empty(),
        "reopening a migrated file must not reapply migrations"
    );

    let missing = dir.join("missing.sqlite");
    assert!(
        open_existing_writer(&missing).is_err(),
        "open_existing_writer must refuse a missing file"
    );
    assert!(!missing.exists(), "refused open must not create the file");

    let pool = options.open_read_pool_with(2, ReadPoolOptions::new().with_read_only(true))?;
    {
        let pooled = pool.get()?;
        let count: i64 = pooled.query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))?;
        assert_eq!(count, 1, "read pool sees the committed row");
    }
    pool.close_and_wait(Duration::from_secs(5))?;

    let memory = open_in_memory()?;
    let seven: i64 = memory.query_row("SELECT 7", [], |row| row.get(0))?;
    assert_eq!(seven, 7, "in-memory connection answers a query");

    println!("rightkit-db 0.5.1 registry consumer passed");
    Ok(())
}
