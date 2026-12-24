//! The erase list against the whole schema, and the erase against a store with a row in every table that
//! belongs to a whole scope.

use std::collections::BTreeSet;

use rightkit_db::rusqlite::{self, Connection};
use rightkit_social_publish::protocol::Scope;

use super::{erase_rows, erase_steps, ERASE_KEPT};
use crate::ChannelStore;

/// Tables that hold no scope of their own and that an erase does not delete from.
const UNSCOPED: &[&str] = &[
    "acquisition_media_receipts",
    "deletion_requests",
    "dispatch_actual_reports",
    "inbox_deliveries",
    "inbox_refusals",
    "price_rows",
    "reservation_overrides",
    "review_devices",
    "rightkit_spend_meta",
    "route_safety_factors",
];

/// Every table an erase takes with a scope's last account, and how to count one account's rows in it.
const WHOLE_SCOPE: &[(&str, &str)] = &[
    ("campaigns", "account = '{a}'"),
    ("content_primary_metrics", "account = '{a}'"),
    ("content_variants", "account = '{a}'"),
    ("content_records", "account = '{a}'"),
    ("hook_test_openings", "account = '{a}'"),
    ("hook_test_sets", "account = '{a}'"),
    ("research_digests", "account = '{a}'"),
    ("digest_slot_reservations", "account = '{a}'"),
    ("reddit_threads", "account = '{a}'"),
    ("gate_records", "account = '{a}'"),
    ("gate_policies", "account = '{a}'"),
    ("trigger_rate", "account = '{a}'"),
    ("review_device_accounts", "account = '{a}'"),
    ("acquisition_playbooks", "account = '{a}'"),
    ("acquisition_correlations", "account = '{a}'"),
    ("acquisition_labels", "account = '{a}'"),
    ("acquisition_transcripts", "account = '{a}'"),
    ("acquisition_counters", "account = '{a}'"),
    ("acquisition_items", "account = '{a}'"),
    ("acquisition_stages", "account = '{a}'"),
    ("acquisition_catalogues", "request_id = 'req-{a}'"),
    ("acquisition_requests", "account = '{a}'"),
    ("acquisition_approvals", "account = '{a}'"),
];

/// One row in each of the tables above, their parents, and some rows that stay.
const ROWS: &str = "
INSERT INTO channels VALUES ('v', 'c', '{a}', 'b', 0, 'own');
INSERT INTO campaigns VALUES ('v', 'c', '{a}', 'camp', 'n', 'u', 1, 't', 't');
INSERT INTO tracked_links VALUES ('v', 'c', '{a}', 'link', 'camp', 'var', 'x', 'd', NULL, 's', 'm', 'c', 'o', 'f', 't');
INSERT INTO content_records VALUES ('v', 'c', '{a}', 'content', 't', 'm', 'c', 0, 0, NULL, 'active', NULL, 1, 't', 't');
INSERT INTO content_variants VALUES ('v', 'c', '{a}', 'variant', 'content', 'caption', 't', 't');
INSERT INTO content_occurrences VALUES ('v', 'c', '{a}', 'occ', 'content', 'x', NULL, NULL, NULL, 't', 'planned', NULL, 't', 't');
INSERT INTO content_primary_metrics VALUES ('v', 'c', '{a}', 'content', 'views', 'lifetime', 't');
INSERT INTO hook_test_sets VALUES ('v', 'c', '{a}', 'set', 'brief', 'body', 2, 'views', 'lifetime', 'open', NULL, 1, NULL, 't', 't');
INSERT INTO hook_test_openings (venture, channel, account, set_id, opening_index, text) VALUES ('v', 'c', '{a}', 'set', 1, 'o');
INSERT INTO research_digests VALUES ('v', 'c', '{a}', 'digest', 'd', '[]', 't');
INSERT INTO digest_slot_reservations VALUES ('v', 'c', '{a}', 't', 'digest', 'entry', 'unwritten', 't');
INSERT INTO reddit_threads VALUES ('v', 'c', '{a}', 'thread', 's', 't', 'a', 'p', 't', 1, 0, 't');
INSERT INTO gate_policies VALUES ('v', 'c', '{a}', 1, '{}', 't');
INSERT INTO gate_records VALUES ('v', 'c', '{a}', 1, 'subject', 'hash', 1, 'pass', '{}', 't');
INSERT INTO trigger_rate VALUES ('v', 'c', '{a}', 1, 't');
INSERT INTO review_devices (device_id, label, token_hmac, issued_at) VALUES ('device-{a}', 'l', 'hmac-{a}', 't');
INSERT INTO review_device_accounts VALUES ('device-{a}', 'v', 'c', '{a}', 'reviewed');
INSERT INTO acquisition_approvals VALUES ('ap-{a}', 'v', 'c', '{a}', 'youtube', 'h', 'u', 'f', 't', 1, 'by', 'ref', 't');
INSERT INTO acquisition_requests VALUES ('req-{a}', 'v', 'c', '{a}', 'youtube', 'h', 'u', 'f', 't', 1, 'none', 'ap-{a}', 't');
INSERT INTO acquisition_catalogues VALUES ('req-{a}', 'cat', 'ok', 0, 't', '{}', '[]', 'hash', 't');
INSERT INTO acquisition_items (venture, channel, account, platform, item_id, request_id, status)
    VALUES ('v', 'c', '{a}', 'youtube', 'item', 'req-{a}', 'ok');
