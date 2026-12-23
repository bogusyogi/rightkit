//! End-to-end: real example host and client processes over the current-user-only endpoint,
//! discovery through service.json, and the spawn claim and takeover paths between processes.

use rightkit_daemon::*;
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A child process whose stdout lines arrive on a channel. Killed when dropped.
struct Proc {
    child: Child,
    lines: Receiver<String>,
}

impl Proc {
    fn line(&self, secs: u64) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(secs))
            .unwrap_or_default()
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn example(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    exe.parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(file)
}

fn start_example(name: &str, args: &[&str]) -> Proc {
    let mut child = Command::new(example(name))
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("spawn {name} (build examples with cargo test): {e}"));
    let out = child.stdout.take().unwrap();
    let (tx, lines) = channel();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(l);
        }
    });
    Proc { child, lines }
}

/// A host for service `demo` under `root`, with `marker` as its scratch directory.
fn start_host(root: &Path, role: &str, rank: u8, marker: &Path) -> Proc {
    let rank = rank.to_string();
    start_example(
        "svc_host",
        &[s(root), "demo", role, rank.as_str(), s(marker)],
    )
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn setup() -> (tempfile::TempDir, Suite) {
    let d = tempfile::tempdir().unwrap();
    let suite = Suite::at(d.path().join("suite")).unwrap();
    (d, suite)
}

/// Polls an observable effect until it holds. Fails after 10 seconds.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn discovery_allowlist_and_unknown_apps() {
    let (d, suite) = setup();
    let a = start_host(suite.root(), "headless", 2, d.path());
    assert!(a.line(20).starts_with("READY"));

    let rec = read_record(&suite, "demo").expect("service.json published");
    assert_eq!((rec.role.as_str(), rec.rank), ("headless", 2));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode(&suite.service_dir("demo")),
            0o700,
            "service dir is owner-only"
        );
        assert_eq!(
            mode(Path::new(&rec.endpoint)),
            0o600,
            "socket is owner-only"
        );
    }

    let alpha = Client::connect(&suite, "demo", "alpha").unwrap();
    assert_eq!(
        alpha.call("echo", json!({"x": 1})).unwrap(),
        json!({"x": 1})
    );
    assert_eq!(alpha.call("whoami", json!({})).unwrap()["role"], "headless");
    assert!(alpha.hello()["methods"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m == "slow"));

    let beta = Client::connect(&suite, "demo", "beta").unwrap();
    assert_eq!(beta.call("echo", json!("ok")).unwrap(), json!("ok"));
    let denied = beta.call("whoami", json!({})).unwrap_err();
    assert_eq!(denied.code, ERROR_NOT_ALLOWED);
    assert!(!denied.retryable);
    let unlisted = alpha.call("secret", json!({})).unwrap_err();
    assert_eq!(
        unlisted.code, ERROR_NOT_ALLOWED,
        "a method nobody listed is never callable"
    );
    assert_eq!(
        beta.call("ping", json!({})).unwrap()["pong"],
        true,
        "ping is always allowed"
    );

    let gamma = Client::connect(&suite, "demo", "gamma")
        .err()
        .expect("unknown app rejected at hello");
    assert_eq!(gamma.code, ERROR_NOT_ALLOWED);
}

#[test]
fn client_disconnect_is_seen_mid_request() {
    let (d, suite) = setup();
    let h = start_host(suite.root(), "headless", 2, d.path());
    assert!(h.line(20).starts_with("READY"));
    let client = Arc::new(Client::connect(&suite, "demo", "alpha").unwrap());
    let in_flight = Arc::new(AtomicBool::new(false));
    let (c2, flag) = (client.clone(), in_flight.clone());
    let t = std::thread::spawn(move || {
        c2.call_events_until("slow", json!({"ms": 20000}), None, &mut |_| {
            flag.store(true, Ordering::SeqCst)
        })
    });
    // The first step proves the handler is running before the client goes away.
    wait_until("the first step of the slow call", || {
        in_flight.load(Ordering::SeqCst)
    });
    client.abort();
    let err = t.join().unwrap().unwrap_err();
    assert_eq!(err.code, ERROR_CONNECTION_CLOSED);
    assert!(err.retryable);
    let marker = d.path().join("cancelled");
    wait_until("the host to observe peer_closed()", || marker.exists());
}

