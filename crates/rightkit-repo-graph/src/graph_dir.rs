//! Where a repository's Blueprint graph lives (#554).
//!
//! One function answers it for every reader and writer, so the engine, doctor, snapshot, federate,
//! hybrid-task and export paths can never disagree. When the host has installed a state root
//! ([`set_state_root`], called once by the host runtime at start), the graph is stored outside
//! the repository at `<state root>/blueprint/<name>-<hash of canonical repo root>/graph/`, so it is
//! never inside a work tree where it could be staged or counted into a repository snapshot. With
//! no state root installed (a library caller that never started the runtime) the old
//! `<repo>/.agent/graph/` location is kept. Two clones of one repository have different canonical
//! roots and therefore different keys.

use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};
use std::time::{Duration, SystemTime};
use xxhash_rust::xxh3::xxh3_128;

static STATE_ROOT: OnceLock<PathBuf> = OnceLock::new();
static SWEEP: Once = Once::new();

/// A graph whose repository is gone is kept this long after its last write before it is removed.
const ORPHAN_MIN_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The graph of a workflow checkout (a checkout holding [`WORKFLOW_CHECKOUT_MARKER`]) has its
/// `graph` directory (the derived store) removed once nothing in the state directory was written
/// for this long, so the next request rebuilds it. The findings baselines beside it are kept, and a
/// store holding a user-named snapshot is kept whole: neither can be rebuilt from source.
const WORKFLOW_IDLE_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// A graph nothing can be said about (no readable repository root, or a root missing with no volume
/// record to tell a deleted tree from an unmounted one) is kept this long after its last write.
const ABANDONED_AGE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// The file a tool that creates disposable workflow checkouts writes at the checkout's root. Only a
/// checkout holding it is subject to the workflow idle prune; the folder name is never consulted.
pub const WORKFLOW_CHECKOUT_MARKER: &str = ".rightkit-workflow-checkout";

/// The construction lease a build holds, in the `graph` directory (see the engine's build lease).
const CONSTRUCTION_LEASE: &str = "construction.lease";

const PRUNE_LEASE_TTL: Duration = Duration::from_secs(10 * 60);
pub(crate) const PRUNE_LEASE_LABEL: &str = "repo-graph prune";
const VOLUME_RECORD: &str = "volume.id";

/// What one prune removed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PruneReport {
    pub removed: Vec<PathBuf>,
    pub bytes_freed: u64,
}

/// Install the state root. Set once; a later call with a different root is ignored and reports
/// `false`.
pub fn set_state_root(state_root: PathBuf) -> bool {
    match STATE_ROOT.set(state_root.clone()) {
        Ok(()) => true,
        Err(_) => STATE_ROOT.get() == Some(&state_root),
    }
}

/// The installed state root, if any.
pub fn state_root() -> Option<&'static Path> {
    STATE_ROOT.get().map(PathBuf::as_path)
}

/// Directory holding this repository's Blueprint state: `<state root>/blueprint/<key>` when a
/// state root is installed, else `<repo>/.agent`.
pub fn repo_state_dir(root: &Path) -> PathBuf {
    match state_root() {
        Some(state) => state.join("blueprint").join(repo_key(root)),
        None => root.join(".agent"),
    }
}

/// The graph directory: holds `graph.db`, `full-constructions.jsonl` and `map.html`.
pub fn graph_dir(root: &Path) -> PathBuf {
    repo_state_dir(root).join("graph")
}

/// The graph database file.
pub fn graph_db_path(root: &Path) -> PathBuf {
    graph_dir(root).join("graph.db")
}

/// The findings-baseline directory, beside the graph (`.agent/blueprint/findings-baselines` in
/// the fallback layout).
pub fn findings_baselines_dir(root: &Path) -> PathBuf {
    match state_root() {
        Some(_) => repo_state_dir(root).join("findings-baselines"),
        None => root
            .join(".agent")
            .join("blueprint")
            .join("findings-baselines"),
    }
}

