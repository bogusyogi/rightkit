//! RightApp desktop shell. `rightkit-tauri-shell` hosts the window (hardened webview, window state, single
//! instance, tray and menu hooks, the renderer log commands). `rightkit-job-queue` supervises the
//! `rightapp-engine` sidecar: restart budget, per-call deadline, no replay of a timed-out call. The product's
//! work lives in `crates/engine` behind the rightkit-job-queue contract. The data root comes from
//! `rightapp_protocol::app_data_root`, which goes through `rightkit_daemon::mode` (nothing in the environment
//! can move it in a release build). `services` registers the settings, legal-receipt, licence and HTTP owners under
//! the shell's host caller policy.

pub mod services;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rightapp_protocol::app_data_root;
use rightkit_child_process::{OwnedCommand, RestartMode, RestartPolicy};
use rightkit_crash::{install_process_hook, CrashConfig, ProcessKind};
use rightkit_credentials::{Config, Namespace, Store};
use rightkit_device::{credentials::CredentialStore, DeviceService};
use rightkit_job_queue::{EngineSupervisor, SupervisorConfig};
use rightkit_tauri_shell::logs_commands::{self, LogsConfig};
use rightkit_tauri_shell::Shell;
use serde_json::Value;
use tauri::Manager;

/// Sidecar binary name: `bundle.externalBin` is `binaries/rightapp-engine`.
const ENGINE_BIN: &str = "rightapp-engine";

/// Engine launch for the supervisor. The engine resolves its own data root, so the shell passes nothing
/// app-specific in the environment. A call that outlives its deadline kills the engine and fails; it is
/// never replayed. Restarts are on demand, within 5 per minute.
pub fn engine_config(engine: PathBuf) -> Result<SupervisorConfig, String> {
    engine_config_with(engine, vec!["--stdio".into()])
}

fn engine_config_with(engine: PathBuf, args: Vec<String>) -> Result<SupervisorConfig, String> {
    let restart = RestartPolicy::new(
        RestartMode::OnDemand,
        5,
        Duration::from_secs(60),
        Duration::from_millis(100),
        Duration::from_secs(2),
    )
    .map_err(|e| e.to_string())?;
    Ok(SupervisorConfig::new(ENGINE_BIN, move || {
        let mut command = OwnedCommand::new(&engine);
        command.command_mut().args(&args);
        command.windows_hide();
        Ok(command)
    })
    .with_restart(restart)
    .with_rpc_timeout(Duration::from_secs(30)))
}

/// Packaged: Tauri places `externalBin` next to the executable (triple suffix stripped). There is one build, so QA
/// launches the installed app and its bundled engine; no environment variable names another engine.
fn engine_path(app: &tauri::AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let name = if cfg!(windows) {
        "rightapp-engine.exe"
    } else {
        "rightapp-engine"
    };
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or("no exe dir")?;
    let packaged = exe_dir.join(name);
    if packaged.is_file() {
        return Ok(packaged);
    }
    Ok(app.path().resource_dir()?.join(name))
}

/// Keychain service for the device identity: the bundle identifier (`tauri.conf.json` `identifier`).
/// Frozen per app; changing it orphans the stored identity.
const DEVICE_SERVICE: &str = "app.rightsuite.rightapp";
const DEVICE_ACCOUNT: &str = "device-id";

/// The app's credential store (namespace = bundle identifier): the device identity and the licence record.
fn credential_store(service: &str) -> Result<Store, String> {
    let namespace = Namespace::new(service).map_err(|e| e.to_string())?;
    Ok(Store::open(Config::new(namespace)))
}

/// Device identity lives in the OS credential store through `rightkit-credentials` (adapted by
/// `rightkit-device`), so it survives profile wipes and is not a readable file. Read failures are errors,
/// never absence.
fn device_service(store: Store) -> Result<Arc<DeviceService<CredentialStore>>, String> {
    let store = CredentialStore::new(store, DEVICE_ACCOUNT).map_err(|e| e.to_string())?;
    Ok(Arc::new(DeviceService::new(store)))
}

#[tauri::command]
fn device_get_or_create(
    device: tauri::State<'_, Arc<DeviceService<CredentialStore>>>,
) -> Result<String, String> {
    device.get_or_create().map_err(|e| e.to_string())
}

/// Product commands shared by the public command service and the private tester.
pub fn public_call(app: &tauri::AppHandle, name: &str, args: Value) -> Result<Value, String> {
    if !matches!(name, "doctor" | "echo") {
        return Err("unknown product command".into());
    }
    let engine = app
        .try_state::<Arc<EngineSupervisor>>()
        .ok_or("engine is not ready")?;
    let args = if args.is_null() {
        serde_json::json!({})
    } else {
        args
    };
    engine.call(name, args).map_err(|e| e.to_string())
}

