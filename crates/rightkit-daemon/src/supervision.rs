//! A resident supervisor process: it launches the engine as its own child, probes it, keeps the
//! supervisor record, takes a hang dump before stopping an unhealthy one, latches a crash loop,
//! pauses and resumes after exhaustion, and ends on the engine's deliberate exits, a signal or its
//! parent closing standard input. The application's names, files, codes and limits are a
//! [`SupervisionSpec`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_child_process::{
    HealthPolicy, JobAssignmentMode, OwnedCommand, RestartMode, RestartPolicy,
};
use serde_json::json;

use crate::crash_latch::{
    self, CrashLatch, CLEARS_AFTER as LATCH_CLEARS_AFTER, EXHAUST_PAUSE, IDLE_LOG_EVERY,
};
use crate::hang_dump;
use crate::probe_failure::{ProbeFailure, ProbeStreak, CANARY_TRIP};
use crate::resident_events::ResidentLog;
use crate::server::{elapsed_ms, now_ms};
use crate::stop::{stop_on_signals, StopCause, StopSource};
use crate::supervised_probe::{CanaryEvent, SupervisedProbe};
use crate::supervisor::{
    supervise, SupervisorConfig, SupervisorEvent, SupervisorEventFn, SupervisorHandle,
    SupervisorState,
};
use crate::supervisor_record::{self, LastFailure, SupervisorRecord};
use crate::{ClientConfig, HostExpectation, PrivateChild, Suite};

/// An application's names, files, codes and limits for its supervisor.
pub struct SupervisionSpec {
    /// The engine's service and the client name the probe connects as.
    pub service: &'static str,
    pub client: &'static str,
    /// The method the deeper probe calls.
    pub probe_method: &'static str,
    /// The program name printed before a refusal or a failure to start.
    pub program: &'static str,
    /// The argument that starts the engine.
    pub engine_flag: &'static str,
    /// The name a hang dump is filed under.
    pub dump_name: &'static str,
    /// Set where the supervisor runs only as a child of the running application: what the
    /// refusal says.
    pub parent_refusal: Option<&'static str>,
    /// The folder the files below live in.
    pub state_dir: fn() -> Result<PathBuf, String>,
    pub record_file: &'static str,
    pub stop_file: &'static str,
    pub latch_file: &'static str,
    pub dump_folder: &'static str,
    pub suite: fn() -> Result<Suite, String>,
    pub exit_taken: i32,
    pub exit_unavailable: i32,
    pub poll: Duration,
    pub probe_timeout: Duration,
    pub startup_timeout: Duration,
    pub unhealthy_after: u32,
    pub stop_grace: Duration,
    /// How often the supervising loop looks for a stop.
    pub watch: Duration,
    pub prune_every: Duration,
    pub dumps: hang_dump::CaptureOptions,
    pub restarts: u32,
    pub restart_window: Duration,
    pub restart_first_delay: Duration,
    pub restart_max_delay: Duration,
    pub log: &'static dyn ResidentLog,
    /// Reports a file removal that failed for a reason other than the file being gone.
    pub gone: fn(&str, io::Result<()>),
}

#[cfg(target_os = "macos")]
fn dump_dir(spec: &SupervisionSpec) -> Result<PathBuf, String> {
    hang_dump::private_dir(&(spec.state_dir)()?, spec.dump_folder)
}

#[cfg(target_os = "macos")]
fn capture_dump(spec: &SupervisionSpec, pid: u32) -> Result<String, String> {
    let ours = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = dump_dir(spec)?;
    hang_dump::capture_sample(pid, &ours, &dir, spec.dump_name, spec.dumps)
}

#[cfg(not(target_os = "macos"))]
fn capture_dump(_spec: &SupervisionSpec, _pid: u32) -> Result<String, String> {
    Err("no dump on this platform".into())
}

fn dump_before_stop(spec: &SupervisionSpec, pid: &AtomicU32, launch: u64, why: &'static str) {
    let pid = pid.load(Ordering::SeqCst);
    if pid == 0 {
        return;
    }
    let started = Instant::now();
    match capture_dump(spec, pid) {
        Ok(file) => spec.log.warn(
            "supervisor.engine.dump_captured",
            json!({ "launch": launch, "pid": pid, "why": why, "file": file,
                    "took_ms": elapsed_ms(started) }),
        ),
        Err(error) => spec.log.warn(
            "supervisor.engine.dump_failed",
            json!({ "launch": launch, "pid": pid, "why": why, "error": error }),
        ),
    }
}

