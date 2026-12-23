//! FM-161 — parallel-agent worktree enter/exit lifecycle.
//!
//! This host-only surface is omitted from iOS/mobile builds through
//! `host_orchestration`'s `host` feature.
//!
//! Canon `docs/canon/daemon-master-canon-atoms.md` (row `FM-161`, dispatch-plan
//! lane A15): retain the host app's run-level agent supervision, and add the
//! explicit *enter*/*exit* git-worktree lifecycle Claude Code uses for
//! parallel subagents. Claude Code's own `EnterWorktree`/`ExitWorktree`
//! tool pair is the non-Rust donor (per the Port-first rule, priority 2:
//! port faithfully into Rust, never redesign): enter creates (or reuses) an
//! isolated worktree and checks a branch out into it before the child
//! starts; exit either removes the worktree (when the caller asked for
//! cleanup and nothing in it would be lost) or leaves it in place for
//! inspection. Neither side ever moves or deletes a branch that already
//! exists: the child's own git history is the deliverable, this lifecycle
//! only owns the checkout directory.
//!
//! `SubagentWorktreeOptions { branch, path, cleanup }`
//! (`engine/crates/tools/src/context.rs`) and `spawn_subagent`'s worktree
//! schema already carry the *intent*; this module is the missing mechanism
//! that turns that intent into real `git worktree add` / `git worktree
//! remove` invocations, decoupled from git execution so the planning logic
//! is unit-testable without a repository on disk.
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One agent's worktree request, mirroring
/// `rightkit_agent_coding_tools::SubagentWorktreeOptions` at the orchestration seam
/// (this crate does not depend on `host_tools`, so the caller maps
/// fields across the boundary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEnterRequest {
    /// Repository root the worktree is created against.
    pub repo_root: PathBuf,
    /// Branch to check out into the new worktree. An existing branch is
    /// checked out where it stands; a missing one is created from `base_ref`.
    pub branch: String,
    /// Base ref the branch is created from when it is new. Defaults to
    /// `HEAD` when `None`. Refused when the branch already exists, because
    /// honouring it would move that branch off its own commits.
    pub base_ref: Option<String>,
    /// Explicit worktree directory. When `None`, a deterministic path is
    /// derived under the repo's `<state-dir>/worktrees/<branch>` so repeated
    /// enters for the same branch are idempotent.
    pub path: Option<PathBuf>,
}

/// Planned outcome of entering a worktree lifecycle. Pure — no filesystem
/// or git call has happened yet; `GitWorktreeExecutor::enter` carries it
/// out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEnterPlan {
    pub worktree_path: PathBuf,
    pub branch: String,
    /// `git worktree add -b <branch> -- <path> [<base_ref>]` argv for a new
    /// branch, `git worktree add -- <path> <branch>` for an existing one.
    pub git_args: Vec<String>,
}

/// A checkout [`enter_worktree`] made ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnteredWorktree {
    pub worktree_path: PathBuf,
    pub branch: String,
    /// `false` when the checkout was already registered at this path and
    /// branch. It then belongs to an earlier enter, and only that one's
    /// caller may ask for its removal.
    pub created: bool,
}

/// What [`exit_worktree`] did with the checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeExit {
    /// The checkout is gone. Its branch and commits are not.
    Removed,
    /// The checkout is still there; `reason` says why.
    Kept { reason: String },
}

/// Errors raised while planning an enter/exit. Planning never touches disk
/// or git; these are purely input-shape rejections.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum WorktreeLifecycleError {
    #[error("worktree branch is empty")]
    EmptyBranch,
    #[error("worktree repo_root is empty")]
    EmptyRepoRoot,
    #[error("worktree path escapes repo_root: {path}")]
    PathEscapesRepo { path: String },
    #[error("worktree branch {branch} already exists, so it cannot be created from {base_ref}")]
    BranchExists { branch: String, base_ref: String },
}

