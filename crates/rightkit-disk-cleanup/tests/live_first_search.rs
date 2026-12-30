//! Search over a real scan of a temporary folder, with the host's live index answering first or
//! merged with the saved scan.

use rightkit_disk_cleanup::folder_index::Row;
use rightkit_disk_cleanup::model::ScanReport;
use rightkit_disk_cleanup::storage_index::{Config, Host, StorageIndex};
use rightkit_disk_cleanup::storage_search::{Changed, Search};
use std::path::{Path, PathBuf};

#[path = "live_first_search/live_refresh.rs"]
mod live_refresh;
#[path = "live_first_search/scan_failed.rs"]
mod scan_failed;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = root.join(format!("rk-live-first-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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
    fn saved_scan(&self, _root: &Path) -> Option<(ScanReport, u64)> {
        None
    }
}

fn store(base: &Path) -> &'static StorageIndex<Folder> {
    let scanned = base.join("disk");
    let cache = base.join("cache");
    std::fs::create_dir_all(&scanned).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    let scanned = std::fs::canonicalize(scanned).unwrap();
    Box::leak(Box::new(StorageIndex::new(
        Folder { scanned, cache },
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
            thread_prefix: "live-first",
        },
    )))
}

fn scan(store: &'static StorageIndex<Folder>, base: &Path) {
    let root = std::fs::canonicalize(base.join("disk")).unwrap();
    let ticket = store.scan_begin(Some(root.display().to_string())).unwrap();
    store.scan_run(ticket, |_| {}).unwrap();
}

fn hit(path: &Path, bytes: u64) -> Row {
    Row {
        path: path.to_path_buf(),
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        is_dir: false,
        bytes,
        summary: false,
        modified: 0,
    }
}

fn larger_than(bytes: u64) -> Search {
    Search::new("report", None, None, Some(bytes), None)
}

#[test]
fn live_hits_all_under_the_size_asked_let_the_saved_scan_answer() {
    let base = Scratch::new("under");
    let store = store(base.path());
    std::fs::write(
        base.path().join("disk/report-archive.bin"),
        vec![7u8; 200_000],
    )
    .unwrap();
    scan(store, base.path());

    let small = base.path().join("elsewhere/report.txt");
    let found = store
        .search_live_first(&larger_than(100_000), |_| {
            Some((vec![hit(&small, 10)], "live"))
        })
        .unwrap();

    let names: Vec<_> = found.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["report-archive.bin"]);
    assert_eq!(found.source, "saved_scan");
}

#[test]
fn a_file_the_live_index_measured_as_too_small_does_not_come_back_from_an_older_scan() {
    let base = Scratch::new("stale");
    let store = store(base.path());
    let file = base.path().join("disk/report.bin");
    std::fs::write(&file, vec![7u8; 200_000]).unwrap();
    scan(store, base.path());

    let now = std::fs::canonicalize(&file).unwrap();
    let found = store
        .search_live_first(&larger_than(100_000), |_| {
            Some((vec![hit(&now, 10)], "live"))
        })
        .unwrap();

    assert!(found.rows.is_empty(), "{} rows", found.rows.len());
}

#[test]
fn with_no_saved_scan_a_filtered_out_answer_is_empty_and_not_an_error() {
    let base = Scratch::new("unscanned");
    let store = store(base.path());
    let small = base.path().join("elsewhere/report.txt");
    let found = store
        .search_live_first(&larger_than(100_000), |_| {
            Some((vec![hit(&small, 10)], "live"))
        })
        .unwrap();
    assert!(found.rows.is_empty());
    assert_eq!(found.source, "live");
}

#[test]
fn a_live_hit_that_passes_the_filter_still_answers_alone() {
    let base = Scratch::new("alone");
    let store = store(base.path());
    std::fs::write(
        base.path().join("disk/report-archive.bin"),
        vec![7u8; 200_000],
    )
    .unwrap();
    scan(store, base.path());

    let large = base.path().join("elsewhere/report.mov");
    let found = store
        .search_live_first(&larger_than(100_000), |_| {
            Some((vec![hit(&large, 300_000)], "live"))
        })
        .unwrap();
    let names: Vec<_> = found.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["report.mov"]);
    assert_eq!(found.source, "live");
}

