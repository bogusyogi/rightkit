//! Supervision of one resident engine by a desktop host: start it as an owned child, adopt the
//! engine that already holds the claim, restart it after a crash, and report what it is doing from
//! the records it writes. The host names the files, sets the timings and words the states.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_child_process::{
    AdoptedIdentity, JobAssignmentFailure, JobAssignmentMode, OwnedChild, OwnedCommand,
    ProcessPriority, ProcessQuery, ReapOutcome,
};
use serde_json::Value;

use crate::crash_latch;

/// Timings and file names. All files live in the directory [`ResidentHost::state_dir`] returns.
#[derive(Clone, Copy, Debug)]
pub struct ResidentConfig {
    pub restart_every: Duration,
    /// A child that stays up this long clears its run count.
    pub stable: Duration,
    pub stop_bound: Duration,
    /// How long a child gets to leave after its stdin closes.
    pub drain: Duration,
    /// The exit code of an engine that found another one holding the claim.
    pub exit_taken: i32,
    pub claim_retry: Duration,
    pub restart_claim_retry: Duration,
    pub restart_claim_window: Duration,
    pub max_runs: u32,
    pub exhausted_retry: Duration,
    /// How old a record's `updated_ms` may be before it says nothing.
    pub fresh: Duration,
    pub max_record_bytes: usize,
    pub resident_file: &'static str,
    /// The record of another process that runs the engine's services, with `role` `hub`.
    pub hub_file: &'static str,
    pub latch_file: &'static str,
    pub stop_marker: &'static str,
    pub restart_thread: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ResidentStatus {
    /// Nothing has been decided yet.
    #[default]
    Unset,
    Running,
    Stalled,
    /// No engine, but the hub record says its services run.
    HubServices,
    NotRegistered,
    Paused {
        seconds: u64,
    },
    NotInstalled,
    /// Its starts are used up; the next one is at [`ResidentSupervisor::next_try_ms`], or sooner
    /// when the program file changes.
    Exhausted,
    Unreadable(String),
}

impl ResidentStatus {
    fn holds(&self) -> bool {
        !matches!(
            self,
            Self::Paused { .. } | Self::NotInstalled | Self::Exhausted | Self::Unreadable(_)
        )
    }

