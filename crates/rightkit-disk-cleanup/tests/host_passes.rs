//! The background cleanup pass, the history copy of a finished scan and the home filter of the
//! storage index.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rightkit_disk_cleanup::cleanup_runs::background_scan_and_save;
use rightkit_disk_cleanup::folder_growth::{BackgroundSaves, history_copy};
use rightkit_disk_cleanup::model::ScanReport;
use rightkit_disk_cleanup::storage_index::Host;
use rightkit_disk_cleanup::{Accounting, FolderAccounting, VolumeIdentity};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-host-passes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // macOS temp_dir() sits under the /var link, and the history store refuses link components.
    std::fs::canonicalize(dir).unwrap()
}

/// An unfinished scan of `/data` with one folder too small to keep in history.
fn report() -> ScanReport {
    ScanReport {
        roots: vec![PathBuf::from("/data")],
        entries: Vec::new(),
        folders: vec![FolderAccounting {
            path: PathBuf::from("/data/small"),
            volume: VolumeIdentity::new("vol"),
            logical_bytes: 1,
            attributed_allocation_bytes: 1,
            incomplete: false,
            newest_modified_at: None,
        }],
        accounting: Accounting {
            incomplete: true,
            ..Accounting::default()
        },
        volume_usage: Vec::new(),
        volume_deltas: Vec::new(),
        inspection_errors: Vec::new(),
        skipped_links: Vec::new(),
        incomplete_reasons: Vec::new(),
    }
}

struct Released<'a>(&'a RefCell<Vec<&'static str>>);

impl Drop for Released<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().push("released");
    }
}

#[test]
fn the_hosts_guard_is_held_until_the_scan_is_saved() {
    let home = scratch("guard");
    let order = RefCell::new(Vec::new());
    background_scan_and_save(
        &home,
        || {
            order.borrow_mut().push("held");
            Released(&order)
        },
        |_| order.borrow_mut().push("merged"),
        |_| {
            order.borrow_mut().push("saved");
            Ok::<(), String>(())
        },
        &|_| {},
    )
    .unwrap();
    assert_eq!(*order.borrow(), ["held", "merged", "saved", "released"]);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_comparable_scan_is_recorded_complete_on_windows_only() {
    let copy = history_copy(&report());
    assert_eq!(copy.accounting.incomplete, !cfg!(windows));
    assert!(copy.folders.is_empty());
}

#[test]
fn a_saved_history_keeps_the_newest_copies() {
    static SAVES: BackgroundSaves = BackgroundSaves::new();
    fn failed(error: &str) {
        panic!("{error}");
    }
    let dir = scratch("history");
    for _ in 0..2 {
        let into = dir.clone();
        SAVES.save_history(&report(), 1, move || Ok(into), failed);
        SAVES.wait();
    }
    let kept = rightkit_disk_cleanup::store::history(&dir).unwrap();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].report.folders.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[derive(Default)]
struct Scans(AtomicUsize);

impl Host for Scans {
    fn cache_dir(&self) -> PathBuf {
        PathBuf::from("/cache")
    }
    fn home(&self) -> PathBuf {
        PathBuf::from("/home/someone")
    }
    fn root_label(&self, _: &Path) -> String {
        String::new()
    }
    fn scan_allowed(&self) -> Result<(), String> {
        Ok(())
    }
    fn log(&self, _: &str) {}
    fn spawn_failed(&self, _: std::io::Error) {}
    fn home_scanned(&self, _: &ScanReport) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    fn saved_scan(&self, _: &Path) -> Option<(ScanReport, u64)> {
        None
    }
}

#[test]
fn only_a_scan_of_the_home_folder_reaches_home_scanned() {
    let host = Scans::default();
    host.scanned(Path::new("/elsewhere"), &report());
    assert_eq!(host.0.load(Ordering::SeqCst), 0);
    host.scanned(Path::new("/home/someone"), &report());
    assert_eq!(host.0.load(Ordering::SeqCst), 1);
}
