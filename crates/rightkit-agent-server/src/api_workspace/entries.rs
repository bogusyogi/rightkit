// Create, rename, trash and restore workspace entries for the file tree.
//
// Trash is a folder in the workspace's own state directory, one subfolder per
// item, so a restore is a rename back on the same volume. Nothing here ever
// overwrites: create fails on an existing name, and rename and restore use an
// exclusive rename.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;

use super::policy::{derive_trust_root, resolve_writable_within_trust_root};
use super::types::{modified_iso, PolicyError, WorkspaceEntry, WorkspaceEntryKind};

/// A status and the reason in words; the file tree shows the words.
type Refusal = (StatusCode, String);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CreateEntryRequest {
    workspace_root: String,
    /// Absent, null or empty creates in the workspace root.
    #[serde(default)]
    parent_path: Option<String>,
    name: String,
    kind: WorkspaceEntryKind,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RenameEntryRequest {
    workspace_root: String,
    path: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TrashEntryRequest {
    workspace_root: String,
    path: String,
}

/// What a trash call answers, and what a restore call takes back.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DeletedEntry {
    name: String,
    path: String,
    original_path: String,
    trash_path: String,
    kind: WorkspaceEntryKind,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RestoreEntriesRequest {
    workspace_root: String,
    entries: Vec<DeletedEntry>,
}

pub(super) async fn post_workspace_entry_handler(
    headers: HeaderMap,
    State(_state): State<DaemonState>,
    Json(body): Json<CreateEntryRequest>,
) -> Result<Json<WorkspaceEntry>, Refusal> {
    let root = trusted_root(&headers, &body.workspace_root)?;
    let parent = body.parent_path.as_deref().unwrap_or_default();
    create_entry(&root, parent, &body.name, body.kind).map(Json)
}

pub(super) async fn post_workspace_entry_rename_handler(
    headers: HeaderMap,
    State(_state): State<DaemonState>,
    Json(body): Json<RenameEntryRequest>,
) -> Result<Json<WorkspaceEntry>, Refusal> {
    let root = trusted_root(&headers, &body.workspace_root)?;
    rename_entry(&root, &body.path, &body.name).map(Json)
}

pub(super) async fn post_workspace_trash_handler(
    headers: HeaderMap,
    State(_state): State<DaemonState>,
    Json(body): Json<TrashEntryRequest>,
) -> Result<Json<DeletedEntry>, Refusal> {
    let root = trusted_root(&headers, &body.workspace_root)?;
    trash_entry(&root, &body.path).map(Json)
}

pub(super) async fn post_workspace_trash_restore_handler(
    headers: HeaderMap,
    State(_state): State<DaemonState>,
    Json(body): Json<RestoreEntriesRequest>,
) -> Result<Json<Vec<WorkspaceEntry>>, Refusal> {
    let root = trusted_root(&headers, &body.workspace_root)?;
    restore_entries(&root, &body.entries).map(Json)
}

fn trusted_root(headers: &HeaderMap, workspace_root: &str) -> Result<PathBuf, Refusal> {
    enforce_trusted_source_authority(headers).map_err(|status| {
        (
            status,
            "this source may not change workspace files".to_string(),
        )
    })?;
    derive_trust_root(workspace_root).map_err(policy_refusal)
}

fn policy_refusal(error: PolicyError) -> Refusal {
    let status = error.status();
    let reason = match error {
        PolicyError::BadRequest(reason) | PolicyError::Forbidden(reason) => reason,
        PolicyError::NotFound => "the folder or file was not found in the workspace".to_string(),
    };
    (status, reason)
}

fn io_refusal(error: std::io::Error) -> Refusal {
    let status = match error.kind() {
        std::io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
        std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        std::io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}

fn move_refusal(error: rightkit_fs::FsError) -> Refusal {
    let status = match (&error, error.kind()) {
        (rightkit_fs::FsError::AlreadyExists(_), _) => StatusCode::CONFLICT,
        (_, Some(std::io::ErrorKind::NotFound)) => StatusCode::NOT_FOUND,
        (_, Some(std::io::ErrorKind::PermissionDenied)) => StatusCode::FORBIDDEN,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}

/// One plain file name: no separators, no dot entries, and nothing the filesystem would
/// silently turn into another name.
fn check_name(name: &str) -> Result<(), Refusal> {
    let plain = !name.is_empty()
        && name != "."
        && name != ".."
        && name == name.trim()
        && !name.contains(['/', '\\', '\0'])
        && !(cfg!(windows) && (name.contains(':') || name.ends_with('.')));
    plain
        .then_some(())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "name is not valid".to_string()))
}

/// The path a relative workspace path names, with its parent folders resolved and its last
/// part left as it is (a link is not followed), under the same write policy as a file save.
pub(crate) fn locate(root: &Path, relative: &str) -> Result<PathBuf, Refusal> {
    let named = Path::new(relative.trim())
        .components()
        .any(|part| !matches!(part, Component::CurDir));
    if !named {
        return Err((
            StatusCode::BAD_REQUEST,
            "path must name an entry inside workspaceRoot".to_string(),
        ));
    }
    let joined = resolve_writable_within_trust_root(root, relative).map_err(policy_refusal)?;
    let (Some(parent), Some(leaf)) = (joined.parent(), joined.file_name()) else {
        return Err((StatusCode::BAD_REQUEST, "path is invalid".to_string()));
    };
    let target = std::fs::canonicalize(parent)
        .map_err(io_refusal)?
        .join(leaf);
    let inside = target.strip_prefix(root).map_err(|_| {
        (
            StatusCode::FORBIDDEN,
            "path escapes workspaceRoot".to_string(),
        )
    })?;
    let in_git = inside
        .components()
        .any(|part| matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case(".git")));
    if in_git {
        return Err((
            StatusCode::FORBIDDEN,
            "`.git` is not changed from here".to_string(),
        ));
    }
    Ok(target)
}

/// [`locate`] for an entry that must be there and must not be a link.
fn locate_existing(root: &Path, relative: &str) -> Result<PathBuf, Refusal> {
    let target = locate(root, relative)?;
    let metadata = std::fs::symlink_metadata(&target).map_err(io_refusal)?;
    if metadata.file_type().is_symlink() {
        return Err((
            StatusCode::FORBIDDEN,
            "links are not changed from here".to_string(),
        ));
    }
    Ok(target)
}

fn relative_text(root: &Path, target: &Path) -> String {
    target
        .strip_prefix(root)
        .unwrap_or(target)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn leaf_name(target: &Path) -> String {
    target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn entry_of(root: &Path, target: &Path) -> Result<WorkspaceEntry, Refusal> {
    let metadata = std::fs::symlink_metadata(target).map_err(io_refusal)?;
    let directory = metadata.is_dir();
    Ok(WorkspaceEntry {
        name: leaf_name(target),
        path: relative_text(root, target),
        kind: if directory {
            WorkspaceEntryKind::Directory
        } else {
            WorkspaceEntryKind::File
        },
        suffix: target
            .extension()
            .filter(|_| !directory)
            .and_then(|extension| extension.to_str())
            .map(|extension| format!(".{extension}")),
        size_bytes: (!directory).then_some(metadata.len()),
        modified_at: modified_iso(metadata.modified().ok()),
        git_status: None,
        child_count: directory.then_some(0),
        truncated: None,
        last_known: None,
    })
}

fn create_entry(
    root: &Path,
    parent: &str,
    name: &str,
    kind: WorkspaceEntryKind,
) -> Result<WorkspaceEntry, Refusal> {
    check_name(name)?;
    let parent = parent.trim();
    let relative = if parent.is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", parent.trim_end_matches(['/', '\\']))
    };
    let target = locate(root, &relative)?;
    match kind {
        WorkspaceEntryKind::Directory => std::fs::create_dir(&target),
        WorkspaceEntryKind::File => std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map(drop),
    }
    .map_err(io_refusal)?;
    entry_of(root, &target)
}

fn rename_entry(root: &Path, path: &str, name: &str) -> Result<WorkspaceEntry, Refusal> {
    check_name(name)?;
    let source = locate_existing(root, path)?;
    let inside = relative_text(root, &source);
    let relative = match inside.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/{name}"),
        None => name.to_string(),
    };
    let target = locate(root, &relative)?;
    if target != source {
        if leaf_name(&source).to_lowercase() == name.to_lowercase() {
            rightkit_fs::rename_case::rename_case_only(&source, &target)
        } else {
            rightkit_fs::rename_exclusive(&source, &target)
        }
        .map_err(move_refusal)?;
    }
    entry_of(root, &target)
}

/// The workspace's trash folder, made on first use. It must really sit inside the workspace.
fn trash_dir(root: &Path) -> Result<PathBuf, Refusal> {
    let state = root.join(rightkit_agent_config::state_dir_name());
    let dir = state.join("trash");
    let linked = |path: &Path| {
        std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
    };
    if linked(&state) || linked(&dir) {
        return Err((
            StatusCode::FORBIDDEN,
            "the workspace trash folder is a link".to_string(),
        ));
    }
    std::fs::create_dir_all(&dir).map_err(io_refusal)?;
    let dir = std::fs::canonicalize(&dir).map_err(io_refusal)?;
    if !dir.starts_with(root) {
        return Err((
            StatusCode::FORBIDDEN,
            "the workspace trash folder escapes workspaceRoot".to_string(),
        ));
    }
    Ok(dir)
}

fn trash_entry(root: &Path, path: &str) -> Result<DeletedEntry, Refusal> {
    static ITEMS: AtomicU64 = AtomicU64::new(0);
    let source = locate_existing(root, path)?;
    let entry = entry_of(root, &source)?;
    let trash = trash_dir(root)?;
    if trash.starts_with(&source) {
        return Err((
            StatusCode::BAD_REQUEST,
            "this folder holds the workspace trash".to_string(),
        ));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let slot = trash.join(format!(
        "{nanos}-{}-{}",
        std::process::id(),
        ITEMS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&slot).map_err(io_refusal)?;
    let trashed = slot.join(&entry.name);
    if let Err(error) = rightkit_fs::rename_exclusive(&source, &trashed) {
        let _ = std::fs::remove_dir(&slot);
        return Err(move_refusal(error));
    }
    Ok(DeletedEntry {
        name: entry.name,
        original_path: entry.path.clone(),
        path: entry.path,
        trash_path: relative_text(root, &trashed),
        kind: entry.kind,
    })
}

/// Where a trashed item is and where it goes back to. Only an item [`trash_entry`] put in the
/// trash qualifies: one folder below the trash, under its own name.
fn restore_move(
    root: &Path,
    trash: &Path,
    item: &DeletedEntry,
) -> Result<(PathBuf, PathBuf), Refusal> {
    let refused = || {
        (
            StatusCode::BAD_REQUEST,
            "not an item of this workspace's trash".to_string(),
        )
    };
    let recorded = Path::new(&item.trash_path);
    if recorded
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(refused());
    }
    let recorded = root.join(recorded);
    let (Some(slot), Some(name)) = (recorded.parent(), recorded.file_name()) else {
        return Err(refused());
    };
    let slot = std::fs::canonicalize(slot).map_err(io_refusal)?;
    let original = locate(root, &item.original_path)?;
    if slot.parent() != Some(trash) || original.file_name() != Some(name) {
        return Err(refused());
    }
    Ok((slot.join(name), original))
}

/// Restore the newest item first, so a folder is back before anything that goes inside it.
/// All of them come back or none does.
fn restore_entries(root: &Path, items: &[DeletedEntry]) -> Result<Vec<WorkspaceEntry>, Refusal> {
    let trash = trash_dir(root)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for item in items.iter().rev() {
        let restored = restore_move(root, &trash, item).and_then(|(trashed, original)| {
            rightkit_fs::rename_exclusive(&trashed, &original).map_err(move_refusal)?;
            Ok((trashed, original))
        });
        match restored {
            Ok(pair) => moved.push(pair),
            Err(refusal) => {
                for (trashed, original) in moved.iter().rev() {
                    if let Err(error) = rightkit_fs::rename_exclusive(original, trashed) {
                        tracing::warn!(%error, "a partly restored item could not go back to the trash");
                    }
                }
                return Err(refusal);
            }
        }
    }
    moved
        .iter()
        .rev()
        .map(|(trashed, original)| {
            if let Some(slot) = trashed.parent() {
                let _ = std::fs::remove_dir(slot);
            }
            entry_of(root, original)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        (dir, root)
    }

    #[test]
    fn create_rename_trash_and_restore_round_trip() {
        let (_dir, root) = workspace();
        create_entry(&root, "", "src", WorkspaceEntryKind::Directory).expect("folder");
        create_entry(&root, "src", "a.txt", WorkspaceEntryKind::File).expect("file");
        let renamed = rename_entry(&root, "src/a.txt", "b.txt").expect("rename");
        assert_eq!(renamed.path, "src/b.txt");

        let file = trash_entry(&root, "src/b.txt").expect("trash file");
        let folder = trash_entry(&root, "src").expect("trash folder");
        assert!(!root.join("src").exists());

        let restored = restore_entries(&root, &[file, folder]).expect("restore");
        let paths: Vec<&str> = restored.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, ["src/b.txt", "src"]);
        assert!(root.join("src").join("b.txt").is_file());
    }

    #[test]
    fn nothing_is_overwritten() {
        let (_dir, root) = workspace();
        create_entry(&root, "", "a", WorkspaceEntryKind::File).expect("a");
        create_entry(&root, "", "b", WorkspaceEntryKind::File).expect("b");
        let again = create_entry(&root, "", "a", WorkspaceEntryKind::File);
        assert_eq!(again.err().map(|r| r.0), Some(StatusCode::CONFLICT));
        let onto = rename_entry(&root, "a", "b");
        assert_eq!(onto.err().map(|r| r.0), Some(StatusCode::CONFLICT));

        let gone = trash_entry(&root, "a").expect("trash");
        create_entry(&root, "", "a", WorkspaceEntryKind::File).expect("new a");
        let back = restore_entries(&root, &[gone]);
        assert_eq!(back.err().map(|r| r.0), Some(StatusCode::CONFLICT));
    }

    #[test]
    fn a_rooted_path_is_refused_before_the_disk_is_asked() {
        let (_dir, root) = workspace();
        create_entry(&root, "", "keep", WorkspaceEntryKind::File).expect("keep");
        let inside = root.join("keep");
        for path in [
            r"\\server\share\a.txt",
            r" \\server\share\a.txt",
            r"\/server/share/a.txt",
            "//server/share/a.txt",
            "\t/etc/hosts",
            inside.to_str().expect("utf-8"),
        ] {
            let saved = resolve_writable_within_trust_root(&root, path);
            assert!(matches!(saved, Err(PolicyError::Forbidden(_))), "{path}");
            let trashed = trash_entry(&root, path);
            assert_eq!(
                trashed.err().map(|r| r.0),
                Some(StatusCode::FORBIDDEN),
                "{path}"
            );
        }
        assert!(inside.is_file());
    }

    #[test]
    fn paths_outside_the_workspace_and_its_trash_are_refused() {
        let (_dir, root) = workspace();
        create_entry(&root, "", "keep", WorkspaceEntryKind::File).expect("keep");
        assert!(create_entry(&root, "..", "x", WorkspaceEntryKind::File).is_err());
        assert!(create_entry(&root, "", "a/b", WorkspaceEntryKind::File).is_err());
        assert!(rename_entry(&root, "keep", ".env").is_err());
        for path in [".", "./", " . "] {
            let renamed = rename_entry(&root, path, "moved-root");
            assert_eq!(renamed.err().map(|r| r.0), Some(StatusCode::BAD_REQUEST));
        }
        assert!(trash_entry(&root, ".").is_err());
        let forged = DeletedEntry {
            name: "keep".into(),
            path: "moved".into(),
            original_path: "moved".into(),
            trash_path: "keep".into(),
            kind: WorkspaceEntryKind::File,
        };
        assert!(restore_entries(&root, &[forged]).is_err());
        assert!(root.join("keep").is_file());
    }
}
