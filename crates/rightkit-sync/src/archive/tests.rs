use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use super::*;
use crate::cipher::{CipherKey, StaticKeys};
use crate::storage::FileStorage;
use crate::vault::{ConditionalStore, StoredObject};

/// The real directory store, whose next manifest write loses its answer or does not happen.
struct Flaky {
    inner: DirectoryStore,
    lose_answer: AtomicBool,
    fail_parts_after_first: AtomicBool,
    /// Written over the file on the next read, after `upload` has hashed it.
    rewrite: Mutex<Option<(PathBuf, Vec<u8>)>>,
}

impl ConditionalStore for Flaky {
    fn get(&self, key: &str) -> SyncResult<Option<StoredObject>> {
        if let Some((path, bytes)) = self.rewrite.lock().unwrap().take() {
            std::fs::write(path, bytes).unwrap();
        }
        self.inner.get(key)
    }
    fn put_if_absent(&self, key: &str, body: &[u8]) -> SyncResult<PutResult> {
        if self.fail_parts_after_first.load(Ordering::SeqCst) && !key.ends_with("p000000") {
            return Err(SyncError::Transient("interrupted".into()));
        }
        let result = self.inner.put_if_absent(key, body)?;
        if key.ends_with("/m") && self.lose_answer.swap(false, Ordering::SeqCst) {
            return Err(SyncError::Transient("answer lost".into()));
        }
        Ok(result)
    }
    fn put_if_match(&self, key: &str, body: &[u8], etag: &str) -> SyncResult<PutResult> {
        self.inner.put_if_match(key, body, etag)
    }
}