#[test]
fn higher_rank_takes_over_with_a_retryable_handoff() {
    let (d, suite) = setup();
    let mut a = start_host(suite.root(), "headless", 2, d.path());
    assert!(a.line(20).starts_with("READY"));

    // An in-flight job on the incumbent, retried transparently across the handoff. The incumbent
    // looks for a takeover request once a second, so the job must outlast that look: it ends only
    // at the handoff.
    let steps = Arc::new(AtomicUsize::new(0));
    let (s2, counted) = (suite.clone(), steps.clone());
    let job = std::thread::spawn(move || {
        let mut events = 0;
        let r = Client::call_retrying(
            &s2,
            "demo",
            "alpha",
            "slow",
            json!({"ms": 5000}),
            RetryPolicy::default(),
            &mut |_| {
                events += 1;
                counted.fetch_add(1, Ordering::SeqCst);
            },
        );
        (r, events)
    });
    wait_until("the job to reach the incumbent", || {
        steps.load(Ordering::SeqCst) > 0
    });

    // Equal or lower rank cannot take the service.
    let mut c = start_host(suite.root(), "cutright", 3, d.path());
    assert_eq!(c.line(20), "HELD headless");
    assert_eq!(c.child.wait().unwrap().code(), Some(3));

    // A higher-ranked host takes over; the incumbent releases and exits.
    let b = start_host(suite.root(), "shell", 0, d.path());
    assert!(
        b.line(30).starts_with("READY"),
        "takeover host must come up"
    );
    assert_eq!(a.line(10), "RELEASED");
    assert!(a.child.wait().unwrap().success());
    assert!(
        read_takeover(&suite, "demo").is_none(),
        "requester removes takeover.json"
    );
    assert_eq!(read_record(&suite, "demo").unwrap().role, "shell");

    let (r, events) = job.join().unwrap();
    let r = r.expect("handoff error was retryable and the retry reached the new host");
    assert_eq!(r["role"], "shell", "the job completed on the new host");
    assert!(events > 0);
}

#[test]
fn stale_record_from_a_killed_host_is_replaced() {
    let (d, suite) = setup();
    let mut a = start_host(suite.root(), "headless", 2, d.path());
    assert!(a.line(20).starts_with("READY"));
    a.child.kill().unwrap();
    a.child.wait().unwrap();
    assert!(
        read_record(&suite, "demo").is_some(),
        "kill -9 leaves service.json behind"
    );
    assert!(
        Client::connect(&suite, "demo", "alpha").is_err(),
        "stale record is unreachable"
    );
    let b = start_host(suite.root(), "cutright", 3, d.path());
    assert!(
        b.line(20).starts_with("READY"),
        "a dead incumbent never blocks a new host"
    );
    assert_eq!(
        Client::connect(&suite, "demo", "alpha")
            .unwrap()
            .call("whoami", json!({}))
            .unwrap()["role"],
        "cutright"
    );
}

#[test]
fn stale_record_with_dead_pid_is_replaced_without_waiting_for_takeover() {
    let (d, suite) = setup();
    let mut a = start_host(suite.root(), "headless", 2, d.path());
    assert!(a.line(20).starts_with("READY"));
    let rec = read_record(&suite, "demo").unwrap();
    a.child.kill().unwrap();
    a.child.wait().unwrap();
    // Leave the socket file and rewrite the record as if its owner died long ago.
    let mut stale = serde_json::to_value(&rec).unwrap();
    stale["pid"] = json!(4_000_000_000u64);
    stale["process_started_ms"] = json!(1);
    std::fs::write(record_path(&suite, "demo"), stale.to_string()).unwrap();
    let started = Instant::now();
    let b = start_host(suite.root(), "cutright", 3, d.path());
    assert!(
        b.line(5).starts_with("READY"),
        "a dead-pid record must not hold the service"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "takeover of a stale record must not wait for the deadline"
    );
    let now = read_record(&suite, "demo").unwrap();
    assert_eq!(now.role, "cutright");
    assert_ne!(now.pid, 4_000_000_000u32);
}

