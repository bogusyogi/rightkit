use std::sync::mpsc;

use super::*;

const CONFIG: Config = Config {
    format: 1,
    index_file: "index.bin",
    view_file: "view.json",
    names_file: "names.bin",
    stale_file: "stale.txt",
    interrupted_file: "interrupted.json",
    index_magic: *b"TIX1",
    index_version: 1,
    smaller_files: "other",
    saved_files: "saved",
    thread_prefix: "test",
};

struct TestHost {
    cache: PathBuf,
    /// A save waits here just before it ends, while the test holds the lock.
    gate: Arc<Mutex<()>>,
    saving: Mutex<mpsc::Sender<()>>,
}

impl Host for TestHost {
    fn cache_dir(&self) -> PathBuf {
        self.cache.clone()
    }

    fn home(&self) -> PathBuf {
        self.cache.clone()
    }

    fn root_label(&self, _root: &Path) -> String {
        "root".into()
    }

    fn scan_allowed(&self) -> Result<(), String> {
        Ok(())
    }

    fn log(&self, line: &str) {
        if line.starts_with("saved storage scan:") {
            let _ = lock(&self.saving).send(());
            drop(lock(&self.gate));
        }
    }

    fn spawn_failed(&self, error: std::io::Error) {
        panic!("thread did not start: {error}");
    }

    fn saved_scan(&self, _root: &Path) -> Option<(ScanReport, u64)> {
        None
    }
}

struct Fixture {
    store: &'static StorageIndex<TestHost>,
    base: PathBuf,
    scanned: PathBuf,
    gate: Arc<Mutex<()>>,
    saving: mpsc::Receiver<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.store.watch.stop();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn fixture(name: &str) -> Fixture {
    let base = std::env::temp_dir().join(format!(
        "rightkit-storage-index-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let scanned = base.join("scanned");
    std::fs::create_dir_all(scanned.join("folder")).unwrap();
    std::fs::write(scanned.join("folder/file"), vec![1u8; 4096]).unwrap();
    let scanned = if cfg!(unix) {
        std::fs::canonicalize(scanned).unwrap()
    } else {
        scanned
    };
    let gate = Arc::new(Mutex::new(()));
    let (sender, saving) = mpsc::channel();
    let host = TestHost {
        cache: base.join("cache"),
        gate: gate.clone(),
        saving: Mutex::new(sender),
    };
    Fixture {
        store: Box::leak(Box::new(StorageIndex::new(host, CONFIG))),
        base,
        scanned,
        gate,
        saving,
    }
}

impl Fixture {
    fn scan(&self) -> u64 {
        let path = self.scanned.to_string_lossy().into_owned();
        let ticket = self.store.scan_begin(Some(path)).unwrap();
        self.store.scan_run(ticket, |_| {}).unwrap();
        self.store.watch.stop();
        self.store.index_epoch.load(Ordering::SeqCst)
    }

    fn settle(&self) {
        while self.store.saving.load(Ordering::SeqCst) > 0 {
            std::thread::yield_now();
        }
    }

    fn detach(&self, epoch: u64) -> Refresh {
        self.store.commit(
            &self.scanned.join("folder"),
            HashMap::new(),
            None,
            false,
            epoch,
        )
    }

    fn holds_folder(&self) -> bool {
        self.store
            .held()
            .is_some_and(|index| index.nodes.contains_key(&self.scanned.join("folder")))
    }
}

#[test]
fn a_change_read_for_an_older_scan_is_not_applied_to_the_next() {
    let fixture = fixture("older");
    let old = fixture.scan();
    let new = fixture.scan();
    fixture.settle();
    assert_ne!(old, new);
    assert!(matches!(fixture.detach(old), Refresh::Skipped));
    assert!(fixture.holds_folder());
    assert!(matches!(fixture.detach(new), Refresh::Applied { .. }));
    assert!(!fixture.holds_folder());
}

#[test]
fn nothing_is_applied_while_a_save_is_running() {
    let fixture = fixture("saving");
    let held = lock(&fixture.gate);
    let epoch = fixture.scan();
    fixture.saving.recv().unwrap();
    assert!(matches!(fixture.detach(epoch), Refresh::Busy));
    assert!(matches!(
        fixture
            .store
            .refresh_subtree(&fixture.scanned.join("folder"), epoch),
        Refresh::Busy
    ));
    assert!(fixture.holds_folder());
    drop(held);
    fixture.settle();
    assert!(matches!(fixture.detach(epoch), Refresh::Applied { .. }));
}

#[test]
fn a_commit_waiting_for_the_index_sees_the_epoch_that_replaced_it() {
    let fixture = fixture("waiting");
    let epoch = fixture.scan();
    fixture.settle();
    let store = fixture.store;
    let folder = fixture.scanned.join("folder");
    let slot = lock(&store.index);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| store.commit(&folder, HashMap::new(), None, false, epoch));
        store.index_epoch.fetch_add(1, Ordering::SeqCst);
        drop(slot);
        assert!(matches!(waiting.join().unwrap(), Refresh::Skipped));
    });
    assert!(fixture.holds_folder());
}

#[test]
fn a_cancelled_scan_publishes_nothing() {
    let fixture = fixture("cancelled");
    let path = fixture.scanned.to_string_lossy().into_owned();
    let first = fixture.store.scan_begin(Some(path.clone())).unwrap();
    let _second = fixture.store.scan_begin(Some(path)).unwrap();
    assert_eq!(
        fixture.store.scan_run(first, |_| {}).err().as_deref(),
        Some("cancelled")
    );
    assert!(fixture.store.held().is_none());
}

#[test]
fn an_older_save_does_not_overwrite_a_newer_one() {
    let fixture = fixture("stale-save");
    fixture.scan();
    fixture.settle();
    let index = fixture.store.held().unwrap();
    let view = folder_view(&index, &index.root).unwrap();
    let file = fixture.store.file(CONFIG.index_file);
    std::fs::remove_file(&file).unwrap();
    fixture.store.saved_at.store(u64::MAX, Ordering::SeqCst);
    fixture.store.persist(index, view, None, Vec::new(), false);
    fixture.settle();
    assert!(!file.exists());
}