impl ArchiveStore for Flaky {
    fn list_page(&self, prefix: &str, cursor: Option<&str>, _: usize) -> SyncResult<ListPage> {
        self.inner.list_page(prefix, cursor, 2)
    }
    fn delete(&self, key: &str) -> SyncResult<()> {
        self.inner.delete(key)
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-archive-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store(dir: &Path) -> Arc<Flaky> {
    Arc::new(Flaky {
        inner: DirectoryStore::new(dir.join("store")),
        lose_answer: AtomicBool::new(false),
        fail_parts_after_first: AtomicBool::new(false),
        rewrite: Mutex::new(None),
    })
}

fn device(dir: &Path, name: &str, store: Arc<Flaky>) -> Archive {
    let mut archive = Archive::open(
        store,
        Arc::new(StaticKeys::new(1, CipherKey::from_bytes([7; 32]))),
        &[9; 32],
        Box::new(FileStorage::new(dir.join(name))),
    )
    .unwrap();
    archive.part_bytes = 16;
    archive
}

fn allow(archive: &mut Archive, headroom: Option<u64>) {
    archive
        .set_budget(Budget {
            enabled: true,
            account_headroom: headroom,
        })
        .unwrap();
}

fn committed(upload: Upload) -> String {
    match upload {
        Upload::Committed { id } => id,
        other => panic!("not committed: {other:?}"),
    }
}

const TEXT: &[u8] = b"made-up transcript line one\nmade-up transcript line two\n";

#[test]
fn nothing_is_sent_while_off_unknown_or_full_and_the_backlog_shows() {
    let dir = scratch("budget");
    let source = dir.join("session");
    std::fs::write(&source, TEXT).unwrap();
    let store = store(&dir);
    let mut archive = device(&dir, "ledger", store.clone());
    let try_upload = |a: &mut Archive| a.upload("scope", "s", &source, 0).unwrap();
    assert_eq!(try_upload(&mut archive), Upload::Paused(Pause::Disabled));
    allow(&mut archive, None);
    assert_eq!(
        try_upload(&mut archive),
        Upload::Paused(Pause::HeadroomUnknown)
    );
    allow(&mut archive, Some(100));
    assert_eq!(
        try_upload(&mut archive),
        Upload::Paused(Pause::BudgetExhausted)
    );
    assert!(store.list_page("", None, 9).unwrap().entries.is_empty());
    assert_eq!(archive.usage().backlog_bytes, TEXT.len() as u64);
    allow(&mut archive, Some(u64::MAX));
    assert_eq!(archive.usage().limit, PILOT_CAP_BYTES);
    let id = committed(try_upload(&mut archive));
    let once = archive.usage();
    assert_eq!(committed(try_upload(&mut archive)), id);
    assert_eq!(archive.usage(), once);
    assert_eq!(once.backlog_items, 0);
}

#[test]
fn second_device_restores_exact_bytes_after_interruption_and_a_lost_commit_answer() {
    let dir = scratch("restore");
    let source = dir.join("session");
    std::fs::write(&source, TEXT).unwrap();
    let store = store(&dir);
    let mut first = device(&dir, "a", store.clone());
    allow(&mut first, Some(1 << 20));
    store.fail_parts_after_first.store(true, Ordering::SeqCst);
    assert!(first.upload("scope", "s", &source, 0).is_err());
    assert!(first.usage().reserved > 0);
    store.fail_parts_after_first.store(false, Ordering::SeqCst);
    store.lose_answer.store(true, Ordering::SeqCst);
    let id = committed(first.upload("scope", "s", &source, 1).unwrap());
    assert_eq!(first.usage().reserved, 0);
    std::fs::remove_file(&source).unwrap();

    let mut second = device(&dir, "b", store.clone());
    let out = dir.join("restored");
    second.restore(&id, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), TEXT);
    second.reconcile(2, 1000).unwrap();
    assert_eq!(second.usage().committed, first.usage().committed);

    let objects = dir.join("store/objects/a").join(&id);
    let (one, two) = (objects.join("p000000"), objects.join("p000001"));
    let original = std::fs::read(&one).unwrap();
    let refused = |archive: &Archive| {
        std::fs::remove_file(&out).ok();
        assert!(archive.restore(&id, &out).is_err());
        assert!(!out.exists());
    };
    std::fs::copy(&two, &one).unwrap();
    refused(&second);
    std::fs::remove_file(&one).unwrap();
    refused(&second);
    let mut bad = original.clone();
    *bad.last_mut().unwrap() ^= 1;
    std::fs::write(&one, bad).unwrap();
    refused(&second);
    std::fs::write(&one, original).unwrap();
    second.restore(&id, &out).unwrap();
}

#[test]
fn abandoned_upload_is_released_and_a_deletion_beats_the_stored_copy() {
    let dir = scratch("delete");
    let source = dir.join("session");
    std::fs::write(&source, TEXT).unwrap();
    let store = store(&dir);
    let mut archive = device(&dir, "a", store.clone());
    allow(&mut archive, Some(1 << 20));
    store.fail_parts_after_first.store(true, Ordering::SeqCst);
    assert!(archive.upload("scope", "s", &source, 0).is_err());
    archive.reconcile(10, 1000).unwrap();
    assert!(archive.usage().reserved > 0);
    archive.reconcile(1000, 1000).unwrap();
    assert_eq!(archive.usage().reserved, 0);
    assert!(store.list_page("a/", None, 9).unwrap().entries.is_empty());

    store.fail_parts_after_first.store(false, Ordering::SeqCst);
    let id = committed(archive.upload("scope", "s", &source, 0).unwrap());
    assert_eq!(archive.state(&id, true, false), ArchiveState::Available);
    archive.delete(&id).unwrap();
    assert!(archive.usage().pending_cleanup > 0);
    assert_eq!(archive.state(&id, true, true), ArchiveState::Deleted);
    assert!(archive.restore(&id, &dir.join("out")).is_err());
    assert_eq!(archive.cleanup().unwrap(), 1);
    assert_eq!(
        archive.upload("scope", "s", &source, 0).unwrap(),
        Upload::Deleted { id: id.clone() }
    );
    assert_eq!(archive.usage().pending_cleanup, 0);
    assert_eq!(archive.state("00", false, false), ArchiveState::Unavailable);
}

#[test]
fn a_file_rewritten_during_upload_is_not_archived_and_harms_no_committed_copy() {
    let dir = scratch("rewrite");
    let source = dir.join("session");
    std::fs::write(&source, TEXT).unwrap();
    let store = store(&dir);
    let mut first = device(&dir, "a", store.clone());
    allow(&mut first, Some(1 << 20));
    let changed = TEXT.to_ascii_uppercase();

    *store.rewrite.lock().unwrap() = Some((source.clone(), changed.clone()));
    assert!(first.upload("scope", "s", &source, 0).is_err());
    assert_eq!(first.usage().committed, 0);
    assert!(first.catalog().unwrap().is_empty());
    assert_eq!(std::fs::read(&source).unwrap(), changed);

    std::fs::write(&source, TEXT).unwrap();
    let id = committed(first.upload("scope", "s", &source, 1).unwrap());

    // Another device with no record of its own must not overwrite the committed parts.
    let mut second = device(&dir, "b", store.clone());
    allow(&mut second, Some(1 << 20));
    *store.rewrite.lock().unwrap() = Some((source.clone(), changed));
    assert!(second.upload("scope", "s", &source, 2).is_err());
    assert_eq!(second.usage().committed, 0);
    let out = dir.join("restored");
    second.restore(&id, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), TEXT);
}

#[test]
fn inventory_matches_duplicates_only_inside_one_scope() {
    let dir = scratch("inventory");
    let path = dir.join("session");
    std::fs::write(&path, TEXT).unwrap();
    let item = |scope: &str, active| InventoryItem {
        provider: "p".into(),
        scope: scope.into(),
        path: path.clone(),
        active,
        pinned: false,
        imported: true,
        modified_ms: 5,
    };
    let report = inventory(
        &[item("one", false), item("one", false), item("two", true)],
        0,
    )
    .unwrap();
    let row = &report.providers["p"];
    let len = TEXT.len() as u64;
    assert_eq!((row.raw_bytes, row.duplicate_bytes), (3 * len, len));
    assert_eq!(row.eligible_bytes, len);
    assert!(row.sampled_compressed_bytes > 0);
}
