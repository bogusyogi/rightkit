//! Reading and migrating the revisioned layout `Store` wrote before 0.7.0:
//!
//! ```text
//! <root>/<model-id>/state.json              active revision, history, per-revision file records
//! <root>/<model-id>/revisions/<key>/<files> one directory per (revision, quant)
//! <root>/<model-id>/.staging/<key>/         resumable in-flight install
//! <root>/<model-id>/.aside/<key>/           previous same-key revision while a replacement commits
//! <root>/<model-id>/.adopt/<key>/           an adoption being assembled
//! ```
//!
//! Nothing here writes that layout. [`migrate_locked`] turns such an entry into a suite entry,
//! under the model lock, the first time the store takes it:
//!
//! 1. the active revision's directory (`revisions/<key>`, or `.aside/<key>` when an old swap was
//!    interrupted), checked against its recorded sizes, is renamed to
//!    `<root>/.incoming/<id>.migrate`, and its record is written there as the suite
//!    `manifest.json` (version = the revision key);
//! 2. anything else the app kept in `<root>/<id>` (a real pre-store folder, never a link) moves
//!    into it;
//! 3. `<root>/<id>` is renamed to `<root>/.incoming/<id>.old`, the new entry renamed onto
//!    `<root>/<id>`, and the old directory (earlier revisions, `state.json`, old staging) moved to
//!    `<root>/.legacy-kept/<id>` (`<id>.1`, `<id>.2` and so on when that name is taken). It is
//!    never deleted: nothing the old layout held is lost, and [`Store::legacy_kept`] lists what
//!    is kept so the app can report it and let the user remove it.
//!
//! Every step is a rename or an idempotent write, and a rerun resumes from whichever step a
//! crash interrupted. An entry whose active revision does not verify is left as it is (it was not
//! loadable before either); the next install replaces it.

use crate::error::{Error, ErrorCode, Result};
use crate::store::{is_link, manifest_for, remove_tree, State, Store, VerifyMode};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// Names under `<root>/<id>` that belonged to the revisioned store.
pub(crate) const LEGACY_NAMES: &[&str] =
    &["state.json", "revisions", ".staging", ".aside", ".adopt"];

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// An entry still in the old layout: `state.json` and no suite `manifest.json`.
pub(crate) fn is_legacy(dir: &Path) -> bool {
    !exists(&crate::suite::paths::manifest_path(dir))
        && fs::symlink_metadata(dir.join("state.json")).is_ok_and(|m| m.is_file())
}

/// The old `state.json`, or an empty state when there is none.
pub(crate) fn read_state(dir: &Path, id: &str) -> Result<State> {
    let path = dir.join("state.json");
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| Error::io(path.display(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State {
            id: id.into(),
            ..State::default()
        }),
        Err(e) => Err(Error::io(path.display(), e)),
    }
}

/// `<root>/<id>/revisions/<key>`.
pub(crate) fn revision_dir(dir: &Path, key: &str) -> PathBuf {
    dir.join("revisions").join(key)
}

/// Old-layout paths the store refuses to follow when they are links.
pub(crate) fn owned_paths(dir: &Path) -> Vec<PathBuf> {
    LEGACY_NAMES.iter().map(|n| dir.join(n)).collect()
}

/// `<root>/.legacy-kept`: old-layout directories a migration replaced, kept rather than deleted.
pub(crate) const KEPT_DIR: &str = ".legacy-kept";

/// Move a replaced old-layout directory `old` (if there is one) to `<root>/.legacy-kept/<id>`,
/// or `<id>.<n>` with the first free `n`; never deletes it. Returns where it went.
pub(crate) fn keep_old(root: &Path, id: &str, old: &Path) -> Result<Option<PathBuf>> {
    if !exists(old) {
        return Ok(None);
    }
    let kept = root.join(KEPT_DIR);
    fs::create_dir_all(&kept).map_err(|e| Error::io(kept.display(), e))?;
    let target = (0u32..)
        .map(|n| {
            if n == 0 {
                kept.join(id)
            } else {
                kept.join(format!("{id}.{n}"))
            }
        })
        .find(|p| !exists(p))
        .expect("an unbounded range has a free name");
    fs::rename(old, &target)
        .map_err(|e| Error::io(format!("keep {} -> {}", old.display(), target.display()), e))?;
    Ok(Some(target))
}

