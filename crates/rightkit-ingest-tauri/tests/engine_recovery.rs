//! The shell's engine supervisor over the real engine process (this same
//! program: `engine_main` under a neutral host identity): a killed engine is replaced and serves again.
//! Every wait has a deadline, so a stalled engine fails the test.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rightkit_ingest_engine::engine_main;
use rightkit_ingest_protocol::host::{CloudNames, IngestHostConfig, IngestText, LicenceNames};
use rightkit_ingest_tauri::shell_config::{ShellConfig, WindowSurface};
use rightkit_roots::mode::AppId;
use rightkit_speech_client::HostRole;

/// The names the shell and the engine install.
fn host() -> IngestHostConfig {
    IngestHostConfig {
        product: "Test Host",
        data_folder: "rightkit-test-host",
        engine_name: "rightkit-test-engine",
        engine_version: env!("CARGO_PKG_VERSION"),
        app_version: env!("CARGO_PKG_VERSION"),
        app_binary: "rightkit-test-host",
        browser_marker: ".rightkit-test-browser",
        user_agent: "RightkitTestHost/0.1",
        tls_client_env: "RIGHTKIT_TEST_TLS_CLIENT",
        licence: LicenceNames {
            app_key: "rightkit-test-host",
            host: "licence.test.invalid",
            credential_service: "rightkit-test-host",
            device_account: "device-id",
            entitlements_arg: "--rightkit-test-entitlements",
        },
        cloud: CloudNames {
            container: "iCloud.test.invalid.rightkit",
            zone: "RightkitTestSync",
            subscription: "rightkit.test.sync.v1",
            settings_file: "sync-settings.json",
            requests_extras_key: "rightkit.test.requests",
            default_device_name: "Rightkit Test Device",
        },
        text: IngestText::FIELD_NAMES,
    }
}

/// The shell's config for this test host. The recovery tests read only `host`; the other values
/// are placeholders that `install` requires to be set.
fn shell_config() -> ShellConfig {
    const SURFACES: &[WindowSurface] = &[WindowSurface {
        id: "app",
        width: 1200.0,
        height: 760.0,
    }];
    ShellConfig {
        host: host(),
        app_id: AppId::with_dir("rightkit-test-host", "RightkitTestHost"),
        instance_id: "rightkit-test-host",
        surfaces: SURFACES,
        fallback_surface: "app",
        log_family: "rightkit-test-host",
        api_host: "api.test.invalid",
        api_user_agent: "RightkitTestHost/0.1",
        update_app_header: "X-Rightkit-Test-Host",
        legal_manifest: "{}",
        legal_contract: "{}",
        legal_namespace: "rightkit-test-host",
        engine_binary: "rightkit-test-engine",
        cloudkit_helper_bundle: "RightkitTestCloudKitHelper.app",
        apple_credential_helper: "RightkitTestCredentials",
        apple_team_id: "TESTTEAMID",
        sync_consent_marker: "rightkit-test-host.sync.v1",
    }
}

/// Total wall-clock cap for a single test. If exceeded the test fails, but
/// the child is also killed first so the next test isn't blocked.
const TEST_TIMEOUT: Duration = Duration::from_secs(45);

/// One test's own data folder. Its name is unique, and the engine is started with it on its command
/// line, so it also names that engine's process.
struct RecoveryTestEnv {
    root: tempfile::TempDir,
}

impl RecoveryTestEnv {
    /// Absolute, test-owned data dir inside the isolated root.
    fn data_dir(&self) -> PathBuf {
        let dir = self.root.path().join("data");
        std::fs::create_dir_all(&dir).expect("data dir");
        assert!(dir.is_absolute(), "test data dir must be absolute: {dir:?}");
        dir
    }

    /// The engine's data root is injected: `--data-dir` pins it before the log and crash folders
    /// open, and the Init request (`sample_paths`) carries the same root.
    fn new(label: &str) -> Self {
        let root = tempfile::Builder::new()
            .prefix(&format!("rightkit-recovery-{label}-"))
            .tempdir()
            .expect("tempdir");
        Self { root }
    }

    fn process_mark(&self) -> String {
        let name = self.root.path().file_name().expect("test folder name");
        name.to_string_lossy().into_owned()
    }

    /// The process id of this test's running engine, once there is exactly one.
    fn engine_pid(&self, deadline: Instant) -> u32 {
        loop {
            let pids = pids_of(&self.process_mark());
            if let [pid] = pids[..] {
                return pid;
            }
            assert!(Instant::now() < deadline, "engine processes: {pids:?}");
            std::thread::park_timeout(Duration::from_millis(50));
        }
    }
}