INSERT INTO acquisition_counters VALUES ('v', 'c', '{a}', 'youtube', 'item', 'plays', 1, NULL, 't', 'm', 's', 't', NULL, 1, 1);
INSERT INTO acquisition_media VALUES ('gone-{a}', 'v', 'c', '{a}', 'youtube', 'item', 'b1', 1, 1.0, 'p', 't', 't', 'analysis_only', 't');
INSERT INTO acquisition_media VALUES ('live-{a}', 'v', 'c', '{a}', 'youtube', 'item', 'b2', 1, 1.0, 'p', 't', 't', 'analysis_only', NULL);
INSERT INTO acquisition_media_receipts (media_id, blake3, deleted_at, reason) VALUES ('gone-{a}', 'b1', 't', 'r');
INSERT INTO acquisition_transcripts (venture, channel, account, platform, item_id, transcript_id, media_blake3, engine_json, text, words_json)
    VALUES ('v', 'c', '{a}', 'youtube', 'item', 'tr', 'b2', '{}', 'words', '[]');
INSERT INTO acquisition_labels VALUES ('v', 'c', '{a}', 'youtube', 'item', '{}', '{}', 't', 'tr');
INSERT INTO acquisition_correlations VALUES ('v', 'c', '{a}', 'youtube', 'item', 1, '{}', '{}', 't');
INSERT INTO acquisition_playbooks VALUES ('book-{a}', 'v', 'c', '{a}', 'n', 'req-{a}', 'ok', 1, 1, NULL, '[]', '[]', '{}', '{}', '{}', 't');
INSERT INTO acquisition_stages (venture, channel, account, run_id, stage, request_id, input_hash, output_hash, status, detail_json, started_at, finished_at)
    VALUES ('v', 'c', '{a}', 'run', 'catalogue', 'req-{a}', 'i', 'o', 'ok', '{}', 't', 't');
INSERT INTO typed_briefs VALUES ('v', 'c', '{a}', 'brief', 'explainer', 'h', 'b', 'd', 1, 't', 't');
INSERT INTO channel_memory_revisions VALUES ('v', 'c', '{a}', 1, NULL, 'adrian', 't', 'h', '{}');
";

const ACCOUNT: &str = "
INSERT INTO accounts (venture, channel, account, platform, handle, display_name, account_kind, connection_state,
    sandbox_mechanics, review_submission, audience_visible, revision, updated_at)
VALUES ('v', 'c', '{a}', '{p}', 'h', '', 'unknown', 'not_connected', 'not_started', 'not_started', 'not_started', 1, 't')";

/// The parts of the publish job table and its side tables that the later steps and the erase use.
fn job_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE publish_jobs (job_id TEXT PRIMARY KEY, venture TEXT NOT NULL, channel TEXT NOT NULL,
             account TEXT NOT NULL, platform TEXT NOT NULL, status TEXT NOT NULL);
         CREATE TABLE job_events (job_id TEXT NOT NULL);
         CREATE TABLE rk_job_submissions (job_id TEXT NOT NULL);
         CREATE TABLE rk_job_meta (job_id TEXT PRIMARY KEY);",
    )
}

fn open() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let store = ChannelStore {
        db_file: "made-up.sqlite",
        publish_jobs: job_table,
    };
    let (conn, _) = store.open(dir.path()).unwrap();
    (dir, conn)
}

fn add(conn: &Connection, account: &str, platforms: &[&str]) {
    conn.execute_batch(&ROWS.replace("{a}", account)).unwrap();
    for platform in platforms {
        conn.execute_batch(&ACCOUNT.replace("{a}", account).replace("{p}", platform))
            .unwrap();
    }
}

