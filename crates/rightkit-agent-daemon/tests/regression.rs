//! Behavioral regression tests for `rightkit-agent-daemon`.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use rightkit_agent_daemon::http_client::{
    daemon_client, daemon_client_probe, daemon_client_with, endpoint_client,
    endpoint_client_following, host_of, is_success, pinned_client, public_client, user_agent,
    DAEMON_CALL_TIMEOUT, DEFAULT_TIMEOUT, DEFAULT_USER_AGENT,
};
use rightkit_agent_daemon::lifecycle::{
    parse_lifecycle_command, BackendOutcome, LaunchMode, LifecycleAuthority, LifecycleBackend,
    LifecycleCommand, LifecycleState, LifecycleSurface, ProcessEntry, ScheduleCommand,
};
use rightkit_agent_daemon::{
    enforce_trusted_source_authority, lower_source_trust, set_source_trust_header,
    source_trust_header, DaemonSettingsStore, LiveTurnHandle, DEFAULT_SOURCE_TRUST_HEADER,
};
use rightkit_agent_engine_protocol::ContentTrust;

#[test]
fn authority_allows_absent_header_and_rejects_untrusted_spellings() {
    assert_eq!(source_trust_header(), DEFAULT_SOURCE_TRUST_HEADER);
    // An invalid HTTP header name is rejected without mutating the process-wide OnceLock.
    assert!(!set_source_trust_header("bad header\r\n"));

    let empty = HeaderMap::new();
    assert_eq!(lower_source_trust(&empty), Ok(None));
    assert_eq!(enforce_trusted_source_authority(&empty), Ok(()));

    for value in [
        "remote-agent-untrusted",
        "Remote_Agent Untrusted",
        "UNTRUSTED",
        "  remote_agent-untrusted  ",
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(DEFAULT_SOURCE_TRUST_HEADER),
            HeaderValue::from_str(value).expect("valid ascii header"),
        );
        assert_eq!(
            lower_source_trust(&headers),
            Ok(Some(ContentTrust::RemoteAgentUntrusted)),
            "expected RemoteAgentUntrusted for {value:?}"
        );
        assert_eq!(
            enforce_trusted_source_authority(&headers),
            Err(StatusCode::FORBIDDEN),
            "expected FORBIDDEN for {value:?}"
        );
    }

    for value in ["tool-untrusted", "Tool_Untrusted", "tool untrusted"] {
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(DEFAULT_SOURCE_TRUST_HEADER),
            HeaderValue::from_str(value).expect("valid ascii header"),
        );
        assert_eq!(
            lower_source_trust(&headers),
            Ok(Some(ContentTrust::ToolUntrusted))
        );
        assert_eq!(
            enforce_trusted_source_authority(&headers),
            Err(StatusCode::FORBIDDEN)
        );
    }

    // Unknown trust label is treated as no downgrade (trusted).
    let mut unknown = HeaderMap::new();
    unknown.insert(
        HeaderName::from_static(DEFAULT_SOURCE_TRUST_HEADER),
        HeaderValue::from_static("workspace-trusted"),
    );
    assert_eq!(lower_source_trust(&unknown), Ok(None));
    assert_eq!(enforce_trusted_source_authority(&unknown), Ok(()));

    // Non-ASCII header value fails closed with BAD_REQUEST.
    let mut bad_bytes = HeaderMap::new();
    bad_bytes.insert(
        HeaderName::from_static(DEFAULT_SOURCE_TRUST_HEADER),
        HeaderValue::from_bytes(&[0xFF, 0xFE]).expect("opaque header bytes"),
    );
    assert_eq!(lower_source_trust(&bad_bytes), Err(StatusCode::BAD_REQUEST));
    assert_eq!(
        enforce_trusted_source_authority(&bad_bytes),
        Err(StatusCode::BAD_REQUEST)
    );
}

#[test]
fn live_turn_handle_generation_fence_prevents_stale_guard_clearing_active() {
    let handle = LiveTurnHandle::default();
    assert!(!handle.is_active());
    assert_eq!(handle.current_generation(), 0);

    let first = handle.begin();
    assert!(handle.is_active());
    assert_eq!(handle.current_generation(), 1);
    assert_eq!(first.generation(), 1);
    assert!(first.is_current());

    let second = handle.begin();
    assert!(handle.is_active());
    assert_eq!(handle.current_generation(), 2);
    assert!(!first.is_current());
    assert!(second.is_current());

    // Dropping the superseded guard must NOT mark the handle idle.
    drop(first);
    assert!(handle.is_active());
    assert!(second.is_current());

    // Dropping the current guard marks the handle idle while preserving generation monotonicity.
    drop(second);
    assert!(!handle.is_active());
    assert_eq!(handle.current_generation(), 2);
}