/// `<sanitized repository name>-<first 16 hex digits of the xxh3-128 of the canonical root>`.
fn repo_key(root: &Path) -> String {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let text = canonical.to_string_lossy();
    let hash = xxh3_128(text.as_bytes());
    let name: String = canonical
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    format!("{name}-{:016x}", (hash >> 64) as u64)
}

/// Path of the graph database as shown to a user: absolute in the state-root layout, repo-relative
/// in the fallback layout.
pub fn graph_db_display(root: &Path) -> String {
    match state_root() {
        Some(_) => graph_db_path(root).to_string_lossy().into_owned(),
        None => ".agent/graph/graph.db".into(),
    }
}

/// Remove a stale in-repository graph (#554). Before the state root existed, a repository's graph
/// lived at `<repo>/.agent/graph/`. Once the state-root store for the same repository holds a
/// published generation, the legacy files are redundant and are removed here. The legacy store is
/// never removed while it could be the only copy: the state-root store must open and publish a
/// generation first, and any failure leaves the legacy files in place. Runs before each request,
/// costs one `stat` when no legacy store exists, and does nothing without a state root.
pub fn retire_legacy_graph(root: &Path) {
    let Some(state) = state_root() else {
        return;
    };
    SWEEP.call_once(|| {
        let keep = repo_state_dir(root);
        let state = state.to_path_buf();
        let _ = std::thread::Builder::new()
            .name("blueprint-graph-prune".into())
            .spawn(move || {
                prune_orphaned_graphs(&state, ORPHAN_MIN_AGE, WORKFLOW_IDLE_AGE, &keep);
            });
    });
    let legacy_dir = root.join(".agent").join("graph");
    if !legacy_dir.is_dir() {
        return;
    }
    let legacy_db = legacy_dir.join("graph.db");
    let current = graph_db_path(root);
    if current == legacy_db || !current.exists() {
        return;
    }
    let has_legacy_db = legacy_db.exists();
    if !has_legacy_db && set_aside_stores(&legacy_dir).is_none_or(|stores| stores.is_empty()) {
        return;
    }
    let published = crate::store::open_store_read_only(&current)
        .ok()
        .and_then(|connection| {
            crate::store::read_generation_envelope(&connection)
                .ok()
                .flatten()
        })
        .is_some();
    if !published {
        return;
    }
    let options = rightkit_fs::LeaseOptions::new(PRUNE_LEASE_TTL).label(PRUNE_LEASE_LABEL);
    let Ok(rightkit_fs::Acquire::Acquired(_lease)) =
        rightkit_fs::Lease::try_acquire(&graph_dir(root).join(CONSTRUCTION_LEASE), &options)
    else {
        return;
    };
    // First, so that a set-aside store holding the same snapshots counts as superseded.
    let adopted = !has_legacy_db || adopt_named_snapshots(&legacy_db, &current);
    remove_set_aside_stores(&legacy_dir, &current, &mut PruneReport::default());
    if !adopted {
        return;
    }
    for name in [
        "graph.db",
        "graph.db-wal",
        "graph.db-shm",
        "full-constructions.jsonl",
        "map.html",
        VOLUME_RECORD,
    ] {
        let _ = std::fs::remove_file(legacy_dir.join(name));
    }
    // Removes the directory only when nothing else remains in it.
    let _ = std::fs::remove_dir(&legacy_dir);
}

/// Copy the user-named snapshots of the legacy store into `current`. `true` only when `current` then
/// holds every one of them exactly: a legacy store that cannot be read, or holds a name `current`
/// uses for something else, is kept.
fn adopt_named_snapshots(legacy: &Path, current: &Path) -> bool {
    let adopt = || -> Result<bool, crate::store::StoreError> {
        let table: bool = crate::store::open_store_read_only(legacy)?.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='named_snapshot')",
            [],
            |row| row.get(0),
        )?;
        if !table {
            return Ok(true);
        }
        let rows = crate::store::try_read_named_snapshots(legacy)?;
        let held = crate::store::try_read_named_snapshots(current)?;
        if rows.iter().all(|row| held.contains(row)) {
            return Ok(true);
        }
        crate::store::add_named_snapshots(current, &rows)?;
        let held = crate::store::try_read_named_snapshots(current)?;
        Ok(rows.iter().all(|row| held.contains(row)))
    };
    adopt().unwrap_or_else(|error| {
        stderr_line!("blueprint store.legacy_kept: {}: {error}", legacy.display());
        false
    })
}

