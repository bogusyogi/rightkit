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

/// `<worktree>/.git` is a file `gitdir: <repo>/.git/worktrees/<name>`.
pub fn linked_worktree_source(workspace: &Path) -> Option<PathBuf> {
    let marker = std::fs::read_to_string(workspace.join(".git")).ok()?;
    let gitdir = PathBuf::from(marker.trim().strip_prefix("gitdir:")?.trim());
    let worktrees = gitdir.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    worktrees.parent()?.parent().map(Path::to_path_buf)
}

/// Why git cannot add a worktree of `workspace`'s repository at `destination` while the sandbox lets
/// it write only inside `sandbox_root`; `None` when it can, or when git itself has to say what is
/// wrong. Git writes to the repository's own data as well as to the destination, and that data lies
/// elsewhere when the workspace is a subfolder or a linked worktree.
#[cfg(feature = "host")]
pub fn worktree_add_refusal(
    workspace: &Path,
    sandbox_root: &Path,
    destination: &Path,
) -> Option<String> {
    // The operator turned the sandbox off: nothing confines git.
    if crate::shell::honour_disabled_sandbox_tier()
        && crate::shell::native_launch_tier(sandbox_root, false).is_disabled()
    {
        return None;
    }
    let mut writable = vec![sandbox_root.canonicalize().ok()?];
    if cfg!(target_os = "macos") {
        // `rightkit_sandbox::seatbelt` lets every write-confined process write to the temporary folders.
        writable.extend(
            ["/private/tmp", "/private/var/tmp", "/private/var/folders"].map(PathBuf::from),
        );
    }
    let outside = worktree_write_outside(workspace, destination, &writable)?;
    Some(format!(
        "git cannot make a worktree for {}: it has to write to {}, and the sandbox does not allow that",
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
        let repo = repo.canonicalize().unwrap();
        let worktree = worktree.canonicalize().unwrap();
        assert!(is_same_repository(&repo, &repo));
        assert!(is_same_repository(&worktree, &repo));
        assert!(!is_same_repository(&repo, &worktree));
    }
}
