//! Which folder a sub-agent works in, on a scratch repository with real git: at the repository's
//! root, in a subfolder, and in a linked worktree inside it.
use std::path::{Path, PathBuf};

use rightkit_agent_coding_tools::{SubagentSpawnOptions, SubagentWorktreeOptions};

use crate::api::{
    cleanup_finished_subagent_worktree, prepare_subagent_workspace, BudgetDecision,
    RunBudgetLedger, RunSubagentBudget,
};
use crate::daemon_state::{
    default_subagent_worktree, shared_with_a_later_child, shared_workspace_note,
    subagent_result_trailer, SUBAGENT_RESULT_TRAILER,
};

struct Layout {
    _scratch: tempfile::TempDir,
    root: PathBuf,
    sub: PathBuf,
    linked: PathBuf,
}

impl Layout {
    fn new() -> Self {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        // Beside this test program: on macOS the sandbox lets git write to the temporary folders.
        let program = std::env::current_exe().unwrap();
        let scratch = tempfile::TempDir::new_in(program.parent().unwrap()).unwrap();
        let root = scratch.path().canonicalize().unwrap().join("repo");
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
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                linked.to_str().unwrap(),
            ],
        );
        Self {
            _scratch: scratch,
            root,
            sub,
            linked,
        }
    }

    /// The names of the worktrees git knows, without the one made above.
    fn added(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join(".git/worktrees"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "linked")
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

async fn prepare(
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
    for workspace in [&layout.sub, &layout.linked] {
        let error = prepare(workspace, "a", removed_afterwards(None))
            .await
            .unwrap_err();
        assert!(error.contains("git cannot make a worktree for"), "{error}");
    }
    assert_eq!(layout.added().len(), before);
}

#[tokio::test]
async fn without_a_request_only_the_repository_root_gives_a_second_child_its_own_worktree() {
    let layout = Layout::new();
    for workspace in [&layout.root, &layout.sub, &layout.linked] {
        assert!(matches!(
            default_subagent_worktree(text(workspace), 1).await,
            Ok(None)
        ));
    }
    let own = default_subagent_worktree(text(&layout.root), 2)
        .await
        .unwrap();
    assert!(own.is_some());
    let (place, cleanup) = prepare(&layout.root, "b", own).await.unwrap();
    assert!(Path::new(&place).join("sub/file.txt").is_file());
    assert_eq!(cleanup, None, "it holds the child's work");
    assert_eq!(layout.added().len(), 1);

    for workspace in [&layout.sub, &layout.linked] {
        let reason = default_subagent_worktree(text(workspace), 2)
            .await
            .unwrap_err();
        assert!(reason.contains(".git"), "{reason}");
    }
    assert_eq!(layout.added().len(), 1);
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

#[tokio::test]
async fn two_children_at_once_share_the_workspace_and_their_results_say_why() {
    let layout = Layout::new();
    for workspace in [&layout.sub, &layout.linked] {
        let ledger = tokio::sync::Mutex::new(RunBudgetLedger::new(RunSubagentBudget {
            concurrent_max: 2,
            cumulative_max: 2,
        }));
        for _ in 0..2 {
            assert_eq!(ledger.lock().await.try_admit(), BudgetDecision::Admit);
        }
        let child = |id: &'static str| {
            let ledger = &ledger;
            async move {
                let in_flight = ledger.lock().await.concurrent_in_flight();
                let reason = default_subagent_worktree(text(workspace), in_flight)
                    .await
                    .unwrap_err();
                let (place, cleanup) = prepare(workspace, id, None).await.unwrap();
                assert_eq!((Path::new(&place), cleanup), (workspace.as_path(), None));
                subagent_result_trailer(serde_json::json!({
                    "sharedWorkspace": shared_workspace_note(&reason),
                }))
            }
        };
        let (one, two) = tokio::join!(child("d1"), child("d2"));
        for result in [one, two] {
            let outcome = result.strip_prefix(SUBAGENT_RESULT_TRAILER).unwrap();
            let outcome: serde_json::Value = serde_json::from_str(outcome).unwrap();
            let note = outcome["sharedWorkspace"].as_str().unwrap();
            assert!(
                note.contains("same files") && note.contains(".git"),
                "{note}"
            );
        }
    }
    assert_eq!(layout.added(), Vec::<String>::new());
}

/// The first child starts alone and the second joins while it runs: both are told.
#[tokio::test]
async fn a_child_that_started_alone_is_told_when_another_joined_it() {
    let layout = Layout::new();
    for workspace in [&layout.sub, &layout.linked] {
        let mut ledger = RunBudgetLedger::new(RunSubagentBudget {
            concurrent_max: 2,
            cumulative_max: 2,
        });
        assert_eq!(ledger.try_admit(), BudgetDecision::Admit);
        let then = ledger.started();
        let first = default_subagent_worktree(text(workspace), ledger.concurrent_in_flight());
        assert!(matches!(first.await, Ok(None)));
        assert_eq!(
            shared_with_a_later_child(text(workspace), then, then).await,
            None
        );

        // A new run of the parent resets its budget, not what the first child must be told.
        ledger.reset_cumulative();
        assert_eq!(ledger.try_admit(), BudgetDecision::Admit);
        let second = default_subagent_worktree(text(workspace), ledger.concurrent_in_flight());
        let reason = second.await.unwrap_err();
        let told = shared_with_a_later_child(text(workspace), then, ledger.started());
        assert_eq!(told.await, Some(reason));
    }
    // At the repository root the later child gets a worktree of its own.
    assert_eq!(
        shared_with_a_later_child(text(&layout.root), 1, 2).await,
        None
    );
}
