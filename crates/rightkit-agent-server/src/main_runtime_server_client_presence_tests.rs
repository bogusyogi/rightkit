#[cfg(test)]
mod client_presence_reaper_tests {
    use crate::api::SharedStorage;
    use crate::main_runtime::{any_session_running, DaemonState};

    /// Before the fix, this call (from a plain, non-multi-thread async test)
    /// panicked because `any_session_running` called `blocking_lock()`
    /// synchronously inside an `async fn` with no `spawn_blocking` wrapper.
    #[tokio::test]
    async fn any_session_running_does_not_panic_under_current_thread_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let db_path = dir.join("presence.db");

        let storage =
            rightkit_agent_engine_storage::Storage::open(&db_path).expect("open fresh db");
        let shared = SharedStorage::new(storage);
        let state = DaemonState::new("test-token").with_storage(shared.clone());

        let live = state.create_session(
            "presence-session",
            None,
            dir.to_str().unwrap(),
            "Presence session",
            None,
        );
        assert_eq!(live.id, "presence-session");

        // Wait for the fire-and-forget initial persist (B-1 fix in
        // api_state_impl_04.rs) to land before flipping status.
        for _ in 0..50 {
            let exists = {
                let s = shared.lock().await;
                s.get_session("presence-session").ok().flatten().is_some()
            };
            if exists {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        {
            let s = shared.lock().await;
            s.update_session_status("presence-session", "running", "2026-07-04T00:00:00Z")
                .expect("status update should succeed");
        }

        // A live turn handle, rather than a potentially stale database row,
        // is the authoritative in-flight signal.
        let turn_guard = live.live_turn_handle.begin();
        let running = any_session_running(&state).await;
        assert!(running, "an active live turn must be detected as in-flight");
        drop(turn_guard);

        // A crash-stranded `running` projection must not pin the daemon. The
        // next probe repairs it to idle after the live guard is gone.
        assert!(!any_session_running(&state).await);
        let repaired_status = {
            let s = shared.lock().await;
            s.get_session("presence-session")
                .expect("read repaired session")
                .expect("persisted session")
                .status
        };
        assert_eq!(repaired_status, "idle");
    }

    #[tokio::test]
    async fn any_session_running_false_when_no_sessions_running() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let db_path = dir.join("presence.db");

        let storage =
            rightkit_agent_engine_storage::Storage::open(&db_path).expect("open fresh db");
        let shared = SharedStorage::new(storage);
        let state = DaemonState::new("test-token").with_storage(shared.clone());

        let live = state.create_session(
            "idle-session",
            None,
            dir.to_str().unwrap(),
            "Idle session",
            None,
        );
        assert_eq!(live.id, "idle-session");

        for _ in 0..50 {
            let exists = {
                let s = shared.lock().await;
                s.get_session("idle-session").ok().flatten().is_some()
            };
            if exists {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let running = any_session_running(&state).await;
        assert!(
            !running,
            "a freshly created ('idle') session must not read as in-flight"
        );
    }

    #[tokio::test]
    async fn any_session_running_false_with_no_storage_and_no_live_sessions() {
        let state = DaemonState::new("test-token");
        assert!(!any_session_running(&state).await);
    }

    #[tokio::test]
    async fn active_turn_is_authoritative_without_storage() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let state = DaemonState::new("test-token");
        let live = state.create_session(
            "active-no-storage",
            None,
            dir.to_str().unwrap(),
            "Active session",
            None,
        );

        assert!(!any_session_running(&state).await);
        let turn_guard = live.live_turn_handle.begin();
        assert!(any_session_running(&state).await);
        drop(turn_guard);
        assert!(!any_session_running(&state).await);
    }

    /// Lane-5 keep-alive: with `keep_daemon_resident` set, the reaper must
    /// skip its self-exit decision even after every client has detached.
    /// Without the flag and no live session, the owner's exit rule reports
    /// "shut down" once the linger window has elapsed.
    #[test]
    fn exit_rule_reports_shutdown_after_the_last_client_detaches_and_the_linger_elapses() {
        let state = DaemonState::new("test-token");
        let start = std::time::Instant::now();
        let grant = state
            .presence
            .attach("cli", 1, None, start)
            .expect("attach");
        assert!(state.presence.detach(&grant.client_id, start));
        let linger = std::time::Duration::from_secs(state.presence.config().linger_seconds);

        assert!(!state.presence.should_shut_down(start, false));
        assert!(state.presence.should_shut_down(start + linger, false));
        assert!(!state.presence.should_shut_down(start + linger, true));
    }

    // Unix only: the workspace trust store sits under the OS home, which only `HOME` can move; on
    // Windows this test would write the real user profile.
    #[cfg(unix)]
    #[tokio::test]
    async fn scheduler_helper_returns_true_when_unpaused_schedule_has_future_occurrence() {
        // Share the lock with the other tests that change the process environment.
        let _env_guard = crate::test_support::process_env_lock();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let prev_home = std::env::var_os("HOME");
        let trust_store_var = rightkit_agent_config::env_name("WORKSPACE_TRUST_STORE");
        let prev_trust_store = std::env::var_os(&trust_store_var);
        std::env::set_var("HOME", &dir);
        std::env::set_var(&trust_store_var, dir.join("workspace-trust.json"));

        let db_path = dir.join("presence.db");
        let storage =
            rightkit_agent_engine_storage::Storage::open(&db_path).expect("open fresh db");
        let shared = SharedStorage::new(storage);
        let mut state = DaemonState::new("test-token").with_storage(shared.clone());
        state.licensed_features = std::sync::Arc::new(std::sync::Mutex::new({
            let mut s = std::collections::HashSet::new();
            s.insert("schedules".to_string());
            s
        }));

        // Persist a schedule file in the workspace's state folder. The helper walks session
        // workspaces, so a session is created for it.
        let workspace = dir.join("ws");
        let state_folder = workspace.join(rightkit_agent_config::state_dir_name());
        std::fs::create_dir_all(&state_folder).unwrap();
        let schedule = |paused: bool| {
            serde_json::json!({
                "future": {
                    "id": "future",
                    "cron_expr": "* * * * *",
                    "time_zone": "UTC",
                    "paused": paused,
                    "prompt": "ping",
                    "mode": "agent",
                }
            })
            .to_string()
        };
        std::fs::write(state_folder.join("schedules.json"), schedule(false)).unwrap();

        let live = state.create_session(
            "sched-session",
            None,
            workspace.to_str().unwrap(),
            "Sched session",
            None,
        );
        assert_eq!(live.id, "sched-session");

        // A checked-in schedule in an untrusted workspace must not keep the daemon resident.
        assert!(!crate::scheduler::has_enabled_schedules_with_future_occurrence(&state));

        let trust_store =
            crate::api_stores::workspace_trust_store_file().expect("trust store path");
        std::fs::create_dir_all(trust_store.parent().unwrap()).unwrap();
        std::fs::write(
            &trust_store,
            serde_json::json!({"projects": {
                rightkit_agent_config::workspace_trust_key(&workspace.to_string_lossy()): {
                    "trust": "trusted", "approvedBy": "user", "updatedAt": "t"
                }
            }})
            .to_string(),
        )
        .unwrap();

        // Now the helper should find the future occurrence.
        let found = crate::scheduler::has_enabled_schedules_with_future_occurrence(&state);
        // A paused schedule returns false.
        std::fs::write(state_folder.join("schedules.json"), schedule(true)).unwrap();
        let found_paused = crate::scheduler::has_enabled_schedules_with_future_occurrence(&state);

        match prev_home {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
        match prev_trust_store {
            Some(value) => std::env::set_var(&trust_store_var, value),
            None => std::env::remove_var(&trust_store_var),
        }
        assert!(found);
        assert!(!found_paused);
    }
}
