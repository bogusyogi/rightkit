//! Pinned base snapshots for `changes` (Blueprint work order 07.3).
//!
//! A review compares a head against a base. The base is pinned: the tree-ish is resolved once to
//! a commit and a tree object id, and every later read of the base comes from that tree, never
//! from the working directory. An answer therefore does not move when unrelated working-tree
//! files change. A pinned tree also lets a named snapshot's rows be rebuilt from Git, and makes
//! the base eligible for a `changes` certificate (`certificate_issuer`), which requires one.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::git_command::{plain_path, run_git};
use crate::identity::content_digest;

const GIT_TIMEOUT: Duration = Duration::from_secs(20);
const SMALL_OUTPUT: usize = 4 * 1024;
const TREE_OUTPUT_CAP: usize = 64 * 1024 * 1024;
const BLOB_OUTPUT_CAP: usize = 8 * 1024 * 1024;

/// Why a base could not be pinned or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinError {
    /// The tree-ish does not name a commit in this repository.
    Unresolved,
    /// A tree-ish that begins with `-` or holds a control character is never passed to Git.
    Refused,
    /// Git failed to run, or exited non-zero.
    GitFailed,
    /// Git's output was larger than the cap.
    TooLarge,
    /// The pinned tree is not in the repository's object store.
    Unavailable,
}

/// A base resolved to immutable Git objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedBase {
    /// The tree-ish the caller named, kept for display only.
    pub treeish: String,
    pub commit: String,
    pub tree: String,
}

impl PinnedBase {
    /// Identity of the base: the same pin always yields the same id.
    pub fn snapshot_id(&self) -> String {
        content_digest(format!("base\n{}\n{}", self.commit, self.tree).as_bytes())
    }
}

/// A pinned base with the digest of its tree's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseSnapshot {
    pub pin: PinnedBase,
    /// Path to blob object id for every file in the tree.
    pub inventory: BTreeMap<String, String>,
    /// Digest over the sorted inventory.
    pub inventory_digest: String,
}

/// A change between two pinned trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeChange {
    /// `A`, `D` or `M`.
    pub status: char,
    pub path: String,
}

fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn git_text(root: &Path, args: &[&str]) -> Result<String, PinError> {
    let output = run_git(
        Some(&plain_path(root)),
        args.iter().copied(),
        Some(GIT_TIMEOUT),
        SMALL_OUTPUT,
    )
    .map_err(|_| PinError::GitFailed)?;
    if output.truncated {
        return Err(PinError::TooLarge);
    }
    Ok(String::from_utf8_lossy(&output.bytes).trim().to_owned())
}

/// Resolve `treeish` to a commit and its tree. Nothing about the working tree is read.
pub fn pin(root: &Path, treeish: &str) -> Result<PinnedBase, PinError> {
    if treeish.is_empty() || treeish.starts_with('-') || treeish.chars().any(char::is_control) {
        return Err(PinError::Refused);
    }
    let commit_spec = format!("{treeish}^{{commit}}");
    let commit = git_text(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &commit_spec,
        ],
    )
    .map_err(|_| PinError::Unresolved)?;
    if !is_object_id(&commit) {
        return Err(PinError::Unresolved);
    }
    let tree_spec = format!("{commit}^{{tree}}");
    let tree = git_text(
        root,
        &["rev-parse", "--verify", "--end-of-options", &tree_spec],
    )?;
    if !is_object_id(&tree) {
        return Err(PinError::Unresolved);
    }
    Ok(PinnedBase {
        treeish: treeish.to_owned(),
        commit,
        tree,
    })
}

/// True when the pinned tree is still in the repository (a named snapshot reports itself
/// unavailable when it is not).
pub fn is_available(root: &Path, pin: &PinnedBase) -> bool {
    if !is_object_id(&pin.tree) {
        return false;
    }
    git_text(root, &["cat-file", "-t", &pin.tree]).is_ok_and(|kind| kind == "tree")
}

/// Parse `git ls-tree -r -z` output: `<mode> <type> <oid>\t<path>\0` per entry.
pub(crate) fn parse_ls_tree(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut inventory = BTreeMap::new();
    for record in bytes.split(|byte| *byte == 0) {
        let Ok(record) = std::str::from_utf8(record) else {
            continue;
        };
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split(' ');
        let (_mode, kind, oid) = (parts.next(), parts.next(), parts.next());
        if kind == Some("blob") {
            if let Some(oid) = oid {
                inventory.insert(path.to_owned(), oid.to_owned());
            }
        }
    }
    inventory
}