fn prune_hang_dumps(spec: &SupervisionSpec) {
    #[cfg(target_os = "macos")]
    if let Ok(dir) = dump_dir(spec) {
        hang_dump::prune(&dir, spec.dumps.kept, spec.dumps.max_age);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = spec;
}

fn restart_policy(spec: &SupervisionSpec) -> Result<RestartPolicy, String> {
    RestartPolicy::new(
        RestartMode::Automatic,
        spec.restarts,
        spec.restart_window,
        spec.restart_first_delay,
        spec.restart_max_delay,
    )
    .map_err(|error| format!("the engine restart policy constants are invalid: {error}"))
}

fn health_policy(spec: &SupervisionSpec) -> Result<HealthPolicy, String> {
    HealthPolicy::new(spec.startup_timeout, spec.unhealthy_after)
        .map_err(|error| format!("the engine health policy constants are invalid: {error}"))
}

fn launch(spec: &SupervisionSpec, exe: &Path) -> io::Result<PrivateChild> {
    let mut owned = OwnedCommand::new(exe);
    owned.job_assignment_mode(JobAssignmentMode::BestEffort);
    owned.command_mut().arg(spec.engine_flag);
    PrivateChild::spawn(owned)
}

struct ProbeLog {
    spec: &'static SupervisionSpec,
    streak: ProbeStreak,
}

impl ProbeLog {
    fn failed(&self, failure: &ProbeFailure) {
        let (first, total) = self.streak.failed(failure);
        let spec = self.spec;
        if first {
            spec.log.warn(
                "supervisor.probe.failed",
                json!({ "reason": failure.key(), "streak": total }),
            );
        }
        record_update(spec, first, |record| {
            if record.state == "ready" {
                record.state = "degraded";
            }
            record.last_failure = Some(LastFailure {
                reason: failure.key(),
                streak: total,
                at_ms: now_ms(),
            });
        });
    }

    fn ok(&self) {
        self.streak.ok();
        let degraded = RECORD.lock().unwrap_or_else(|e| e.into_inner()).state == "degraded";
        if degraded {
            record_update(self.spec, true, |record| record.state = "ready");
        }
    }

    fn snapshot(&self) -> serde_json::Value {
        self.streak.snapshot()
    }
}

fn log_canary(spec: &SupervisionSpec, event: CanaryEvent<'_>) {
    match event {
        CanaryEvent::Recovered { after_failures } => spec.log.info(
            "supervisor.probe.canary_recovered",
            json!({ "after_failures": after_failures }),
        ),
        CanaryEvent::Failed {
            failure,
            consecutive,
        } => spec.log.warn(
            "supervisor.probe.canary_failed",
            json!({
                "reason": failure.key(),
                "consecutive": consecutive,
                "trips_at": CANARY_TRIP,
            }),
        ),
    }
}

fn probe(
    spec: &'static SupervisionSpec,
    suite: Suite,
    expect: HostExpectation,
    log: Arc<ProbeLog>,
) -> impl FnMut(&PrivateChild) -> bool + Send + 'static {
    let config = ClientConfig::new(spec.service, spec.client).suite(suite);
    let mut held = SupervisedProbe::new(config, expect, spec.probe_method, spec.probe_timeout);
    move |child| match held.check(child.child().id(), |event| log_canary(spec, event)) {
        Ok(()) => {
            log.ok();
            true
        }
        Err(failure) => {
            log.failed(&failure);
            false
        }
    }
}

static RECORD: Mutex<SupervisorRecord> = Mutex::new(SupervisorRecord::new());

fn state_file(spec: &SupervisionSpec, name: &str) -> Option<PathBuf> {
    (spec.state_dir)().ok().map(|dir| dir.join(name))
}

fn record_update(spec: &SupervisionSpec, force: bool, change: impl FnOnce(&mut SupervisorRecord)) {
    let mut record = RECORD.lock().unwrap_or_else(|e| e.into_inner());
    change(&mut record);
    let Some(body) = record.publish(now_ms(), force) else {
        return;
    };
    let Some(path) = state_file(spec, spec.record_file) else {
        return;
    };
    if let Err(error) = supervisor_record::write_state(&path, &body) {
        spec.log.warn(
            "supervisor.record.write_failed",
            json!({ "error": error.to_string() }),
        );
    }
}

