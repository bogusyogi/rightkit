//! These scenarios span daemon state and handlers in this crate.
use super::*;
use crate::api_stores::WorkspaceTrustStore;
use rightkit_agent_server_session::session_config::session_runtime_options_from_config;
use std::sync::Arc;

mod resume_state_tests {
    use super::*;

    use crate::scratch_state::install_profile;

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_resumed_child_does_not_follow_a_link_left_in_its_parents_worktrees_place() {
        install_profile();
        let scratch = tempfile::tempdir().expect("scratch");
        let scratch = scratch.path().canonicalize().expect("canonical");
        let worktrees = scratch
            .join("workspace")
            .join(rightkit_agent_config::state_dir_name())
            .join("worktrees");
        let outside = scratch.join("outside");
        std::fs::create_dir_all(worktrees.join("kept-parent")).expect("parent worktree");
        std::fs::create_dir(&outside).expect("outside folder");
        std::os::unix::fs::symlink(&outside, worktrees.join("swapped-parent")).expect("link");
        // Worktrees at paths a caller named, outside any engine folder.
        let workspace = scratch.join("workspace");
        std::fs::create_dir(workspace.join("kept-wt")).expect("named worktree");
        std::os::unix::fs::symlink(&outside, workspace.join("swapped-wt")).expect("link");
        let storage = SharedStorage::new(
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage"),
        );
        for (id, parent, root) in [
            (
                "child-of-kept",
                "kept-parent",
                worktrees.join("kept-parent"),
            ),
            (
                "child-of-swapped",
                "swapped-parent",
                worktrees.join("swapped-parent"),
            ),
            ("top-of-named", "", workspace.clone()),
            (
                "child-in-kept-wt",
                "top-of-named",
                workspace.join("kept-wt"),
            ),
            (
                "child-in-swapped-wt",
                "top-of-named",
                workspace.join("swapped-wt"),
            ),
            // Rows that hold the path as the caller spelled it.
            ("relative-kept", "top-of-named", "kept-wt".into()),
            ("relative-swapped", "top-of-named", "swapped-wt".into()),
            ("relative-outside", "top-of-named", "../outside".into()),
            ("relative-grandchild", "child-in-kept-wt", "kept-wt".into()),
        ] {
            let row = rightkit_agent_engine_storage::SessionRow {
                id: id.to_string(),
                title: id.to_string(),
                workspace_root: root.to_string_lossy().into_owned(),
                created_at: now_iso(),
                updated_at: now_iso(),
                parent_session_id: (!parent.is_empty()).then(|| parent.to_string()),
                role: None,
                status: "idle".to_string(),
                config_json: "{}".to_string(),
                tags: String::new(),
                recovery_marker: None,
            };
            storage.lock().await.create_session(&row).expect("row");
        }
        let state = crate::scratch_state::scratch_daemon().with_storage(storage);
        assert!(state.resume_session("child-of-kept").await.is_some());
        assert!(state.resume_session("child-of-swapped").await.is_none());
        assert!(state.resume_session("child-in-kept-wt").await.is_some());
        assert!(state.resume_session("child-in-swapped-wt").await.is_none());
        let resumed = state
            .resume_session("relative-kept")
            .await
            .expect("resumed");
        assert_eq!(
            std::path::Path::new(&resumed.workspace_root),
            workspace.join("kept-wt")
        );
        for refused in [
            "relative-swapped",
            "relative-outside",
            "relative-grandchild",
        ] {
            assert!(state.resume_session(refused).await.is_none(), "{refused}");
        }
        for (source, forked) in [("child-of-swapped", false), ("child-in-kept-wt", true)] {
            let fork = crate::api_sessions::lifecycle::fork_session_handler(
                axum::extract::State(
                    rightkit_agent_server_commands::composition::session_routes_ctx(&state),
                ),
                axum::extract::Path(source.to_string()),
                axum::http::HeaderMap::new(),
                axum::Json(serde_json::from_value(serde_json::json!({})).expect("request")),
            )
            .await;
            assert_eq!(fork.is_ok(), forked, "{source}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bypass_drops_to_ask_when_the_worktrees_folder_is_a_link() {
        install_profile();
        let scratch = tempfile::tempdir().expect("scratch");
        let scratch = scratch.path().canonicalize().expect("canonical");
        let (root, outside) = (scratch.join("workspace"), scratch.join("outside"));
        let state_dir = root.join(rightkit_agent_config::state_dir_name());
        std::fs::create_dir_all(&state_dir).expect("state folder");
        std::fs::create_dir(&outside).expect("outside folder");
        std::os::unix::fs::symlink(&outside, state_dir.join("worktrees")).expect("link");
        let state = crate::scratch_state::scratch_daemon();
        let root_text = root.to_str().expect("utf-8 path");
        // Trusted for this run: an untrusted workspace refuses Bypass whatever the folders are.
        lock_recover(&state.workspace_trust_store, "test.trust")
            .projects
            .insert(
                crate::api::workspace_trust_key(root_text),
                crate::api_stores::WorkspaceTrustRecord {
                    trust: "trusted".to_string(),
                    approved_by: Some("--trust-workspace".to_string()),
                    updated_at: String::new(),
                },
            );
        let live = state.create_session_with_options(
            "bypass-through-link",
            None,
            root_text,
            "bypass",
            None,
            SessionRuntimeOptions {
                permission_mode: Some(rightkit_agent_policy::PermissionMode::Bypass),
                ..SessionRuntimeOptions::default()
            },
        );
        let mode = *live.permission_mode_tx.as_ref().expect("mode").borrow();
        assert_eq!(mode, rightkit_agent_policy::PermissionMode::Ask);
        assert_eq!(std::path::Path::new(&live.workspace_root), root);
        // `ensure_session` then applies the run's `--yolo` to the session just made.
        let again = crate::api_permissions::apply_live_permission_mode(
            &rightkit_agent_server_commands::composition::access_ctx(&state),
            &live,
            rightkit_agent_policy::PermissionMode::Bypass,
            false,
        );
        assert!(again.is_err_and(|message| message.contains("is a link")));
        let mode = *live.permission_mode_tx.as_ref().expect("mode").borrow();
        assert_eq!(mode, rightkit_agent_policy::PermissionMode::Ask);
        // Nothing was made on the far side of the link.
        assert!(std::fs::read_dir(&outside)
            .expect("outside")
            .next()
            .is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_sessions_own_tool_limit_is_stored_for_resume() {
        install_profile();
        let storage =
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage");
        let storage = SharedStorage::new(storage);
        let state = crate::scratch_state::scratch_daemon().with_storage(storage.clone());
        let workspace = tempfile::tempdir().expect("workspace");
        state.create_session_with_options(
            "own-toolset",
            None,
            workspace.path().to_str().expect("utf-8 path"),
            "limited",
            None,
            SessionRuntimeOptions {
                own_toolset: Some("orchestrator".to_string()),
                ..SessionRuntimeOptions::default()
            },
        );
        // The row is written by a spawned task.
        let mut row = None;
        for _ in 0..500 {
            row = storage
                .lock()
                .await
                .get_session("own-toolset")
                .ok()
                .flatten();
            if row.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let options = session_runtime_options_from_config(&row.expect("stored row").config_json);
        assert_eq!(options.own_toolset.as_deref(), Some("orchestrator"));
    }

    #[test]
    fn trust_written_by_another_process_is_seen() {
        let scratch = tempfile::tempdir().expect("scratch");
        let root = scratch.path().canonicalize().expect("canonical");
        let root = root.to_str().expect("utf-8 path");
        let mut state = crate::scratch_state::scratch_daemon();
        state.workspace_trust_store_path = scratch.path().join("workspace-trust.json");
        assert_eq!(
            state.workspace_trust_for(root),
            rightkit_agent_policy::WorkspaceTrust::Untrusted
        );
        let mut store = WorkspaceTrustStore::default();
        store.projects.insert(
            crate::api::workspace_trust_key(root),
            crate::api_stores::WorkspaceTrustRecord {
                trust: "trusted".to_string(),
                approved_by: Some("user".to_string()),
                updated_at: String::new(),
            },
        );
        std::fs::write(
            &state.workspace_trust_store_path,
            serde_json::to_string(&store).expect("json"),
        )
        .expect("write store");
        assert_eq!(
            state.workspace_trust_for(root),
            rightkit_agent_policy::WorkspaceTrust::Trusted
        );
    }

    #[test]
    fn a_record_gone_or_a_broken_trust_file_takes_trust_away() {
        use rightkit_agent_policy::WorkspaceTrust::{Trusted, Untrusted};
        let scratch = tempfile::tempdir().expect("scratch");
        let root = scratch.path().canonicalize().expect("canonical");
        let root = root.to_str().expect("utf-8 path");
        let mut state = crate::scratch_state::scratch_daemon();
        state.workspace_trust_store_path = scratch.path().join("workspace-trust.json");
        let path = state.workspace_trust_store_path.clone();
        let key = crate::api::workspace_trust_key(root);
        let record = |approved_by: &str| crate::api_stores::WorkspaceTrustRecord {
            trust: "trusted".to_string(),
            approved_by: Some(approved_by.to_string()),
            updated_at: String::new(),
        };
        let write = |approved_by: &str| {
            let mut store = WorkspaceTrustStore::default();
            store.projects.insert(key.clone(), record(approved_by));
            std::fs::write(&path, serde_json::to_string(&store).expect("json")).expect("write");
        };
        for gone in [None, Some(r#"{"projects":{}}"#), Some("{broken")] {
            write("user");
            assert_eq!(state.workspace_trust_for(root), Trusted);
            match gone {
                Some(text) => std::fs::write(&path, text).expect("write"),
                None => std::fs::remove_file(&path).expect("remove"),
            }
            assert_eq!(state.workspace_trust_for(root), Untrusted, "{gone:?}");
        }
        // A record in the file cannot pass for this run's grant and so outlive a revoke.
        write("--trust-workspace");
        assert_eq!(state.workspace_trust_for(root), Trusted);
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(state.workspace_trust_for(root), Untrusted);
        // The run's own grant is never in the file and stays.
        lock_recover(&state.workspace_trust_store, "test.trust")
            .projects
            .insert(key.clone(), record("--trust-workspace"));
        assert_eq!(state.workspace_trust_for(root), Trusted);
    }
}

mod isolation_refusal_tests {
    use super::*;

    fn git(folder: &std::path::Path, args: &[&str]) {
        let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let done = rightkit_child_process::command_std("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", nowhere)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(folder)
            .status()
            .expect("git runs");
        assert!(done.success(), "git {args:?}");
    }

    fn bypass_session(state: &DaemonState, id: &str, workspace: &str) -> Arc<LiveSession> {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        state.create_session_with_options(
            id,
            None,
            workspace,
            id,
            None,
            SessionRuntimeOptions {
                permission_mode: Some(rightkit_agent_policy::PermissionMode::Bypass),
                ..SessionRuntimeOptions::default()
            },
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_repository_git_can_make_no_worktree_of_is_refused_not_run_in_place() {
        let state = crate::scratch_state::scratch_daemon();
        let folder = tempfile::tempdir().expect("folder");
        let repo = folder.path().join("repo");
        std::fs::create_dir(&repo).expect("repo");
        // Its data lies elsewhere, so the sandboxed `git worktree add` is refused.
        let data = folder.path().join("data");
        let separate = format!("--separate-git-dir={}", data.display());
        git(&repo, &["init", "--quiet", &separate]);
        git(
            &repo,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        let workspace = repo.to_string_lossy().into_owned();
        let live = bypass_session(&state, "refused-isolation", &workspace);
        assert!(live.msg_tx.is_none());
        assert_ne!(live.workspace_root, workspace);
        assert!(live.no_engine_reply().starts_with("Session refused"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_that_can_have_no_worktree_runs_in_place() {
        let state = crate::scratch_state::scratch_daemon();
        let plain = tempfile::tempdir().expect("plain folder");
        let unborn = tempfile::tempdir().expect("repository without a commit");
        git(unborn.path(), &["init", "--quiet"]);
        for (id, folder) in [("in-place-plain", &plain), ("in-place-unborn", &unborn)] {
            let workspace = folder.path().to_string_lossy().into_owned();
            let live = bypass_session(&state, id, &workspace);
            assert_eq!(live.workspace_root, workspace, "{id}");
            assert!(live.isolation_refusal.is_none(), "{id}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_session_switches_to_bypass_only_where_it_could_have_started_in_it() {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        use rightkit_agent_policy::PermissionMode;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        let state = crate::scratch_state::scratch_daemon();
        let plain = tempfile::tempdir().expect("plain folder");
        let repo = tempfile::tempdir().expect("repository");
        git(repo.path(), &["init", "--quiet"]);
        git(
            repo.path(),
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        let trusted = |folder: &tempfile::TempDir| {
            let workspace = folder.path().to_string_lossy().into_owned();
            let record = crate::api_stores::WorkspaceTrustRecord {
                trust: "trusted".to_string(),
                // The other in-memory records are dropped at the next read of the trust file.
                approved_by: Some("--trust-workspace".to_string()),
                updated_at: rightkit_agent_engine_protocol::now_iso(),
            };
            let key = crate::api::workspace_trust_key(&workspace);
            crate::api::lock_recover(&state.workspace_trust_store, "state.workspace_trust_store")
                .projects
                .insert(key, record);
            workspace
        };
        let (plain, repo) = (trusted(&plain), trusted(&repo));
        let switch = |live: &Arc<LiveSession>| {
            crate::api_permissions::apply_live_permission_mode(
                &rightkit_agent_server_commands::composition::access_ctx(&state),
                live,
                PermissionMode::Bypass,
                false,
            )
        };

        let in_folder = state.create_session("switch-in-repo", None, &repo, "in repo", None);
        let refusal = switch(&in_folder).expect_err("it works in the folder itself");
        assert!(refusal.contains("worktree of its own"), "{refusal}");
        let tx = in_folder.permission_mode_tx.as_ref().expect("mode channel");
        assert_ne!(*tx.borrow(), PermissionMode::Bypass);

        let in_plain = state.create_session("switch-plain", None, &plain, "plain", None);
        assert_eq!(switch(&in_plain), Ok(()));

        let isolated = bypass_session(&state, "switch-isolated", &repo);
        assert_ne!(isolated.workspace_root, repo);
        let tx = isolated.permission_mode_tx.as_ref().expect("mode channel");
        tx.send_replace(PermissionMode::Ask);
        assert_eq!(switch(&isolated), Ok(()));
        assert_eq!(*tx.borrow(), PermissionMode::Bypass);
    }
}

#[cfg(test)]
mod session_row_permission_mode_tests {
    use crate::api_permissions::parse_requested_permission_mode;
    use rightkit_agent_policy::PermissionMode;

    #[tokio::test]
    async fn a_session_row_carries_the_live_mode_in_the_spelling_the_route_accepts() {
        let _ = rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
        let state = crate::scratch_state::scratch_daemon();
        let workspace = std::env::temp_dir().to_string_lossy().to_string();
        let live = state.create_session("row-permission-mode", None, &workspace, "mode", None);
        let tx = live
            .permission_mode_tx
            .as_ref()
            .expect("a live session has a mode channel");
        for mode in [
            PermissionMode::Plan,
            PermissionMode::Ask,
            PermissionMode::AcceptEdits,
            PermissionMode::AutoSafe,
            PermissionMode::Bypass,
        ] {
            tx.send_replace(mode);
            let row = rightkit_agent_server_session_routes::api::session_row(&live);
            let wire = row["permissionMode"]
                .as_str()
                .expect("the session row carries permissionMode");
            assert_eq!(wire, mode.wire_name());
            assert_eq!(
                rightkit_agent_policy::parse_permission_mode_strict(wire),
                Some(mode)
            );
            assert_eq!(parse_requested_permission_mode(wire), Some(mode));
        }
    }

    #[test]
    fn the_session_row_contract_lists_the_permission_mode() {
        let schemas = crate::api::session_openapi_components();
        let property = &schemas["SessionRow"]["properties"]["permissionMode"];
        let spellings: Vec<&str> = property["enum"]
            .as_array()
            .expect("permissionMode lists its spellings")
            .iter()
            .filter_map(|value| value.as_str())
            .collect();
        for mode in [
            PermissionMode::Plan,
            PermissionMode::Ask,
            PermissionMode::AcceptEdits,
            PermissionMode::AutoSafe,
            PermissionMode::Bypass,
        ] {
            assert!(spellings.contains(&mode.wire_name()), "{mode:?}");
        }
    }
}