#[test]
fn parse_lifecycle_command_covers_all_verbs_aliases_and_rejections() {
    assert_eq!(
        parse_lifecycle_command(&["start"]),
        Ok(LifecycleCommand::Start {
            mode: LaunchMode::Background
        })
    );
    assert_eq!(
        parse_lifecycle_command(&["start", "--foreground"]),
        Ok(LifecycleCommand::Start {
            mode: LaunchMode::Foreground
        })
    );
    assert_eq!(
        parse_lifecycle_command(&["start", "--no-detach", "-d"]),
        Ok(LifecycleCommand::Start {
            mode: LaunchMode::Background
        })
    );
    assert!(parse_lifecycle_command(&["start", "--bogus"]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["attach", "cli-1"]),
        Ok(LifecycleCommand::Attach {
            client_id: "cli-1".into()
        })
    );
    assert!(parse_lifecycle_command(&["attach"]).is_err());
    assert!(parse_lifecycle_command(&["attach", "   "]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["detach"]),
        Ok(LifecycleCommand::Detach { client_id: None })
    );
    assert_eq!(
        parse_lifecycle_command(&["detach", "cli-1"]),
        Ok(LifecycleCommand::Detach {
            client_id: Some("cli-1".into())
        })
    );
    assert!(parse_lifecycle_command(&["detach", "a", "b"]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["stop"]),
        Ok(LifecycleCommand::Stop { force: false })
    );
    assert_eq!(
        parse_lifecycle_command(&["shutdown", "-f"]),
        Ok(LifecycleCommand::Stop { force: true })
    );
    assert!(parse_lifecycle_command(&["stop", "--unknown"]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["restart"]),
        Ok(LifecycleCommand::Restart)
    );
    assert!(parse_lifecycle_command(&["restart", "extra"]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["update", "/tmp/pkg.tar"]),
        Ok(LifecycleCommand::Update {
            artifact: "/tmp/pkg.tar".into()
        })
    );
    assert!(parse_lifecycle_command(&["update"]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["schedule"]),
        Ok(LifecycleCommand::Schedule(ScheduleCommand::List {
            include_inactive: false
        }))
    );
    assert_eq!(
        parse_lifecycle_command(&["cron", "list", "--all"]),
        Ok(LifecycleCommand::Schedule(ScheduleCommand::List {
            include_inactive: true
        }))
    );
    assert_eq!(
        parse_lifecycle_command(&[
            "schedule", "add", "sess-1", "*/5", "*", "*", "*", "*", "--", "run", "checks"
        ]),
        Ok(LifecycleCommand::Schedule(ScheduleCommand::Add {
            session_id: "sess-1".into(),
            schedule: "*/5 * * * *".into(),
            prompt: "run checks".into(),
        }))
    );
    assert!(parse_lifecycle_command(&["schedule", "add", "sess-1", "* * * * *"]).is_err());
    assert!(parse_lifecycle_command(&["schedule", "add", "sess-1", "--", "prompt"]).is_err());
    assert!(parse_lifecycle_command(&["schedule", "add", "sess-1", "5m", "--", "   "]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["schedule", "cancel", "job-9"]),
        Ok(LifecycleCommand::Schedule(ScheduleCommand::Cancel {
            job_id: "job-9".into()
        }))
    );
    assert_eq!(
        parse_lifecycle_command(&["cron", "remove", "job-9"]),
        Ok(LifecycleCommand::Schedule(ScheduleCommand::Cancel {
            job_id: "job-9".into()
        }))
    );
    assert!(parse_lifecycle_command(&["schedule", "delete", ""]).is_err());

    assert_eq!(
        parse_lifecycle_command(&["ps", "--reap", "-f"]),
        Ok(LifecycleCommand::ProcessList {
            reap: true,
            force: true
        })
    );
    assert_eq!(
        parse_lifecycle_command(&["processes", "reap"]),
        Ok(LifecycleCommand::ProcessList {
            reap: true,
            force: false
        })
    );
    assert!(parse_lifecycle_command(&[]).is_err());
    assert!(parse_lifecycle_command(&["unknown"]).is_err());
}

