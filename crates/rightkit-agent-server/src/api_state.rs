use super::*;
use rightkit_agent_orchestration::coding::supervision::{
    exit_worktree, unsaved_work, GitOutput, GitWorktreeExecutor, WorktreeExit,
};

pub use rightkit_agent_daemon::{DaemonSettingsStore, EngineConfig, LiveTurnHandle};
use rightkit_hooks::agent_hooks::registry::{finish_capped, read_capped};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
#[cfg(windows)]
use std::os::windows::process::ExitStatusExt;

#[path = "api_state_types.rs"]
mod api_state_types;
pub use api_state_types::*;
#[path = "api_state_subagents.rs"]
mod api_state_subagents;
pub use api_state_subagents::*;
#[path = "api_state_impl_01.rs"]
mod api_state_impl_01;
pub(crate) use api_state_impl_01::*;
#[path = "api_state_impl_02.rs"]
mod api_state_impl_02;
#[path = "api_state_impl_03.rs"]
mod api_state_impl_03;
#[path = "api_state_impl_04.rs"]
mod api_state_impl_04;
pub(crate) use api_state_impl_04::*;
#[path = "api_state_impl_05.rs"]
mod api_state_impl_05;
pub(crate) use api_state_impl_05::*;

#[cfg(test)]
mod route_match_tests {
    use super::*;

    #[test]
    fn a_route_matched_by_model_keeps_its_configured_id() {
        let mut config = rightkit_agent_config::HostConfig::default();
        config.provider_routes.insert(
            "anthropic".to_string(),
            rightkit_agent_config::ProviderRouteConfig {
                model: "claude-haiku-5-5".to_string(),
                ..Default::default()
            },
        );
        let (id, _) = matched_provider_route(&config, "claude-haiku-5-5", "Claude-Haiku-5-5")
            .expect("matched by model");
        assert_eq!(id, "anthropic");
        assert!(matched_provider_route(&config, "openai", "gpt-x").is_none());
    }
}

#[cfg(test)]
mod provider_key_tests {
    use super::*;

    const ENGINE_KEY: &str = "made-up-engine-key";

    fn engine(base_url: &str) -> EngineConfig {
        EngineConfig {
            api_key: ENGINE_KEY.to_string(),
            model_id: "some/model".to_string(),
            base_url: base_url.to_string(),
            fallback_models: Vec::new(),
        }
    }

    // Compared with `assert!`: a failure must not print a key.
    #[test]
    fn a_model_switch_does_not_send_the_engine_key_to_another_provider() {
        let engine = engine("https://openrouter.ai/api/v1");
        let route = crate::scratch_state::scratch_daemon().provider_route_for_model(
            &rightkit_agent_config::HostConfig::default(),
            "minimax/minimax-m3",
            &engine,
            None,
            None,
            false,
        );
        assert!(route.base_url == "https://api.minimax.io/v1");
        assert!(route.api_key != ENGINE_KEY);
    }

    #[test]
    fn the_engine_key_goes_only_to_the_engines_own_url() {
        let key_for = |base_url: &str| {
            DaemonState::unrouted_provider_endpoint("minimax", &engine(base_url), None).1
        };
        for own in [
            "https://api.minimax.io/v1",
            "https://API.MiniMax.io:443/v1/",
        ] {
            assert!(key_for(own) == ENGINE_KEY, "{own}");
        }
        for other in [
            "https://openrouter.ai/api/v1",
            "http://api.minimax.io/v1",
            "https://api.minimax.io:8443/v1",
            "https://api.minimax.io/other",
            "https://someone@api.minimax.io/v1",
            "https://api.minimax.io@other.example/v1",
            "",
        ] {
            assert!(key_for(other).is_empty(), "{other}");
        }
    }

    #[test]
    fn opencode_go_and_zen_share_the_engines_key_on_their_one_host() {
        for (provider, engines) in [
            ("opencode", "https://opencode.ai/zen/go/v1"),
            ("opencode-go", "https://opencode.ai/zen/v1"),
        ] {
            let key = DaemonState::unrouted_provider_endpoint(provider, &engine(engines), None).1;
            assert!(key == ENGINE_KEY, "{provider}");
            for other in ["https://opencode.ai/other", "https://openrouter.ai/api/v1"] {
                let key = DaemonState::unrouted_provider_endpoint(provider, &engine(other), None).1;
                assert!(key.is_empty(), "{provider} {other}");
            }
        }
    }

    #[test]
    fn a_saved_key_stays_with_its_own_provider() {
        let engine = engine("https://openrouter.ai/api/v1");
        let saved = || Some("made-up-saved-key".to_string());
        let (base_url, key) = DaemonState::unrouted_provider_endpoint("minimax", &engine, saved());
        assert!(base_url == "https://api.minimax.io/v1" && key == "made-up-saved-key");
        // No address of its own: the engine's address gets the engine's key.
        let (base_url, key) = DaemonState::unrouted_provider_endpoint("my-lab", &engine, saved());
        assert!(base_url == engine.base_url && key == ENGINE_KEY);
    }
}

#[cfg(test)]
mod resume_state_tests {
    use super::*;

    fn install_profile() {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let nothing = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let status = rightkit_child_process::command_std("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(["-c", "core.hooksPath=no-hooks"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_GLOBAL", nothing)
            .env("GIT_CONFIG_SYSTEM", nothing)
            .output()
            .expect("run git")
            .status;
        assert!(status.success(), "git {args:?}");
    }

