//! Which folder a sub-agent works in, on a scratch repository with real git: at the repository's
//! root, in a subfolder, and in linked worktrees inside and beside it.
use std::path::{Path, PathBuf};

use rightkit_agent_coding_tools::{SubagentSpawnOptions, SubagentWorktreeOptions};

use crate::daemon_state::{
    default_subagent_worktree, shared_with_a_later_child, shared_workspace_note,
    subagent_result_trailer, SUBAGENT_RESULT_TRAILER,
};
use rightkit_agent_server_state::api::{
    cleanup_finished_subagent_worktree, prepare_subagent_workspace, BudgetDecision,
    RunBudgetLedger, RunSubagentBudget,
};

struct Layout {
    _scratch: tempfile::TempDir,
    root: PathBuf,
    sub: PathBuf,
    linked: PathBuf,
    beside: PathBuf,
}

impl Layout {
    fn new() -> Self {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        // On macOS the sandbox lets git write to the temporary folders, so there and on Linux this is
        // beside the test program. On Windows git in the sandbox works on the system drive only
        // (rightkit-sandbox 0.7.2, known limit), which the temporary folder is on.
        let scratch = if cfg!(windows) {
            tempfile::TempDir::new().unwrap()
        } else {
            let program = std::env::current_exe().unwrap();
            tempfile::TempDir::new_in(program.parent().unwrap()).unwrap()
        };
        let root = rightkit_fs::canonicalize_plain(scratch.path())
            .unwrap()
            .join("repo");
        let (sub, linked) = (root.join("sub"), root.join("linked"));
        let no_hooks = scratch.path().join("no-hooks");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&no_hooks).unwrap();
        std::fs::write(sub.join("file.txt"), "v1").unwrap();
        git(&root, &["init", "-q"]);
        // The user's own git hooks must not run in this repository.
        git(
            &root,
            &["config", "core.hooksPath", no_hooks.to_str().unwrap()],
        );
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "initial"]);
        let beside = root.with_file_name("beside");
        for linked in [&linked, &beside] {
            git(&root, &["worktree", "add", "-q", "--detach", text(linked)]);
        }
        Self {
            _scratch: scratch,
            root,
            sub,
            linked,
            beside,
        }
    }

    /// The workspaces in which the sandbox lets git make a worktree that is kept, and the others. A
    /// linked worktree beside its repository needs two writable folders, and on Windows there is one.
    fn by_sandbox(&self) -> (Vec<&PathBuf>, Vec<&PathBuf>) {
        if cfg!(windows) {
            (
                vec![&self.root, &self.linked],
                vec![&self.sub, &self.beside],
            )
        } else {
            (
                vec![&self.root, &self.linked, &self.beside],
                vec![&self.sub],
            )
        }
    }

    /// The names of the worktrees git knows, without the two made above.
    fn added(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join(".git/worktrees"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "linked" && name != "beside")
            .collect()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let nothing = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = rightkit_child_process::command_std("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", nothing)
        .env("GIT_CONFIG_SYSTEM", nothing)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {error}");
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

pub(crate) async fn prepare(
    workspace: &Path,
    id: &str,
    worktree: Option<SubagentWorktreeOptions>,
) -> Result<(String, Option<String>), String> {
    let options = SubagentSpawnOptions {
        worktree,
        ..Default::default()
    };
    prepare_subagent_workspace(text(workspace), "coder", id, &options).await
}

fn removed_afterwards(path: Option<&Path>) -> Option<SubagentWorktreeOptions> {
    Some(SubagentWorktreeOptions {
        branch: None,
        path: path.map(|path| text(path).to_string()),
        cleanup: true,
    })
}

#[tokio::test]
async fn a_worktree_removed_afterwards_is_made_only_at_the_repository_root() {
    let layout = Layout::new();
    let (place, cleanup) = prepare(&layout.root, "a", removed_afterwards(None))
        .await
        .unwrap();
    assert_ne!(Path::new(&place), layout.root);
    assert!(Path::new(&place).join("sub/file.txt").is_file());
    let kept = cleanup_finished_subagent_worktree(text(&layout.root), &cleanup.unwrap()).await;
    assert_eq!(kept, None);

    let before = layout.added().len();
    for workspace in [&layout.sub, &layout.linked, &layout.beside] {
        let error = prepare(workspace, "a", removed_afterwards(None))
            .await
            .unwrap_err();
        assert!(error.contains("git cannot make a worktree for"), "{error}");
    }
    assert_eq!(layout.added().len(), before);
}

/// `status.showUntrackedFiles=no` hides new files from git's own check too.
#[tokio::test]
async fn a_new_file_the_users_settings_hide_keeps_the_worktree() {
    let layout = Layout::new();
    git(&layout.root, &["config", "status.showUntrackedFiles", "no"]);
    let named = layout.root.join("named");
    for wanted in [None, Some(named.as_path())] {
        let (place, cleanup) = prepare(&layout.root, "a", removed_afterwards(wanted))
            .await
            .unwrap();
        let new = Path::new(&place).join("new.txt");
        std::fs::write(&new, "unsaved").unwrap();
        let kept = cleanup_finished_subagent_worktree(text(&layout.root), &cleanup.unwrap()).await;
        assert!(kept.unwrap().contains("uncommitted"));
        assert!(new.is_file());
    }
}

#[tokio::test]
async fn without_a_request_a_second_child_gets_its_own_worktree_where_git_can_make_one() {
    let layout = Layout::new();
    for workspace in [&layout.root, &layout.sub, &layout.linked, &layout.beside] {
        let alone = default_subagent_worktree(text(workspace), "coder", "b", 1).await;
        assert_eq!(alone, Ok(None));
    }
    let (own, shared) = layout.by_sandbox();
    for (workspace, id) in own.iter().zip(["b1", "b2", "b3"]) {
        let place = default_subagent_worktree(text(workspace), "coder", id, 2)
            .await
            .unwrap()
            .unwrap();
        assert!(Path::new(&place).starts_with(workspace));
        assert!(Path::new(&place).join("sub/file.txt").is_file());
    }
    assert_eq!(layout.added().len(), own.len());

    for workspace in shared {
        let reason = default_subagent_worktree(text(workspace), "coder", "b", 2)
            .await
            .unwrap_err();
        assert!(
            reason.contains("git cannot make a worktree for"),
            "{reason}"
        );
    }
    assert_eq!(layout.added().len(), own.len());
}

/// Every check passes and git itself fails: the child shares the workspace, it does not fail.
#[tokio::test]
async fn a_worktree_git_cannot_make_after_all_is_a_reason_to_share() {
    let layout = Layout::new();
    let taken = layout
        .linked
        .join(rightkit_agent_config::state_dir_name())
        .join("worktrees/coder-e");
    std::fs::create_dir_all(&taken).unwrap();
    std::fs::write(taken.join("in-the-way.txt"), "kept").unwrap();
    let reason = default_subagent_worktree(text(&layout.linked), "coder", "e", 2)
        .await
        .unwrap_err();
    assert!(
        reason.contains("failed to create sub-agent worktree"),
        "{reason}"
    );
    assert!(taken.join("in-the-way.txt").is_file());
    assert_eq!(layout.added(), Vec::<String>::new());
}

/// A path the caller names takes the older way, confined to the main repository.
#[tokio::test]
async fn a_named_path_works_at_the_root_and_in_a_linked_worktree() {
    let layout = Layout::new();
    for workspace in [&layout.root, &layout.linked] {
        let named = workspace.join("named");
        let (place, cleanup) = prepare(workspace, "c", removed_afterwards(Some(&named)))
            .await
            .unwrap();
        assert_eq!(Path::new(&place), named);
        assert!(named.join("sub/file.txt").is_file());
        let kept = cleanup_finished_subagent_worktree(text(workspace), &cleanup.unwrap()).await;
        assert_eq!(kept, None);
        assert!(!named.exists());
    }
    // In a subfolder the sandbox itself stops git.
    let named = layout.sub.join("named");
    prepare(&layout.sub, "c", removed_afterwards(Some(&named)))
        .await
        .unwrap_err();
    assert!(!named.exists());
    assert_eq!(layout.added(), Vec::<String>::new());
}

/// The session stores the returned place, so it must name one folder wherever it is read from.
#[tokio::test]
async fn a_relative_named_path_is_returned_from_the_workspace() {
    let layout = Layout::new();
    let wanted = removed_afterwards(Some(Path::new("wt")));
    let (place, cleanup) = prepare(&layout.root, "r", wanted).await.unwrap();
    assert_eq!(Path::new(&place), layout.root.join("wt"));
    assert!(Path::new(&place).join("sub/file.txt").is_file());
    let kept = cleanup_finished_subagent_worktree(text(&layout.root), &cleanup.unwrap()).await;
    assert_eq!(kept, None);
}

/// `canonicalize` answers with a `\\?\` path on Windows, which git refuses as a worktree.
#[cfg(windows)]
#[tokio::test]
async fn a_workspace_named_by_its_long_form_gets_its_worktree() {
    let layout = Layout::new();
    let long = PathBuf::from(format!(r"\\?\{}", layout.root.display()));
    let named = long.join("named");
    for wanted in [None, Some(named.as_path())] {
        let (place, cleanup) = prepare(&long, "v", removed_afterwards(wanted))
            .await
            .unwrap();
        assert!(Path::new(&place).starts_with(&layout.root), "{place}");
        assert!(Path::new(&place).join("sub/file.txt").is_file());
        let kept = cleanup_finished_subagent_worktree(text(&long), &cleanup.unwrap()).await;
        assert_eq!(kept, None);
    }
}

/// A link above the named folder is resolved once, so pointing it elsewhere later moves nothing.
#[cfg(unix)]
#[tokio::test]
async fn a_named_path_through_a_link_is_returned_resolved() {
    let layout = Layout::new();
    let real = layout.root.join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, layout.root.join("through")).unwrap();
    let wanted = removed_afterwards(Some(Path::new("through/wt")));
    let (place, _) = prepare(&layout.root, "l", wanted).await.unwrap();
    assert_eq!(Path::new(&place), real.join("wt"));
}