#[test]
fn legacy_record_published_long_after_start_is_live_and_dead_spawn_claim_is_recovered() {
    // A host that published its record long after it started: `started_ms` is publication time
    // and there is no `process_started_ms`.
    let (d, suite) = setup();
    let a = start_host(suite.root(), "headless", 2, d.path());
    assert!(a.line(20).starts_with("READY"));
    let rec = read_record(&suite, "demo").unwrap();
    assert!(rec.started_ms > 0 && rec.process_started_ms > 0);
    let mut legacy = serde_json::to_value(&rec).unwrap();
    let obj = legacy.as_object_mut().unwrap();
    obj.remove("process_started_ms");
    obj.insert("started_ms".into(), json!(rec.started_ms + 10_000));
    std::fs::write(record_path(&suite, "demo"), legacy.to_string()).unwrap();
    let live = read_live_record(&suite, "demo")
        .expect("legacy record from a host that published >2s after start is live");
    assert_eq!(live.process_started_ms, 0);
    assert!(record_process_matches(&live));
    assert!(matches!(
        adopt_or_spawn(&suite, "demo"),
        AdoptOrSpawn::Adopt(_)
    ));
    // A second host must see it as held, never delete it.
    let b = start_host(suite.root(), "cutright", 3, d.path());
    assert!(
        !b.line(20).starts_with("READY"),
        "a live compatible record is never deleted on timestamp mismatch"
    );
    assert!(read_record(&suite, "demo").is_some());
    // A modern record whose process birth time disagrees is a reused pid.
    let mut reused = rec.clone();
    reused.process_started_ms += 3_600_000;
    assert!(!record_process_matches(&reused));

    // A leftover claim file from a dead launcher (no lock holder) is reclaimable; a held claim is
    // never taken.
    let claim = SpawnClaim::path(&suite, "demo");
    std::fs::write(&claim, "4000000000 1").unwrap();
    let got = SpawnClaim::acquire(&suite, "demo").expect("unlocked leftover claim recovered");
    assert!(matches!(
        SpawnClaim::acquire(&suite, "demo"),
        Err(SpawnClaimError::AlreadyHeld(_))
    ));
    drop(got);
    SpawnClaim::acquire(&suite, "demo").expect("released on drop");
}

#[test]
fn competing_recoverer_processes_yield_exactly_one_owner_and_killed_owner_is_reclaimable() {
    let (d, suite) = setup();
    let go = d.path().join("go");
    // Seed a stale-looking claim (dead pid, ancient timestamp) that every racer will see.
    std::fs::create_dir_all(suite.service_dir("demo")).unwrap();
    std::fs::write(SpawnClaim::path(&suite, "demo"), "4000000000 1").unwrap();
    let mut racers: Vec<Proc> = Vec::new();
    for _ in 0..8 {
        racers.push(start_example(
            "svc_claim",
            &[s(suite.root()), "demo", s(&go), "4000"],
        ));
    }
    // Setup only: lets the racers reach the go file. The assertions below hold either way.
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(&go, "go").unwrap();
    let results: Vec<String> = racers.iter().map(|r| r.line(20)).collect();
    let owners: Vec<usize> = results
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("OWNER"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        owners.len(),
        1,
        "exactly one owner among racers: {results:?}"
    );
    assert_eq!(
        results.iter().filter(|l| l.starts_with("HELD")).count(),
        7,
        "{results:?}"
    );
    // Owner is live and still holds: this process cannot take it.
    assert!(matches!(
        SpawnClaim::acquire(&suite, "demo"),
        Err(SpawnClaimError::AlreadyHeld(_))
    ));
    // SIGKILL the owner: the claim becomes reclaimable.
    let mut owner = racers.swap_remove(owners[0]);
    owner.child.kill().unwrap();
    owner.child.wait().unwrap();
    drop(racers);
    let t = Instant::now();
    loop {
        match SpawnClaim::acquire(&suite, "demo") {
            Ok(_) => break,
            Err(SpawnClaimError::AlreadyHeld(_)) if t.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => panic!("killed owner's claim not reclaimable: {e}"),
        }
    }
}

/// Starts `ids` racers at the same instant. Returns the racers and the index of the one that
/// printed `OWNER`; every other racer must print `FORWARDED`.
fn race(suite: &Suite, marker: &Path, ids: &[&str]) -> (Vec<Proc>, usize) {
    let go = marker.join("go");
    let racers: Vec<Proc> = ids
        .iter()
        .map(|id| {
            start_example(
                "svc_race",
                &[s(suite.root()), "demo", s(&go), *id, s(marker)],
            )
        })
        .collect();
    // Setup only: every racer is waiting for the go file. The assertions below hold either way.
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(&go, "go").unwrap();
    let lines: Vec<String> = racers.iter().map(|r| r.line(30)).collect();
    let owners: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("OWNER"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        owners.len(),
        1,
        "exactly one primary among racers: {lines:?}"
    );
    for (i, l) in lines.iter().enumerate() {
        if i != owners[0] {
            assert_eq!(
                l,
                &format!("FORWARDED {}", ids[i]),
                "loser {i} forwards its payload"
            );
        }
    }
    (racers, owners[0])
}

