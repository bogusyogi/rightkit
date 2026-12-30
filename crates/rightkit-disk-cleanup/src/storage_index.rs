//! The host's one browsable storage scan: walking a folder, publishing the result, keeping it
//! current from change reports, saving it and dropping it from memory when nobody reads it. The
//! files, labels, settings, events and log are the host's, through [`Host`] and [`Config`].
//!
//! Lock order, which every path here follows: `loading` before `index` and `names`; `job` before
//! `unsaved`, `index`, `names`, `summary`, `stale`, `waiting`, `churn` and `oversized`; `index`
//! before `names` before `stale`; `save_lock` before `stale`. `run` is taken before `job` and
//! `index`; a holder of `loading` only tries it. A change is applied only while the `index` lock is
//! held, no save is running and the scan it was read for is still the current one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::folder_index::{
    self, Folder, Index, Node, Row, TOP, build_index, child_differences, covering_folders,
    first_below, fold_nodes, folder_view, limited, nearest_indexed, remove_row, same_device,
};
use crate::live_refresh::{self, LiveRefresh};
use crate::refresh_schedule::{Due, Pending, RefreshPolicy, RefreshSchedule};
use crate::scan::NameIndex;
use crate::storage_search::{Hit, Search};
use crate::{ScanOptions, ScanReport};

const MIN_KEPT_FILE_BYTES: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 4_000_000;
const LIVE_MAX_ENTRIES: usize = 200_000;
const LIVE_READ_LIMIT: Duration = Duration::from_secs(10);
const BATCH_BUDGET: Duration = RefreshPolicy::STANDARD.batch_budget;
const NEW_PER_PASS: usize = 8;
const BIG_ROOT_FOLDERS: usize = LIVE_MAX_ENTRIES / 8;
const SAVE_INTERVAL: Duration = Duration::from_secs(20);
const IDLE_UNLOAD: Duration = Duration::from_secs(120);
const IDLE_CHECK: Duration = Duration::from_secs(15);
const OVERSIZED_PAUSE: Duration = Duration::from_secs(600);
const WAITING_MAX: usize = 100_000;
const STALE_MAX: usize = 5_000;
/// Most live rows a merged search reads; more are cut off.
const LIVE_ROWS_MAX: usize = 8_000;

/// The names and formats of what is saved, and the words shown in the scan.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Version of the saved view and interrupted-scan record.
    pub format: u32,
    pub index_file: &'static str,
    pub view_file: &'static str,
    pub names_file: &'static str,
    pub stale_file: &'static str,
    pub interrupted_file: &'static str,
    pub index_magic: [u8; 4],
    pub index_version: u32,
    /// Row holding the bytes not itemised in a scan.
    pub smaller_files: &'static str,
    /// The same row for a folder view rebuilt from saved history.
    pub saved_files: &'static str,
    /// Prefix of the thread names.
    pub thread_prefix: &'static str,
}

/// What only the host knows about its scan.
pub trait Host: Send + Sync + 'static {
    /// Where the scan is saved.
    fn cache_dir(&self) -> PathBuf;
    /// The folder scanned when none is named.
    fn home(&self) -> PathBuf;
    fn root_label(&self, root: &Path) -> String;
    /// Whether the user's settings allow a scan; the error is shown to them.
    fn scan_allowed(&self) -> Result<(), String>;
    fn log(&self, line: &str);
    fn spawn_failed(&self, error: std::io::Error);
    fn low_priority(&self) {}
    /// Runs first on the scan and watch threads.
    fn index_thread(&self) {}
    /// A scan of `root` finished and was not cancelled.
    fn scanned(&self, root: &Path, report: &ScanReport) {
        if root == self.home().as_path() {
            self.home_scanned(report);
        }
    }
    /// A scan of [`Host::home`] finished, as [`Host::scanned`] reports by default.
    fn home_scanned(&self, _report: &ScanReport) {}
    /// An earlier scan of `root` the host still holds, and when it ran.
    fn saved_scan(&self, root: &Path) -> Option<(ScanReport, u64)>;
}

/// Folders of the scan that changed, or `stale` when it can no longer be trusted to be current.
#[derive(Serialize, Clone, Debug)]
pub struct Updated {
    pub folders: Vec<String>,
    pub stale: bool,
}

pub type Publish = Box<dyn FnMut(Updated) + Send>;

struct Job {
    id: u64,
    root: PathBuf,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone)]
struct Summary {
    root: PathBuf,
    scanned_at: u64,
    from_snapshot: bool,
}

pub struct ScanTicket {
    root: PathBuf,
    id: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Serialize)]
pub struct Status {
    pub running: bool,
    pub running_root: Option<PathBuf>,
    pub has_index: bool,
    pub root: Option<PathBuf>,
    pub scanned_at: Option<u64>,
    pub age_seconds: Option<u64>,
    pub from_snapshot: bool,
    pub live_refresh: bool,
    /// The scan shown is on disk and survives a restart; false while it is being saved and after
    /// a save that failed.
    pub on_disk: bool,
    /// The last scan that ended without a result, until a scan that covers it finishes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<Interrupted>,
}

#[derive(Serialize, Deserialize)]
pub struct Interrupted {
    root: PathBuf,
    at: u64,
    why: String,
    footprint_mb: u64,
    cap_mb: u64,
}

#[derive(Serialize)]
pub struct SearchResult {
    pub rows: Vec<Row>,
    pub undated: usize,
    pub has_dates: bool,
    pub source: &'static str,
}

/// What [`StorageIndex::search_merged`] answers: live hits first, then what only the saved scan
/// holds, and where they came from. Serialises with every field of [`SearchResult`].
#[derive(Serialize)]
#[non_exhaustive]
pub struct MergedSearch {
    pub rows: Vec<Row>,
    /// Saved-scan matches a date bound left out for having no date.
    pub undated: usize,
    /// The rows carry modified times: no live row is among them and the saved scan keeps dates.
    pub has_dates: bool,
    /// The live source's name when it gave rows or the saved scan gave none, else `saved_scan`.
    pub source: &'static str,
    /// Every source that was read: the live source's name, `saved_scan`, or both.
    pub sources: Vec<&'static str>,
    /// The first `from_live` rows are live; the rest come from the saved scan, as old as it is.
    pub from_live: usize,
    /// Matches may have been left out because of the limit.
    pub cut_off: bool,
}

