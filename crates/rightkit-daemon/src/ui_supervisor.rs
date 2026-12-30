//! Supervision of a host's window process (Windows): start it when it is missing, show a section
//! of it, restart it after a crash or a lost heartbeat, stop asking after repeated exits, and
//! retire a copy left over from an earlier run. The host builds the command line, names the
//! events and files, words the states and keeps the records.

use crate::resident_supervisor::REVIVE_EVERY;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_child_process::{
    Cooldown, Generation, OwnedChild, OwnedCommand, ReapOutcome, RestartMode, RestartOutcome,
    RestartPermit, RestartPolicy, RestartTracker,
};
use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenEventW, OpenProcess, QueryFullProcessImageNameW,
    SetEvent, TerminateProcess, WaitForSingleObject, EVENT_MODIFY_STATE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetWindow, GetWindowThreadProcessId, IsWindowVisible,
    SetForegroundWindow, ShowWindow, GW_OWNER, SW_RESTORE,
};

use crate::owner_pipe::OwnerPipe;

/// Names and timings.
#[derive(Clone, Copy, Debug)]
pub struct UiConfig {
    pub exe_name: &'static str,
    /// The named event that shows a section is this followed by the section.
    pub show_event: &'static str,
    /// The named event that asks the process to leave is this followed by its pid.
    pub quit_event: &'static str,
    /// A section whose event exists while any copy of the process is listening.
    pub ready_section: &'static str,
    pub window_class: &'static str,
    pub window_titles: &'static [&'static str],
    /// The exit code of a process that refused who started it.
    pub exit_spawner_rejected: i32,
    /// The exit code of a process that will not run until the person acts.
    pub exit_refused: i32,
    pub supervisor_thread: &'static str,
    pub retry_thread: &'static str,
    pub tick: Duration,
    pub restart_spacing: Duration,
    /// This many exits within `exit_window` latch the supervisor for `latch_cooldown`.
    pub latch_exits: u32,
    pub exit_window: Duration,
    pub latch_cooldown: Duration,
    /// An exit code 0 this soon after a start means the start was handed to a running copy.
    pub forwarded_within: Duration,
    pub heartbeat_stale: Duration,
    pub stall_spacing: Duration,
    pub reap_bound: Duration,
    pub exit_bound: Duration,
}

/// The last beat the process wrote.
#[derive(Clone, Copy, Debug)]
pub struct Heartbeat {
    pub at_ms: u64,
    pub pid: Option<u32>,
}

/// How an exit counted against the restart budget came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitKind {
    Exited,
    Stalled,
    NotStarted,
}

/// Why no restart follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Latch {
    /// The process refused to run.
    Refused,
    /// It left `times` times within the window.
    Repeated { kind: ExitKind, times: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiStatus {
    NotInstalled,
    Stopping,
    Unknown(String),
    Latched(Latch),
    Running,
    Starting,
    Restarting,
}

/// What the supervisor asks of its host.
pub trait UiHost: Sync {
    fn locate(&self) -> Option<PathBuf>;
    fn knows_section(&self, section: &str) -> bool;
    /// The command that starts the process; `section` is shown, otherwise it starts unseen.
    /// `owner_pipe` says a key follows on standard input.
    fn command(&self, path: &Path, section: Option<&str>, owner_pipe: bool) -> Command;
    /// The process is running under `pid`.
    fn spawned(&self, pid: u32);
    /// Where the next process's error output goes, when it can be kept.
    fn stderr_sink(&self) -> Option<Box<dyn FnOnce(ChildStderr)>>;
    fn heartbeat(&self) -> Option<Heartbeat>;
    /// Whether a silent process is a fault now.
    fn heartbeat_expected(&self) -> bool;
    /// Runs before each stall check.
    fn before_stall_check(&self);
    /// The words for a latch.
    fn describe(&self, latch: Latch) -> String;
    /// A latch the person should hear of.
    fn latched(&self, latch: Latch);
    fn status_changed(&self);
    /// A durable record of what happened.
    fn record(&self, event: &str, fields: &[(&str, i64)]);
    fn log(&self, event: &str, fields: &[(&str, &str)]);
    fn os_error(&self, call: &str, error: &windows::core::Error, context: &str);
}

#[derive(Debug, PartialEq, Eq)]
enum Look {
    Running,
    Exited(Option<i32>),
    Unknown(String),
}

fn classify(result: std::io::Result<Option<std::process::ExitStatus>>) -> Look {
    match result {
        Ok(None) => Look::Running,
        Ok(Some(status)) => Look::Exited(status.code()),
        Err(error) => Look::Unknown(error.to_string()),
    }
}

struct Supervision {
    restarts: RestartTracker,
    generation: Option<Generation>,
    permit: Option<RestartPermit>,
    next_start: Option<Instant>,
    latched: Option<Latch>,
    latched_at: Option<Instant>,
    /// The exit not yet followed by a start, with its code.
    ended: Option<(ExitKind, Option<i32>)>,
    launched: Option<Instant>,
    launched_ms: u64,
    stall: Option<Cooldown>,
    /// Latches released on their own since the window last stayed up.
    releases: u32,
    /// The one start after giving up: an exit latches again at once.
    probing: bool,
    /// The program file's change time when the latch closed.
    latched_program: Option<SystemTime>,
}

/// How many times a latch lifts on its own, each after twice the wait of the one before. After
/// the last one there is one start every `revive_every`, and one at once when the program file
/// changes (an update).
const LATCH_RELEASES: u32 = 2;

pub struct UiSupervisor<H: UiHost + 'static> {
    host: H,
    config: UiConfig,
    revive_every: Duration,
    owner: OwnerPipe,
    child: Mutex<Option<OwnedChild>>,
    supervision: OnceLock<Mutex<Supervision>>,
    start: OnceLock<Instant>,
    quitting: AtomicBool,
    supervising: AtomicBool,
    stopping: AtomicBool,
    installed: AtomicBool,
    unknown: Mutex<Option<String>>,
    announced: Mutex<Option<UiStatus>>,
    engine_stale_logged: Mutex<Option<Instant>>,
}

