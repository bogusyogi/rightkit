//! The list's SQL is pinned, an existing store opens without DDL, and backups made at the current or an older
//! schema restore. All names and rows here are made up.

use std::collections::BTreeMap;
use std::path::Path;

use rightkit_db::rusqlite::{self, Connection};
use rightkit_db::{DbOptions, MigrateOptions, Step};
use serde_json::{json, Value};

use crate::restore::restore_journal;
use crate::{schema, ChannelStore, StoreBackups, SCHEMA_VERSION};

/// The least of the publish job table that the later steps need: the key they reference and the column v24 reads.
fn job_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE publish_jobs (job_id TEXT PRIMARY KEY, status TEXT NOT NULL);")
}

const BACKUPS: StoreBackups = StoreBackups {
    store: ChannelStore {
        db_file: "made-up.sqlite",
        publish_jobs: job_table,
    },
    snapshot_file: "made-up.snapshot.sqlite",
    manifest_file: "made-up.manifest.json",
    receipt_dir: "restore-receipts",
    manifest_format: "made-up-backup.v1",
    receipt_format: "made-up-restore-receipt.v1",
    engine_version: "0.0.0",
};

const NOW: &str = "2026-01-02T03:04:05Z";

fn add_channel(conn: &Connection, account: &str) {
    conn.execute(
        "INSERT INTO channels (venture, channel, account, brand_code, monetised, asset_rights)
         VALUES ('v', 'c', ?1, 'b', 0, 'own')",
        [account],
    )
    .unwrap();
}

fn count(path: &Path, table: &str) -> i64 {
    let conn = DbOptions::new(path).open_read_only().unwrap();
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// SQLite's schema cookie: it changes on every DDL statement that changes the schema.
fn schema_cookie(path: &Path) -> i64 {
    let conn = DbOptions::new(path).open_read_only().unwrap();
    conn.query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap()
}

fn restore(root: &Path, dir: &Path) -> Value {
    BACKUPS
        .dispatch(
            root,
            "store.restore",
            json!({ "dir": dir, "confirm_replace": true, "now": NOW }),
        )
        .unwrap()
}

#[test]
fn the_list_is_contiguous_and_its_sql_is_unchanged() {
    let steps = schema::migrations(job_table);
    assert_eq!(steps.len() as i64, SCHEMA_VERSION);
    let mut text = String::new();
    for (index, step) in steps.iter().enumerate() {
        assert_eq!(step.version, index as i64 + 1);
        match &step.up {
            Step::Sql(sql) => text.push_str(&format!("{}\n{sql}\0", step.version)),
            Step::Code(_) => assert_eq!(step.version, 5),
        }
    }
    // SHA-256 over the 43 SQL steps as the application shipped them before the move.
    assert_eq!(
        rightkit_fs::digest::sha256_bytes(text.as_bytes()),
        "af0f26b2c9cf5cb32d7e02381cd2cdbb7751c0b43e7f7b7b9ea9651093c79e9b"
    );
}

#[test]
fn an_existing_store_opens_without_ddl() {
    let root = tempfile::tempdir().unwrap();
    let (conn, report) = BACKUPS.store.open(root.path()).unwrap();
    assert_eq!(report.to, SCHEMA_VERSION);
    add_channel(&conn, "a");
    drop(conn);
    let live = BACKUPS.store.db_path(root.path());
    let cookie = schema_cookie(&live);

    let (conn, report) = BACKUPS.store.open(root.path()).unwrap();
    drop(conn);
    assert_eq!(report.from, SCHEMA_VERSION);
    assert!(report.applied.is_empty());
    assert_eq!(report.backup, None);
    assert_eq!(schema_cookie(&live), cookie);
    assert_eq!(count(&live, "channels"), 1);
}

#[test]
fn a_backup_restores_and_the_replaced_store_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("backup");
    let (conn, _) = BACKUPS.store.open(root.path()).unwrap();
    add_channel(&conn, "a");
    drop(conn);
    BACKUPS
        .dispatch(
            root.path(),
            "store.backup",
            json!({ "dir": dir, "now": NOW }),
        )
        .unwrap();
    let (conn, _) = BACKUPS.store.open(root.path()).unwrap();
    add_channel(&conn, "after-backup");
    drop(conn);

    let done = restore(root.path(), &dir);

    assert_eq!(count(&BACKUPS.store.db_path(root.path()), "channels"), 1);
    let previous = done["previous_store"].as_str().unwrap();
    assert_eq!(count(Path::new(previous), "channels"), 2);
    let listed = BACKUPS
        .dispatch(root.path(), "store.restore_receipts", json!({}))
        .unwrap();
    assert_eq!(listed["receipts"][0]["receipt_id"], done["receipt_id"]);
}

