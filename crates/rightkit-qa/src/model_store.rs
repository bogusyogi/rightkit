//! A test run's use of the owner's real model store: name it (never by default), read it and prove
//! it did not change, and give the app under test a private copy linked into an isolated suite.
//!
//! The real store is only ever the source of a read or a copy.

use crate::storage;
use crate::util::{err, Error, Result};
use crate::workspace::{self, QaWorkspace};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Entries of the store that may legitimately change while a test runs because they belong to
/// another live process, so the before/after check ignores them. Nothing else is ignored: lock
/// files and bookkeeping that a copy skips are still covered by the check.
///  - any name ending `.lock` (also `*.operation.lock`): held by a service or an installer while it
///    downloads or loads a model;
///  - top-level `refs`: lease/reference bookkeeping that every running suite app writes;
///  - top-level `runtime`: the speech service's live runtime folder;
///  - top-level `.incoming`: scratch for a download in progress.
const VOLATILE_SUFFIXES: &[&str] = &[".lock"];
const VOLATILE_TOP_LEVEL: &[&str] = &["refs", "runtime", ".incoming"];

fn volatile(parent_rel: &str, name: &str) -> bool {
    VOLATILE_SUFFIXES.iter().any(|s| name.ends_with(s))
        || (parent_rel.is_empty() && VOLATILE_TOP_LEVEL.contains(&name))
}

/// The real model store the tests may read, named explicitly: the environment variable `env_var`,
/// or else the untracked `marker` file (one line: the absolute path of the `models` directory). The
/// marker exists because a build broker does not forward arbitrary variables. With neither, `None`:
/// no real folder is touched. A named path that is not an absolute directory is an error.
pub fn named_store(env_var: &str, marker: &Path) -> Result<Option<PathBuf>> {
    let named = std::env::var_os(env_var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::fs::read_to_string(marker)
                .ok()
                .map(|text| PathBuf::from(text.trim()))
                .filter(|p| !p.as_os_str().is_empty())
        });
    match named {
        Some(path) => {
            if !(path.is_absolute() && path.is_dir()) {
                return err(format!(
                    "named model store is not an absolute directory: {}",
                    path.display()
                ));
            }
            eprintln!("MODEL STORE (read-only): {}", path.display());
            Ok(Some(path))
        }
        None => {
            eprintln!(
                "MODEL STORE: none named (set {env_var} or write {})",
                marker.display()
            );
            Ok(None)
        }
    }
}

/// Path (relative to the store) -> kind, size and modified time. Symlinks are not followed.
/// The store root's own modified time is not recorded (it changes when excluded entries do).
fn snapshot(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| Error(format!("model store snapshot: read {}: {e}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                Error(format!(
                    "model store snapshot: entry in {}: {e}",
                    dir.display()
                ))
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if volatile(&rel, &name) {
                continue;
            }
            let rel_path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| {
                Error(format!(
                    "model store snapshot: stat {}: {e}",
                    entry.path().display()
                ))
            })?;
            let kind = if meta.is_dir() {
                "dir"
            } else if meta.file_type().is_symlink() {
                "link"
            } else {
                "file"
            };
            let size = if meta.is_dir() { 0 } else { meta.len() };
            let modified = meta
                .modified()
                .map(|t| format!("{t:?}"))
                .unwrap_or_else(|e| format!("unavailable:{e}"));
            out.insert(
                rel_path.clone(),
                format!("{kind} size={size} modified={modified}"),
            );
            if meta.is_dir() {
                stack.push((entry.path(), rel_path));
            }
        }
    }
    Ok(out)
}

/// What a tree holds under the top-level names `keep` takes, one line per entry. A folder's modified
/// time is left out: a lock file made in it changes that and nothing that is copied.
#[cfg(any(windows, test))]
fn cache_stamp(root: &Path, keep: impl Fn(&str) -> bool) -> Result<String> {
    Ok(snapshot(root)?
        .into_iter()
        .filter(|(path, _)| keep(path.split('/').next().unwrap_or(path)))
        .map(|(path, state)| {
            let state = if state.starts_with("dir ") {
                "dir"
            } else {
                &state
            };
            format!("{path}: {state}\n")
        })
        .collect())
}