struct StopFlag<'a>(&'a AtomicBool);

impl Drop for StopFlag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

impl<H: UiHost + 'static> UiSupervisor<H> {
    pub const fn new(host: H, config: UiConfig, owner_domain: &'static str) -> Self {
        Self {
            host,
            config,
            revive_every: REVIVE_EVERY,
            owner: OwnerPipe::new(owner_domain),
            child: Mutex::new(None),
            supervision: OnceLock::new(),
            start: OnceLock::new(),
            quitting: AtomicBool::new(false),
            supervising: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            installed: AtomicBool::new(true),
            unknown: Mutex::new(None),
            announced: Mutex::new(None),
            engine_stale_logged: Mutex::new(None),
        }
    }

    /// Reads a command signed by the process this supervisor started; see [`OwnerPipe::open`].
    pub fn open_owner_command(&self, bytes: &[u8]) -> Option<Option<String>> {
        self.owner.open(bytes, epoch_ms())
    }

    fn supervision(&self) -> MutexGuard<'_, Supervision> {
        lock(self.supervision.get_or_init(|| {
            Mutex::new(Supervision {
                restarts: RestartTracker::new(
                    RestartPolicy::new(
                        RestartMode::Automatic,
                        self.config.latch_exits.saturating_sub(1),
                        self.config.exit_window,
                        Duration::from_secs(1),
                        Duration::from_secs(16),
                    )
                    .unwrap_or_default(),
                ),
                generation: None,
                permit: None,
                next_start: None,
                latched: None,
                latched_at: None,
                ended: None,
                launched: None,
                launched_ms: 0,
                stall: None,
                releases: 0,
                probing: false,
                latched_program: None,
            })
        }))
    }

    fn mono(&self, now: Instant) -> Duration {
        now.saturating_duration_since(*self.start.get_or_init(|| now))
    }

    fn stopped(&self, running: &mut OwnedChild) -> bool {
        let pid = running.id().to_string();
        match running.terminate_tree_bounded(self.config.reap_bound) {
            Ok(ReapOutcome::Exited(_)) => true,
            Ok(ReapOutcome::TimedOut) => {
                self.host
                    .log("hub_stop_unconfirmed", &[("pid", pid.as_str())]);
                false
            }
            Err(error) => {
                let error = error.to_string();
                self.host.log(
                    "hub_stop_failed",
                    &[("pid", pid.as_str()), ("error", error.as_str())],
                );
                false
            }
        }
    }

    fn begin_stop<'a>(
        &'a self,
        slot: &mut Option<OwnedChild>,
    ) -> Option<(OwnedChild, StopFlag<'a>)> {
        let taken = slot.take()?;
        self.stopping.store(true, Ordering::SeqCst);
        Some((taken, StopFlag(&self.stopping)))
    }

    fn finish_stop(&self, mut running: OwnedChild) -> bool {
        if self.stopped(&mut running) {
            *lock(&self.unknown) = None;
            return true;
        }
        *lock(&self.child) = Some(running);
        false
    }

    fn look(&self, running: &mut OwnedChild) -> Look {
        let seen = classify(running.try_wait());
        let error = match &seen {
            Look::Unknown(error) => Some(error.as_str()),
            _ => None,
        };
        let mut last = lock(&self.unknown);
        if last.as_deref() != error {
            if let Some(error) = error {
                let pid = running.id().to_string();
                self.host.log(
                    "hub_state_unknown",
                    &[("pid", pid.as_str()), ("error", error)],
                );
            }
            *last = error.map(str::to_string);
        }
        seen
    }

    fn record_exit(&self, state: &mut Supervision, now: Instant, kind: ExitKind) -> bool {
        let at = self.mono(now);
        let generation = match state.generation.take() {
            Some(generation) => generation,
            None => state.restarts.started(at),
        };
        match state.restarts.exited(generation, at) {
            RestartOutcome::Restart(permit) if !state.probing => {
                state.permit = Some(permit);
                false
            }
            _ => {
                let latch = Latch::Repeated {
                    kind,
                    times: self.config.latch_exits,
                };
                let reason = self.host.describe(latch);
                self.host.log("hub_latched", &[("reason", reason.as_str())]);
                state.latched = Some(latch);
                state.latched_at = Some(now);
                state.latched_program = self.program_time();
                true
            }
        }
    }

    fn note_exit(
        &self,
        state: &mut Supervision,
        now: Instant,
        kind: ExitKind,
        pid: u32,
        status: i64,
        signaled: bool,
    ) {
        let latched = self.record_exit(state, now, kind);
        let backoff = match state.permit {
            Some(permit) if !latched => permit.delay().as_secs() as i64,
            _ => 0,
        };
        let exits =
            i64::from(state.restarts.restarts_in_window(self.mono(now))) + i64::from(latched);
        self.host.record(
            if latched { "hub.latched" } else { "hub.exited" },
            &[
                ("pid", i64::from(pid)),
                ("status", status),
                ("signaled", i64::from(signaled)),
                ("exits_in_window", exits),
                ("backoff_s", backoff),
            ],
        );
    }

    pub fn status(&self) -> UiStatus {
        if !self.installed.load(Ordering::Relaxed) {
            return UiStatus::NotInstalled;
        }
        if self.stopping.load(Ordering::SeqCst) {
            return UiStatus::Stopping;
        }
        if let Some(error) = lock(&self.unknown).clone() {
            return UiStatus::Unknown(error);
        }
        let mut child = lock(&self.child);
        let state = self.supervision();
        if let Some(latch) = state.latched {
            return UiStatus::Latched(latch);
        }
        let alive = child
            .as_mut()
            .is_some_and(|running| matches!(running.try_wait(), Ok(None)))
            || self.listening();
        if alive {
            UiStatus::Running
        } else if state.restarts.consecutive_failures() == 0 {
            UiStatus::Starting
        } else {
            UiStatus::Restarting
        }
    }

    fn announce(&self) {
        let now = self.status();
        let mut last = lock(&self.announced);
        if last.as_ref() != Some(&now) {
            *last = Some(now.clone());
            drop(last);
            if let UiStatus::Latched(latch) = now {
                if latch != Latch::Refused {
                    self.host.latched(latch);
                }
            }
            self.host.status_changed();
        }
    }

    /// Replaces [`REVIVE_EVERY`].
    pub const fn revive_every(mut self, every: Duration) -> Self {
        self.revive_every = every;
        self
    }

    /// How long until a latch lifts on its own; `None` when nothing is latched, or the process
    /// refused to run.
    pub fn next_try(&self) -> Option<Duration> {
        let state = self.supervision();
        state.latched?;
        let since = state.latched_at?.elapsed();
        Some(self.latch_wait(state.releases).saturating_sub(since))
    }

    fn latch_wait(&self, releases: u32) -> Duration {
        if releases >= LATCH_RELEASES {
            self.revive_every
        } else {
            self.config.latch_cooldown * 2u32.pow(releases)
        }
    }

    fn program_time(&self) -> Option<SystemTime> {
        std::fs::metadata(self.host.locate()?)
            .and_then(|meta| meta.modified())
            .ok()
    }

    /// Lifts a latch and tries again at once.
    pub fn retry(&'static self) {
        let was_latched = {
            let mut state = self.supervision();
            let was_latched = state.latched.is_some();
            state.latched = None;
            state.restarts.reset_budget();
            state.next_start = None;
            state.permit = None;
            state.releases = 0;
            state.probing = false;
            was_latched
        };
        self.host
            .record("hub.retry", &[("latched", i64::from(was_latched))]);
        self.announce();
        let spawned = std::thread::Builder::new()
            .name(self.config.retry_thread.into())
            .spawn(move || self.ensure_running("retry"));
        if let Err(error) = spawned {
            self.host.log(
                "hub_supervisor_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
    }

    fn signal_event(&self, name: &str) -> bool {
        let name = wide(name);
        // SAFETY: NUL-terminated name; the handle is closed before returning.
        unsafe {
            let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) else {
                return false;
            };
            let signalled = SetEvent(event).is_ok();
            if let Err(error) = CloseHandle(event) {
                self.host.os_error("CloseHandle", &error, "hub_signal");
            }
            signalled
        }
    }

    fn listening(&self) -> bool {
        let name = wide(&format!(
            "{}{}",
            self.config.show_event, self.config.ready_section
        ));
        // SAFETY: NUL-terminated name; the handle is closed before returning.
        unsafe {
            let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) else {
                return false;
            };
            if let Err(error) = CloseHandle(event) {
                self.host.os_error("CloseHandle", &error, "hub_listening");
            }
            true
        }
    }

    /// The process's own window, when one with a known title is there.
    fn titled_window(&self, title: &str) -> Option<HWND> {
        let class = wide(self.config.window_class);
        let title = wide(title);
        // SAFETY: a lookup by two NUL-terminated strings that outlive the call.
        let found = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr())) };
        found.ok().filter(|hwnd| !hwnd.0.is_null())
    }

    pub fn window_visible(&self) -> bool {
        self.config.window_titles.iter().any(|title| {
            self.titled_window(title)
                // SAFETY: a query on the handle the lookup gave.
                .is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) }.as_bool())
        })
    }

    fn ask_to_exit(&self, running: &mut OwnedChild) {
        let pid = running.id();
        if !self.signal_event(&format!("{}{pid}", self.config.quit_event)) {
            return;
        }
        match running.wait_timeout(self.config.exit_bound) {
            Ok(Some(_)) => {}
            Ok(None) => self.host.log("hub_quit_unheeded", &[]),
            Err(error) => self.host.log(
                "hub_quit_wait_failed",
                &[("error", error.to_string().as_str())],
            ),
        }
    }

    fn spawn(&self, section: Option<&str>, state: &mut Supervision) -> Option<OwnedChild> {
        let now = Instant::now();
        state.generation = None;
        let Some(path) = self.host.locate() else {
            state.next_start = Some(now + self.config.restart_spacing);
            self.installed.store(false, Ordering::Relaxed);
            self.host.log("hub_missing", &[("action", "not_started")]);
            return None;
        };
        self.installed.store(true, Ordering::Relaxed);
        let stderr_sink = self.host.stderr_sink();
        let logged = stderr_sink.is_some();
        self.owner.close();
        let key = OwnerPipe::fresh_key();
        let mut command = self.host.command(&path, section, key.is_some());
        command
            .stdin(if key.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::null())
            .stderr(if logged {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        match OwnedCommand::from_command(command).spawn_uncontained_detached() {
            Ok(mut child) => {
                if let (Some(sink), Some(stderr)) = (stderr_sink, child.take_stderr()) {
                    sink(stderr);
                }
                if let (Some(key), Some(mut stdin)) = (key, child.take_stdin()) {
                    use std::io::Write;
                    if stdin
                        .write_all(rightkit_crypto::hex_encode(&key).as_bytes())
                        .is_ok()
                    {
                        self.owner.open_with(key);
                    } else {
                        self.host
                            .log("hub_owner_channel", &[("action", "not_handed_over")]);
                    }
                }
                self.host.spawned(child.id());
                let in_window = i64::from(state.restarts.restarts_in_window(self.mono(now)));
                state.generation = Some(state.restarts.started(self.mono(now)));
                state.launched = Some(now);
                state.launched_ms = epoch_ms();
                self.host.record(
                    "hub.spawned",
                    &[
                        ("pid", i64::from(child.id())),
                        ("exits_in_window", in_window),
                        ("log", i64::from(logged)),
                        (
                            "respawn",
                            i64::from(state.restarts.consecutive_failures() > 0),
                        ),
                    ],
                );
                Some(child)
            }
            Err(error) => {
                self.host.log(
                    "hub_spawn_failed",
                    &[("reason", error.to_string().as_str())],
                );
                self.note_exit(state, now, ExitKind::NotStarted, 0, -1, false);
                None
            }
        }
    }

    /// Shows `section`, starting or replacing the process as needed.
    pub fn open(&self, section: &str) -> bool {
        let opened = self.open_section(section);
        self.announce();
        opened
    }

    fn open_section(&self, section: &str) -> bool {
        if !self.host.knows_section(section) {
            return false;
        }
        if self.quitting.load(Ordering::Relaxed) {
            return false;
        }
        let mut child = lock(&self.child);
        if self.stopping.load(Ordering::SeqCst) {
            return false;
        }
        {
            let mut state = self.supervision();
            state.latched = None;
            state.releases = 0;
            state.probing = false;
            state.restarts.reset_budget();
            state.next_start = None;
            state.permit = None;
        }
        let show = format!("{}{section}", self.config.show_event);
        let mut stop_flag = None;
        let seen = child
            .as_mut()
            .map(|running| (self.look(running), running.id()));
        match seen {
            Some((Look::Running, id)) => {
                if self.signal_event(&show) || raise(id) {
                    return true;
                }
                let Some((running, flag)) = self.begin_stop(&mut child) else {
                    return false;
                };
                stop_flag = Some(flag);
                drop(child);
                if !self.finish_stop(running) {
                    return false;
                }
                child = lock(&self.child);
            }
            Some((Look::Unknown(_), _)) => return false,
            Some((Look::Exited(_), _)) => *child = None,
            None => {}
        }
        // What ran before is gone: its start time says nothing about what answers now.
        self.supervision().launched = None;
        let _stop_flag = stop_flag;
        if self.signal_event(&show) {
            return true;
        }
        *child = self.spawn(Some(section), &mut self.supervision());
        child.is_some()
    }

    /// Keeps the process running until [`UiSupervisor::terminate`]. Once per process.
    pub fn supervise(&'static self) {
        if self.supervising.swap(true, Ordering::Relaxed) {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name(self.config.supervisor_thread.into())
            .spawn(move || {
                self.retire_stale();
                let mut reason = "start";
                while !self.quitting.load(Ordering::Relaxed) {
                    self.ensure_running(reason);
                    self.restart_if_stalled();
                    self.announce();
                    reason = "restart";
                    rightkit_wait::named("the next hub supervision check").settle(self.config.tick);
                }
            });
        if let Err(error) = spawned {
            self.host.log(
                "hub_supervisor_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
    }

    /// Ends a copy of the process, found by its window, that started before this host did.
    fn retire_stale(&self) {
        let mut pid = 0u32;
        for title in self.config.window_titles {
            if let Some(hwnd) = self.titled_window(title) {
                // SAFETY: the thread-process query writes one u32.
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
                if pid != 0 {
                    break;
                }
            }
        }
        if pid == 0 || pid == std::process::id() {
            return;
        }
        // SAFETY: the handle is closed on every path below.
        let Ok(process) = (unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
        }) else {
            return;
        };
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        // SAFETY: `buffer` holds `size` UTF-16 units for the call.
        let named = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut size,
            )
        }
        .is_ok();
        let image = String::from_utf16_lossy(&buffer[..size as usize]).to_ascii_lowercase();
        let ours_named =
            named && image.ends_with(&format!("\\{}", self.config.exe_name.to_ascii_lowercase()));
        // SAFETY: GetCurrentProcess is a pseudo handle that needs no closing.
        let ours = started_at(unsafe { GetCurrentProcess() });
        let theirs = started_at(process);
        if let (true, Some(ours), Some(theirs)) = (ours_named, ours, theirs) {
            if theirs < ours {
                // SAFETY: the handle has terminate and synchronize rights from OpenProcess above.
                let ended = unsafe {
                    TerminateProcess(process, 1).is_ok()
                        && WaitForSingleObject(process, 3000).0 == 0
                };
                self.host.log(
                    "hub_stale_retired",
                    &[("ended", if ended { "true" } else { "false" })],
                );
            }
        }
        // SAFETY: the handle came from OpenProcess above and is not used again.
        if let Err(error) = unsafe { CloseHandle(process) } {
            self.host
                .os_error("CloseHandle", &error, "retire_stale_hub");
        }
    }

    /// Starts the process when it is gone and nothing holds it back.
    pub fn ensure_running(&self, reason: &str) {
        self.start_if_gone(reason);
        self.announce();
    }

    /// A process that stayed up for `exit_window` starts the count of latches again.
    fn settle(&self, state: &mut Supervision, now: Instant) {
        if state
            .launched
            .is_some_and(|at| now.saturating_duration_since(at) >= self.config.exit_window)
        {
            state.releases = 0;
            state.probing = false;
        }
    }

    fn start_if_gone(&self, reason: &str) {
        let mut child = lock(&self.child);
        if self.quitting.load(Ordering::Relaxed) || self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let now = Instant::now();
        let mut state = self.supervision();
        if let Some(running) = child.as_mut() {
            let code = match self.look(running) {
                Look::Running => {
                    self.settle(&mut state, now);
                    return;
                }
                Look::Exited(code) => code,
                Look::Unknown(_) => return,
            };
            let pid = running.id();
            let early = state
                .launched
                .is_some_and(|at| now.saturating_duration_since(at) < self.config.forwarded_within);
            *child = None;
            state.launched = None;
            let shown = code.map_or_else(|| "signal".to_string(), |code| code.to_string());
            self.host.log("hub_exited", &[("code", shown.as_str())]);
            if code == Some(0) && early {
                state.generation = None;
                state.next_start = Some(now + self.config.restart_spacing);
                self.host
                    .record("hub.forwarded", &[("pid", i64::from(pid)), ("status", 0)]);
            } else if code == Some(self.config.exit_refused) {
                state.generation = None;
                state.latched = Some(Latch::Refused);
                state.latched_at = None;
                self.host.record(
                    "hub.latched",
                    &[
                        ("pid", i64::from(pid)),
                        ("status", i64::from(self.config.exit_refused)),
                    ],
                );
            } else {
                if code == Some(self.config.exit_spawner_rejected) {
                    self.host
                        .log("hub_spawner_rejected", &[("pid", pid.to_string().as_str())]);
                }
                self.note_exit(
                    &mut state,
                    now,
                    ExitKind::Exited,
                    pid,
                    code.map_or(-1, i64::from),
                    code.is_none(),
                );
                state.ended = Some((ExitKind::Exited, code));
            }
        }
        if state.latched.is_some() {
            let given_up = state.releases >= LATCH_RELEASES;
            let wait = self.latch_wait(state.releases);
            let due = state.latched_at.is_some_and(|at| {
                now.saturating_duration_since(at) >= wait
                    || (given_up && self.program_time() != state.latched_program)
            });
            if !due {
                return;
            }
            state.latched = None;
            state.latched_at = None;
            if given_up {
                state.probing = true;
            } else {
                state.releases += 1;
            }
            state.restarts.reset_budget();
            state.next_start = None;
            state.permit = None;
            let cooldown = wait.as_secs();
            self.host.log(
                "hub_latch_released",
                &[("cooldown_s", &cooldown.to_string())],
            );
            self.host
                .record("hub.latch_released", &[("cooldown_s", cooldown as i64)]);
        }
        if self.listening() {
            self.settle(&mut state, now);
            return;
        }
        if state.next_start.is_some_and(|at| now < at)
            || state
                .permit
                .is_some_and(|permit| !state.restarts.permit_valid(&permit, self.mono(now)))
        {
            return;
        }
        state.next_start = None;
        state.permit = None;
        let ended = state.ended.take();
        let reason = match ended {
            Some((ExitKind::Stalled, _)) => "heartbeat",
            Some(_) => "restart",
            None => reason,
        };
        *child = self.spawn(None, &mut state);
        let started = child.is_some();
        if let (true, Some((kind, code)), Some(running)) = (started, ended, child.as_ref()) {
            let attempt = state.restarts.restarts_in_window(self.mono(now));
            self.host.record(
                "hub.respawned",
                &[
                    ("pid", i64::from(running.id())),
                    ("status", code.map_or(-1, i64::from)),
                    ("attempt", i64::from(attempt)),
                ],
            );
            let code = match (kind, code) {
                (ExitKind::Stalled, _) => "heartbeat".to_string(),
                (_, Some(code)) => code.to_string(),
                (_, None) => "signal".to_string(),
            };
            self.host.log(
                "hub_respawned",
                &[("code", code.as_str()), ("attempt", &attempt.to_string())],
            );
        }
        self.host.log(
            "hub_launch",
            &[
                ("mode", "background"),
                ("reason", reason),
                ("started", if started { "true" } else { "false" }),
            ],
        );
        if !started {
            state.ended = ended;
        }
    }

    /// Logs a beat from another process at most once per spacing.
    fn log_other_beat(&self, age_ms: u64, beat_pid: Option<u32>, pid: u32) {
        let mut logged = lock(&self.engine_stale_logged);
        if logged.is_some_and(|at| at.elapsed() < self.config.stall_spacing) {
            return;
        }
        *logged = Some(Instant::now());
        let age = (age_ms / 1000).to_string();
        let beat = beat_pid.map_or_else(|| "none".to_string(), |pid| pid.to_string());
        let pid = pid.to_string();
        self.host.log(
            "hub_heartbeat_engine_stale",
            &[
                ("age_s", age.as_str()),
                ("beat_pid", beat.as_str()),
                ("hub_pid", pid.as_str()),
            ],
        );
    }

    fn restart_if_stalled(&self) {
        if self.quitting.load(Ordering::Relaxed) {
            return;
        }
        self.host.before_stall_check();
        let mut child = lock(&self.child);
        let Some(running) = child.as_mut() else {
            return;
        };
        if !matches!(self.look(running), Look::Running) {
            return;
        }
        let mut state = self.supervision();
        let now = Instant::now();
        if state.latched.is_some() {
            return;
        }
        let young = state
            .launched
            .is_none_or(|at| at.elapsed() < self.config.heartbeat_stale);
        if young {
            return;
        }
        let beat = self.host.heartbeat();
        let pid = running.id();
        let Some(beat) = beat else {
            return;
        };
        let age_ms = epoch_ms().saturating_sub(beat.at_ms);
        if age_ms <= self.config.heartbeat_stale.as_millis() as u64 {
            return;
        }
        if !self.host.heartbeat_expected() {
            return;
        }
        if beat.pid != Some(pid) {
            self.log_other_beat(age_ms, beat.pid, pid);
            return;
        }
        if beat.at_ms < state.launched_ms {
            return;
        }
        let spacing = self.config.stall_spacing;
        let cooldown = state.stall.get_or_insert_with(|| Cooldown::new(spacing));
        if !cooldown.reserve(self.mono(now)) {
            return;
        }
        let age = (age_ms / 1000).to_string();
        self.host
            .log("hub_heartbeat_stale", &[("age_s", age.as_str())]);
        let Some((running, _stop_flag)) = self.begin_stop(&mut child) else {
            return;
        };
        drop(state);
        drop(child);
        if !self.finish_stop(running) {
            return;
        }
        let mut state = self.supervision();
        state.launched = None;
        state.ended = Some((ExitKind::Stalled, None));
        self.note_exit(&mut state, now, ExitKind::Stalled, pid, -1, true);
    }

    /// Asks the process to leave, ends it if it does not, and stops supervising.
    pub fn terminate(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        let mut child = lock(&self.child);
        let Some((mut running, _stop_flag)) = self.begin_stop(&mut child) else {
            return;
        };
        drop(child);
        self.ask_to_exit(&mut running);
        let _stopped = self.finish_stop(running);
    }
}

fn started_at(handle: HANDLE) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the four FILETIMEs outlive the call; `handle` has query rights.
    unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

struct Raise {
    pid: u32,
    found: bool,
}

unsafe extern "system" fn raise_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: EnumWindows passes live handles; `data` is the address of the caller's stack
    // `Raise`, which outlives the synchronous enumeration, and no other reference to it exists.
    unsafe {
        let state = &mut *(data.0 as *mut Raise);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let owned = match GetWindow(hwnd, GW_OWNER) {
            Ok(owner) => !owner.0.is_null(),
            Err(_) => false,
        };
        if pid == state.pid && !owned && IsWindowVisible(hwnd).as_bool() {
            let _was_visible = ShowWindow(hwnd, SW_RESTORE);
            let _brought_forward = SetForegroundWindow(hwnd);
            state.found = true;
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// Brings the visible top-level window of `pid` forward.
fn raise(pid: u32) -> bool {
    let mut state = Raise { pid, found: false };
    // SAFETY: the callback only reads window attributes and writes `state` through the
    // pointer passed here; `state` outlives the synchronous call.
    let enumerated = unsafe {
        EnumWindows(
            Some(raise_window),
            LPARAM(&mut state as *mut Raise as isize),
        )
    };
    enumerated.unwrap_or_default();
    state.found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_reads_as_running_exited_or_unknown() {
        assert_eq!(classify(Ok(None)), Look::Running);
        assert_eq!(
            classify(Err(std::io::Error::other("gone"))),
            Look::Unknown("gone".into())
        );
        let status =
            <std::process::ExitStatus as std::os::windows::process::ExitStatusExt>::from_raw(76);
        assert_eq!(classify(Ok(Some(status))), Look::Exited(Some(76)));
    }
}

#[cfg(test)]
mod gives_up_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Dying {
        program: PathBuf,
        spawns: AtomicUsize,
        /// The next start stays up for about five seconds before it leaves with exit code 1.
        lives: AtomicBool,
    }

    impl UiHost for &'static Dying {
        fn locate(&self) -> Option<PathBuf> {
            Some(self.program.clone())
        }
        fn knows_section(&self, _: &str) -> bool {
            true
        }
        fn command(&self, path: &Path, _: Option<&str>, _: bool) -> Command {
            let mut command = rightkit_child_process::command_std(path);
            if self.lives.swap(false, Ordering::SeqCst) {
                command.args(["/c", "ping -n 6 127.0.0.1 >nul & exit 1"]);
            } else {
                command.args(["/c", "exit", "1"]);
            }
            command
        }
        fn spawned(&self, _: u32) {
            self.spawns.fetch_add(1, Ordering::SeqCst);
        }
        fn stderr_sink(&self) -> Option<Box<dyn FnOnce(ChildStderr)>> {
            None
        }
        fn heartbeat(&self) -> Option<Heartbeat> {
            None
        }
        fn heartbeat_expected(&self) -> bool {
            false
        }
        fn before_stall_check(&self) {}
        fn describe(&self, _: Latch) -> String {
            String::new()
        }
        fn latched(&self, _: Latch) {}
        fn status_changed(&self) {}
        fn record(&self, _: &str, _: &[(&str, i64)]) {}
        fn log(&self, _: &str, _: &[(&str, &str)]) {}
        fn os_error(&self, _: &str, _: &windows::core::Error, _: &str) {}
    }

    fn wait_for(host: &Dying, spawns: usize, within: Duration) {
        let end = Instant::now() + within;
        while host.spawns.load(Ordering::SeqCst) < spawns && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(host.spawns.load(Ordering::SeqCst), spawns);
    }

    type Ui = &'static UiSupervisor<&'static Dying>;

    fn dying(
        show_event: &'static str,
        quit_event: &'static str,
        exit_window: Duration,
        revive: Duration,
    ) -> (tempfile::TempDir, PathBuf, &'static Dying, Ui) {
        let temp = tempfile::tempdir().unwrap();
        // A real program under its own name that leaves with exit code 1 at once.
        let program = temp
            .path()
            .join(format!("dying-{}.exe", std::process::id()));
        let system = std::env::var_os("SystemRoot").unwrap();
        std::fs::copy(Path::new(&system).join(r"System32\cmd.exe"), &program).unwrap();
        let host: &'static Dying = Box::leak(Box::new(Dying {
            program: program.clone(),
            spawns: AtomicUsize::new(0),
            lives: AtomicBool::new(false),
        }));
        let ui: &'static UiSupervisor<&'static Dying> = Box::leak(Box::new(
            UiSupervisor::new(
                host,
                UiConfig {
                    exe_name: "dying.exe",
                    show_event,
                    quit_event,
                    ready_section: "overview",
                    window_class: "none",
                    window_titles: &[],
                    exit_spawner_rejected: 76,
                    exit_refused: 79,
                    supervisor_thread: "test-ui",
                    retry_thread: "test-ui-retry",
                    tick: Duration::from_millis(20),
                    restart_spacing: Duration::from_millis(20),
                    latch_exits: 2,
                    exit_window,
                    latch_cooldown: Duration::from_millis(100),
                    forwarded_within: Duration::ZERO,
                    heartbeat_stale: Duration::from_secs(90),
                    stall_spacing: Duration::from_secs(600),
                    reap_bound: Duration::from_secs(5),
                    exit_bound: Duration::from_secs(1),
                },
                "rightkit.test.command.v1",
            )
            .revive_every(revive),
        ));
        (temp, program, host, ui)
    }

    fn touch(program: &Path) {
        std::fs::File::options()
            .append(true)
            .open(program)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
    }

    #[test]
    fn a_window_that_keeps_dying_is_given_up_then_gets_one_start_per_period_and_per_update() {
        let (_temp, program, host, ui) = dying(
            "Local\\rightkit.test.gives_up.show.",
            "Local\\rightkit.test.gives_up.quit.",
            Duration::from_secs(60),
            Duration::from_secs(3),
        );
        ui.supervise();
        // Three rounds of two starts, then nothing until the period.
        wait_for(host, 6, Duration::from_secs(15));
        std::thread::sleep(Duration::from_secs(1));
        wait_for(host, 6, Duration::ZERO);
        assert!(ui.next_try().is_some());
        // One start per period and no quick retries after it.
        wait_for(host, 7, Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1500));
        wait_for(host, 7, Duration::ZERO);
        // The program file changes: one start at once.
        touch(&program);
        wait_for(host, 8, Duration::from_secs(1));
        ui.terminate();
    }

    #[test]
    fn a_window_that_stays_up_starts_the_count_again() {
        let (_temp, program, host, ui) = dying(
            "Local\\rightkit.test.stays_up.show.",
            "Local\\rightkit.test.stays_up.quit.",
            Duration::from_secs(3),
            Duration::from_secs(3600),
        );
        ui.supervise();
        wait_for(host, 6, Duration::from_secs(15));
        // Given up, once the sixth exit was seen: only then does a touch count as an update.
        let end = Instant::now() + Duration::from_secs(10);
        while ui.next_try().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(ui.next_try().is_some(), "it never gave up");
        // This time it stays up past the window.
        host.lives.store(true, Ordering::SeqCst);
        touch(&program);
        wait_for(host, 7, Duration::from_secs(5));
        // Its later exit is a first one: it is started again, not held for the period.
        wait_for(host, 8, Duration::from_secs(15));
        ui.terminate();
    }
}
