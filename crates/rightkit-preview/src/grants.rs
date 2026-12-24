//! Which files the page may be given for preview and reveal. The page only asks: a path is
//! admitted when the person already gave it, or when it lies in a project folder that was
//! either given before or made where nothing else was.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use rightkit_video_project::{Access, Project};

/// Room between a project's recorded creation time and the files made with it: the record is
/// whole seconds, and a project on a network drive is stamped by another clock.
const CREATION_SLACK: Duration = Duration::from_secs(60);

pub struct MediaGrants {
    /// Where the project folders the person gave are remembered. Only the host writes it.
    record: PathBuf,
    remembered: Mutex<BTreeSet<PathBuf>>,
    roots: Mutex<Vec<PathBuf>>,
}

impl MediaGrants {
    /// `record` is a file in an existing folder of the app's own data. `app_roots` are the
    /// folders every run may reveal and play.
    pub fn new(record: PathBuf, app_roots: &[PathBuf]) -> io::Result<Self> {
        let remembered = match std::fs::read(&record) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                eprintln!("media access record {} unreadable: {e}", record.display());
                BTreeSet::new()
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(e) => return Err(e),
        };
        let roots = app_roots
            .iter()
            .map(|root| root.canonicalize())
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            record,
            remembered: Mutex::new(remembered),
            roots: Mutex::new(roots),
        })
    }

    /// Whether `path` may be granted. `given` says the person already gave it to this run: the
    /// asset scope holds what they picked or dropped, and the app's own static folders.
    pub fn admits(&self, path: &Path, given: bool) -> bool {
        let Some(real) = resolve(path) else {
            return false;
        };
        if given {
            if Project::open(&real, Access::Read).is_ok() {
                self.remember(&real);
            }
            return true;
        }
        real.ancestors().any(|folder| {
            let Ok(project) = Project::open(folder, Access::Read) else {
                return false;
            };
            let admitted = lock(&self.remembered).contains(folder)
                || made_in_place(folder, &project.meta.created);
            if admitted && folder == real {
                self.remember(folder);
            }
            admitted
        })
    }

    /// Adds an admitted path to the roots. Returns the new list when the path exists.
    pub fn add_root(&self, path: &Path) -> Option<Vec<PathBuf>> {
        let root = path.canonicalize().ok()?;
        let mut roots = lock(&self.roots);
        if !roots.contains(&root) {
            roots.push(root);
        }
        Some(roots.clone())
    }

    /// Canonical folder grants and exact-file grants, the app's own folders included.
    pub fn roots(&self) -> Vec<PathBuf> {
        lock(&self.roots).clone()
    }

    fn remember(&self, folder: &Path) {
        let mut remembered = lock(&self.remembered);
        if !remembered.insert(folder.to_path_buf()) {
            return;
        }
        let written = serde_json::to_vec(&*remembered)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                rightkit_fs::atomic_write(&self.record, &bytes).map_err(|e| e.to_string())
            });
        if let Err(e) = written {
            eprintln!("media access record not written: {e}");
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// `path` with links resolved for the part that exists. `None` for a relative path or one
/// that climbs with `..`.
fn resolve(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let mut missing = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(mut real) = existing.canonicalize() {
            real.extend(missing.iter().rev());
            return Some(real);
        }
        missing.push(existing.file_name()?);
        existing = existing.parent()?;
    }
}

/// Whether nothing at the top of `folder` is older than the project recorded in it, so making
/// a project over somebody's existing files does not open them.
fn made_in_place(folder: &Path, created: &str) -> bool {
    let Ok(created) = chrono::DateTime::parse_from_rfc3339(created) else {
        return false;
    };
    let earliest = SystemTime::from(created) - CREATION_SLACK;
    let Ok(mut entries) = std::fs::read_dir(folder) else {
        return false;
    };
    entries.all(|entry| {
        entry
            .and_then(|entry| entry.metadata())
            .and_then(|meta| meta.created().or_else(|_| meta.modified()))
            .is_ok_and(|made| made >= earliest)
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rightkit_timeline::Fps;
    use rightkit_video_project::Project;

    use super::MediaGrants;

    fn init(dir: &Path) {
        Project::init(dir, Some("grants"), Fps::new(30, 1).unwrap()).unwrap();
    }

    /// Moves the project's creation time ahead, so everything already in it counts as older.
    fn make_files_predate_project(dir: &Path) {
        let file = dir.join("project.json");
        let mut meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        meta["created"] = "2100-01-01T00:00:00Z".into();
        std::fs::write(&file, serde_json::to_vec(&meta).unwrap()).unwrap();
    }

    #[test]
    fn the_page_cannot_grant_itself_a_path() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("private");
        std::fs::create_dir(&private).unwrap();
        std::fs::write(private.join("key"), "secret").unwrap();
        let grants = MediaGrants::new(tmp.path().join("record.json"), &[]).unwrap();
        assert!(!grants.admits(&private, false));
        assert!(!grants.admits(&private.join("key"), false));
        assert!(!grants.admits(Path::new("private/key"), true));

        // Turning the folder into a project over the existing files does not open them.
        init(&private);
        make_files_predate_project(&private);
        assert!(!grants.admits(&private, false));
        assert!(!grants.admits(&private.join("key"), false));
    }

    #[test]
    fn projects_the_app_made_or_the_person_gave_open_again() {
        let tmp = tempfile::tempdir().unwrap();
        let record = tmp.path().join("record.json");
        let grants = MediaGrants::new(record.clone(), &[]).unwrap();

        let made = tmp.path().join("made");
        init(&made);
        assert!(grants.admits(&made, false));
        assert!(grants.admits(&made.join("variants"), false));
        assert!(!grants.admits(&made.join("../made"), false));

        let footage = tmp.path().join("footage");
        std::fs::create_dir(&footage).unwrap();
        std::fs::write(footage.join("take.mp4"), "video").unwrap();
        init(&footage);
        make_files_predate_project(&footage);
        assert!(!grants.admits(&footage, false));
        assert!(grants.admits(&footage, true));

        let next_run = MediaGrants::new(record, &[]).unwrap();
        assert!(next_run.admits(&footage, false));
        assert!(next_run.admits(&footage.join("take.mp4"), false));
    }
}
