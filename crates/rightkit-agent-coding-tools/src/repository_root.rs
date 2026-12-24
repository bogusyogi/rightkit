//! Session-repository identity checks shared by Membrane-bound tools.

use std::path::{Path, PathBuf};

/// True when `session_root` is the caller's repository root, or a linked git
/// worktree of it (a session worktree under `<state-dir>/worktrees`). Both
/// inputs must already be canonical.
pub fn is_same_repository(session_root: &Path, caller_root: &Path) -> bool {
    let same = |left: &Path, right: &Path| {
        if cfg!(windows) {
            left.to_string_lossy()
                .eq_ignore_ascii_case(&right.to_string_lossy())
        } else {
            left == right
        }
    };
    same(session_root, caller_root)
        || linked_worktree_source(session_root)
            .and_then(|source| source.canonicalize().ok())
            .is_some_and(|source| same(&source, caller_root))
}

/// Git's own folder for the linked worktree `worktree`: its `.git` is a file
/// `gitdir: <repo>/.git/worktrees/<name>`, and that folder's `gitdir` names the file back. An agent can
/// write the file, so a folder that does not name it back is not believed.
pub fn linked_worktree_data(worktree: &Path) -> Option<PathBuf> {
    let marker = worktree.join(".git");
    let text = std::fs::read_to_string(&marker).ok()?;
    let named = worktree.join(text.trim().strip_prefix("gitdir:")?.trim());
    let data = rightkit_fs::canonicalize_plain(named).ok()?;
    if data.parent()?.file_name()? != "worktrees" {
        return None;
    }
    let back = data.join(std::fs::read_to_string(data.join("gitdir")).ok()?.trim());
    (back.canonicalize().ok()? == marker.canonicalize().ok()?).then_some(data)
}

/// The repository a linked worktree belongs to: the folder that holds its `.git`, or the shared folder
/// itself when that is not a `.git` (a bare repository, a submodule). The sandbox of a process in the
/// worktree is opened to this folder, and an agent can make the whole layout wherever it can write. So
/// the parent of a folder that is not a `.git` is never named, nor a folder inside the worktree. An
/// agent can still replace the folder with a link later: launch with
/// `shell::WriteGrantSandboxAdapter::settled`, which refuses that.
pub fn linked_worktree_source(workspace: &Path) -> Option<PathBuf> {
    let data = linked_worktree_data(workspace)?;
    let common = data.parent()?.parent()?;
    let own = rightkit_fs::canonicalize_plain(workspace).ok()?;
    let source = if common.file_name()? == ".git" {
        common.parent()?
    } else {
        common
    };
    (!source.starts_with(own)).then(|| source.to_path_buf())
}

/// The temporary folders `rightkit_sandbox::seatbelt` lets every write-confined process write to.
const OPEN_TEMPORARY_FOLDERS: [&str; 3] =
    ["/private/tmp", "/private/var/tmp", "/private/var/folders"];

/// Whether every confined process may write `folder` (macOS only; Linux opens no shared folder).
pub fn in_open_temporary_folder(folder: &Path) -> bool {
    cfg!(target_os = "macos") && lies_in_open_temporary_folder(folder)
}

/// `/tmp` and `/var` are links into `/private` on macOS, so both spellings count.
fn lies_in_open_temporary_folder(folder: &Path) -> bool {
    OPEN_TEMPORARY_FOLDERS.iter().any(|open| {
        folder.starts_with(open)
            || folder.starts_with(open.strip_prefix("/private").unwrap_or(open))
    })
}

/// The path of the folder `target` names with the links above it resolved, so the folder can be
/// checked later without following a link again. The last part is not resolved and need not exist;
/// its parent has to. `None` also when `target` is written as a place in an open temporary folder and
/// a link there, which an agent may have made, leads out of it.
pub fn settled_folder(target: &Path) -> Option<PathBuf> {
    let folder = target
        .parent()?
        .canonicalize()
        .ok()?
        .join(target.file_name()?);
    let led_out = in_open_temporary_folder(target) && !in_open_temporary_folder(&folder);
    (!led_out).then_some(folder)
}

