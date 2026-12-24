//! The desktop side of a detached loopback daemon: adopt or spawn it, read its startup line, keep
//! its stderr log, hold the app's presence lease, restart it and quit around it. The host keeps one
//! [`DaemonHost`] in a `static` and supplies what only it knows through [`DaemonHostSpec`].

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_child_process::{OwnedChild, OwnedCommand};
use rightkit_daemon::loopback::app_client::{self, AppDaemon, AppPresence, AutostartClaimError};
use rightkit_daemon::loopback::LoopbackAdopt;
use rightkit_logs::{DetachedLog, Drainer, RotatingTextWriter};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

const LOG_FILE: &str = "daemon.log";
const RAW_LOG_FILE: &str = "daemon.log.raw";
const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
const LOG_DRAIN_INTERVAL: Duration = Duration::from_secs(1);
const STARTUP_LINE_LIMIT: usize = 64 * 1024;
const LOG_TAIL_BYTES: u64 = 16 * 1024;
const LOG_TAIL_LINES: usize = 8;
const LOG_TAIL_CHARS: usize = 1200;
const QUIT_BUDGET: Duration = Duration::from_secs(15);
const EXIT_POLL: Duration = Duration::from_millis(500);

/// How to reach the daemon, in the shape the webview receives it.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonConnection {
    /// Base URL on `127.0.0.1`.
    pub url: String,
    /// Bearer token.
    pub token: String,
    /// The daemon's database file.
    pub database_path: String,
}

