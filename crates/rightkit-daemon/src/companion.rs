//! A desktop host's supervision of one companion daemon: the newest installed copy that opens its
//! store, a wait for another owner to hand over, adoption, the restart latch with its cause line,
//! the status word, the memory cap, the stderr log and the host's periodic chores.

use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rightkit_child_process::adopted_stop::stop_adopted;
use rightkit_child_process::{
    HealthPolicy, JobAssignmentMode, OwnedCommand, RestartMode, RestartPolicy,
};
use rightkit_logs::{capture_stderr, Level, RotatingTextWriter};
use rightkit_system_monitor::child_cap::{ChildCapWatch, ChildStep};
use rightkit_system_monitor::memory_guard as guard;
use serde_json::{json, Value};

use crate::supervisor::{
    supervise, SupervisorConfig, SupervisorEvent, SupervisorEventFn, SupervisorHandle,
};
use crate::tool_copies::{self, parse_version, ChosenCopy};
use crate::tool_handover::{last_plain_line, wait_while, Ownership};
use crate::{AdoptOrSpawn, PrivateChild, ServiceRecord, Suite};

/// A periodic job run by the housekeeping loop, the first time at once.
pub struct Chore {
    pub every: Duration,
    /// Run on its own thread, never twice at once.
    pub background: bool,
    pub run: fn(),
    busy: AtomicBool,
}

impl Chore {
    pub const fn new(every: Duration, background: bool, run: fn()) -> Chore {
        Chore {
            every,
            background,
            run,
            busy: AtomicBool::new(false),
        }
    }
}

/// The host's values for one companion.
pub struct CompanionSpec {
    /// The first segment of every event name and the subject of error texts.
    pub name: &'static str,
    /// The service id the companion claims under its state folder.
    pub service: &'static str,
    /// The program's file name.
    pub binary: &'static str,
    pub env_allowlist: &'static [&'static str],
    pub serve_args: &'static [&'static str],
    /// A command that exits 0 or 3 when this copy opens the store.
    pub probe_args: &'static [&'static str],
    /// In the probe's stderr: the store is newer than this copy.
    pub store_newer: &'static str,
    pub housekeeping_thread: &'static str,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    /// Exits inside `exit_window` that latch the supervisor.
    pub latch_exits: u32,
    pub exit_window: Duration,
    pub log_cap: u64,
    pub poll: Duration,
    pub startup_timeout: Duration,
    pub unhealthy_after: u32,
    pub stop_grace: Duration,
    pub handover_wait: Duration,
    pub lost_ownership_within: Duration,
    pub lost_ownership_wait: Duration,
    pub lost_ownership_max: u32,
    pub handover_check: Duration,
    pub housekeeping_poll: Duration,
    pub cap_cooldown: Duration,
    pub cap_restart_window: Duration,
    pub cap_restarts_in_window: usize,
    pub copy_probe_timeout: Duration,
    pub chores: &'static [Chore],
}

/// What only the host knows.
pub trait CompanionHost: Send + Sync + 'static {
    fn log(&self, level: Level, event: &str, fields: Value);
    /// The companion's state folder.
    fn state_dir(&self) -> Option<PathBuf>;
    /// The folder of shared copies.
    fn shared_root(&self) -> Option<PathBuf>;
    /// Whether a shared copy may be run, judged without running it. `Ok` is the path that was checked
    /// and is run; `Err` says why not.
    fn trusted(&self, copy: &Path) -> Result<PathBuf, String>;
    /// `HOME` for the companion on Unix.
    fn home(&self) -> PathBuf;
    /// Where the companion's stderr is kept.
    fn log_path(&self) -> Option<PathBuf>;
    /// The memory cap in bytes; `None` while the guard is off.
    fn memory_cap(&self) -> Option<u64>;
    fn step_failed(&self, event: &str, error: io::Error);
    /// A step whose failure matters only when it is not "not found".
    fn gone(&self, step: &str, result: io::Result<()>);
    fn thread_ended(&self, step: &str, result: std::thread::Result<()>);
    /// The status word or the companion's pid may have changed.
    fn changed(&self) {}
}

/// One `static` per companion.
pub struct Companion<H: CompanionHost> {
    spec: CompanionSpec,
    host: H,
    /// The running child's pid, 0 with none. The host owns it so others can read it.
    pid: &'static AtomicU32,
    status: Mutex<String>,
    supervision: Mutex<Option<SupervisorHandle>>,
    ownership: Ownership,
    stopping: AtomicBool,
    adopted: AtomicBool,
    cap_restarts: AtomicU32,
}