    /// The status as a host publishes it to other processes, which read these words; empty while
    /// nothing is decided. `executable` is the engine's file name, `name` what the host calls it
    /// and `starts` the runs after which it is given up ([`ResidentConfig::max_runs`]).
    pub fn published(&self, executable: &str, name: &str, starts: u32) -> String {
        match self {
            Self::Unset => String::new(),
            Self::Running => "running".to_string(),
            Self::Stalled => "stalled: the engine is not answering".to_string(),
            Self::HubServices => "hub running services".to_string(),
            Self::NotRegistered => "not-registered".to_string(),
            Self::Paused { seconds } => {
                format!("paused: engine paused after crashes, retrying in {seconds} s")
            }
            Self::NotInstalled => format!("failed: {executable} is not installed"),
            Self::Exhausted => {
                format!("failed: the {name} did not stay running after {starts} starts")
            }
            Self::Unreadable(error) => {
                let what = "failed: the engine's state could not be read";
                let line = reason_line(error, 120);
                if line.is_empty() {
                    what.to_string()
                } else {
                    format!("{what} ({line})")
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResidentEvent {
    AdoptedStale,
    AdoptedExited,
    ChildExited { code: Option<i32> },
    Stale,
    Adopted { pid: u32 },
    ClaimHeld { holder: Option<(u32, String)> },
    ChildExitedUnrequested,
    ExhaustedRetry,
    ChildStarted,
    Leftovers { count: usize },
    SweepFailed { reason: String },
    AdoptedStopped { confirmed: bool },
    ChildStopped { confirmed: bool, killed: bool },
    ChildStopKilled,
    RestartRequested { running: bool },
    RestartFailed { reason: String },
}

pub trait ResidentHost: Send + Sync + 'static {
    /// The installed engine, or `None` when there is none.
    fn engine_path(&self) -> Option<PathBuf>;
    fn state_dir(&self) -> Option<PathBuf>;
    /// Starts the engine as an owned child with its stdin piped. `None` when it could not start.
    fn spawn(&self, engine: &Path) -> Option<OwnedChild>;
    /// Another process's engine was taken over.
    fn adopted(&self, pid: u32);
    /// The status changed to `status`. Called with the supervisor's lock held.
    fn status_changed(&self, status: &ResidentStatus);
    /// The engine entered a crash pause. Called once per pause.
    fn paused(&self, seconds: u64);
    fn event(&self, event: ResidentEvent);
    /// Bytes read from the resident record.
    fn record_read(&self, bytes: u64);
}

struct State {
    status: ResidentStatus,
    child: Option<OwnedChild>,
    child_runs: u32,
    child_started: Option<Instant>,
    child_next: Option<Instant>,
    child_clean: bool,
    child_started_ms: u64,
    /// When the next try after used-up runs is due, also as Unix milliseconds.
    exhausted_until: Option<(Instant, u64)>,
    /// The program file's change time when the quick retries ran out.
    gave_up_program: Option<SystemTime>,
    /// Retries already made after the runs were used up.
    exhausted_rounds: u32,
    adopted: Option<AdoptedIdentity>,
    restarting: bool,
    restart_requested: Option<Instant>,
}

struct ClaimHolder {
    identity: AdoptedIdentity,
    label: String,
    ours: bool,
}

pub struct ResidentSupervisor<H: ResidentHost> {
    host: H,
    config: ResidentConfig,
    revive_every: Duration,
    state: Mutex<State>,
    quitting: AtomicBool,
    supervising: AtomicBool,
    /// Unix milliseconds of the next start while exhausted, else 0.
    next_try: AtomicU64,
}

/// How long after giving up an engine gets one more start.
pub const REVIVE_EVERY: Duration = Duration::from_secs(24 * 3600);

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// How many times a host retries an engine whose runs are used up before it stops for good.
pub const EXHAUSTED_RETRIES: u32 = 3;

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn wait_words(seconds: u64) -> String {
    match seconds {
        3600.. => format!("{} h", seconds.div_ceil(3600)),
        60.. => format!("{} min", seconds.div_ceil(60)),
        _ => format!("{seconds} s"),
    }
}

fn parse(bytes: &[u8], max: usize) -> Option<Value> {
    if bytes.len() > max {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

/// The pid and time of a record young enough to speak for a live process, not yet checked to be
/// alive.
fn fresh_pid(value: &Value, min_pid: f64, now_ms: u64, fresh: Duration) -> Option<u32> {
    let pid = value.get("pid").and_then(Value::as_f64)?;
    let ts = value.get("updated_ms").and_then(Value::as_f64)?;
    if pid < min_pid || pid > f64::from(u32::MAX) || ts < 0.0 {
        return None;
    }
    let age = u128::from(now_ms).saturating_sub(ts as u128);
    (age <= fresh.as_millis()).then_some(pid as u32)
}

fn state_text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get("state")?.get(key)?.as_str()
}

fn latch_pause(value: &Value, supervisor: u32, now_ms: u64) -> Option<u64> {
    let whole = |value: &Value| value.as_f64().map(|number| number as u64);
    if value.get("version").and_then(whole) != Some(crash_latch::FILE_VERSION)
        || value.get("pid").and_then(whole) != Some(u64::from(supervisor))
    {
        return None;
    }
    let latched_until = value
        .get("latchedUntilMs")
        .and_then(whole)
        .filter(|until| *until > now_ms);
    let until = latched_until.or_else(|| {
        let last = value.get("exhaustedMs")?.as_array()?.last()?;
        let pause = u64::try_from(crash_latch::EXHAUST_PAUSE.as_millis()).ok()?;
        Some(whole(last)?.saturating_add(pause)).filter(|until| *until > now_ms)
    })?;
    Some((until - now_ms).div_ceil(1000))
}

impl<H: ResidentHost> ResidentSupervisor<H> {
    pub const fn new(host: H, config: ResidentConfig) -> Self {
        Self {
            host,
            config,
            revive_every: REVIVE_EVERY,
            state: Mutex::new(State {
                status: ResidentStatus::Unset,
                child: None,
                child_runs: 0,
                child_started: None,
                child_next: None,
                child_clean: false,
                child_started_ms: 0,
                exhausted_until: None,
                exhausted_rounds: 0,
                gave_up_program: None,
                adopted: None,
                restarting: false,
                restart_requested: None,
            }),
            quitting: AtomicBool::new(false),
            supervising: AtomicBool::new(false),
            next_try: AtomicU64::new(0),
        }
    }

    /// Replaces [`REVIVE_EVERY`].
    pub const fn revive_every(mut self, every: Duration) -> Self {
        self.revive_every = every;
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ticks once now, then every `tick` on a thread called `thread` until [`Self::terminate`].
    /// Only the first call does anything.
    pub fn supervise(
        &'static self,
        thread: &str,
        wait: &'static str,
        tick: Duration,
    ) -> std::io::Result<()> {
        if self.supervising.swap(true, Ordering::Relaxed) {
            return Ok(());
        }
        self.tick(Instant::now());
        std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || {
                while !self.quitting() {
                    rightkit_wait::named(wait).settle(tick);
                    self.tick(Instant::now());
                }
            })
            .map(drop)
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> ResidentStatus {
        self.lock().status.clone()
    }

    /// When an exhausted engine gets its next start (Unix milliseconds); `None` in any other
    /// status. Takes no lock, so [`ResidentHost::status_changed`] may ask.
    pub fn next_try_ms(&self) -> Option<u64> {
        Some(self.next_try.load(Ordering::Relaxed)).filter(|at| *at > 0)
    }

    /// [`ResidentStatus::published`] for this supervisor's status, with the time to the next try.
    /// Takes the lock [`ResidentHost::status_changed`] is called under: not to be called there.
    pub fn published(&self, executable: &str, name: &str) -> String {
        let status = self.status();
        let words = status.published(executable, name, self.config.max_runs);
        match self.next_try_ms() {
            Some(at) if status == ResidentStatus::Exhausted => {
                format!(
                    "{words}, next try in {}",
                    wait_words(at.saturating_sub(unix_ms()) / 1000)
                )
            }
            _ => words,
        }
    }

    /// Whether this host's engine is installed and running, so it is the one that runs the
    /// helpers.
    pub fn owns_engine(&self) -> bool {
        self.host.engine_path().is_some() && self.running()
    }

    /// Nothing has been decided about the engine yet.
    pub fn undecided(&self) -> bool {
        self.status() == ResidentStatus::Unset
    }

    /// Whether an engine is held and its status is not a pause or a failure.
    pub fn held(&self) -> bool {
        let state = self.lock();
        (state.child.is_some() || state.adopted.is_some()) && state.status.holds()
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.host.state_dir()?.join(name)).ok()
    }

    fn resident_record(&self) -> Option<Value> {
        let bytes = self.read(self.config.resident_file)?;
        self.host.record_read(bytes.len() as u64);
        let value = parse(&bytes, self.config.max_record_bytes)?;
        let pid = fresh_pid(&value, 1.0, unix_ms(), self.config.fresh)?;
        crate::pid_alive(pid).then_some(value)
    }

    /// Whether the engine's own record is fresh and its process is alive.
    pub fn running(&self) -> bool {
        self.resident_record().is_some()
    }

    /// `state.membrane` of a fresh resident record, when not empty.
    pub fn resident_membrane(&self) -> Option<String> {
        let value = self.resident_record()?;
        state_text(&value, "membrane")
            .filter(|status| !status.is_empty())
            .map(str::to_string)
    }

    fn hub_record(&self) -> Option<(u32, String)> {
        let bytes = self.read(self.config.hub_file)?;
        let value = parse(&bytes, self.config.max_record_bytes)?;
        if value.get("role").and_then(Value::as_str) != Some("hub") {
            return None;
        }
        let pid = fresh_pid(&value, 2.0, unix_ms(), self.config.fresh)?;
        if !crate::pid_alive(pid) {
            return None;
        }
        let membrane = state_text(&value, "membrane")
            .unwrap_or("")
            .chars()
            .take(300)
            .collect();
        Some((pid, membrane))
    }

    /// `state.membrane` of a live hub record, empty when it names none.
    pub fn hub_membrane(&self) -> Option<String> {
        self.hub_record().map(|(_, membrane)| membrane)
    }

    fn paused_seconds(&self, supervisor: u32) -> Option<u64> {
        let bytes = self.read(self.config.latch_file)?;
        let value = parse(&bytes, self.config.max_record_bytes)?;
        latch_pause(&value, supervisor, unix_ms())
    }

    fn set_status(&self, state: &mut State, status: ResidentStatus) {
        if status != ResidentStatus::Exhausted {
            self.next_try.store(0, Ordering::Relaxed);
        }
        if state.status != status {
            state.status = status;
            self.host.status_changed(&state.status);
        }
    }

    fn heartbeat(&self, state: &mut State) {
        let paused = state
            .child
            .as_ref()
            .and_then(|child| self.paused_seconds(child.id()));
        if let Some(seconds) = paused {
            if !matches!(state.status, ResidentStatus::Paused { .. }) {
                self.host.paused(seconds);
            }
            self.set_status(state, ResidentStatus::Paused { seconds });
            return;
        }
        let record = self.resident_record();
        let status = match &record {
            Some(value) if state_text(value, "phase") == Some("stalled") => ResidentStatus::Stalled,
            Some(_) => ResidentStatus::Running,
            None if self.hub_record().is_some() => ResidentStatus::HubServices,
            None => ResidentStatus::NotRegistered,
        };
        self.set_status(state, status);
    }

    fn stop_requested_since(&self, since_ms: u64) -> bool {
        let Some(bytes) = self.read(self.config.stop_marker) else {
            return false;
        };
        parse(&bytes, self.config.max_record_bytes)
            .and_then(|value| value.get("requestedMs").and_then(Value::as_f64))
            .is_some_and(|at| at >= 0.0 && at as u64 >= since_ms)
    }

    /// An engine that stayed up long enough, started here or taken over, starts the count again.
    fn settle(&self, state: &mut State, now: Instant) {
        if state
            .child_started
            .is_some_and(|at| now.saturating_duration_since(at) >= self.config.stable)
        {
            state.child_runs = 0;
            state.exhausted_rounds = 0;
            state.exhausted_until = None;
        }
    }

    /// One supervision step.
    pub fn tick(&self, now: Instant) {
        let mut state = self.lock();
        self.step(&mut state, now);
    }

    fn step(&self, state: &mut State, now: Instant) {
        if state.restarting {
            return;
        }
        if let Some(engine) = state.adopted.as_ref() {
            if alive(engine) && !self.predates_install(engine) {
                self.settle(state, now);
                self.heartbeat(state);
                return;
            }
            if alive(engine) {
                self.host.event(ResidentEvent::AdoptedStale);
                self.stop_adopted(engine);
                state.adopted = None;
                state.child_next = None;
            } else {
                self.host.event(ResidentEvent::AdoptedExited);
                state.adopted = None;
            }
        }
        if let Some(child) = state.child.as_mut() {
            match child.try_wait() {
                Ok(None) => {
                    self.settle(state, now);
                    self.heartbeat(state);
                    return;
                }
                Ok(Some(exit)) => {
                    self.host
                        .event(ResidentEvent::ChildExited { code: exit.code() });
                    state.child = None;
                    if exit.code() == Some(self.config.exit_taken) {
                        state.child_runs = state.child_runs.saturating_sub(1);
                        match self.claim_holder() {
                            Some(holder)
                                if holder.ours && self.predates_install(&holder.identity) =>
                            {
                                self.host.event(ResidentEvent::Stale);
                                self.stop_adopted(&holder.identity);
                                state.child_next = Some(now + self.config.restart_every);
                            }
                            Some(holder) if holder.ours => {
                                let pid = holder.identity.pid();
                                self.host.adopted(pid);
                                self.host.event(ResidentEvent::Adopted { pid });
                                state.adopted = Some(holder.identity);
                                self.heartbeat(state);
                                return;
                            }
                            Some(holder) => {
                                self.host.event(ResidentEvent::ClaimHeld {
                                    holder: Some((holder.identity.pid(), holder.label)),
                                });
                                state.child_next = Some(now + self.config.claim_retry);
                            }
                            None => {
                                self.host.event(ResidentEvent::ClaimHeld { holder: None });
                                let just_restarted = state.restart_requested.is_some_and(|at| {
                                    now.saturating_duration_since(at)
                                        < self.config.restart_claim_window
                                });
                                state.child_next = Some(
                                    now + if just_restarted {
                                        self.config.restart_claim_retry
                                    } else {
                                        self.config.claim_retry
                                    },
                                );
                            }
                        }
                    } else if exit.code() == Some(crash_latch::EXIT_GAVE_UP) {
                        // Its own restarts are used up: start no other until asked.
                        state.child_runs = self.config.max_runs;
                        state.exhausted_rounds = EXHAUSTED_RETRIES;
                    } else if exit.success() && self.stop_requested_since(state.child_started_ms) {
                        state.child_clean = true;
                    } else {
                        if exit.success() {
                            self.host.event(ResidentEvent::ChildExitedUnrequested);
                        }
                        state.child_next = Some(now + self.config.restart_every);
                    }
                }
                Err(error) => {
                    self.set_status(state, ResidentStatus::Unreadable(error.to_string()));
                    return;
                }
            }
        }
        if state.child_clean || self.quitting() {
            self.set_status(state, ResidentStatus::NotRegistered);
            return;
        }
        let Some(path) = self.host.engine_path() else {
            self.set_status(state, ResidentStatus::NotInstalled);
            return;
        };
        if state.child_runs >= self.config.max_runs {
            // The quick retries are bounded and each waits twice as long as the one before.
            // After the last there is one start every `revive_every`, and one at once when
            // the program file changes (an update).
            let last = state.exhausted_rounds >= EXHAUSTED_RETRIES;
            if state.exhausted_until.is_none() {
                let pause = if last {
                    state.gave_up_program = modified(&path);
                    self.revive_every
                } else {
                    self.config.exhausted_retry * 2u32.pow(state.exhausted_rounds)
                };
                let pause_ms = u64::try_from(pause.as_millis()).unwrap_or(u64::MAX);
                state.exhausted_until = Some((now + pause, unix_ms().saturating_add(pause_ms)));
            }
            let (until, next_try_ms) = state.exhausted_until.unwrap_or((now, 0));
            let updated = last && modified(&path) != state.gave_up_program;
            if now < until && !updated {
                self.next_try.store(next_try_ms, Ordering::Relaxed);
                self.set_status(state, ResidentStatus::Exhausted);
                return;
            }
            self.host.event(ResidentEvent::ExhaustedRetry);
            if !last {
                state.exhausted_rounds += 1;
            }
            state.exhausted_until = None;
            state.child_runs = self.config.max_runs.saturating_sub(1);
        }
        if state.child_next.is_some_and(|at| now < at) {
            self.heartbeat(state);
            return;
        }
        state.child_runs += 1;
        state.child_next = None;
        self.sweep_leftovers(&path);
        match self.host.spawn(&path) {
            Some(child) => {
                self.host.event(ResidentEvent::ChildStarted);
                state.child = Some(child);
                state.child_started = Some(now);
                state.child_started_ms = unix_ms();
            }
            None => state.child_next = Some(now + self.config.restart_every),
        }
        self.heartbeat(state);
    }

    fn claim_holder(&self) -> Option<ClaimHolder> {
        if let Some(identity) = self
            .hub_record()
            .and_then(|(pid, _)| std::num::NonZeroU32::new(pid))
            .and_then(|pid| AdoptedIdentity::capture(pid).ok().flatten())
        {
            return Some(ClaimHolder {
                identity,
                label: "hub".to_string(),
                ours: false,
            });
        }
        let bytes = self.read(self.config.resident_file)?;
        let value = parse(&bytes, self.config.max_record_bytes)?;
        let pid = value.get("pid").and_then(Value::as_f64)?;
        if !(2.0..=f64::from(u32::MAX)).contains(&pid) {
            return None;
        }
        let label: String = state_text(&value, "service")
            .unwrap_or("unknown")
            .chars()
            .take(64)
            .collect();
        let pid = std::num::NonZeroU32::new(pid as u32)?;
        let identity = AdoptedIdentity::capture(pid).ok()??;
        let ours = match (identity.exe(), self.host.engine_path()) {
            (Some(exe), Some(engine)) => {
                match (std::fs::canonicalize(exe), std::fs::canonicalize(engine)) {
                    (Ok(exe), Ok(engine)) => exe == engine,
                    _ => false,
                }
            }
            _ => false,
        };
        Some(ClaimHolder {
            identity,
            label,
            ours,
        })
    }

    fn predates_install(&self, engine: &AdoptedIdentity) -> bool {
        let (Some(started), Some(path), Some(exe)) =
            (engine.start_time(), self.host.engine_path(), engine.exe())
        else {
            return false;
        };
        match (std::fs::canonicalize(exe), std::fs::canonicalize(&path)) {
            (Ok(exe), Ok(installed)) if exe == installed => {}
            _ => return false,
        }
        let secs = |time: SystemTime| time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
        let Some(written) = std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(secs)
        else {
            return false;
        };
        secs(started).is_some_and(|started| started < written)
    }

    fn sweep_leftovers(&self, engine: &Path) {
        let query = ProcessQuery::new().exe(engine);
        let Ok(found) = rightkit_child_process::find_processes(&query) else {
            return;
        };
        let me = std::process::id();
        let holder = self
            .claim_holder()
            .filter(|h| h.ours && !self.predates_install(&h.identity));
        let doomed: Vec<_> = found
            .iter()
            .filter(|process| process.pid() != me)
            .filter(|process| holder.is_none() || self.predates_install(process.identity()))
            .map(|process| process.identity().clone())
            .filter(alive)
            .collect();
        if doomed.is_empty() {
            return;
        }
        self.host.event(ResidentEvent::Leftovers {
            count: doomed.len(),
        });
        if let Err(error) = rightkit_child_process::sweep(&doomed, self.config.stop_bound) {
            self.host.event(ResidentEvent::SweepFailed {
                reason: error.to_string(),
            });
        }
    }

    fn stop_adopted(&self, engine: &AdoptedIdentity) {
        if !alive(engine) {
            return;
        }
        let confirmed = engine
            .quit_gracefully(self.config.stop_bound)
            .unwrap_or(false);
        self.host.event(ResidentEvent::AdoptedStopped { confirmed });
    }

    fn stop_child(&self, mut child: OwnedChild) {
        child.close_stdin();
        if matches!(child.wait_timeout(self.config.drain), Ok(Some(_))) {
            self.host.event(ResidentEvent::ChildStopped {
                confirmed: true,
                killed: false,
            });
            return;
        }
        self.host.event(ResidentEvent::ChildStopKilled);
        let confirmed = matches!(
            child.terminate_tree_bounded(self.config.stop_bound),
            Ok(ReapOutcome::Exited(_))
        );
        self.host.event(ResidentEvent::ChildStopped {
            confirmed,
            killed: true,
        });
    }

    /// Stops the held engine and starts no other one.
    pub fn terminate(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        let (child, adopted) = {
            let mut state = self.lock();
            (state.child.take(), state.adopted.take())
        };
        if let Some(child) = child {
            self.stop_child(child);
        }
        if let Some(engine) = adopted {
            self.stop_adopted(&engine);
        }
    }

    /// Stops the held engine on a thread of its own, then starts a new one.
    pub fn restart(&'static self) {
        if self.quitting() {
            return;
        }
        let (child, adopted) = {
            let mut state = self.lock();
            if state.restarting {
                return;
            }
            state.restarting = true;
            state.restart_requested = Some(Instant::now());
            state.child_runs = 0;
            state.exhausted_rounds = 0;
            state.exhausted_until = None;
            state.child_clean = false;
            state.child_next = None;
            (state.child.take(), state.adopted.take())
        };
        self.host.event(ResidentEvent::RestartRequested {
            running: child.is_some() || adopted.is_some(),
        });
        let spawned = std::thread::Builder::new()
            .name(self.config.restart_thread.into())
            .spawn(move || {
                if let Some(child) = child {
                    self.stop_child(child);
                }
                if let Some(engine) = adopted {
                    self.stop_adopted(&engine);
                }
                let mut state = self.lock();
                state.restarting = false;
                self.step(&mut state, Instant::now());
            });
        if let Err(error) = spawned {
            self.lock().restarting = false;
            self.host.event(ResidentEvent::RestartFailed {
                reason: error.to_string(),
            });
        }
    }
}

/// The file at `relative` to the folder of the running program, or `None` when it is not there.
pub fn installed_beside(relative: &Path) -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.parent()?.join(relative);
    path.is_file().then_some(path)
}

/// Starts an engine as a [`ResidentHost::spawn`] child: stdin piped to tie it to this process,
/// output discarded, below normal priority, in a job where one can be had. `unassigned` gets the
/// child's process id and each job that refused it.
pub fn spawn_engine(
    engine: &Path,
    args: &[&str],
    mut unassigned: impl FnMut(u32, &JobAssignmentFailure),
) -> std::io::Result<OwnedChild> {
    let mut command = rightkit_child_process::command_std(engine);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut owned = OwnedCommand::from_command(command);
    owned
        .process_priority(ProcessPriority::BelowNormal)
        .job_assignment_mode(JobAssignmentMode::BestEffort);
    let child = owned.spawn()?;
    for failure in child.job_assignment_failures() {
        unassigned(child.id(), failure);
    }
    Ok(child)
}

/// The first line of `detail`, trimmed and cut to `most` characters.
pub fn reason_line(detail: &str, most: usize) -> String {
    let line = detail.lines().next().unwrap_or("").trim();
    line.chars().take(most).collect()
}

fn alive(engine: &AdoptedIdentity) -> bool {
    engine.is_running().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_status_is_published_in_the_words_other_processes_read() {
        let say = |status: ResidentStatus| status.published("a.exe", "agent", 5);
        assert_eq!(say(ResidentStatus::Unset), "");
        assert_eq!(say(ResidentStatus::Running), "running");
        assert_eq!(
            say(ResidentStatus::Paused { seconds: 3 }),
            "paused: engine paused after crashes, retrying in 3 s"
        );
        assert_eq!(
            say(ResidentStatus::NotInstalled),
            "failed: a.exe is not installed"
        );
        assert_eq!(
            say(ResidentStatus::Exhausted),
            "failed: the agent did not stay running after 5 starts"
        );
        assert_eq!(wait_words(2 * 3600), "2 h");
        assert_eq!(wait_words(61), "2 min");
        assert_eq!(wait_words(5), "5 s");
        assert_eq!(
            say(ResidentStatus::Unreadable("  denied \nmore".to_string())),
            "failed: the engine's state could not be read (denied)"
        );
        assert_eq!(
            say(ResidentStatus::Unreadable(String::new())),
            "failed: the engine's state could not be read"
        );
    }

    #[test]
    fn a_record_speaks_only_while_fresh_and_in_range() {
        let fresh = Duration::from_secs(30);
        let record = json!({ "pid": 7, "updated_ms": 100_000 });
        assert_eq!(fresh_pid(&record, 2.0, 130_000, fresh), Some(7));
        assert_eq!(fresh_pid(&record, 2.0, 130_001, fresh), None);
        let low = json!({ "pid": 1, "updated_ms": 100_000 });
        assert_eq!(fresh_pid(&low, 1.0, 100_000, fresh), Some(1));
        assert_eq!(fresh_pid(&low, 2.0, 100_000, fresh), None);
    }

    #[test]
    fn a_latch_pauses_only_its_own_supervisor() {
        let latch = json!({
            "version": crash_latch::FILE_VERSION, "pid": 9, "latchedUntilMs": 12_500,
        });
        assert_eq!(latch_pause(&latch, 9, 10_000), Some(3));
        assert_eq!(latch_pause(&latch, 8, 10_000), None);
        assert_eq!(latch_pause(&latch, 9, 12_500), None);
    }

    #[test]
    fn an_oversize_record_is_refused() {
        assert!(parse(b"{}", 2).is_some());
        assert!(parse(b"{ }", 2).is_none());
    }
}

#[cfg(all(test, unix))]
mod gives_up_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Dying {
        args: &'static [&'static str],
        dir: PathBuf,
        spawns: AtomicUsize,
        at: Mutex<Vec<Instant>>,
    }

    impl ResidentHost for &'static Dying {
        fn engine_path(&self) -> Option<PathBuf> {
            Some(self.dir.join("engine"))
        }
        fn state_dir(&self) -> Option<PathBuf> {
            Some(self.dir.clone())
        }
        fn spawn(&self, engine: &Path) -> Option<OwnedChild> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            self.at.lock().unwrap().push(Instant::now());
            spawn_engine(engine, self.args, |_, _| {}).ok()
        }
        fn adopted(&self, _: u32) {}
        fn status_changed(&self, _: &ResidentStatus) {}
        fn paused(&self, _: u64) {}
        fn event(&self, _: ResidentEvent) {}
        fn record_read(&self, _: u64) {}
    }

