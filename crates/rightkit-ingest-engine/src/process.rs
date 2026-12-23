//! The resident engine process of a desktop ingestion app.
//!
//! Communicates with the Tauri shell over line-delimited JSON on stdio
//! (`rightkit_sidecar::wire::Frame` carrying `EngineRequest` calls). `<engine> transcribe <inputs>`
//! runs headless single or batch jobs and exits (see `main_cli.rs`);
//! `<engine> doctor` prints a health report.
//! Desktop mode: stdout = protocol only; stderr = logs. One line per frame.
//!
//! Lifecycle:
//!   1. Emit `hello` (engine, version, contract_version) on boot.
//!   2. Receive the `init` request `{ settings, paths, entitlements, auth }`.
//!      Spin up a `tokio::sync::broadcast::Sender<EngineEvent>` (the engine
//!      emits events; the shell maps them back to `app.emit("job://update", ...)`).
//!      Start the queue worker with a `BroadcastEventSink` that forwards
//!      `JobUpdate` / `JobKind` events.
//!   3. Answer `init` once the engine is built.
//!   4. Loop: parse request frames, dispatch `EngineRequest` methods to the
//!      queue, answer each with a `response` frame. The snapshot requests
//!      (`set_settings`, `replace_entitlements`, `replace_auth_state`) update
//!      the engine's snapshots in place. `shutdown` triggers an orderly exit.
//!
//! The sidecar is the extraction authority: queue, history, doctor, runtime
//! status/install, website/article, PDF, image OCR, Threads, Instagram media,
//! and ASR work all run here.

use crate::runtime;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use crate::event_sink::BroadcastEventSink;
use crate::history;
use crate::logging as obs;
use crate::queue::Queue;
use rightkit_ingest_protocol::host::IngestHostConfig;
use rightkit_ingest_protocol::{
    AuthStateSnapshot, EngineEvent, EnginePaths, EngineRequest, EntitlementsSnapshot, Frame,
    Settings,
};
use rightkit_media_fetch::detect::classify;
use rightkit_speech_client::HostRole;

const RPC_VERSION: u32 = rightkit_ingest_protocol::ENGINE_CONTRACT_VERSION;
/// Ring size of the engine's event broadcast. A receiver that falls this far
/// behind loses the oldest events (`RecvError::Lagged`); the shell recovers
/// the state through `GetSnapshot`. Raised from 1024 so a burst of progress
/// ticks during a batch does not lag a normal drainer.
const EVENT_BROADCAST_CAPACITY: usize = 4096;

/// Shared state between the stdio loop and the queue worker. Held behind an
/// `Arc<Engine>` so the writer thread can outlive a single request frame
/// (a one-way `SetSettings` may arrive any time; the worker also reads the
/// settings snapshot at job start).
struct Engine {
    settings: parking_lot::Mutex<Settings>,
    auth: parking_lot::Mutex<AuthStateSnapshot>,
    paths: parking_lot::Mutex<EnginePaths>,
    queue: parking_lot::Mutex<Queue>,
    /// Drainer Receiver — held inside the engine so the broadcast channel
    /// never has zero receivers (which would make `send` drop the value).
    /// The drainer thread resubscribes from it when it starts.
    drainer_rx: tokio::sync::broadcast::Receiver<EngineEvent>,
    /// Exclusive lock on the app's `queue.json` (see `acquire_queue_lock`). Held
    /// for the engine's lifetime; `None` for the headless per-run queue.
    _queue_lock: Option<rightkit_fs::FileLock>,
}

/// Why an Init `app_data_dir` was refused. The engine never falls back to the
/// current directory: a relative path would put `queue.json`, its lock and its
/// migration backups wherever the process happened to start.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AppDataDirError {
    Empty,
    Relative(String),
}

impl AppDataDirError {
    /// Stable machine-readable code for the refusal.
    fn code(&self) -> &'static str {
        match self {
            Self::Empty => "app_data_dir_empty",
            Self::Relative(_) => "app_data_dir_relative",
        }
    }
}

