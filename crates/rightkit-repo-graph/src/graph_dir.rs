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

/// The graph of a workflow checkout (a directory named `wf_*`) whose checkout still exists is
/// has its `graph` directory (the derived store) removed once nothing in the state directory was
/// written for this long, so the next request rebuilds it. The findings baselines beside it are kept,
/// and a store holding a user-named snapshot is kept whole: neither can be rebuilt from source.
const WORKFLOW_IDLE_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);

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
    let legacy_db = legacy_dir.join("graph.db");
    if !legacy_db.exists() {
        return;
    }
    let current = graph_db_path(root);
    if current == legacy_db || !current.exists() {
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
    for name in [
        "graph.db",
        "graph.db-wal",
        "graph.db-shm",
        "full-constructions.jsonl",
        "map.html",
    ] {
        let _ = std::fs::remove_file(legacy_dir.join(name));
    }
    // Removes the directory only when nothing else remains in it.
    let _ = std::fs::remove_dir(&legacy_dir);
}

/// Remove graphs whose repository no longer exists (superseded worktrees and clones), so the state
/// root does not keep a multi-gigabyte store per deleted checkout. A graph directory is removed
/// only when all of these hold: it is not `keep`; its `graph.db` opens and names a `repoRoot`; that
/// root is absent while the root's parent directory still exists (an unmounted volume is never
/// mistaken for a deleted checkout); and nothing in the directory was written within `min_age`.
/// A state directory named `wf_*` (a workflow checkout) whose checkout still exists and in which
/// nothing was written within `workflow_idle` loses only its `graph` subdirectory; findings
/// baselines stay, and the graph stays when its store holds a named snapshot, has no `graph.db` or
/// is `keep`. Any doubt leaves everything in place. The report lists what was removed.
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
        if dir == keep || !dir.is_dir() {
            continue;
        }
        let target = if is_orphaned(&dir, min_age) {
            dir
        } else if is_idle_workflow(&dir, workflow_idle) {
            dir.join("graph")
        } else {
            continue;
        };
        let bytes = directory_bytes(&target);
        if std::fs::remove_dir_all(&target).is_ok() {
            report.bytes_freed += bytes;
            report.removed.push(target);
        }
    }
    report
}

fn is_orphaned(dir: &Path, min_age: Duration) -> bool {
    let db = dir.join("graph").join("graph.db");
    if !db.is_file() {
        return false;
    }
    let Some(root) = stored_repo_root(&db) else {
        return false;
    };
    if root.exists() || !root.parent().is_some_and(Path::exists) {
        return false;
    }
    match newest_write(dir).and_then(|at| SystemTime::now().duration_since(at).ok()) {
        Some(idle) => idle >= min_age,
        None => false,
    }
}

fn is_idle_workflow(dir: &Path, workflow_idle: Duration) -> bool {
    let is_workflow = dir
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("wf_"));
    let db = dir.join("graph").join("graph.db");
    if !is_workflow || !db.is_file() || holds_named_snapshots(&db) != Some(false) {
        return false;
    }
    match newest_write(dir).and_then(|at| SystemTime::now().duration_since(at).ok()) {
        Some(idle) => idle >= workflow_idle,
        None => false,
    }
}

/// Whether the store holds any user-named snapshot. `None` when that cannot be read, which callers
/// treat as doubt.
fn holds_named_snapshots(db: &Path) -> Option<bool> {
    let connection = crate::store::open_store_read_only(db).ok()?;
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM named_snapshot", [], |row| row.get(0))
        .ok()?;
    Some(count > 0)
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
            } else if entry.file_name().to_string_lossy().ends_with("-shm") {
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
