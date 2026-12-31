//! Admission and cleanup for per-session subagent worktrees.
use rightkit_agent_orchestration::coding::supervision::{
    exit_worktree, unsaved_work, GitOutput, GitWorktreeExecutor, WorktreeExit,
};
use std::path::PathBuf;
// NUL cannot occur in a filesystem path, so this local-only marker cannot
// collide with an explicit caller-supplied worktree path.
const POOLED_WORKTREE_CLEANUP_PREFIX: &str = "\0pool:";

/// Mark a pooled path for release by the cleanup owner rather than direct removal.
pub fn pooled_worktree_cleanup_path(workspace: &str) -> String {
    format!("{POOLED_WORKTREE_CLEANUP_PREFIX}{workspace}")
}

/// Runs the worktree checks' git commands the way every managed process here runs. Only for a
/// blocking thread: it waits on the runtime.
struct ManagedGit(tokio::runtime::Handle);

impl GitWorktreeExecutor for ManagedGit {
    fn run(&self, repo_root: &std::path::Path, args: &[String]) -> Result<GitOutput, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let repo_root = repo_root.to_string_lossy();
        let out = self.0.block_on(
            rightkit_agent_server_workspace::managed::run_managed_process("git", &args, &repo_root),
        )?;
        Ok(GitOutput {
            // An answer that could not be read whole is not one.
            code: if out.success {
                0
            } else {
                out.code.filter(|code| *code != 0).unwrap_or(-1)
            },
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }
}

/// Completion-time cleanup of a `cleanup: true` worktree. A worktree that still holds work found
/// nowhere else (`supervision::unsaved_work`) is kept, and the returned note says so for the
/// parent: a sub-agent's edits must not vanish with its checkout. When git cannot answer, the
/// worktree is kept too: removal is the one step that cannot be undone. A pooled checkout that is
/// kept stays leased, so the pool does not hand it out or reset it.
pub async fn cleanup_finished_subagent_worktree(
    parent_workspace: &str,
    path: &str,
) -> Option<String> {
    let pooled = path.strip_prefix(POOLED_WORKTREE_CLEANUP_PREFIX);
    let is_pooled = pooled.is_some();
    let checkout = PathBuf::from(pooled.unwrap_or(path));
    let parent = PathBuf::from(parent_workspace);
    let git = ManagedGit(tokio::runtime::Handle::current());
    let kept = tokio::task::spawn_blocking(move || {
        if is_pooled {
            // Its earlier users' commits are still in its log.
            return unsaved_work(&git, &parent, &checkout, true)
                .map(|held| held.map(|held| format!("it holds {held}")));
        }
        exit_worktree(&parent, &checkout, true, &git).map(|exit| match exit {
            WorktreeExit::Removed => None,
            WorktreeExit::Kept { reason } => Some(reason),
        })
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    let reason = match kept {
        Ok(None) => {
            if is_pooled {
                cleanup_subagent_worktree(parent_workspace, path).await;
            }
            return None;
        }
        Ok(Some(reason)) => reason,
        Err(error) => format!("git could not check or remove it ({error})"),
    };
    Some(worktree_kept_note(pooled.unwrap_or(path), &reason))
}

/// What a parent agent is told about a sub-agent's worktree that was to be removed and was not.
pub fn worktree_kept_note(path: &str, reason: &str) -> String {
    format!(
        "The sub-agent's worktree at {path} was NOT removed: {reason}. Merge or copy what you need from it, then remove it with `git worktree remove`; removing it now would discard that work."
    )
}

/// Removes a worktree no sub-agent has worked in, or hands a pooled one back.
pub async fn cleanup_subagent_worktree(parent_workspace: &str, path: &str) {
    if let Some(pooled_path) = path.strip_prefix(POOLED_WORKTREE_CLEANUP_PREFIX) {
        let parent = PathBuf::from(parent_workspace);
        let pooled_path = PathBuf::from(pooled_path);
        // Match existing best-effort cleanup semantics: a failed release must
        // not hide the completed/failed subagent result from its parent.
        if let Ok(pool) = open_subagent_worktree_pool(&parent) {
            let _ = pool.release_async(&pooled_path).await;
        }
        return;
    }
    let _ = rightkit_agent_server_workspace::managed::run_managed_process(
        "git",
        &["worktree", "remove", "--force", path],
        parent_workspace,
    )
    .await;
}

pub fn open_subagent_worktree_pool(
    parent_workspace: &std::path::Path,
) -> Result<rightkit_agent_coding_tools::worktree_pool::WorktreePool, String> {
    let parent_workspace = &rightkit_fs::plain_path(parent_workspace.to_path_buf());
    let pool_dir = parent_workspace
        .join(rightkit_agent_config::state_dir_name())
        .join("subagent-worktree-pool");
    let state_dir = parent_workspace
        .join(rightkit_agent_config::state_dir_name())
        .join("subagent-worktree-pool-state");
    rightkit_agent_coding_tools::worktree_pool::WorktreePool::open(
        parent_workspace,
        &pool_dir,
        &state_dir,
    )
    .map_err(|error| format!("failed to open sub-agent worktree pool: {error}"))
}

/// The workspace's shared worktree pool with the governed child-process
/// launcher attached. Required for any acquire, fill, or release, so git
/// children run under the same process authority as subagent worktrees.
pub fn governed_workspace_worktree_pool(
    workspace: &std::path::Path,
) -> Result<rightkit_agent_coding_tools::worktree_pool::WorktreePool, String> {
    let process_adapter = rightkit_agent_server_config::governed_child_process_launcher()
        .map_err(|error| format!("worktree pool process authority unavailable: {error}"))?;
    Ok(open_subagent_worktree_pool(workspace)?.with_process_launch(
        process_adapter,
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: workspace.to_string_lossy().into_owned(),
            sandbox_profile: Some("workspace".into()),
            sandbox_required: true,
            network_required: false,
        },
    ))
}

/// Why git, confined to the workspace alone, cannot make a worktree in it, or `None` when it can.
pub fn confined_worktree_refusal(parent_workspace: &str) -> Option<String> {
    let workspace = std::path::Path::new(parent_workspace);
    rightkit_agent_coding_tools::repository_root::worktree_add_refusal(
        workspace,
        &[workspace],
        &workspace.join(rightkit_agent_config::state_dir_name()),
    )
}

/// Why the older way, where git may write to the main repository, cannot make a worktree at `path`,
/// or `None` when it can.
pub fn plain_worktree_refusal(parent_workspace: &str, path: &std::path::Path) -> Option<String> {
    let workspace = std::path::Path::new(parent_workspace);
    let sandbox_root =
        rightkit_agent_server_workspace::managed::managed_sandbox_root(parent_workspace);
    let mut granted = vec![std::path::Path::new(&sandbox_root)];
    // `run_managed_process` opens the workspace beside the sandbox root; Windows has only the root.
    if !cfg!(windows) {
        granted.push(workspace);
    }
    rightkit_agent_coding_tools::repository_root::worktree_add_refusal(workspace, &granted, path)
}

/// A worktree path the caller named, as git is given it and the session stores it: the links above
/// its last folder resolved. That folder is left as named, so a link put there later still shows.
pub fn resolved_worktree_path(path: &std::path::Path) -> String {
    if let (Some(above), Some(name)) = (path.parent(), path.file_name()) {
        if let Some(real) = above.canonicalize().ok().filter(|real| real != above) {
            return rightkit_agent_server_contract::api_stores::strip_verbatim_prefix(
                &real.join(name).to_string_lossy(),
            );
        }
    }
    rightkit_agent_server_contract::api_stores::strip_verbatim_prefix(&path.to_string_lossy())
}

/// Where a sub-agent's own worktree goes when the caller names no path: inside the project,
/// under `<state folder name>/worktrees/`. It used to go under the system temp folder, which the
/// sandbox does not let `git` write to, so every such spawn failed with "could not create
/// leading directories ... Permission denied". The folder carries an ignore file so the
/// worktrees never show as untracked files in the project.
pub fn default_subagent_worktree_path(parent_workspace: &str, role: &str, sub_id: &str) -> String {
    let safe_role: String = role
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let base = PathBuf::from(parent_workspace)
        .join(rightkit_agent_config::state_dir_name())
        .join("worktrees");
    if std::fs::create_dir_all(&base).is_ok() {
        let ignore = base.join(".gitignore");
        if !ignore.exists() {
            // Best effort: a failure only means the worktrees show as untracked.
            if let Err(error) = std::fs::write(&ignore, "*\n") {
                tracing::debug!(path = %ignore.display(), %error, "worktree ignore file not written");
            }
        }
    }
    base.join(format!("{safe_role}-{sub_id}"))
        .to_string_lossy()
        .into_owned()
}
