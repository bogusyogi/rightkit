//! How the app starts. The shipped program calls [`start`] with [`NoExtension`]. An unpublished
//! tester program calls it with its own, so test code never enters the shipped one.

use crate::engine_paths::build_engine_paths;
use crate::shell_config::{self, ShellConfig};
use crate::{cloud_sync, commands, commands_release, logging, queue};
use rightkit_ingest_protocol::host::host;
use rightkit_tauri_shell::{
    ClaimOptions, ClaimOutcome, InstanceMessage, SingleInstance, SingleInstanceGuard,
};
use tauri::Manager;

pub type Builder = tauri::Builder<tauri::Wry>;

/// What a program other than the shipped one adds to the start.
pub trait StartupExtension {
    fn attach(&self, builder: Builder) -> Builder;
    /// The window is never shown and the app takes no focus and no Dock place.
    fn hidden(&self) -> bool;
}

pub struct NoExtension;

impl StartupExtension for NoExtension {
    fn attach(&self, builder: Builder) -> Builder {
        builder
    }

    fn hidden(&self) -> bool {
        false
    }
}

/// Holds the shipped app's single-instance claim until the guard is dropped. Needs
/// [`shell_config::install`] first.
pub fn hold_single_instance() -> Result<SingleInstanceGuard, String> {
    match SingleInstance::claim_with_options(
        shell_config::config().instance_id,
        ClaimOptions::default(),
        InstanceMessage::from_process(),
        |_message| {},
    ) {
        ClaimOutcome::Primary(guard) => Ok(guard),
        ClaimOutcome::Forwarded => Err(format!("{} is running", host().product)),
        ClaimOutcome::Failed(failure) => Err(failure.to_string()),
    }
}

/// The window shapes the renderer selects with `rk_shell_set_surface`. The geometry is the app's;
/// the shell owns the un-maximise, resize, centre and reveal sequence.
fn surfaces() -> impl Iterator<Item = rightkit_tauri_shell::surface::SurfaceSpec> {
    shell_config::config().surfaces.iter().map(|surface| {
        rightkit_tauri_shell::surface::SurfaceSpec::new(surface.id, surface.width, surface.height)
    })
}

/// The crash-report configuration: redacted reports stay local under the logs dir.
fn crash_config(app_data_root: &std::path::Path) -> rightkit_crash::CrashConfig {
    rightkit_crash::CrashConfig::new(
        host().product,
        host().app_version,
        app_data_root.join("logs").join("crash"),
    )
    .process_kind(rightkit_crash::ProcessKind::Window)
}

/// The app invoke handler: the RightKit shell commands plus the app's own. Platform-only commands
/// come in as `$extra` from the caller, so each platform compiles only the commands it has.
type InvokeHandler = Box<dyn Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync>;

macro_rules! ingest_handler {
    ($($extra:path),* $(,)?) => {
        rightkit_tauri_shell::handler![
            $($extra,)*
            commands::commands_jobs::add_jobs,
            commands::commands_jobs::add_pasted_image,
            commands::cancel_job,
            commands::get_jobs,
            commands::get_history_page,
            commands::get_transcript,
            commands::get_transcript_variant,
            commands::delete_transcript,
            commands::remove_job,
            commands::get_settings,
            commands::get_settings_snapshot,
            commands::set_settings,
            commands::doctor,
            commands::whisper_runtime_status,
            commands::commands_models::model_store_status,
            commands::commands_models::model_store_ensure,
            commands::commands_models::model_store_unregister,
            commands::commands_models::onboarding_complete,
            commands::commands_stream::subscribe,
            commands::commands_sync::cloud_sync_status,
            commands::commands_sync::set_cloud_sync_enabled,
            commands::commands_sync::cloud_sync_now,
            commands::commands_sync::cloud_sync_grant_consent,
            crate::commands_images::submit_profile_images,
            crate::commands_playlist::submit_playlist,
            commands::commands_files::open_file,
            commands::commands_files::reveal_in_folder,
            commands::commands_files::open_media_file,
            crate::playback::prepare_media_playback,
            crate::playback::cancel_media_playback,
            commands::commands_files::reveal_media_in_folder,
            commands::commands_files::transcribe_saved_media,
            commands::commands_files::open_source_url,
            commands::commands_files::save_transcript_as,
            commands::commands_auth::sign_in,
            commands::commands_auth::complete_sign_in,
            commands::commands_auth::open_auth_url_in_browser,
            commands::commands_auth::release_auth_browser,
            commands::commands_auth::import_auth_cookies,
            commands_release::brand_request,
            commands::commands_auth::import_auth_from_browser,
            commands::commands_auth::auth_status,
            commands::commands_auth::clear_auth,
            commands::commands_auth::test_auth,
            // The licence commands (`rightkit_license_*`) are the shell's: `handler!` lists them.
            crate::legal_host::legal_receipt_hand_over,
            crate::license::update_native_check,
            crate::license::update_native_install,
            // WS-9: Pro continuity across Apple devices (iCloud Keychain
            // bridge token) — macOS only; Windows keeps the key flow.
            // The Keychain-credential channel and the backend Pro-resolution
            // channel are separate state machines with separate setters; the
            // Settings control drives both.
            crate::diagnostics::rightkit_logs_write,
            crate::diagnostics::rightkit_logs_collect,
            crate::diagnostics::rightkit_logs_clear,
            crate::diagnostics::collect_diagnostics,
            crate::diagnostics::clear_diagnostic_logs,
        ]
    };
}