impl std::fmt::Display for AppDataDirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "{}: Init app_data_dir is empty", self.code()),
            Self::Relative(p) => write!(
                f,
                "{}: Init app_data_dir must be an absolute path, got {p:?}",
                self.code()
            ),
        }
    }
}

impl From<AppDataDirError> for io::Error {
    fn from(e: AppDataDirError) -> Self {
        io::Error::new(io::ErrorKind::InvalidInput, e.to_string())
    }
}

/// Accepts only a non-empty absolute `app_data_dir`.
fn validated_app_data_dir(raw: &str) -> Result<PathBuf, AppDataDirError> {
    if raw.trim().is_empty() {
        return Err(AppDataDirError::Empty);
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(AppDataDirError::Relative(raw.to_string()));
    }
    Ok(path)
}

/// Lock file beside a queue state file: `queue.json` -> `queue.lock`.
fn queue_lock_path(state_path: &std::path::Path) -> PathBuf {
    state_path.with_extension("lock")
}

/// Takes the exclusive lock that stops a second engine (desktop app or agent
/// engine) from writing the same `queue.json`. Fails at once when another live
/// process holds it, so the second engine is refused instead of racing the first.
fn acquire_queue_lock(state_path: &std::path::Path) -> io::Result<rightkit_fs::FileLock> {
    let path = queue_lock_path(state_path);
    rightkit_fs::FileLock::acquire_kind(
        &path,
        rightkit_fs::LockKind::Flock,
        &rightkit_fs::LockOptions::default().labeled(&format!(
            "{} queue",
            rightkit_ingest_protocol::host::host().engine_name
        )),
    )
    .map_err(|e| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            crate::text()
                .queue
                .in_use
                .replace("{path}", &path.display().to_string())
                .replace("{error}", &e.to_string()),
        )
    })
}

impl Engine {
    fn new(
        settings: Settings,
        paths: EnginePaths,
        auth: AuthStateSnapshot,
        entitlements: EntitlementsSnapshot,
    ) -> io::Result<Arc<Self>> {
        let state_path = validated_app_data_dir(&paths.app_data_dir)
            .map_err(io::Error::from)?
            .join("queue.json");
        Self::new_with_state(settings, paths, auth, entitlements, state_path, true)
    }

    /// Engine with its own queue state file. The headless CLI uses a private,
    /// per-run file and no orphan sweep so it never resumes, overwrites, or
    /// cleans up the desktop app's queue while the app is open.
    fn new_with_state(
        settings: Settings,
        paths: EnginePaths,
        auth: AuthStateSnapshot,
        entitlements: EntitlementsSnapshot,
        state_path: PathBuf,
        sweep_orphans: bool,
    ) -> io::Result<Arc<Self>> {
        apply_runtime_env(&paths);
        if let Some(parent) = state_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // The app queue is shared by every engine on this data folder; the
        // per-run CLI queue is private to its process and needs no lock.
        let queue_lock = if sweep_orphans {
            Some(acquire_queue_lock(&state_path)?)
        } else {
            None
        };

        let (events_tx, _) =
            tokio::sync::broadcast::channel::<EngineEvent>(EVENT_BROADCAST_CAPACITY);

        // Subscribe to the broadcast channel INSIDE Engine::new so the engine
        // itself has a Receiver. The drainer thread keeps this receiver alive
        // — without it, `receiver_count` would be 0 and any `sender.send(...)`
        // would return `Err(SendError(...))` because Tokio broadcast with no
        // receivers drops the value. The worker emits through the sink's clone
        // of `events_tx`, and the drainer's Receiver consumes those values.
        // Tests and the supervisor subscribe independently for their own use.
        let drainer_rx = events_tx.subscribe();

        let sink: Arc<dyn crate::event_sink::EventSink> = Arc::new(BroadcastEventSink {
            sender: events_tx.clone(),
        });
        let queue = Queue::start_with_sweep(
            settings.clone(),
            auth.clone(),
            entitlements.clone(),
            state_path,
            sink,
            sweep_orphans,
        );

        let eng = Arc::new(Engine {
            settings: parking_lot::Mutex::new(settings),
            auth: parking_lot::Mutex::new(auth),
            paths: parking_lot::Mutex::new(paths),
            queue: parking_lot::Mutex::new(queue),
            drainer_rx,
            _queue_lock: queue_lock,
        });
        Ok(eng)
    }