struct RecordingBackend {
    calls: Arc<StdMutex<Vec<String>>>,
}

impl RecordingBackend {
    fn new(calls: Arc<StdMutex<Vec<String>>>) -> Self {
        Self { calls }
    }

    fn record(&mut self, name: &str) {
        self.calls.lock().unwrap().push(name.to_string());
    }
}

#[async_trait]
impl LifecycleBackend for RecordingBackend {
    async fn start(&mut self, mode: LaunchMode) -> Result<BackendOutcome, String> {
        self.record(&format!("start:{mode:?}"));
        Ok(BackendOutcome {
            detail: "started".into(),
            generation: None,
            processes: Vec::new(),
            endpoint: Some(("http://127.0.0.1:4123".into(), "tok-1".into())),
        })
    }

    async fn attach(&mut self, client_id: &str) -> Result<BackendOutcome, String> {
        self.record(&format!("attach:{client_id}"));
        Ok(BackendOutcome {
            detail: "attached".into(),
            ..BackendOutcome::default()
        })
    }

    async fn detach(&mut self, client_id: Option<&str>) -> Result<BackendOutcome, String> {
        self.record(&format!("detach:{client_id:?}"));
        Ok(BackendOutcome {
            detail: "detached".into(),
            ..BackendOutcome::default()
        })
    }

    async fn stop(&mut self, force: bool) -> Result<BackendOutcome, String> {
        self.record(&format!("stop:{force}"));
        Ok(BackendOutcome {
            detail: "stopped".into(),
            ..BackendOutcome::default()
        })
    }

    async fn restart(&mut self) -> Result<BackendOutcome, String> {
        self.record("restart");
        Ok(BackendOutcome {
            detail: "restarted".into(),
            generation: Some(10),
            ..BackendOutcome::default()
        })
    }

    async fn update(&mut self, artifact: &str) -> Result<BackendOutcome, String> {
        self.record(&format!("update:{artifact}"));
        Ok(BackendOutcome {
            detail: "updated".into(),
            ..BackendOutcome::default()
        })
    }

    async fn schedule_list(&mut self, include_inactive: bool) -> Result<BackendOutcome, String> {
        self.record(&format!("schedule_list:{include_inactive}"));
        Ok(BackendOutcome {
            detail: "listed".into(),
            ..BackendOutcome::default()
        })
    }

    async fn schedule_add(
        &mut self,
        session_id: &str,
        schedule: &str,
        prompt: &str,
    ) -> Result<BackendOutcome, String> {
        self.record(&format!("schedule_add:{session_id}:{schedule}:{prompt}"));
        Ok(BackendOutcome {
            detail: "added".into(),
            ..BackendOutcome::default()
        })
    }

    async fn schedule_cancel(&mut self, job_id: &str) -> Result<BackendOutcome, String> {
        self.record(&format!("schedule_cancel:{job_id}"));
        Ok(BackendOutcome {
            detail: "cancelled".into(),
            ..BackendOutcome::default()
        })
    }

    async fn process_list(&mut self, reap: bool, force: bool) -> Result<BackendOutcome, String> {
        self.record(&format!("process_list:{reap}:{force}"));
        Ok(BackendOutcome {
            detail: "ok".into(),
            processes: vec![ProcessEntry {
                pid: 42,
                role: "daemon".into(),
                state: "running".into(),
                owned: true,
            }],
            ..BackendOutcome::default()
        })
    }
}