fn record_remove(spec: &SupervisionSpec) {
    if let Some(path) = state_file(spec, spec.record_file) {
        (spec.gone)("remove_file", std::fs::remove_file(path));
    }
}

/// Records that `app` asked the engine to stop, so a clean exit after it is known to be asked for.
pub fn note_stop_requested(spec: &SupervisionSpec, app: &str) {
    let Some(path) = state_file(spec, spec.stop_file) else {
        return;
    };
    if let Err(error) = supervisor_record::write_stop_marker(&path, app, now_ms()) {
        spec.log.warn(
            "supervisor.stop_marker.write_failed",
            json!({ "error": error.to_string() }),
        );
    }
}

fn stop_requested_since(spec: &SupervisionSpec, since_ms: u64) -> bool {
    state_file(spec, spec.stop_file)
        .is_some_and(|path| supervisor_record::stop_requested_since(&path, since_ms))
}

fn latch_path(spec: &SupervisionSpec) -> Option<PathBuf> {
    state_file(spec, spec.latch_file)
}

struct Latch {
    spec: &'static SupervisionSpec,
    inner: CrashLatch,
}

impl Latch {
    fn new(spec: &'static SupervisionSpec) -> Self {
        if let Some(path) = latch_path(spec) {
            if path.exists() {
                match std::fs::remove_file(&path) {
                    Ok(()) => spec.log.info(
                        "supervisor.latch.cleared",
                        json!({ "reason": "new_session" }),
                    ),
                    Err(error) => spec.log.warn(
                        "supervisor.latch.clear_failed",
                        json!({ "reason": "new_session", "error": error.to_string() }),
                    ),
                }
            }
        }
        Latch {
            spec,
            inner: CrashLatch::new(),
        }
    }

    fn write(&self, until_ms: Option<u64>) {
        let spec = self.spec;
        let Some(path) = latch_path(spec) else { return };
        if let Err(error) = self.inner.write(&path, until_ms) {
            spec.log
                .warn("supervisor.latch.write_failed", json!({ "error": error }));
        }
    }

    fn record_exhaustion(&mut self) -> crash_latch::Exhaustion {
        let spec = self.spec;
        let exhaustion = self.inner.record_exhaustion(now_ms());
        self.write(exhaustion.until_ms);
        if let Some(cooldown) = exhaustion.until_ms.map(|_| self.inner.cooldown()) {
            spec.log.error(
                "supervisor.latched",
                json!({
                    "exhaustions": exhaustion.count,
                    "window_s": crash_latch::WINDOW_MS / 1000,
                    "retry_in_s": cooldown.as_secs(),
                    "phase": "exhausted",
                }),
            );
        }
        exhaustion
    }

    fn clear(&mut self) {
        let spec = self.spec;
        let had = self.inner.clear();
        self.remove_file();
        if had {
            spec.log.info(
                "supervisor.latch.cleared",
                json!({ "reason": "engine_ready" }),
            );
        }
    }

    fn remove_file(&self) {
        if let Some(path) = latch_path(self.spec) {
            (self.spec.gone)("remove_file", std::fs::remove_file(path));
        }
    }
}

#[derive(Default)]
struct Timing {
    started: Mutex<Option<Instant>>,
    ready: Mutex<Option<Instant>>,
    stop: Mutex<Option<Instant>>,
}

#[derive(Default)]
struct Verdict(Mutex<Option<i32>>);