    /// Apply the Init-time entitlements (if non-default), handing them to the
    /// queue — the single source of truth the worker gates against.
    fn apply_entitlements(&self, snap: EntitlementsSnapshot) {
        self.queue.lock().set_entitlements(snap);
    }
}

fn apply_runtime_env(paths: &EnginePaths) {
    if !paths.app_data_dir.trim().is_empty() {
        rightkit_ingest_protocol::pin_app_data_root(std::path::Path::new(
            paths.app_data_dir.trim(),
        ));
    }

    // Installed builds never inherit a loader path.
    rightkit_onnx::clear_inherited_runtime_for_release();
    // macOS loads no ONNX Runtime (CoreML and Apple Vision), so it has nothing to configure.
    #[cfg(not(target_os = "macos"))]
    {
        if let Err(error) =
            crate::ort::bind_runtime(paths.ort_dylib_path.as_deref().map(std::path::Path::new))
        {
            tracing::warn!(error = %error, "ONNX Runtime unavailable");
        }
    }

    {
        // Installed builds trust only paths supplied by the shell's resource
        // resolver, and only inside this executable's bundle. They are held in process
        // memory (no environment variable names a library). ORT uses explicit candidates above.
        crate::runtime::set_bundled_pdfium(verified_bundle_path(
            "pdfium",
            paths.pdfium_path.as_deref(),
        ));
        crate::runtime::set_bundled_tls_client(verified_bundle_path(
            "tls-client",
            paths.tls_client_path.as_deref(),
        ));
    }
}

fn verified_bundle_path(name: &str, value: Option<&str>) -> Option<PathBuf> {
    let value = value.map(str::trim).filter(|value| !value.is_empty())?;
    let path = PathBuf::from(value);
    if path.is_absolute() && path.exists() && inside_install_bundle(&path) {
        Some(path)
    } else {
        // Missing, relative or outside this executable's bundle: nothing is
        // loaded or run from it and the feature reports "not available".
        tracing::warn!(library = name, path = %path.display(), "runtime path refused");
        None
    }
}

/// True when `path` (symlinks resolved) is inside this executable's bundle:
/// the `.app` `Contents` directory on macOS, else the install directory
/// beside the executable.
fn inside_install_bundle(path: &std::path::Path) -> bool {
    let Ok(exe) = std::env::current_exe().and_then(|exe| exe.canonicalize()) else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let in_macos_dir = dir.file_name().and_then(|n| n.to_str()) == Some("MacOS");
    let root = match dir.parent() {
        Some(contents)
            if in_macos_dir
                && contents.file_name().and_then(|n| n.to_str()) == Some("Contents") =>
        {
            contents
        }
        _ => dir,
    };
    path.canonicalize()
        .is_ok_and(|resolved| resolved.starts_with(root))
}

mod main_cli;
mod main_license;
mod main_requests;
mod main_stdio;

use main_requests::{handle_request, is_model_request, spawn_model_request};
use main_stdio::run_stdio_mode;

/// How the command line addresses stdio mode.
enum StdioArgs {
    /// Zero arguments, or a headless CLI invocation.
    Plain,
    /// Exactly `--data-dir <absolute directory>`.
    DataDir(PathBuf),
    /// `--data-dir` as the first argument, with anything but one absolute directory after it.
    Invalid,
}