    fn run_for(supervisor: &ResidentSupervisor<&'static Dying>, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            supervisor.tick(Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn supervisor(
        program: &str,
        args: &'static [&'static str],
        revive: Duration,
    ) -> (
        tempfile::TempDir,
        &'static Dying,
        &'static ResidentSupervisor<&'static Dying>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        // A real program under its own path, so the leftover sweep sees only it.
        std::fs::copy(program, temp.path().join("engine")).unwrap();
        // macOS 27 kills a copy of a system program at once, whatever it would answer. Signed again, it runs.
        #[cfg(target_os = "macos")]
        assert!(std::process::Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(temp.path().join("engine"))
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success());
        let host: &'static Dying = Box::leak(Box::new(Dying {
            args,
            dir: temp.path().to_path_buf(),
            spawns: AtomicUsize::new(0),
            at: Mutex::new(Vec::new()),
        }));
        let supervisor: &'static ResidentSupervisor<&'static Dying> = Box::leak(Box::new(
            ResidentSupervisor::new(
                host,
                ResidentConfig {
                    restart_every: Duration::from_millis(5),
                    stable: Duration::from_secs(60),
                    stop_bound: Duration::from_secs(1),
                    drain: Duration::from_secs(1),
                    exit_taken: 75,
                    claim_retry: Duration::from_secs(1),
                    restart_claim_retry: Duration::from_millis(5),
                    restart_claim_window: Duration::from_secs(1),
                    max_runs: 3,
                    exhausted_retry: Duration::from_millis(100),
                    fresh: Duration::from_secs(30),
                    max_record_bytes: 4096,
                    resident_file: "resident.json",
                    hub_file: "hub.json",
                    latch_file: "latch.json",
                    stop_marker: "stop.json",
                    restart_thread: "test-restart",
                },
            )
            .revive_every(revive),
        ));
        (temp, host, supervisor)
    }

    #[test]
    fn a_child_that_keeps_dying_is_given_up_with_growing_pauses_until_retried() {
        let (_temp, host, supervisor) = supervisor("/bin/sh", &["-c", "exit 1"], REVIVE_EVERY);
        run_for(supervisor, Duration::from_secs(3));
        assert_eq!(
            host.spawns.load(Ordering::SeqCst),
            6,
            "3 starts and 3 retries"
        );
        assert_eq!(supervisor.status(), ResidentStatus::Exhausted);
        {
            let at = host.at.lock().unwrap();
            let pauses: Vec<Duration> = (3..6).map(|i| at[i] - at[i - 1]).collect();
            assert!(pauses[0] >= Duration::from_millis(100), "{pauses:?}");
            assert!(pauses[1] >= Duration::from_millis(200), "{pauses:?}");
            assert!(pauses[2] >= Duration::from_millis(400), "{pauses:?}");
        }
        assert_eq!(
            supervisor.published("engine", "agent"),
            "failed: the agent did not stay running after 3 starts, next try in 24 h"
        );
        // One retry resets it: a fresh set of starts.
        supervisor.restart();
        run_for(supervisor, Duration::from_millis(400));
        assert!(host.spawns.load(Ordering::SeqCst) > 6);
    }

    #[test]
    fn an_engine_taken_over_that_stays_up_starts_the_count_again() {
        let (_temp, _host, supervisor) = supervisor("/bin/sh", &["-c", "exit 1"], REVIVE_EVERY);
        let now = Instant::now();
        {
            let mut state = supervisor.lock();
            let own = std::num::NonZeroU32::new(std::process::id()).unwrap();
            state.adopted = AdoptedIdentity::capture(own).unwrap();
            state.child_started = Some(now);
            state.child_runs = 3;
            state.exhausted_rounds = EXHAUSTED_RETRIES;
        }
        supervisor.tick(now + Duration::from_secs(59));
        assert_eq!(supervisor.lock().child_runs, 3);
        supervisor.tick(now + Duration::from_secs(60));
        let state = supervisor.lock();
        assert_eq!((state.child_runs, state.exhausted_rounds), (0, 0));
    }

    #[test]
    fn an_engine_that_gave_up_is_not_started_again() {
        let (_temp, host, supervisor) = supervisor("/bin/sh", &["-c", "exit 72"], REVIVE_EVERY);
        run_for(supervisor, Duration::from_secs(1));
        assert_eq!(host.spawns.load(Ordering::SeqCst), 1);
        assert_eq!(supervisor.status(), ResidentStatus::Exhausted);
    }

    #[test]
    fn after_giving_up_it_gets_one_start_per_period_and_one_at_once_after_an_update() {
        let (temp, host, supervisor) =
            supervisor("/bin/sh", &["-c", "exit 72"], Duration::from_millis(600));
        let spawns = || host.spawns.load(Ordering::SeqCst);
        run_for(supervisor, Duration::from_millis(200));
        assert_eq!(spawns(), 1);
        // One start per period, and no round of quick retries after it fails.
        run_for(supervisor, Duration::from_millis(700));
        assert_eq!(spawns(), 2);
        // The program file changes: one start at once.
        let file = std::fs::File::options()
            .append(true)
            .open(temp.path().join("engine"))
            .unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        drop(file);
        run_for(supervisor, Duration::from_millis(200));
        assert_eq!(spawns(), 3);
        assert_eq!(supervisor.status(), ResidentStatus::Exhausted);
    }
}
