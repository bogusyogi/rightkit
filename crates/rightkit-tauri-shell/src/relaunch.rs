//! PID-ordered relaunch of the running app (update restart and ordinary restart).
//!
//! `tauri::process::restart` spawns the new binary BEFORE the old one exits, so for a moment both
//! processes are alive. The new one runs the single-instance setup, notifies the still-running old
//! instance, concludes another instance owns the app and exits; the old process then exits too and
//! nothing is left running. This module avoids that race: a private instance of this executable
//! waits (bounded) for the old PID to exit and only then launches the replacement. The old process
//! releases its single-instance claim before it exits, so even a helper that wins the race early
//! finds no owner. With the shell's quit drain on, the claim is released only once the drain is over
//! and the app is leaving ([`relaunch_self`]).
//!
//! macOS bundles are launched through LaunchServices (`/usr/bin/open -a`); development executables
//! and Windows launch directly. Process launch goes through `rightkit-child-process`; no shell, no
//! caller-supplied program or argv.
//!
//! By then the old app is gone, so the helper is the only one left to say that the new one did not
//! open: it tries several times, then shows a message, tries again and says how to open the app by hand.
use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

use rightkit_child_process::OwnedChild;
use tauri::{AppHandle, Manager, Runtime, Webview, Wry};

use crate::error::ShellError;
use crate::quit::QuitGate;
use crate::startup_error::StartupErrorOptions;

const MIN_PARENT_WAIT: Duration =
    Duration::from_secs(crate::quit::MAX_QUIT_DRAIN_BOUND.as_secs() + 60);

/// Host-supplied settings of the private restart protocol. Both the process that asks for a
/// restart and the helper it spawns must be built with the same `flag_prefix`.
#[derive(Clone, Debug)]
pub struct Protocol {
    /// Reserved argv prefix of the helper invocation, for example `--<app>-update-relaunch-helper`.
    /// The helper flag is `<flag_prefix>-v1`. Every invocation whose argv contains an argument that
    /// starts with this prefix is consumed by [`dispatch`].
    flag_prefix: String,
    helper_arg: String,
    /// How long the helper waits for the old process to exit before it launches anyway.
    parent_wait: Duration,
    event_sink: Option<fn(&str, &str)>,
    failure_text: fn(&ReopenFailure) -> String,
}

/// The app has closed and did not open again: what [`Protocol::failure_text`] puts into words.
#[derive(Debug)]
pub struct ReopenFailure<'a> {
    /// The app's name, from its bundle or executable.
    pub app: &'a str,
    /// The bundle or executable to open by hand.
    pub path: &'a Path,
    pub error: &'a io::Error,
    /// Another try follows when the message is closed.
    pub tries_again: bool,
}

fn default_failure_text(failure: &ReopenFailure) -> String {
    let ReopenFailure {
        app, path, error, ..
    } = failure;
    if failure.tries_again {
        return format!("{app} closed to restart, but it did not open again.\n\n{error}\n\nClose this message to try again.");
    }
    format!(
        "{app} still does not open.\n\n{error}\n\nClose this message and open it yourself: {}\nIf that fails, install it again.",
        path.display()
    )
}

impl Protocol {
    /// The default parent wait is above the longest quit drain ([`crate::quit::MAX_QUIT_DRAIN_BOUND`])
    /// plus the time a cancelled relaunch still counts. The helper goes on as soon as the old process
    /// has exited.
    pub fn new(flag_prefix: &str) -> Self {
        Self {
            flag_prefix: flag_prefix.to_owned(),
            helper_arg: format!("{flag_prefix}-v1"),
            parent_wait: MIN_PARENT_WAIT,
            event_sink: None,
            failure_text: default_failure_text,
        }
    }

    /// A longer wait than the default. A shorter one is raised to it: the helper runs through the quit
    /// drain, and one that launched during it would find the app still running and give up.
    pub fn parent_wait(mut self, wait: Duration) -> Self {
        self.parent_wait = wait.max(MIN_PARENT_WAIT);
        self
    }

    /// Receives `(event, detail)` diagnostics from [`relaunch_self`]. Without one they are dropped.
    pub fn event_sink(mut self, sink: fn(&str, &str)) -> Self {
        self.event_sink = Some(sink);
        self
    }