fn two_admitted() -> u32 {
    let mut ledger = RunBudgetLedger::new(RunSubagentBudget {
        concurrent_max: 2,
        cumulative_max: 2,
    });
    assert_eq!(ledger.try_admit(), BudgetDecision::Admit);
    assert_eq!(ledger.try_admit(), BudgetDecision::Admit);
    ledger.concurrent_in_flight()
}

#[tokio::test]
async fn two_children_at_once_in_a_linked_worktree_do_not_see_each_others_files() {
    let layout = Layout::new();
    let (workspace, in_flight) = (text(&layout.linked), two_admitted());
    let (one, two) = tokio::join!(
        default_subagent_worktree(workspace, "coder", "d1", in_flight),
        default_subagent_worktree(workspace, "coder", "d2", in_flight),
    );
    let one = PathBuf::from(one.unwrap().unwrap());
    let two = PathBuf::from(two.unwrap().unwrap());
    assert_ne!(one, two);
    std::fs::write(one.join("only-here.txt"), "one").unwrap();
    std::fs::write(one.join("sub/file.txt"), "changed").unwrap();
    for other in [&two, &layout.linked, &layout.root] {
        assert!(!other.join("only-here.txt").exists());
        let file = std::fs::read_to_string(other.join("sub/file.txt")).unwrap();
        assert_eq!(file.trim_end(), "v1");
    }
}