impl Verdict {
    fn set(&self, code: i32) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        slot.get_or_insert(code);
    }

    fn get(&self) -> Option<i32> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn on_event(
    spec: &'static SupervisionSpec,
    verdict: Arc<Verdict>,
    log: Arc<ProbeLog>,
    timing: Arc<Timing>,
) -> SupervisorEventFn {
    let engine_pid = Arc::new(AtomicU32::new(0));
    Arc::new(move |event: &SupervisorEvent| match event {
        SupervisorEvent::Started { launch, pid } => {
            engine_pid.store(*pid, Ordering::SeqCst);
            *timing.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            *timing.ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *timing.stop.lock().unwrap_or_else(|e| e.into_inner()) = None;
            log.ok();
            record_update(spec, true, |record| {
                record.state = "starting";
                record.engine_pid = *pid;
                record.launches = record.launches.saturating_add(1);
                record.started_ms = Some(now_ms());
                record.restart_delay_ms = None;
            });
            spec.log.info(
                "supervisor.engine.started",
                json!({ "launch": launch, "pid": pid }),
            )
        }
        SupervisorEvent::Ready { launch } => {
            *timing.ready.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            record_update(spec, true, |record| record.state = "ready");
            let ready_ms = timing
                .started
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .map(elapsed_ms);
            spec.log.info(
                "supervisor.engine.ready",
                json!({ "launch": launch, "ready_ms": ready_ms }),
            );
        }
        SupervisorEvent::Exited {
            launch,
            code,
            success,
        } => {
            engine_pid.store(0, Ordering::SeqCst);
            let uptime_ms = timing
                .started
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .map(elapsed_ms);
            let stop_ms = timing
                .stop
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .map(elapsed_ms);
            *timing.ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
            record_update(spec, true, |record| {
                record.state = "exited";
                record.engine_pid = 0;
                record.last_exit = Some((*code, now_ms()));
            });
            spec.log.info(
                "supervisor.engine.exited",
                json!({ "launch": launch, "code": code, "success": success,
                        "uptime_ms": uptime_ms, "stop_ms": stop_ms }),
            );
            if let Some(code) = code {
                if *code == 0 || *code == spec.exit_taken || *code == spec.exit_unavailable {
                    if *code == 0 {
                        let started = timing
                            .started
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .map_or(0, |at| now_ms().saturating_sub(elapsed_ms(at)));
                        spec.log.warn(
                            "supervisor.engine.clean_exit",
                            json!({
                                "launch": launch,
                                "requested": stop_requested_since(spec, started),
                            }),
                        );
                    }
                    verdict.set(*code);
                }
            }
        }
        SupervisorEvent::Unhealthy {
            launch,
            consecutive_failures,
        } => {
            let probes = log.snapshot();
            spec.log.error(
                "supervisor.probe.failed",
                json!({ "launch": launch, "trip": true, "probes": probes }),
            );
            spec.log.error(
                "supervisor.engine.unhealthy",
                json!({
                    "launch": launch,
                    "consecutive_failures": consecutive_failures,
                    "probes": probes,
                }),
            );
            *timing.stop.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            record_update(spec, true, |record| record.state = "stopping");
            dump_before_stop(spec, &engine_pid, *launch, "unhealthy");
        }
        SupervisorEvent::StartupTimedOut { launch } => {
            spec.log.error(
                "supervisor.engine.startup_timed_out",
                json!({
                    "launch": launch,
                    "after_s": spec.startup_timeout.as_secs(),
                    "probes": log.snapshot(),
                }),
            );
            *timing.stop.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            record_update(spec, true, |record| record.state = "stopping");
            dump_before_stop(spec, &engine_pid, *launch, "startup_timed_out");
        }
        SupervisorEvent::LaunchFailed { error } => {
            record_update(spec, true, |record| record.state = "launch_failed");
            spec.log
                .error("supervisor.engine.launch_failed", json!({ "error": error }))
        }
        SupervisorEvent::RestartScheduled { delay } => {
            let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
            record_update(spec, true, |record| {
                record.state = "restarting";
                record.restart_delay_ms = Some(delay_ms);
                record.restarts.push(now_ms());
            });
            spec.log.warn(
                "supervisor.restart_scheduled",
                json!({ "delay_ms": delay_ms }),
            )
        }
        SupervisorEvent::Exhausted => {
            record_update(spec, true, |record| record.state = "exhausted");
            spec.log.error("supervisor.exhausted", json!({}))
        }
        SupervisorEvent::StopUnconfirmed { launch, pid } => spec.log.error(
            "supervisor.engine.stop_unconfirmed",
            json!({ "launch": launch, "pid": pid }),
        ),
        SupervisorEvent::Adopted { launch, pid } => spec.log.info(
            "supervisor.engine.adopted",
            json!({ "launch": launch, "pid": pid }),
        ),
        SupervisorEvent::ForeignExited { launch, pid } => spec.log.info(
            "supervisor.engine.foreign_exited",
            json!({ "launch": launch, "pid": pid }),
        ),
        SupervisorEvent::AwaitingDemand | SupervisorEvent::Stopped => {}
    })
}