/// Starts the app with its names and its Tauri context (a function around
/// `tauri::generate_context!()`, called only when a window opens). Returns when
/// it ends, or at once for a headless licence read.
pub fn start(
    extension: &dyn StartupExtension,
    config: ShellConfig,
    context: impl FnOnce() -> tauri::Context<tauri::Wry>,
) {
    if let Err(error) = shell_config::install(config) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    rightkit_ingest_protocol::use_real_user_folders();
    // RightKit decides release vs test mode and refuses partial test setups before any store opens.
    rightkit_roots::mode::init_or_exit(&shell_config::config().app_id);
    rightkit_onnx::clear_inherited_runtime_for_release();
    // The engine's headless runs ask this executable, the only one that reads the credential store.
    // Return verified capabilities only, before logging or any GUI initialization.
    if std::env::args().nth(1).as_deref() == Some(host().licence.entitlements_arg) {
        match serde_json::to_string(&crate::license::entitlements_snapshot()) {
            Ok(json) => println!("{json}"),
            Err(_) => std::process::exit(1),
        }
        return;
    }

    // Initialize the S-7 tracing facade (daily rotating JSONL files under
    // `<app_data_root()>/logs/`, file sink only). The guard is held by
    // this function for the lifetime of the shell, so file writes flush before
    // exit. Done as the very first thing here so EVERY log path
    // (including panic/abort during Tauri's setup) ends up in the file.
    // On init failure (e.g. unwritable disk) we proceed without a log file
    // — diagnostics are valuable but not essential.
    let app_data_root = crate::contract::app_data_root();
    logging::init_or_warn(&app_data_root);
    // RightKit crash reporting: redacted panic reports stay local under the logs dir.
    rightkit_crash::install_panic_hook(crash_config(&app_data_root));

    let hidden = extension.hidden();
    let builder = extension.attach(tauri::Builder::default().plugin(webview_idle_plugin(hidden)));

    #[cfg(target_os = "macos")]
    let invoke_handler: InvokeHandler = Box::new(ingest_handler![
        crate::pro_bridge::pro_bridge_status,
        crate::pro_bridge::pro_bridge_set_keychain_sync_enabled,
        crate::pro_bridge::pro_bridge_set_pro_resolution_enabled,
        crate::pro_bridge::pro_bridge_suppress_consumption,
    ]);
    #[cfg(not(target_os = "macos"))]
    let invoke_handler: InvokeHandler = Box::new(ingest_handler![]);
    let built = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Renderer crash capture: the shell's `rightkit_crash_window_error` command records
            // through this sink (scrubbing and rate limits are `rightkit-crash`'s).
            rightkit_tauri_shell::crash_commands::install(
                app.handle(),
                crash_config(&crate::contract::app_data_root()),
                rightkit_crash::WindowErrorGate::default(),
            );
            // Once, after the shell plugin: `rightkit_license_*` and `rightkit_legal_receipt_*`
            // answer through these services.
            crate::license::install_host_services(app.handle())?;
            let settings = commands::load_settings();
            // Allow the WebView to load transcript artifacts from the configured
            // output dir. `set_settings` rejects sensitive app-data roots before
            // changing this at runtime.
            let output_dir = std::path::Path::new(&settings.output_dir);
            if crate::contract::output_dir_exposes_sensitive_data(output_dir) {
                tracing::warn!(
                    target: "rightkit_ingest_tauri::shell",
                    output_dir = %output_dir.display(),
                    "refusing to expose sensitive output dir via asset protocol"
                );
            } else {
                // Logged with the path by the ledger when the grant fails.
                let scope = app.asset_protocol_scope();
                let _ = crate::asset_scope::ledger()
                    .grant_directory_once(output_dir, |dir| scope.allow_directory(dir, true));
            }
            // The built-in player streams saved media through asset: — grant a
            // configured downloads dir the same scope at startup.
            if let Some(downloads_dir) = settings
                .downloads_dir
                .as_deref()
                .map(std::path::Path::new)
                .filter(|dir| !crate::contract::output_dir_exposes_sensitive_data(dir))
            {
                let scope = app.asset_protocol_scope();
                let _ = crate::asset_scope::ledger()
                    .grant_directory_once(downloads_dir, |dir| scope.allow_directory(dir, true));
            }

            // 2026-06-18 decommissioning: the in-process backend was removed
            // along with the heavy shell runtime dependencies.
            let queue = start_sidecar_queue(app.handle().clone(), &settings)
                .map_err(|e| format!("start sidecar: {e}"))?;
            app.manage(queue);
            Ok(())
        })
        .invoke_handler(invoke_handler)
        .build(context());
    let built = match built {
        Ok(built) => built,
        Err(error) => {
            tracing::error!(target: "rightkit_ingest_tauri::shell", %error, "{} could not start", host().product);
            eprintln!("{} could not start: {error}", host().product);
            std::process::exit(1);
        }
    };
    // A hidden start must never take focus or appear in the Dock.
    #[cfg(target_os = "macos")]
    let built = {
        let mut built = built;
        if hidden {
            built.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        }
        built
    };
    built.run(|app, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            if let Some(queue) = app.try_state::<queue::Queue>() {
                queue.shutdown();
            }
        }
    });
}