#[tokio::test]
async fn two_children_at_once_in_a_subfolder_share_it_and_their_results_say_why() {
    let layout = Layout::new();
    let (workspace, in_flight) = (text(&layout.sub), two_admitted());
    let (one, two) = tokio::join!(
        default_subagent_worktree(workspace, "coder", "d1", in_flight),
        default_subagent_worktree(workspace, "coder", "d2", in_flight),
    );
    for reason in [one.unwrap_err(), two.unwrap_err()] {
        let result = subagent_result_trailer(serde_json::json!({
            "sharedWorkspace": shared_workspace_note(&reason),
        }));
        let outcome = result.strip_prefix(SUBAGENT_RESULT_TRAILER).unwrap();
        let outcome: serde_json::Value = serde_json::from_str(outcome).unwrap();
        let note = outcome["sharedWorkspace"].as_str().unwrap();
        assert!(
            note.contains("same files") && note.contains(".git"),
            "{note}"
        );
    }
    assert_eq!(layout.added(), Vec::<String>::new());
}

/// The first child starts alone and the second joins while it runs: both are told.
#[tokio::test]
async fn a_child_that_started_alone_is_told_when_another_joined_it() {
    let layout = Layout::new();
    let (own, shared) = layout.by_sandbox();
    for workspace in shared {
        let mut ledger = RunBudgetLedger::new(RunSubagentBudget {
            concurrent_max: 2,
            cumulative_max: 2,
        });
        assert_eq!(ledger.try_admit(), BudgetDecision::Admit);
        let then = ledger.started();
        let first =
            default_subagent_worktree(text(workspace), "coder", "f", ledger.concurrent_in_flight());
        assert_eq!(first.await, Ok(None));
        assert_eq!(
            shared_with_a_later_child(text(workspace), then, then).await,
            None
        );

        // A new run of the parent resets its budget, not what the first child must be told.
        ledger.reset_cumulative();
        assert_eq!(ledger.try_admit(), BudgetDecision::Admit);
        let second =
            default_subagent_worktree(text(workspace), "coder", "f", ledger.concurrent_in_flight());
        let reason = second.await.unwrap_err();
        let told = shared_with_a_later_child(text(workspace), then, ledger.started());
        assert_eq!(told.await, Some(reason));
    }
    // Where the later child gets a worktree of its own, there is nothing to tell.
    for workspace in own {
        assert_eq!(shared_with_a_later_child(text(workspace), 1, 2).await, None);
    }
}