#[tokio::test]
async fn lifecycle_authority_enforces_state_machine_idempotency_and_shared_clones() {
    let calls = Arc::new(StdMutex::new(Vec::new()));
    let authority = LifecycleAuthority::new(RecordingBackend::new(calls.clone()));
    let clone = authority.clone();

    // Stop from Stopped is NEVER short-circuited: a fresh CLI may need to stop an external daemon.
    let stop_cold = authority
        .execute_cli(LifecycleCommand::Stop { force: false })
        .await
        .expect("cold stop delegates to backend");
    assert_eq!(stop_cold.snapshot.state, LifecycleState::Stopped);
    assert_eq!(*calls.lock().unwrap(), vec!["stop:false".to_string()]);

    // Attach and Schedule must fail before the daemon is running.
    assert!(authority
        .execute_tui(LifecycleCommand::Attach {
            client_id: "tui-1".into()
        })
        .await
        .is_err());
    assert!(authority
        .execute_desktop(LifecycleCommand::Schedule(ScheduleCommand::List {
            include_inactive: false
        }))
        .await
        .is_err());

    // Start transitions Stopped -> Running, bumps generation, and propagates endpoint.
    let started = authority
        .execute_cli(LifecycleCommand::Start {
            mode: LaunchMode::Background,
        })
        .await
        .expect("start succeeds");
    assert_eq!(started.surface, LifecycleSurface::Cli);
    assert_eq!(started.snapshot.state, LifecycleState::Running);
    assert_eq!(started.snapshot.generation, 1);
    assert_eq!(
        started.endpoint,
        Some(("http://127.0.0.1:4123".into(), "tok-1".into()))
    );

    // Cloned handle observes the same running state and short-circuits a duplicate start.
    let dup_start = clone
        .execute_extension(LifecycleCommand::Start {
            mode: LaunchMode::Background,
        })
        .await
        .expect("idempotent start succeeds");
    assert_eq!(dup_start.surface, LifecycleSurface::Extension);
    assert_eq!(dup_start.detail, "daemon already running");
    assert_eq!(dup_start.endpoint, None);
    assert_eq!(dup_start.snapshot.generation, 1);

    // Attach deduplicates clients; Detach removes one or clears all.
    assert!(authority
        .execute_tui(LifecycleCommand::Attach {
            client_id: "   ".into()
        })
        .await
        .is_err());
    let attached = authority
        .execute_tui(LifecycleCommand::Attach {
            client_id: "c1".into(),
        })
        .await
        .expect("attach c1");
    assert_eq!(attached.snapshot.attached_clients, vec!["c1"]);
    let attached_dup = authority
        .execute_tui(LifecycleCommand::Attach {
            client_id: "c1".into(),
        })
        .await
        .expect("attach c1 again");
    assert_eq!(attached_dup.snapshot.attached_clients, vec!["c1"]);
    authority
        .execute_desktop(LifecycleCommand::Attach {
            client_id: "c2".into(),
        })
        .await
        .expect("attach c2");

    let detached_one = authority
        .execute_cli(LifecycleCommand::Detach {
            client_id: Some("c1".into()),
        })
        .await
        .expect("detach c1");
    assert_eq!(detached_one.snapshot.attached_clients, vec!["c2"]);

    let detached_all = authority
        .execute_cli(LifecycleCommand::Detach { client_id: None })
        .await
        .expect("detach all");
    assert!(detached_all.snapshot.attached_clients.is_empty());

    // Schedule validation rejects blank fields even while running.
    assert!(authority
        .execute_cli(LifecycleCommand::Schedule(ScheduleCommand::Add {
            session_id: "".into(),
            schedule: "5m".into(),
            prompt: "hi".into(),
        }))
        .await
        .is_err());
    assert!(authority
        .execute_cli(LifecycleCommand::Schedule(ScheduleCommand::Cancel {
            job_id: "  ".into(),
        }))
        .await
        .is_err());

    // Restart honors backend-supplied generation.
    let restarted = authority
        .execute_cli(LifecycleCommand::Restart)
        .await
        .expect("restart");
    assert_eq!(restarted.snapshot.generation, 10);
    assert_eq!(restarted.snapshot.state, LifecycleState::Running);

    // ProcessList propagates process rows without altering state.
    let ps = authority
        .execute_cli(LifecycleCommand::ProcessList {
            reap: false,
            force: false,
        })
        .await
        .expect("ps");
    assert_eq!(ps.processes.len(), 1);
    assert_eq!(ps.processes[0].pid, 42);
    assert_eq!(ps.snapshot.state, LifecycleState::Running);
}