/// Why git cannot add a worktree of `workspace`'s repository at `destination` while the sandbox lets
/// it write only inside `granted`, the sandbox root first; `None` when it can, or when git itself has to say what is
/// wrong. Git writes to the repository's own data as well as to the destination, and that data lies
/// elsewhere when the workspace is a subfolder or a linked worktree.
#[cfg(feature = "host")]
pub fn worktree_add_refusal(
    workspace: &Path,
    granted: &[&Path],
    destination: &Path,
) -> Option<String> {
    worktree_refusal("make a worktree for", workspace, granted, destination)
}

/// Why git, confined to `workspace` and the one folder the person named for the worktree, cannot add
/// it (`remove` false) or remove it: the repository's own data lies outside the workspace, as it does
/// when the workspace is a subfolder, a linked worktree or a submodule. `None` when it lies inside.
#[cfg(feature = "host")]
pub fn worktree_data_refusal(workspace: &Path, remove: bool) -> Option<String> {
    let action = if remove {
        "remove a worktree of"
    } else {
        "make a worktree for"
    };
    worktree_refusal(action, workspace, &[workspace], workspace)
}

#[cfg(feature = "host")]
fn worktree_refusal(
    action: &str,
    workspace: &Path,
    granted: &[&Path],
    destination: &Path,
) -> Option<String> {
    let sandbox_root = granted.first()?;
    // The operator turned the sandbox off: nothing confines git.
    if crate::shell::honour_disabled_sandbox_tier()
        && crate::shell::native_launch_tier(sandbox_root, false).is_disabled()
    {
        return None;
    }
    let mut writable = granted
        .iter()
        .map(|folder| folder.canonicalize().ok())
        .collect::<Option<Vec<_>>>()?;
    if cfg!(target_os = "macos") {
        writable.extend(OPEN_TEMPORARY_FOLDERS.map(PathBuf::from));
    }
    let outside = worktree_write_outside(workspace, destination, &writable)?;
    Some(format!(
        "git cannot {action} {}: it has to write to {}, and the sandbox does not allow that",
        workspace.display(),
        outside.display()
    ))
}

/// The first place outside every `writable` folder (canonical paths) that `git worktree add` writes to.
#[cfg(feature = "host")]
fn worktree_write_outside(
    workspace: &Path,
    destination: &Path,
    writable: &[PathBuf],
) -> Option<PathBuf> {
    let repository = git2::Repository::discover(workspace).ok()?;
    let data = repository.commondir().canonicalize().ok()?;
    let target = destination
        .ancestors()
        .find_map(|folder| folder.canonicalize().ok())?;
    [data, target]
        .into_iter()
        .find(|path| !writable.iter().any(|root| path.starts_with(root)))
}

#[cfg(test)]
mod repository_root_tests {
    use super::*;

    /// The three places a workspace can have in a repository, and where git may write for each.
    #[cfg(feature = "host")]
    #[test]
    fn a_worktree_is_refused_only_when_git_would_write_outside_the_sandbox() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let git = git2::Repository::init(&repo).unwrap();
        let author = git2::Signature::now("Test", "test@example.invalid").unwrap();
        let tree = git
            .find_tree(git.index().unwrap().write_tree().unwrap())
            .unwrap();
        git.commit(Some("HEAD"), &author, &author, "initial", &tree, &[])
            .unwrap();
        let beside = temp.path().join("beside");
        let within = repo.join("within");
        git.worktree("beside", &beside, None).unwrap();
        git.worktree("within", &within, None).unwrap();

