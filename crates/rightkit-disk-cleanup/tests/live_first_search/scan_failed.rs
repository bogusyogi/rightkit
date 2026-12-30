use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rightkit_disk_cleanup::ScanReport;
use rightkit_disk_cleanup::storage_index::{Config, Host, StorageIndex};

static DIRS: OnceLock<PathBuf> = OnceLock::new();

fn dirs() -> &'static Path {
    DIRS.get_or_init(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("scan-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
}

struct Test;

impl Host for Test {
    fn cache_dir(&self) -> PathBuf {
        dirs().join("cache")
    }
    fn home(&self) -> PathBuf {
        dirs().join("home")
    }
    fn root_label(&self, _: &Path) -> String {
        "Home".into()
    }
    fn scan_allowed(&self) -> Result<(), String> {
        Ok(())
    }
    fn log(&self, line: &str) {
        println!("{line}");
    }
    fn spawn_failed(&self, _: std::io::Error) {}
    fn saved_scan(&self, _: &Path) -> Option<(ScanReport, u64)> {
        None
    }
}

static STORE: StorageIndex<Test> = StorageIndex::new(
    Test,
    Config {
        format: 1,
        index_file: "index.bin",
        view_file: "view.json",
        names_file: "names.bin",
        stale_file: "stale.txt",
        interrupted_file: "interrupted.json",
        index_magic: *b"TIX1",
        index_version: 1,
        smaller_files: "Smaller files",
        saved_files: "Files in this folder",
        thread_prefix: "test",
    },
);

fn scan(path: &Path) -> Result<(), String> {
    let ticket = STORE.scan_begin(Some(path.display().to_string()))?;
    STORE.scan_run(ticket, |_| {}).map(drop)
}

#[test]
fn a_scan_that_fails_is_reported_and_keeps_the_saved_scan() {
    let home = dirs().join("home");
    std::fs::create_dir_all(dirs().join("cache")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("a.bin"), vec![1u8; 4096]).unwrap();
    scan(&home).unwrap();
    assert!(wait_on_disk(true), "a finished scan reaches the disk");
    let before = serde_json::to_value(STORE.status()).unwrap();

    let failed = scan(&dirs().join("no-such-folder"));
    let after = serde_json::to_value(STORE.status()).unwrap();
    println!("result {failed:?}\nbefore {before}\nafter  {after}");
    assert!(failed.is_err());
    assert_eq!(after["root"], before["root"], "the saved scan is kept");
    assert_eq!(after["running"], false);
    assert!(
        after["interrupted"]["why"].is_string(),
        "the failure is told"
    );

    // The disk refuses the saved view: the scan is shown but not reported as saved.
    let view = dirs().join("cache/view.json");
    std::fs::remove_file(&view).unwrap();
    std::fs::create_dir(&view).unwrap();
    scan(&home).unwrap();
    assert!(!wait_on_disk(true), "an unsaved scan was reported as saved");
}

fn wait_on_disk(wanted: bool) -> bool {
    for _ in 0..200 {
        let status = serde_json::to_value(STORE.status()).unwrap();
        if status["on_disk"] == wanted {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}