/// Remove the derived graphs nobody needs, so the state root does not keep a multi-gigabyte store
/// per deleted or idle checkout. Of a graph that stays, `keep` included, only the
/// `graph.db.replaced-*` and `graph.db.corrupt-*` stores beside a complete generation are deleted, under the construction
/// lease and only after `graph.db` is fully checkpointed; one that cannot be read, has a newer
/// schema, or holds a named snapshot `graph.db` lacks stays. Otherwise
/// only a state directory's `graph` subdirectory is ever removed: findings baselines stay, and a graph stays whole while its `graph.db` or any
/// `graph.db.replaced-*` beside it holds a user-named snapshot or cannot be read. A graph is
/// removed when it is not `keep`, its `graph.db` names a `repoRoot`, nothing in the state directory
/// was written within the age that applies, and either the root is confirmed absent (`min_age`) or the root holds [`WORKFLOW_CHECKOUT_MARKER`] (`workflow_idle`). The
/// graph is taken only under the construction lease without waiting (a graph being built stays),
/// re-checked under it, and renamed to a `.pruning-<ms>` sibling before it is deleted, so no
/// half-deleted store is ever visible at the live path; the lease record goes with the renamed
/// directory. A state directory left empty by an orphan's prune is removed too, and a `.pruning-*`
/// left by an interrupted prune is finished once it is older than the prune's lease time (a
/// younger one may still be another prune's delete in progress). A removal that fails is logged
/// and tried again by a later prune. The report lists what was removed.
///
/// A graph that is not `keep`, was not written for 90 days and either names no readable `repoRoot`
/// or names a missing one without a volume record is removed the same way, unless a named snapshot
/// or an unreadable `graph.db` or `graph.db.replaced-*` stands in the way.
///
/// A root is confirmed absent when it is not found and, on Windows and macOS, the volume recorded in
/// `volume.id` at build time is the volume of its nearest existing ancestor, so a whole deleted tree
/// counts. With no record (other systems, and every graph built before the record existed) the parent
/// must exist. A recorded volume that differs or cannot be compared keeps the graph, as does a
/// stored root holding U+FFFD, which is not the path on disk.
pub fn prune_orphaned_graphs(
    state: &Path,
    min_age: Duration,
    workflow_idle: Duration,
    keep: &Path,
) -> PruneReport {
    let mut report = PruneReport::default();
    let Ok(entries) = std::fs::read_dir(state.join("blueprint")) else {
        return report;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        finish_interrupted_prunes(&dir, &mut report);
        let orphaned = dir != keep && (is_orphaned(&dir, min_age) || is_abandoned(&dir));
        if !orphaned && (dir == keep || !is_idle_workflow(&dir, workflow_idle)) {
            sweep_set_aside_stores(&dir.join("graph"), &mut report);
            continue;
        }
        let graph = dir.join("graph");
        let options = rightkit_fs::LeaseOptions::new(PRUNE_LEASE_TTL).label(PRUNE_LEASE_LABEL);
        let Ok(rightkit_fs::Acquire::Acquired(lease)) =
            rightkit_fs::Lease::try_acquire(&graph.join(CONSTRUCTION_LEASE), &options)
        else {
            continue;
        };
        let still_prunable = if orphaned {
            is_orphaned(&dir, min_age) || is_abandoned(&dir)
        } else {
            is_idle_workflow(&dir, workflow_idle)
        };
        if !still_prunable {
            continue;
        }
        let doomed = dir.join(format!(".pruning-{}", unix_ms()));
        if let Err(error) = std::fs::rename(&graph, &doomed) {
            stderr_line!("blueprint store.prune_failed: {}: {error}", graph.display());
            continue;
        }
        std::mem::forget(lease);
        let bytes = directory_bytes(&doomed);
        if let Err(error) = std::fs::remove_dir_all(&doomed) {
            stderr_line!(
                "blueprint store.prune_failed: {}: {error}",
                doomed.display()
            );
            continue;
        }
        report.bytes_freed += bytes;
        let removed = if orphaned && std::fs::remove_dir(&dir).is_ok() {
            dir
        } else {
            graph
        };
        report.removed.push(removed);
    }
    report
}