#[tokio::test]
async fn lifecycle_authority_marks_failed_only_on_process_state_errors() {
    struct FailingBackend {
        fail_start: bool,
        fail_ps: bool,
    }

    #[async_trait]
    impl LifecycleBackend for FailingBackend {
        async fn start(&mut self, _mode: LaunchMode) -> Result<BackendOutcome, String> {
            if self.fail_start {
                Err("launch boom".into())
            } else {
                Ok(BackendOutcome::default())
            }
        }
        async fn attach(&mut self, _client_id: &str) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn detach(&mut self, _client_id: Option<&str>) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn stop(&mut self, _force: bool) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn restart(&mut self) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn update(&mut self, _artifact: &str) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn schedule_list(
            &mut self,
            _include_inactive: bool,
        ) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn schedule_add(
            &mut self,
            _session_id: &str,
            _schedule: &str,
            _prompt: &str,
        ) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn schedule_cancel(&mut self, _job_id: &str) -> Result<BackendOutcome, String> {
            Ok(BackendOutcome::default())
        }
        async fn process_list(
            &mut self,
            _reap: bool,
            _force: bool,
        ) -> Result<BackendOutcome, String> {
            if self.fail_ps {
                Err("ps transient error".into())
            } else {
                Ok(BackendOutcome::default())
            }
        }
    }

    // State-changing command failure transitions snapshot to Failed.
    let failing_start = LifecycleAuthority::new(FailingBackend {
        fail_start: true,
        fail_ps: false,
    });
    assert!(failing_start
        .execute_cli(LifecycleCommand::Start {
            mode: LaunchMode::Background
        })
        .await
        .is_err());
    assert_eq!(failing_start.snapshot().await.state, LifecycleState::Failed);

    // Non-state-changing command failure keeps Running state intact.
    let failing_ps = LifecycleAuthority::new(FailingBackend {
        fail_start: false,
        fail_ps: true,
    });
    failing_ps
        .execute_cli(LifecycleCommand::Start {
            mode: LaunchMode::Background,
        })
        .await
        .expect("start succeeds");
    assert!(failing_ps
        .execute_cli(LifecycleCommand::ProcessList {
            reap: false,
            force: false
        })
        .await
        .is_err());
    assert_eq!(failing_ps.snapshot().await.state, LifecycleState::Running);
}

#[test]
fn http_client_helpers_and_defaults_behave_as_specified() {
    assert_eq!(
        host_of("http://127.0.0.1:8080/health"),
        Some("127.0.0.1".into())
    );
    assert_eq!(
        host_of("https://api.example.com/v1"),
        Some("api.example.com".into())
    );
    assert_eq!(host_of("http://[::1]:9000/"), Some("[::1]".into()));
    assert_eq!(host_of("not a url"), None);
    assert_eq!(host_of(""), None);

    assert!(!is_success(199));
    assert!(is_success(200));
    assert!(is_success(204));
    assert!(is_success(299));
    assert!(!is_success(300));
    assert!(!is_success(404));
    assert!(!is_success(500));

    assert_eq!(user_agent(), DEFAULT_USER_AGENT);
    assert_eq!(DEFAULT_TIMEOUT, Duration::from_secs(60));
    assert_eq!(DAEMON_CALL_TIMEOUT, Duration::from_secs(600));

    assert!(daemon_client("http://127.0.0.1:4123").is_ok());
    assert!(daemon_client_with("http://127.0.0.1:4123", Duration::from_secs(5)).is_ok());
    assert!(daemon_client_probe(
        "http://127.0.0.1:4123",
        Duration::from_secs(1),
        Duration::from_secs(5)
    )
    .is_ok());
    assert!(endpoint_client("https://example.com", Duration::from_secs(5)).is_ok());
    assert!(endpoint_client_following("https://example.com", Duration::from_secs(5)).is_ok());
    assert!(public_client(Duration::from_secs(5)).is_ok());

    let loopback: std::net::SocketAddr = "127.0.0.1:8080".parse().unwrap();
    assert!(pinned_client(
        "http://127.0.0.1:8080",
        &[loopback],
        Duration::from_secs(1),
        Duration::from_secs(5)
    )
    .is_ok());
    assert!(pinned_client(
        "https://inference.local:8443",
        &[loopback],
        Duration::from_secs(1),
        Duration::from_secs(5)
    )
    .is_ok());

    let defaults = DaemonSettingsStore::default();
    assert_eq!(defaults.primary_orchestrator_model_id, "conductor");
    assert_eq!(defaults.max_retries_per_role, 2);
    assert_eq!(defaults.max_wall_clock_minutes, 10);
    assert_eq!(defaults.turn_max_wall_clock_minutes, 0);
    assert_eq!(defaults.max_iterations, 100);
    assert_eq!(defaults.max_workers, 4);
    assert!(defaults.goal_continuation_enabled);
    assert!(!defaults.keep_daemon_resident);
}