/// Parse `git diff-tree -r -z --name-status --no-renames` output: status and path per entry.
pub(crate) fn parse_diff_tree(bytes: &[u8]) -> Vec<TreeChange> {
    let mut changes = Vec::new();
    let mut fields = bytes.split(|byte| *byte == 0);
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        let (Ok(status), Ok(path)) = (std::str::from_utf8(status), std::str::from_utf8(path))
        else {
            continue;
        };
        if let Some(letter) = status.chars().next() {
            changes.push(TreeChange {
                status: letter,
                path: path.to_owned(),
            });
        }
    }
    changes
}

fn inventory_digest(inventory: &BTreeMap<String, String>) -> String {
    let mut text = String::new();
    for (path, oid) in inventory {
        text.push_str(path);
        text.push('\0');
        text.push_str(oid);
        text.push('\n');
    }
    content_digest(text.as_bytes())
}

/// Pin `treeish` and read its inventory from the tree object.
pub fn snapshot(root: &Path, treeish: &str) -> Result<BaseSnapshot, PinError> {
    let pin = pin(root, treeish)?;
    let output = run_git(
        Some(&plain_path(root)),
        ["ls-tree", "-r", "-z", "--full-tree", pin.tree.as_str()],
        Some(GIT_TIMEOUT),
        TREE_OUTPUT_CAP,
    )
    .map_err(|_| PinError::Unavailable)?;
    if output.truncated {
        return Err(PinError::TooLarge);
    }
    let inventory = parse_ls_tree(&output.bytes);
    let inventory_digest = inventory_digest(&inventory);
    Ok(BaseSnapshot {
        pin,
        inventory,
        inventory_digest,
    })
}

/// The files that differ between a pinned base and a pinned head, from their trees alone.
pub fn changed_between(
    root: &Path,
    base: &PinnedBase,
    head: &PinnedBase,
) -> Result<Vec<TreeChange>, PinError> {
    let output = run_git(
        Some(&plain_path(root)),
        [
            "diff-tree",
            "-r",
            "-z",
            "--name-status",
            "--no-renames",
            base.tree.as_str(),
            head.tree.as_str(),
        ],
        Some(GIT_TIMEOUT),
        TREE_OUTPUT_CAP,
    )
    .map_err(|_| PinError::GitFailed)?;
    if output.truncated {
        return Err(PinError::TooLarge);
    }
    Ok(parse_diff_tree(&output.bytes))
}

/// The bytes of `path` in the pinned base, for rebuilding the rows a named snapshot names.
pub fn read_base_file(root: &Path, base: &PinnedBase, path: &str) -> Result<Vec<u8>, PinError> {
    if path.is_empty() || path.starts_with('-') || path.contains('\0') {
        return Err(PinError::Refused);
    }
    let spec = format!("{}:{path}", base.tree);
    let output = run_git(
        Some(&plain_path(root)),
        ["cat-file", "blob", spec.as_str()],
        Some(GIT_TIMEOUT),
        BLOB_OUTPUT_CAP,
    )
    .map_err(|_| PinError::Unavailable)?;
    if output.truncated {
        return Err(PinError::TooLarge);
    }
    Ok(output.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_tree_keeps_blobs_and_paths_with_spaces() {
        let bytes =
            b"100644 blob aaaa\tsrc/a b.rs\x00160000 commit bbbb\tsub\x00100644 blob cccc\tz.rs\x00";
        let inventory = parse_ls_tree(bytes);
        assert_eq!(inventory.len(), 2);
        assert_eq!(
            inventory.get("src/a b.rs").map(String::as_str),
            Some("aaaa")
        );
    }

    #[test]
    fn diff_tree_pairs_status_with_path() {
        let changes = parse_diff_tree(b"M\0src/a.rs\0A\0src/b.rs\0D\0old.rs\0");
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[2].status, 'D');
        assert_eq!(changes[1].path, "src/b.rs");
    }

    #[test]
    fn the_inventory_digest_ignores_the_working_tree() {
        let one: BTreeMap<String, String> = [("a".to_owned(), "1".to_owned())].into();
        assert_eq!(inventory_digest(&one), inventory_digest(&one.clone()));
        let two: BTreeMap<String, String> = [("a".to_owned(), "2".to_owned())].into();
        assert_ne!(inventory_digest(&one), inventory_digest(&two));
    }

    #[test]
    fn an_option_like_treeish_is_refused() {
        assert_eq!(
            pin(Path::new("."), "--output=x").unwrap_err(),
            PinError::Refused
        );
    }
}