    /// The app's own words for the message shown when it did not open again. Set it on the protocol
    /// passed to [`dispatch`]: the helper shows it.
    pub fn failure_text(mut self, text: fn(&ReopenFailure) -> String) -> Self {
        self.failure_text = text;
        self
    }

    fn event(&self, event: &str, detail: &str) {
        if let Some(sink) = self.event_sink {
            sink(event, detail);
        }
    }
}

pub fn spawn(protocol: &Protocol) -> io::Result<()> {
    start(protocol).map(drop)
}

fn start(protocol: &Protocol) -> io::Result<OwnedChild> {
    if !cfg!(any(target_os = "macos", windows)) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "update relaunch requires macOS or Windows",
        ));
    }
    let executable = std::env::current_exe()?;
    let mut command = rightkit_child_process::OwnedCommand::new(&executable);
    command
        .command_mut()
        .arg(&protocol.helper_arg)
        .arg(std::process::id().to_string())
        .stdout(Stdio::piped());
    let mut helper = command.spawn_uncontained_detached_strict()?;
    let stdout = helper.take_stdout();
    match wait_until_ready(&mut helper, stdout) {
        Ok(()) => Ok(helper),
        Err(error) => {
            stop(helper, None); // the app stays open, so nothing may wait for its end
            Err(error)
        }
    }
}

/// What the helper prints once it runs, before it waits for this process.
const READY: &str = "rightkit-relaunch-helper-ready";

/// A program that starts can still end at once: a new version the system refuses, a missing library. The app
/// must learn that while it is still open. A helper that says nothing but lives is slow, or an older version.
fn wait_until_ready(
    helper: &mut OwnedChild,
    stdout: Option<impl Read + Send + 'static>,
) -> io::Result<()> {
    let (tx, rx) = mpsc::channel();
    if let Some(stdout) = stdout {
        std::thread::Builder::new()
            .name("rk-shell-relaunch-ready".into())
            .spawn(move || {
                let mut lines = BufReader::new(stdout).lines().map_while(Result::ok);
                let _ = tx.send(lines.any(|line| line == READY));
            })?;
    }
    if rx.recv_timeout(Duration::from_secs(5)) == Ok(true) {
        return Ok(());
    }
    match helper.wait_timeout(Duration::from_secs(1))? {
        Some(status) => Err(io::Error::other(format!(
            "the helper ended at once: {status}"
        ))),
        None => Ok(()),
    }
}

/// None means ordinary startup. Every reserved-protocol invocation exits here,
/// including malformed invocations; none may reach Tauri or single-instance setup.
/// Call it first in `main`, before any app state is read.
pub fn dispatch(protocol: &Protocol) -> Option<i32> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if !args.iter().any(|arg| {
        arg.to_string_lossy()
            .starts_with(protocol.flag_prefix.as_str())
    }) {
        return None;
    }
    let pid = match args.as_slice() {
        [flag, pid] if flag == protocol.helper_arg.as_str() => pid.to_str().and_then(|text| {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            text.parse::<u32>()
                .ok()
                .filter(|pid| *pid != 0 && *pid != std::process::id())
        }),
        _ => None,
    };
    let Some(pid) = pid else {
        eprintln!("invalid update relaunch helper arguments");
        return Some(64);
    };
    Some(match relaunch(protocol, pid) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("update relaunch helper failed: {error}");
            1
        }
    })
}

fn relaunch(protocol: &Protocol, pid: u32) -> io::Result<()> {
    // Nobody may be reading any more; that is no reason to stop.
    let _ = writeln!(io::stdout(), "{READY}");
    // No caller-controlled program, argv, bundle, or shell fragment is accepted.
    let executable = std::env::current_exe()?;
    let path = bundle_of(&executable).unwrap_or(&executable);
    let app = path.file_stem().unwrap_or_default().to_string_lossy();
    // A parent that cannot be waited for is no reason to leave the user without the app.
    if let Err(error) = wait_for_parent(pid, protocol.parent_wait) {
        eprintln!("update relaunch helper: wait for the old process: {error}");
    }
    reopen(
        || open_app(&executable),
        |error, tries_again| {
            let text = (protocol.failure_text)(&ReopenFailure {
                app: &app,
                path,
                error,
                tries_again,
            });
            let options = StartupErrorOptions::new().windows_foreground(true);
            crate::startup_error::show_with(&app, &text, &options);
        },
        Duration::from_secs(2),
    )
}

const TRIES: u32 = 3;