impl DaemonConnection {
    /// The connection to a daemon listening on a loopback port.
    #[must_use]
    pub fn loopback(port: u16, token: String, database_path: String) -> Self {
        Self {
            url: format!("http://127.0.0.1:{port}"),
            token,
            database_path,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DaemonStartup {
    port: u16,
    token: String,
    database_path: String,
}

fn read_daemon_startup(stdout: Option<std::process::ChildStdout>) -> Result<DaemonStartup, String> {
    let stdout = stdout.ok_or_else(|| "daemon stdout unavailable".to_string())?;
    parse_daemon_startup(BufReader::new(stdout))
}

fn parse_daemon_startup<R: std::io::BufRead>(mut reader: R) -> Result<DaemonStartup, String> {
    let mut buffer = Vec::new();
    let options = rightkit_sidecar::ReadOptions {
        skip_empty_lines: false,
        ..rightkit_sidecar::ReadOptions::default()
    };
    match rightkit_sidecar::read_json_line_opts::<_, DaemonStartup>(
        &mut reader,
        &mut buffer,
        STARTUP_LINE_LIMIT,
        options,
    ) {
        Ok(Some(startup)) => Ok(startup),
        Ok(None) => Err("daemon did not report startup details".to_string()),
        Err(rightkit_sidecar::FrameError::EmptyLine) => {
            Err("daemon startup line was blank".to_string())
        }
        Err(rightkit_sidecar::FrameError::TooLarge { .. }) => {
            Err("daemon startup line was too long".to_string())
        }
        Err(rightkit_sidecar::FrameError::Io(error)) => Err(format!(
            "could not read the daemon startup line: {}",
            error.kind()
        )),
        Err(_) => Err("daemon startup line was not valid startup details".to_string()),
    }
}

fn read_log_tail(path: &Path, start: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let base = if start <= len { start } else { 0 };
    let from = base.max(len.saturating_sub(LOG_TAIL_BYTES));
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(LOG_TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if from > base {
        let _ = lines.next();
    }
    let mut kept: Vec<&str> = lines
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let keep_from = kept.len().saturating_sub(LOG_TAIL_LINES);
    let tail = kept.split_off(keep_from).join("\n");
    if tail.trim().is_empty() {
        return None;
    }
    let total = tail.chars().count();
    let capped: String = tail
        .chars()
        .skip(total.saturating_sub(LOG_TAIL_CHARS))
        .collect();
    Some(capped)
}

fn log_writer(path: &Path) -> RotatingTextWriter {
    RotatingTextWriter::new(path, LOG_MAX_BYTES).with_generations(3)
}

struct LogCapture {
    log: Arc<DetachedLog>,
    drainer: Option<Drainer>,
}

struct DaemonLog {
    path: Mutex<Option<PathBuf>>,
    capture: Mutex<Option<LogCapture>>,
}

impl DaemonLog {
    const fn new() -> Self {
        Self {
            path: Mutex::new(None),
            capture: Mutex::new(None),
        }
    }

    fn finish(&self) {
        let capture = self.capture.lock().ok().and_then(|mut guard| guard.take());
        if let Some(LogCapture { log, drainer }) = capture {
            if let Some(drainer) = drainer {
                drainer.stop();
            }
            if let Err(e) = log.finish() {
                eprintln!("[daemon.log] final drain failed: {e}");
            }
        }
    }

    /// Close the previous capture, rotate, and give the next child its stderr.
    fn stdio(&self, app: &AppHandle) -> Stdio {
        self.finish();
        let dir = app
            .path()
            .app_log_dir()
            .unwrap_or_else(|_| std::env::temp_dir());
        if let Err(error) = std::fs::create_dir_all(&dir) {
            eprintln!("[desktop] create_dir_all failed and was ignored: {error:?}");
        }
        let path = dir.join(LOG_FILE);
        let raw_dir = app
            .path()
            .app_cache_dir()
            .unwrap_or_else(|_| std::env::temp_dir());
        let sink = Arc::new(log_writer(&path));
        let log = Arc::new(DetachedLog::new(sink).with_raw_path(raw_dir.join(RAW_LOG_FILE)));
        if let Err(error) = log.finish() {
            eprintln!("[daemon] finish failed and was ignored: {error:?}");
        }
        if let Err(e) = RotatingTextWriter::new(&path, 0)
            .with_generations(3)
            .rotate_now()
        {
            eprintln!("[daemon.log] rotate {path:?} failed: {e}");
        }
        if let Ok(mut guard) = self.path.lock() {
            *guard = Some(path.clone());
        }
        let file = match log.stderr_file() {
            Ok(file) => file,
            Err(_) => return Stdio::null(),
        };
        let drainer = log.spawn_drainer(LOG_DRAIN_INTERVAL).ok();
        if let Ok(mut guard) = self.capture.lock() {
            *guard = Some(LogCapture { log, drainer });
        }
        Stdio::from(file)
    }

    /// The log file and its current length, so a later failure quotes only what came after.
    fn window(&self) -> Option<(PathBuf, u64)> {
        let path = self.path.lock().ok().and_then(|guard| guard.clone())?;
        let start = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        Some((path, start))
    }

    fn event(&self, app: &AppHandle, message: &str) {
        let dir = app
            .path()
            .app_log_dir()
            .unwrap_or_else(|_| std::env::temp_dir());
        let path = dir.join(LOG_FILE);
        let line = rightkit_logs::scrub_text(&format!("[shell-lifecycle] {message}"));
        let sink = self
            .capture
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|capture| capture.log.sink().clone()));
        tauri::async_runtime::spawn_blocking(move || {
            let sink = sink.unwrap_or_else(|| Arc::new(log_writer(&path)));
            if let Err(error) = sink.write_line(&line) {
                eprintln!("[desktop] write_line failed and was ignored: {error:?}");
            }
        });
    }
}

/// The daemon program and arguments to start.
pub struct DaemonLaunch {
    pub executable: PathBuf,
    pub args: Vec<String>,
}

impl DaemonLaunch {
    /// The command that runs this launch, its arguments applied.
    #[must_use]
    pub fn command(&self) -> Command {
        let mut command = rightkit_child_process::command_std(&self.executable);
        command.args(&self.args);
        command
    }
}

/// Where an app's daemon binary is found.
pub struct DaemonLaunchSpec {
    /// The resource folder holding the bundled binary.
    pub resource_dir: &'static str,
    /// The binary name without the platform's executable suffix.
    pub binary_name: &'static str,
    /// The repository folder holding the Cargo workspace that builds it in development.
    pub workspace_dir: &'static str,
    pub args: &'static [&'static str],
    /// The error when no repository is found above the current directory.
    pub no_repository: &'static str,
    /// The error when the repository holds no built binary.
    pub not_built: fn(&Path) -> String,
}

impl DaemonLaunchSpec {
    fn executable_name(&self) -> String {
        format!("{}{}", self.binary_name, std::env::consts::EXE_SUFFIX)
    }