// Lifecycle-only shell: webview idle suspend/resume and nothing else. The app
// owns window showing, reopen and close behaviour; the shell arbitrates
// single-instance so a second launch exits before the engine recovers jobs.
fn webview_idle_plugin(hidden: bool) -> tauri::plugin::TauriPlugin<tauri::Wry> {
    use rightkit_tauri_shell::idle::{ControllerHide, IdleEvents, IdleOptions};
    let idle = IdleOptions::default()
        .suspend_after(std::time::Duration::from_secs(120))
        .start_on_minimize(true)
        .controller_hide(ControllerHide::OnTimer)
        .events(IdleEvents::NativeSuspendOnly);
    rightkit_tauri_shell::ShellPlugin::builder()
        .shell(
            surfaces()
                .fold(
                    rightkit_tauri_shell::Shell::builder(shell_config::config().instance_id),
                    |shell, spec| shell.surface(spec),
                )
                .app_name(host().product)
                .single_instance(true)
                .reveal_on_reopen(false)
                .surface_fallback(
                    std::time::Duration::from_secs(4),
                    shell_config::config().fallback_surface,
                )
                .never_show(hidden)
                .webview_idle_options(idle)
                .webview_idle_on_error(|failure| {
                    tracing::warn!(
                        target: "rightkit_ingest_tauri::webview_idle",
                        phase = ?failure.phase,
                        window = %failure.window,
                        error = %failure.error,
                        "WebView2 idle suspend/resume failed"
                    )
                })
                .webview_idle_on_transition(|transition| {
                    tracing::info!(
                        target: "rightkit_ingest_tauri::webview_idle",
                        kind = ?transition.kind,
                        window = %transition.window,
                        elapsed_ms = transition.elapsed.as_millis() as u64,
                        "WebView2 idle transition"
                    )
                })
                .build(),
        )
        .host_windows()
        .build()
}

fn start_sidecar_queue(
    app: tauri::AppHandle,
    settings: &crate::contract::Settings,
) -> Result<queue::Queue, String> {
    let bin = resolve_sidecar_binary();
    tracing::info!(target: "rightkit_ingest_tauri::shell", binary = %bin, "sidecar binary");
    // Bounded restart policy (crash-recovery plan, docs/plans/2026-06-28-
    // sidecar-crash-recovery.md): the supervisor owns respawning the sidecar on
    // unexpected exit and replaying the latest Init/SetSettings/
    // ReplaceEntitlements/ReplaceAuthState snapshots into the replacement.
    //
    // The child spawns here, but `Init` is built and sent from a background
    // thread: the keyring read (entitlements) and the auth snapshot no longer
    // block `setup`, so the window can paint first (#175). The engine stays idle
    // until `Init`, `call()` waits for `Ready`, and `send` caches the payload for
    // replay, so nothing observes a half-initialized engine.
    let supervisor = std::sync::Arc::new(
        crate::engine_supervisor::EngineSupervisor::start_awaiting_init(
            bin,
            rightkit_job_queue::RestartPolicy::default(),
            None,
        )
        .map_err(|e| format!("start sidecar: {e}"))?,
    );
    spawn_engine_init(app.clone(), supervisor.clone(), settings.clone())?;
    spawn_engine_event_forwarder(app.clone(), supervisor.clone())?;
    // WS-12: the phone→Mac CloudKit queue worker. No-op unless iCloud sync is
    // enabled in its own settings file and a CloudKit transport exists (macOS).
    app.manage(cloud_sync::spawn(cloud_sync::SupervisorEngine::new(
        supervisor.clone(),
    )));
    // WS-9: launch-time Pro continuity — publish this Mac's activation as an
    // Apple-device bridge when Pro + opted in, or consume an existing bridge
    // when Free. macOS only; every failure is logged and swallowed.
    #[cfg(target_os = "macos")]
    crate::pro_bridge::start();
    spawn_engine_lifecycle_forwarder(app, supervisor.clone())?;
    Ok(queue::Queue::from_sidecar(supervisor))
}