/// Two rounds of [`TRIES`], a `pause` apart; `tell` after each round that failed.
fn reopen(
    mut open: impl FnMut() -> io::Result<()>,
    mut tell: impl FnMut(&io::Error, bool),
    pause: Duration,
) -> io::Result<()> {
    let mut round = || {
        let mut result = open();
        for _ in 1..TRIES {
            if result.is_ok() {
                break;
            }
            std::thread::sleep(pause);
            result = open();
        }
        result
    };
    let Err(error) = round() else { return Ok(()) };
    tell(&error, true);
    let Err(error) = round() else { return Ok(()) };
    tell(&error, false);
    Err(error)
}

/// Open the app. An error also when `open` reports one, or when the program ends with a failure at once.
fn open_app(executable: &Path) -> io::Result<()> {
    let mut command = launch_command(executable);
    // The helper's own output ends in a pipe that closed with the old app.
    command.command_mut().stdout(Stdio::null());
    let mut started = command.spawn_uncontained_detached_strict()?;
    let watch = if bundle_of(executable).is_some() {
        Duration::from_secs(30) // `open` ends when the app has started
    } else {
        Duration::from_secs(2)
    };
    match started.wait_timeout(watch)? {
        Some(status) if !status.success() => Err(io::Error::other(status.to_string())),
        _ => Ok(()),
    }
}

/// Spawn the helper, release the single-instance claim and exit this process: the shared sequence
/// for an update relaunch, a retry from a startup-error screen, or any ordinary restart.
///
/// The helper is started first, and must say that it runs. When that fails this is an error and nothing has changed: the app
/// stays open with its claim. With the shell's quit drain on ([`crate::ShellBuilder::quit_drain`]) the
/// quit then starts, and the claim stays held while the renderer drains. If the app cancels the exit,
/// the helper is stopped by the next Quit from the menu or tray, or 30 s after the drain bound; another
/// exit inside that time still relaunches, a later one does not. A second call while the first is on its
/// way starts no second helper.
///
/// `marker` is an optional restart marker: a file written (atomically, parent directories created)
/// BEFORE the helper spawns, so the incoming process can tell this restart is the host's own and
/// consume it with [`crate::launch_origin::consume_marker`]. Best-effort: a marker that cannot be
/// written costs one slow launch, never a broken one. It is removed again if the helper does not start
/// or is stopped.
/// `reason` is written to the event sink.
pub fn relaunch_self(
    app: &tauri::AppHandle,
    protocol: &Protocol,
    reason: &str,
    marker: Option<&Path>,
) -> Result<(), String> {
    // One at a time: with the drain on, a second request then finds the first one's helper.
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let state = app.try_state::<crate::ShellState>();
    let held = begin_relaunch(
        state.as_ref().map(|state| &state.quit),
        || start_with_marker(protocol, reason, marker),
        // Release the single-instance socket explicitly before exiting, so even a
        // helper that wins the race early finds no owner.
        crate::single_instance::SingleInstance::destroy,
    )?;
    drop(one); // the quit may wait for the main thread
    if held {
        crate::lifecycle::request_quit(app, "exit-requested");
    } else {
        app.exit(0);
    }
    Ok(())
}

/// A started helper, waiting for this process to exit. Dropped before [`Waiting::leave`], it is stopped.
struct Waiting(Option<Box<dyn FnOnce() + Send>>);

impl Waiting {
    fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(stop)))
    }

    /// The app is leaving: the helper goes on.
    fn leave(mut self) {
        self.0 = None;
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop();
        }
    }
}

/// Start the helper, then `release` the claim now, or with the quit drain on, when the app is really
/// leaving. `true`: the release was held, and the caller starts the quit. An error changes nothing. A
/// second request while the first is on its way starts no second helper.
fn begin_relaunch(
    quit: Option<&Arc<QuitGate>>,
    start: impl FnOnce() -> Result<Waiting, String>,
    release: impl FnOnce() + Send + 'static,
) -> Result<bool, String> {
    let quit = quit.filter(|quit| quit.enabled());
    if quit.is_some_and(|quit| quit.relaunch_waiting(Instant::now())) {
        return Ok(true);
    }
    let waiting = start()?;
    let leave = move || {
        waiting.leave();
        release();
    };
    match quit {
        Some(quit) => {
            let lapse = quit.defer_relaunch(leave);
            let gate = Arc::clone(quit);
            // Without the thread a cancelled helper waits out its limit, finds the app and gives up.
            let _ = std::thread::Builder::new()
                .name("rk-shell-relaunch-lapse".into())
                .spawn(move || {
                    std::thread::sleep(lapse);
                    gate.expire_relaunch(Instant::now());
                });
            Ok(true)
        }
        None => {
            leave();
            Ok(false)
        }
    }
}