    fn launch(&self, executable: PathBuf) -> DaemonLaunch {
        DaemonLaunch {
            executable,
            args: self.args.iter().map(|arg| (*arg).to_string()).collect(),
        }
    }

    /// The bundled binary, else the development build (`debug` before `release`) of the repository
    /// above the current directory.
    pub fn resolve(&self, app: &AppHandle) -> Result<DaemonLaunch, String> {
        let name = self.executable_name();
        if let Ok(path) = app.path().resolve(
            format!("{}/{name}", self.resource_dir),
            tauri::path::BaseDirectory::Resource,
        ) {
            if path.exists() {
                return Ok(self.launch(path));
            }
        }

        let repo = self
            .find_repo_root()
            .ok_or_else(|| self.no_repository.to_string())?;

        for profile in ["debug", "release"] {
            let binary = repo
                .join(self.workspace_dir)
                .join("target")
                .join(profile)
                .join(&name);
            if binary.exists() {
                return Ok(self.launch(binary));
            }
        }

        Err((self.not_built)(&repo))
    }

    fn find_repo_root(&self) -> Option<PathBuf> {
        let mut dir = std::env::current_dir().ok()?;
        loop {
            if dir.join(self.workspace_dir).join("Cargo.toml").exists() {
                return Some(dir);
            }
            if !dir.pop() {
                return None;
            }
        }
    }
}

/// What the host supplies.
pub struct DaemonHostSpec {
    /// The app's daemon discovery and spawn claim.
    pub daemon: fn() -> AppDaemon,
    /// The daemon command with its arguments and environment. The host sets stdout and stderr.
    pub command: fn(&AppHandle) -> Result<Command, String>,
    /// Runs after every successful start or adoption, before the presence lease is taken.
    pub connected: fn(&AppHandle, &DaemonConnection),
    /// Presence client kind.
    pub presence_kind: &'static str,
    /// Presence client label.
    pub presence_label: &'static str,
}

/// The app's side of [`DaemonHost::handle_run_event`].
pub struct DaemonRunHost {
    /// Closing this window quits the app.
    pub main_label: &'static str,
    /// The first-run setup window.
    pub setup_label: &'static str,
    /// Save the placement of a window soon, after a move or a resize.
    pub schedule_save: fn(&AppHandle, &str),
    /// Save the placement of a window before the app ends.
    pub save_now: fn(&AppHandle, &str),
    /// The setup window is closing.
    pub setup_closing: fn(&AppHandle),
}

/// The supervisor of one daemon.
pub struct DaemonHost {
    spec: DaemonHostSpec,
    child: Mutex<Option<OwnedChild>>,
    start: tokio::sync::Mutex<()>,
    connection: Mutex<Option<DaemonConnection>>,
    we_spawned: AtomicBool,
    presence: Mutex<Option<AppPresence>>,
    exit_claimed: AtomicBool,
    log: DaemonLog,
}

impl DaemonHost {
    /// A supervisor with nothing running.
    #[must_use]
    pub const fn new(spec: DaemonHostSpec) -> Self {
        Self {
            spec,
            child: Mutex::new(None),
            start: tokio::sync::Mutex::const_new(()),
            connection: Mutex::new(None),
            we_spawned: AtomicBool::new(false),
            presence: Mutex::new(None),
            exit_claimed: AtomicBool::new(false),
            log: DaemonLog::new(),
        }
    }

    /// The current connection, if the daemon has been started or adopted.
    ///
    /// # Errors
    ///
    /// The lock is poisoned.
    pub fn connection(&self) -> Result<Option<DaemonConnection>, String> {
        Ok(self
            .connection
            .lock()
            .map_err(|_| "daemon info lock poisoned".to_string())?
            .clone())
    }

    fn set_connection(&self, value: Option<DaemonConnection>) -> Result<(), String> {
        *self
            .connection
            .lock()
            .map_err(|_| "daemon info lock poisoned".to_string())? = value;
        Ok(())
    }