/// What makes two rows of a search the same item. Both sources give names as the folder lists
/// them, so elsewhere paths must be equal; Windows also ignores case, the separator and the
/// `\\?\` prefix a canonical path carries.
fn path_key(path: &Path, windows: bool) -> PathBuf {
    if !windows {
        return path.to_path_buf();
    }
    let text = path.to_string_lossy().replace('/', "\\");
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
    };
    PathBuf::from(text.trim_end_matches('\\').to_lowercase())
}

enum Refresh {
    Applied { changed: bool },
    TooLarge,
    Skipped,
    Busy,
}

#[derive(Default)]
struct Outcome {
    changed: bool,
    stale: bool,
    busy: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Reread,
    Reconcile,
    Attach,
}

struct Todo {
    path: PathBuf,
    kind: Kind,
    since: Instant,
}

struct ReadLimit(Arc<AtomicBool>);

impl Drop for ReadLimit {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub struct StorageIndex<H: Host> {
    host: H,
    config: Config,
    watch: LiveRefresh,
    saved_at: AtomicU64,
    loading: Mutex<()>,
    save_lock: Mutex<()>,
    run: Mutex<()>,
    next_job: AtomicU64,
    job: Mutex<Option<Job>>,
    /// When and where the last finished scan was, until it is on disk.
    unsaved: Mutex<Option<(u64, PathBuf)>>,
    index: Mutex<Option<Arc<Index>>>,
    names: Mutex<Option<Arc<NameIndex>>>,
    summary: Mutex<Option<Summary>>,
    index_epoch: AtomicU64,
    dirty: AtomicBool,
    saving: AtomicUsize,
    scanned: AtomicBool,
    names_broken: AtomicBool,
    stale: Mutex<BTreeSet<PathBuf>>,
    waiting: Mutex<BTreeMap<PathBuf, Instant>>,
    churn: Mutex<RefreshSchedule>,
    oversized: Mutex<BTreeMap<PathBuf, Instant>>,
    lost: AtomicBool,
    last_save: Mutex<Option<Instant>>,
    last_use: Mutex<Option<Instant>>,
    idle_timer: Once,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn rss_mb() -> Option<u64> {
    let usage = rightkit_child_process::process_usage().ok()?;
    Some(usage.resident_bytes / (1024 * 1024))
}

fn scan_options(cancel: Option<Arc<AtomicBool>>) -> ScanOptions {
    ScanOptions {
        max_entries: MAX_ENTRIES,
        keep_files_per_folder: Some(TOP),
        min_kept_file_bytes: MIN_KEPT_FILE_BYTES,
        cancel,
        ..ScanOptions::default()
    }
}

fn apply_names(rows: &mut NameIndex, folder: &Path, fresh: Option<&NameIndex>) -> bool {
    match (rows.find_dir(folder), fresh) {
        (Some(row), Some(sub)) => rows.replace_subtree(row, sub),
        (Some(row), None) => {
            rows.remove_subtree(row);
            rows.compact_if_sparse();
            true
        }
        (None, None) => true,
        (None, Some(sub)) => rows.add_subtree(sub),
    }
}

/// The name shown for a scanned root: `home_label` for the home folder, `disk_label` for `/`,
/// the drive for a Windows drive root, else the folder's own name.
pub fn default_root_label(root: &Path, home: &Path, home_label: &str, disk_label: &str) -> String {
    if root == home {
        home_label.into()
    } else if root == Path::new("/") {
        disk_label.into()
    } else if root.file_name().is_none() {
        root.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_string()
    } else {
        root.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into())
    }
}

/// Whether a scan log line reports a finished scan.
pub fn is_scan_done_line(line: &str) -> bool {
    line.starts_with("scan ") && line.contains(" done: ")
}

fn row_of(hit: Hit) -> Row {
    Row {
        path: hit.path,
        name: hit.name,
        is_dir: hit.is_dir,
        bytes: hit.bytes,
        summary: false,
        modified: hit.modified,
    }
}

fn too_big(index: &Index, folder: &Path, oversized: &BTreeSet<PathBuf>) -> bool {
    oversized.contains(folder) || (folder == index.root && index.nodes.len() > BIG_ROOT_FOLDERS)
}

fn tell_stale(publish: &mut dyn FnMut(Updated)) {
    publish(Updated {
        folders: Vec::new(),
        stale: true,
    });
}

struct Followed<H: Host> {
    store: &'static StorageIndex<H>,
    publish: Publish,
    epoch: u64,
}

impl<H: Host> live_refresh::Host for Followed<H> {
    fn thread_started(&mut self) {
        self.store.host.index_thread();
        #[cfg(windows)]
        self.store.host.low_priority();
    }

    fn own_state(&self) -> PathBuf {
        self.store.host.cache_dir()
    }

    fn log(&self, line: &str) {
        self.store.host.log(line);
    }

    fn stale(&mut self) {
        tell_stale(&mut *self.publish);
    }

    fn apply(&mut self, changes: Vec<PathBuf>, lost: bool) {
        self.store
            .apply_changes(changes, lost, self.epoch, &mut *self.publish);
    }

    fn save_if_due(&mut self) {
        self.store.save_if_due();
    }
}

impl<H: Host> StorageIndex<H> {
    pub const fn new(host: H, config: Config) -> Self {
        Self {
            host,
            config,
            watch: LiveRefresh::new(),
            saved_at: AtomicU64::new(0),
            loading: Mutex::new(()),
            save_lock: Mutex::new(()),
            run: Mutex::new(()),
            next_job: AtomicU64::new(1),
            job: Mutex::new(None),
            unsaved: Mutex::new(None),
            index: Mutex::new(None),
            names: Mutex::new(None),
            summary: Mutex::new(None),
            index_epoch: AtomicU64::new(0),
            dirty: AtomicBool::new(false),
            saving: AtomicUsize::new(0),
            scanned: AtomicBool::new(false),
            names_broken: AtomicBool::new(false),
            stale: Mutex::new(BTreeSet::new()),
            waiting: Mutex::new(BTreeMap::new()),
            churn: Mutex::new(RefreshSchedule::new(RefreshPolicy::STANDARD)),
            oversized: Mutex::new(BTreeMap::new()),
            lost: AtomicBool::new(false),
            last_save: Mutex::new(None),
            last_use: Mutex::new(None),
            idle_timer: Once::new(),
        }
    }

    /// Holds off scans and re-reads, for other work that walks the disk.
    pub fn exclusive(&self) -> MutexGuard<'_, ()> {
        lock(&self.run)
    }

