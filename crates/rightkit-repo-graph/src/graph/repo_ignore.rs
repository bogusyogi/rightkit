//! Which paths of a repository are source.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::Match;

use super::{is_canonical_ignored_dir, is_canonical_ignored_file};
use crate::analysis_scope::RepositoryExclude;

/// The single, reader-independent repository source-universe policy.
///
/// Whether a path is source cannot depend on *which* subsystem or mode is
/// reading the repo: the resident watcher, a Hub-less one-shot explicit
/// operation, and bootstrap reuse-detection must all prune identically, or
/// they disagree: a file one of them indexes is never refreshed by the other.
/// The rules are the canonical exclusions, `.blueprintignore`, and git's own:
/// the `.gitignore` nearest to the path decides first, the root one next and
/// `info/exclude` last. A directory with its own `.git` (a submodule, a
/// worktree, a clone) is another repository and not part of this one.
///
/// Rule files are read once and kept, so make a new value after one changed.
pub struct RepoIgnore {
    root: PathBuf,
    gitignore: Gitignore,
    git_exclude: Gitignore,
    exclude: RepositoryExclude,
    nested: Mutex<BTreeMap<String, Option<Arc<Gitignore>>>>,
}

impl RepoIgnore {
    pub fn for_root(root: &Path) -> Self {
        let mut gitignore = GitignoreBuilder::new(root);
        let _ = gitignore.add(root.join(".gitignore"));
        let mut git_exclude = GitignoreBuilder::new(root);
        let git_dir = resolve_git_dir(root);
        let _ = git_exclude.add(git_dir.join("info").join("exclude"));
        if let Ok(common) = fs::read_to_string(git_dir.join("commondir")) {
            // `join` keeps an absolute path as it is.
            let common = git_dir.join(common.trim());
            let _ = git_exclude.add(common.join("info").join("exclude"));
        }
        Self {
            root: root.to_path_buf(),
            gitignore: gitignore.build().unwrap_or_else(|_| Gitignore::empty()),
            git_exclude: git_exclude.build().unwrap_or_else(|_| Gitignore::empty()),
            exclude: RepositoryExclude::load(root),
            nested: Mutex::new(BTreeMap::new()),
        }
    }

    /// True when the repository's `.blueprintignore` excludes this directory.
    pub fn dir_excluded(&self, relative: &str) -> bool {
        self.exclude.dir_excluded(relative)
    }

    /// True when the repository's `.blueprintignore` excludes this file or a directory above it.
    pub fn file_excluded(&self, relative: &str) -> bool {
        self.exclude.file_excluded(relative)
    }

    /// True when a directory (by repo-relative path + leaf name) is not source. Its parents are the
    /// caller's to ask about, as a walk from the root does.
    pub fn dir_ignored(&self, relative: &str, name: &str) -> bool {
        is_canonical_ignored_dir(name)
            || self.exclude.dir_excluded(relative)
            || self.nested_repository(relative)
            || self.git_ignored(relative, true)
    }

    /// True when a file (by repo-relative path + leaf name) is not source. As for
    /// [`Self::dir_ignored`], a directory above it may still be ignored.
    pub fn file_ignored(&self, relative: &str, name: &str) -> bool {
        is_canonical_ignored_file(relative, name)
            || self.exclude.file_excluded(relative)
            || self.git_ignored(relative, false)
    }

    /// True when neither the file nor a directory above it is left out.
    pub fn admits_file(&self, relative: &str) -> bool {
        let mut parents = relative
            .match_indices('/')
            .map(|(slash, _)| &relative[..slash]);
        let leaf = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
        parents.all(|parent| !self.dir_ignored(parent, &leaf(parent)))
            && !self.file_ignored(relative, &leaf(relative))
    }

    fn nested_repository(&self, relative: &str) -> bool {
        !relative.is_empty() && fs::symlink_metadata(self.root.join(relative).join(".git")).is_ok()
    }

    fn git_ignored(&self, relative: &str, is_dir: bool) -> bool {
        let mut end = relative.len();
        while let Some(slash) = relative[..end].rfind('/') {
            end = slash;
            let Some(rules) = self.nested_gitignore(&relative[..end]) else {
                continue;
            };
            match rules.matched(Path::new(&relative[end + 1..]), is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        match self.gitignore.matched(Path::new(relative), is_dir) {
            Match::Ignore(_) => true,
            Match::Whitelist(_) => false,
            Match::None => self
                .git_exclude
                .matched(Path::new(relative), is_dir)
                .is_ignore(),
        }
    }

    fn nested_gitignore(&self, relative_dir: &str) -> Option<Arc<Gitignore>> {
        let mut nested = self
            .nested
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(found) = nested.get(relative_dir) {
            return found.clone();
        }
        let dir = self.root.join(relative_dir);
        let file = dir.join(".gitignore");
        let loaded = if file.is_file() {
            let mut builder = GitignoreBuilder::new(&dir);
            let _ = builder.add(&file);
            builder.build().ok().map(Arc::new)
        } else {
            None
        };
        nested.insert(relative_dir.to_owned(), loaded.clone());
        loaded
    }
}

/// Resolve `<root>/.git`: a directory, or a linked-worktree file `gitdir: <path>`.
pub(crate) fn resolve_git_dir(root: &Path) -> PathBuf {
    let dot_git = root.join(".git");
    if dot_git.is_file() {
        if let Ok(text) = fs::read_to_string(&dot_git) {
            if let Some(target) = text.lines().find_map(|l| l.trim().strip_prefix("gitdir:")) {
                return root.join(target.trim());
            }
        }
    }
    dot_git
}