/// One engine call. The blocking supervisor call runs off the UI thread, so a slow command never
/// stalls the window.
#[tauri::command]
async fn engine_call(
    engine: tauri::State<'_, Arc<EngineSupervisor>>,
    cmd: String,
    input: Value,
) -> Result<Value, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.call(&cmd, input).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Explicit runtime dependencies for a caller that owns their selection.
pub struct Runtime {
    pub data_root: PathBuf,
    pub credential_service: String,
    pub instance_id: String,
    pub browser_profile: Option<[u8; 16]>,
    pub engine: Option<(PathBuf, Vec<String>)>,
    pub host_public_commands: bool,
}

pub fn run() {
    let runtime = Runtime {
        data_root: app_data_root().expect("RightApp data root"),
        credential_service: DEVICE_SERVICE.into(),
        instance_id: "rightapp".into(),
        browser_profile: None,
        engine: None,
        host_public_commands: true,
    };
    run_with(runtime, |builder| builder);
}

/// Run the same application with caller-supplied runtime dependencies and plugins.
pub fn run_with(
    runtime: Runtime,
    plugins: impl FnOnce(tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry>,
) {
    let Runtime {
        data_root,
        credential_service,
        instance_id,
        browser_profile,
        engine,
        host_public_commands,
    } = runtime;
    install_process_hook(
        ProcessKind::Window,
        CrashConfig::new(
            "RightApp",
            env!("CARGO_PKG_VERSION"),
            data_root.join("crashes"),
        ),
    );
    // The shell plugin goes first so single-instance arbitration runs before any other plugin works.
    let shell = Shell::builder(&instance_id)
        .app_name("RightApp")
        .frameless(true)
        .state_dir(data_root.join("shell"))
        .build()
        .plugin();
    let builder = plugins(tauri::Builder::default().plugin(shell));
    let store = credential_store(&credential_service).expect("credential store");
    let device = device_service(store.clone()).expect("device identity store");
    let license = services::license_setup(services::LICENSE.as_ref(), store, &data_root)
        .and_then(|setup| services::license_client(setup, device.clone()))
        .expect("licence client");
    let mut context = tauri::generate_context!();
    if let Some(profile) = browser_profile {
        for window in &mut context.config_mut().app.windows {
            window.profile_identifier = Some(profile);
            window.incognito = true;
            #[cfg(windows)]
            {
                window.data_directory = Some(data_root.join("webview"));
            }
        }
    }
    builder
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(device)
        .setup(move |app| {
            // Settings, legal receipt and licence, under one caller policy (main window only). Installed before
            // the log commands, which then ask the same policy.
            services::host_services(&data_root, license)?.install(app.handle())?;
            if let Some(http) = services::app_http(services::LICENSE.as_ref()) {
                app.manage(http);
            }
            let mut logs = LogsConfig::new(
                "RightApp",
                env!("CARGO_PKG_VERSION"),
                data_root
                    .join("logs")
                    .join("rightkit-renderer.events.jsonl"),
            );
            logs.build = "release".into();
            logs_commands::install(app.handle(), logs)?;
            let config = match &engine {
                Some((path, args)) => engine_config_with(path.clone(), args.clone())?,
                None => engine_config(engine_path(app.handle())?)?,
            };
            let engine = EngineSupervisor::new(config);
            engine.start()?;
            app.manage(Arc::new(engine));
            if host_public_commands {
                let suite = rightkit_roots::Suite::per_user_default()
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                let spec = rightkit_agent_tools::PublicCommands::new(
                    "rightapp",
                    env!("CARGO_PKG_VERSION"),
                    vec!["doctor", "echo"],
                );
                let handle = app.handle().clone();
                let hosted = rightkit_agent_tools::serve_public_commands(
                    &suite,
                    spec,
                    move |_caller, name, value| {
                        public_call(&handle, name, value)
                            .map_err(|e| rightkit_daemon::ServiceError::new("command_failed", e))
                    },
                )
                .map_err(|e| std::io::Error::other(e.to_string()))?;
                app.manage(hosted);
            }
            Ok(())
        })
        // The shell's handler! registers its own commands and, with the `logs` feature, rightkit_logs_write/collect/clear.
        .invoke_handler(rightkit_tauri_shell::handler![
            device_get_or_create,
            engine_call,
        ])
        .build(context)
        .expect("error while building RightApp")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(engine) = app.try_state::<Arc<EngineSupervisor>>() {
                    engine.shutdown();
                }
            }
        });
}