fn finish_interrupted_prunes(dir: &Path, report: &mut PruneReport) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(started_ms) = entry
            .file_name()
            .to_string_lossy()
            .strip_prefix(".pruning-")
            .and_then(|stamp| stamp.parse::<u128>().ok())
        else {
            continue;
        };
        if !path.is_dir() || unix_ms().saturating_sub(started_ms) < PRUNE_LEASE_TTL.as_millis() {
            continue;
        }
        let bytes = directory_bytes(&path);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {
                report.bytes_freed += bytes;
                report.removed.push(path);
            }
            Err(error) => stderr_line!("blueprint store.prune_failed: {}: {error}", path.display()),
        }
    }
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default()
}

fn is_orphaned(dir: &Path, min_age: Duration) -> bool {
    let graph = dir.join("graph");
    let db = graph.join("graph.db");
    if !db.is_file() {
        return false;
    }
    let Some(root) = stored_repo_root(&db) else {
        return false;
    };
    is_deleted(&root, &graph)
        && holds_named_snapshots(&graph) == Some(false)
        && idle_for(dir, min_age)
}

fn is_abandoned(dir: &Path) -> bool {
    let graph = dir.join("graph");
    if !graph.is_dir() {
        return false;
    }
    let unknown = match stored_repo_root(&graph.join("graph.db")) {
        None => true,
        Some(root) => {
            matches!(
                root.symlink_metadata(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ) && matches!(graph.join(VOLUME_RECORD).try_exists(), Ok(false))
        }
    };
    unknown && holds_named_snapshots(&graph) == Some(false) && idle_for(dir, ABANDONED_AGE)
}

fn is_deleted(root: &Path, graph: &Path) -> bool {
    let not_found = matches!(
        root.symlink_metadata(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    if !not_found || root.to_string_lossy().contains('\u{FFFD}') {
        return false;
    }
    match std::fs::read_to_string(graph.join(VOLUME_RECORD)) {
        Ok(recorded) => root
            .ancestors()
            .skip(1)
            .find(|path| path.symlink_metadata().is_ok())
            .and_then(volume_identity)
            .is_some_and(|current| current == recorded),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            matches!(root.parent().map(Path::try_exists), Some(Ok(true)))
        }
        Err(_) => false,
    }
}

pub(crate) fn record_volume(root: &Path, graph: &Path) {
    let record = graph.join(VOLUME_RECORD);
    let written = match volume_identity(root) {
        Some(identity) => std::fs::write(&record, identity),
        None => std::fs::remove_file(&record),
    };
    if let Err(error) = written {
        if error.kind() != std::io::ErrorKind::NotFound {
            stderr_line!(
                "blueprint store.volume_record_failed: {}: {error}",
                record.display()
            );
        }
    }
}

#[cfg(windows)]
fn volume_identity(path: &Path) -> Option<String> {
    rightkit_fs::FileKey::of_path(path)
        .ok()
        .filter(|key| key.volume != 0)
        .map(|key| format!("{:08x}", key.volume))
}

#[cfg(target_os = "macos")]
fn volume_identity(path: &Path) -> Option<String> {
    use std::ffi::OsStr;

    let device = volume_tool(
        "/usr/bin/stat",
        &[OsStr::new("-f"), OsStr::new("%Sd"), path.as_os_str()],
    )?;
    let info = volume_tool(
        "/usr/sbin/diskutil",
        &[
            OsStr::new("info"),
            OsStr::new("-plist"),
            OsStr::new(device.trim()),
        ],
    )?;
    let (_, after) = info.split_once("<key>VolumeUUID</key>")?;
    let (_, value) = after.split_once("<string>")?;
    let (uuid, _) = value.split_once("</string>")?;
    Some(uuid.to_owned())
}

#[cfg(target_os = "macos")]
fn volume_tool(program: &str, args: &[&std::ffi::OsStr]) -> Option<String> {
    use rightkit_child_process::{run_command_capture, CaptureOptions, OwnedCommand};

    let mut command = OwnedCommand::new(program);
    command.command_mut().args(args);
    let options = CaptureOptions::new()
        .stdout_cap(64 * 1024)
        .stderr_cap(0)
        .timeout(Duration::from_secs(10));
    let output = run_command_capture(command, None, &options).ok()?;
    (!output.timed_out && output.status.success())
        .then(|| String::from_utf8_lossy(&output.stdout.bytes).into_owned())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn volume_identity(_path: &Path) -> Option<String> {
    None
}

fn is_idle_workflow(dir: &Path, workflow_idle: Duration) -> bool {
    let graph = dir.join("graph");
    let db = graph.join("graph.db");
    if !db.is_file() {
        return false;
    }
    let Some(root) = stored_repo_root(&db) else {
        return false;
    };
    if !matches!(root.join(WORKFLOW_CHECKOUT_MARKER).try_exists(), Ok(true)) {
        return false;
    }
    holds_named_snapshots(&graph) == Some(false) && idle_for(dir, workflow_idle)
}

fn idle_for(dir: &Path, age: Duration) -> bool {
    match newest_write(dir).and_then(|at| SystemTime::now().duration_since(at).ok()) {
        Some(idle) => idle >= age,
        None => false,
    }
}

/// Whether `graph.db` or any store set aside beside it (see [`set_aside_stores`]) holds a
/// user-named snapshot. `None` when `graph.db` or a `replaced` store cannot be read, which callers
/// treat as doubt. A `corrupt` store that cannot be read is passed over.
fn holds_named_snapshots(graph: &Path) -> Option<bool> {
    let mut stores = set_aside_stores(graph)?;
    let db = graph.join("graph.db");
    if !matches!(db.try_exists(), Ok(false)) {
        stores.push(db);
    }
    let mut holds = false;
    for store in stores {
        let count = crate::store::open_store_read_only(&store)
            .ok()
            .and_then(|connection| {
                connection
                    .query_row("SELECT COUNT(*) FROM named_snapshot", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .ok()
            });
        match count {
            Some(count) => holds |= count > 0,
            None if is_corrupt_store(&store) => {}
            None => return None,
        }
    }
    Some(holds)
}

fn is_corrupt_store(store: &Path) -> bool {
    store
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("graph.db.corrupt-"))
}

/// The stores the crate set aside in `graph`: `graph.db.replaced-<ms>` and `graph.db.corrupt-<ms>`
/// (with `-<n>` when that name was taken). A file named otherwise is not one.
fn set_aside_stores(graph: &Path) -> Option<Vec<PathBuf>> {
    let mut stores = Vec::new();
    for entry in std::fs::read_dir(graph).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name
            .strip_prefix("graph.db.replaced-")
            .or_else(|| name.strip_prefix("graph.db.corrupt-"))
            .is_some_and(|stamp| {
                stamp.split('-').count() <= 2
                    && stamp
                        .split('-')
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })
        {
            stores.push(entry.path());
        }
    }
    Some(stores)
}

fn sweep_set_aside_stores(graph: &Path, report: &mut PruneReport) {
    if set_aside_stores(graph).is_none_or(|stores| stores.is_empty()) {
        return;
    }
    let options = rightkit_fs::LeaseOptions::new(PRUNE_LEASE_TTL).label(PRUNE_LEASE_LABEL);
    let Ok(rightkit_fs::Acquire::Acquired(_lease)) =
        rightkit_fs::Lease::try_acquire(&graph.join(CONSTRUCTION_LEASE), &options)
    else {
        return;
    };
    remove_replaced_stores(graph, report);
}

pub(crate) fn remove_replaced_stores(graph: &Path, report: &mut PruneReport) {
    remove_set_aside_stores(graph, &graph.join("graph.db"), report);
}

/// Delete the stores set aside in `folder` that the complete store `db` supersedes.
fn remove_set_aside_stores(folder: &Path, db: &Path, report: &mut PruneReport) {
    let Some(set_aside) = set_aside_stores(folder).filter(|stores| !stores.is_empty()) else {
        return;
    };
    if !holds_complete_generation(db) {
        return;
    }
    match crate::store::checkpoint_store(db) {
        Ok(true) => {}
        Ok(false) => {
            stderr_line!("blueprint store.replaced_kept: {}: busy", db.display());
            return;
        }
        Err(error) => {
            stderr_line!("blueprint store.replaced_kept: {}: {error}", db.display());
            return;
        }
    }
    let current = match crate::store::try_read_named_snapshots(db) {
        Ok(rows) => rows,
        Err(error) => {
            stderr_line!("blueprint store.replaced_kept: {}: {error}", db.display());
            return;
        }
    };
    for store in set_aside {
        match is_superseded(&store, &current) {
            Ok(true) => remove_store(&store, report),
            Ok(false) => {}
            Err(error) => stderr_line!(
                "blueprint store.replaced_kept: {}: {error}",
                store.display()
            ),
        }
    }
}

fn holds_complete_generation(db: &Path) -> bool {
    crate::store::open_store_read_only(db)
        .ok()
        .and_then(|connection| {
            crate::store::read_generation_envelope(&connection)
                .ok()
                .flatten()
        })
        .and_then(|envelope| envelope.manifest)
        .and_then(|manifest| {
            manifest
                .get("complete")
                .and_then(serde_json::Value::as_bool)
        })
        == Some(true)
}

fn is_superseded(
    store: &Path,
    current: &[crate::store::NamedSnapshotRow],
) -> Result<bool, crate::store::StoreError> {
    let connection = crate::store::open_store_read_only(store)?;
    crate::store::current_schema_version(&connection)?;
    // A damaged store may answer with fewer rows than it held.
    let sound: String =
        connection.query_row("PRAGMA quick_check(named_snapshot)", [], |row| row.get(0))?;
    if sound != "ok" {
        return Ok(false);
    }
    let newer_graph = crate::store::read_generation_envelope(&connection)?
        .and_then(|envelope| envelope.schema_version)
        .is_some_and(|version| version > crate::graph::GRAPH_SCHEMA_VERSION);
    Ok(!newer_graph
        && crate::store::try_read_named_snapshots(store)?
            .iter()
            .all(|row| current.contains(row)))
}

fn remove_store(store: &Path, report: &mut PruneReport) {
    for suffix in ["-wal", "-shm", "-journal", ""] {
        let mut name = store.as_os_str().to_owned();
        name.push(suffix);
        let path = PathBuf::from(name);
        let bytes = std::fs::metadata(&path)
            .map(|metadata| metadata.len())
            .unwrap_or_default();
        match std::fs::remove_file(&path) {
            Ok(()) => {
                report.bytes_freed += bytes;
                if suffix.is_empty() {
                    report.removed.push(path);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                stderr_line!("blueprint store.prune_failed: {}: {error}", path.display());
                return;
            }
        }
    }
}

fn stored_repo_root(db: &Path) -> Option<PathBuf> {
    let connection = crate::store::open_store_read_only(db).ok()?;
    let envelope = crate::store::read_generation_envelope(&connection)
        .ok()
        .flatten()?;
    let root = envelope.repo_root?;
    let text = root.as_str()?;
    (!text.is_empty()).then(|| PathBuf::from(text))
}

fn newest_write(dir: &Path) -> Option<SystemTime> {
    let mut newest = None;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in std::fs::read_dir(&current).ok()?.flatten() {
            let metadata = entry.metadata().ok()?;
            if metadata.is_dir() {
                pending.push(entry.path());
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with("-shm") || name.starts_with(CONSTRUCTION_LEASE) {
                continue;
            }
            if name.ends_with("-wal") && metadata.len() == 0 {
                continue;
            }
            let modified = metadata.modified().ok()?;
            if newest.is_none_or(|seen| modified > seen) {
                newest = Some(modified);
            }
        }
    }
    newest
}

fn directory_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            match entry.metadata() {
                Ok(metadata) if metadata.is_dir() => pending.push(entry.path()),
                Ok(metadata) => total += metadata.len(),
                Err(_) => {}
            }
        }
    }
    total
}
