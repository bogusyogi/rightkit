# rightkit-social-store

The social channel store: one SQLite database, its numbered schema migrations (1 to 44) and open path, and
verified backup and restore of it over `rightkit-db` and `rightkit-fs`.

Moved into RightKit from PostRight (postright-engine `channels.rs` open path and migration list, `backup.rs`, and
`postright-protocol` `backup.rs`) on 2026-12-24.

## The list

One owner for the whole schema, because channel-scoped tables reference each other across features. The numbers,
SQL and order of released steps are fixed: existing stores are at those numbers. A change is a new step after the
last one. A test pins the SHA-256 of the SQL.

Step 5 creates the publish job table and is supplied by the application (`ChannelStore::publish_jobs`), because
its layout is the publish store's `rightkit-job-queue` table. The spend ledger's tables are created by
`rightkit-spend` before the list runs.

## Use

```rust,ignore
const STORE: ChannelStore = ChannelStore { db_file: "...", publish_jobs: create_job_table };
const BACKUPS: StoreBackups = StoreBackups { store: STORE, /* file names, format strings, engine version */ };

BACKUPS.hold_shared(store_dir)?;            // once per process, before the first open
let (conn, report) = STORE.open(store_dir)?;
BACKUPS.dispatch(store_dir, method, input)?; // the methods in METHODS; WRITE_METHODS for dry runs
```

File names and format strings are read back from existing backups and receipts: an application with backups
already on disk must pass the values it used.

## Backup and restore

`store.backup` snapshots the live database with SQLite's online backup API, verifies the copy (size, digest,
integrity, schema version, per-table row counts) and writes the manifest last. `store.restore` verifies the
backup, stages and migrates a copy before touching the live store, keeps the replaced store at
`<db>.pre-restore-<ms>`, rolls back on failure and writes a receipt. The live store is never deleted.

Errors are a code and a message: `bad_input`, `backup_inside_store`, `backup_target_exists`, `backup_no_store`,
`backup_failed`, `backup_invalid`, `backup_missing`, `confirmation_required`, `schema_too_new`, `store_busy`,
`restore_in_progress`, `restore_failed`, `restore_receipt_failed`, `restore_recovery_failed`, `store_fence_lost`,
`io_error`, `db_error`, `internal`, `unknown_method`.

## Publish store

`PublishStore::new(conn, PublishHost { require_role, erase_rows })` implements `ChannelLookup`, `WriteTxn`,
`PublishJobStore`, `PublishQueueStore`, `CalendarReader`, `PublishQuotaStore`, `MachineStore`, `AccountStore`
and `DeletionStore` of `rightkit-social-publish`. Pass `create_job_table` to `ChannelStore` as `publish_jobs`.
`StorePublishGate` is the publish gate: the host gives it a `rightkit-text-gate` `GateHost`, its `GateNames`
and a `PublishClaimReview`.

## Limits

- The whole snapshot copy is bounded by the database busy timeout (five seconds by default, as
  `rightkit_db::online_backup_to` documents), so a very large store on a slow disk can fail with `backup_failed`.
- The shared store lock is advisory: a process that does not call `hold_shared` is not fenced.
