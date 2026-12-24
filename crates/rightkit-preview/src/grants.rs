//! Which files the page may be given for preview and reveal. The page only asks. A path is
//! admitted when the person already gave it, or when it lies in a project folder that the
//! person said yes to (now or before) or that is under the app's own projects folder. Nothing
//! a project file says admits anything.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rightkit_video_project::{Access, Project};

/// Asks the person, in a dialog the page cannot answer, whether these project folders may be
/// read.
pub type Ask = Box<dyn Fn(&[PathBuf]) -> bool + Send + Sync>;

pub struct MediaGrants {
    /// Where the folders the person said yes to are remembered. Only the host writes it.
    record: PathBuf,
    /// The folder the app makes its projects in.
    project_home: PathBuf,
    ask: Ask,
    remembered: Mutex<BTreeSet<PathBuf>>,
    /// Folders refused in this run. Held while asking, so there is one question at a time.
    declined: Mutex<BTreeSet<PathBuf>>,
    roots: Mutex<Vec<PathBuf>>,
}

enum Verdict {
    Yes,
    No,
    /// Depends on the person's answer for this project folder.
    Ask(PathBuf),
}

impl MediaGrants {
    /// `record` is a file in an existing folder of the app's own data. `app_roots` are the
    /// folders every run may reveal and play.
    pub fn new(
        record: PathBuf,
        app_roots: &[PathBuf],
        project_home: PathBuf,
        ask: Ask,
    ) -> io::Result<Self> {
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
            project_home,
            ask,
            remembered: Mutex::new(remembered),
            declined: Mutex::default(),
            roots: Mutex::new(roots),
        })
    }

    /// Whether `path` may be granted. `given` says the person already gave it to this run: the
    /// asset scope holds what they picked or dropped, and the app's own static folders.
    pub fn admits(&self, path: &Path, given: bool) -> bool {
        self.admit(&[(path, given)]) == [true]
    }

    /// [`admits`](Self::admits) for several paths, with one question for all the project
    /// folders that need one. It blocks while the person answers.
    pub fn admit(&self, requests: &[(&Path, bool)]) -> Vec<bool> {
        let mut declined = lock(&self.declined);
        let verdicts: Vec<Verdict> = requests
            .iter()
            .map(|(path, given)| self.judge(path, *given))
            .collect();
        let unknown: BTreeSet<&PathBuf> = verdicts
            .iter()
            .filter_map(|verdict| match verdict {
                Verdict::Ask(folder) if !declined.contains(folder) => Some(folder),
                _ => None,
            })
            .collect();
        if !unknown.is_empty() {
            let unknown: Vec<PathBuf> = unknown.into_iter().cloned().collect();
            if (self.ask)(&unknown) {
                unknown.iter().for_each(|folder| self.remember(folder));
            } else {
                declined.extend(unknown);
            }
        }
        let remembered = lock(&self.remembered);
        verdicts
            .iter()
            .map(|verdict| match verdict {
                Verdict::Yes => true,
                Verdict::No => false,
                Verdict::Ask(folder) => remembered.contains(folder),
            })
            .collect()
    }

    fn judge(&self, path: &Path, given: bool) -> Verdict {
        let Some(real) = resolve(path) else {
            return Verdict::No;
        };
        if given {
            if is_project(&real) {
                self.remember(&real);
            }
            return Verdict::Yes;
        }
        let home = self.project_home.canonicalize().ok();
        let mut nearest = None;
        for folder in real.ancestors().filter(|folder| is_project(folder)) {
            if lock(&self.remembered).contains(folder)
                || home.as_ref().is_some_and(|home| folder.starts_with(home))
            {
                return Verdict::Yes;
            }
            nearest.get_or_insert(folder);
        }
        nearest.map_or(Verdict::No, |folder| Verdict::Ask(folder.to_path_buf()))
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

fn is_project(folder: &Path) -> bool {
    Project::open(folder, Access::Read).is_ok()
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

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use rightkit_timeline::Fps;
    use rightkit_video_project::Project;

    use super::MediaGrants;

    /// A project made in a folder that already holds a file, as "open folder" allows.
    pub(crate) fn project_over_media(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("take.mp4"), "video").unwrap();
        Project::init(dir, Some("grants"), Fps::new(30, 1).unwrap()).unwrap();
    }

    type Questions = Arc<Mutex<Vec<Vec<PathBuf>>>>;

    /// Grants whose person answers every question with `answer`, and the questions asked.
    fn grants(tmp: &Path, answer: bool) -> (MediaGrants, Questions) {
        let questions = Questions::default();
        let asked = Arc::clone(&questions);
        let ask = Box::new(move |folders: &[PathBuf]| {
            asked.lock().unwrap().push(folders.to_vec());
            answer
        });
        let record = tmp.join("record.json");
        let grants = MediaGrants::new(record, &[], tmp.join("home"), ask).unwrap();
        (grants, questions)
    }

    #[test]
    fn an_existing_project_is_asked_about_once_and_opens_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        project_over_media(&a);
        project_over_media(&b);
        let (first, questions) = grants(tmp.path(), true);
        let variants = a.join("variants");
        let requests = [
            (a.as_path(), false),
            (variants.as_path(), false),
            (b.as_path(), false),
        ];
        assert_eq!(first.admit(&requests), [true, true, true]);
        assert!(first.admits(&a.join("take.mp4"), false));
        assert_eq!(questions.lock().unwrap().len(), 1);
        assert_eq!(questions.lock().unwrap()[0].len(), 2);

        let (next_run, questions) = grants(tmp.path(), false);
        assert!(next_run.admits(&a, false));
        assert!(next_run.admits(&b.join("take.mp4"), false));
        assert!(questions.lock().unwrap().is_empty());
    }

    #[test]
    fn a_refused_folder_is_not_asked_about_again_in_the_run() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("a");
        project_over_media(&folder);
        let (grants, questions) = grants(tmp.path(), false);
        assert!(!grants.admits(&folder, false));
        assert!(!grants.admits(&folder.join("take.mp4"), false));
        assert_eq!(questions.lock().unwrap().len(), 1);
    }

    #[test]
    fn nothing_in_a_project_file_admits_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("documents");
        project_over_media(&folder);
        let file = folder.join("project.json");
        let mut meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        meta["created"] = "1970-01-01T00:00:00Z".into();
        std::fs::write(&file, serde_json::to_vec(&meta).unwrap()).unwrap();
        let (grants, _) = grants(tmp.path(), false);
        assert!(!grants.admits(&folder, false));
        assert!(!grants.admits(&folder.join("take.mp4"), false));
    }

    #[test]
    fn only_projects_and_given_paths_are_admitted() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("private");
        std::fs::create_dir(&private).unwrap();
        std::fs::write(private.join("key"), "secret").unwrap();
        let made = tmp.path().join("home").join("made");
        project_over_media(&made);
        let (grants, questions) = grants(tmp.path(), true);
        assert!(!grants.admits(&private.join("key"), false));
        assert!(!grants.admits(Path::new("private/key"), true));
        assert!(!grants.admits(&made.join("../made"), false));
        assert!(grants.admits(&private.join("key"), true));
        assert!(grants.admits(&made.join("renders"), false));
        assert!(questions.lock().unwrap().is_empty());
    }
}
