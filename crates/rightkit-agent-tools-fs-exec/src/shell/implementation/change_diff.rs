use super::*;

// The shell tool's change record, used when the host has turned on `set_shell_change_diff`.
//
// Before a command runs, the workspace's files are read into a manifest (size, modified time and
// content up to a bound). Afterwards the workspace is read again and compared with it: every file
// the command changed, created or deleted gets a restore point in the session's history (so a
// rewind puts it back, exactly, whatever its encoding), and a bounded unified diff of the changes
// is appended to the result. With the option off none of this runs.

/// The hidden per-workspace state directory the history lives in (the same one the edit tools use):
/// `rightkit_agent_config::state_dir_name`.
pub fn change_state_dir() -> &'static str {
    rightkit_agent_config::state_dir_name()
}
pub const MANIFEST_MAX_FILES: usize = 20_000;
pub const MANIFEST_MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const MANIFEST_MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
pub const MANIFEST_MAX_NAMES: usize = 200_000;

/// What a bounded read of a file found.
pub enum BoundedRead {
    /// Missing, or could not be read.
    Gone,
    Bytes(Vec<u8>),
    /// More than the bound: nothing is held.
    TooLarge,
}

/// Reads at most `MANIFEST_MAX_FILE_BYTES` of `path`; a larger file is never read into memory.
pub fn read_bounded(path: &std::path::Path) -> BoundedRead {
    use std::io::Read as _;
    let Ok(file) = std::fs::File::open(path) else {
        return BoundedRead::Gone;
    };
    let mut bytes = Vec::new();
    if file
        .take(MANIFEST_MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return BoundedRead::Gone;
    }
    if bytes.len() as u64 > MANIFEST_MAX_FILE_BYTES {
        BoundedRead::TooLarge
    } else {
        BoundedRead::Bytes(bytes)
    }
}

/// The workspace's files (size, modified time, and content up to a bound) at one moment. Build
/// output, dependency folders, version-control internals and the host's state directory are not
/// tracked.
pub struct WorkspaceManifest {
    /// When the reading began.
    taken: std::time::SystemTime,
    /// Keyed by the path's bytes: comparing two paths a component at a time cost more than the
    /// rest of a reading of the workspace. What is reported is sorted as paths.
    files: std::collections::BTreeMap<std::ffi::OsString, ManifestEntry>,
    /// Every name (lower case) in each folder read, ignored and untracked ones too. A folder that
    /// was not read, or not to its end, is missing.
    pub listed: std::collections::HashMap<std::path::PathBuf, std::collections::HashSet<String>>,
}

pub struct ManifestEntry {
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
    /// `None` when the file was above the size bound; such a file cannot be restored.
    content: Option<std::sync::Arc<Vec<u8>>>,
    stamp: crate::file_stamp::Stamp,
    /// While the file has this stamp, it has this content. Not so for a file written just before
    /// it was read.
    settled: bool,
}

/// Bytes of file contents a session's last manifest may hold between two commands, and how many
/// sessions have one.
const REMEMBERED_BYTES: usize = 8 * 1024 * 1024;
const REMEMBERED_SESSIONS: usize = 4;

/// The workspace as the last command of a session left it. The next command's reading takes the
/// contents of untouched files from it instead of reading every file again.
type Remembered = Vec<(String, std::sync::Arc<WorkspaceManifest>)>;

fn remembered() -> std::sync::MutexGuard<'static, Remembered> {
    static LAST: std::sync::Mutex<Remembered> = std::sync::Mutex::new(Vec::new());
    LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn remember(session_id: &str, manifest: WorkspaceManifest) {
    let bytes: usize = manifest
        .files
        .values()
        .filter_map(|entry| entry.content.as_ref())
        .map(|content| content.len())
        .sum();
    let mut last = remembered();
    last.retain(|(session, _)| session != session_id);
    if bytes > REMEMBERED_BYTES {
        return;
    }
    if last.len() == REMEMBERED_SESSIONS {
        last.remove(0);
    }
    last.push((session_id.to_string(), std::sync::Arc::new(manifest)));
}

/// A new file counts as made by the command when its birth time is at most this much before the
/// workspace was read: some file systems keep time in steps.
pub const BIRTH_TIME_STEP: std::time::Duration = std::time::Duration::from_millis(20);

/// All names in `folder`, or `None` when they are more than `room` or one cannot be read.
pub fn names_in(
    folder: &std::path::Path,
    room: usize,
) -> Option<std::collections::HashSet<String>> {
    let mut names = std::collections::HashSet::new();
    for entry in std::fs::read_dir(folder).ok()? {
        if names.len() >= room {
            return None;
        }
        names.insert(folded(&entry.ok()?.file_name()));
    }
    Some(names)
}