struct Session {
    handle: SupervisorHandle,
    verdict: Arc<Verdict>,
    timing: Arc<Timing>,
}

fn start_session(
    spec: &'static SupervisionSpec,
    suite: Suite,
    exe: &Path,
) -> Result<Session, String> {
    let expect = HostExpectation::executable(exe.to_path_buf());
    let verdict = Arc::new(Verdict::default());
    let probe_log = Arc::new(ProbeLog {
        spec,
        streak: ProbeStreak::default(),
    });
    let timing = Arc::new(Timing::default());
    let config = SupervisorConfig::new(restart_policy(spec)?, health_policy(spec)?)
        .poll_interval(spec.poll)
        .stop_grace(spec.stop_grace);
    let launch_exe = exe.to_path_buf();
    supervise(
        config,
        move || launch(spec, &launch_exe),
        probe(spec, suite, expect, probe_log.clone()),
        Some(on_event(spec, verdict.clone(), probe_log, timing.clone())),
    )
    .map(|handle| Session {
        handle,
        verdict,
        timing,
    })
    .map_err(|error| error.to_string())
}

fn stop_reason(cause: StopCause) -> &'static str {
    match cause {
        StopCause::Interrupt => "interrupt",
        StopCause::Terminate => "terminate",
        StopCause::StdinClosed => "parent exited",
        _ => "requested",
    }
}

/// The exit code of a program started with arguments it does not take.
pub const USAGE_EXIT: i32 = 64;

/// Reads the words after `--resident`: none, or `--parent-stdin` alone, which is `true`. The
/// error is what to print before exiting with [`USAGE_EXIT`].
pub fn resident_args(program: &str, rest: &[String]) -> Result<bool, String> {
    match rest {
        [] => Ok(false),
        [flag] if flag == "--parent-stdin" => Ok(true),
        _ => Err(format!(
            "{program} --resident: unexpected arguments\nusage: {program} --resident [--parent-stdin]"
        )),
    }
}