/// The started housekeeping; [`Running::shutdown`] stops it and the supervision.
pub struct Running<H: CompanionHost> {
    companion: &'static Companion<H>,
    stop: Arc<AtomicBool>,
    housekeeper: Option<JoinHandle<()>>,
}

impl<H: CompanionHost> Running<H> {
    pub fn shutdown(mut self) {
        self.companion.stopping.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.housekeeper.take() {
            thread.thread().unpark();
            self.companion
                .host
                .thread_ended("supervisor_join", thread.join());
        }
        let handle = self.companion.supervision().take();
        if let Some(handle) = handle {
            handle.stop();
        }
    }
}

impl<H: CompanionHost> Companion<H> {
    pub const fn new(spec: CompanionSpec, host: H, pid: &'static AtomicU32) -> Companion<H> {
        Companion {
            spec,
            host,
            pid,
            status: Mutex::new(String::new()),
            supervision: Mutex::new(None),
            ownership: Ownership::new(),
            stopping: AtomicBool::new(false),
            adopted: AtomicBool::new(false),
            cap_restarts: AtomicU32::new(0),
        }
    }

    fn log(&self, level: Level, event: &str, fields: Value) {
        self.host
            .log(level, &format!("{}.{event}", self.spec.name), fields);
    }

    fn info(&self, event: &str, fields: Value) {
        self.log(Level::Info, event, fields);
    }

    fn warn(&self, event: &str, fields: Value) {
        self.log(Level::Warn, event, fields);
    }

    pub fn supervising(&self) -> bool {
        self.supervision().is_some()
    }

    pub fn start(&'static self) -> Option<Running<H>> {
        self.set_status("starting");
        self.stopping.store(false, Ordering::SeqCst);
        *self.supervision() = self.start_supervisor();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let housekeeper = match std::thread::Builder::new()
            .name(self.spec.housekeeping_thread.into())
            .spawn(move || self.housekeeping(&flag))
        {
            Ok(thread) => Some(thread),
            Err(error) => {
                self.warn("supervisor_failed", json!({ "error": error.to_string() }));
                None
            }
        };
        Some(Running {
            companion: self,
            stop,
            housekeeper,
        })
    }

    fn supervision(&self) -> MutexGuard<'_, Option<SupervisorHandle>> {
        self.supervision.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `starting`, `running`, `stopped`, `not installed`, `unavailable: ..` or `latched: ..`.
    pub fn status(&self) -> String {
        let current = self
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if current.is_empty() {
            "starting".to_string()
        } else {
            current
        }
    }

    pub fn restart(&'static self) {
        self.info(
            "restart_requested",
            json!({ "installed": self.any_copy_installed() }),
        );
        let mut slot = self.supervision();
        if let Some(handle) = slot.as_ref() {
            handle.restart_now();
        } else if !self.stopping.load(Ordering::SeqCst) {
            *slot = self.start_supervisor();
        }
    }

    fn set_status(&self, status: &str) {
        let mut slot = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_str() != status {
            *slot = status.to_string();
            drop(slot);
            self.host.changed();
        }
    }

    /// The copy beside this program.
    pub fn locate(&self) -> Option<PathBuf> {
        tool_copies::beside_program(self.spec.binary)
    }

    fn log_writer(&self) -> Option<Arc<RotatingTextWriter>> {
        let path = self.host.log_path()?;
        if let Some(parent) = path.parent() {
            self.host
                .gone("create_dir_all", std::fs::create_dir_all(parent));
        }
        Some(Arc::new(
            RotatingTextWriter::new(path, self.spec.log_cap).with_rotate_on_open(true),
        ))
    }

