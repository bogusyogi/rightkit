# rightkit-db

Correct-by-default SQLite and SQLCipher connection bootstrap for Right Suite desktop apps. It owns connection pragmas, SQLCipher key ordering, a bounded read pool, checkpointing, optimization, optional integrity checks, online backup and restore, and versioned migrations. It does not own app schemas or queries.

Catalog capability: `sqlite-storage`. crates.io has 0.3.2; the source is 0.4.1 (see [INDEX.md](../../INDEX.md)). The 0.4.0 APIs below (`ReadPoolOptions`, `ReadPool::close_and_wait`, `VersionStorage::VersionTable`, `MigrateOptions::import_legacy_versions`, the `statement-cache` feature) are not on crates.io yet, and `open_writer_recovering_unreadable` is unreleased (CHANGELOG `Unreleased`).

## When to use it

- Use it to open a SQLite or SQLCipher database with the suite's journal, busy-timeout and durability rules.
- Use `write_txn()` for any transaction that may write. It starts `BEGIN IMMEDIATE`, so read-then-write work cannot fail with an unretryable stale snapshot. A caller that holds only `&Connection` (a closure-style helper) uses `write_txn_unchecked(&conn)`, the same `BEGIN IMMEDIATE` through `Transaction::new_unchecked`; SQLite refuses a nested one.

Do not use it to define app tables or queries. Keep those in the app.

## Default behaviour

The default writer and legacy reader open select WAL with rollback fallback, a bounded busy wait and journal, memory-backed temporary storage, and the selected durability profile.

- `DurabilityProfile::Full`: for user mutations that cannot be reconstructed.
- `DurabilityProfile::Normal`: for rebuildable indexes or telemetry.
- `CacheProfile::LargeWorkingSet`: opt-in. It sets `cache_size` to -65536 (KiB) (`src/lib.rs:576`).

## Cargo features

No feature is on by default (0.4.0). Name `bundled` (otherwise the system SQLite is linked) and `statement-cache` to get what 0.3.x built.

| Feature | Default | Pulls in | Enables |
|---|---|---|---|
| `bundled` | no | `rusqlite/bundled` | Bundled plain SQLite. |
| `statement-cache` | no | `rusqlite/cache` | Prepared-statement cache (`prepare_cached`) through the rusqlite re-export. |
| `sqlcipher-libtomcrypt` | no | `cipher`, `rusqlite/sqlcipher`, `libsqlite3-sys`, build-time `cc` and `sqlcipher-src` | SQLCipher built on LibTomCrypt by this crate's `build.rs`, with no OpenSSL in the graph. Use it on Windows and wherever no system crypto is wanted. Existing OpenSSL-written databases open unchanged (SQLCipher 4's format is provider independent; proven on a real HeardRight database). Replaces the `sqlcipher` (vendored OpenSSL) feature, removed in 0.5.5. |
| `sqlcipher-system` | no | `cipher`, `rusqlite/bundled-sqlcipher` | SQLCipher with the system crypto provider: CommonCrypto on Apple, libcrypto elsewhere (so OpenSSL off Apple; Windows apps use `sqlcipher-libtomcrypt`). Use it where existing encrypted databases were created with system crypto. Switching providers is not a silent refactor. |
| `cipher` | no | none | Internal gate for keyed open and `rekey`. Enabled by either SQLCipher feature. Do not name it directly. |
| `hooks` | no | `rusqlite/hooks` | rusqlite's `Connection::progress_handler()` for cancellation, on the connections this crate returns. The `rightkit_db::rusqlite` re-export is not gated by it (`src/lib.rs:22`). |

SQLCipher consumers must turn off default features and choose exactly one provider feature. Both providers expose the same keyed-open and `rekey` APIs. Enabling both is a compile error. Keep the provider compatible with existing encrypted databases:

```toml
rightkit-db = { version = "<exact published version from INDEX.md>", default-features = false, features = ["sqlcipher-libtomcrypt"] }
```

`rusqlite` is a caret requirement (`0.40.1`), so consumers that resolve `0.40.2` stay compatible.

## Usage

Taken from `tests/contract.rs` and the crate's read-only and migration API. Illustrative as a snippet:

```rust
use std::time::Duration;
use rightkit_db::{DbOptions, MigrateOptions, VersionStorage};

let mut db = DbOptions::new("file:context.db?mode=ro");
db.busy_timeout = Duration::from_millis(250);
let reader = db.open_read_only()?;

let migrations = MigrateOptions {
    version_storage: VersionStorage::Table {
        table: "meta".into(),
        key: "schema_version".into(),
    },
    ..Default::default()
};
```

## Other APIs