    /// Reuse the running child, adopt a live daemon, or spawn one.
    ///
    /// # Errors
    ///
    /// The daemon could not be started or reached.
    pub async fn start(&'static self, app: &AppHandle) -> Result<DaemonConnection, String> {
        let app = app.clone();
        let _start_guard = self.start.lock().await;
        {
            let mut current = self
                .child
                .lock()
                .map_err(|_| "daemon lock poisoned".to_string())?;
            if let Some(child) = current.as_mut() {
                if child.try_wait().map_err(|e| e.to_string())?.is_none() {
                    return self.connection()?.ok_or_else(|| {
                        "daemon is running but connection details are unavailable".to_string()
                    });
                }
                *current = None;
                self.set_connection(None)?;
            }
        }

        let daemon = (self.spec.daemon)();
        let connection = match daemon.adopt_or_spawn().await {
            LoopbackAdopt::Adopt(record) => {
                self.we_spawned.store(false, Ordering::SeqCst);
                DaemonConnection::loopback(record.port, record.token, record.database_path)
            }
            LoopbackAdopt::Spawn => match daemon.acquire_autostart_claim() {
                Ok(_claim) => {
                    let connection = self.spawn(&app)?;
                    self.we_spawned.store(true, Ordering::SeqCst);
                    connection
                }
                Err(error @ AutostartClaimError::Contended(_)) => {
                    let record = daemon
                        .wait_for_claim_winner()
                        .await
                        .ok_or_else(|| error.to_string())?;
                    self.we_spawned.store(false, Ordering::SeqCst);
                    DaemonConnection::loopback(record.port, record.token, record.database_path)
                }
                Err(error) => return Err(error.to_string()),
            },
        };

        self.set_connection(Some(connection.clone()))?;
        (self.spec.connected)(&app, &connection);
        self.attach_presence(app, connection.clone());

        Ok(connection)
    }

    fn spawn(&self, app: &AppHandle) -> Result<DaemonConnection, String> {
        let mut command = (self.spec.command)(app)?;
        let stderr = self.log.stdio(app);
        let log_window = self.log.window();
        command.stdout(Stdio::piped()).stderr(stderr);
        let mut child = OwnedCommand::from_command(command)
            .spawn()
            .map_err(|e| format!("failed to start daemon: {e}"))?;

        let startup = match read_daemon_startup(child.take_stdout()) {
            Ok(startup) => startup,
            Err(error) => {
                drop(child);
                self.log.finish();
                let tail = log_window.and_then(|(path, start)| read_log_tail(&path, start));
                return Err(match tail {
                    Some(tail) => format!("{error}\nDaemon log:\n{tail}"),
                    None => error,
                });
            }
        };
        let connection =
            DaemonConnection::loopback(startup.port, startup.token, startup.database_path);

        if let Ok(mut current) = self.child.lock() {
            *current = Some(child);
        }

        Ok(connection)
    }

