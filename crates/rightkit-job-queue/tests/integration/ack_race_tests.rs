#![cfg(feature = "store")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rightkit_job_queue::rusqlite::Connection;
use rightkit_job_queue::{JobStore, NewJob, StoreConfig};
use serde_json::json;

/// The first consumer's ack lands after the second call has read the row as unacknowledged and
/// before it writes: `ack` asks the store's clock for `acked_at` exactly there.
#[test]
fn a_concurrent_ack_does_not_overwrite_the_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.db");
    let armed = Arc::new(AtomicBool::new(false));
    let clock = {
        let (armed, path) = (armed.clone(), path.clone());
        move || {
            if armed.swap(false, Ordering::SeqCst) {
                let first = Connection::open(&path).unwrap();
                let won = first
                    .execute(
                        "UPDATE jobs SET acked_by='first', acked_at='first-time' \
                             WHERE acked_by IS NULL",
                        [],
                    )
                    .unwrap();
                assert_eq!(won, 1);
            }
            "2026-01-01T00:00:00Z".to_string()
        }
    };
    let store = JobStore::open_configured(&path, StoreConfig::default().clock(clock)).unwrap();
    let new = NewJob {
        request_id: None,
        kind: "scan".into(),
        request: json!({}),
    };
    let id = store.submit(&new).unwrap().0.job_id;
    store.complete(&id, &json!({})).unwrap();

    armed.store(true, Ordering::SeqCst);
    let loser = store.ack(&id, "second").unwrap();

    assert!(!armed.load(Ordering::SeqCst), "the first ack never ran");
    assert_eq!(loser.acked_by.as_deref(), Some("first"));
    assert_eq!(loser.acked_at.as_deref(), Some("first-time"));
}