#[test]
fn a_hand_written_manifest_of_an_older_schema_restores_and_migrates() {
    let root = tempfile::tempdir().unwrap();
    let old = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    // A store as a build with only the first sixteen steps left it: v17 rebuilds `proofs`.
    let options = DbOptions::new(old.path().join("old.sqlite"));
    let steps = schema::migrations(job_table);
    let (source, _) = options
        .open_writer_migrated(&steps[..16], &MigrateOptions::default())
        .unwrap();
    add_channel(&source, "a");
    source
        .execute(
            "INSERT INTO proofs (venture, channel, account, answer_id, proof_id, status, subject, value_json,
                units, origin, observed_from, observed_to, source_excerpt)
             VALUES ('v', 'c', 'a', 'q1', 'p1', 'collected', 's', '1', 'u', 'o', 'f', 't', 'e')",
            [],
        )
        .unwrap();
    let snapshot = dir.path().join(BACKUPS.snapshot_file);
    rightkit_db::online_backup_to(&options, &source, &snapshot, None).unwrap();
    let mut counts = BTreeMap::new();
    let tables: Vec<String> = source
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND substr(name, 1, 7) <> 'sqlite_'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for table in tables {
        let n: i64 = source
            .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
                r.get(0)
            })
            .unwrap();
        counts.insert(table, n);
    }
    let (digest, size) = rightkit_fs::digest::sha256_file_with_len(&snapshot).unwrap();
    // The field names existing manifests use, spelled out so that a renamed field fails here.
    let manifest = json!({
        "format": BACKUPS.manifest_format,
        "schema_version": 16,
        "snapshot_file": BACKUPS.snapshot_file,
        "digest": format!("sha256:{digest}"),
        "size_bytes": size,
        "table_counts": counts,
        "engine_version": "0.0.0",
        "created_at": NOW,
    });
    std::fs::write(
        dir.path().join(BACKUPS.manifest_file),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let done = restore(root.path(), dir.path());

    assert_eq!(done["schema_after"], json!(SCHEMA_VERSION));
    assert_eq!(done["previous_store"], Value::Null);
    let live = BACKUPS.store.db_path(root.path());
    assert_eq!(count(&live, "channels"), 1);
    assert_eq!(count(&live, "proofs"), 1);
}

// The backup holds an approval for an entry that was posted afterwards: publishing needs `approved`.
#[test]
fn a_restored_old_backup_does_not_keep_an_approval_to_post() {
    let root = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("backup");
    let (conn, _) = BACKUPS.store.open(root.path()).unwrap();
    add_channel(&conn, "a");
    conn.execute_batch(
        "INSERT INTO briefs (venture, channel, account, brief_id, revision, brief_type, title, payload_json,
             created_at)
         VALUES ('v', 'c', 'a', 'b1', 1, 't', 't', '{}', 'n');
         INSERT INTO calendar_entries (venture, channel, account, entry_id, brief_id, brief_revision, platform,
             format, caption, media_json, scheduled_at, timezone, local_time, state, revision, approval_state,
             approved_entry_revision, approved_by, updated_at)
         VALUES ('v', 'c', 'a', 'e1', 'b1', 1, 'p', 'f', 'x', '[]', 'n', 'UTC', 'n', 'scheduled', 1, 'approved',
             1, 'me', 'n');",
    )
    .unwrap();
    drop(conn);
    BACKUPS
        .dispatch(
            root.path(),
            "store.backup",
            json!({ "dir": dir, "now": NOW }),
        )
        .unwrap();

    restore(root.path(), &dir);

    let live = BACKUPS.store.db_path(root.path());
    let conn = DbOptions::new(&live).open_read_only().unwrap();
    let approval: String = conn
        .query_row("SELECT approval_state FROM calendar_entries", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(approval, "invalidated");
}

#[test]
fn a_restore_needs_the_exact_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let error = BACKUPS
        .dispatch(
            root.path(),
            "store.restore",
            json!({ "dir": "/nowhere", "confirm_replace": "true" }),
        )
        .unwrap_err();
    assert_eq!(error.0, "confirmation_required");
}

#[test]
fn journal_name_matches_the_owner() {
    let root = tempfile::tempdir().unwrap();
    let journal = restore_journal(&BACKUPS.store.db_path(root.path()));
    // A journal of a restore that had no previous store: the owner's recovery only removes it.
    std::fs::write(
        &journal,
        "rightkit-db-restore.v1\nstate=placed\nprevious=none\n",
    )
    .unwrap();
    BACKUPS.recover_interrupted(root.path()).unwrap();
    assert!(!journal.exists());
}