fn start_with_marker(
    protocol: &Protocol,
    reason: &str,
    marker: Option<&Path>,
) -> Result<Waiting, String> {
    if let Some(marker) = marker {
        if let Some(parent) = marker.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = rightkit_fs::atomic::atomic_write(marker, b"1");
    }
    match start(protocol) {
        Ok(helper) => {
            protocol.event("relaunch_self", &format!("reason={reason} helper=spawned"));
            let (protocol, reason) = (protocol.clone(), reason.to_owned());
            let marker = marker.map(Path::to_path_buf);
            Ok(Waiting::new(move || {
                stop(helper, marker.as_deref());
                protocol.event("relaunch_self", &format!("reason={reason} helper=stopped"));
            }))
        }
        Err(error) => {
            if let Some(marker) = marker {
                let _ = std::fs::remove_file(marker);
            }
            let error = format!("spawn relaunch helper: {error}");
            protocol.event("relaunch_self", &format!("reason={reason} failed={error}"));
            Err(error)
        }
    }
}

/// The exit was cancelled: the helper must not outlive it.
fn stop(mut helper: OwnedChild, marker: Option<&Path>) {
    let _ = helper.terminate_tree_bounded(Duration::from_secs(1));
    if let Some(marker) = marker {
        let _ = std::fs::remove_file(marker);
    }
}

/// What [`rightkit_relaunch_for_update`] relaunches with: the app's [`Protocol`] and the optional restart
/// marker, supplied once by the app with [`install`]. The protocol must be the one the app's `main` passes
/// to [`dispatch`].
pub struct RelaunchService {
    protocol: Protocol,
    marker: Option<PathBuf>,
}

/// Manage the [`RelaunchService`] the command uses. `false` when one was already installed (the first one
/// stays). `marker` is written before the helper spawns, as for [`relaunch_self`].
pub fn install<R: Runtime>(
    app: &AppHandle<R>,
    protocol: Protocol,
    marker: Option<PathBuf>,
) -> bool {
    app.manage(RelaunchService { protocol, marker })
}

fn not_configured() -> ShellError {
    ShellError::Unsupported("relaunch for update is not configured".into())
}

/// Restart the app after an update installed, PID-ordered ([`relaunch_self`], reason `update`, with the
/// installed marker): a detached helper waits for this process to exit, then launches the replacement, so
/// the single-instance guard never sees both. Not `tauri::process::restart`, which spawns first.
///
/// Success means the helper is running and the quit has begun, not that the new version is running: the app
/// may still be draining, and the helper launches the replacement only after this process has exited. When
/// the helper cannot be started this is an error and the app stays open.
///
/// Answers `unsupported` until the app calls [`install`]. A webview the shell's caller gate does not trust
/// (a content webview, a foreign page) is refused when the shell is installed; an app that does not install
/// the shell has no registry to ask, so the command is then open to its own webviews, as an app-local command
/// is. List it in the app's `generate_handler!`, or take it from [`crate::handler!`].
#[tauri::command]
pub async fn rightkit_relaunch_for_update(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<(), ShellError> {
    if app.try_state::<crate::ShellState>().is_some() {
        crate::caller_gate::require_app_caller(&webview)?;
    }
    let service = app
        .try_state::<RelaunchService>()
        .ok_or_else(not_configured)?;
    relaunch_self(&app, &service.protocol, "update", service.marker.as_deref())
        .map_err(ShellError::Other)
}

/// The macOS bundle this executable is the program of.
fn bundle_of(executable: &Path) -> Option<&Path> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    executable
        .parent()
        .filter(|dir| dir.file_name().is_some_and(|name| name == "MacOS"))
        .and_then(|dir| dir.parent())
        .filter(|dir| dir.file_name().is_some_and(|name| name == "Contents"))
        .and_then(|dir| dir.parent())
        .filter(|dir| {
            dir.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
}

fn launch_command(executable: &Path) -> rightkit_child_process::OwnedCommand {
    if let Some(bundle) = bundle_of(executable) {
        let mut command = rightkit_child_process::OwnedCommand::new("/usr/bin/open");
        command.command_mut().arg("-a").arg(bundle);
        return command;
    }
    rightkit_child_process::OwnedCommand::new(executable)
}

#[cfg(target_os = "macos")]
fn wait_for_parent(pid: u32, wait: Duration) -> io::Result<()> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid parent PID"))?;
    let started = Instant::now();
    loop {
        // Signal 0 checks existence without delivering any signal. Positive PID only.
        if unsafe { libc::kill(pid, 0) } != 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ESRCH) => return Ok(()),
                Some(libc::EPERM) => {}
                _ => return Err(error),
            }
        }
        let remaining = wait.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100).min(remaining));
    }
    // Launch after the bound even if the PID persists.
    Ok(())
}

