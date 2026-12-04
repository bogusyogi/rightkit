//! Changed paths after HEAD moves (Blueprint work order 02.4).
//!
//! When the indexed revision differs from the current HEAD, the paths to refresh come from
//! `git diff --name-status -z <indexed revision> HEAD` plus the dirty list, not from a walk of the
//! whole tree. Full discovery stays the answer whenever Git cannot give a complete one: no indexed
//! revision, an unknown or unreachable revision, truncated output, a graph that was indexed from a
//! dirty tree (a file reverted since then would not appear in either list), or a change to a file
//! that alters the layout or the analysis scope.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use crate::dirty_files::{normalize_path, run_git_text, status_entries};
use crate::git_command::{plain_path, run_git};

/// Files whose change moves the layout fingerprint or the analysis scope. Import resolution or
/// the scope is then redone for every file, so the caller falls back to full discovery.
const LAYOUT_LEAVES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "tsconfig.json",
    "jsconfig.json",
    "package.json",
    "pnpm-workspace.yaml",
    "Package.swift",
    "pyproject.toml",
    ".gitignore",
    ".blueprintignore",
];

const DIFF_BYTES: usize = 16 * 1024 * 1024;
const DIFF_TIMEOUT: Duration = Duration::from_millis(5_000);

/// Paths a HEAD move touched, as Git reports them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadMoveChanges {
    /// Every path whose content may differ from the indexed bytes: added, modified, renamed to,
    /// type-changed, untracked and dirty paths.
    pub changed: BTreeSet<String>,
    /// Paths the diff removed or renamed away.
    pub removed: BTreeSet<String>,
}

impl HeadMoveChanges {
    /// Every path the refresh must look at, removed ones included.
    pub fn all_paths(&self) -> BTreeSet<String> {
        self.changed.union(&self.removed).cloned().collect()
    }

    /// True when a changed path alters the layout fingerprint or the analysis scope.
    pub fn touches_layout(&self) -> bool {
        self.all_paths().iter().any(|path| {
            let leaf = path.rsplit('/').next().unwrap_or(path);
            LAYOUT_LEAVES.contains(&leaf)
        })
    }
}

/// Parse `git diff --name-status -z` output: `S\0path\0` and, for a rename or copy,
/// `Rnn\0old\0new\0`.
pub fn parse_name_status(bytes: &[u8]) -> HeadMoveChanges {
    let text = String::from_utf8_lossy(bytes);
    let mut fields = text.split('\0').filter(|field| !field.is_empty());
    let mut result = HeadMoveChanges::default();
    while let Some(status) = fields.next() {
        let code = status.chars().next().unwrap_or(' ');
        match code {
            'R' | 'C' => {
                let (Some(old), Some(new)) = (fields.next(), fields.next()) else {
                    break;
                };
                if code == 'R' {
                    result.removed.insert(normalize_path(old));
                }
                result.changed.insert(normalize_path(new));
            }
            'D' => {
                if let Some(path) = fields.next() {
                    result.removed.insert(normalize_path(path));
                }
            }
            _ => {
                if let Some(path) = fields.next() {
                    result.changed.insert(normalize_path(path));
                }
            }
        }
    }
    result
}

/// Changed paths between `indexed_revision` and HEAD plus the working tree's dirty list, or
/// `None` when Git cannot answer completely (the caller runs full discovery, never a full build).
pub fn changed_paths_after_head_move(
    root: &Path,
    indexed_revision: &str,
    indexed_tree_was_dirty: bool,
) -> Option<HeadMoveChanges> {
    if indexed_revision.is_empty()
        || indexed_tree_was_dirty
        || indexed_revision.starts_with('-')
        || !indexed_revision
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let plain = plain_path(root);
    let output = run_git(
        Some(&plain),
        [
            "diff",
            "--name-status",
            "-z",
            "--no-ext-diff",
            "--find-renames",
            indexed_revision,
            "HEAD",
            "--",
        ],
        Some(DIFF_TIMEOUT),
        DIFF_BYTES,
    )
    .ok()?;
    if output.truncated {
        return None;
    }
    let mut changes = parse_name_status(&output.bytes);
    // The dirty list: uncommitted edits and untracked files the commit diff does not carry.
    let dirty = status_entries(root)?;
    for entry in dirty {
        if entry.status == "deleted" {
            changes.removed.insert(entry.path);
        } else {
            changes.changed.insert(entry.path);
        }
    }
    // A path both removed and present again counts as changed only.
    let present: Vec<String> = changes.changed.iter().cloned().collect();
    for path in present {
        changes.removed.remove(&path);
    }
    if changes.touches_layout() {
        return None;
    }
    Some(changes)
}

/// The current HEAD commit, or `None` when Git cannot name one.
pub fn current_head(root: &Path) -> Option<String> {
    let bytes = run_git_text(root, &["rev-parse", "--verify", "HEAD"])?;
    let text = String::from_utf8_lossy(&bytes).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_status_separates_changed_from_removed() {
        let raw = b"M\0src/a.rs\0D\0src/b.rs\0R100\0src/old.rs\0src/new.rs\0A\0src/c.rs\0";
        let parsed = parse_name_status(raw);
        assert!(parsed.changed.contains("src/a.rs"));
        assert!(parsed.changed.contains("src/new.rs"));
        assert!(parsed.changed.contains("src/c.rs"));
        assert!(parsed.removed.contains("src/b.rs"));
        assert!(parsed.removed.contains("src/old.rs"));
        assert!(!parsed.touches_layout());
    }

    #[test]
    fn layout_files_force_full_discovery_signal() {
        let parsed = parse_name_status(b"M\0crates/x/Cargo.toml\0");
        assert!(parsed.touches_layout());
    }

    #[test]
    fn unsafe_revision_is_refused() {
        assert!(changed_paths_after_head_move(Path::new("."), "--output=x", false).is_none());
        assert!(changed_paths_after_head_move(Path::new("."), "abc123", true).is_none());
    }
}