    fn attach_presence(&'static self, app: AppHandle, connection: DaemonConnection) {
        if let Some(previous) = self.take_presence() {
            let log_app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(error) = previous.detach() {
                    self.log_event(&log_app, &format!("presence detach failed: {error}"));
                }
            });
        }
        tauri::async_runtime::spawn(async move {
            match app_client::attach_presence(
                &connection.url,
                &connection.token,
                self.spec.presence_kind,
                Some(self.spec.presence_label),
            )
            .await
            {
                Ok(presence) => {
                    let log_app = app.clone();
                    if let Err(error) = presence.start_heartbeat(move |error| {
                        self.log_event(&log_app, &format!("heartbeat failed: {error}"));
                    }) {
                        self.log_event(&app, &format!("heartbeat did not start: {error}"));
                    }
                    if let Ok(mut guard) = self.presence.lock() {
                        *guard = Some(presence);
                    }
                }
                Err(reason) => self.log_event(
                    &app,
                    &format!("proceeding without presence attachment: {reason}"),
                ),
            }
        });
    }

    fn take_presence(&self) -> Option<AppPresence> {
        self.presence.lock().ok().and_then(|mut guard| guard.take())
    }

    async fn detach_presence(&self, app: &AppHandle) {
        if let Some(presence) = self.take_presence() {
            match tauri::async_runtime::spawn_blocking(move || presence.detach()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    self.log_event(app, &format!("presence detach failed: {error}"));
                }
                Err(error) => {
                    eprintln!("[desktop] spawn_blocking failed and was ignored: {error:?}");
                }
            }
        }
    }

    /// Release the lease, kill the owned child and forget the connection. The host then calls
    /// [`Self::start`] again.
    ///
    /// # Errors
    ///
    /// A lock is poisoned.
    pub async fn stop_for_restart(&self, app: &AppHandle) -> Result<(), String> {
        self.detach_presence(app).await;

        {
            let mut current = self
                .child
                .lock()
                .map_err(|_| "daemon lock poisoned".to_string())?;
            if let Some(child) = current.as_mut() {
                if let Err(error) = child.terminate_tree() {
                    eprintln!("[daemon] terminate_tree failed and was ignored: {error:?}");
                }
            }
            *current = None;
        }

        self.set_connection(None)?;
        self.we_spawned.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Stop the daemon, then start it again through the host's own `start` (which records the
    /// outcome its way). A daemon that could not be stopped is not started.
    ///
    /// # Errors
    ///
    /// The stop failed, or `start` did.
    pub async fn restart<F, Fut>(
        &self,
        app: AppHandle,
        start: F,
    ) -> Result<DaemonConnection, String>
    where
        F: FnOnce(AppHandle) -> Fut,
        Fut: std::future::Future<Output = Result<DaemonConnection, String>>,
    {
        self.stop_for_restart(&app).await?;
        start(app).await
    }

    fn spawned_still_running(&self) -> bool {
        self.child
            .lock()
            .ok()
            .and_then(|mut guard| {
                guard
                    .as_mut()
                    .map(|child| child.try_wait().ok().flatten().is_none())
            })
            .unwrap_or(false)
    }

    async fn detach_and_wait_for_exit(&self, app: &AppHandle) {
        self.detach_presence(app).await;

        if !self.we_spawned.load(Ordering::SeqCst) {
            return;
        }

        let deadline = Instant::now() + app_client::CLOSE_EXIT_WAIT;
        loop {
            if !self.spawned_still_running() {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            tokio::time::sleep(EXIT_POLL.min(deadline - now)).await;
        }

        if self.spawned_still_running() {
            self.log_event(
                app,
                "daemon left running at close (busy or resident); it exits by its own rule",
            );
        }
    }

    /// The current connection, refusing with `absent` when there is none.
    ///
    /// # Errors
    ///
    /// No daemon has been started or adopted, or the lock is poisoned.
    pub fn require_connection(&self, absent: &str) -> Result<DaemonConnection, String> {
        self.connection()?.ok_or_else(|| absent.to_string())
    }

    /// Run the quit sequence off the event loop, then exit the app with code 0.
    pub fn quit_then_exit(&'static self, app: &AppHandle) {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            self.quit_within_budget(&handle).await;
            handle.exit(0);
        });
    }

    /// Keep the daemon and the main window's placement in order over the app's run events. The first
    /// exit request or close of the main window saves the placement, holds the exit back, and quits
    /// the daemon before the app; the exit that follows passes. At the end the instance claim is
    /// released before the last of the daemon's log is drained.
    pub fn handle_run_event(
        &'static self,
        app: &AppHandle,
        event: &RunEvent,
        host: &DaemonRunHost,
    ) {
        match event {
            RunEvent::Exit => {
                crate::instance_claim::release(app);
                self.finish_log_capture();
            }
            RunEvent::ExitRequested { api, .. } => {
                self.log_event(app, "run event: exit requested");
                if self.claim_exit_cleanup() {
                    (host.save_now)(app, host.main_label);
                    api.prevent_exit();
                    self.quit_then_exit(app);
                }
            }
            RunEvent::WindowEvent { label, event, .. } => match event {
                WindowEvent::Moved(_) | WindowEvent::Resized(_) if label == host.main_label => {
                    (host.schedule_save)(app, label);
                }
                WindowEvent::CloseRequested { api, .. }
                    if label == host.main_label && self.claim_exit_cleanup() =>
                {
                    self.log_event(app, &format!("window event: {label} close requested"));
                    (host.save_now)(app, label);
                    api.prevent_close();
                    self.quit_then_exit(app);
                }
                WindowEvent::CloseRequested { .. } if label == host.setup_label => {
                    self.log_event(app, &format!("window event: {label} close requested"));
                    (host.setup_closing)(app);
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// True for the first caller only: that caller runs the exit sequence.
    pub fn claim_exit_cleanup(&self) -> bool {
        !self.exit_claimed.swap(true, Ordering::SeqCst)
    }

    /// Release the lease and wait for a daemon this app spawned, within the quit budget.
    pub async fn quit_within_budget(&self, app: &AppHandle) {
        if within_budget(QUIT_BUDGET, self.detach_and_wait_for_exit(app))
            .await
            .is_none()
        {
            self.log_event(app, "quit budget exceeded; exiting without waiting further");
        }
    }

    /// Run the quit sequence on SIGTERM. `before_quit` saves the host's own state.
    #[cfg(target_os = "linux")]
    pub fn quit_on_terminate_signal(&'static self, app: &AppHandle, before_quit: fn(&AppHandle)) {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut terminate =
                match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                    Ok(signal) => signal,
                    Err(error) => {
                        self.log_event(&handle, &format!("SIGTERM handler not installed: {error}"));
                        return;
                    }
                };
            if terminate.recv().await.is_none() {
                return;
            }
            self.log_event(&handle, "signal: SIGTERM, quitting");
            if self.claim_exit_cleanup() {
                before_quit(&handle);
                self.quit_within_budget(&handle).await;
            }
            handle.exit(0);
        });
    }

    /// Append one scrubbed line to the daemon log.
    pub fn log_event(&self, app: &AppHandle, message: &str) {
        self.log.event(app, message);
    }

    /// Drain the daemon's stderr capture for the last time.
    pub fn finish_log_capture(&self) {
        self.log.finish();
    }
}