/// Runs `read` (which may only read the store) between two snapshots of the whole store, and fails
/// if any entry was added, removed, or changed size or modified time.
pub fn read_unchanged<T>(store: &Path, read: impl FnOnce() -> T) -> Result<T> {
    let before = snapshot(store)?;
    let result = read();
    let after = snapshot(store)?;
    let mut diffs = Vec::new();
    for (path, old) in &before {
        match after.get(path) {
            None => diffs.push(format!("removed: {path}")),
            Some(new) if new != old => diffs.push(format!("changed: {path}: {old} -> {new}")),
            _ => {}
        }
    }
    for path in after.keys() {
        if !before.contains_key(path) {
            diffs.push(format!("added: {path}"));
        }
    }
    if !diffs.is_empty() {
        return err(format!(
            "the real model store {} changed while tests read it ({} difference(s)); first: {}",
            store.display(),
            diffs.len(),
            diffs.iter().take(8).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    Ok(result)
}

/// What an isolated suite copies from the real store, and where.
pub struct IsolatedSuite<'a> {
    /// The real store ([`named_store`]); `None` gives the app an empty models folder.
    pub store: Option<&'a Path>,
    /// The managed-workspace app key of the per-run models folder.
    pub workspace_key: &'a str,
    /// Where Windows keeps its one reused copy of the models (it has no copy-on-write clone).
    pub cache_dir: &'a Path,
    /// Whether the app under test reads this top-level store entry. Store bookkeeping (`refs`,
    /// dot files, lock files) is never copied, whatever this answers.
    pub keep: &'a dyn Fn(&str) -> bool,
}

impl IsolatedSuite<'_> {
    fn skip(&self, name: &str) -> bool {
        name == "refs" || name.starts_with('.') || name.ends_with(".lock") || !(self.keep)(name)
    }
}

/// An isolated suite's shared folder and the run's private models behind it.
pub struct IsolatedModels {
    /// The shared folder of the isolated suite (`<root>/shared` as `rightkit-daemon` lays it out).
    pub shared: PathBuf,
    workspace: QaWorkspace,
}

/// An isolated suite under `root` with private model copies linked into its shared folder, to be
/// made before the app is launched. Abandoned QA runs are pruned first.
pub fn isolate(root: &Path, config: &IsolatedSuite<'_>) -> Result<IsolatedModels> {
    let shared = rightkit_daemon::Suite::at(root.join("shared"))
        .map_err(|e| Error(format!("isolated suite: {e}")))?
        .root()
        .to_path_buf();
    std::fs::create_dir_all(&shared)?;
    workspace::prune_abandoned(&storage::managed_root(None), Duration::ZERO, &[]);
    let models_workspace = workspace::create_managed(None, config.workspace_key)?;
    let models = private_models(&models_workspace.root, config)?;
    link_dir(&models, &shared.join("models"))?;
    Ok(IsolatedModels {
        shared,
        workspace: models_workspace,
    })
}

impl IsolatedModels {
    /// Removes the models link, then the run's models workspace. Call it before disposing of the
    /// folder that holds the link: the Windows link is a junction into a cache other runs share.
    pub fn dispose(&self) {
        unlink_models(&self.shared.join("models"));
        let report = workspace::dispose(&self.workspace, false, 20, 250);
        for (path, why) in &report.retained {
            eprintln!("QA models not removed: {} ({why})", path.display());
        }
    }
}

/// Removes a models link (symlink or junction) without touching its target; a plain folder
/// the app made inside the QA home is removed with its contents.
fn unlink_models(link: &Path) {
    if std::fs::remove_file(link).is_ok() || std::fs::remove_dir(link).is_ok() {
        return;
    }
    if link.is_dir() {
        let _ = std::fs::remove_dir_all(link);
    }
}

/// macOS and other Unixes: a per-run clone (`cp -c`, APFS copy-on-write) under managed storage.
#[cfg(not(windows))]
fn private_models(run_dir: &Path, config: &IsolatedSuite<'_>) -> Result<PathBuf> {
    let models = run_dir.join("models");
    std::fs::create_dir_all(&models)?;
    let Some(real) = config.store else {
        return Ok(models);
    };
    read_unchanged(real, || -> Result<()> {
        for e in std::fs::read_dir(real).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if config.skip(&n) {
                continue;
            }
            // `-L` copies what a symlink points at: a kept link would let the app under test
            // write into the real store.
            let ok = Command::new("cp")
                .args(["-c", "-R", "-L"])
                .arg(e.path())
                .arg(models.join(&n))
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return err(format!("isolated suite: clone of model {n} failed"));
            }
        }
        Ok(())
    })??;
    Ok(models)
}