        let outside = |workspace: &Path, root: &Path| {
            let writable = [root.canonicalize().unwrap()];
            worktree_write_outside(workspace, &workspace.join(".state/new"), &writable)
        };
        let data = repo.join(".git").canonicalize().unwrap();
        assert_eq!(outside(&repo, &repo), None);
        for workspace in [&sub, &beside, &within] {
            assert_eq!(outside(workspace, workspace), Some(data.clone()));
        }
        // With the main repository as the sandbox root, only a destination outside it is left.
        assert_eq!(outside(&within, &repo), None);
        assert_eq!(
            outside(&beside, &repo),
            Some(beside.canonicalize().unwrap())
        );
        // A second writable folder counts too, as the temporary folders do on macOS.
        let both = [&repo, &beside].map(|folder| folder.canonicalize().unwrap());
        assert_eq!(worktree_write_outside(&beside, &beside, &both), None);
        // A folder that is in no repository is for git to report.
        assert_eq!(outside(temp.path(), temp.path()), None);
    }

    #[cfg(feature = "host")]
    #[test]
    fn a_repository_whose_data_lies_outside_the_workspace_is_refused_with_the_reason() {
        // Not the temporary folder: the macOS sandbox leaves that open to every command.
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let repo = temp.path().join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        git2::Repository::init(&repo).unwrap();
        assert_eq!(worktree_data_refusal(&repo, false), None);
        assert_eq!(worktree_data_refusal(&repo, true), None);
        let data = repo.join(".git").canonicalize().unwrap();
        for (remove, start) in [
            (false, "git cannot make a worktree for"),
            (true, "git cannot remove a worktree of"),
        ] {
            let reason = worktree_data_refusal(&sub, remove).unwrap();
            assert!(reason.starts_with(start), "{reason}");
            assert!(reason.contains(&data.display().to_string()), "{reason}");
        }
    }

    #[test]
    fn a_folder_is_settled_with_the_links_above_it_resolved() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        assert_eq!(settled_folder(&root.join("new")), Some(root.join("new")));
        assert_eq!(settled_folder(&root.join("missing/new")), None);
        for open in ["/tmp/x", "/private/tmp/x", "/var/folders/a/T/x"] {
            assert!(lies_in_open_temporary_folder(Path::new(open)), "{open}");
        }
        for closed in ["/tmpx", "/var/x", "/Users/me/tmp/x"] {
            assert!(
                !lies_in_open_temporary_folder(Path::new(closed)),
                "{closed}"
            );
        }
    }

    #[test]
    fn worktree_of_caller_root_is_the_same_repository() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let worktree = temp.path().join("wt");
        std::fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        // As git writes it: the repository names the worktree back.
        std::fs::write(
            repo.join(".git/worktrees/wt/gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        )
        .unwrap();
        let repo = repo.canonicalize().unwrap();
        let worktree = worktree.canonicalize().unwrap();
        assert!(is_same_repository(&repo, &repo));
        assert!(is_same_repository(&worktree, &repo));
        assert!(!is_same_repository(&repo, &worktree));
    }

    #[test]
    fn a_git_file_an_agent_wrote_never_names_a_folder_outside_the_workspace() {
        // Not the temporary folder: on macOS that one is open to every command.
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = rightkit_fs::canonicalize_plain(temp.path()).unwrap();
        let workspace = root.join("ws");
        let marker = workspace.join(".git");
        let point_at = |data: &Path| {
            std::fs::create_dir_all(data).unwrap();
            std::fs::write(&marker, format!("gitdir: {}\n", data.display())).unwrap();
        };
        // Its own `worktrees` folder, complete with the name back: the parent of the workspace.
        let own = workspace.join("worktrees/evil");
        point_at(&own);
        std::fs::write(own.join("gitdir"), format!("{}\n", marker.display())).unwrap();
        assert_eq!(linked_worktree_source(&workspace), None);
        // The same with a `.git` it made in the workspace.
        let inner = workspace.join("x/.git/worktrees/evil");
        point_at(&inner);
        std::fs::write(inner.join("gitdir"), format!("{}\n", marker.display())).unwrap();
        assert_eq!(linked_worktree_source(&workspace), None);
        // A shared folder beside the workspace that is no `.git`: that folder, never its parent.
        let beside = root.join("bare/worktrees/evil");
        point_at(&beside);
        std::fs::write(beside.join("gitdir"), format!("{}\n", marker.display())).unwrap();
        assert_eq!(linked_worktree_source(&workspace), Some(root.join("bare")));
        // A real repository that does not know the workspace.
        let other = root.join("other/.git/worktrees/wt");
        point_at(&other);
        assert_eq!(linked_worktree_source(&workspace), None);
        std::fs::write(other.join("gitdir"), "/somewhere/else/.git\n").unwrap();
        assert_eq!(linked_worktree_source(&workspace), None);
    }
}
