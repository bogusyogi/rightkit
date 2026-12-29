//! The SQLite history store against a fresh reload of the same file, and the JSON store's writes.
//! Temporary folders only.
#![cfg(feature = "store")]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_db::rusqlite::Connection;
use rightkit_transcript_library::delivery::{
    draft_delivery_id, DeliveryOutcome, DeliveryRecord, TargetSnapshot,
};
use rightkit_transcript_library::file_store::FileHistoryStore;
use rightkit_transcript_library::history::{
    HistoryFilter, HistoryOrigin, HistoryQuery, HistoryStore, MemoryHistoryStore,
    ScopedDeleteOutcome, ScopedUpdateOutcome, MAX_HISTORY_ITEMS, MAX_HISTORY_PAGE_SIZE,
};
use rightkit_transcript_library::store::DeliveryHistoryStore;

const ALL_ORIGINS: [HistoryOrigin; 4] = [
    HistoryOrigin::Mac,
    HistoryOrigin::IPhone,
    HistoryOrigin::Watch,
    HistoryOrigin::Unknown,
];

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rightkit-transcript-store-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn open(&self) -> DeliveryHistoryStore {
        let conn = Connection::open(self.path("history.sqlite")).expect("open database");
        DeliveryHistoryStore::open_connection(conn, &self.path("history.json"), |_, _| {})
            .expect("open store")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn record_at(id: &str, text: &str, delivered_at_ms: u64) -> DeliveryRecord {
    let mut record =
        DeliveryRecord::new(id, text, DeliveryOutcome::Pasted, TargetSnapshot::empty());
    record.delivered_at_ms = delivered_at_ms;
    record
}

fn ids(records: &[DeliveryRecord]) -> Vec<&str> {
    records
        .iter()
        .map(|record| record.delivery_id.as_str())
        .collect()
}

fn assert_matches_fresh_reload(store: &DeliveryHistoryStore, folder: &Folder) {
    let reloaded = folder.open();
    assert_eq!(store.recent(), reloaded.recent());
}

#[test]
fn open_and_delivery_round_trip() {
    let folder = Folder::new();
    let mut store = folder.open();
    store
        .push(record_at("round-trip", "delivered text", 1_000))
        .unwrap();
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn push_matches_fresh_reload_newest_first() {
    let folder = Folder::new();
    let mut store = folder.open();
    store.push(record_at("delivery-1", "first", 1_000)).unwrap();
    store
        .push(record_at("delivery-2", "second", 2_000))
        .unwrap();
    store.push(record_at("delivery-3", "third", 3_000)).unwrap();

    assert_eq!(
        ids(store.recent()),
        ["delivery-3", "delivery-2", "delivery-1"]
    );
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn equal_timestamps_have_deterministic_delivery_id_tiebreaker() {
    let folder = Folder::new();
    let mut store = folder.open();
    store
        .push_batch(vec![
            record_at("delivery-1", "first", 1_000),
            record_at("delivery-3", "third", 1_000),
            record_at("delivery-2", "second", 1_000),
        ])
        .unwrap();

    assert_eq!(
        ids(store.recent()),
        ["delivery-3", "delivery-2", "delivery-1"]
    );
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn push_with_same_delivery_id_replaces_in_place() {
    let folder = Folder::new();
    let mut store = folder.open();
    store
        .push(record_at("delivery-1", "original", 1_000))
        .unwrap();
    store
        .push(record_at("delivery-2", "second", 2_000))
        .unwrap();
    store
        .push(record_at("delivery-1", "updated", 3_000))
        .unwrap();

    assert_eq!(
        store.recent().len(),
        2,
        "duplicate delivery_id must not double-insert"
    );
    assert_eq!(store.recent()[0].delivery_id, "delivery-1");
    assert_eq!(store.recent()[0].transcript, "updated");
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn push_batch_commits_replacements_with_fresh_reload_order() {
    let folder = Folder::new();
    let mut store = folder.open();
    store.push(record_at("delivery-1", "old", 1_000)).unwrap();
    store
        .push_batch(vec![
            record_at("delivery-2", "middle", 2_000),
            record_at("delivery-1", "new", 3_000),
            record_at("delivery-3", "newest", 4_000),
        ])
        .unwrap();

    assert_eq!(store.recent().len(), 3);
    assert_eq!(store.recent()[0].delivery_id, "delivery-3");
    assert_eq!(store.recent()[1].delivery_id, "delivery-1");
    assert_eq!(store.recent()[1].transcript, "new");
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn update_transcript_matches_fresh_reload() {
    let folder = Folder::new();
    let mut store = folder.open();
    store.push(record_at("delivery-1", "first", 1_000)).unwrap();
    store
        .push(record_at("delivery-2", "second", 2_000))
        .unwrap();

    assert!(store
        .update_transcript("delivery-1", "first-corrected".to_string())
        .unwrap());
    assert_eq!(
        store.find("delivery-1").unwrap().transcript,
        "first-corrected"
    );
    assert_matches_fresh_reload(&store, &folder);

    assert!(!store
        .update_transcript("does-not-exist", "noop".to_string())
        .unwrap());
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn delete_matches_fresh_reload() {
    let folder = Folder::new();
    let mut store = folder.open();
    store.push(record_at("delivery-1", "first", 1_000)).unwrap();
    store
        .push(record_at("delivery-2", "second", 2_000))
        .unwrap();
    store.push(record_at("delivery-3", "third", 3_000)).unwrap();

    assert!(store.delete("delivery-2").unwrap());
    assert_eq!(ids(store.recent()), ["delivery-3", "delivery-1"]);
    assert_matches_fresh_reload(&store, &folder);

    assert!(
        !store.delete("delivery-2").unwrap(),
        "deleting again should report no change"
    );
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn clear_matches_fresh_reload() {
    let folder = Folder::new();
    let mut store = folder.open();
    store.push(record_at("delivery-1", "first", 1_000)).unwrap();
    store
        .push(record_at("delivery-2", "second", 2_000))
        .unwrap();

    store.clear().unwrap();
    assert!(store.recent().is_empty());
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn query_searches_and_paginates_beyond_recent_cache_cap() {
    let folder = Folder::new();
    let mut store = folder.open();
    for index in 0..(MAX_HISTORY_ITEMS + 25) {
        store
            .push(record_at(
                &format!("delivery-{index}"),
                &format!("searchable transcript {index}"),
                index as u64,
            ))
            .unwrap();
    }
    assert_eq!(store.recent().len(), MAX_HISTORY_ITEMS);

    let page = store
        .query(&HistoryQuery {
            filter: HistoryFilter {
                search: "searchable transcript".to_string(),
                ..HistoryFilter::default()
            },
            offset: MAX_HISTORY_ITEMS as u32,
            limit: 50,
        })
        .unwrap();
    assert_eq!(page.total, MAX_HISTORY_ITEMS + 25);
    assert_eq!(page.items.len(), 25);
    assert_eq!(page.items.last().unwrap().delivery_id, "delivery-0");
    assert!(!page.has_more);
}

/// Rows older than the newest `MAX_HISTORY_ITEMS` show in `query`, so they must also be found,
/// edited and deleted.
#[test]
fn scoped_update_and_delete_reach_rows_beyond_recent_cache_cap() {
    let folder = Folder::new();
    let mut store = folder.open();
    for index in 0..(MAX_HISTORY_ITEMS + 5) {
        store
            .push(record_at(
                &format!("delivery-{index}"),
                "old text",
                index as u64,
            ))
            .unwrap();
    }
    assert!(store.recent().iter().all(|r| r.delivery_id != "delivery-0"));
    assert_eq!(store.find("delivery-0").unwrap().transcript, "old text");
    assert!(store.find("delivery-missing").is_none());

    assert_eq!(
        store
            .update_transcript_scoped("delivery-1", "edited".to_string(), &ALL_ORIGINS)
            .unwrap(),
        ScopedUpdateOutcome::Updated
    );
    assert_eq!(store.find("delivery-1").unwrap().transcript, "edited");

    assert_eq!(
        store.delete_scoped("delivery-0", &ALL_ORIGINS).unwrap(),
        ScopedDeleteOutcome::Deleted
    );
    assert!(store.find("delivery-0").is_none());
    let reopened = folder.open();
    assert!(reopened.find("delivery-0").is_none());
    assert_eq!(reopened.find("delivery-1").unwrap().transcript, "edited");
}

#[test]
fn query_with_default_filter_returns_pushed_records() {
    let folder = Folder::new();
    let mut store = folder.open();
    store.push(record_at("delivery-1", "first", 1_000)).unwrap();
    store
        .push(record_at("delivery-2", "second", 2_000))
        .unwrap();

    let page = store.query(&HistoryQuery::default()).unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items.len(), 2);
}

#[test]
fn prune_and_filtered_delete_update_database_and_recent_cache() {
    let folder = Folder::new();
    let mut store = folder.open();
    store
        .push(record_at("old-alpha", "alpha old", 100))
        .unwrap();
    store
        .push(record_at("new-alpha", "alpha new", 300))
        .unwrap();
    store.push(record_at("new-beta", "beta new", 400)).unwrap();

    assert_eq!(store.prune_before(200).unwrap(), 1);
    assert_eq!(ids(store.recent()), ["new-beta", "new-alpha"]);

    let deleted = store
        .delete_matching(&HistoryFilter {
            search: "alpha".to_string(),
            ..HistoryFilter::default()
        })
        .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(ids(store.recent()), ["new-beta"]);
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn finalize_session_replaces_draft_atomically() {
    let folder = Folder::new();
    let mut store = folder.open();
    store
        .upsert_draft("session-1", "partial".to_string())
        .unwrap();
    let draft_id = draft_delivery_id("session-1");
    assert!(store.find(&draft_id).is_some());

    store
        .finalize_session(&draft_id, record_at("delivery-final", "final text", 10))
        .unwrap();

    assert!(store.find(&draft_id).is_none());
    assert_eq!(
        store.find("delivery-final").unwrap().transcript,
        "final text"
    );
    assert_eq!(store.recent().len(), 1);
    assert_matches_fresh_reload(&store, &folder);
}

#[test]
fn sql_filter_hides_draft_and_cancelled_by_default() {
    let folder = Folder::new();
    let mut store = folder.open();
    store
        .upsert_draft("session-1", "in progress".to_string())
        .unwrap();
    let mut cancelled = record_at("cancelled-1", "raw text", 1_000);
    cancelled.outcome = DeliveryOutcome::Cancelled;
    store.push(cancelled).unwrap();
    store
        .push(record_at("delivered-1", "already delivered", 2_000))
        .unwrap();

    let default_page = store.query(&HistoryQuery::default()).unwrap();
    assert_eq!(default_page.total, 1);
    assert_eq!(default_page.items[0].delivery_id, "delivered-1");

    let cancelled_tab = store
        .query(&HistoryQuery {
            filter: HistoryFilter {
                cancelled_only: true,
                ..HistoryFilter::default()
            },
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(cancelled_tab.total, 1);
    assert_eq!(cancelled_tab.items[0].delivery_id, "cancelled-1");
}

thread_local! {
    static WRITE_FAILS: Cell<bool> = const { Cell::new(false) };
}

fn writer(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if WRITE_FAILS.get() {
        return Err(std::io::Error::other("injected write failure"));
    }
    std::fs::write(path, bytes)
}

fn file_store(folder: &Folder) -> FileHistoryStore {
    FileHistoryStore::open(folder.path("history.json"), writer).expect("open file store")
}

#[test]
fn draft_then_normal_delivery_leaves_exactly_one_delivered_row() {
    let folder = Folder::new();
    let mut store = file_store(&folder);
    store
        .upsert_draft("session-1", "partial transcript".to_string())
        .unwrap();
    assert_eq!(store.recent().len(), 1);

    store
        .finalize_session(
            &draft_delivery_id("session-1"),
            record_at("delivery-final-1", "partial transcript", 10),
        )
        .unwrap();

    assert_eq!(ids(store.recent()), ["delivery-final-1"]);
    assert_eq!(store.recent()[0].outcome, DeliveryOutcome::Pasted);
}

#[test]
fn draft_then_cancel_leaves_exactly_one_cancelled_row() {
    let folder = Folder::new();
    let mut store = file_store(&folder);
    store
        .upsert_draft("session-1", "partial before cancel".to_string())
        .unwrap();

    let mut cancelled = record_at("cancel-final-1", "partial before cancel", 10);
    cancelled.outcome = DeliveryOutcome::Cancelled;
    store
        .finalize_session(&draft_delivery_id("session-1"), cancelled)
        .unwrap();

    assert_eq!(ids(store.recent()), ["cancel-final-1"]);
    assert_eq!(store.recent()[0].outcome, DeliveryOutcome::Cancelled);
}

#[test]
fn failed_final_write_keeps_the_draft() {
    let folder = Folder::new();
    let mut store = file_store(&folder);
    store
        .upsert_draft("session-1", "only copy of the text".to_string())
        .unwrap();

    WRITE_FAILS.set(true);
    let result = store.finalize_session(
        &draft_delivery_id("session-1"),
        record_at("delivery-final-1", "only copy of the text", 10),
    );
    WRITE_FAILS.set(false);

    assert!(result.is_err());
    assert_eq!(
        store
            .find(&draft_delivery_id("session-1"))
            .unwrap()
            .transcript,
        "only copy of the text"
    );
}

#[test]
fn file_store_failed_replace_keeps_prior_history() {
    let folder = Folder::new();
    let mut store = file_store(&folder);
    store.push(record_at("delivery-1", "first", 1_000)).unwrap();
    let before = std::fs::read(folder.path("history.json")).unwrap();

    WRITE_FAILS.set(true);
    let result = store.push(record_at("delivery-2", "second", 2_000));
    WRITE_FAILS.set(false);

    assert!(result.is_err(), "failed replace must surface");
    assert_eq!(std::fs::read(folder.path("history.json")).unwrap(), before);
}

#[test]
fn file_history_batch_is_newest_first_even_when_arrival_is_out_of_order() {
    let folder = Folder::new();
    let mut store = file_store(&folder);
    store
        .push_batch(vec![
            record_at("delivery-1", "one", 1_000),
            record_at("delivery-3", "three", 3_000),
            record_at("delivery-2", "two", 2_000),
        ])
        .expect("batch should persist");
    assert_eq!(
        ids(store.recent()),
        ["delivery-3", "delivery-2", "delivery-1"]
    );
    assert_eq!(
        ids(file_store(&folder).recent()),
        ["delivery-3", "delivery-2", "delivery-1"]
    );
}

#[test]
fn history_query_bounded_limit_clamps_out_of_range_input() {
    let oversized = HistoryQuery {
        limit: u32::MAX,
        ..Default::default()
    };
    assert_eq!(oversized.bounded_limit(), MAX_HISTORY_PAGE_SIZE as usize);

    let zero = HistoryQuery {
        limit: 0,
        ..Default::default()
    };
    assert_eq!(zero.bounded_limit(), 1);
}

#[test]
fn empty_history_is_verified() {
    assert!(rightkit_transcript_library::history::migration_verified(
        &[],
        0
    ));
}

#[test]
fn a_bulk_delete_takes_words_and_never_field_names_in_every_store() {
    let folder = Folder::new();
    let mut raw_only = record_at("raw", "Send it to Anna.", 3_000);
    raw_only.raw_transcript = Some("um send it to anna please".to_string());
    let mut in_app = record_at("app", "Buy milk", 2_000);
    in_app.target.process_name = Some("Slack".to_string());
    let records = [
        record_at("quote", "She said \"yes\"\nand left", 1_000),
        in_app,
        raw_only,
    ];
    let mut stores: [Box<dyn HistoryStore>; 3] = [
        Box::new(folder.open()),
        Box::new(FileHistoryStore::open(folder.path("plain.json"), writer).unwrap()),
        Box::new(MemoryHistoryStore::default()),
    ];
    for store in &mut stores {
        for record in &records {
            store.push(record.clone()).unwrap();
        }
        let searching = |words: &str| HistoryFilter {
            search: words.to_string(),
            ..HistoryFilter::default()
        };
        for not_words in [
            "target",
            "name",
            "transcript",
            "delivery_id",
            "pasted",
            "null",
            "slack",
        ] {
            let filter = searching(not_words);
            assert_eq!(store.delete_matching(&filter).unwrap(), 0, "{not_words}");
        }
        for (words, id) in [
            ("MILK", "app"),
            ("please", "raw"),
            ("\"yes\"\nand", "quote"),
        ] {
            let page = store
                .query(&HistoryQuery {
                    filter: searching(words),
                    ..HistoryQuery::default()
                })
                .unwrap();
            assert_eq!(ids(&page.items), [id], "{words}");
        }
        assert_eq!(store.delete_matching(&searching("milk")).unwrap(), 1);
        assert_eq!(store.recent().len(), 2);
    }
}

#[test]
fn a_search_finds_the_app_name_but_a_bulk_delete_does_not() {
    let folder = Folder::new();
    let mut in_app = record_at("app", "Buy milk", 1_000);
    in_app.target.process_name = Some("Slack".to_string());
    let records = [
        in_app,
        record_at("text", "Ping me on Slack", 2_000),
        record_at("neither", "Call Anna", 3_000),
        record_at("quote", "She said \"yes\"\nand left", 4_000),
    ];
    let mut stores: [Box<dyn HistoryStore>; 3] = [
        Box::new(folder.open()),
        Box::new(FileHistoryStore::open(folder.path("plain.json"), writer).unwrap()),
        Box::new(MemoryHistoryStore::default()),
    ];
    for store in &mut stores {
        for record in &records {
            store.push(record.clone()).unwrap();
        }
        let searching = |words: &str| HistoryFilter {
            search: words.to_string(),
            ..HistoryFilter::default()
        };
        let found = |store: &dyn HistoryStore, words: &str| {
            store
                .query(&HistoryQuery {
                    filter: searching(words),
                    ..HistoryQuery::default()
                })
                .unwrap()
                .items
        };
        assert_eq!(ids(&found(store.as_ref(), "slack")), ["text", "app"]);
        assert_eq!(ids(&found(store.as_ref(), "\"yes\"")), ["quote"]);
        assert_eq!(ids(&found(store.as_ref(), "\"\nand")), ["quote"]);

        let scoped = store
            .delete_matching_scoped(&searching("slack"), &ALL_ORIGINS)
            .unwrap();
        assert_eq!(scoped, 1);
        assert_eq!(ids(&found(store.as_ref(), "slack")), ["app"]);
        assert_eq!(store.delete_matching(&searching("slack")).unwrap(), 0);
        assert_eq!(store.recent().len(), 3);
    }
}