/// Derive the enter plan. Pure & deterministic: the same request always
/// derives the same path and argv. `branch_exists` says whether the
/// repository already has the branch: an existing branch is only checked out,
/// never created again, because `git worktree add -B` would reset it to the
/// base and leave its unpushed commits in the reflog alone.
pub fn plan_enter(
    request: &WorktreeEnterRequest,
    branch_exists: bool,
) -> Result<WorktreeEnterPlan, WorktreeLifecycleError> {
    let branch = request.branch.trim();
    if branch.is_empty() {
        return Err(WorktreeLifecycleError::EmptyBranch);
    }
    if request.repo_root.as_os_str().is_empty() {
        return Err(WorktreeLifecycleError::EmptyRepoRoot);
    }
    let worktree_path = match &request.path {
        Some(explicit) => explicit.clone(),
        None => default_worktree_path(&request.repo_root, branch),
    };
    if let Some(explicit) = &request.path {
        if !path_is_contained(&request.repo_root, explicit) {
            return Err(WorktreeLifecycleError::PathEscapesRepo {
                path: explicit.display().to_string(),
            });
        }
    }
    let base_ref = request
        .base_ref
        .as_deref()
        .map(str::trim)
        .filter(|base| !base.is_empty());
    let path_arg = git_path_arg(&worktree_path);
    let git_args = match (branch_exists, base_ref) {
        (true, Some(base)) => {
            return Err(WorktreeLifecycleError::BranchExists {
                branch: branch.to_string(),
                base_ref: base.to_string(),
            });
        }
        (true, None) => argv(&["worktree", "add", "--", &path_arg, branch]),
        (false, base) => {
            let mut args = argv(&["worktree", "add", "-b", branch, "--", &path_arg]);
            args.extend(base.map(str::to_string));
            args
        }
    };
    Ok(WorktreeEnterPlan {
        worktree_path,
        branch: branch.to_string(),
        git_args,
    })
}

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

fn default_worktree_path(repo_root: &Path, branch: &str) -> PathBuf {
    let safe_branch: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    repo_root
        .join(rightkit_agent_policy::state_dir_name())
        .join("worktrees")
        .join(safe_branch)
}