    fn try_exclusive(&self) -> Option<MutexGuard<'_, ()>> {
        match self.run.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.host.cache_dir().join(name)
    }

    fn load<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        crate::snapshot::load(&self.file(name), self.config.format)
    }

    fn save<T: Serialize>(&self, name: &str, data: &T) -> std::io::Result<()> {
        crate::snapshot::save(&self.file(name), self.config.format, data)
    }

    fn read_bytes(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.file(name)).ok()
    }

    fn write_with(
        &self,
        name: &str,
        write: impl FnOnce(&mut BufWriter<&mut File>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(self.host.cache_dir())?;
        rightkit_fs::atomic_write_with(
            &self.file(name),
            rightkit_fs::AtomicOptions::private(),
            |file| {
                let mut out = BufWriter::with_capacity(1 << 20, file);
                write(&mut out)?;
                out.flush()
            },
        )
        .map_err(|error| match error {
            rightkit_fs::FsError::Io { source, .. } => source,
            other => std::io::Error::other(other),
        })
    }

    fn remove(&self, name: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.file(name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    fn build(&self, report: &ScanReport, scanned_at: u64, from_snapshot: bool) -> Index {
        let root = report.roots.first().cloned().unwrap_or_default();
        let label = if from_snapshot {
            self.config.saved_files
        } else {
            self.config.smaller_files
        };
        build_index(
            report,
            self.host.root_label(&root),
            label,
            scanned_at,
            from_snapshot,
        )
    }

    fn held(&self) -> Option<Arc<Index>> {
        lock(&self.index).clone()
    }

    fn touch(&'static self) {
        *lock(&self.last_use) = Some(Instant::now());
        self.idle_timer.call_once(|| {
            let spawned = std::thread::Builder::new()
                .name(format!("{}-idle", self.config.thread_prefix))
                .spawn(move || self.idle_loop());
            if let Err(error) = spawned {
                self.host.spawn_failed(error);
            }
        });
    }

    fn idle_loop(&self) {
        self.host.low_priority();
        loop {
            rightkit_wait::named("scanner idle_loop pause").settle(IDLE_CHECK);
            self.unload_if_idle();
        }
    }

    fn read_saved_index(&self) -> Option<Index> {
        let file = File::open(self.file(self.config.index_file)).ok()?;
        let mut input = BufReader::with_capacity(1 << 20, file);
        match folder_index::read_index(
            &mut input,
            &self.config.index_magic,
            self.config.index_version,
        ) {
            Ok(index) => Some(index),
            Err(error) => {
                self.host.log(&format!(
                    "the saved storage index could not be read: {error}"
                ));
                None
            }
        }
    }

    fn read_stale(&self) -> BTreeSet<PathBuf> {
        let Some(bytes) = self.read_bytes(self.config.stale_file) else {
            return BTreeSet::new();
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        text.lines()
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    fn stale_snapshot(&self) -> Vec<PathBuf> {
        lock(&self.stale).iter().cloned().collect()
    }

    fn write_stale(&self, stale: &[PathBuf]) -> std::io::Result<()> {
        let name = self.config.stale_file;
        if stale.is_empty() {
            return self.remove(name);
        }
        let mut body = String::new();
        for path in stale {
            body.push_str(&path.to_string_lossy());
            body.push('\n');
        }
        if self.read_bytes(name).as_deref() == Some(body.as_bytes()) {
            return Ok(());
        }
        self.write_with(name, |out| out.write_all(body.as_bytes()))
    }

    fn save_all(
        &self,
        index: &Index,
        view: &Folder,
        names: Option<&NameIndex>,
        stale: &[PathBuf],
    ) -> std::io::Result<()> {
        let _saving = lock(&self.save_lock);
        let started = Instant::now();
        self.write_with(self.config.index_file, |out| {
            folder_index::write_index(
                out,
                index,
                &self.config.index_magic,
                self.config.index_version,
            )
        })?;
        self.save(self.config.view_file, view)?;
        let index_ms = started.elapsed().as_millis();
        let names_started = Instant::now();
        if self.names_broken.swap(false, Ordering::SeqCst) {
            self.remove(self.config.names_file)?;
            self.remove(self.config.stale_file)?;
            lock(&self.stale).clear();
        } else if let Some(names) = names {
            self.write_with(self.config.names_file, |out| names.write_to(out))?;
            self.remove(self.config.stale_file)?;
            lock(&self.stale).clear();
        } else {
            self.write_stale(stale)?;
        }
        self.host.log(&format!(
            "saved storage scan: index {index_ms} ms, names {} ms, total {} ms",
            names_started.elapsed().as_millis(),
            started.elapsed().as_millis(),
        ));
        Ok(())
    }

    fn persist(
        &'static self,
        index: Arc<Index>,
        view: Folder,
        names: Option<Arc<NameIndex>>,
        stale: Vec<PathBuf>,
        release_names: bool,
    ) {
        let at = view.scanned_at;
        self.saving.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name(format!("{}-save", self.config.thread_prefix))
            .spawn(move || {
                self.host.low_priority();
                if at >= self.saved_at.load(Ordering::SeqCst) {
                    match self.save_all(&index, &view, names.as_deref(), &stale) {
                        Ok(()) => {
                            self.saved_at.store(at, Ordering::SeqCst);
                            lock(&self.unsaved).take_if(|(finished, _)| *finished <= at);
                            if release_names {
                                self.clear_interrupted(&index.root);
                                self.release(&names);
                            }
                        }
                        Err(error) => self
                            .host
                            .log(&format!("saving the storage scan failed: {error}")),
                    }
                }
                self.saving.fetch_sub(1, Ordering::SeqCst);
            });
        if let Err(error) = spawned {
            self.saving.fetch_sub(1, Ordering::SeqCst);
            self.host
                .log(&format!("saving the storage scan failed: {error}"));
        }
    }

    fn release(&self, saved: &Option<Arc<NameIndex>>) {
        let Some(saved) = saved else {
            return;
        };
        let mut slot = lock(&self.names);
        if slot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, saved))
        {
            *slot = None;
        }
    }

    fn save_if_due(&'static self) {
        if !self.dirty.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut last = lock(&self.last_save);
            if last.is_some_and(|at| at.elapsed() < SAVE_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
        }
        self.dirty.store(false, Ordering::SeqCst);
        let Some(index) = self.held() else {
            return;
        };
        let Ok(view) = folder_view(&index, &index.root) else {
            return;
        };
        let names = lock(&self.names).clone();
        let stale = if names.is_none() {
            self.stale_snapshot()
        } else {
            Vec::new()
        };
        self.persist(index, view, names, stale, false);
    }

    fn save_now(&self, index: &Arc<Index>) -> Result<(), String> {
        let view = folder_view(index, &index.root)?;
        let names = lock(&self.names).clone();
        let stale = if names.is_none() {
            self.stale_snapshot()
        } else {
            Vec::new()
        };
        self.save_all(index, &view, names.as_deref(), &stale)
            .map_err(|e| e.to_string())
    }

    fn unload_if_idle(&self) {
        let idle = match *lock(&self.last_use) {
            Some(at) => at.elapsed() >= IDLE_UNLOAD,
            None => true,
        };
        if !idle || lock(&self.job).is_some() {
            return;
        }
        let Ok(_loading) = self.loading.try_lock() else {
            return;
        };
        let Some(index) = self.held() else {
            return;
        };
        let dirty = self.dirty.load(Ordering::SeqCst);
        if dirty {
            self.saving.fetch_add(1, Ordering::SeqCst);
            let saved = self.save_now(&index);
            self.saving.fetch_sub(1, Ordering::SeqCst);
            if let Err(error) = saved {
                self.host.log(&format!(
                    "saving the storage scan before unloading failed: {error}"
                ));
                return;
            }
        }
        let mut slot = lock(&self.index);
        if !slot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &index))
        {
            return;
        }
        if dirty {
            self.dirty.store(false, Ordering::SeqCst);
        }
        *slot = None;
        *lock(&self.names) = None;
        drop(slot);
        drop(index);
        self.host.log(&format!(
            "storage index unloaded after {} s without use, rss {} MB",
            IDLE_UNLOAD.as_secs(),
            rss_mb().map_or_else(|| "?".to_string(), |m| m.to_string()),
        ));
    }

    fn restore(&'static self) -> Option<Arc<Index>> {
        self.touch();
        if let Some(index) = self.held() {
            return Some(index);
        }
        let _loading = lock(&self.loading);
        if let Some(index) = self.held() {
            return Some(index);
        }
        let started = Instant::now();
        let mut index = self.read_saved_index()?;
        index.from_snapshot = !self.scanned.load(Ordering::SeqCst);
        let folders = index.nodes.len();
        {
            let mut stale = lock(&self.stale);
            if stale.is_empty() {
                *stale = self.read_stale();
            }
        }
        let index = Arc::new(index);
        let mut slot = lock(&self.index);
        let shown = slot.get_or_insert(index).clone();
        drop(slot);
        self.host.log(&format!(
            "loaded storage index in {} ms, {folders} folders",
            started.elapsed().as_millis(),
        ));
        Some(shown)
    }

    fn load_names(&'static self, index: &Index) -> Option<Arc<NameIndex>> {
        self.touch();
        if let Some(names) = lock(&self.names).clone() {
            return Some(names);
        }
        let _loading = lock(&self.loading);
        if let Some(names) = lock(&self.names).clone() {
            return Some(names);
        }
        if self.names_broken.load(Ordering::SeqCst) {
            return None;
        }
        let started = Instant::now();
        let mut names = NameIndex::from_bytes(&self.read_bytes(self.config.names_file)?)?;
        let changed = covering_folders(self.stale_snapshot());
        if changed.len() > STALE_MAX {
            self.names_broken.store(true, Ordering::SeqCst);
            return None;
        }
        let _run = if changed.is_empty() {
            None
        } else {
            match self.run.try_lock() {
                Ok(guard) => Some(guard),
                Err(_) => return None,
            }
        };
        for folder in &changed {
            let fresh = if index.nodes.contains_key(folder) {
                let options = ScanOptions {
                    max_entries: LIVE_MAX_ENTRIES,
                    ..scan_options(None)
                };
                let (report, rows) =
                    crate::scan::scan_with_names(std::slice::from_ref(folder), &options);
                if limited(&report) {
                    self.names_broken.store(true, Ordering::SeqCst);
                    return None;
                }
                drop(report);
                Some(rows)
            } else {
                None
            };
            if !apply_names(&mut names, folder, fresh.as_ref()) {
                self.names_broken.store(true, Ordering::SeqCst);
                return None;
            }
        }
        let names = Arc::new(names);
        let mut slot = lock(&self.names);
        let shown = slot.get_or_insert(names).clone();
        drop(slot);
        self.host.log(&format!(
            "loaded storage names in {} ms, {} folders brought up to date",
            started.elapsed().as_millis(),
            changed.len(),
        ));
        Some(shown)
    }

    fn run_scan(
        &'static self,
        root: PathBuf,
        id: u64,
        cancel: Arc<AtomicBool>,
        publish: Publish,
    ) -> Result<Folder, String> {
        self.host.low_priority();
        let _run = self.exclusive();
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let since = live_refresh::current_event_id();
        let volume = crate::volumes::df_figures(&root);
        let started = Instant::now();
        let (report, names) = crate::scan::scan_with_names(
            std::slice::from_ref(&root),
            &scan_options(Some(cancel.clone())),
        );
        let walk_ms = started.elapsed().as_millis();
        if cancel.load(Ordering::Relaxed) {
            self.host.log(&format!(
                "scan {} cancelled after {walk_ms} ms",
                root.display()
            ));
            return Err("cancelled".into());
        }
        self.host.scanned(&root, &report);
        let indexed = Instant::now();
        let built = self.build(&report, now(), false);
        let (kept, folders) = (report.entries.len(), report.folders.len());
        drop(report);
        let mut names = names;
        names.shrink_to_fit();
        let entries = names.live_rows();
        let index = Arc::new(built);
        let names = Arc::new(names);
        // A walk that cannot show its own root failed: the scan before it stays, and the failure
        // is kept for `status` until a scan that covers it finishes.
        let view = match folder_view(&index, &index.root) {
            Ok(view) => view.with_volume(volume),
            Err(error) => return Err(self.fail_scan(id, &index.root, error)),
        };
        let epoch = self.publish_scan(id, &index, &names)?;
        self.touch();
        self.persist(
            index.clone(),
            view.clone(),
            Some(names.clone()),
            Vec::new(),
            true,
        );
        self.dirty.store(false, Ordering::SeqCst);
        *lock(&self.last_save) = Some(Instant::now());
        self.watch.start(
            &format!("{}-watch", self.config.thread_prefix),
            Followed {
                store: self,
                publish,
                epoch,
            },
            index.root.clone(),
            since,
            |line| self.host.log(line),
        );
        self.host.log(&format!(
            "scan {} done: walk {walk_ms} ms, {entries} entries, {kept} kept, {folders} folders, index {} ms, rss {} MB",
            root.display(),
            indexed.elapsed().as_millis(),
            rss_mb().map_or_else(|| "?".to_string(), |m| m.to_string()),
        ));
        Ok(view)
    }

    /// Ends job `id` as failed and records why; returns the reason.
    fn fail_scan(&self, id: u64, root: &Path, error: String) -> String {
        let mut job = lock(&self.job);
        if !job.as_ref().is_some_and(|j| j.id == id) {
            return "cancelled".into();
        }
        *job = None;
        drop(job);
        self.host
            .log(&format!("scan {} failed: {error}", root.display()));
        self.save_interrupted(&Interrupted {
            root: root.to_path_buf(),
            at: now(),
            why: format!("failed: {error}"),
            footprint_mb: 0,
            cap_mb: 0,
        });
        error
    }

    /// Replaces the current scan with a finished one and returns its epoch; an error when a
    /// newer scan was asked for meanwhile.
    fn publish_scan(
        &self,
        id: u64,
        index: &Arc<Index>,
        names: &Arc<NameIndex>,
    ) -> Result<u64, String> {
        let mut job = lock(&self.job);
        if !job.as_ref().is_some_and(|j| j.id == id) {
            return Err("cancelled".into());
        }
        *lock(&self.unsaved) = Some((index.scanned_at, index.root.clone()));
        *job = None;
        *lock(&self.index) = Some(index.clone());
        *lock(&self.names) = Some(names.clone());
        *lock(&self.summary) = Some(Summary {
            root: index.root.clone(),
            scanned_at: index.scanned_at,
            from_snapshot: false,
        });
        lock(&self.stale).clear();
        lock(&self.waiting).clear();
        lock(&self.churn).clear();
        lock(&self.oversized).clear();
        self.lost.store(false, Ordering::SeqCst);
        self.names_broken.store(false, Ordering::SeqCst);
        self.scanned.store(true, Ordering::SeqCst);
        Ok(self.index_epoch.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// Takes over from any scan asked for before; [`Self::scan_run`] does the walk.
    pub fn scan_begin(&'static self, path: Option<String>) -> Result<ScanTicket, String> {
        self.host.scan_allowed()?;
        let root = path.map(PathBuf::from).unwrap_or_else(|| self.host.home());
        self.touch();
        self.watch.stop();
        let cancel = Arc::new(AtomicBool::new(false));
        let id = self.next_job.fetch_add(1, Ordering::SeqCst);
        {
            let mut job = lock(&self.job);
            if let Some(old) = job.as_ref() {
                old.cancel.store(true, Ordering::Relaxed);
            }
            *job = Some(Job {
                id,
                root: root.clone(),
                cancel: cancel.clone(),
            });
        }
        Ok(ScanTicket { root, id, cancel })
    }

    /// Walks on its own thread and returns the root folder. `publish` then receives the changes
    /// the live refresh finds.
    pub fn scan_run(
        &'static self,
        ticket: ScanTicket,
        publish: impl FnMut(Updated) + Send + 'static,
    ) -> Result<Folder, String> {
        let ScanTicket { root, id, cancel } = ticket;
        let publish: Publish = Box::new(publish);
        std::thread::Builder::new()
            .name(format!("{}-scan", self.config.thread_prefix))
            .spawn(move || {
                self.host.index_thread();
                self.run_scan(root, id, cancel, publish)
            })
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "scan failed".to_string())?
    }

    /// Notes a scan lost with the process: one running, queued or not yet on disk.
    pub fn record_interrupted(&self, why: &str, footprint_mb: u64, cap_mb: u64) {
        let running = lock(&self.job).as_ref().map(|j| j.root.clone());
        let Some(root) =
            running.or_else(|| lock(&self.unsaved).as_ref().map(|(_, root)| root.clone()))
        else {
            return;
        };
        self.save_interrupted(&Interrupted {
            root,
            at: now(),
            why: why.into(),
            footprint_mb,
            cap_mb,
        });
    }

    fn save_interrupted(&self, lost: &Interrupted) {
        if let Err(error) = self.save(self.config.interrupted_file, lost) {
            self.host
                .log(&format!("recording the interrupted scan failed: {error}"));
        }
    }

    fn interrupted(&self) -> Option<Interrupted> {
        self.load::<Interrupted>(self.config.interrupted_file)
    }

    fn clear_interrupted(&self, scanned: &Path) {
        if !self
            .interrupted()
            .is_some_and(|lost| lost.root.starts_with(scanned))
        {
            return;
        }
        if let Err(error) = self.remove(self.config.interrupted_file) {
            self.host
                .log(&format!("clearing the interrupted scan failed: {error}"));
        }
    }

    pub fn status(&self) -> Status {
        let running_root = lock(&self.job).as_ref().map(|j| j.root.clone());
        let shown = lock(&self.summary).clone().or_else(|| self.saved_summary());
        Status {
            running: running_root.is_some(),
            running_root,
            on_disk: shown.is_some() && lock(&self.unsaved).is_none(),
            has_index: shown.is_some(),
            root: shown.as_ref().map(|s| s.root.clone()),
            scanned_at: shown.as_ref().map(|s| s.scanned_at),
            age_seconds: shown.as_ref().map(|s| now().saturating_sub(s.scanned_at)),
            from_snapshot: shown.as_ref().is_some_and(|s| s.from_snapshot),
            live_refresh: self.watch.live(),
            interrupted: self.interrupted(),
        }
    }

    fn saved_summary(&self) -> Option<Summary> {
        let view = self.load::<Folder>(self.config.view_file)?;
        Some(Summary {
            root: view.root,
            scanned_at: view.scanned_at,
            from_snapshot: !self.scanned.load(Ordering::SeqCst),
        })
    }

    pub fn last_scan(&'static self) -> Result<Option<Folder>, String> {
        let view = self.last_scan_saved()?;
        Ok(view.map(|view| {
            let figures = crate::volumes::df_figures(&view.root);
            view.with_volume(figures)
        }))
    }

    fn last_scan_saved(&'static self) -> Result<Option<Folder>, String> {
        self.touch();
        if let Some(index) = self.held() {
            return folder_view(&index, &index.root).map(Some);
        }
        if let Some(mut view) = self.load::<Folder>(self.config.view_file) {
            view.from_snapshot = !self.scanned.load(Ordering::SeqCst);
            *lock(&self.summary) = Some(Summary {
                root: view.root.clone(),
                scanned_at: view.scanned_at,
                from_snapshot: view.from_snapshot,
            });
            return Ok(Some(view));
        }
        let root = self.host.home();
        let Some((report, at)) = self.host.saved_scan(&root) else {
            return Ok(None);
        };
        let index = Arc::new(self.build(&report, at, true));
        drop(report);
        let result = folder_view(&index, &index.root).map(Some);
        *lock(&self.summary) = Some(Summary {
            root: index.root.clone(),
            scanned_at: index.scanned_at,
            from_snapshot: true,
        });
        let mut slot = lock(&self.index);
        if slot.is_none() {
            *slot = Some(index);
        }
        result
    }

    pub fn children(&'static self, path: String) -> Result<Folder, String> {
        let index = self.restore().ok_or("scan first")?;
        folder_view(&index, &PathBuf::from(path))
    }

    /// Takes an item the host removed from disk out of the scan. Deletes nothing.
    pub fn drop_item(&'static self, path: String) -> Result<bool, String> {
        let target = PathBuf::from(path);
        let parent = target.parent().ok_or("no folder above it")?.to_path_buf();
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or("no name")?;
        self.restore().ok_or("scan first")?;
        let mut slot = lock(&self.index);
        let shared = slot.as_mut().ok_or("scan first")?;
        if !remove_row(
            Arc::make_mut(shared),
            &parent,
            &target,
            &name,
            self.config.smaller_files,
        ) {
            return Ok(false);
        }
        let mut names_slot = lock(&self.names);
        let kept = names_slot
            .as_mut()
            .map(|rows| apply_names(Arc::make_mut(rows), &target, None));
        match kept {
            Some(true) => {}
            Some(false) => {
                *names_slot = None;
                self.names_broken.store(true, Ordering::SeqCst);
            }
            None => self.note_stale(parent),
        }
        self.dirty.store(true, Ordering::SeqCst);
        Ok(true)
    }

    fn note_stale(&self, folder: PathBuf) {
        let mut stale = lock(&self.stale);
        stale.insert(folder);
        if stale.len() > STALE_MAX {
            stale.clear();
            self.names_broken.store(true, Ordering::SeqCst);
        }
    }

    /// Searches the saved scan: its name rows when it kept them, else the folder view.
    pub fn search(&'static self, search: &Search) -> Result<SearchResult, String> {
        let index = self.restore().ok_or("scan first")?;
        if search.is_empty() {
            return Ok(SearchResult {
                rows: Vec::new(),
                undated: 0,
                has_dates: index.has_dates,
                source: "saved_scan",
            });
        }
        let (found, has_dates) = match self.load_names(&index) {
            Some(names) => (search.in_names(&names), true),
            None => (search.in_folders(&index), index.has_dates),
        };
        Ok(SearchResult {
            rows: found.hits.into_iter().map(row_of).collect(),
            undated: found.undated,
            has_dates,
            source: "saved_scan",
        })
    }

    /// Search that prefers the host's live index: with no date range asked, its hits answer,
    /// inside the scanned root or not, filtered by size and cut to the limit. Without an answer,
    /// or when the size asked drops every hit, the saved scan is searched, less the files the live
    /// index has just measured as too small.
    pub fn search_live_first(
        &'static self,
        search: &Search,
        live: impl FnOnce(&Search) -> Option<(Vec<Row>, &'static str)>,
    ) -> Result<SearchResult, String> {
        if search.changed.is_none()
            && let Some((hits, source)) = live(search)
        {
            let (mut rows, too_small): (Vec<Row>, Vec<Row>) = hits
                .into_iter()
                .partition(|row| search.min_bytes.is_none_or(|min| row.bytes > min));
            rows.truncate(search.limit);
            if rows.is_empty() && !too_small.is_empty() && self.restore().is_some() {
                let mut saved = self.search(&Search {
                    limit: search.limit.saturating_add(too_small.len()),
                    ..search.clone()
                })?;
                saved
                    .rows
                    .retain(|row| too_small.iter().all(|small| small.path != row.path));
                saved.rows.truncate(search.limit);
                if !saved.rows.is_empty() {
                    return Ok(saved);
                }
            }
            return Ok(SearchResult {
                rows,
                undated: 0,
                has_dates: false,
                source,
            });
        }
        self.search(search)
    }

    /// The live index and the saved scan in one answer of at most `search.limit` rows. A path
    /// appears once and the live row wins; a file the live index measures at or under the size
    /// asked stays out, whatever the saved scan says. The saved scan is not read when live rows
    /// alone fill the limit. With a date range `live` is not asked, since a live index keeps no
    /// dates, and the saved scan answers alone. An error only when neither source can answer.
    pub fn search_merged(
        &'static self,
        search: &Search,
        live: impl FnOnce(&Search) -> Option<(Vec<Row>, &'static str)>,
    ) -> Result<MergedSearch, String> {
        let answer = if search.changed.is_none() {
            live(search)
        } else {
            None
        };
        let live_source = answer.as_ref().map(|(_, source)| *source);
        let mut hits = answer.map(|(hits, _)| hits).unwrap_or_default();
        // A source that gave all it was asked for may hold more.
        let mut cut_off = !hits.is_empty() && hits.len() >= search.fetch();
        hits.truncate(LIVE_ROWS_MAX);
        let mut seen = std::collections::HashSet::new();
        let mut rows = Vec::new();
        for row in hits {
            if seen.insert(path_key(&row.path, cfg!(windows)))
                && search.min_bytes.is_none_or(|min| row.bytes > min)
            {
                rows.push(row);
            }
        }
        if rows.len() >= search.limit {
            cut_off = true;
            rows.truncate(search.limit);
        }
        let from_live = rows.len();
        let mut sources: Vec<&'static str> = live_source.into_iter().collect();
        let (mut undated, mut has_dates) = (0, false);
        if from_live < search.limit {
            // Enough that dropping every live path still shows whether the limit left one out.
            let wanted = Search {
                limit: search.limit.saturating_add(seen.len()).saturating_add(1),
                ..search.clone()
            };
            match self.search(&wanted) {
                Ok(saved) => {
                    sources.push(saved.source);
                    (undated, has_dates) = (saved.undated, saved.has_dates);
                    for row in saved.rows {
                        if !seen.insert(path_key(&row.path, cfg!(windows))) {
                            continue;
                        }
                        if rows.len() == search.limit {
                            cut_off = true;
                            break;
                        }
                        rows.push(row);
                    }
                }
                Err(error) if live_source.is_none() => return Err(error),
                Err(_) => {}
            }
        }
        let source = match live_source {
            Some(live) if from_live > 0 || rows.is_empty() => live,
            _ => "saved_scan",
        };
        Ok(MergedSearch {
            has_dates: from_live == 0 && has_dates,
            rows,
            undated,
            source,
            sources,
            from_live,
            cut_off,
        })
    }

    /// The scanned root, when `path` lies inside it.
    pub fn scanned_root_of(&self, path: &Path) -> Option<PathBuf> {
        let root = lock(&self.summary)
            .clone()
            .or_else(|| self.saved_summary())?
            .root;
        path.starts_with(&root).then_some(root)
    }

    fn same_index(&self, epoch: u64) -> bool {
        epoch == self.index_epoch.load(Ordering::SeqCst)
    }

    fn may_refresh(&self, epoch: u64) -> bool {
        self.same_index(epoch) && lock(&self.job).is_none()
    }

    fn read_limit(&self, cancel: Arc<AtomicBool>) -> ReadLimit {
        let done = Arc::new(AtomicBool::new(false));
        let seen = done.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("{}-read-limit", self.config.thread_prefix))
            .spawn(move || {
                let end = Instant::now() + LIVE_READ_LIMIT;
                while !seen.load(Ordering::Relaxed) {
                    if Instant::now() >= end {
                        cancel.store(true, Ordering::Relaxed);
                        return;
                    }
                    rightkit_wait::named("scanner read_limit pause")
                        .settle(Duration::from_millis(50));
                }
            });
        if let Err(error) = spawned {
            self.host.spawn_failed(error);
        }
        ReadLimit(done)
    }

    fn bounded_scan(&self, folder: &Path) -> Option<(ScanReport, NameIndex)> {
        let cancel = Arc::new(AtomicBool::new(false));
        let _limit = self.read_limit(cancel.clone());
        let options = ScanOptions {
            max_entries: LIVE_MAX_ENTRIES,
            ..scan_options(Some(cancel))
        };
        let (report, names) = crate::scan::scan_with_names(&[folder.to_path_buf()], &options);
        if limited(&report)
            || report
                .incomplete_reasons
                .iter()
                .any(|r| r == "scan cancelled")
        {
            return None;
        }
        Some((report, names))
    }

    fn refresh_subtree(&self, folder: &Path, epoch: u64) -> Refresh {
        if !self.may_refresh(epoch) {
            return Refresh::Skipped;
        }
        if self.saving.load(Ordering::SeqCst) > 0 {
            return Refresh::Busy;
        }
        let Some(_run) = self.try_exclusive() else {
            return Refresh::Busy;
        };
        if !self.may_refresh(epoch) {
            return Refresh::Skipped;
        }
        let Some((report, names)) = self.bounded_scan(folder) else {
            return Refresh::TooLarge;
        };
        let fresh = fold_nodes(&report, self.config.smaller_files);
        drop(report);
        self.commit(folder, fresh, Some(&names), false, epoch)
    }

    fn pause(&self, folder: &Path) {
        lock(&self.oversized).insert(folder.to_path_buf(), Instant::now());
    }

    fn attach_child(&self, child: &Path, epoch: u64) -> Refresh {
        if !self.may_refresh(epoch) {
            return Refresh::Skipped;
        }
        if self.saving.load(Ordering::SeqCst) > 0 {
            return Refresh::Busy;
        }
        if !std::fs::symlink_metadata(child).is_ok_and(|m| m.file_type().is_dir()) {
            return Refresh::Skipped;
        }
        if !child
            .parent()
            .is_some_and(|parent| same_device(child, parent))
        {
            self.pause(child);
            return Refresh::Skipped;
        }
        let Some(_run) = self.try_exclusive() else {
            return Refresh::Busy;
        };
        if !self.may_refresh(epoch) {
            return Refresh::Skipped;
        }
        let Some((report, names)) = self.bounded_scan(child) else {
            return Refresh::TooLarge;
        };
        let fresh = fold_nodes(&report, self.config.smaller_files);
        drop(report);
        if !fresh.contains_key(child) {
            self.pause(child);
            return Refresh::Skipped;
        }
        self.commit(child, fresh, Some(&names), true, epoch)
    }

    fn detach_child(&self, child: &Path, epoch: u64) -> Refresh {
        if !self.may_refresh(epoch) {
            return Refresh::Skipped;
        }
        if self.saving.load(Ordering::SeqCst) > 0 {
            return Refresh::Busy;
        }
        self.commit(child, HashMap::new(), None, false, epoch)
    }

    fn commit(
        &self,
        folder: &Path,
        fresh: HashMap<PathBuf, Node>,
        names: Option<&NameIndex>,
        new_child: bool,
        epoch: u64,
    ) -> Refresh {
        let mut slot = lock(&self.index);
        if self.saving.load(Ordering::SeqCst) > 0 {
            return Refresh::Busy;
        }
        if !self.same_index(epoch) {
            return Refresh::Skipped;
        }
        let Some(shared) = slot.as_mut() else {
            return Refresh::Busy;
        };
        if new_child
            && (shared.nodes.contains_key(folder)
                || !folder
                    .parent()
                    .is_some_and(|parent| shared.nodes.contains_key(parent)))
        {
            return Refresh::Skipped;
        }
        let exists = fresh.contains_key(folder);
        let changed = folder_index::apply_nodes(
            Arc::make_mut(shared),
            folder,
            fresh,
            new_child,
            self.config.smaller_files,
        );
        let mut names_slot = lock(&self.names);
        let kept = names_slot
            .as_mut()
            .map(|rows| apply_names(Arc::make_mut(rows), folder, names.filter(|_| exists)));
        match kept {
            Some(true) => {}
            Some(false) => {
                *names_slot = None;
                self.names_broken.store(true, Ordering::SeqCst);
            }
            None => self.note_stale(folder.to_path_buf()),
        }
        self.dirty.store(true, Ordering::SeqCst);
        Refresh::Applied { changed }
    }

    fn attach(&self, out: &mut Outcome, child: &Path, epoch: u64) {
        match self.attach_child(child, epoch) {
            Refresh::Applied { changed } => out.changed |= changed,
            Refresh::TooLarge => {
                self.pause(child);
                out.stale = true;
            }
            Refresh::Busy => out.busy = true,
            Refresh::Skipped => {}
        }
    }

    fn reconcile_children(&self, parent: &Path, epoch: u64, until: Instant) -> Outcome {
        let mut out = Outcome::default();
        if !self.may_refresh(epoch) {
            return out;
        }
        let Some(index) = self.held() else {
            out.busy = true;
            return out;
        };
        let found = child_differences(&index, parent);
        drop(index);
        let Some((added, gone)) = found else {
            return out;
        };
        for child in gone {
            match self.detach_child(&child, epoch) {
                Refresh::Applied { changed } => out.changed |= changed,
                Refresh::Busy => out.busy = true,
                Refresh::TooLarge | Refresh::Skipped => {}
            }
        }
        let mut taken = 0usize;
        for child in added {
            if lock(&self.oversized).contains_key(&child) {
                continue;
            }
            if taken > 0 && (taken >= NEW_PER_PASS || Instant::now() >= until) {
                out.busy = true;
                break;
            }
            taken += 1;
            self.attach(&mut out, &child, epoch);
        }
        out
    }

    fn apply_changes(
        &self,
        paths: Vec<PathBuf>,
        lost: bool,
        epoch: u64,
        publish: &mut dyn FnMut(Updated),
    ) {
        let now = Instant::now();
        let mut stale = false;
        {
            let mut waiting = lock(&self.waiting);
            for path in paths {
                waiting.entry(path).or_insert(now);
            }
            if waiting.len() > WAITING_MAX {
                waiting.clear();
                stale = true;
            }
        }
        if lost {
            self.lost.store(true, Ordering::SeqCst);
        }
        let Some(index) = self.held() else {
            if stale {
                tell_stale(publish);
            }
            return;
        };
        let mut waiting = std::mem::take(&mut *lock(&self.waiting));
        let oversized: BTreeSet<PathBuf> = {
            let mut paused = lock(&self.oversized);
            paused.retain(|_, at| now.duration_since(*at) < OVERSIZED_PAUSE);
            paused.keys().cloned().collect()
        };
        if self.lost.swap(false, Ordering::SeqCst) {
            stale |= too_big(&index, &index.root, &oversized);
            waiting.entry(index.root.clone()).or_insert(now);
        }
        let mut todos: BTreeMap<PathBuf, Todo> = BTreeMap::new();
        for (path, since) in waiting {
            let Some(near) = nearest_indexed(&index, &path) else {
                continue;
            };
            let todo = if !too_big(&index, &near, &oversized) {
                Todo {
                    path: near,
                    kind: Kind::Reread,
                    since,
                }
            } else if path == near {
                Todo {
                    path: near,
                    kind: Kind::Reconcile,
                    since,
                }
            } else {
                let Some(child) = first_below(&near, &path) else {
                    continue;
                };
                if oversized.contains(&child) {
                    continue;
                }
                Todo {
                    path: child,
                    kind: Kind::Attach,
                    since,
                }
            };
            match todos.get_mut(&todo.path) {
                Some(known) => known.since = known.since.min(todo.since),
                None => {
                    todos.insert(todo.path.clone(), todo);
                }
            }
        }
        drop(index);
        let reconciling: BTreeSet<PathBuf> = todos
            .values()
            .filter(|todo| todo.kind == Kind::Reconcile)
            .map(|todo| todo.path.clone())
            .collect();
        todos.retain(|_, todo| {
            todo.kind != Kind::Attach
                || !todo
                    .path
                    .parent()
                    .is_some_and(|parent| reconciling.contains(parent))
        });
        let plan = lock(&self.churn).plan(
            todos
                .into_values()
                .map(|todo| Pending {
                    path: todo.path.clone(),
                    since: todo.since,
                    tracked: todo.kind != Kind::Attach,
                    covers_below: todo.kind == Kind::Reread,
                    item: todo,
                })
                .collect(),
            now,
        );
        let mut requeue: Vec<Todo> = plan.held.into_iter().map(|p| p.item).collect();
        let until = Instant::now() + BATCH_BUDGET;
        let mut spent = Duration::ZERO;
        let mut read_any = false;
        let mut read_roots: Vec<PathBuf> = Vec::new();
        for Due { pending, cost } in plan.due {
            let todo = pending.item;
            if read_roots.iter().any(|root| todo.path.starts_with(root)) {
                continue;
            }
            if read_any && spent + cost >= BATCH_BUDGET {
                requeue.push(todo);
                continue;
            }
            read_any = true;
            let began = Instant::now();
            let mut out = Outcome::default();
            match todo.kind {
                Kind::Reread => match self.refresh_subtree(&todo.path, epoch) {
                    Refresh::Applied { changed } => {
                        out.changed = changed;
                        read_roots.push(todo.path.clone());
                        lock(&self.churn).note_read(
                            &todo.path,
                            changed,
                            began.elapsed(),
                            Instant::now(),
                        );
                    }
                    Refresh::TooLarge => {
                        self.pause(&todo.path);
                        out.stale = true;
                        out.busy = true;
                    }
                    Refresh::Skipped => {}
                    Refresh::Busy => out.busy = true,
                },
                Kind::Reconcile => {
                    out = self.reconcile_children(&todo.path, epoch, until);
                    lock(&self.churn).note_reconciled(&todo.path, began.elapsed(), Instant::now());
                }
                Kind::Attach => self.attach(&mut out, &todo.path, epoch),
            }
            spent += began.elapsed();
            stale |= out.stale;
            if out.changed {
                let shown = if todo.kind == Kind::Attach {
                    todo.path.parent()
                } else {
                    Some(todo.path.as_path())
                };
                publish(Updated {
                    folders: shown
                        .map(|folder| folder.to_string_lossy().into_owned())
                        .into_iter()
                        .collect(),
                    stale: false,
                });
            }
            if out.busy {
                requeue.push(todo);
            }
        }
        if !requeue.is_empty() {
            let mut waiting = lock(&self.waiting);
            for todo in requeue {
                if read_roots.iter().any(|root| todo.path.starts_with(root)) {
                    continue;
                }
                let since = todo.since;
                waiting
                    .entry(todo.path)
                    .and_modify(|first| *first = (*first).min(since))
                    .or_insert(since);
            }
        }
        if stale {
            tell_stale(publish);
        }
    }
}

#[cfg(test)]
mod path_key_tests {
    use super::path_key;
    use std::path::Path;

    #[test]
    fn windows_spellings_of_one_path_are_one_item_and_elsewhere_case_counts() {
        let key = |path: &str, windows| path_key(Path::new(path), windows);
        assert_eq!(
            key(r"\\?\C:\Users\A.txt", true),
            key("c:/users/a.txt", true)
        );
        assert_eq!(
            key(r"\\?\UNC\nas\Media\a", true),
            key(r"\\nas\media\a", true)
        );
        assert_ne!(key("/d/A.txt", false), key("/d/a.txt", false));
    }
}