async fn within_budget<F: std::future::Future>(budget: Duration, work: F) -> Option<F::Output> {
    tokio::time::timeout(budget, work).await.ok()
}

/// Define, in the calling module, the `start_daemon` and `restart_daemon` commands over the app's
/// [`DaemonHost`] `host` (feature `logs`). Every start records a `daemon_start` event with its
/// outcome, filtered to the app's `log_fields`.
#[macro_export]
macro_rules! daemon_commands {
    (host: $host:expr, log_fields: $log_fields:expr $(,)?) => {
        #[::tauri::command]
        pub async fn start_daemon(
            app: ::tauri::AppHandle,
        ) -> ::std::result::Result<$crate::daemon_host::DaemonConnection, ::std::string::String> {
            let result = $host.start(&app).await;
            $crate::logs_commands::record_outcome(
                &app,
                "daemon_start",
                result.is_ok(),
                "ready",
                "start_failed",
                $log_fields,
            );
            result
        }

        #[::tauri::command]
        pub async fn restart_daemon(
            app: ::tauri::AppHandle,
        ) -> ::std::result::Result<$crate::daemon_host::DaemonConnection, ::std::string::String> {
            $host.restart(app, start_daemon).await
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_exit_request_runs_the_cleanup() {
        let host = DaemonHost::new(DaemonHostSpec {
            daemon: || AppDaemon::new(None, 1, "test"),
            command: |_| Err("not started".to_string()),
            connected: |_, _| {},
            presence_kind: "app",
            presence_label: "test",
        });
        assert!(host.claim_exit_cleanup());
        assert!(!host.claim_exit_cleanup());
    }
    #[test]
    fn a_connection_asked_for_before_the_daemon_is_up_is_refused_with_the_reason_given() {
        let host = DaemonHost::new(DaemonHostSpec {
            daemon: || AppDaemon::new(None, 1, "test"),
            command: |_| Err("not started".to_string()),
            connected: |_, _| {},
            presence_kind: "app",
            presence_label: "test",
        });
        assert_eq!(
            host.require_connection("the daemon is not running")
                .map(|info| info.url),
            Err("the daemon is not running".to_string())
        );
    }
}