fn git_path_arg(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Lexical containment check reusing the same "no `..`, both slash styles"
/// contract `rightkit_workflow::control_plane::a2a::workspace_contains` already applies
/// at the A2A boundary, so an explicit `worktree.path` cannot be pointed
/// outside the repository it claims to belong to.
fn path_is_contained(repo_root: &Path, candidate: &Path) -> bool {
    let Ok(repo_root) = repo_root
        .canonicalize()
        .or_else(|_| Ok::<_, std::io::Error>(repo_root.to_path_buf()))
    else {
        return false;
    };
    let candidate_str = candidate.to_string_lossy().replace('\\', "/");
    if candidate_str.split('/').any(|segment| segment == "..") {
        return false;
    }
    // A relative candidate is always contained once `..` is ruled out; an
    // absolute candidate must share the repo root's prefix.
    if candidate.is_relative() {
        return true;
    }
    let repo_str = repo_root
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();
    let candidate_str = candidate_str.to_lowercase();
    candidate_str == repo_str || candidate_str.starts_with(&(repo_str + "/"))
}

/// What one git command returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs the git commands of the worktree lifecycle in `repo_root`. A trait so
/// the daemon can inject the sandboxed executor below while tests run git
/// directly. A command that ran and failed is a `GitOutput` with its code;
/// `Err` means git could not be run.
pub trait GitWorktreeExecutor: Send + Sync {
    fn run(&self, repo_root: &Path, args: &[String]) -> Result<GitOutput, String>;
}

/// Production executor: shells out to the system `git` binary.
pub struct SystemGitWorktreeExecutor;

impl GitWorktreeExecutor for SystemGitWorktreeExecutor {
    fn run(&self, repo_root: &Path, args: &[String]) -> Result<GitOutput, String> {
        let context = rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: repo_root.to_string_lossy().into_owned(),
            sandbox_profile: Some("git-worktree".into()),
            sandbox_required: true,
            network_required: false,
        };
        let (code, stdout, stderr) = run_managed_command("git", args, context)?;
        Ok(GitOutput {
            code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

/// The standard output of a git command that has to succeed.
fn git_stdout(
    executor: &dyn GitWorktreeExecutor,
    repo_root: &Path,
    args: &[String],
) -> Result<String, String> {
    let output = executor.run(repo_root, args)?;
    if output.code != 0 {
        return Err(format!(
            "git {args:?} exited with {}: {}",
            output.code,
            output.stderr.trim()
        ));
    }
    Ok(output.stdout)
}

fn run_managed_command(
    program: &str,
    args: &[String],
    context: rightkit_sandbox::execution::ProcessLaunchContext,
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    let adapter: Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter> =
        Arc::new(rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter);
    let spec = rightkit_sandbox::execution::CommandLaunchSpec {
        program: program.to_string(),
        argv: args.to_vec(),
        cwd: context.workspace_root.clone(),
        context,
        env: Vec::new(),
    };
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new()
            .map_err(|error| format!("managed command runtime: {error}"))?;
        runtime.block_on(async move {
            use tokio::io::AsyncReadExt;
            let mut child = adapter
                .spawn(spec)
                .await
                .map_err(|error| format!("managed command launch: {error:?}"))?;
            let mut stdout = child.take_stdout();
            let mut stderr = child.take_stderr();
            let stdout_task = async {
                let mut bytes = Vec::new();
                if let Some(stream) = stdout.as_mut() {
                    let _ = stream.read_to_end(&mut bytes).await;
                }
                bytes
            };
            let stderr_task = async {
                let mut bytes = Vec::new();
                if let Some(stream) = stderr.as_mut() {
                    let _ = stream.read_to_end(&mut bytes).await;
                }
                bytes
            };
            let (status, out, err) = tokio::join!(child.wait(), stdout_task, stderr_task);
            let status = status.map_err(|error| format!("managed command wait: {error:?}"))?;
            Ok((status, out, err))
        })
    })
    .join()
    .map_err(|_| "managed command worker panicked".to_string())?
}

fn branch_exists(
    executor: &dyn GitWorktreeExecutor,
    repo_root: &Path,
    branch: &str,
) -> Result<bool, String> {
    let reference = format!("refs/heads/{branch}");
    let output = executor.run(
        repo_root,
        &argv(&["show-ref", "--verify", "--quiet", &reference]),
    )?;
    match output.code {
        0 => Ok(true),
        1 => Ok(false),
        code => Err(format!(
            "git show-ref {reference} exited with {code}: {}",
            output.stderr.trim()
        )),
    }
}

fn registered_worktree_matches(
    executor: &dyn GitWorktreeExecutor,
    repo_root: &Path,
    requested_path: &Path,
    requested_branch: &str,
) -> Result<bool, String> {
    // A relative path is relative to the repository, where git runs, and not to this process. One
    // that is not on disk cannot be reused, even when git still has it registered.
    let Ok(requested_path) = repo_root.join(requested_path).canonicalize() else {
        return Ok(false);
    };
    let listed = git_stdout(
        executor,
        repo_root,
        &argv(&["worktree", "list", "--porcelain"]),
    )?;
    let branch_line = format!("branch refs/heads/{requested_branch}");
    Ok(listed.replace("\r\n", "\n").split("\n\n").any(|entry| {
        let path_matches = entry
            .lines()
            .find_map(|line| line.strip_prefix("worktree "))
            .and_then(|path| Path::new(path).canonicalize().ok())
            .is_some_and(|path| path == requested_path);
        path_matches && entry.lines().any(|line| line == branch_line)
    }))
}

/// Enter a worktree lifecycle end-to-end. An existing branch keeps its
/// commits: it is checked out, never reset. A checkout already registered at
/// the same path and branch is used as it is, so a retried enter (for example
/// after a daemon restart) is idempotent; it comes back with
/// `created == false`.
pub fn enter_worktree(
    request: &WorktreeEnterRequest,
    executor: &dyn GitWorktreeExecutor,
) -> Result<EnteredWorktree, String> {
    // Refuses a bad request before git runs at all.
    let branch = plan_enter(request, false)
        .map_err(|error| error.to_string())?
        .branch;
    let exists = branch_exists(executor, &request.repo_root, &branch)?;
    let plan = plan_enter(request, exists).map_err(|error| error.to_string())?;
    let created = !(exists
        && registered_worktree_matches(
            executor,
            &request.repo_root,
            &plan.worktree_path,
            &plan.branch,
        )?);
    if created {
        git_stdout(executor, &request.repo_root, &plan.git_args)?;
    }
    Ok(EnteredWorktree {
        worktree_path: plan.worktree_path,
        branch: plan.branch,
        created,
    })
}

/// Exit a worktree lifecycle end-to-end. `cleanup == false` keeps the
/// checkout and runs no git command. `cleanup == true` removes it only when
/// nothing would be lost: a checkout with changed or untracked files, or
/// whose `HEAD` is on commits that no branch, tag or remote has, is kept.
/// Files git ignores do not count, as for `git worktree remove` itself.
/// Never forced, so git's own refusals (a locked worktree, a file that
/// appeared after the check) hold too; those are an `Err`, and the checkout
/// is still there.
pub fn exit_worktree(
    repo_root: &Path,
    worktree_path: &Path,
    cleanup: bool,
    executor: &dyn GitWorktreeExecutor,
) -> Result<WorktreeExit, String> {
    let kept = |reason: &str| {
        Ok(WorktreeExit::Kept {
            reason: reason.to_string(),
        })
    };
    if !cleanup {
        return kept("no cleanup was asked for");
    }
    let path = git_path_arg(worktree_path);
    // The user's `status.showUntrackedFiles=no` would hide new files from this check, and from
    // `git worktree remove` too.
    let changed = git_stdout(
        executor,
        repo_root,
        &argv(&[
            "--no-optional-locks",
            "-C",
            &path,
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ]),
    )?;
    if !changed.trim().is_empty() {
        return kept("it has uncommitted changes");
    }
    let unreachable = git_stdout(
        executor,
        repo_root,
        &argv(&[
            "-C",
            &path,
            "rev-list",
            "--max-count=1",
            "HEAD",
            "--not",
            "--branches",
            "--tags",
            "--remotes",
        ]),
    )?;
    if !unreachable.trim().is_empty() {
        return kept("it has commits that are on no branch");
    }
    git_stdout(
        executor,
        repo_root,
        &argv(&["worktree", "remove", "--", &path]),
    )?;
    Ok(WorktreeExit::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_enter_derives_deterministic_path_when_unset() {
        let request = WorktreeEnterRequest {
            repo_root: PathBuf::from("/repo"),
            branch: "codex/fix-bug".to_string(),
            base_ref: None,
            path: None,
        };
        let plan = plan_enter(&request, false).expect("plan");
        assert_eq!(
            plan.worktree_path,
            PathBuf::from("/repo/.rightkit/worktrees/codex-fix-bug")
        );
        assert_eq!(plan.branch, "codex/fix-bug");
        assert_eq!(
            plan.git_args,
            vec![
                "worktree",
                "add",
                "-b",
                "codex/fix-bug",
                "--",
                "/repo/.rightkit/worktrees/codex-fix-bug"
            ]
        );
    }

    #[test]
    fn plan_enter_appends_base_ref_when_present() {
        let request = WorktreeEnterRequest {
            repo_root: PathBuf::from("/repo"),
            branch: "feature".to_string(),
            base_ref: Some("origin/main".to_string()),
            path: Some(PathBuf::from("wt")),
        };
        let plan = plan_enter(&request, false).expect("plan");
        assert_eq!(plan.git_args.last().unwrap(), "origin/main");
    }

    #[test]
    fn plan_enter_rejects_empty_branch() {
        let request = WorktreeEnterRequest {
            repo_root: PathBuf::from("/repo"),
            branch: "  ".to_string(),
            base_ref: None,
            path: None,
        };
        assert_eq!(
            plan_enter(&request, false),
            Err(WorktreeLifecycleError::EmptyBranch)
        );
    }

    #[test]
    fn plan_enter_rejects_path_traversal_out_of_repo() {
        let request = WorktreeEnterRequest {
            repo_root: PathBuf::from("/repo"),
            branch: "feature".to_string(),
            base_ref: None,
            path: Some(PathBuf::from("../outside")),
        };
        assert!(matches!(
            plan_enter(&request, false),
            Err(WorktreeLifecycleError::PathEscapesRepo { .. })
        ));
    }

    #[test]
    fn plan_enter_only_checks_out_an_existing_branch() {
        let mut request = WorktreeEnterRequest {
            repo_root: PathBuf::from("/repo"),
            branch: "work".to_string(),
            base_ref: None,
            path: Some(PathBuf::from("wt")),
        };
        let plan = plan_enter(&request, true).expect("plan");
        assert_eq!(plan.git_args, vec!["worktree", "add", "--", "wt", "work"]);

        request.base_ref = Some("origin/main".to_string());
        assert_eq!(
            plan_enter(&request, true),
            Err(WorktreeLifecycleError::BranchExists {
                branch: "work".to_string(),
                base_ref: "origin/main".to_string(),
            })
        );
    }

    /// Runs the real git, without the sandbox and without this computer's git settings.
    struct RealGit;

    impl GitWorktreeExecutor for RealGit {
        fn run(&self, repo_root: &Path, args: &[String]) -> Result<GitOutput, String> {
            let empty = repo_root.join(".git").join("no-settings");
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(repo_root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", empty)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .map_err(|error| error.to_string())?;
            Ok(GitOutput {
                code: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            })
        }
    }

    fn git(repo: &Path, args: &[&str]) -> String {
        git_stdout(&RealGit, repo, &argv(args))
            .expect("git")
            .trim()
            .to_string()
    }

    fn commit(dir: &Path, text: &str) -> String {
        std::fs::write(dir.join("file.txt"), text).expect("write");
        git(dir, &["add", "file.txt"]);
        git(dir, &["commit", "-q", "-m", text]);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A repository on `main` with a branch `work` that has one commit nothing else has.
    fn repository() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q"]);
        git(repo, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        for (key, value) in [
            ("user.name", "test"),
            ("user.email", "test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            git(repo, &["config", key, value]);
        }
        commit(repo, "first");
        git(repo, &["checkout", "-q", "-b", "work"]);
        let unpushed = commit(repo, "unpushed");
        git(repo, &["checkout", "-q", "main"]);
        (dir, unpushed)
    }

    fn request(repo: &Path, branch: &str, base_ref: Option<&str>) -> WorktreeEnterRequest {
        WorktreeEnterRequest {
            repo_root: repo.to_path_buf(),
            branch: branch.to_string(),
            base_ref: base_ref.map(str::to_string),
            path: Some(PathBuf::from("wt")),
        }
    }

    #[test]
    fn an_existing_branch_keeps_its_unpushed_commit() {
        let (dir, unpushed) = repository();
        let repo = dir.path();
        let entered = enter_worktree(&request(repo, "work", None), &RealGit).expect("enter");
        assert!(entered.created);
        assert_eq!(git(repo, &["rev-parse", "work"]), unpushed);
        assert_eq!(git(&repo.join("wt"), &["rev-parse", "HEAD"]), unpushed);
    }

    #[test]
    fn a_base_for_an_existing_branch_is_refused_and_moves_nothing() {
        let (dir, unpushed) = repository();
        let repo = dir.path();
        let error = enter_worktree(&request(repo, "work", Some("main")), &RealGit)
            .expect_err("a base would reset the branch");
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(git(repo, &["rev-parse", "work"]), unpushed);
        assert!(!repo.join("wt").exists());
    }

    #[test]
    fn a_new_branch_starts_at_its_base() {
        let (dir, unpushed) = repository();
        let repo = dir.path();
        enter_worktree(&request(repo, "fresh", Some("work")), &RealGit).expect("enter");
        assert_eq!(git(repo, &["rev-parse", "fresh"]), unpushed);
    }

    #[test]
    fn a_second_enter_reuses_the_checkout_and_does_not_own_it() {
        let (dir, _) = repository();
        let repo = dir.path();
        let request = request(repo, "work", None);
        assert!(enter_worktree(&request, &RealGit).expect("first").created);
        std::fs::write(repo.join("wt/file.txt"), "unsaved").expect("write");
        assert!(!enter_worktree(&request, &RealGit).expect("second").created);
        assert_eq!(
            std::fs::read_to_string(repo.join("wt/file.txt")).expect("read"),
            "unsaved"
        );
    }

    #[test]
    fn cleanup_removes_a_clean_checkout_and_keeps_its_commits() {
        let (dir, _) = repository();
        let repo = dir.path();
        enter_worktree(&request(repo, "work", None), &RealGit).expect("enter");
        let made = commit(&repo.join("wt"), "by the child");
        assert_eq!(
            exit_worktree(repo, Path::new("wt"), true, &RealGit),
            Ok(WorktreeExit::Removed)
        );
        assert!(!repo.join("wt").exists());
        assert_eq!(git(repo, &["rev-parse", "work"]), made);
    }

    #[test]
    fn cleanup_keeps_changed_and_untracked_files() {
        for name in ["file.txt", "new.txt"] {
            let (dir, _) = repository();
            let repo = dir.path();
            // With this setting `git worktree remove` deletes untracked files without a word.
            git(repo, &["config", "status.showUntrackedFiles", "no"]);
            enter_worktree(&request(repo, "work", None), &RealGit).expect("enter");
            let file = repo.join("wt").join(name);
            std::fs::write(&file, "unsaved").expect("write");
            let exit = exit_worktree(repo, Path::new("wt"), true, &RealGit).expect("exit");
            assert!(matches!(exit, WorktreeExit::Kept { .. }), "{name}");
            assert_eq!(std::fs::read_to_string(&file).expect("read"), "unsaved");
        }
    }

    #[test]
    fn cleanup_keeps_commits_that_are_on_no_branch() {
        let (dir, _) = repository();
        let repo = dir.path();
        enter_worktree(&request(repo, "work", None), &RealGit).expect("enter");
        let checkout = repo.join("wt");
        git(&checkout, &["checkout", "-q", "--detach"]);
        commit(&checkout, "on no branch");
        let exit = exit_worktree(repo, Path::new("wt"), true, &RealGit).expect("exit");
        assert!(matches!(exit, WorktreeExit::Kept { .. }));
        assert!(checkout.exists());
    }

    #[test]
    fn exit_without_cleanup_runs_no_git() {
        struct NoGit;
        impl GitWorktreeExecutor for NoGit {
            fn run(&self, _: &Path, args: &[String]) -> Result<GitOutput, String> {
                panic!("git {args:?} was run");
            }
        }
        let exit = exit_worktree(Path::new("/repo"), Path::new("wt"), false, &NoGit);
        assert!(matches!(exit, Ok(WorktreeExit::Kept { .. })));
    }
}