fn scratch(root: &Path, id: &str) -> (PathBuf, PathBuf) {
    let incoming = root.join(".incoming");
    (
        incoming.join(format!("{id}.migrate")),
        incoming.join(format!("{id}.old")),
    )
}

/// Remove an abandoned migration's scratch (uninstall). Best effort. A replaced old-layout
/// directory is kept ([`keep_old`]), not deleted.
pub(crate) fn remove_migration_scratch(root: &Path, id: &str) {
    let (staged, old) = scratch(root, id);
    let _ = remove_tree(&staged);
    let _ = keep_old(root, id, &old);
}

/// Migrate (or finish migrating) `<root>/<id>` from the old layout. Caller holds the model lock
/// and has validated `id`. Returns whether the entry changed.
pub(crate) fn migrate_locked(store: &Store, id: &str) -> Result<bool> {
    let dir = store.model_dir(id)?;
    let (staged, old) = scratch(&store.root, id);
    let rename = |from: &Path, to: &Path| {
        fs::rename(from, to)
            .map_err(|e| Error::io(format!("migrate {} -> {}", from.display(), to.display()), e))
    };
    if exists(&staged) {
        if !exists(&dir) {
            // Interrupted between moving the old directory away and the new one in.
            rename(&staged, &dir)?;
            keep_old(&store.root, id, &old)?;
            let _ = fs::remove_dir(store.root.join(".incoming"));
            return Ok(true);
        }
        if !is_legacy(&dir) {
            // Nothing left to migrate into: the scratch is stale.
            remove_tree(&staged)?;
            keep_old(&store.root, id, &old)?;
            return Ok(false);
        }
    } else {
        if exists(&old) && exists(&dir) {
            keep_old(&store.root, id, &old)?;
        }
        if !is_legacy(&dir) {
            return Ok(false);
        }
    }
    let state = read_state(&dir, id)?;
    let Some((key, record)) = state
        .active
        .as_ref()
        .and_then(|k| state.revisions.get(k).map(|r| (k.clone(), r.clone())))
    else {
        remove_tree(&staged)?;
        return Ok(false);
    };
    if !exists(&staged) {
        // Shared-runtime files live outside the revision; only the revision's own files decide.
        let mut own = record.clone();
        own.files.retain(|f| f.shared.is_none());
        let usable = |p: &PathBuf| {
            !is_link(p)
                && p.is_dir()
                && (own.files.is_empty() || store.record_matches(&own, p, VerifyMode::Size))
        };
        let Some(source) = [revision_dir(&dir, &key), dir.join(".aside").join(&key)]
            .into_iter()
            .find(usable)
        else {
            return Ok(false);
        };
        let incoming = store.root.join(".incoming");
        fs::create_dir_all(&incoming).map_err(|e| Error::io(incoming.display(), e))?;
        rename(&source, &staged)?;
    }
    if !exists(&crate::suite::paths::manifest_path(&staged)) {
        crate::suite::manifest::write_manifest(&staged, &manifest_for(id, &key, &record.files))
            .map_err(|e| Error::new(ErrorCode::Io, e))?;
    }
    carry_foreign(&dir, &staged, &[], false)?;
    keep_old(&store.root, id, &old)?;
    rename(&dir, &old)?;
    rename(&staged, &dir)?;
    keep_old(&store.root, id, &old)?;
    let _ = fs::remove_dir(store.root.join(".incoming"));
    Ok(true)
}

