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
    let root = sandbox_root.canonicalize().ok()?;
    let repository = git2::Repository::discover(workspace).ok()?;
    let data = repository.commondir().canonicalize().ok()?;
    let target = destination
        .ancestors()
        .find_map(|folder| folder.canonicalize().ok())?;
    let outside = [data, target]
        .into_iter()
        .find(|path| !path.starts_with(&root))?;
    Some(format!(
        "git cannot make a worktree for {}: it has to write to {}, and the sandbox lets it write only inside {}",
        workspace.display(),
        outside.display(),
        sandbox_root.display()
    ))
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

        let refusal = |workspace: &Path, root: &Path| {
            worktree_add_refusal(workspace, root, &workspace.join(".state/new"))
        };
        assert_eq!(refusal(&repo, &repo), None);
        for workspace in [&sub, &beside, &within] {
            let reason = refusal(workspace, workspace).expect("its git data lies outside");
            assert!(reason.contains(".git"), "{reason}");
        }
        // With the main repository as the sandbox root, only a destination outside it is left.
        assert_eq!(refusal(&within, &repo), None);
        let reason = refusal(&beside, &repo).expect("the destination lies outside");
        assert!(reason.contains("beside"), "{reason}");
        // A folder that is in no repository is for git to report.
        let plain = tempfile::tempdir().unwrap();
        assert_eq!(refusal(plain.path(), plain.path()), None);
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