    #[tokio::test]
    async fn a_resumed_session_goes_on_in_its_isolation_worktree() {
        install_profile();
        let scratch = tempfile::tempdir().expect("scratch");
        let root = rightkit_fs::canonicalize_plain(scratch.path()).expect("canonical");
        git(&root, &["init", "-q"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "initial"]);
        let id = "resume-in-worktree";
        let worktree = root
            .join(rightkit_agent_config::state_dir_name())
            .join("worktrees")
            .join(id);
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                worktree.to_str().expect("utf-8 path"),
            ],
        );
        assert_eq!(resumed_root(id, &root), worktree);
    }

    /// The folder a resumed Ask-mode session of `root` works in.
    fn resumed_root(id: &str, root: &std::path::Path) -> std::path::PathBuf {
        let live = crate::scratch_state::scratch_daemon().create_session_seeded_with_options(
            SessionIdentity {
                id,
                role: None,
                workspace_root: root.to_str().expect("utf-8 path"),
                title: "resumed",
                parent_session_id: None,
            },
            SessionSeed {
                seed: Some(Vec::new()),
                engine_seed: Some(Vec::new()),
                stored_task_graph: Vec::new(),
                stored_accepted_todos: None,
                high_water: 0,
                compaction_epoch: 0,
            },
            SessionRuntimeOptions {
                permission_mode: Some(rightkit_agent_policy::PermissionMode::Ask),
                ..SessionRuntimeOptions::default()
            },
        );
        std::path::PathBuf::from(&live.workspace_root)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_resume_does_not_follow_a_link_to_another_repositorys_worktree() {
        install_profile();
        let scratch = tempfile::tempdir().expect("scratch");
        let scratch = scratch.path().canonicalize().expect("canonical");
        let (root, other) = (scratch.join("workspace"), scratch.join("other"));
        for repository in [&root, &other] {
            std::fs::create_dir(repository).expect("repository folder");
            git(repository, &["init", "-q"]);
            git(
                repository,
                &["commit", "-q", "--allow-empty", "-m", "initial"],
            );
        }
        let foreign = scratch.join("foreign-worktree");
        git(
            &other,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                foreign.to_str().expect("utf-8 path"),
            ],
        );
        let id = "resume-through-link";
        let worktrees = root
            .join(rightkit_agent_config::state_dir_name())
            .join("worktrees");
        std::fs::create_dir_all(&worktrees).expect("worktrees folder");
        std::os::unix::fs::symlink(&foreign, worktrees.join(id)).expect("link");
        assert_eq!(resumed_root(id, &root), root);
    }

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
                axum::extract::State(state.clone()),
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
            &state,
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

/// The three ways an `ask_user` question of the daemon ends.
#[cfg(test)]
mod question_end_tests {
    use super::*;
    use rightkit_agent_coding_tools::UserQuestioner;
    use rightkit_agent_engine_core::conduit::ConduitReceive;

    type Pending = Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<serde_json::Value>>>>;

    fn questioner() -> (DaemonQuestioner, Pending) {
        let store = Pending::default();
        let questioner = DaemonQuestioner {
            session_id: "question-end".into(),
            conduit: Arc::new(Conduit::new(16)),
            store: store.clone(),
            sandbox_grant_prompts: Arc::default(),
        };
        (questioner, store)
    }

    fn one_question() -> serde_json::Value {
        serde_json::json!([{
            "question": "Which database?",
            "header": "Database",
            "options": [{ "label": "Postgres" }, { "label": "SQLite" }]
        }])
    }

    #[tokio::test]
    async fn an_answer_ends_the_question_and_is_announced() {
        let (questioner, store) = questioner();
        let mut events = questioner.conduit.subscribe();
        let asked = tokio::spawn(questioner.ask(one_question()));

        let ConduitReceive::Event(ProtocolEvent::UserQuestionAsked { question_id, .. }) =
            events.recv().await
        else {
            panic!("the question is published first");
        };
        let answer = serde_json::json!({ "0": "SQLite" });
        lock_recover(&store, "test.questions")
            .remove(&question_id)
            .expect("an open question can be answered")
            .send(answer.clone())
            .unwrap();

        assert_eq!(asked.await.unwrap(), Ok(answer));
        let ConduitReceive::Event(ProtocolEvent::UserQuestionAnswered {
            question_id: answered,
            ..
        }) = events.recv().await
        else {
            panic!("the answer is published");
        };
        assert_eq!(answered, question_id);
    }

    /// Cancelling a turn and closing a session both drop the open questions.
    #[tokio::test]
    async fn a_dropped_question_ends_as_cancelled() {
        let (questioner, store) = questioner();
        let mut events = questioner.conduit.subscribe();
        let asked = tokio::spawn(questioner.ask(one_question()));
        assert!(matches!(
            events.recv().await,
            ConduitReceive::Event(ProtocolEvent::UserQuestionAsked { .. })
        ));

        lock_recover(&store, "test.questions").clear();

        assert_eq!(
            asked.await.unwrap(),
            Err("question was cancelled".to_string())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_question_ends_after_thirty_minutes_and_is_no_longer_open() {
        let (questioner, store) = questioner();
        let started = tokio::time::Instant::now();

        let ended = questioner.ask(one_question()).await;

        assert_eq!(
            ended,
            Err("question timed out awaiting operator response".to_string())
        );
        assert_eq!(started.elapsed().as_secs() / 60, 30);
        assert!(lock_recover(&store, "test.questions").is_empty());
    }
}