fn count(conn: &Connection, table: &str, filter: &str, account: &str) -> i64 {
    let filter = filter.replace("{a}", account);
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE {filter}"),
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn erase(conn: &mut Connection, account: &str, platform: &str) {
    let scope = Scope {
        venture: "v".into(),
        channel: "c".into(),
        account: account.into(),
    };
    let tx = rightkit_db::write_txn(conn).unwrap();
    erase_rows(&tx, &scope, platform).unwrap();
    // The deferred foreign keys are checked here.
    tx.commit().unwrap();
}

#[test]
fn every_table_of_the_store_is_erased_or_kept_by_name() {
    let (_dir, conn) = open();
    let steps = erase_steps();
    let labels: BTreeSet<&str> = steps.iter().map(|(label, _)| *label).collect();
    assert_eq!(labels.len(), steps.len(), "a repeated label loses a count");
    // Only a DELETE erases: a table that a step merely updates still has to be deleted from or named.
    let deleted: BTreeSet<&str> = steps
        .iter()
        .filter_map(|(_, sql)| sql.strip_prefix("DELETE FROM "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();

    let mut stmt = conn
        .prepare(
            "SELECT name, EXISTS (SELECT 1 FROM pragma_table_info(m.name)
                 WHERE pragma_table_info.name IN ('venture', 'scope_venture'))
             FROM sqlite_master m WHERE type = 'table' AND substr(name, 1, 7) <> 'sqlite_'",
        )
        .unwrap();
    let tables: Vec<(String, bool)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();

    for (table, scoped) in &tables {
        let table = table.as_str();
        let erased = deleted.contains(table);
        let kept = ERASE_KEPT.iter().any(|(name, _)| *name == table);
        assert!(!(erased && kept), "{table} is both erased and kept");
        let unscoped = !scoped && (UNSCOPED.contains(&table) || table.starts_with("spend_"));
        assert!(
            erased || kept || unscoped,
            "{table} is new: erase it, or name it in ERASE_KEPT, or list it as unscoped if it holds no account data"
        );
    }
    for (name, _) in ERASE_KEPT {
        // The application creates the retired claim texts on first use, outside the migration list.
        assert!(
            *name == "proof_retired_claims" || tables.iter().any(|(table, _)| table == name),
            "{name} is named as kept and is no table"
        );
    }
}

#[test]
fn whole_scope_rows_go_with_the_last_account_and_only_then() {
    let (_dir, mut conn) = open();
    add(&conn, "a", &["x", "instagram"]);
    add(&conn, "other", &["x"]);
    add(&conn, "none", &[]);

    // Another account of the scope remains.
    erase(&mut conn, "a", "x");
    for (table, filter) in WHOLE_SCOPE {
        assert!(count(&conn, table, filter, "a") > 0, "{table} went early");
    }

    // A platform with no stored account erases nothing of the whole scope.
    erase(&mut conn, "none", "x");
    for (table, filter) in WHOLE_SCOPE {
        assert!(count(&conn, table, filter, "none") > 0, "{table} went");
    }

    erase(&mut conn, "a", "instagram");
    for (table, filter) in WHOLE_SCOPE {
        assert_eq!(count(&conn, table, filter, "a"), 0, "{table} stayed");
        assert!(
            count(&conn, table, filter, "other") > 0,
            "{table} of another scope went"
        );
    }
    // The media row whose file is still on disk stays, and so do its deletion receipt and the kept tables.
    assert_eq!(
        count(&conn, "acquisition_media", "media_id = 'live-{a}'", "a"),
        1
    );
    assert_eq!(
        count(&conn, "acquisition_media", "media_id = 'gone-{a}'", "a"),
        0
    );
    assert_eq!(
        count(
            &conn,
            "acquisition_media_receipts",
            "media_id = 'gone-{a}'",
            "a"
        ),
        1
    );
    for table in ["channels", "typed_briefs", "channel_memory_revisions"] {
        assert_eq!(count(&conn, table, "account = '{a}'", "a"), 1, "{table}");
    }
}

#[test]
fn a_row_of_another_platform_keeps_its_parent_so_the_erase_still_commits() {
    let (_dir, mut conn) = open();
    // The link and the occurrence are on `x`, which has no stored account here.
    add(&conn, "a", &["instagram"]);
    erase(&mut conn, "a", "instagram");
    for table in [
        "campaigns",
        "content_records",
        "content_variants",
        "content_primary_metrics",
    ] {
        assert_eq!(count(&conn, table, "account = '{a}'", "a"), 1, "{table}");
    }
    assert_eq!(count(&conn, "reddit_threads", "account = '{a}'", "a"), 0);
}