/// Build the engine `Init` payload off the setup thread and send it. Entitlements
/// come from the keyring and auth from the cookie stores; both can be slow.
fn spawn_engine_init(
    app: tauri::AppHandle,
    supervisor: std::sync::Arc<crate::engine_supervisor::EngineSupervisor>,
    settings: crate::contract::Settings,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name("ingest-engine-init".into())
        .spawn(move || {
            let paths = match build_engine_paths(&app) {
                Ok(paths) => paths,
                Err(error) => {
                    tracing::error!(target: "rightkit_ingest_tauri::shell", %error, "the engine cannot start");
                    return;
                }
            };
            let init = rightkit_ingest_protocol::InitPayload {
                paths,
                entitlements: crate::license::entitlements_snapshot(),
                auth: commands::auth_state_snapshot("instagram").unwrap_or_default(),
                settings,
            };
            if let Err(error) = supervisor
                .set_init(init)
            {
                // set_init registers the replay snapshot first, so a restarting engine
                // still receives it on replay.
                tracing::warn!(target: "rightkit_ingest_tauri::shell", %error, "engine Init write deferred to replay");
            }
        })
        .map_err(|e| format!("spawn engine init: {e}"))?;
    Ok(())
}

fn spawn_engine_event_forwarder(
    app: tauri::AppHandle,
    supervisor: std::sync::Arc<crate::engine_supervisor::EngineSupervisor>,
) -> Result<(), String> {
    let mut rx = supervisor.subscribe();
    std::thread::Builder::new()
        .name("ingest-engine-event-forwarder".into())
        .spawn(move || {
            use tauri::Emitter as _;
            loop {
                match rx.blocking_recv() {
                    Ok(rightkit_ingest_protocol::EngineEvent::JobUpdate(ev)) => {
                        let _ = app.emit("job://update", ev);
                    }
                    Ok(rightkit_ingest_protocol::EngineEvent::JobKind { id, job_kind }) => {
                        let _ = app.emit(
                            "job://kind",
                            rightkit_ingest_protocol::JobKindEvent { id, kind: job_kind },
                        );
                    }
                    Ok(rightkit_ingest_protocol::EngineEvent::ModelStoreProgress(ev)) => {
                        if commands::commands_models::model_event_in_flight(&ev.model_id) {
                            let _ = app.emit(commands::commands_models::PROGRESS_EVENT, ev);
                        }
                    }
                    Ok(rightkit_ingest_protocol::EngineEvent::ModelStoreError { model_id })
                        if commands::commands_models::model_event_in_flight(&model_id) =>
                    {
                        let _ = app.emit(
                            commands::commands_models::PROGRESS_EVENT,
                            rightkit_ingest_protocol::ModelProgressEvent::error(model_id),
                        );
                    }
                    // Error marker for a command that already returned: stale.
                    Ok(rightkit_ingest_protocol::EngineEvent::ModelStoreError { .. }) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .map_err(|e| format!("spawn event forwarder: {e}"))?;
    Ok(())
}

/// Forward shell-visible engine lifecycle transitions (Booting / Ready /
/// Recovering / Down) to the frontend as `engine://state`. Separate from the
/// job-event forwarder above so a lifecycle consumer never has to filter job
/// noise, and so job-event lag never delays a lifecycle transition.
fn spawn_engine_lifecycle_forwarder(
    app: tauri::AppHandle,
    supervisor: std::sync::Arc<crate::engine_supervisor::EngineSupervisor>,
) -> Result<(), String> {
    let mut rx = supervisor.subscribe_lifecycle();
    std::thread::Builder::new()
        .name("ingest-engine-lifecycle-forwarder".into())
        .spawn(move || {
            use tauri::Emitter as _;
            loop {
                match rx.blocking_recv() {
                    Ok(event) => {
                        let _ = app.emit("engine://state", event);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .map_err(|e| format!("spawn lifecycle forwarder: {e}"))?;
    Ok(())
}

/// Resolve the sidecar binary location: the engine staged beside the installed app.
fn resolve_sidecar_binary() -> String {
    for candidate in crate::runtime_paths::installed_sidecar_candidates() {
        if candidate.exists() {
            return candidate.to_string_lossy().to_string();
        }
    }
    crate::runtime_paths::resolve_sidecar_binary()
}