#[test]
fn a_file_left_out_as_too_small_does_not_use_up_the_limit() {
    let base = Scratch::new("limit");
    let store = store(base.path());
    let stale = base.path().join("disk/report-a.bin");
    std::fs::write(&stale, vec![7u8; 300_000]).unwrap();
    std::fs::write(base.path().join("disk/report-b.bin"), vec![7u8; 200_000]).unwrap();
    scan(store, base.path());

    let one = Search::new("report", Some(1), None, Some(100_000), None);
    let first = store.search(&one).unwrap();
    assert_eq!(first.rows[0].name, "report-a.bin");

    let now = std::fs::canonicalize(&stale).unwrap();
    let found = store
        .search_live_first(&one, |_| Some((vec![hit(&now, 10)], "live")))
        .unwrap();
    let names: Vec<_> = found.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["report-b.bin"]);
}

/// A scan of two report files, the larger first, and the path of the smaller.
fn two_reports(base: &Path) -> (&'static StorageIndex<Folder>, PathBuf, PathBuf) {
    let store = store(base);
    let big = base.join("disk/report-a.bin");
    let little = base.join("disk/report-b.bin");
    std::fs::write(&big, vec![7u8; 300_000]).unwrap();
    std::fs::write(&little, vec![7u8; 200_000]).unwrap();
    scan(store, base);
    let real = |path: &Path| std::fs::canonicalize(path).unwrap();
    (store, real(&big), real(&little))
}

fn names(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.name.as_str()).collect()
}

#[test]
fn a_merged_search_shows_each_path_once_with_the_live_row_first_and_winning() {
    let base = Scratch::new("merge");
    let (store, _, little) = two_reports(base.path());
    let elsewhere = base.path().join("elsewhere/report.mov");
    let search = Search::new("report", None, None, None, None);
    let found = store
        .search_merged(&search, |_| {
            Some((vec![hit(&little, 5), hit(&elsewhere, 9)], "live"))
        })
        .unwrap();
    assert_eq!(
        names(&found.rows),
        ["report-b.bin", "report.mov", "report-a.bin"]
    );
    assert_eq!(found.rows[0].bytes, 5);
    assert_eq!(found.sources, ["live", "saved_scan"]);
    assert_eq!((found.source, found.from_live), ("live", 2));
    assert!(!found.cut_off && !found.has_dates);
}

#[test]
fn a_merged_search_keeps_out_what_live_measures_as_too_small() {
    let base = Scratch::new("merge-size");
    let (store, big, _) = two_reports(base.path());
    let found = store
        .search_merged(&larger_than(100_000), |_| {
            Some((vec![hit(&big, 10)], "live"))
        })
        .unwrap();
    assert_eq!(names(&found.rows), ["report-b.bin"]);
    assert_eq!((found.source, found.from_live), ("saved_scan", 0));
}

#[test]
fn a_merged_search_says_when_the_limit_cut_it_off() {
    let base = Scratch::new("merge-limit");
    let (store, big, _) = two_reports(base.path());
    let cut = |limit, live: Vec<Row>| {
        let search = Search::new("report", Some(limit), None, None, None);
        let found = store
            .search_merged(&search, |_| Some((live, "live")))
            .unwrap();
        (found.rows.len(), found.cut_off, found.sources.len())
    };
    assert_eq!(cut(1, Vec::new()), (1, true, 2));
    assert_eq!(cut(2, Vec::new()), (2, false, 2));
    assert_eq!(cut(2, vec![hit(&big, 1)]), (2, false, 2));
    // Live alone fills the limit: the saved scan is not read.
    assert_eq!(cut(1, vec![hit(&big, 1)]), (1, true, 1));
}

#[test]
fn a_merged_search_with_a_date_range_is_the_saved_scan_alone() {
    let base = Scratch::new("merge-date");
    let (store, _, _) = two_reports(base.path());
    let since = Changed {
        since: Some(1),
        before: None,
    };
    let search = Search::new("report", None, None, None, Some(since));
    let found = store
        .search_merged(&search, |_| panic!("live keeps no dates"))
        .unwrap();
    assert_eq!(found.rows.len(), 2);
    assert_eq!(found.sources, ["saved_scan"]);
    assert!(found.has_dates);
}

#[test]
fn a_merged_search_without_a_saved_scan_is_live_alone_and_without_either_an_error() {
    let base = Scratch::new("merge-unscanned");
    let store = store(base.path());
    let file = base.path().join("elsewhere/report.txt");
    let search = Search::new("report", None, None, None, None);
    let found = store
        .search_merged(&search, |_| Some((vec![hit(&file, 10)], "live")))
        .unwrap();
    assert_eq!(found.sources, ["live"]);
    assert_eq!(found.rows.len(), 1);
    assert!(store.search_merged(&search, |_| None).is_err());
}