fn stdio_data_dir(args: &[String]) -> StdioArgs {
    if args.first().map(String::as_str) != Some("--data-dir") {
        return StdioArgs::Plain;
    }
    match args {
        [_, dir] if std::path::Path::new(dir).is_absolute() => {
            StdioArgs::DataDir(PathBuf::from(dir))
        }
        _ => StdioArgs::Invalid,
    }
}

/// The whole engine process: the app's `main` is one call. Installs `host` first, then serves
/// the stdio protocol or runs the headless command named by the arguments.
pub fn engine_main(host: IngestHostConfig, speech_role: HostRole) {
    if let Err(error) = rightkit_ingest_protocol::host::install(host) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    // The app's engine works in the user's folders. A test program isolated itself before this call.
    rightkit_ingest_protocol::use_real_user_folders();
    crate::speech::set_host_role(speech_role);
    rightkit_onnx::clear_inherited_runtime_for_release();
    let cli_args: Vec<String> = std::env::args().collect();
    // Stdio mode's one flag: `--data-dir <absolute dir>` pins the data root before the log and
    // crash folders open (the shell supervisor passes it for an isolated root). Anything else
    // after the program name is a headless CLI invocation.
    let cli_slice = match stdio_data_dir(&cli_args[1..]) {
        StdioArgs::Plain => &cli_args[1..],
        StdioArgs::DataDir(root) => {
            rightkit_ingest_protocol::pin_app_data_root(&root);
            &[]
        }
        StdioArgs::Invalid => {
            eprintln!(
                "[{}] --data-dir needs one absolute directory",
                rightkit_ingest_protocol::host::host().engine_name
            );
            std::process::exit(2);
        }
    };
    let is_cli = main_cli::is_cli_invocation(cli_slice);

    // Headless dry-runs and JSON requests must not initialise file logging.
    // Dispatch before desktop setup so zero-argument wire-frame stdio mode
    // keeps its existing lifecycle untouched.
    // An explicit workspace becomes the data root first, so the log and crash directories below
    // resolve under it.
    let workspace_pinned = if is_cli {
        main_cli::pin_workspace_root(cli_slice)
    } else {
        None
    };
    if is_cli && (main_cli::skips_log_setup(cli_slice) || workspace_pinned == Some(false)) {
        std::process::exit(main_cli::run_cli(cli_slice));
    }

    // Resolve the data root BEFORE mode dispatch so both the desktop stdio
    // path and headless runs share the same rotating-log destination. Done
    // via the canonical chain in `rightkit-ingest-protocol`. Resolution may still touch OS state (env var, dirs, cwd), so
    // it's done early, before any heavy initialisation.
    let app_data_root: PathBuf = rightkit_ingest_protocol::app_data_root();
    // RightKit crash reporting: redacted panic reports stay local under the logs dir.
    rightkit_crash::install_panic_hook(
        rightkit_crash::CrashConfig::new(
            rightkit_ingest_protocol::host::host().product,
            rightkit_ingest_protocol::host::host().engine_version,
            app_data_root.join("logs").join("crash"),
        )
        .process_kind(rightkit_crash::ProcessKind::Engine),
    );
    // Hold the file-layer guard for the lifetime of the process so the
    // writer thread keeps flushing before exit. Tracing has no stderr sink.
    let log_guard = if is_cli {
        match obs::init_quiet(&app_data_root) {
            Ok(g) => g,
            Err(e) => {
                eprintln!(
                    "[{}] logging init failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                std::process::exit(1);
            }
        }
    } else {
        match obs::init(&app_data_root) {
            Ok(g) => g,
            Err(e) => {
                eprintln!(
                    "[{}] logging init failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                std::process::exit(1);
            }
        }
    };
    crate::logging::retain(log_guard);

    if is_cli {
        let code = main_cli::run_cli(cli_slice);
        // `process::exit` runs no destructors: release the log guard first so every line the
        // CLI queued reaches the file.
        crate::logging::release();
        std::process::exit(code);
    }

    run_stdio_mode();
    crate::logging::release();
}

#[cfg(test)]
mod tests;
