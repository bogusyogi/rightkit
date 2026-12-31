use super::*;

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
pub use api_state_impl_05::*;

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

#[cfg(test)]
mod resume_worktree_tests {
    use super::*;
    use crate::scratch_state::install_profile;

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
}