/// The processes whose command line holds `mark`.
fn pids_of(mark: &str) -> Vec<u32> {
    let output = if cfg!(windows) {
        rightkit_child_process::command_std("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*{mark}*' }} | ForEach-Object {{ $_.ProcessId }}"
            ))
            .output()
    } else {
        rightkit_child_process::command_std("pgrep")
            .args(["-f", "--", mark])
            .output()
    }
    .expect("list processes");
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|pid| pid.parse().ok())
        .collect()
}

/// Ends a process the way a crash does: at once, with no chance to answer or clean up.
fn kill(pid: u32) {
    let pid = pid.to_string();
    let status = if cfg!(windows) {
        rightkit_child_process::command_std("taskkill")
            .args(["/F", "/PID", &pid])
            .status()
    } else {
        rightkit_child_process::command_std("kill")
            .args(["-KILL", &pid])
            .status()
    }
    .expect("run kill");
    assert!(status.success(), "kill {pid}: {status}");
}

/// Health against a supervisor that just reported Ready after a crash. The owner can still show the
/// previous process's Ready for a moment while it observes the exit, so a transient transport error
/// inside the deadline is retried; any other error, or a deadline miss, fails the test.
fn health_after_restart(
    supervisor: &rightkit_ingest_tauri::engine_supervisor::EngineSupervisor,
    deadline: Instant,
) -> Result<serde_json::Value, rightkit_ingest_protocol::EngineError> {
    loop {
        match supervisor.call(rightkit_ingest_protocol::EngineRequest::Health) {
            Err(error)
                if matches!(error.code.as_str(), "io" | "engine_restarting" | "down")
                    && Instant::now() < deadline =>
            {
                std::thread::park_timeout(Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

/// Run a closure with a wall-clock cap. If the closure panics or takes too
/// long, kill any child the supervisor is holding and re-raise.
fn with_hard_timeout<F, T>(label: &str, f: F) -> T
where
    F: FnOnce() -> T + std::panic::UnwindSafe,
{
    let start = Instant::now();
    let result = std::panic::catch_unwind(f);
    let elapsed = start.elapsed();
    if elapsed > TEST_TIMEOUT {
        // Note: we don't have a handle to the child here, but the test owns
        // the EngineSupervisor and its Drop impl will kill the child.
        panic!("test `{label}` exceeded {TEST_TIMEOUT:?} (took {elapsed:?})");
    }
    match result {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// Paths rooted in the test's isolated temp folder (removed
/// with it). The engine refuses an empty or relative
/// `app_data_dir`, and must never write `queue.json` into the package dir.
fn sample_paths(env: &RecoveryTestEnv) -> rightkit_ingest_protocol::EnginePaths {
    let data = env.data_dir();
    rightkit_ingest_protocol::EnginePaths {
        resource_dir: data.to_string_lossy().into_owned(),
        app_data_dir: data.to_string_lossy().into_owned(),
        model_path: String::new(),
        tdt_model_dir: None,
        ort_dylib_path: None,
        tls_client_path: None,
        pdfium_path: None,
        whisper_runtime_root: data.join("whisper").to_string_lossy().into_owned(),
        ffmpeg: None,
        ytdlp: None,
    }
}

fn sample_entitlements(
    tier: rightkit_ingest_protocol::LicenseTier,
) -> rightkit_ingest_protocol::EntitlementsSnapshot {
    rightkit_ingest_protocol::entitlements_snapshot_for_tier(tier)
}

/// A supervisor over the real engine, awaiting its `Init`.
fn start(test_env: &RecoveryTestEnv) -> rightkit_ingest_tauri::engine_supervisor::EngineSupervisor {
    // The supervisor reads the host's names, which a host installs at start.
    rightkit_ingest_tauri::shell_config::install(shell_config()).expect("shell config");
    rightkit_ingest_tauri::engine_supervisor::EngineSupervisor::start_awaiting_init(
        std::env::current_exe()
            .expect("this program's path")
            .to_string_lossy()
            .to_string(),
        rightkit_job_queue::RestartPolicy::default(),
        Some(test_env.data_dir()),
    )
    .expect("start_awaiting_init")
}

fn send_init(
    supervisor: &rightkit_ingest_tauri::engine_supervisor::EngineSupervisor,
    test_env: &RecoveryTestEnv,
) {
    supervisor
        .set_init(rightkit_ingest_protocol::InitPayload {
            settings: rightkit_ingest_protocol::Settings::default(),
            paths: sample_paths(test_env),
            entitlements: sample_entitlements(rightkit_ingest_protocol::LicenseTier::Free),
            auth: rightkit_ingest_protocol::AuthStateSnapshot::default(),
        })
        .expect("register Init");
}

fn wait_ready(
    supervisor: &rightkit_ingest_tauri::engine_supervisor::EngineSupervisor,
    deadline: Instant,
) {
    while supervisor.lifecycle_state()
        != rightkit_ingest_tauri::engine_supervisor::EngineLifecycleState::Ready
    {
        assert!(Instant::now() < deadline, "the engine never became Ready");
        std::thread::park_timeout(Duration::from_millis(50));
    }
}

/// The engine is killed while it serves a host: a new process takes over and answers.
fn recovers_after_the_engine_is_killed() {
    with_hard_timeout("recovers_after_the_engine_is_killed", || {
        let test_env = RecoveryTestEnv::new("recovers-after-kill");
        let supervisor = start(&test_env);
        send_init(&supervisor, &test_env);
        let deadline = Instant::now() + Duration::from_secs(30);
        wait_ready(&supervisor, deadline);
        let health: serde_json::Value = supervisor
            .call(rightkit_ingest_protocol::EngineRequest::Health)
            .expect("Health before the crash");
        assert_eq!(health["rpc_version"], 1);
        // The engine's queue is the file `work_paths` names, or a tester would miss new work.
        let (_, files) = rightkit_ingest_tauri::contract::work_paths(&test_env.data_dir());
        assert!(files[0].is_file(), "no queue at {}", files[0].display());

        let first = test_env.engine_pid(deadline);
        kill(first);

        let health =
            health_after_restart(&supervisor, deadline).expect("Health from the new process");
        assert_eq!(health["rpc_version"], 1);
        assert_ne!(test_env.engine_pid(deadline), first, "a new process");
        supervisor.shutdown();
    });
}

/// #175: `Init` is built off the setup thread and sent after the child is already
/// running. The deferred `Init` must be kept for replay, so an engine killed after
/// it still comes back Ready.
fn deferred_init_is_replayed_after_the_engine_is_killed() {
    with_hard_timeout(
        "deferred_init_is_replayed_after_the_engine_is_killed",
        || {
            let test_env = RecoveryTestEnv::new("deferred-init-replay");
            let supervisor = start(&test_env);
            // Nothing was sent at boot, so the engine cannot be Ready yet.
            assert_ne!(
                supervisor.lifecycle_state(),
                rightkit_ingest_tauri::engine_supervisor::EngineLifecycleState::Ready
            );
            let deadline = Instant::now() + Duration::from_secs(30);
            send_init(&supervisor, &test_env);
            wait_ready(&supervisor, deadline);

            let first = test_env.engine_pid(deadline);
            kill(first);

            health_after_restart(&supervisor, deadline).expect("Health from the new process");
            wait_ready(&supervisor, deadline);
            assert_ne!(test_env.engine_pid(deadline), first, "a new process");
            supervisor.shutdown();
        },
    );
}

/// The checks, or with `--data-dir <folder>` first the engine they start: this program is both, so no
/// check looks for another program's file.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--data-dir") => {
            let root = args.get(1).expect("--data-dir needs a folder");
            rightkit_ingest_protocol::isolate_user_folders(Path::new(root));
            engine_main(host(), HostRole::Neutral);
        }
        _ => run(&args),
    }
}

/// Runs each check whose name holds one of the filters in `args`, or all. A failure ends the run.
fn run(args: &[String]) {
    let checks: [(&str, fn()); 2] = [
        (
            "recovers_after_the_engine_is_killed",
            recovers_after_the_engine_is_killed,
        ),
        (
            "deferred_init_is_replayed_after_the_engine_is_killed",
            deferred_init_is_replayed_after_the_engine_is_killed,
        ),
    ];
    let filters: Vec<&String> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    for (name, check) in checks {
        if !filters.is_empty() && !filters.iter().any(|filter| name.contains(filter.as_str())) {
            continue;
        }
        println!("test {name} ...");
        if !args.iter().any(|arg| arg == "--list") {
            check();
            println!("test {name} ... ok");
        }
    }
}
