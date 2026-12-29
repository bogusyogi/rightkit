//! Every open path classifies a file that is not a database as `Corrupt`, keeps the wire code and
//! leaves the file where it was unless the recovery policy allows moving it. The file is made up
//! bytes in a temporary directory.
#![cfg(feature = "store")]

use rightkit_job_queue::db::{DbOptions, RecoveryAction, RecoveryPolicy, UnreadablePolicy};
use rightkit_job_queue::{JobStore, OpenFailure, StoreConfig};

#[test]
fn every_open_classifies_a_corrupt_file_without_reading_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("j.db");
    // A file that is not a database.
    let garbage: Vec<u8> = (0..8192u32).map(|i| (i % 251) as u8 ^ 0x5a).collect();
    std::fs::write(&path, &garbage).unwrap();
    let options = DbOptions::new(path.clone());

    let e = JobStore::open(&path).err().expect("not a database");
    assert_eq!(e.open_failure(), Some(OpenFailure::Corrupt));
    assert_eq!(e.code, "db", "the wire code is unchanged");

    let e = JobStore::open_with(&options).err().expect("not a database");
    assert_eq!(e.open_failure(), Some(OpenFailure::Corrupt));

    let e = JobStore::open_with_config(&options, StoreConfig::new())
        .err()
        .expect("not a database");
    assert_eq!(e.open_failure(), Some(OpenFailure::Corrupt));

    // A recovery policy that does not allow quarantine leaves the file and says why.
    let e = JobStore::open_recovering(&options, StoreConfig::new(), RecoveryPolicy::default())
        .err()
        .expect("not a database");
    assert_eq!(e.open_failure(), Some(OpenFailure::Corrupt));

    let e = JobStore::open_recovering_unreadable(
        &options,
        StoreConfig::new(),
        RecoveryPolicy::default(),
        UnreadablePolicy::default(),
    )
    .err()
    .expect("not a database");
    assert_eq!(e.open_failure(), Some(OpenFailure::Corrupt));
    assert_eq!(e.code, "db");
    assert_eq!(std::fs::read(&path).unwrap(), garbage, "nothing was moved");
}

#[test]
fn a_corrupt_database_is_set_aside_by_policy_and_kept_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("j.db");
    let garbage: Vec<u8> = (0..8192u32).map(|i| (i % 251) as u8 ^ 0x5a).collect();
    std::fs::write(&path, &garbage).unwrap();
    let options = DbOptions::new(path.clone());

    // The default policies move nothing and fail with the plain database code.
    let e = JobStore::open_recovering_unreadable(
        &options,
        StoreConfig::new(),
        RecoveryPolicy::default(),
        UnreadablePolicy::default(),
    )
    .err()
    .expect("a corrupt file is not opened");
    assert_eq!(e.code, "db");
    assert_eq!(std::fs::read(&path).unwrap(), garbage);

    let policy = RecoveryPolicy {
        quarantine_corrupt: true,
        ..RecoveryPolicy::default()
    };
    let (store, recovery) = JobStore::open_recovering_unreadable(
        &options,
        StoreConfig::new(),
        policy,
        UnreadablePolicy::default(),
    )
    .unwrap();
    assert_eq!(recovery.action, RecoveryAction::QuarantinedCorrupt);
    let moved = recovery.quarantined.expect("the old file was moved aside");
    assert_eq!(
        std::fs::read(&moved).unwrap(),
        garbage,
        "original bytes kept"
    );
    assert!(store
        .submit(&rightkit_job_queue::NewJob {
            request_id: None,
            kind: "scan".into(),
            request: serde_json::json!({}),
        })
        .is_ok());
}