- `open_read_only(path)` opens with `SQLITE_OPEN_READ_ONLY`. `open_existing_writer(path)` opens read-write without CREATE. Both accept paths or `file:` URIs with query parameters, and refuse missing files. The matching `DbOptions` methods use the path, key, timeout and optional integrity check. They skip journal selection, per-host routing, permission changes, `init`, optimization and migrations. Read-only main databases still allow SQLite TEMP tables unless callers set `query_only`.
- `open_reader()` is read-write or create bootstrap, then `query_only` as the last setup statement, read back and required to be on. It does not run `PRAGMA optimize`; the writer runs it when it opens.
- `open_read_pool(cap)` and `open_read_pool_with(cap, ReadPoolOptions)` return a `ReadPool`. Every reader has `query_only` set and read back as on, or its open fails. The default pool (`ReadPoolOptions::new()`) keeps read-write file handles. `ReadPoolOptions::with_read_only(true)` opens readers with `SQLITE_OPEN_READ_ONLY`, so writes fail even after `query_only` is turned off. A read-only pool needs an existing database: it never creates the file, changes the journal mode, narrows permissions, or runs `optimize`. Each reader runs the `init` hook, as on the other connections. A rollback journal left by a crash must be recovered by a writer first. `ReadPoolOptions::with_reader_cache_kib(kib)` sets each reader's `cache_size` to `-kib` (KiB, 1 to 2147483647, checked when the pool opens). It overrides `CacheProfile::LargeWorkingSet` on readers only. `ReadPool::close()` stops checkout and drops idle readers; a checked-out reader closes when it is returned. `ReadPool::close_and_wait(timeout)` closes, then waits until every reader is returned, so the database files are released (needed on Windows). If readers are still out at the timeout, it returns `DbError::ReadPoolCloseTimeout { outstanding, timeout }`. After close, `get()` returns `DbError::ReadPoolClosed`. `ReadPool::get_timeout(duration)` is `get()` with a bounded wait: `Ok(Some(reader))`, `Ok(None)` if no reader frees up in time (zero never waits), or `DbError::ReadPoolClosed` if the pool closes first.
- `DbOptions::busy_timeout: Duration` defaults to five seconds. It is installed before any bootstrap SQL, including key verification and `init`. It is the wait for a lock, not the time a backup copy may take: `restore_database*`, `replace_database*`, `EncryptedStore::backup_to` and `restore`, the pre-migration backup and relocation bound the whole copy by a budget derived from the source size (120 s plus 1 s per 4 MiB, capped at six hours, never less than `busy_timeout`) and use `busy_timeout` only for a busy or locked source. The public `online_backup_to` keeps `busy_timeout` as the deadline of the whole copy.
- `DbOptions::optimize_on_open: bool` defaults to `true`: a writer runs `PRAGMA optimize` when it opens. `DbOptions::without_optimize_on_open()` turns it off. Readers never run it.
- `QuarantineStamp::Seconds` names are unique per second: a second quarantine in the same second takes `<db>.corrupt-<secs>-1`, `-2`, and so on, claimed without overwriting an earlier file. `QuarantineStamp::Custom` names take the same `-1`, `-2` retries. `Millis` names still refuse an existing destination.
- Unreadable (not corrupt) databases: `open_writer_recovering_unreadable(policy, UnreadablePolicy)`. The default `Fail` returns `DbError::Unreadable` naming the cause and never moves the file; `QuarantineAfter { attempts }` renames it only after that many consecutive read failures (permission denied, I/O read error), counted in `<db>.unreadable-opens`. Disk full, read-only filesystem, device or share not ready, sharing or lock violations, busy/locked and a missing file never count.
- `open_in_memory()` returns a private ephemeral connection. The matching `DbOptions::open_in_memory()` keeps key, timeout, initializer, cache, foreign-key, durability, optimization and integrity options. Path, filesystem permissions, journal selection and mmap do not apply. The journal mode stays `memory`, including with `WalStrict`. Run `migrate` with `db_path: None` to skip filesystem backup and marker handling.
- `MigrateOptions::version_storage` defaults to `VersionStorage::UserVersion`. `VersionStorage::Table { table, key }` uses `key` and `value` columns compatible with Blueprint's `meta` table. `VersionStorage::VersionTable { table, version_column, applied_at_column }` is the other shape: one row per applied version (`src/migrate.rs:67-84`). Values are decimal text. Identifiers accept ASCII letters, digits and underscores. Keys are bound parameters. A missing table or key reads as zero. Table creation and version writes share each migration transaction. `migration_version` reads the chosen storage, and `rollback_to_with_storage` reverses it. `user_version` and `rollback_to` keep the default storage.
- `DbOptions::restore_from(backup_path)` checks every `PRAGMA integrity_check` row, including CHECK constraints, before it restores an existing live database through SQLite's backup API. A read transaction holds the validated source snapshot until the copy finishes. A missing or corrupt backup leaves the live database untouched. A missing live database is refused. The backup must use the options' SQLCipher key. The free function `restore_from(options, destination, backup_path)` restores into an existing mutable connection, including in-memory stores. The destination must be writable and outside any transaction. Busy and locked retries are bounded by the options' timeout.
- `replace_database(options, replacement, lock_options)` atomically replaces the live database file with a validated copy under `StoreLock::exclusive` (`<db>.store-lock`). Processes that keep connections open hold `StoreLock::shared` meanwhile; the lock is advisory and cooperative. Close every connection to the live database first (required on Windows). The replacement must use the options' SQLCipher key. `replace_database_locked` is the same step for a caller that already holds the exclusive guard.
- `ReadPool::from_opener(cap, opener)` builds a pool whose readers come from a closure, for tests over a connection the test builds. The pool enforces `cap`, `get_timeout`, and the close rules; `query_only` is the opener's job.
- `open_writer_migrated_or_degrade(migrations, &MigrateOptions, RecoveryPolicy)` is `open_writer_migrated` with recovery. A file that is corrupt, not a database, or fails its integrity check (at open, or as a migration step's SQLite error) is quarantined and recreated under the policy's stamp and sidecar options when `quarantine_corrupt` (plain) or `quarantine_keyed` (keyed) allows it, then migrated again. When the policy does not allow it, or the store still cannot be opened, the connection is a private in-memory store, migrated the same way. `OpenOrDegrade::degraded` (`Degraded { reason, quarantined, quarantine_incomplete, in_memory }`) reports either case. Any other error (busy, permission, I/O, a newer database, an invalid migration list) is returned, not degraded.
- `resume_quarantine(db)` settles a quarantine that a crash left half done, from `<db>.quarantine-journal` (`QuarantineResume::{None, Completed, RolledBack}`): nothing moved drops the journal, a moved main file gets its sidecars moved after it, nothing is deleted, and a journal it cannot explain fails closed. `open_writer_migrated_or_degrade` and the encrypted store's open call it before anything opens.
- `JournalSelect::WalStrict` is WAL or fail: the `JOURNAL_ENV` / `journal_env` switch applies only to the modes that may fall back.
- Encrypted store, caller-owned connection: `EncryptedStore::open_detached(config)` runs the same key selection, recovery and opt-in rebuild as `open` and returns a `DetachedStore` (writer, key, key source, shared guard, degraded note, rebuild report). Nothing drains these connections: close them before dropping the guard, and drop the guard before this process rotates, restores or relocates the database.
- Encrypted store, key slots: copies of a database may share one key store, so a transition journal is no authority over a slot unless the slot holds one of that rotation's keys and the journal was written for this very file (it keeps salted digests and the key store's pending revision id, never the keys). A key a file may still need is moved to the recovery slot or left where it is, so a later `rotate_key` can end as `RetainedKeyConflict`. Give each rotation a freshly minted key: two copies rotated to the same chosen key cannot be told apart. A store with a read-only mode overrides `ProtectedKeySession::ensure_writable` to return `Err`: recovery, rotation, quarantine and rebuild then change nothing.
- Encrypted store, opt-in rebuild: `EncryptedStoreConfig::with_rebuild(RebuildPolicy)` lets `open` replace a file its key cannot open, per reason (`on_key_absent`: no primary key stored; `on_key_rejected`: a primary key stored and nothing opens the file). The order is mint (the policy's `mint_key`, or the stored primary key is reused), persist the primary key, quarantine the old file (renamed with its sidecars, never deleted), create the new database; `<db>.rebuild-journal` records the intent so any crash settles on the next open. `EncryptedStore::rebuilt()` reports the reason and the quarantined path. A rebuild never starts beside an unresolved transition journal, on a plaintext file, or on an error that says nothing about the key. Without a policy, `open` still never creates, quarantines or replaces a database.
- Encrypted store, quarantine hooks (0.5.9, on `RebuildHooks`, set with `EncryptedStoreConfig::with_rebuild_hooks`; `RebuildPolicy` keeps its 0.5.8 public fields, so existing struct literals compile; all opt-in, none names an application; the host supplies callbacks and names). On every open, before any writer connection exists, the order is: the host's legacy record, then the quarantine and rebuild journals, then orphan sidecars. Every move path takes the exclusive guard, refuses while a rotation, restore or relocation journal owns the files, reads the key store (an unreadable one fails the open with every file kept), and refuses a move set that aliases (source equal to destination, a destination outside the database directory or not named after the database, a live name, a repeated source or destination, a destination that is another move's source; names compared ignoring ASCII case) before any file changes. A name counts as absent only on NotFound; any other error fails closed.
  - `with_quarantine_notice(f)`: `f(&QuarantineNotice)` is a durable record of a quarantine and runs inside the quarantine transaction, under the exclusive guard, after `<db>.quarantine-journal` is written and before the first file moves. The notice names every move (`QuarantineNotice::moves`, final destination names), why (`reason`, `kind`) and whether it announces an interrupted quarantine the open is about to finish (`resumed`). `Err(reason)` abandons the quarantine with nothing moved and fails the open. A process death after the notice leaves the host record and the journal; the next open announces it again (`resumed`) and then finishes or undoes it, so the callback must be idempotent by destination. App state bound to a quarantine therefore cannot be lost to a crash.
  - `with_legacy_journal(Arc<dyn LegacyQuarantineJournal>)`: adopts a quarantine record the host kept in its own format before `<db>.quarantine-journal` existed. Before anything else on open, `pending(db)` returns the recorded moves; those whose source is the main file or a sidecar are validated, then finished or rolled back under the exclusive guard (idempotent; a destination that is the same file as its source, under two distinct directory entries, loses the source name; two different files fail closed with both kept; any failure rolls the whole set back to its live names), then `settled(db, consumed, landed)` lets the host drop them from its record. An empty record takes no guard and writes nothing; a record that cannot be read fails the open with every file kept.
  - `with_orphan_sidecars(true)`: a `-wal`, `-shm` or `-journal` with content beside a main file that is missing or zero-length is renamed to `<sidecar name><suffix>` (the policy's `quarantine_stamp`, `-1`, `-2`, ... when taken) before anything opens. The whole move list is written atomically to `<db>.orphan-quarantine` first, then announced through the notice (`QuarantineKind::OrphanSidecars`, `reason: None`), then moved, then the list is removed. A list found on a later open is validated, announced again (`resumed`), finished and removed, whatever the switch says, so a stop after the first move leaves no live sidecar behind. SQLite deletes a write-ahead log found beside a missing main file when it creates the new database, so committed rows there would be lost. Never attempted beside an unresolved transition journal, and nothing is deleted.
- `MigrateOptions::backup_name: Option<BackupName>` (`Arc<dyn Fn(i64, i64) -> String + Send + Sync>`) names the pre-migration backup (default `<db>.pre-v<target>.bak`; a name that is not a plain file name, or is the database, a live sidecar or a recovery file beside it, is refused before the backup is made). `MigrateOptions::verify_backup: Option<VerifyBackup>` (`Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>`, so an owner can hold a key, a message count or a free-space floor) checks the backup before the first step; a failure stops the migration and keeps the backup. `MigrateOptions::backup_retention: Option<usize>` keeps only the newest `n` `<db>.pre-*.bak` backups after each backup (best effort; default keeps all).
- `write_pending_marker(db, from, to)` writes the `<db>.migrating` marker atomically with the pid and `started_at_unix`, the same file `migrate` writes. `pending_marker_started_at(db)` returns its start time (`0` for a marker written before the time was recorded); `PendingMarker` keeps its three fields.
- `stored_version_is_newer(conn, storage, migrations)` reports whether the stored version is above the newest migration, reading only.
- `checkpoint_restart(conn)` is `PRAGMA wal_checkpoint(RESTART)`. `WalCheckpointJob` (with `WalCheckpointPolicy`) is a caller-driven checkpoint job: `note_activity` on each use, and `tick(conn)` from the loop or timer the owner already runs. PASSIVE once the `-wal` reaches `passive_above_bytes`; RESTART once it reaches `restart_above_bytes` and the database has been idle for `quiet_for`. A tick is single-flight. The crate starts no thread.
- `rightkit_db::Zeroizing` re-exports `zeroize::Zeroizing`, the wrapper of the key fields and of the `open_writer_with_key_candidates` slice, so callers need no `zeroize` dependency.
- `restore_database(options, replacement, &RestoreOptions, lock_options)` is `replace_database` for a restore that must not lose the old store: the previous file and its sidecars are kept at `<db>.pre-restore-<ms>` (the path is in the returned `RestoreReceipt`), a failed placement or `RestoreOptions::verify` puts them back and keeps the bad copy at `<db>.restore-failed-<ms>`, and a crash mid-quarantine is finished by `recover_interrupted_restore` (call it before opening the store; a restore calls it first). `restore_database_locked` is the same under a held `StoreLock::exclusive`.

## Platform support

- Unix: descriptor-relative file handling through `rightkit-fs`.
- Windows: the same database API. SQLCipher provider choice is the main per-OS difference (see Cargo features).
- Apple: `sqlcipher-system` uses CommonCrypto.

## Verification

Tests: `tests/contract.rs`, `tests/e2e.rs`, `tests/journal_fallback.rs`, `tests/membrane.rs`, `tests/read_pool.rs`.

## Version and changes

Published version: see [INDEX.md](../../INDEX.md). Release notes: [CHANGELOG.md](CHANGELOG.md).

Publish only through the RightKit release command:

```text
right-release publish cargo --crate rightkit-db
```
