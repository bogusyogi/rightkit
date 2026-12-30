//! Asking whether a path lies in the scanned folder must not load the whole saved index
//! (hundreds of MB resident on a large home).

use std::path::{Path, PathBuf};

use rightkit_disk_cleanup::storage_index::{Config, Host, StorageIndex};

struct Folder {
    scanned: PathBuf,
    cache: PathBuf,
}

impl Host for Folder {
    fn cache_dir(&self) -> PathBuf {
        self.cache.clone()
    }
    fn home(&self) -> PathBuf {
        self.scanned.clone()
    }
    fn root_label(&self, root: &Path) -> String {
        root.display().to_string()
    }
    fn scan_allowed(&self) -> Result<(), String> {
        Ok(())
    }
    fn log(&self, _line: &str) {}
    fn spawn_failed(&self, error: std::io::Error) {
        panic!("a scan thread did not start: {error}");
    }
    fn saved_scan(&self, _root: &Path) -> Option<(rightkit_disk_cleanup::model::ScanReport, u64)> {
        None
    }
}

/// A store over the folders under `base`, as a newly started program holds it.
fn store(base: &Path) -> &'static StorageIndex<Folder> {
    Box::leak(Box::new(StorageIndex::new(
        Folder {
            scanned: base.join("disk"),
            cache: base.join("cache"),
        },
        Config {
            format: 1,
            index_file: "index.bin",
            view_file: "view.json",
            names_file: "names.bin",
            stale_file: "stale.json",
            interrupted_file: "interrupted.json",
            index_magic: *b"TEST",
            index_version: 1,
            smaller_files: "Smaller files",
            saved_files: "Files",
            thread_prefix: "scan-root",
        },
    )))
}

#[test]
fn asking_for_the_scan_root_loads_no_index() {
    let base = std::env::temp_dir().join(format!("rk-scan-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("disk/folder")).expect("folders");
    std::fs::create_dir_all(base.join("cache")).expect("cache");
    let base = std::fs::canonicalize(base).expect("base");
    std::fs::write(base.join("disk/folder/file"), vec![0_u8; 4096]).expect("file");
    let root = base.join("disk");
    let first = store(&base);
    let ticket = first
        .scan_begin(Some(root.display().to_string()))
        .expect("begin");
    first.scan_run(ticket, |_| {}).expect("scan");
    // The scan is saved on a thread of its own.
    let saved = || base.join("cache/view.json").exists() && base.join("cache/index.bin").exists();
    for _ in 0..600 {
        if saved() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(saved(), "the scan was not saved");

    // With the index unreadable, an answer that needed it would be none.
    std::fs::write(base.join("cache/index.bin"), b"not an index").expect("damage the index");

    let started_again = store(&base);
    assert_eq!(
        started_again.scanned_root_of(&root.join("folder")),
        Some(root.clone()),
        "answering for the root read the whole saved index"
    );
    let _ = std::fs::remove_dir_all(&base);
}