/// Move every file and folder of `from` that is not the store's into `to`. `manifest.json` and the
/// files `owned` lists (paths relative to `from`, `/`-separated) stay behind, and in an entry of
/// the old layout its names ([`LEGACY_NAMES`]) and links (old aliases) too. In a folder that holds
/// owned files, only the others move.
///
/// What `to` already has under the same name wins. The old one stays behind, or, with
/// `keep_both`, folders are merged and a file moves in as `<name>.previous` unless the bytes are
/// the same.
pub(crate) fn carry_foreign(
    from: &Path,
    to: &Path,
    owned: &[String],
    keep_both: bool,
) -> Result<()> {
    // An app may have a `state.json` of its own: only one that reads as the store's counts.
    let state = from.join("state.json");
    let old_layout = fs::symlink_metadata(&state).is_ok_and(|m| m.is_file())
        && serde_json::from_slice::<State>(
            &fs::read(&state).map_err(|e| Error::io(state.display(), e))?,
        )
        .is_ok();
    let mut reserved = vec!["manifest.json", crate::suite::archive::REPLACED_FILES];
    if old_layout {
        reserved.extend(LEGACY_NAMES);
    }
    let rules = Carry {
        links: !old_layout,
        keep_both,
    };
    rules.level(from, to, owned, &reserved)
}

struct Carry {
    links: bool,
    keep_both: bool,
}

impl Carry {
    fn level(&self, from: &Path, to: &Path, owned: &[String], reserved: &[&str]) -> Result<()> {
        use std::io::ErrorKind::{NotADirectory, NotFound};
        let real_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        // Listed in full first: moving entries out while reading the folder can skip some.
        let listed = fs::read_dir(from).and_then(|dir| dir.collect::<std::io::Result<Vec<_>>>());
        let entries = match listed {
            Ok(entries) => entries,
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => return Ok(()),
            Err(e) => return Err(Error::io(from.display(), e)),
        };
        for entry in entries {
            let (name, path) = (entry.file_name(), entry.path());
            // A name that is not UTF-8 is in no manifest: it is the app's.
            let text = name.to_str().unwrap_or_default();
            if reserved.contains(&text)
                || owned.iter().any(|o| o == text)
                || (is_link(&path) && !self.links)
            {
                continue;
            }
            let inside: Vec<String> = owned
                .iter()
                .filter_map(|o| o.strip_prefix(text)?.strip_prefix('/'))
                .map(String::from)
                .collect();
            let mut target = to.join(&name);
            let clash = exists(&target);
            if real_dir(&path) && (!inside.is_empty() || (self.keep_both && real_dir(&target))) {
                // The replacement may have a file where the old entry had this folder.
                if clash && !real_dir(&target) {
                    target = free_name(to, &name);
                }
                self.level(&path, &target, &inside, &[])?;
                continue;
            }
            if !inside.is_empty() {
                continue; // A link the model's own files were reached through.
            }
            if clash {
                if !self.keep_both || same_bytes(&path, &target) {
                    continue;
                }
                target = free_name(to, &name);
            }
            fs::create_dir_all(to).map_err(|e| Error::io(to.display(), e))?;
            fs::rename(&path, &target)
                .map_err(|e| Error::io(format!("keep {}", path.display()), e))?;
        }
        Ok(())
    }
}

/// `<name>.previous` in `dir`, or `<name>.previous.<n>` with the first free `n`.
fn free_name(dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut base = name.to_os_string();
    base.push(".previous");
    (0u32..)
        .map(|n| {
            let mut name = base.clone();
            if n > 0 {
                name.push(format!(".{n}"));
            }
            dir.join(name)
        })
        .find(|p| !exists(p))
        .expect("an unbounded range has a free name")
}

/// Two real files with the same content. Anything unreadable counts as different.
fn same_bytes(a: &Path, b: &Path) -> bool {
    let (Ok(x), Ok(y)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    if !x.is_file() || !y.is_file() || x.len() != y.len() {
        return false;
    }
    // An adopted model is hard-linked: gigabytes that need no reading.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (x.dev(), x.ino()) == (y.dev(), y.ino()) {
            return true;
        }
    }
    let open = |p: &Path| fs::File::open(p).map(|f| BufReader::with_capacity(1 << 20, f));
    let (Ok(mut a), Ok(mut b)) = (open(a), open(b)) else {
        return false;
    };
    loop {
        let (Ok(x), Ok(y)) = (a.fill_buf(), b.fill_buf()) else {
            return false;
        };
        let n = x.len().min(y.len());
        if n == 0 {
            return x.len() == y.len();
        }
        if x[..n] != y[..n] {
            return false;
        }
        a.consume(n);
        b.consume(n);
    }
}
