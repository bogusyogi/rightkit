// Daemon status listing, process identity, health probing and stop dispatch.
// Included from main_runtime_daemon_status.rs.

#[test]
fn filter_hides_archived_without_all_and_other_workspaces_with_cwd() {
    // --all filter: archived/deleted excluded by default, all pass with --all
    let rows = vec![
        json!({"id": "a", "status": "running", "workspaceRoot": "/x"}),
        json!({"id": "b", "status": "archived", "workspaceRoot": "/x"}),
        json!({"id": "c", "status": "deleted", "workspaceRoot": "/x"}),
        json!({"id": "d", "status": "dormant", "workspaceRoot": "/x"}),
    ];
    let filtered = filter_agent_session_rows(rows.clone(), false, false);
    assert_eq!(
        filtered.len(),
        2,
        "without --all: archived/deleted excluded"
    );
    for r in &filtered {
        assert_ne!(r["status"], "archived");
        assert_ne!(r["status"], "deleted");
    }
    let filtered_all = filter_agent_session_rows(rows.clone(), true, false);
    assert_eq!(
        filtered_all.len(),
        4,
        "with --all: all statuses pass through"
    );

    // --cwd filter: only matching workspace passes
    let cwd = std::env::current_dir().unwrap();
    let cwd_str = cwd.display().to_string();
    let rows = vec![
        json!({"id": "in_cwd", "status": "running", "workspaceRoot": cwd_str}),
        json!({"id": "elsewhere", "status": "running", "workspaceRoot": "/nonexistent/other"}),
    ];
    let filtered_cwd = filter_agent_session_rows(rows.clone(), true, true);
    assert_eq!(
        filtered_cwd.len(),
        1,
        "with --cwd: only workspace-matching row"
    );
    assert_eq!(filtered_cwd[0]["id"], "in_cwd");

    let filtered_no_cwd = filter_agent_session_rows(rows, true, false);
    assert_eq!(filtered_no_cwd.len(), 2, "without --cwd: all rows pass");
}

#[test]
fn current_process_start_identity_roundtrips() {
    let pid = std::process::id();
    let identity = rightkit_child_process::AdoptedIdentity::capture(
        std::num::NonZeroU32::new(pid).expect("non-zero pid"),
    )
    .expect("read own process")
    .expect("current process exists");
    let started = identity
        .start_time()
        .expect("current process start time")
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_millis();
    assert!(process_matches_start(pid, started));
    assert!(!process_matches_start(pid, started.saturating_add(60_000)));
}

#[test]
fn repeated_health_probe_tolerates_one_transient_failure() {
    let mut delays = 0;
    let healthy = repeated_health_probe(|| false, || delays += 1, || true);
    assert!(healthy);
    assert_eq!(delays, 1);
}

#[test]
fn repeated_health_probe_requires_two_failures_to_reject() {
    let attempts = std::cell::Cell::new(0);
    let fail = || {
        attempts.set(attempts.get() + 1);
        false
    };
    assert!(!repeated_health_probe(fail, || {}, fail));
    assert_eq!(attempts.get(), 2);
}

/// DL-014: `{app} stop`'s dispatch (`daemon_stop`, wired above) must
/// route through the shared `authority()` singleton rather than an
/// independent stop path. There is no seam to intercept a private free
/// function's call graph directly, so this observes the effect only
/// `LifecycleAuthority::execute`'s `commit_success` can produce: a `Stop`
/// command always leaves the authority's own tracked state `Stopped` —
/// whether it took the idempotent "already stopped" short-circuit or ran the
/// real backend — and nothing else in this binary ever touches that private
/// state. `force: true` keeps this network-free/deterministic in an
/// environment with no discovery record, matching the real backend's
/// documented no-daemon short-circuit (`stop_daemon`'s "no daemon discovery
/// record; nothing to stop" branch).
#[tokio::test]
async fn cli_stop_dispatch_routes_through_lifecycle_authority() {
    let code = daemon_stop(true, None).await;
    assert_eq!(
        code, 0,
        "daemon_stop must report success with no daemon running"
    );
    let snapshot = crate::daemon::lifecycle_backend::authority()
        .snapshot()
        .await;
    assert_eq!(
        snapshot.state,
        rightkit_agent_daemon::lifecycle::LifecycleState::Stopped,
        "authority's own tracked state must be Stopped after daemon_stop's dispatch, \
         proving the CLI verb submitted its command through the shared authority \
         rather than an independent stop path"
    );
}