    fn spawn(&self, binary: &Path) -> io::Result<PrivateChild> {
        let mut owned = OwnedCommand::new(binary);
        owned
            .env_allowlist_with_defaults(self.spec.env_allowlist)
            .job_assignment_mode(JobAssignmentMode::BestEffort);
        #[cfg(windows)]
        owned.process_priority(rightkit_child_process::ProcessPriority::BelowNormal);
        #[cfg(unix)]
        owned.command_mut().env("HOME", self.host.home());
        let log = self.log_writer();
        owned
            .command_mut()
            .args(self.spec.serve_args)
            .stdout(Stdio::null())
            .stderr(if log.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        let mut child = PrivateChild::spawn(owned)?;
        if let (Some(writer), Some(stderr)) = (log, child.child_mut().take_stderr()) {
            if let Err(error) = capture_stderr(stderr, writer, "") {
                self.host
                    .step_failed(&format!("{}.capture_stderr_failed", self.spec.name), error);
            }
        }
        Ok(child)
    }

    fn run_copy(&self, binary: &Path, args: &[&str]) -> Option<(Option<i32>, String, String)> {
        let mut owned = OwnedCommand::new(binary);
        owned.env_allowlist_with_defaults(self.spec.env_allowlist);
        #[cfg(unix)]
        owned.command_mut().env("HOME", self.host.home());
        owned.command_mut().args(args);
        let options = rightkit_child_process::CaptureOptions::new()
            .timeout(self.spec.copy_probe_timeout)
            .stdout_cap(64 * 1024)
            .stderr_cap(16 * 1024);
        let done = rightkit_child_process::run_command_capture(owned, None, &options).ok()?;
        if done.timed_out {
            return None;
        }
        Some((
            done.status.code(),
            String::from_utf8_lossy(&done.stdout.bytes).into_owned(),
            String::from_utf8_lossy(&done.stderr.bytes).into_owned(),
        ))
    }

    /// The shared copies the host trusts. One it does not trust counts as absent.
    fn shared_copies(&self) -> Vec<(Vec<u64>, PathBuf)> {
        let copies = self
            .host
            .shared_root()
            .map(|root| tool_copies::shared_copies(&root, self.spec.binary))
            .unwrap_or_default();
        copies
            .into_iter()
            .filter_map(|(version, path)| match self.host.trusted(&path) {
                Ok(checked) => Some((version, checked)),
                Err(detail) => {
                    self.warn(
                        "copy_refused",
                        json!({ "path": path.to_string_lossy(), "reason": "untrusted", "detail": detail }),
                    );
                    None
                }
            })
            .collect()
    }

    fn opens_store(&self, binary: &Path) -> bool {
        match self.run_copy(binary, self.spec.probe_args) {
            Some((Some(0 | 3), _, stderr)) => !stderr.contains(self.spec.store_newer),
            _ => false,
        }
    }

    fn any_copy_installed(&self) -> bool {
        self.locate().is_some() || !self.shared_copies().is_empty()
    }

    fn choose_copy(&self) -> ChosenCopy {
        tool_copies::choose_copy(
            self.shared_copies(),
            self.locate(),
            |path| {
                self.run_copy(path, &["--version"])
                    .and_then(|(_, out, _)| parse_version(out.trim()))
            },
            |path| self.opens_store(path),
            |path| {
                self.warn(
                    "copy_refused",
                    json!({ "path": path.to_string_lossy(), "reason": "store_newer_or_unrunnable" }),
                )
            },
        )
    }

    fn adoptable_host(&self) -> Option<ServiceRecord> {
        let suite = Suite::at(self.host.state_dir()?).ok()?;
        match crate::try_adopt_or_spawn(&suite, self.spec.service) {
            Ok(AdoptOrSpawn::Adopt(record)) => Some(record),
            _ => None,
        }
    }

    fn latch(&self) {
        let cause = self.last_error_line();
        self.warn(
            "latched",
            json!({ "exits": self.spec.latch_exits, "cause": cause }),
        );
        let mut status = format!(
            "latched: exited {} times in {} s",
            self.spec.latch_exits,
            self.spec.exit_window.as_secs()
        );
        if let Some(cause) = cause {
            status.push_str(": ");
            status.push_str(&cause);
        }
        self.set_status(&status);
    }

    fn last_error_line(&self) -> Option<String> {
        let path = self.host.log_path()?;
        let tail = rightkit_logs::tail_bytes(&path, 8192).ok()?;
        last_plain_line(&tail, 200)
    }

    fn restart_policy(&self) -> Result<RestartPolicy, String> {
        RestartPolicy::new(
            RestartMode::Automatic,
            self.spec.latch_exits - 1,
            self.spec.exit_window,
            self.spec.base_backoff,
            self.spec.max_backoff,
        )
        .map_err(|error| {
            format!(
                "the {} restart policy constants are invalid: {error}",
                self.spec.name
            )
        })
    }

    fn health_policy(&self) -> Result<HealthPolicy, String> {
        HealthPolicy::new(self.spec.startup_timeout, self.spec.unhealthy_after).map_err(|error| {
            format!(
                "the {} health policy constants are invalid: {error}",
                self.spec.name
            )
        })
    }

    fn probe(&'static self) -> impl FnMut(&PrivateChild) -> bool + Send + 'static {
        move |child| {
            if self.host.state_dir().is_none() {
                return true;
            }
            self.adoptable_host()
                .is_some_and(|record| record.pid == child.child().id())
        }
    }

    fn on_event(&'static self) -> SupervisorEventFn {
        Arc::new(move |event: &SupervisorEvent| {
            match event {
                SupervisorEvent::Started { pid, .. } => {
                    self.ownership.started();
                    self.pid.store(*pid, Ordering::SeqCst);
                    self.adopted.store(false, Ordering::SeqCst);
                    self.info("started", json!({ "pid": pid }));
                    self.set_status("starting");
                }
                SupervisorEvent::Ready { .. } => {
                    self.ownership.ready();
                    self.set_status("running");
                }
                SupervisorEvent::Exited { code, success, .. } => {
                    self.pid.store(0, Ordering::SeqCst);
                    self.adopted.store(false, Ordering::SeqCst);
                    self.info(
                    "exited",
                    json!({ "code": code.map_or_else(|| "signal".to_string(), |code| code.to_string()) }),
                );
                    if let Some(count) = self
                        .ownership
                        .exited(*success, self.spec.lost_ownership_within)
                    {
                        self.warn(
                        "lost_ownership",
                        json!({ "consecutive": count, "wait_s": self.spec.lost_ownership_wait.as_secs() }),
                    );
                    }
                }
                SupervisorEvent::Unhealthy {
                    consecutive_failures,
                    ..
                } => self.warn(
                    "unhealthy",
                    json!({ "consecutive_failures": consecutive_failures }),
                ),
                SupervisorEvent::StartupTimedOut { .. } => self.warn(
                    "startup_timed_out",
                    json!({ "after_s": self.spec.startup_timeout.as_secs() }),
                ),
                SupervisorEvent::LaunchFailed { error } => {
                    self.warn("spawn_failed", json!({ "error": error }));
                }
                SupervisorEvent::RestartScheduled { .. } => self.set_status("starting"),
                SupervisorEvent::Exhausted => self.latch(),
                SupervisorEvent::Stopped => {
                    if !self.status().starts_with("latched") {
                        self.set_status("stopped");
                    }
                }
                SupervisorEvent::StopUnconfirmed { pid, .. } => {
                    self.warn("stop_unconfirmed", json!({ "pid": pid }));
                }
                SupervisorEvent::Adopted { pid, .. } => {
                    self.pid.store(*pid, Ordering::SeqCst);
                    self.adopted.store(true, Ordering::SeqCst);
                    self.info("adopted", json!({ "pid": pid }));
                }
                SupervisorEvent::ForeignExited { pid, .. } => {
                    self.pid.store(0, Ordering::SeqCst);
                    self.adopted.store(false, Ordering::SeqCst);
                    self.info("foreign_exited", json!({ "pid": pid }));
                }
                SupervisorEvent::AwaitingDemand => {}
            }
            self.host.changed();
        })
    }

    fn start_supervisor(&'static self) -> Option<SupervisorHandle> {
        if !self.any_copy_installed() {
            self.set_status("not installed");
            self.info("not_installed", json!({}));
            return None;
        }
        let mut first = true;
        let launch = move || -> io::Result<PrivateChild> {
            let path = match self.choose_copy() {
                ChosenCopy::Copy(path) => path,
                ChosenCopy::Absent => {
                    self.set_status("not installed");
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("{} is not installed", self.spec.name),
                    ));
                }
                ChosenCopy::Refused => {
                    self.set_status("unavailable: every copy refused the store");
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("no {} copy opens the store", self.spec.name),
                    ));
                }
            };
            if std::mem::take(&mut first) {
                wait_while(
                    self.spec.handover_wait,
                    self.spec.handover_check,
                    &self.stopping,
                    || self.adoptable_host().is_some(),
                );
            }
            if self.ownership.should_wait(self.spec.lost_ownership_max) {
                wait_while(
                    self.spec.lost_ownership_wait,
                    self.spec.handover_check,
                    &self.stopping,
                    || true,
                );
            }
            if self.stopping.load(Ordering::SeqCst) {
                return Err(io::Error::other("the engine is stopping"));
            }
            self.spawn(&path)
        };
        let (restart, health) = match (self.restart_policy(), self.health_policy()) {
            (Ok(restart), Ok(health)) => (restart, health),
            (Err(error), _) | (_, Err(error)) => {
                self.warn("supervisor_failed", json!({ "error": error }));
                return None;
            }
        };
        let config = SupervisorConfig::new(restart, health)
            .poll_interval(self.spec.poll)
            .stop_grace(self.spec.stop_grace);
        match supervise(config, launch, self.probe(), Some(self.on_event())) {
            Ok(handle) => Some(handle),
            Err(error) => {
                self.warn("supervisor_failed", json!({ "error": error.to_string() }));
                None
            }
        }
    }

    fn watch_footprint(&self, watch: &mut ChildCapWatch) {
        if !watch.due() {
            return;
        }
        let pid = self.pid.load(Ordering::SeqCst);
        let cap = self.host.memory_cap();
        let Some(cap) = cap.filter(|_| pid != 0) else {
            watch.idle(pid);
            return;
        };
        let Some(non_zero) = NonZeroU32::new(pid) else {
            return;
        };
        let footprint = rightkit_child_process::process_usage_of(non_zero)
            .map(|read| read.usage.footprint_bytes)
            .map_err(|error| error.to_string());
        match watch.read(pid, cap, footprint) {
            ChildStep::Nothing => {}
            ChildStep::Sample { bytes } => self.info(
                "memory",
                json!({
                    "footprintMb": bytes / guard::MB,
                    "capMb": cap / guard::MB,
                    "pid": pid,
                }),
            ),
            ChildStep::Unreadable(error) => {
                self.warn("memory.unreadable", json!({ "pid": pid, "error": error }))
            }
            ChildStep::Exhausted { bytes, recent } => self.log(
                Level::Error,
                "memory.cap_restarts_exhausted",
                json!({
                    "footprintMb": bytes / guard::MB,
                    "capMb": cap / guard::MB,
                    "pid": pid,
                    "restartsInWindow": recent,
                    "window_s": self.spec.cap_restart_window.as_secs(),
                }),
            ),
            ChildStep::OverCap { bytes } => {
                if self.adopted.load(Ordering::SeqCst) {
                    let escalate = watch.closing(pid);
                    self.stop_adopted_over_cap(bytes, cap, pid, escalate);
                } else {
                    self.restart_over_cap(bytes, cap, pid);
                }
            }
        }
    }

    fn stop_adopted_over_cap(&self, bytes: u64, cap: u64, pid: u32, escalate: bool) {
        let restarts = self.cap_restarts.fetch_add(1, Ordering::SeqCst) + 1;
        let outcome = stop_adopted(pid, escalate);
        self.log(
            Level::Error,
            "memory.cap",
            json!({
                "footprintMb": bytes / guard::MB,
                "capMb": cap / guard::MB,
                "pid": pid,
                "adopted": true,
                "capRestarts": restarts,
                "outcome": outcome,
                "cooldown_s": self.spec.cap_cooldown.as_secs(),
            }),
        );
    }

    fn restart_over_cap(&self, bytes: u64, cap: u64, pid: u32) {
        let restarts = self.cap_restarts.fetch_add(1, Ordering::SeqCst) + 1;
        self.log(
            Level::Error,
            "memory.cap",
            json!({
                "footprintMb": bytes / guard::MB,
                "capMb": cap / guard::MB,
                "pid": pid,
                "capRestarts": restarts,
                "cooldown_s": self.spec.cap_cooldown.as_secs(),
            }),
        );
        if let Some(handle) = self.supervision().as_ref() {
            handle.restart_now();
        }
    }

    fn housekeeping(&'static self, stop: &AtomicBool) {
        let mut ran: Vec<Option<Instant>> = vec![None; self.spec.chores.len()];
        let mut footprint = ChildCapWatch::new(
            self.spec.cap_restart_window,
            self.spec.cap_restarts_in_window,
            self.spec.cap_cooldown,
        );
        while !stop.load(Ordering::SeqCst) {
            self.watch_footprint(&mut footprint);
            for (chore, at) in self.spec.chores.iter().zip(&mut ran) {
                if at.is_some_and(|at| at.elapsed() < chore.every) {
                    continue;
                }
                if !chore.background {
                    (chore.run)();
                    *at = Some(Instant::now());
                } else if !chore.busy.swap(true, Ordering::SeqCst) {
                    *at = Some(Instant::now());
                    std::thread::spawn(|| {
                        (chore.run)();
                        chore.busy.store(false, Ordering::SeqCst);
                    });
                }
            }
            std::thread::park_timeout(self.spec.housekeeping_poll);
        }
    }
}