/// Windows has no copy-on-write clone: one private copy in the cache, made once and linked into
/// every run (a copy of several GB per run would fill the disk). The copy is built under a
/// `.partial` name and renamed only when complete, so an interrupted copy is never reused.
#[cfg(windows)]
fn private_models(run_dir: &Path, config: &IsolatedSuite<'_>) -> Result<PathBuf> {
    use std::os::windows::process::CommandExt;
    let parent = config.cache_dir;
    let Some(real) = config.store else {
        let empty = run_dir.join("models");
        std::fs::create_dir_all(&empty)?;
        return Ok(empty);
    };
    read_unchanged(real, || -> Result<PathBuf> {
        let cache = parent.join("models-cache");
        // The cache is reused between runs only while it is still what was copied: a model can be
        // updated under the same name, and the app under test can write into the cache.
        // `models-cache.key` records the store and the cache as they were when it was made.
        let key_file = parent.join("models-cache.key");
        let of_store = cache_stamp(real, |name| !config.skip(name))?;
        let key = |of_cache: String| format!("{of_store}--\n{of_cache}");
        if cache.exists()
            && std::fs::read_to_string(&key_file).ok() != Some(key(cache_stamp(&cache, |_| true)?))
        {
            std::fs::remove_dir_all(&cache)?;
        }
        if !cache.exists() {
            let partial = parent.join("models-cache.partial");
            let _ = std::fs::remove_dir_all(&partial);
            std::fs::create_dir_all(&partial)?;
            for e in std::fs::read_dir(real).into_iter().flatten().flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if config.skip(&n) {
                    continue;
                }
                if e.file_type().is_ok_and(|t| t.is_file()) {
                    std::fs::copy(e.path(), partial.join(&n)).map_err(|cause| {
                        Error(format!(
                            "isolated suite: copy of model {n} failed ({cause})"
                        ))
                    })?;
                    continue;
                }
                // robocopy exit codes below 8 mean success. Flags are copy-only (/E, quiet
                // output): no /M, /A-:, /MOVE, /MIR or /PURGE, which would write to the source.
                let code = Command::new("robocopy")
                    .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                    .arg(e.path())
                    .arg(partial.join(&n))
                    .args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"])
                    .status()
                    .ok()
                    .and_then(|s| s.code())
                    .unwrap_or(16);
                if code >= 8 {
                    return err(format!("isolated suite: copy of model {n} failed ({code})"));
                }
            }
            std::fs::rename(&partial, &cache)?;
            std::fs::write(&key_file, key(cache_stamp(&cache, |_| true)?))?;
        }
        Ok(cache)
    })?
}

#[cfg(not(windows))]
fn link_dir(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link)
        .map_err(|e| Error(format!("link isolated models: {e}")))
}

/// A directory junction needs no symlink privilege.
#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let ok = Command::new("cmd")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return err("link isolated models (junction)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-qa-model-store-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_change_to_the_store_fails_and_volatile_entries_do_not() {
        let store = scratch("unchanged");
        std::fs::write(store.join("model.bin"), b"1").unwrap();
        read_unchanged(&store, || {
            std::fs::create_dir_all(store.join("refs")).unwrap();
            std::fs::write(store.join("model.bin.lock"), b"").unwrap();
        })
        .unwrap();
        let changed = read_unchanged(&store, || {
            std::fs::write(store.join("model.bin"), b"22").unwrap();
        });
        assert!(changed.unwrap_err().0.contains("changed: model.bin"));
        let _ = std::fs::remove_dir_all(store);
    }

    #[test]
    fn the_cache_stamp_changes_with_a_file_and_not_with_a_lock() {
        let store = scratch("stamp");
        std::fs::create_dir_all(store.join("model")).unwrap();
        std::fs::write(store.join("model/weights"), b"1").unwrap();
        let before = cache_stamp(&store, |_| true).unwrap();
        std::fs::write(store.join("model/weights.lock"), b"").unwrap();
        assert_eq!(cache_stamp(&store, |_| true).unwrap(), before);
        assert_eq!(cache_stamp(&store, |name| name != "model").unwrap(), "");
        std::fs::write(store.join("model/weights"), b"22").unwrap();
        assert_ne!(cache_stamp(&store, |_| true).unwrap(), before);
        let _ = std::fs::remove_dir_all(store);
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn a_symlinked_model_is_cloned_as_its_own_copy() {
        let root = scratch("symlinked");
        let store = root.join("store");
        std::fs::create_dir_all(store.join("model")).unwrap();
        std::fs::write(root.join("weights"), b"1").unwrap();
        std::os::unix::fs::symlink(root.join("weights"), store.join("model/weights")).unwrap();
        let config = IsolatedSuite {
            store: Some(&store),
            workspace_key: "sample",
            cache_dir: &root,
            keep: &|_| true,
        };
        let models = private_models(&root.join("run"), &config).unwrap();
        std::fs::write(models.join("model/weights"), b"22").unwrap();
        assert_eq!(std::fs::read(root.join("weights")).unwrap(), b"1");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bookkeeping_is_skipped_whatever_the_app_keeps() {
        let config = IsolatedSuite {
            store: None,
            workspace_key: "sample",
            cache_dir: Path::new("."),
            keep: &|name| name != "other",
        };
        for skipped in ["refs", ".incoming", "a.lock", "other"] {
            assert!(config.skip(skipped), "{skipped}");
        }
        assert!(!config.skip("model"));
    }
}