/// Supervises the engine until a stop, a deliberate engine exit or a failure to supervise, and
/// returns the process's exit code. With `parent_stdin` the parent's closing of standard input
/// stops it.
pub fn run(spec: &'static SupervisionSpec, parent_stdin: bool) -> i32 {
    if let Some(refusal) = spec.parent_refusal {
        if !parent_stdin {
            eprintln!("{}: not started: {refusal}", spec.program);
            spec.log.warn(
                "supervisor.refused",
                json!({ "reason": "no_visible_parent", "pid": std::process::id() }),
            );
            return 0;
        }
    }

    let stop = StopSource::new();
    let stop_token = stop.token();
    if let Err(error) = stop_on_signals(&stop) {
        spec.log.warn(
            "resident.signals_failed",
            json!({ "error": error.to_string() }),
        );
    }
    if parent_stdin {
        let stop = stop.clone();
        crate::watch_stdin_eof(move || {
            spec.log.info(
                "resident.parent_exited",
                json!({ "reason": "stdin_closed" }),
            );
            stop.trigger(StopCause::StdinClosed);
        });
    }

    let (suite, exe) = match ((spec.suite)(), std::env::current_exe()) {
        (Ok(suite), Ok(exe)) => (suite, exe),
        (Err(error), _) => {
            eprintln!("{}: no per-user service root: {error}", spec.program);
            spec.log
                .error("resident.refused", json!({ "reason": error }));
            return spec.exit_unavailable;
        }
        (_, Err(error)) => {
            eprintln!("{}: cannot find its own executable: {error}", spec.program);
            spec.log.error(
                "resident.refused",
                json!({ "reason": "no executable", "error": error.to_string() }),
            );
            return spec.exit_unavailable;
        }
    };
    let mut latch = Latch::new(spec);
    record_remove(spec);
    let mut session = match start_session(spec, suite.clone(), &exe) {
        Ok(session) => Some(session),
        Err(error) => {
            eprintln!("{}: cannot start the supervisor: {error}", spec.program);
            spec.log.error(
                "resident.refused",
                json!({ "reason": "supervisor thread", "error": error }),
            );
            return spec.exit_unavailable;
        }
    };

    prune_hang_dumps(spec);
    let mut last_prune = Instant::now();
    let mut cleared_for: Option<Instant> = None;
    let (code, why) = 'run: loop {
        if last_prune.elapsed() >= spec.prune_every {
            prune_hang_dumps(spec);
            last_prune = Instant::now();
        }
        if let Some(cause) = stop_token.wait(spec.watch) {
            break (0, stop_reason(cause));
        }
        let Some(current) = session.as_ref() else {
            break (spec.exit_unavailable, "no supervisor session");
        };
        let ready = *current
            .timing
            .ready
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(since) = ready {
            if since.elapsed() >= LATCH_CLEARS_AFTER && cleared_for != Some(since) {
                cleared_for = Some(since);
                latch.clear();
            }
        }
        if let Some(code) = current.verdict.get() {
            break (
                code,
                match code {
                    0 => "engine stopped on purpose",
                    code if code == spec.exit_taken => "claim taken",
                    _ => "engine unavailable",
                },
            );
        }
        if current.handle.status().state != SupervisorState::Exhausted {
            continue;
        }
        let exhaustion = latch.record_exhaustion();
        if let Some(finished) = session.take() {
            finished.handle.stop();
        }
        if latch.inner.gave_up() {
            eprintln!(
                "{}: gave up: the engine kept failing through every pause",
                spec.program
            );
            spec.log.error(
                "supervisor.gave_up",
                json!({ "exit_code": crash_latch::EXIT_GAVE_UP }),
            );
            break (crash_latch::EXIT_GAVE_UP, "gave up");
        }
        let cooldown = exhaustion.until_ms.map(|_| latch.inner.cooldown());
        let pause = cooldown.unwrap_or(EXHAUST_PAUSE);
        let latched = cooldown.is_some();
        spec.log.warn(
            "supervisor.idle",
            json!({ "latched": latched, "pause_s": pause.as_secs() }),
        );
        record_update(spec, true, |record| {
            record.state = if latched { "latched" } else { "idle" }
        });
        let until = Instant::now() + pause;
        let mut last_log = Instant::now();
        while Instant::now() < until {
            if let Some(cause) = stop_token.wait(spec.watch) {
                break 'run (0, stop_reason(cause));
            }
            if last_log.elapsed() >= IDLE_LOG_EVERY {
                last_log = Instant::now();
                let left = until.saturating_duration_since(Instant::now());
                spec.log.error(
                    if latched {
                        "supervisor.latched"
                    } else {
                        "supervisor.idle"
                    },
                    json!({ "phase": "idle", "retry_in_s": left.as_secs() }),
                );
            }
        }
        spec.log.info(
            "supervisor.resume",
            json!({ "after_latch": latched, "pid": std::process::id() }),
        );
        match start_session(spec, suite.clone(), &exe) {
            Ok(next) => session = Some(next),
            Err(error) => {
                eprintln!("{}: cannot start the supervisor: {error}", spec.program);
                spec.log.error(
                    "resident.refused",
                    json!({ "reason": "supervisor thread", "error": error }),
                );
                break (spec.exit_unavailable, "supervisor thread");
            }
        }
    };
    if let Some(session) = session {
        session.handle.stop();
    }
    latch.remove_file();
    record_remove(spec);
    spec.log.info(
        "supervisor.stop",
        json!({ "reason": why, "code": code, "pid": std::process::id() }),
    );
    code
}

#[cfg(test)]
mod resident_args_tests {
    use super::*;

    fn words(rest: &[&str]) -> Vec<String> {
        rest.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn only_the_parent_stdin_flag_is_taken() {
        assert_eq!(resident_args("engine", &words(&[])), Ok(false));
        assert_eq!(
            resident_args("engine", &words(&["--parent-stdin"])),
            Ok(true)
        );
        for rest in [&["--other"][..], &["--parent-stdin", "--parent-stdin"]] {
            assert_eq!(
                resident_args("engine", &words(rest)),
                Err("engine --resident: unexpected arguments\nusage: engine --resident [--parent-stdin]".to_string())
            );
        }
    }
}