pub fn folded(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

impl WorkspaceManifest {
    #[cfg(test)]
    pub fn take(workspace: &std::path::Path) -> Self {
        Self::scan(workspace, None)
    }

    /// Reads the workspace before a command of `session_id`. The content of a file that provably did
    /// not change since the session's last command is taken from that command's reading: it is what
    /// a rewind writes back, so size and time alone are not enough here.
    fn take_for(workspace: &std::path::Path, session_id: &str) -> Self {
        let last = remembered()
            .iter()
            .find(|(session, _)| session == session_id)
            .map(|(_, manifest)| manifest.clone());
        Self::scan_with(workspace, last.as_deref(), true)
    }

    /// Reads the workspace. The content of a file whose size and time are those in `previous` is
    /// taken from there.
    pub fn scan(workspace: &std::path::Path, previous: Option<&Self>) -> Self {
        Self::scan_with(workspace, previous, false)
    }

    fn scan_with(workspace: &std::path::Path, previous: Option<&Self>, strict: bool) -> Self {
        let taken = std::time::SystemTime::now();
        let walker = ignore::WalkBuilder::new(workspace)
            .hidden(false)
            .require_git(crate::path_access::in_git(workspace))
            .follow_links(false)
            .filter_entry(|entry| {
                let name = entry.file_name().to_str();
                !(name == Some(change_state_dir())
                    || matches!(
                        name,
                        Some(".git" | "node_modules" | "target" | ".venv" | "__pycache__")
                    ))
            })
            .build();
        let mut files = std::collections::BTreeMap::new();
        let mut listed = std::collections::HashMap::new();
        let mut names_left = MANIFEST_MAX_NAMES;
        let mut total = 0u64;
        for entry in walker.flatten() {
            let Some(kind) = entry.file_type() else {
                continue;
            };
            // A workspace root that is a link to a folder is read like a folder.
            if kind.is_dir() || (entry.depth() == 0 && entry.path().is_dir()) {
                if let Some(names) = names_in(entry.path(), names_left) {
                    names_left -= names.len();
                    listed.insert(entry.into_path(), names);
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if files.len() >= MANIFEST_MAX_FILES {
                break;
            }
            let path = entry.into_path();
            let (len, modified) = (meta.len(), meta.modified().ok());
            let stamp = crate::file_stamp::Stamp::of(&meta);
            let mut settled = stamp.is_settled(crate::file_stamp::nanos(taken));
            let content = if len > MANIFEST_MAX_FILE_BYTES
                || total.saturating_add(len) > MANIFEST_MAX_TOTAL_BYTES
            {
                None
            } else {
                let held = previous
                    .and_then(|old| old.files.get(path.as_os_str()))
                    .filter(|old| old.len == len && old.modified == modified)
                    .map(|old| (old.content.clone(), old.settled && old.stamp == stamp))
                    .filter(|(content, proven)| content.is_some() && (*proven || !strict));
                match held {
                    Some((content, proven)) => {
                        settled &= proven;
                        content
                    }
                    None => match read_bounded(&path) {
                        BoundedRead::Bytes(bytes) => Some(std::sync::Arc::new(bytes)),
                        _ => None,
                    },
                }
            };
            total = total.saturating_add(content.as_ref().map_or(0, |c| c.len() as u64));
            files.insert(
                path.into_os_string(),
                ManifestEntry {
                    len,
                    modified,
                    content,
                    stamp,
                    settled,
                },
            );
        }
        Self {
            taken,
            files,
            listed,
        }
    }

    /// The files created, changed or deleted between this state and `now`.
    pub fn changes_to(&self, now: &Self) -> Vec<std::path::PathBuf> {
        let mut changed: Vec<std::path::PathBuf> = now
            .files
            .iter()
            .filter(|(path, new)| {
                self.files.get(*path).is_none_or(|old| {
                    (old.len != new.len || old.modified != new.modified)
                        && (old.content.is_none() || old.content != new.content)
                })
            })
            .map(|(path, _)| std::path::PathBuf::from(path))
            .collect();
        changed.sort_unstable();
        let kept = changed.len();
        changed.extend(
            self.files
                .keys()
                .filter(|path| {
                    !now.files.contains_key(*path) && is_gone(std::path::Path::new(path))
                })
                .map(std::path::PathBuf::from),
        );
        changed[kept..].sort_unstable();
        changed
    }

    /// Whether nothing was at `path`, tracked or not, when this state was read. `false` when that
    /// is not known.
    pub fn was_absent(&self, workspace: &std::path::Path, path: &std::path::Path) -> bool {
        let Ok(relative) = path.strip_prefix(workspace) else {
            return false;
        };
        let mut folder = workspace.to_path_buf();
        for part in relative.components() {
            match self.listed.get(&folder) {
                None => return false,
                Some(names) if !names.contains(&folded(part.as_os_str())) => return true,
                Some(_) => folder.push(part),
            }
        }
        false
    }

    /// Whether the file at `path` was born after this state was read. A file that was only moved
    /// keeps its earlier birth time. `false` where the file system records none.
    pub fn was_born_since(&self, path: &std::path::Path) -> bool {
        std::fs::metadata(path)
            .and_then(|meta| meta.created())
            .is_ok_and(|born| born + BIRTH_TIME_STEP >= self.taken)
    }

    /// Whether something whose content was never held (ignored, past the file limit, a link) is
    /// gone from a folder that was read here.
    pub fn lost_unheld(&self, now: &Self) -> bool {
        let held: std::collections::HashSet<(&std::path::Path, String)> = self
            .files
            .keys()
            .map(std::path::Path::new)
            .chain(self.listed.keys().map(std::path::PathBuf::as_path))
            .filter_map(|path| Some((path.parent()?, folded(path.file_name()?))))
            .collect();
        self.listed.iter().any(|(folder, names)| {
            let left = now.listed.get(folder);
            names.iter().any(|name| {
                left.is_none_or(|left| !left.contains(name))
                    && !held.contains(&(folder.as_path(), name.clone()))
            })
        })
    }

    /// Write a restore point (the state here and the one in `now`) for every file that differs
    /// between the two. Reports the paths that could not be recorded and a bounded text diff of
    /// the changes.
    ///
    /// A rewind deletes a file recorded as new. So a file is recorded as new only when nothing was
    /// at its path before and either the command created and wrote it, or it is a moved file whose
    /// content comes back at its old path. When any content the command removed or overwrote cannot
    /// be put back, a new file may be its only copy: none is recorded as new then. Every other file
    /// that appeared is only named.
    pub fn record_changes(
        &self,
        now: &Self,
        workspace: &std::path::Path,
        session_id: &str,
    ) -> ChangeReport {
        let mut changed = self.changes_to(now);
        if changed.is_empty() {
            return ChangeReport::default();
        }
        let store = rightkit_agent_engine_history::HistoryStore::new(
            workspace,
            change_state_dir(),
            session_id,
        );
        let since = self
            .taken
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let comes_back: std::collections::HashSet<&[u8]> = changed
            .iter()
            .filter(|path| !now.files.contains_key(path.as_os_str()) && store.can_record(path))
            .filter_map(|path| self.files.get(path.as_os_str())?.content.as_ref())
            .map(|content| content.as_slice())
            .collect();
        let mut failed = Vec::new();
        let mut diff = DiffBudget::default();
        let mut lost = self.lost_unheld(now);
        // Files that were there come first: whether they can be put back decides about new ones.
        changed.sort_by_key(|path| !self.files.contains_key(path.as_os_str()));
        for path in &changed {
            let name = shown_name(workspace, path);
            let old = self.files.get(path.as_os_str());
            let new = now.files.get(path.as_os_str());
            let before = old
                .and_then(|entry| entry.content.as_ref())
                .map(|content| content.as_slice());
            let after = new
                .and_then(|entry| entry.content.as_ref())
                .map(|content| content.as_slice());
            let after_too_large = new.is_some() && after.is_none();
            let absent = old.is_none() && self.was_absent(workspace, path);
            if old.is_some() && new.is_none() && !place_is_free(workspace, path) {
                lost = true;
            }
            let modified = new.and_then(|entry| entry.modified);
            let written = modified.is_some_and(|at| at + BIRTH_TIME_STEP >= self.taken);
            if old.is_none() && !absent && modified.is_some() && !written {
                // It was there all along, out of sight (ignored, or past the file limit).
                continue;
            }
            let is_new = absent
                && !lost
                && ((written && self.was_born_since(path))
                    || after.is_some_and(|bytes| comes_back.contains(bytes)));
            if old.is_none() && !is_new {
                diff.omitted.push(format!("{name} (not shown)"));
                failed.push(name);
                continue;
            }
            diff.add(&name, old.is_some(), before, after, after_too_large);
            // An edit tool, or another command, has already recorded the change to this state.
            if !after_too_large && store.change_is_recorded(path, since, after) {
                continue;
            }
            let recorded = if !store.can_record(path) {
                // The history slot of this path is shared with another file's: recording here
                // would let a rewind write one file's content over the other.
                Err(std::io::Error::other(
                    "history slot belongs to another path",
                ))
            } else {
                match (old, before) {
                    (Some(_), Some(bytes)) => store.snapshot_bytes(path, bytes),
                    // Too large to have been held: no restore point is possible.
                    (Some(_), None) => Err(std::io::Error::other("file too large to snapshot")),
                    (None, _) => store.snapshot_absent(path),
                }
            }
            .and_then(|()| {
                if after_too_large {
                    store.record_after_file(path)
                } else {
                    store.record_after_bytes(path, after)
                }
            });
            if recorded.is_err() {
                lost |= old.is_some();
                failed.push(name);
            }
        }
        ChangeReport {
            failed,
            diff: diff.render(),
        }
    }
}

pub fn shown_name(workspace: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(workspace)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Whether the file that was at `path` is no longer there: nothing is, or a folder or a link took
/// its place.
pub fn is_gone(path: &std::path::Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => !meta.is_file(),
        Err(error) => matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        ),
    }
}

/// Whether a rewind could write a file at `path` again: nothing is there, and no folder above it
/// inside the workspace became a file or a link.
pub fn place_is_free(workspace: &std::path::Path, path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
        && path
            .ancestors()
            .skip(1)
            .take_while(|folder| *folder != workspace)
            .all(|folder| {
                std::fs::symlink_metadata(folder)
                    .ok()
                    .is_none_or(|meta| meta.is_dir())
            })
}

/// What one command changed: the files with no restore point and the text diff to show the model.
#[derive(Default)]
pub struct ChangeReport {
    pub failed: Vec<String>,
    /// The `changed by this command` notice and the per-file unified diffs; empty when nothing
    /// text-like changed.
    pub diff: String,
}

/// Most files whose diff a result carries, and most diff bytes in all.
pub const DIFF_MAX_FILES: usize = 5;
pub const DIFF_MAX_BYTES: usize = 4096;
/// A file pair whose line counts multiply past this is named but not diffed (the line diff is
/// quadratic).
pub const DIFF_MAX_LINE_PRODUCT: usize = 4_000_000;

/// Collects the per-file diffs of one command under the file and byte caps.
#[derive(Default)]
pub struct DiffBudget {
    pub shown: Vec<String>,
    pub omitted: Vec<String>,
    pub bytes: usize,
}

impl DiffBudget {
    pub fn add(
        &mut self,
        name: &str,
        existed_before: bool,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
        after_too_large: bool,
    ) {
        // Credential-style files are named, never quoted back to the model.
        let file_name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if file_name.starts_with(".env") {
            self.omitted.push(format!("{name} (not shown)"));
            return;
        }
        // A file too large to have been held, before or after, cannot be diffed.
        if (existed_before && before.is_none()) || after_too_large {
            self.omitted.push(format!("{name} (too large to diff)"));
            return;
        }
        let as_text = |bytes: Option<&[u8]>| -> Option<String> {
            match bytes {
                None => Some(String::new()),
                Some(bytes) if bytes.contains(&0) => None,
                Some(bytes) => String::from_utf8(bytes.to_vec()).ok(),
            }
        };
        let (Some(old), Some(new)) = (as_text(before), as_text(after)) else {
            self.omitted.push(format!("{name} (binary)"));
            return;
        };
        if old.lines().count().saturating_mul(new.lines().count()) > DIFF_MAX_LINE_PRODUCT {
            self.omitted.push(format!("{name} (too large to diff)"));
            return;
        }
        let text = rightkit_agent_engine_history::unified_diff(&old, &new, name);
        if text.is_empty() {
            return;
        }
        if self.shown.len() >= DIFF_MAX_FILES || self.bytes + text.len() > DIFF_MAX_BYTES {
            self.omitted.push(format!("{name} (not shown)"));
            return;
        }
        self.bytes += text.len();
        self.shown.push(text);
    }

    pub fn render(self) -> String {
        if self.shown.is_empty() && self.omitted.is_empty() {
            return String::new();
        }
        let mut out = format!("[{}: changed by this command]\n", shell_notice_label());
        for text in &self.shown {
            out.push_str(text);
            if !text.ends_with('\n') {
                out.push('\n');
            }
        }
        if !self.omitted.is_empty() {
            out.push_str(&format!("also changed: {}\n", self.omitted.join(", ")));
        }
        out
    }
}

/// A command running in the background (or in a terminal), and the workspace as it was when its
/// changes were last recorded.
#[cfg(feature = "host")]
pub struct BackgroundTracker {
    pub shell_id: String,
    pub workspace: std::path::PathBuf,
    pub before: std::sync::Arc<WorkspaceManifest>,
    pub store: crate::background_shell::BgStore,
    pub settled: std::sync::Arc<tokio::sync::Notify>,
    /// No turn is running. A change may then be the user's own edit, so it is named at a rewind
    /// and never recorded.
    pub between_turns: bool,
}

#[cfg(feature = "host")]
impl BackgroundTracker {
    pub fn still_running(&self) -> bool {
        self.store
            .lock()
            .ok()
            .and_then(|shells| shells.get(&self.shell_id).cloned())
            .is_some_and(|shell| shell.status() == crate::background_shell::BgStatus::Running)
    }
}

#[cfg(feature = "host")]
pub fn background_trackers(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<BackgroundTracker>>> {
    static TRACKERS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Vec<BackgroundTracker>>>,
    > = std::sync::OnceLock::new();
    TRACKERS.get_or_init(Default::default)
}

#[cfg(feature = "host")]
pub fn take_background_trackers(
    session_id: &str,
    shell_id: Option<&str>,
) -> Vec<BackgroundTracker> {
    let mut all = background_trackers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(list) = all.get_mut(session_id) else {
        return Vec::new();
    };
    let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(list)
        .into_iter()
        .partition(|tracker| shell_id.is_none_or(|id| tracker.shell_id == id));
    *list = kept;
    if list.is_empty() {
        all.remove(session_id);
    }
    taken
}

#[cfg(feature = "host")]
pub fn keep_background_tracker(session_id: &str, tracker: BackgroundTracker) {
    background_trackers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(session_id.to_string())
        .or_default()
        .push(tracker);
}

/// Per session, the files that had changed when a command tracked between turns exited. Only the
/// names are kept: the command's workspace manifest (up to `MANIFEST_MAX_TOTAL_BYTES`) is dropped
/// with its tracker.
#[cfg(feature = "host")]
pub fn exited_changes() -> std::sync::MutexGuard<
    'static,
    std::collections::HashMap<String, std::collections::BTreeSet<std::path::PathBuf>>,
> {
    static EXITED: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<String, std::collections::BTreeSet<std::path::PathBuf>>,
        >,
    > = std::sync::OnceLock::new();
    EXITED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(feature = "host")]
#[derive(Default)]
pub struct Turns {
    /// `None` until a turn's start or a settle says whether a turn is running.
    pub running: Option<bool>,
    /// The turns that started and have not ended.
    pub open: std::collections::HashSet<u64>,
}

/// The lock is held while the trackers are read and written, so a turn's start and end never
/// overlap.
#[cfg(feature = "host")]
pub type TurnRunning = std::sync::Arc<tokio::sync::Mutex<Turns>>;

#[cfg(feature = "host")]
fn all_turns() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, TurnRunning>> {
    static TURNS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, TurnRunning>>,
    > = std::sync::OnceLock::new();
    TURNS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(feature = "host")]
fn turn_running(session_id: &str) -> TurnRunning {
    all_turns()
        .entry(session_id.to_string())
        .or_default()
        .clone()
}

/// Drop what a session that left memory keeps here. A command of it that is still running stays
/// tracked, and so do the names a later rewind reports, unless the session is `deleted`.
#[doc(hidden)]
pub fn release_file_tracking(session_id: &str, deleted: bool) {
    remembered().retain(|(session, _)| session != session_id);
    #[cfg(feature = "host")]
    {
        if deleted {
            for tracker in take_background_trackers(session_id, None) {
                tracker.settled.notify_one();
            }
            exited_changes().remove(session_id);
        }
        let tracked = background_trackers()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(session_id);
        let mut turns = all_turns();
        // Somebody who holds the turn's lock now goes on with the same one.
        let idle = turns
            .get(session_id)
            .is_some_and(|turn| std::sync::Arc::strong_count(turn) == 1);
        if idle && !tracked {
            turns.remove(session_id);
        }
    }
    #[cfg(not(feature = "host"))]
    let _ = deleted;
}

/// The workspace now, read against the state `before`.
#[cfg(feature = "host")]
pub async fn scan_since(
    workspace: &std::path::Path,
    before: &std::sync::Arc<WorkspaceManifest>,
) -> Option<std::sync::Arc<WorkspaceManifest>> {
    let (workspace, before) = (workspace.to_path_buf(), before.clone());
    tokio::task::spawn_blocking(move || WorkspaceManifest::scan(&workspace, Some(&before)))
        .await
        .ok()
        .map(std::sync::Arc::new)
}

/// Record what tracked background commands changed during the turn, through the same history store
/// a foreground command uses, and start again from the state just read: recording from the
/// command's start each time would put earlier turns' and the user's own edits into the newest
/// restore point.
#[cfg(feature = "host")]
pub async fn settle_background_tracker(session_id: &str, shell_id: Option<&str>, turn_over: bool) {
    for mut tracker in take_background_trackers(session_id, shell_id) {
        if tracker.between_turns {
            if !tracker.still_running() {
                if let Some(now) = scan_since(&tracker.workspace, &tracker.before).await {
                    let changed = tracker.before.changes_to(&now);
                    if !changed.is_empty() {
                        exited_changes()
                            .entry(session_id.to_string())
                            .or_default()
                            .extend(changed);
                    }
                    tracker.settled.notify_one();
                    continue;
                }
            }
            keep_background_tracker(session_id, tracker);
            continue;
        }
        // Asked before the files are read: what the command writes last is then in the reading.
        let running = tracker.still_running();
        if let Some(now) = scan_since(&tracker.workspace, &tracker.before).await {
            let (workspace, before) = (tracker.workspace.clone(), tracker.before.clone());
            let (state, session) = (now.clone(), session_id.to_string());
            let failed = tokio::task::spawn_blocking(move || {
                before.record_changes(&state, &workspace, &session)
            })
            .await
            .unwrap_or_default()
            .failed;
            if !failed.is_empty() {
                tracing::warn!(session_id, files = ?failed, "background command: no restore point for some files");
            }
            tracker.before = now;
        }
        if running {
            tracker.between_turns = turn_over;
            keep_background_tracker(session_id, tracker);
        } else {
            tracker.settled.notify_one();
        }
    }
}

#[cfg(feature = "host")]
pub async fn watch_background_changes(
    session_id: String,
    workspace: std::path::PathBuf,
    shell_id: String,
    store: crate::background_shell::BgStore,
    before: WorkspaceManifest,
) {
    let settled = std::sync::Arc::new(tokio::sync::Notify::new());
    let turn = turn_running(&session_id);
    let running = turn.lock().await;
    keep_background_tracker(
        &session_id,
        BackgroundTracker {
            shell_id: shell_id.clone(),
            workspace,
            before: std::sync::Arc::new(before),
            store: store.clone(),
            settled: settled.clone(),
            // A command that starts after its turn was ended (a cancelled call).
            between_turns: running.running == Some(false),
        },
    );
    drop(running);
    tokio::spawn(async move {
        let mut events = crate::background_shell::subscribe_shell_events();
        loop {
            let running = store
                .lock()
                .ok()
                .and_then(|shells| shells.get(&shell_id).cloned())
                .is_some_and(|shell| shell.status() == crate::background_shell::BgStatus::Running);
            if !running {
                let turn = turn_running(&session_id);
                let _order = turn.lock().await;
                settle_background_tracker(&session_id, Some(&shell_id), false).await;
                return;
            }
            tokio::select! {
                changed = events.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                // The command's changes are recorded and it is no longer tracked.
                _ = settled.notified() => return,
            }
        }
    });
}

/// A name for one turn, taken before `begin_turn_file_tracking` so that a host can end the turn
/// even when the start is abandoned half-way.
#[cfg(feature = "host")]
pub fn new_file_tracking_turn() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// With `set_shell_change_diff`: every turn of the session is over. Records what every background
/// command of the session changed; a command that is still running stays tracked. A host calls
/// this and `background_changes_since_turn` before a rewind. One turn ends with
/// `settle_turn_file_tracking`.
#[cfg(feature = "host")]
pub async fn settle_background_file_tracking(session_id: &str) {
    let mut turns = turn_running(session_id).lock_owned().await;
    turns.open.clear();
    turns.running = Some(false);
    settle_holding(session_id, turns, true).await;
}

/// With `set_shell_change_diff`: the turn `turn` ended. Does nothing when it already has. While
/// another turn of the session is running, what has changed is recorded and tracking goes on.
#[cfg(feature = "host")]
pub async fn settle_turn_file_tracking(session_id: &str, turn: u64) {
    let mut turns = turn_running(session_id).lock_owned().await;
    if !turns.open.remove(&turn) {
        return;
    }
    let over = turns.open.is_empty();
    if over {
        turns.running = Some(false);
    }
    settle_holding(session_id, turns, over).await;
}

/// Settles on a task of its own, holding the turn lock: a caller that goes away during the
/// reading does not lose the trackers.
#[cfg(feature = "host")]
pub async fn settle_holding(
    session_id: &str,
    turns: tokio::sync::OwnedMutexGuard<Turns>,
    turn_over: bool,
) {
    let session_id = session_id.to_string();
    let _ = tokio::spawn(async move {
        settle_background_tracker(&session_id, None, turn_over).await;
        drop(turns);
    })
    .await;
}

/// With `set_shell_change_diff`: a host calls this after a driver's tool call. Inside a turn it
/// does nothing. A driver that runs no turn the host is told of has no turn end to settle at, so
/// what its commands changed up to here is recorded, and what changes later is only named.
#[cfg(feature = "host")]
pub async fn settle_file_tracking_outside_turn(session_id: &str) {
    let turn = turn_running(session_id);
    let mut turns = turn.lock().await;
    if turns.running != Some(true) {
        settle_background_tracker(session_id, None, true).await;
        turns.running = Some(false);
    }
}

/// With `set_shell_change_diff`: the turn `turn` starts. What changed since the last one, by the
/// user or by a background command, is not this turn's, so the running commands are tracked from
/// the workspace as it is now. While another turn is running, what changed is that turn's and is
/// recorded first.
#[cfg(feature = "host")]
pub async fn begin_turn_file_tracking(session_id: &str, turn: u64) {
    let mut turns = turn_running(session_id).lock_owned().await;
    let another_is_running = !turns.open.is_empty();
    turns.open.insert(turn);
    turns.running = Some(true);
    if another_is_running {
        settle_holding(session_id, turns, false).await;
        return;
    }
    let session_id = session_id.to_string();
    // On a task of its own, as `settle_holding` is.
    let _ = tokio::spawn(async move {
        restart_background_trackers(&session_id).await;
        drop(turns);
    })
    .await;
}

#[cfg(feature = "host")]
pub async fn restart_background_trackers(session_id: &str) {
    exited_changes().remove(session_id);
    for mut tracker in take_background_trackers(session_id, None) {
        if !tracker.still_running() {
            tracker.settled.notify_one();
            continue;
        }
        if let Some(now) = scan_since(&tracker.workspace, &tracker.before).await {
            tracker.before = now;
        }
        tracker.between_turns = false;
        keep_background_tracker(session_id, tracker);
    }
}

/// With `set_shell_change_diff`: the files that changed after the last turn ended while a
/// background command of the session was tracked. Nothing tells the command's changes from the
/// user's, so they have no restore point; a rewind names them.
#[cfg(feature = "host")]
pub async fn background_changes_since_turn(session_id: &str) -> Vec<std::path::PathBuf> {
    let turn = turn_running(session_id);
    let _order = turn.lock().await;
    let states: Vec<_> = background_trackers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(session_id)
        .into_iter()
        .flatten()
        .filter(|tracker| tracker.between_turns)
        .map(|tracker| (tracker.workspace.clone(), tracker.before.clone()))
        .collect();
    let mut changed = exited_changes()
        .get(session_id)
        .cloned()
        .unwrap_or_default();
    for (workspace, before) in states {
        if let Some(now) = scan_since(&workspace, &before).await {
            changed.extend(before.changes_to(&now));
        }
    }
    changed.into_iter().collect()
}

/// With `set_shell_change_diff`: a rewind or redo has written files. They are not reported as
/// changes by `background_changes_since_turn` afterwards.
#[cfg(feature = "host")]
pub async fn rebase_background_file_tracking(session_id: &str) {
    let turn = turn_running(session_id);
    let _order = turn.lock().await;
    exited_changes().remove(session_id);
    for mut tracker in take_background_trackers(session_id, None) {
        if let Some(now) = scan_since(&tracker.workspace, &tracker.before).await {
            tracker.before = now;
        }
        keep_background_tracker(session_id, tracker);
    }
}

/// With `set_shell_change_diff`: runs the command with the workspace read before and compared
/// after (see the top of this file), so a rewind restores what it changed and the result shows the
/// change. A command run in the background or in a terminal changes files after this call returns:
/// the workspace is read now, and the changes are recorded when the command exits or the turn ends.
pub async fn execute_shell_tracked(
    args: Value,
    ctx: &ToolContext,
    flavor: ShellFlavor,
) -> ToolResult {
    let outlives_call = shell_outlives_call(&args);
    let track = !ctx.workspace_root.as_os_str().is_empty() && !ctx.session_id.is_empty();
    #[cfg(feature = "host")]
    if track && outlives_call {
        if let Some(store) = ctx.background_shells.clone() {
            let (root, session) = (ctx.workspace_root.clone(), ctx.session_id.clone());
            let before =
                tokio::task::spawn_blocking(move || WorkspaceManifest::take_for(&root, &session))
                    .await
                    .ok();
            let result = execute_shell_protected(args, ctx, flavor).await;
            if let (Some(before), Some(shell_id)) = (before, result.process_id.clone()) {
                watch_background_changes(
                    ctx.session_id.clone(),
                    ctx.workspace_root.clone(),
                    shell_id,
                    store,
                    before,
                )
                .await;
            }
            return result;
        }
    }
    let before = if track && !outlives_call {
        let (root, session) = (ctx.workspace_root.clone(), ctx.session_id.clone());
        tokio::task::spawn_blocking(move || WorkspaceManifest::take_for(&root, &session))
            .await
            .ok()
    } else {
        None
    };
    let result = execute_shell_protected(args, ctx, flavor).await;
    let Some(before) = before else {
        return result;
    };
    let root = ctx.workspace_root.clone();
    let session = ctx.session_id.clone();
    let report = tokio::task::spawn_blocking(move || {
        let now = WorkspaceManifest::scan(&root, Some(&before));
        let report = before.record_changes(&now, &root, &session);
        remember(&session, now);
        report
    })
    .await
    .unwrap_or_default();
    let ChangeReport { failed, diff } = report;
    let mut result = result;
    if !diff.is_empty() {
        result.content = format!("{}\n\n{}", result.content, diff.trim_end());
    }
    if failed.is_empty() {
        return result;
    }
    result.content = format!(
        "{}\n\n[{}: no restore point could be stored for {}; a rewind will not restore {}.]",
        result.content,
        shell_notice_label(),
        failed.join(", "),
        if failed.len() == 1 { "it" } else { "them" }
    );
    result
}

#[cfg(test)]
pub mod change_record_tests {
    use super::*;

    fn record(before: &WorkspaceManifest, workspace: &std::path::Path) {
        let now = WorkspaceManifest::scan(workspace, Some(before));
        before.record_changes(&now, workspace, "s1");
    }

    fn rewind(workspace: &std::path::Path) {
        rightkit_agent_engine_history::HistoryStore::new(workspace, change_state_dir(), "s1")
            .restore_since(workspace, 0);
    }

    fn settle_clock() {
        std::thread::sleep(std::time::Duration::from_millis(60));
    }

    #[test]
    fn a_later_reading_takes_only_proven_contents_from_the_last_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = root.join("a.txt");
        std::fs::write(&path, "one").unwrap();
        let mut last = WorkspaceManifest::take(root);
        assert!(!last.files[path.as_os_str()].settled, "just written");
        let planted = std::sync::Arc::new(b"old".to_vec());
        last.files.get_mut(path.as_os_str()).unwrap().content = Some(planted.clone());
        let read = |last: &WorkspaceManifest| {
            WorkspaceManifest::scan_with(root, Some(last), true).files[path.as_os_str()]
                .content
                .clone()
                .unwrap()
        };
        assert_eq!(read(&last).as_slice(), b"one", "not settled: read again");
        last.files.get_mut(path.as_os_str()).unwrap().settled = true;
        assert_eq!(read(&last), planted, "settled and untouched: taken over");
        settle_clock();
        std::fs::write(&path, "two").unwrap();
        assert_eq!(read(&last).as_slice(), b"two");
    }

    #[test]
    fn a_released_session_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let session = "release-tracking-test";
        remember(session, WorkspaceManifest::take(tmp.path()));
        let _ = turn_running(session);
        exited_changes()
            .entry(session.to_string())
            .or_default()
            .insert(tmp.path().join("a"));
        release_file_tracking(session, false);
        assert!(!remembered().iter().any(|(held, _)| held == session));
        assert!(!all_turns().contains_key(session));
        assert!(exited_changes().contains_key(session), "a rewind names it");
        release_file_tracking(session, true);
        assert!(!exited_changes().contains_key(session));
    }

    #[test]
    fn a_file_that_only_became_visible_is_not_deleted_by_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(root.join(".env"), "KEY=made-up").unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::write(root.join(".gitignore"), "# nothing\n").unwrap();
        record(&before, root);
        rewind(root);
        assert_eq!(
            std::fs::read_to_string(root.join(".env")).unwrap(),
            "KEY=made-up"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".gitignore")).unwrap(),
            ".env\n"
        );
    }

    #[test]
    fn a_moved_large_file_survives_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bytes = vec![7u8; 2 * 1024 * 1024];
        std::fs::write(root.join("video.bin"), &bytes).unwrap();
        std::fs::create_dir(root.join("assets")).unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::rename(root.join("video.bin"), root.join("assets/video.bin")).unwrap();
        record(&before, root);
        rewind(root);
        assert_eq!(std::fs::read(root.join("assets/video.bin")).unwrap(), bytes);
    }

    #[test]
    fn a_rewind_removes_what_the_command_created_and_moves_back_what_it_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("a.txt"), "kept").unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::rename(root.join("a.txt"), root.join("b.txt")).unwrap();
        std::fs::write(root.join("new.txt"), "made").unwrap();
        record(&before, root);
        rewind(root);
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "kept");
        assert!(!root.join("b.txt").exists());
        assert!(!root.join("new.txt").exists());
    }

    #[test]
    fn a_copy_of_a_removed_large_file_survives_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bytes = vec![7u8; 2 * 1024 * 1024];
        std::fs::write(root.join("video.bin"), &bytes).unwrap();
        std::fs::create_dir(root.join("assets")).unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        // A new file with a new birth time, as `cp` makes it (`std::fs::copy` may clone both).
        std::fs::write(root.join("assets/video.bin"), &bytes).unwrap();
        std::fs::remove_file(root.join("video.bin")).unwrap();
        record(&before, root);
        rewind(root);
        assert_eq!(std::fs::read(root.join("assets/video.bin")).unwrap(), bytes);
    }

    #[test]
    fn a_file_made_from_a_removed_ignored_file_survives_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join(".gitignore"), "*.mov\n").unwrap();
        std::fs::write(root.join("raw.mov"), "footage").unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::write(root.join("out.mp4"), "footage, converted").unwrap();
        std::fs::remove_file(root.join("raw.mov")).unwrap();
        record(&before, root);
        rewind(root);
        assert!(root.join("out.mp4").exists());
    }

    #[test]
    fn a_folder_replaced_by_a_file_is_recorded_and_costs_no_moved_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("conf")).unwrap();
        std::fs::write(root.join("conf/a"), "removed").unwrap();
        std::fs::write(root.join("conf/b"), "moved").unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::rename(root.join("conf/b"), root.join("kept.txt")).unwrap();
        std::fs::remove_dir_all(root.join("conf")).unwrap();
        std::fs::write(root.join("conf"), "x").unwrap();
        record(&before, root);
        rewind(root);
        assert_eq!(
            std::fs::read_to_string(root.join("kept.txt")).unwrap(),
            "moved"
        );
        // With the file out of the way the removed one can come back.
        std::fs::remove_file(root.join("conf")).unwrap();
        rewind(root);
        assert_eq!(
            std::fs::read_to_string(root.join("conf/a")).unwrap(),
            "removed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_is_removed_by_a_rewind_in_a_linked_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("real")).unwrap();
        let root = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path().join("real"), &root).unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(&root);
        std::fs::write(root.join("new.txt"), "made").unwrap();
        record(&before, &root);
        rewind(&root);
        assert!(!root.join("new.txt").exists());
    }

    /// A background command that stays running, tracked for `session`.
    #[cfg(all(unix, feature = "host"))]
    async fn track_a_running_command(
        session: &str,
        root: &std::path::Path,
    ) -> (crate::background_shell::BgStore, String) {
        let _ = crate::process_resource_authority::install_process_resource_profile(
            rightkit_agent_engine_runtime_resources::ResourceProfile::Expanded,
        );
        let store = crate::background_shell::BgStore::default();
        let shell_id =
            crate::background_shell::spawn_background("sleep 30".into(), root, &store, None)
                .unwrap();
        watch_background_changes(
            session.into(),
            root.to_path_buf(),
            shell_id.clone(),
            store.clone(),
            WorkspaceManifest::take(root),
        )
        .await;
        (store, shell_id)
    }

    /// Whether `bytes` are still at `path`, or in the folder a given-up redo is kept in.
    fn recoverable(root: &std::path::Path, path: &std::path::Path, bytes: &[u8]) -> bool {
        let store =
            rightkit_agent_engine_history::HistoryStore::new(root, change_state_dir(), "s1");
        store.discard_redo().unwrap();
        std::fs::read(path).is_ok_and(|held| held == bytes)
            || std::fs::read_dir(store.kept_dir())
                .into_iter()
                .flatten()
                .flatten()
                .flat_map(|time| {
                    std::fs::read_dir(time.path())
                        .into_iter()
                        .flatten()
                        .flatten()
                })
                .any(|slot| {
                    std::fs::read(slot.path().join("current")).is_ok_and(|held| held == bytes)
                })
    }

    // `cp /outside/x . && rm /outside/x`, and `git stash pop` of an untracked file: the command
    // only makes a file here, and nothing in the workspace shows it is the only copy.
    #[test]
    fn a_file_brought_from_outside_the_command_s_view_is_recoverable_after_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::write(root.join("x"), "the only copy").unwrap();
        record(&before, root);
        rewind(root);
        assert!(recoverable(root, &root.join("x"), b"the only copy"));
    }

    #[test]
    fn a_copy_whose_original_a_later_command_removed_is_recoverable_after_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bytes = vec![7u8; 2 * 1024 * 1024];
        std::fs::write(root.join("video.bin"), &bytes).unwrap();
        std::fs::create_dir(root.join("assets")).unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::write(root.join("assets/video.bin"), &bytes).unwrap();
        record(&before, root);
        let before = WorkspaceManifest::take(root);
        std::fs::remove_file(root.join("video.bin")).unwrap();
        record(&before, root);
        rewind(root);
        assert!(recoverable(root, &root.join("assets/video.bin"), &bytes));
    }

    #[test]
    fn a_copy_of_an_ignored_file_that_was_then_emptied_is_recoverable_after_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join(".gitignore"), "*.mov\n").unwrap();
        std::fs::write(root.join("raw.mov"), "footage").unwrap();
        settle_clock();
        let before = WorkspaceManifest::take(root);
        std::fs::write(root.join("kept.bin"), "footage").unwrap();
        std::fs::write(root.join("raw.mov"), "").unwrap();
        record(&before, root);
        rewind(root);
        assert!(recoverable(root, &root.join("kept.bin"), b"footage"));
    }

    #[cfg(all(unix, feature = "host"))]
    #[tokio::test]
    async fn a_late_end_of_an_earlier_turn_leaves_the_running_one_tracked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let session = "late-end";
        let (store, shell_id) = track_a_running_command(session, root).await;
        let (first, second) = (new_file_tracking_turn(), new_file_tracking_turn());
        begin_turn_file_tracking(session, first).await;
        settle_turn_file_tracking(session, first).await;
        begin_turn_file_tracking(session, second).await;
        settle_turn_file_tracking(session, first).await;
        std::fs::write(root.join("a.txt"), "made in the second turn").unwrap();
        // Not a change between turns: the second turn has not ended.
        assert!(background_changes_since_turn(session).await.is_empty());
        store.lock().unwrap().get(&shell_id).unwrap().kill();
        take_background_trackers(session, None);
    }

    #[cfg(all(unix, feature = "host"))]
    #[tokio::test]
    async fn an_abandoned_turn_start_keeps_the_running_command_tracked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let session = "abandoned-start";
        let (store, shell_id) = track_a_running_command(session, root).await;
        let turn = new_file_tracking_turn();
        // Polled once, then dropped while the workspace is read.
        tokio::select! {
            biased;
            () = begin_turn_file_tracking(session, turn) => {}
            () = std::future::ready(()) => {}
        }
        settle_turn_file_tracking(session, turn).await;
        let tracked = take_background_trackers(session, None).len();
        store.lock().unwrap().get(&shell_id).unwrap().kill();
        assert_eq!(tracked, 1);
    }

    #[cfg(all(unix, feature = "host"))]
    #[tokio::test]
    async fn an_edit_between_turns_survives_a_rewind_of_the_next_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let session = "next-turn";
        std::fs::write(root.join("a.txt"), "one").unwrap();
        let (store, shell_id) = track_a_running_command(session, root).await;
        settle_background_file_tracking(session).await;
        std::fs::write(root.join("a.txt"), "edited by hand").unwrap();
        settle_clock();
        begin_turn_file_tracking(session, new_file_tracking_turn()).await;
        std::fs::write(root.join("b.txt"), "made in the turn").unwrap();
        settle_background_file_tracking(session).await;
        rightkit_agent_engine_history::HistoryStore::new(root, change_state_dir(), session)
            .restore_since(root, 0);
        store.lock().unwrap().get(&shell_id).unwrap().kill();
        take_background_trackers(session, None);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "edited by hand"
        );
        assert!(!root.join("b.txt").exists());
    }

    #[cfg(all(unix, feature = "host"))]
    #[tokio::test]
    async fn without_a_turn_an_edit_after_a_tool_call_survives_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let session = "no-turn";
        std::fs::write(root.join("a.txt"), "one").unwrap();
        let (store, shell_id) = track_a_running_command(session, root).await;
        settle_file_tracking_outside_turn(session).await;
        std::fs::write(root.join("a.txt"), "edited by hand").unwrap();
        store.lock().unwrap().get(&shell_id).unwrap().kill();
        // What the watcher does when the command ends.
        settle_background_tracker(session, Some(&shell_id), false).await;
        rightkit_agent_engine_history::HistoryStore::new(root, change_state_dir(), session)
            .restore_since(root, 0);
        take_background_trackers(session, None);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "edited by hand"
        );
    }

    #[cfg(feature = "host")]
    #[tokio::test]
    async fn a_change_between_turns_is_named_and_left_alone_by_a_rewind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("a.txt"), "one").unwrap();
        keep_background_tracker(
            "between-turns",
            BackgroundTracker {
                shell_id: "none".into(),
                workspace: root.to_path_buf(),
                before: std::sync::Arc::new(WorkspaceManifest::take(root)),
                store: Default::default(),
                settled: Default::default(),
                between_turns: true,
            },
        );
        std::fs::write(root.join("a.txt"), "edited by hand").unwrap();
        settle_background_file_tracking("between-turns").await;
        assert_eq!(
            background_changes_since_turn("between-turns").await,
            vec![root.join("a.txt")]
        );
        rightkit_agent_engine_history::HistoryStore::new(root, change_state_dir(), "between-turns")
            .restore_since(root, 0);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "edited by hand"
        );
        take_background_trackers("between-turns", None);
    }

    #[cfg(feature = "host")]
    #[tokio::test]
    async fn a_command_that_exits_between_turns_leaves_names_and_no_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let session = "exited-between-turns";
        std::fs::write(root.join("a.txt"), "one").unwrap();
        let before = std::sync::Arc::new(WorkspaceManifest::take(root));
        let manifest = std::sync::Arc::downgrade(&before);
        keep_background_tracker(
            session,
            BackgroundTracker {
                // Not in the store, so it reads as exited.
                shell_id: "none".into(),
                workspace: root.to_path_buf(),
                before,
                store: Default::default(),
                settled: Default::default(),
                between_turns: true,
            },
        );
        std::fs::write(root.join("a.txt"), "written by the command").unwrap();
        // What the watcher does when the command ends.
        settle_background_tracker(session, Some("none"), false).await;
        assert!(manifest.upgrade().is_none());
        assert_eq!(
            background_changes_since_turn(session).await,
            vec![root.join("a.txt")]
        );
        begin_turn_file_tracking(session, new_file_tracking_turn()).await;
        assert!(background_changes_since_turn(session).await.is_empty());
    }
}
