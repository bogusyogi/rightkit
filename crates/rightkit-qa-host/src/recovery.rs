use rightkit_fs::{
    copy_tree, ensure_private_dir, migrate_dir, remove_tree, write_private_file, CopyOptions,
    FsError, RemoveOptions,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const MANIFEST: &str = "manifest.json";
const LIVE_APP_USED: &str = "live-app-used";
const PROBLEM: &str = "problem.txt";
const SESSION_DATA: &str = "session-data.json";
const RESTART: &str = "restart-asked";
const NEXT_APP: &str = "next-app";
const GUARDED_APP: &str = "guarded-app";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Entry {
    Folder,
    File { bytes: u64, blake3: String },
    Link(PathBuf),
}

type Tree = BTreeMap<String, Entry>;

type Newest<'a> = &'a dyn Fn(&Path) -> Option<i64>;

#[derive(Serialize, Deserialize)]
struct Manifest {
    key: String,
    #[serde(default)]
    newest: Option<i64>,
    roots: Vec<Root>,
    // A 0.4.0 journal contains only roots that existed before the session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    absent: Vec<Absent>,
    // Survives popping a restored root, including a crash before the final cleanup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    baselines: Option<Vec<Baseline>>,
}

#[derive(Serialize, Deserialize)]
struct Baseline {
    live: PathBuf,
    session: PathBuf,
    newest: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct Absent {
    live: PathBuf,
    first_missing: PathBuf,
    session: PathBuf,
}

// Only NotFound means absent. Never treat a link, file or unreadable directory as empty.
fn directory(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(format!("{} is not a directory", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(at(path)(error)),
    }
}

impl Absent {
    #[cfg(test)]
    fn record(live: &Path, index: usize) -> Result<Self, String> {
        let mut first = live;
        while let Some(parent) = first.parent() {
            if directory(parent)? {
                break;
            }
            first = parent;
        }
        // Siblings can share a missing parent. Park each outside it, even on the same tick.
        let session = beside(&replaced(first)?, &format!("-{index}"));
        if directory(&session)? {
            return Err(format!("{} already exists", session.display()));
        }
        Ok(Self {
            live: live.to_owned(),
            first_missing: first.to_owned(),
            session,
        })
    }

    fn exists(&self) -> Result<bool, String> {
        let mut path = self.first_missing.clone();
        let tail = self.live.strip_prefix(&path).map_err(|e| e.to_string())?;
        for name in tail {
            if !directory(&path)? {
                return Ok(false);
            }
            path.push(name);
        }
        directory(&path)
    }

    fn remove_empty_parents(&self) -> Result<(), String> {
        for path in self.live.ancestors().skip(1) {
            if !path.starts_with(&self.first_missing) {
                break;
            }
            match fs::remove_dir(path) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => break,
                Err(e) => return Err(at(path)(e)),
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Root {
    live: PathBuf,
    tree: Tree,
    /// The folders of this root that were not copied, so the tree does not name them.
    #[serde(default)]
    left_out: Vec<String>,
}

/// The journalled snapshot of one app's data and the way back to it.
pub struct Recovery {
    folder: PathBuf,
    #[cfg(test)]
    flush: Flush,
    #[cfg(test)]
    left_out: &'static [&'static str],
}

fn beside(live: &Path, suffix: &str) -> PathBuf {
    let mut name = live.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    live.with_file_name(name)
}

fn held(live: &Path) -> PathBuf {
    beside(live, ".qa-snapshot")
}

fn working(live: &Path) -> PathBuf {
    beside(live, ".qa-working")
}

fn replaced(live: &Path) -> Result<PathBuf, String> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.map_err(|e| e.to_string())?.as_millis();
    Ok(beside(live, &format!(".qa-session-{now}")))
}

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

fn hash(path: &Path) -> Result<Entry, String> {
    let mut hasher = blake3::Hasher::new();
    let mut file = fs::File::open(path).map_err(at(path))?;
    let bytes = io::copy(&mut file, &mut hasher).map_err(at(path))?;
    Ok(Entry::File {
        bytes,
        blake3: hasher.finalize().to_hex().to_string(),
    })
}

/// Everything in `root` but the entries directly in it that `left_out` names.
fn read_tree(root: &Path, left_out: &[String]) -> Result<Tree, String> {
    let mut tree = Tree::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let real = root.join(&folder);
        for item in fs::read_dir(&real).map_err(at(&real))? {
            let item = item.map_err(at(&real))?;
            let relative = folder.join(item.file_name());
            if left_out.iter().any(|name| Path::new(name) == relative) {
                continue;
            }
            let path = item.path();
            let kind = item.file_type().map_err(at(&path))?;
            let entry = if kind.is_symlink() {
                Entry::Link(fs::read_link(&path).map_err(at(&path))?)
            } else if kind.is_dir() {
                folders.push(relative.clone());
                Entry::Folder
            } else if kind.is_file() {
                hash(&path)?
            } else {
                continue;
            };
            let name = relative
                .to_str()
                .ok_or_else(|| format!("{}: the name is not text", path.display()))?;
            tree.insert(name.to_string(), entry);
        }
    }
    Ok(tree)
}

/// How a copied file is flushed to disk: `File::sync_all`, except where a test makes it fail.
#[cfg(test)]
type Flush = fn(&fs::File) -> io::Result<()>;

#[cfg(test)]
fn copy(
    from: &Path,
    tree: &Tree,
    to: &Path,
    writable: &fs::Permissions,
    flush: Flush,
) -> Result<(), String> {
    fs::create_dir(to).map_err(at(to))?;
    let permissions = fs::metadata(from).map_err(at(from))?.permissions();
    fs::set_permissions(to, permissions).map_err(at(to))?;
    for name in tree.keys() {
        if Path::new(name).components().count() == 1 {
            copy_tree(
                &from.join(name),
                &to.join(name),
                CopyOptions::new(true, true),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    for (name, entry) in tree {
        if !matches!(entry, Entry::File { .. }) {
            continue;
        }
        let (source, copy) = (from.join(name), to.join(name));
        let modified = fs::metadata(&source).and_then(|m| m.modified());
        let modified = modified.map_err(at(&source))?;
        stamp(&copy, modified, writable, flush).map_err(at(&copy))?;
    }
    Ok(())
}

/// Sets the modified time of a copied file and flushes it. The copy already has the source's
/// permissions, so it can be read-only; Unix needs no write access for either step.
#[cfg(test)]
#[cfg(not(windows))]
fn stamp(
    copy: &Path,
    modified: SystemTime,
    _writable: &fs::Permissions,
    flush: Flush,
) -> io::Result<()> {
    let file = fs::File::open(copy)?;
    file.set_modified(modified)?;
    flush(&file)
}

/// Windows: the flush needs write access, which a file with the read-only attribute refuses. Such
/// a copy is made writable for the two steps and then gets its own attributes back, also when a
/// step fails. Changing attributes does not change the modified time. `copy` is never the
/// original.
#[cfg(test)]
#[cfg(windows)]
fn stamp(
    copy: &Path,
    modified: SystemTime,
    writable: &fs::Permissions,
    flush: Flush,
) -> io::Result<()> {
    let own = fs::metadata(copy)?.permissions();
    let read_only = own.readonly();
    if read_only {
        fs::set_permissions(copy, writable.clone())?;
    }
    let flushed = fs::OpenOptions::new()
        .write(true)
        .open(copy)
        .and_then(|file| {
            file.set_modified(modified)?;
            flush(&file)
        });
    let put_back = if read_only {
        fs::set_permissions(copy, own)
    } else {
        Ok(())
    };
    flushed.and(put_back)
}

fn differences(expected: &Tree, found: &Tree) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> = expected.keys().chain(found.keys()).collect();
    names
        .into_iter()
        .filter(|name| expected.get(*name) != found.get(*name))
        .cloned()
        .collect()
}

/// On Windows, exiting WebView2 (`msedgewebview2.exe`) child processes can hold directory handles
/// under `webview2/` briefly after the dev app's main process exits, returning `ERROR_ACCESS_DENIED`
/// (5) or `ERROR_SHARING_VIOLATION` (32) on rename.
fn is_transient_move_lock(error: &FsError) -> bool {
    match error {
        FsError::Io { source, .. } => {
            source.kind() == io::ErrorKind::PermissionDenied
                || matches!(source.raw_os_error(), Some(5 | 32))
        }
        _ => false,
    }
}

/// How long a folder that exiting processes still hold is waited for. Five seconds was too short on
/// a busy computer, and a restore that gives up leaves the test's data in place of the owner's.
const RELEASE_WAIT: Duration = Duration::from_secs(60);

/// Moves `from` to `to`, or, where the session made a folder of that name, everything in it that is
/// not there yet. What has the same name in both stays behind in `from`. It can be repeated.
fn bring_back(from: &Path, to: &Path) -> Result<(), String> {
    if !from.exists() {
        return Ok(());
    }
    if !to.exists() {
        return move_folder(from, to);
    }
    if !directory(from)? || !directory(to)? {
        return Ok(());
    }
    for item in fs::read_dir(from).map_err(at(from))? {
        let name = item.map_err(at(from))?.file_name();
        let (old, new) = (from.join(&name), to.join(&name));
        if fs::symlink_metadata(&new).is_err() {
            fs::rename(&old, &new).map_err(at(&old))?;
        }
    }
    Ok(())
}

fn move_folder(from: &Path, to: &Path) -> Result<(), String> {
    move_folder_within(from, to, RELEASE_WAIT)
}

fn move_folder_within(from: &Path, to: &Path, wait: Duration) -> Result<(), String> {
    const RETRY_WAIT: Duration = Duration::from_millis(100);
    let deadline = Instant::now() + wait;
    loop {
        match migrate_dir(from, to) {
            Ok(_) => return Ok(()),
            Err(e) if cfg!(windows) && is_transient_move_lock(&e) && Instant::now() < deadline => {
                std::thread::sleep(RETRY_WAIT);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn remove(folder: &Path) -> Result<(), String> {
    // Copied data keeps the Windows read-only attribute of its source.
    let inside = RemoveOptions::new()
        .contents_only(true)
        .remove_read_only(true);
    let report = remove_tree(folder, &inside).map_err(|e| e.to_string())?;
    if report.retained > 0 {
        return Err(format!("{} could not be emptied", folder.display()));
    }
    match fs::remove_dir(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(at(folder)(error)),
        _ => Ok(()),
    }
}

fn forget(file: &Path) -> Result<(), String> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(at(file)(error)),
        _ => Ok(()),
    }
}

impl Recovery {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            #[cfg(test)]
            flush: fs::File::sync_all,
            #[cfg(test)]
            left_out: &[],
        }
    }

    /// The session's copy lacks these folders of a data root. The originals stay in the held data.
    #[cfg(test)]
    pub fn leaving_out(mut self, folders: &'static [&'static str]) -> Self {
        self.left_out = folders;
        self
    }

    /// The permissions of a file made now in the private folder, so a writable one.
    #[cfg(test)]
    fn writable(&self) -> Result<fs::Permissions, String> {
        let path = self.folder.join("writable");
        write_private_file(&path, b"").map_err(|e| e.to_string())?;
        let permissions = fs::metadata(&path).map_err(at(&path))?.permissions();
        forget(&path)?;
        Ok(permissions)
    }

    pub fn pending(&self) -> bool {
        self.folder.join(MANIFEST).exists()
    }

    fn manifest(&self) -> Result<Manifest, String> {
        let path = self.folder.join(MANIFEST);
        let text = fs::read(&path).map_err(at(&path))?;
        serde_json::from_slice(&text).map_err(|e| e.to_string())
    }

    pub fn guard_lock(&self) -> Result<fs::File, String> {
        ensure_private_dir(&self.folder).map_err(|e| e.to_string())?;
        let path = self.folder.join("guard.lock");
        let file = fs::File::create(&path).map_err(at(&path))?;
        file.lock().map_err(at(&path))?;
        Ok(file)
    }

    /// Runs the guard's `work` under the guard lock and notes its failure before the lock is released, so whoever waits
    /// for the lock reads the reason. The result is the guard's exit code: 1 is a noted failure, 2 one that was not noted.
    pub fn guarded(&self, work: impl FnOnce() -> Result<(), String>) -> i32 {
        let lock = self.guard_lock();
        let done = lock.as_ref().map_err(String::clone).and_then(|_| work());
        match done {
            Ok(()) => 0,
            Err(problem) => match self.note(&problem) {
                Ok(()) => 1,
                Err(_) => 2,
            },
        }
    }

    pub fn note(&self, problem: &str) -> Result<(), String> {
        let path = self.folder.join(PROBLEM);
        fs::write(&path, problem).map_err(at(&path))
    }

    pub fn problem(&self) -> String {
        fs::read_to_string(self.folder.join(PROBLEM)).unwrap_or_default()
    }

    pub fn live_app_was_used(&self) -> bool {
        self.folder.join(LIVE_APP_USED).exists()
    }

    pub fn live_app_used(&self) -> Result<(), String> {
        let path = self.folder.join(LIVE_APP_USED);
        fs::write(&path, b"").map_err(at(&path))
    }

    /// The next app start belongs to this session, so the guard waits for it before it restores.
    pub fn ask_restart(&self) -> Result<(), String> {
        if !self.pending() {
            return Err("no session is open".to_string());
        }
        self.forget_restart()?;
        self.write(RESTART, &true)
    }

    pub fn restart_asked(&self) -> bool {
        self.folder.join(RESTART).exists()
    }

    pub fn forget_restart(&self) -> Result<(), String> {
        for name in [RESTART, NEXT_APP, GUARDED_APP] {
            forget(&self.folder.join(name))?;
        }
        Ok(())
    }

    fn read_pid(&self, name: &str) -> Option<u32> {
        serde_json::from_slice(&fs::read(self.folder.join(name)).ok()?).ok()
    }

    pub fn offered_app(&self) -> Option<u32> {
        self.read_pid(NEXT_APP)
    }

    pub fn accept_app(&self, pid: u32) -> Result<(), String> {
        self.forget_restart()?;
        self.write(GUARDED_APP, &pid)
    }

    /// Only the restore's tests make one: a session on the owner's data is refused, and what is left here puts back
    /// the data of a session that an earlier version opened.
    #[cfg(test)]
    pub fn snapshot(&self, live: &[PathBuf], key: String, newest: Newest) -> Result<(), String> {
        if self.pending() {
            return Err("an earlier session is not restored yet".to_string());
        }
        // Moving an ancestor would also move a child's working data and journal.
        for (i, path) in live.iter().enumerate() {
            if live[..i]
                .iter()
                .any(|other| path.starts_with(other) || other.starts_with(path))
            {
                return Err(format!("overlapping data roots at {}", path.display()));
            }
        }
        let writable = self.writable()?;
        let left_out: Vec<String> = self.left_out.iter().map(ToString::to_string).collect();
        let mut roots = Vec::new();
        let mut absent = Vec::new();
        for root in live {
            if !directory(root)? {
                absent.push(Absent::record(root, absent.len())?);
                continue;
            }
            let (held, working) = (held(root), working(root));
            if held.exists() {
                move_folder(&held, &replaced(root)?)?;
            }
            remove(&working)?;
            let tree = read_tree(root, &left_out)?;
            copy(root, &tree, &working, &writable, self.flush)?;
            let changed = differences(&tree, &read_tree(&working, &[])?);
            if !changed.is_empty() {
                return Err(format!("the copy differs from the data: {changed:?}"));
            }
            let moved = differences(&tree, &read_tree(root, &left_out)?);
            if !moved.is_empty() {
                return Err(format!("the data changed during the copy: {moved:?}"));
            }
            roots.push(Root {
                live: root.clone(),
                tree,
                left_out: left_out.clone(),
            });
        }
        forget(&self.folder.join(SESSION_DATA))?;
        let mut baselines = Vec::new();
        for root in &roots {
            baselines.push(Baseline {
                live: root.live.clone(),
                session: replaced(&root.live)?,
                newest: newest(&working(&root.live)),
            });
        }
        let manifest = Manifest {
            key,
            newest: baselines.iter().find_map(|b| b.newest),
            roots,
            absent,
            baselines: Some(baselines),
        };
        self.write(MANIFEST, &manifest)?;
        for root in &manifest.roots {
            move_folder(&root.live, &held(&root.live))?;
            move_folder(&working(&root.live), &root.live)?;
        }
        Ok(())
    }

    fn write(&self, name: &str, value: &impl Serialize) -> Result<(), String> {
        let text = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        write_private_file(&self.folder.join(name), &text).map_err(|e| e.to_string())
    }

    pub fn session_data(&self) -> Vec<PathBuf> {
        fs::read(self.folder.join(SESSION_DATA))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    fn clear(&self) -> Result<(), String> {
        self.forget_restart()?;
        forget(&self.folder.join(MANIFEST))?;
        forget(&self.folder.join(LIVE_APP_USED))?;
        forget(&self.folder.join(PROBLEM))
    }

    pub fn keep_present_data(&self) -> Result<(), String> {
        if !self.pending() {
            return Ok(());
        }
        let mut kept = self.session_data();
        for root in &self.manifest()?.roots {
            let original = held(&root.live);
            if !original.exists() {
                continue;
            }
            if !root.live.exists() {
                return Err(format!("{} is missing", root.live.display()));
            }
            // The session never had these folders, so the kept data would lose them.
            for name in &root.left_out {
                bring_back(&original.join(name), &root.live.join(name))?;
            }
            let aside = replaced(&root.live)?;
            kept.push(aside.clone());
            self.write(SESSION_DATA, &kept)?;
            move_folder(&original, &aside)?;
        }
        self.clear()
    }

    pub fn restore(&self, key: &str, asked: bool, newest: Newest) -> Result<(), String> {
        if !self.pending() {
            return Ok(());
        }
        let mut manifest = self.manifest()?;
        if self.live_app_was_used() && !asked {
            return Err("the app was used before the restore".to_string());
        }
        if manifest.key != key {
            return Err("the database key changed during the session".to_string());
        }
        let mut kept = self.session_data();
        for root in &manifest.absent {
            let live = root.exists()?;
            let saved = directory(&root.session)?;
            if saved && (live || !kept.contains(&root.session)) {
                return Err(format!("{} already exists", root.session.display()));
            }
            if !saved && !live && kept.contains(&root.session) {
                return Err(format!(
                    "the session copy of {} is gone",
                    root.live.display()
                ));
            }
        }
        for root in &manifest.roots {
            let copy = held(&root.live);
            if copy.exists() {
                let changed = differences(&root.tree, &read_tree(&copy, &root.left_out)?);
                if !changed.is_empty() {
                    return Err(format!("the snapshot is damaged: {changed:?}"));
                }
            } else if !differences(&root.tree, &read_tree(&root.live, &root.left_out)?).is_empty() {
                return Err(format!("the snapshot of {} is gone", root.live.display()));
            }
        }
        while let Some(root) = manifest.roots.last() {
            let copy = held(&root.live);
            if copy.exists() {
                if root.live.exists() {
                    let session = match &manifest.baselines {
                        None => replaced(&root.live)?,
                        Some(baselines) => baselines
                            .iter()
                            .find(|b| b.live == root.live)
                            .ok_or("missing data root baseline")?
                            .session
                            .clone(),
                    };
                    if directory(&session)? {
                        return Err(format!("{} already exists", session.display()));
                    }
                    if !kept.contains(&session) {
                        kept.push(session.clone());
                        self.write(SESSION_DATA, &kept)?;
                    }
                    move_folder(&root.live, &session)?;
                }
                move_folder(&copy, &root.live)?;
            }
            let changed = differences(&root.tree, &read_tree(&root.live, &root.left_out)?);
            if !changed.is_empty() {
                return Err(format!("the restored data differs: {changed:?}"));
            }
            remove(&working(&root.live))?;
            manifest.roots.pop();
            self.write(MANIFEST, &manifest)?;
        }
        for root in &manifest.absent {
            if root.exists()? {
                if !kept.contains(&root.session) {
                    kept.push(root.session.clone());
                    self.write(SESSION_DATA, &kept)?;
                }
                move_folder(&root.live, &root.session)?;
            }
            if root.exists()? {
                return Err(format!(
                    "{} was not restored to absent",
                    root.live.display()
                ));
            }
        }
        for root in &manifest.absent {
            root.remove_empty_parents()?;
        }
        if !asked {
            self.discard_unless_newer(&kept, &manifest, newest)?;
        }
        self.clear()
    }

    fn discard_unless_newer(
        &self,
        kept: &[PathBuf],
        manifest: &Manifest,
        newest: Newest,
    ) -> Result<(), String> {
        let Some(baselines) = &manifest.baselines else {
            // Pre-0.4.1 journals recorded just one date for the whole group.
            let after = kept.iter().find_map(|folder| newest(folder));
            if matches!((manifest.newest, after), (Some(b), Some(a)) if a <= b) {
                let left: Vec<_> = kept.iter().filter(|p| remove(p).is_err()).collect();
                self.write(SESSION_DATA, &left)?;
            }
            return Ok(());
        };
        // With no work clock anywhere the app cannot distinguish undated user work.
        let dated = baselines.iter().any(|b| b.newest.is_some());
        let mut left = Vec::new();
        for folder in kept {
            let Some(b) = baselines.iter().find(|b| b.session == *folder) else {
                // An initially absent root is saved independently of any dated root.
                left.push(folder);
                continue;
            };
            if !directory(folder)? {
                continue;
            }
            let discard = match (b.newest, newest(folder)) {
                (Some(before), Some(after)) => after <= before,
                (None, None) => dated,
                _ => false,
            };
            if !discard || remove(folder).is_err() {
                left.push(folder);
            }
        }
        self.write(SESSION_DATA, &left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recovery(root: &Path) -> Recovery {
        let recovery = Recovery::new(root.join("recovery"));
        drop(recovery.guard_lock().unwrap());
        recovery
    }

    fn data(root: &Path) -> PathBuf {
        let live = root.join("App");
        fs::create_dir_all(live.join("models/empty")).unwrap();
        fs::write(live.join("history.sqlite"), b"history").unwrap();
        fs::write(live.join("models/list.json"), b"[]").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/nowhere/shared", live.join("models/shared")).unwrap();
        live
    }

    fn no_history(_: &Path) -> Option<i64> {
        None
    }

    fn newest_in_file(folder: &Path) -> Option<i64> {
        fs::read_to_string(folder.join("newest")).ok()?.parse().ok()
    }

    #[test]
    fn a_folder_that_is_left_out_is_not_copied_and_comes_back_whole() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        fs::create_dir_all(live.join("recordings/old")).unwrap();
        fs::write(live.join("recordings/old/one.wav"), b"mine").unwrap();
        fs::create_dir_all(live.join("models/recordings")).unwrap();
        let recovery = recovery(root.path()).leaving_out(&["recordings", "not there"]);
        let before = read_tree(&live, &[]).unwrap();

        recovery
            .snapshot(std::slice::from_ref(&live), "key".into(), &no_history)
            .unwrap();
        assert!(!live.join("recordings").exists());
        assert!(live.join("models/recordings").exists());
        assert_eq!(
            read_tree(&live, &[]).unwrap(),
            read_tree(&held(&live), &["recordings".to_string()]).unwrap()
        );

        fs::create_dir(live.join("recordings")).unwrap();
        fs::write(live.join("recordings/test.wav"), b"test").unwrap();
        fs::write(live.join("history.sqlite"), b"changed").unwrap();
        // Without the names, as after a crash that a later version recovers from.
        Recovery::new(root.path().join("recovery"))
            .restore("key", false, &no_history)
            .unwrap();
        assert!(differences(&before, &read_tree(&live, &[]).unwrap()).is_empty());
    }

    #[test]
    fn transient_move_lock_classifies_access_denied_and_sharing_violation() {
        let denied = FsError::Io {
            path: PathBuf::from("live"),
            source: io::Error::new(io::ErrorKind::PermissionDenied, "access denied"),
        };
        assert!(is_transient_move_lock(&denied));
        let sharing = FsError::Io {
            path: PathBuf::from("live"),
            source: io::Error::from_raw_os_error(32),
        };
        assert!(is_transient_move_lock(&sharing));
        let missing = FsError::Io {
            path: PathBuf::from("live"),
            source: io::Error::new(io::ErrorKind::NotFound, "missing"),
        };
        assert!(!is_transient_move_lock(&missing));
        assert!(!is_transient_move_lock(&FsError::NotADirectory(
            PathBuf::from("live")
        )));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_moves_once_the_file_is_released() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let (live, aside) = (root.path().join("live"), root.path().join("aside"));
        fs::create_dir_all(live.join("webview2")).unwrap();
        let file = live.join("webview2").join("lock");
        fs::write(&file, b"held").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        assert!(move_folder_within(&live, &aside, Duration::ZERO).is_err());
        assert!(live.exists() && !aside.exists());
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            drop(held);
        });
        move_folder(&live, &aside).unwrap();
        release.join().unwrap();
        assert!(!live.exists());
        assert_eq!(
            fs::read(aside.join("webview2").join("lock")).unwrap(),
            b"held"
        );
    }

    #[test]
    fn whoever_waits_for_the_guard_reads_why_it_failed() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let (held, is_held) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let guard = scope.spawn(|| {
                recovery.guarded(|| {
                    held.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    Err("the folder is held".to_string())
                })
            });
            is_held.recv().unwrap();
            let _lock = recovery.guard_lock().unwrap();
            assert_eq!(recovery.problem(), "the folder is held");
            assert_eq!(guard.join().unwrap(), 1);
        });
    }

    #[test]
    fn a_session_copy_stays_only_when_it_holds_a_newer_dictation() {
        for (after, asked, copies) in [
            ("5", false, 0),
            ("4", false, 0),
            ("6", false, 1),
            ("unreadable", false, 1),
            ("5", true, 1),
        ] {
            let root = tempfile::tempdir().unwrap();
            let live = data(root.path());
            fs::write(live.join("newest"), "5").unwrap();
            let before = read_tree(&live, &[]).unwrap();
            let recovery = recovery(root.path());
            recovery
                .snapshot(std::slice::from_ref(&live), "k".into(), &newest_in_file)
                .unwrap();
            fs::write(live.join("newest"), after).unwrap();
            recovery.restore("k", asked, &newest_in_file).unwrap();
            assert_eq!(read_tree(&live, &[]).unwrap(), before);
            assert_eq!(recovery.session_data().len(), copies);
            let folders = fs::read_dir(root.path()).unwrap().count();
            assert_eq!(folders, 2 + copies);
        }
    }

    fn dirty(live: &Path) {
        fs::write(live.join("history.sqlite"), b"changed").unwrap();
        fs::write(live.join("new.txt"), b"new").unwrap();
        remove(&live.join("models")).unwrap();
    }

    #[test]
    fn a_session_leaves_the_data_exactly_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let before = read_tree(&live, &[]).unwrap();
        let recovery = recovery(root.path());
        let roots = [live.clone(), root.path().join("absent")];
        recovery.snapshot(&roots, "k".into(), &no_history).unwrap();
        assert!(recovery.snapshot(&roots, "k".into(), &no_history).is_err());
        dirty(&live);
        fs::create_dir(&roots[1]).unwrap();
        fs::write(roots[1].join("webview"), b"session").unwrap();
        recovery.restore("k", false, &no_history).unwrap();
        assert_eq!(read_tree(&live, &[]).unwrap(), before);
        assert!(!roots[1].exists());
        assert_eq!(
            fs::read(recovery.session_data()[1].join("webview")).unwrap(),
            b"session"
        );
        assert!(!recovery.pending());
        assert_eq!(
            fs::read(recovery.session_data()[0].join("new.txt")).unwrap(),
            b"new"
        );
        recovery.restore("k", false, &no_history).unwrap();
    }

    #[test]
    fn absent_siblings_restore_even_if_cut_off_before_or_after_the_move() {
        for moved in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let recovery = recovery(root.path());
            let parent = root.path().join("new");
            let roots = [parent.join("a"), parent.join("web/b")];
            recovery.snapshot(&roots, "k".into(), &no_history).unwrap();
            for (i, live) in roots.iter().enumerate() {
                fs::create_dir_all(live).unwrap();
                fs::write(live.join("data"), [i as u8]).unwrap();
            }
            let saved = recovery.manifest().unwrap().absent[0].session.clone();
            recovery.write(SESSION_DATA, &[&saved]).unwrap();
            if moved {
                move_folder(&roots[0], &saved).unwrap();
            }
            recovery.restore("k", false, &no_history).unwrap();
            assert!(!parent.exists());
            assert!(!recovery.pending());
            assert_eq!(recovery.session_data().len(), 2);
            for (i, saved) in recovery.session_data().iter().enumerate() {
                assert_eq!(fs::read(saved.join("data")).unwrap(), [i as u8]);
            }
        }
    }

    #[test]
    fn normal_use_of_a_new_root_blocks_automatic_restore_and_can_be_kept_or_saved() {
        for keep in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let recovery = recovery(root.path());
            let live = root.path().join("new/app");
            recovery
                .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
                .unwrap();
            fs::create_dir_all(&live).unwrap();
            fs::write(live.join("work"), b"owner").unwrap();
            let sibling = root.path().join("new/other");
            fs::write(&sibling, b"unrelated").unwrap();
            recovery.live_app_used().unwrap();
            assert!(recovery.restore("k", false, &no_history).is_err());
            assert!(recovery.restore("wrong", true, &no_history).is_err());
            assert_eq!(fs::read(live.join("work")).unwrap(), b"owner");
            if keep {
                recovery.keep_present_data().unwrap();
                assert_eq!(fs::read(live.join("work")).unwrap(), b"owner");
            } else {
                recovery.restore("k", true, &no_history).unwrap();
                assert!(!live.exists());
                assert_eq!(
                    fs::read(recovery.session_data()[0].join("work")).unwrap(),
                    b"owner"
                );
            }
            assert_eq!(fs::read(sibling).unwrap(), b"unrelated");
            assert!(!recovery.pending());
        }
    }

    #[test]
    fn an_unchanged_root_cannot_discard_new_or_unreadable_work_in_another() {
        for timestamp in ["11", "unreadable"] {
            let root = tempfile::tempdir().unwrap();
            let recovery = recovery(root.path());
            let live = data(root.path());
            fs::write(live.join("newest"), "10").unwrap();
            let absent = root.path().join("new");
            recovery
                .snapshot(&[absent.clone(), live], "k".into(), &newest_in_file)
                .unwrap();
            fs::create_dir(&absent).unwrap();
            fs::write(absent.join("newest"), timestamp).unwrap();
            recovery.restore("k", false, &newest_in_file).unwrap();
            assert!(!absent.exists());
            assert_eq!(recovery.session_data().len(), 1);
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
            assert!(recovery
                .session_data()
                .iter()
                .any(|folder| fs::read_to_string(folder.join("newest"))
                    .is_ok_and(|s| s == timestamp)));
        }
    }

    #[test]
    fn nested_roots_are_refused_before_moving_the_original() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let live = data(root.path());
        let before = read_tree(&live, &[]).unwrap();
        let mut roots = [live.clone(), live.join("new")];
        for _ in 0..2 {
            assert!(recovery.snapshot(&roots, "k".into(), &no_history).is_err());
            assert_eq!(read_tree(&live, &[]).unwrap(), before);
            assert!(!held(&live).exists());
            assert!(!recovery.pending());
            roots.reverse();
        }
    }

    #[test]
    fn another_roots_later_timestamp_cannot_hide_new_work() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("newest"), "20").unwrap();
        fs::write(b.join("newest"), "10").unwrap();
        recovery
            .snapshot(&[a, b.clone()], "k".into(), &newest_in_file)
            .unwrap();
        fs::write(b.join("newest"), "15").unwrap();
        recovery.restore("k", false, &newest_in_file).unwrap();
        assert_eq!(newest_in_file(&b), Some(10));
        assert!(recovery
            .session_data()
            .iter()
            .any(|p| newest_in_file(p) == Some(15)));
    }

    #[test]
    fn an_undated_webview_does_not_accumulate_unchanged_app_copies() {
        for reverse in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let recovery = recovery(root.path());
            let app = data(root.path());
            fs::write(app.join("newest"), "10").unwrap();
            let web = root.path().join("web");
            fs::create_dir(&web).unwrap();
            let mut roots = [app.clone(), web.clone()];
            if reverse {
                roots.reverse();
            }
            recovery
                .snapshot(&roots, "k".into(), &newest_in_file)
                .unwrap();
            fs::write(web.join("cache"), b"cache").unwrap();
            recovery.restore("k", false, &newest_in_file).unwrap();
            assert_eq!(newest_in_file(&app), Some(10));
            assert!(!web.join("cache").exists());
            assert!(recovery.session_data().is_empty());
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
        }
    }

    #[test]
    fn a_new_clock_in_a_previously_undated_root_preserves_just_that_copy() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let app = data(root.path());
        fs::write(app.join("newest"), "10").unwrap();
        let web = root.path().join("web");
        fs::create_dir(&web).unwrap();
        recovery
            .snapshot(&[app, web.clone()], "k".into(), &newest_in_file)
            .unwrap();
        fs::write(web.join("newest"), "5").unwrap();
        recovery.restore("k", false, &newest_in_file).unwrap();
        assert_eq!(recovery.session_data().len(), 1);
        assert_eq!(newest_in_file(&recovery.session_data()[0]), Some(5));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 4);
    }

    #[test]
    fn an_old_group_baseline_still_discards_unchanged_copies_after_a_cutoff() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let live = data(root.path());
        fs::write(live.join("newest"), "5").unwrap();
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &newest_in_file)
            .unwrap();
        let mut journal = recovery.manifest().unwrap();
        journal.baselines = None;
        recovery.write(MANIFEST, &journal).unwrap();
        let saved = replaced(&live).unwrap();
        recovery.write(SESSION_DATA, &[&saved]).unwrap();
        move_folder(&live, &saved).unwrap();
        recovery.restore("k", false, &newest_in_file).unwrap();
        assert!(!saved.exists());
        assert!(recovery.session_data().is_empty());
        assert_eq!(newest_in_file(&live), Some(5));
    }

    #[test]
    fn the_previous_manifest_without_absent_roots_still_restores() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let live = data(root.path());
        let before = read_tree(&live, &[]).unwrap();
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        let mut journal: serde_json::Value =
            serde_json::from_slice(&fs::read(recovery.folder.join(MANIFEST)).unwrap()).unwrap();
        assert!(journal.get("absent").is_none());
        assert!(journal
            .as_object_mut()
            .unwrap()
            .remove("baselines")
            .is_some());
        recovery.write(MANIFEST, &journal).unwrap();
        dirty(&live);
        recovery.restore("k", false, &no_history).unwrap();
        assert_eq!(read_tree(&live, &[]).unwrap(), before);
        assert_eq!(
            fs::read(recovery.session_data()[0].join("new.txt")).unwrap(),
            b"new"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_link_in_a_new_parent_cannot_move_another_folders_data() {
        let root = tempfile::tempdir().unwrap();
        let recovery = recovery(root.path());
        let live = root.path().join("new/App");
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        let other = data(root.path());
        let before = read_tree(&other, &[]).unwrap();
        std::os::unix::fs::symlink(root.path(), root.path().join("new")).unwrap();
        assert!(recovery.restore("k", false, &no_history).is_err());
        assert!(recovery.pending());
        assert_eq!(read_tree(&other, &[]).unwrap(), before);
    }

    #[test]
    fn work_done_in_the_normal_app_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let recovery = recovery(root.path());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        dirty(&live);
        let used = read_tree(&live, &[]).unwrap();
        recovery.live_app_used().unwrap();
        assert!(recovery.restore("k", false, &no_history).is_err());
        assert_eq!(read_tree(&live, &[]).unwrap(), used);
        assert!(held(&live).exists());
        recovery.restore("k", true, &no_history).unwrap();
        assert_eq!(read_tree(&recovery.session_data()[0], &[]).unwrap(), used);
        assert!(!recovery.live_app_was_used());
    }

    #[test]
    #[cfg(unix)]
    fn the_original_files_come_back_and_not_a_copy() {
        use std::os::unix::fs::MetadataExt;
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let recovery = recovery(root.path());
        let file = live.join("history.sqlite");
        let original = fs::metadata(&file).unwrap().ino();
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        assert_ne!(fs::metadata(&file).unwrap().ino(), original);
        recovery.restore("k", false, &no_history).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().ino(), original);
    }

    #[test]
    fn a_snapshot_cut_off_at_either_move_is_undone() {
        for moves_done in [0, 1] {
            let root = tempfile::tempdir().unwrap();
            let live = data(root.path());
            let before = read_tree(&live, &[]).unwrap();
            let recovery = recovery(root.path());
            recovery
                .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
                .unwrap();
            move_folder(&live, &working(&live)).unwrap();
            if moves_done == 0 {
                move_folder(&held(&live), &live).unwrap();
            }
            recovery.restore("k", false, &no_history).unwrap();
            assert_eq!(read_tree(&live, &[]).unwrap(), before);
            assert!(!recovery.pending() && !working(&live).exists() && !held(&live).exists());
        }
    }

    #[test]
    fn every_session_keeps_its_own_data() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let recovery = recovery(root.path());
        let mut kept = Vec::new();
        for text in ["first", "second"] {
            recovery
                .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
                .unwrap();
            fs::write(live.join("dictated.txt"), text).unwrap();
            recovery.restore("k", false, &no_history).unwrap();
            assert!(!live.join("dictated.txt").exists());
            kept.push((recovery.session_data()[0].join("dictated.txt"), text));
        }
        for (file, text) in kept {
            assert_eq!(fs::read_to_string(file).unwrap(), text);
        }
    }

    #[test]
    fn a_read_only_file_is_snapshotted_and_restored_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        fs::write(live.join("newest"), "5").unwrap();
        let file = live.join("models/pack.idx");
        fs::write(&file, b"packed").unwrap();
        let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let writer = fs::OpenOptions::new().write(true).open(&file).unwrap();
        writer.set_modified(modified).unwrap();
        drop(writer);
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions.clone()).unwrap();
        let unchanged = |file: &Path| {
            let found = fs::metadata(file).unwrap();
            assert_eq!(fs::read(file).unwrap(), b"packed");
            assert_eq!(found.permissions(), permissions);
            assert_eq!(found.modified().unwrap(), modified);
        };
        let recovery = recovery(root.path());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &newest_in_file)
            .unwrap();
        // The session's copy, then the original set aside.
        unchanged(&file);
        unchanged(&held(&live).join("models/pack.idx"));
        recovery.restore("k", false, &newest_in_file).unwrap();
        unchanged(&file);
        // The session's copy held nothing newer, so it is deleted, read-only file and all.
        assert!(recovery.session_data().is_empty());
    }

    #[test]
    fn a_read_only_copy_that_cannot_be_flushed_fails_the_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let live = root.path().join("App");
        fs::create_dir(&live).unwrap();
        let file = live.join("pack.idx");
        fs::write(&file, b"packed").unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions.clone()).unwrap();
        let mut recovery = recovery(root.path());
        // Stands in for a disk that refuses the flush.
        recovery.flush = |_| Err(io::Error::other("flush refused"));
        let failed = recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap_err();
        assert!(failed.contains("flush refused"), "{failed}");
        assert!(!recovery.pending() && !held(&live).exists());
        for found in [file, working(&live).join("pack.idx")] {
            assert_eq!(fs::metadata(found).unwrap().permissions(), permissions);
        }
    }

    #[test]
    fn data_that_is_kept_gets_the_left_out_folders_back() {
        for session_made_one in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let live = data(root.path());
            fs::create_dir_all(live.join("recordings/old")).unwrap();
            fs::write(live.join("recordings/old/one.wav"), b"mine").unwrap();
            fs::write(live.join("recordings/two.wav"), b"mine").unwrap();
            let recovery = recovery(root.path()).leaving_out(&["recordings"]);
            recovery
                .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
                .unwrap();
            if session_made_one {
                fs::create_dir(live.join("recordings")).unwrap();
                fs::write(live.join("recordings/new.wav"), b"new").unwrap();
                fs::write(live.join("recordings/two.wav"), b"new").unwrap();
            }
            recovery.keep_present_data().unwrap();
            let read = |name: &str| fs::read(live.join("recordings").join(name)).ok();
            assert_eq!(read("old/one.wav").unwrap(), b"mine");
            if session_made_one {
                assert_eq!(read("new.wav").unwrap(), b"new");
                assert_eq!(read("two.wav").unwrap(), b"new");
                let aside = recovery.session_data()[0].join("recordings/two.wav");
                assert_eq!(fs::read(aside).unwrap(), b"mine", "nothing is lost");
            } else {
                assert_eq!(read("two.wav").unwrap(), b"mine");
            }
        }
    }

    #[test]
    fn the_present_data_can_be_kept_instead() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let recovery = recovery(root.path());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        dirty(&live);
        let used = read_tree(&live, &[]).unwrap();
        recovery.live_app_used().unwrap();
        recovery.keep_present_data().unwrap();
        assert!(!recovery.pending() && !recovery.live_app_was_used());
        assert_eq!(read_tree(&live, &[]).unwrap(), used);
    }

    #[test]
    fn a_changed_key_or_a_damaged_snapshot_restores_nothing() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let recovery = recovery(root.path());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        dirty(&live);
        let session = read_tree(&live, &[]).unwrap();
        assert!(recovery.restore("other", false, &no_history).is_err());
        fs::write(held(&live).join("history.sqlite"), b"damaged").unwrap();
        assert!(recovery.restore("k", false, &no_history).is_err());
        assert_eq!(read_tree(&live, &[]).unwrap(), session);
        assert!(recovery.pending());
    }

    #[test]
    fn a_restore_cut_off_between_its_two_moves_finishes_on_the_next_run() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let before = read_tree(&live, &[]).unwrap();
        let recovery = recovery(root.path());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        dirty(&live);
        move_folder(&live, &replaced(&live).unwrap()).unwrap();
        recovery.restore("k", false, &no_history).unwrap();
        assert_eq!(read_tree(&live, &[]).unwrap(), before);
    }

    #[test]
    fn a_restore_cut_off_before_its_record_is_cleared_finishes_on_the_next_run() {
        let root = tempfile::tempdir().unwrap();
        let live = data(root.path());
        let before = read_tree(&live, &[]).unwrap();
        let recovery = recovery(root.path());
        recovery
            .snapshot(std::slice::from_ref(&live), "k".into(), &no_history)
            .unwrap();
        dirty(&live);
        move_folder(&live, &replaced(&live).unwrap()).unwrap();
        move_folder(&held(&live), &live).unwrap();
        recovery.restore("k", false, &no_history).unwrap();
        assert_eq!(read_tree(&live, &[]).unwrap(), before);
        assert!(!recovery.pending());
    }
}