#[cfg(windows)]
fn wait_for_parent(pid: u32, wait: Duration) -> io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    // A retained process handle avoids PID reuse during this bounded wait.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(()) // Parent already exited before helper acquired its handle.
        } else {
            Err(error)
        };
    }
    // DWORD::MAX is INFINITE, not a finite timeout. Reserve that sentinel.
    let millis = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    let result = unsafe { WaitForSingleObject(handle, millis) };
    let error = io::Error::last_os_error();
    unsafe { CloseHandle(handle) };
    match result {
        WAIT_OBJECT_0 | WAIT_TIMEOUT => Ok(()),
        _ => Err(error),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn wait_for_parent(_pid: u32, _wait: Duration) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "update relaunch requires macOS or Windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quit::QuitStep;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn update_relaunch_passes_the_path_as_an_argv_value() {
        // A path that a shell would expand or split reaches the program whole.
        let executable = PathBuf::from("/opt/Example $(x) 'y'/example");
        let mut command = launch_command(&executable);
        let command = command.command_mut();
        assert_eq!(command.get_program(), executable.as_os_str());
        assert_eq!(command.get_args().count(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundled_app_relaunches_through_open_with_the_bundle_as_one_argument() {
        let mut command = launch_command(Path::new(
            "/Applications/Example 'y' $(x).app/Contents/MacOS/example",
        ));
        let command = command.command_mut();
        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-a", "/Applications/Example 'y' $(x).app"]
        );
    }

    /// `opens_at`: the try that succeeds, if one does. Answers the tries made and what the user was told.
    fn reopened(opens_at: Option<u32>) -> (bool, u32, Vec<bool>) {
        let (mut tries, mut told) = (0, Vec::new());
        let result = reopen(
            || {
                tries += 1;
                match opens_at {
                    Some(at) if tries >= at => Ok(()),
                    _ => Err(io::Error::other("does not open")),
                }
            },
            |_, tries_again| told.push(tries_again),
            Duration::ZERO,
        );
        (result.is_ok(), tries, told)
    }

    #[test]
    fn an_app_that_does_not_open_again_is_never_silent() {
        assert_eq!(reopened(Some(1)), (true, 1, vec![]));
        assert_eq!(reopened(Some(3)), (true, 3, vec![]));
        assert_eq!(reopened(Some(4)), (true, 4, vec![true]));
        assert_eq!(reopened(None), (false, 6, vec![true, false]));
    }

    #[test]
    fn the_failure_message_names_the_app_the_error_and_the_way_out() {
        let error = io::Error::other("exit status: 1");
        let text = |tries_again| {
            default_failure_text(&ReopenFailure {
                app: "Example",
                path: Path::new("/Applications/Example.app"),
                error: &error,
                tries_again,
            })
        };
        for part in ["Example", "exit status: 1", "try again"] {
            assert!(text(true).contains(part), "{part}: {}", text(true));
        }
        for part in ["exit status: 1", "/Applications/Example.app"] {
            assert!(text(false).contains(part), "{part}: {}", text(false));
        }
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open_app(&dir.path().join("gone")).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundle_that_is_gone_and_a_program_that_fails_at_once_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open_app(&dir.path().join("Gone.app/Contents/MacOS/gone")).is_err());
        assert!(open_app(Path::new("/usr/bin/false")).is_err());
        assert!(open_app(Path::new("/usr/bin/true")).is_ok());
    }

    #[derive(Default)]
    struct Seen {
        stopped: AtomicBool,
        released: AtomicBool,
    }

    impl Seen {
        fn get(&self) -> (bool, bool) {
            let get = |flag: &AtomicBool| flag.load(Ordering::SeqCst);
            (get(&self.stopped), get(&self.released))
        }
    }

    fn begin(quit: Option<&Arc<QuitGate>>) -> (Arc<Seen>, Result<bool, String>) {
        let seen = Arc::new(Seen::default());
        let (stopped, released) = (Arc::clone(&seen), Arc::clone(&seen));
        let held = begin_relaunch(
            quit,
            || {
                Ok(Waiting::new(move || {
                    stopped.stopped.store(true, Ordering::SeqCst)
                }))
            },
            move || released.released.store(true, Ordering::SeqCst),
        );
        (seen, held)
    }

    fn drain_on() -> Arc<QuitGate> {
        Arc::new(QuitGate::new(Some(Duration::from_secs(3))))
    }

    #[test]
    fn with_the_drain_on_the_claim_is_held_until_the_app_leaves() {
        let quit = drain_on();
        let exiting = AtomicBool::new(false);
        let (seen, held) = begin(Some(&quit));
        assert_eq!(held, Ok(true));
        assert_eq!(quit.request(&exiting, true), QuitStep::Drain);
        assert_eq!(seen.get(), (false, false), "while draining");

        // The renderer finishes, then the event loop reaches its exit.
        exiting.store(true, Ordering::SeqCst);
        quit.finish();
        assert_eq!(seen.get(), (false, false));
        quit.take_relaunch(Instant::now()).expect("waiting")();
        assert_eq!(seen.get(), (false, true), "the helper goes on");
    }

    #[test]
    fn a_helper_that_does_not_start_is_an_error_and_the_app_stays() {
        let off = Arc::new(QuitGate::new(None));
        let on = drain_on();
        for quit in [None, Some(&off), Some(&on)] {
            let answer = begin_relaunch(quit, || Err("no helper".into()), || panic!("released"));
            assert_eq!(answer, Err("no helper".into()));
        }
        assert!(on.take_relaunch(Instant::now()).is_none());
        assert!(!on.draining());
    }

    #[test]
    fn a_cancelled_quit_stops_the_helper() {
        // By the user's next Quit, by the next relaunch, and by the time limit.
        let quit = drain_on();
        let cancelled_exit = || {
            let step = quit.request_exit(false, &AtomicBool::new(true), true);
            quit.exit_step(step, false, false, &AtomicBool::new(true));
        };
        let (first, _) = begin(Some(&quit));
        let again = begin_relaunch(Some(&quit), || panic!("a second helper"), || {});
        assert_eq!((again, first.get()), (Ok(true), (false, false)));
        cancelled_exit();
        let (second, _) = begin(Some(&quit));
        assert_eq!((first.get(), second.get()), ((true, false), (false, false)));
        cancelled_exit();
        quit.user_quit();
        assert_eq!(second.get(), (true, false));

        let (third, _) = begin(Some(&quit));
        quit.expire_relaunch(Instant::now());
        assert_eq!(third.get(), (false, false), "not yet due");
        quit.expire_relaunch(Instant::now() + Duration::from_secs(60));
        assert_eq!(third.get(), (true, false));
    }

    #[test]
    fn without_the_drain_the_claim_is_released_at_once() {
        let off = Arc::new(QuitGate::new(None));
        for quit in [None, Some(&off)] {
            let (seen, held) = begin(quit);
            assert_eq!((held, seen.get()), (Ok(false), (false, true)));
        }
        assert!(off.take_relaunch(Instant::now()).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stopping_ends_the_real_process_and_removes_its_marker() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("restart");
        std::fs::write(&marker, b"1").unwrap();
        let mut command = rightkit_child_process::OwnedCommand::new("/bin/sleep");
        command.command_mut().arg("60");
        let helper = command.spawn_uncontained_detached_strict().unwrap();
        let pid = libc::pid_t::try_from(helper.id()).unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        stop(helper, Some(&marker));
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "still running");
        assert!(!marker.exists());
    }

    #[test]
    fn the_helper_outwaits_the_longest_quit_drain() {
        let protocol = Protocol::new("--test-relaunch-helper");
        assert!(protocol.parent_wait > crate::quit::MAX_QUIT_DRAIN_BOUND);
        let shorter = protocol.clone().parent_wait(Duration::from_secs(10));
        assert_eq!(shorter.parent_wait, protocol.parent_wait);
    }
}