#[test]
fn eight_simultaneous_launches_elect_one_primary_and_forward_the_rest() {
    // Repeated fresh elections exercise sharing windows that one lucky round can miss.
    for _ in 0..8 {
        simultaneous_launch_round();
    }
}

fn simultaneous_launch_round() {
    let (d, suite) = setup();
    let ids = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7"];
    let (mut racers, owner_idx) = race(&suite, d.path(), &ids);
    let mut forwarded: Vec<String> = Vec::new();
    for (i, r) in racers.iter_mut().enumerate() {
        if i == owner_idx {
            continue;
        }
        let status = r.child.wait().unwrap();
        assert!(status.success(), "loser {i} must exit cleanly");
        forwarded.push(ids[i].to_string());
    }
    assert_eq!(forwarded.len(), 7);
    // Every loser's payload reached the single primary exactly once.
    let mut received: Vec<String> = std::fs::read_to_string(d.path().join("received"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    received.sort();
    forwarded.sort();
    assert_eq!(received, forwarded);
    // Release the primary and check it shuts down cleanly.
    std::fs::write(d.path().join("stop"), b"1").unwrap();
    let owner = &mut racers[owner_idx];
    assert!(owner.child.wait().unwrap().success());
}

#[test]
fn dead_primary_is_taken_over_by_a_simultaneous_race_with_one_winner() {
    let (d, suite) = setup();
    let mut a = start_host(suite.root(), "headless", 2, d.path());
    assert!(a.line(20).starts_with("READY"));
    a.child.kill().unwrap();
    a.child.wait().unwrap();
    let ids = ["s0", "s1", "s2", "s3"];
    let (mut racers, owner_idx) = race(&suite, d.path(), &ids);
    let mut forwarded = 0;
    for (i, r) in racers.iter_mut().enumerate() {
        if i != owner_idx {
            assert!(r.child.wait().unwrap().success(), "loser {i} exits cleanly");
            forwarded += 1;
        }
    }
    assert_eq!(forwarded, 3);
    std::fs::write(d.path().join("stop"), b"1").unwrap();
    assert!(racers[owner_idx].child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn connect_deadline_against_silent_and_never_accepting_hosts() {
    // A host that accepts the connection and never answers hello, and one that listens but never
    // accepts: connect must come back with the typed timeout.
    for mode in ["accept", "noaccept"] {
        let (_d, suite) = setup();
        let mute = start_example("svc_mute", &[s(suite.root()), "demo", mode]);
        assert!(
            mute.line(20).starts_with("READY"),
            "{mode}: mute host ready"
        );
        let t = Instant::now();
        let err = Client::connect_with(&suite, "demo", "alpha", Some(Duration::from_millis(600)))
            .err()
            .expect("must time out");
        assert_eq!(err.code, ERROR_TIMEOUT, "{mode}: {err}");
        assert!(!err.retryable, "{mode}: a timeout is not auto-retryable");
        let took = t.elapsed();
        assert!(
            took >= Duration::from_millis(500) && took < Duration::from_secs(5),
            "{mode}: took {took:?}"
        );
    }
}

#[test]
fn request_deadline_aborts_and_never_replays() {
    // A real host that accepts the request and never replies: the call aborts the connection (the
    // host sees the disconnect), returns the typed timeout, and the request is submitted exactly
    // once even through call_retrying.
    let (d, suite) = setup();
    let h = start_host(suite.root(), "headless", 2, d.path());
    assert!(h.line(20).starts_with("READY"));

    let c =
        Client::connect_with(&suite, "demo", "alpha", Some(Duration::from_millis(700))).unwrap();
    let t = Instant::now();
    let err = c.call("hang", json!({})).unwrap_err();
    assert_eq!(err.code, ERROR_TIMEOUT, "{err}");
    assert!(!err.retryable);
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "returned promptly: {:?}",
        t.elapsed()
    );
    assert_eq!(
        c.call("echo", json!({"a": 1})).unwrap_err().code,
        ERROR_CONNECTION_CLOSED,
        "aborted connection is dead"
    );
    wait_until("the host to observe the abort", || {
        d.path().join("hang_aborted").exists()
    });

    // call_retrying must not replay the timed-out request.
    let policy = RetryPolicy {
        max_attempts: 5,
        backoff: Duration::from_millis(50),
        request_deadline: Some(Duration::from_millis(700)),
        ..RetryPolicy::default()
    };
    let err = Client::call_retrying(
        &suite,
        "demo",
        "alpha",
        "hang",
        json!({}),
        policy,
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.code, ERROR_TIMEOUT);
    let calls = std::fs::read(d.path().join("hang_calls")).unwrap();
    assert_eq!(
        calls.len(),
        2,
        "one invocation per explicit submit (direct call + one retrying call), none replayed"
    );
}

#[test]
fn queued_call_deadline_includes_the_mutex_wait() {
    // One monotonic deadline covers waiting for the connection: a call queued behind a request that
    // never answers times out at its own deadline, and does not abort the holder's connection.
    let (d, suite) = setup();
    let h = start_host(suite.root(), "headless", 2, d.path());
    assert!(h.line(20).starts_with("READY"));

    let c = Arc::new(
        Client::connect_with(&suite, "demo", "alpha", Some(Duration::from_secs(6))).unwrap(),
    );
    let holder = {
        let c = c.clone();
        std::thread::spawn(move || c.call("hang", json!({})))
    };
    // The host writes a line per hang call before it waits: the holder owns the connection.
    wait_until("the holder's request to reach the host", || {
        d.path().join("hang_calls").exists()
    });
    let t = Instant::now();
    let err = c
        .call_events_until(
            "echo",
            json!({"a": 1}),
            Some(Instant::now() + Duration::from_millis(400)),
            &mut |_| {},
        )
        .unwrap_err();
    assert_eq!(err.code, ERROR_TIMEOUT, "{err}");
    assert!(
        t.elapsed() < Duration::from_secs(3),
        "bounded by the queued call's own deadline, not the holder's 6 s: {:?}",
        t.elapsed()
    );
    // The holder still owns a live connection: its own deadline ends it, not the queued call.
    let held = holder.join().unwrap().unwrap_err();
    assert_eq!(held.code, ERROR_TIMEOUT, "{held}");
}

#[test]
fn pid_liveness_never_signals_process_groups_and_reads_records_without_a_rank() {
    assert!(pid_alive(std::process::id()));
    for bad in [0, u32::MAX, u32::MAX - 1, i32::MAX as u32 + 1] {
        assert!(!pid_alive(bad), "{bad} must not be probed");
    }
    // A record written without service, rank, version or start time still parses.
    let (_d, suite) = setup();
    let dir = suite.service_dir("demo");
    std::fs::create_dir_all(&dir).unwrap();
    let bare = json!({
        "protocol_major": 1, "protocol_minor": 0, "role": "bare",
        "pid": std::process::id(), "endpoint": "e", "engine_version": "0.9"
    });
    std::fs::write(dir.join("service.json"), bare.to_string()).unwrap();
    let rec = read_live_record(&suite, "demo").expect("live record");
    assert_eq!((rec.rank, rec.host_version()), (RANK_UNKNOWN, "0.9"));
    let dead = json!({
        "protocol_major": 1, "protocol_minor": 0, "role": "x",
        "pid": 4_000_000_000u32, "endpoint": "e", "engine_version": "1"
    });
    std::fs::write(dir.join("service.json"), dead.to_string()).unwrap();
    assert!(
        read_live_record(&suite, "demo").is_none(),
        "dead pid is stale"
    );
}

/// Release behaviour: the suite root comes from the account database, so no environment variable
/// and no working directory can move it.
#[cfg(unix)]
#[test]
fn release_resolve_ignores_the_environment_and_the_working_directory() {
    const HOSTILE: [(&str, &str); 4] = [
        ("RIGHTKIT_SUITE_ROOT", "/evil"),
        ("RIGHT_SUITE_DIR", "/evil"),
        ("HOME", "/evil"),
        ("XDG_DATA_HOME", "/evil"),
    ];
    let want = format!(
        "ROOT {}",
        Suite::per_user_default().unwrap().root().display()
    );
    let cwd = tempfile::tempdir().unwrap();
    let cases: [&[(&str, &str)]; 2] = [&[], &HOSTILE];
    for env in cases {
        let out = Command::new(example("svc_host"))
            .arg("--resolve")
            .current_dir(cwd.path())
            .env_clear()
            .envs(env.iter().copied())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), want);
    }
    assert_eq!(
        std::fs::read_dir(cwd.path()).unwrap().count(),
        0,
        "nothing created in the working directory"
    );
}

#[test]
fn per_run_temp_is_absolute_and_removed_on_drop() {
    let kept = {
        let suite = Suite::per_run_temp("e2e").unwrap();
        assert!(suite.root().is_absolute() && suite.root().exists());
        suite.root().to_path_buf()
    };
    assert!(!kept.exists());
}
