//! The start-up order and every refusal to start.

use std::sync::OnceLock;

use rightkit_app_lock::AppLockStatus;
use rightkit_mail_engine::host::{self, host};
use rightkit_mail_engine::{data_move, write_startup_diag};

use super::startup::StartupExtension;
use super::{desktop, move_window, services, startup, window, ShellConfig};

/// The lock status the start-up verification left.
static STARTUP_LOCK: OnceLock<AppLockStatus> = OnceLock::new();

/// [`STARTUP_LOCK`], for when the engine cannot be asked and has answered nothing yet. Before the
/// verification has run the answer is locked.
pub(super) fn startup_lock() -> AppLockStatus {
    STARTUP_LOCK
        .get()
        .cloned()
        .unwrap_or_else(|| rightkit_app_lock::startup_runtime(true, Ok(false)).status())
}

/// The log line prefix, without brackets. Read from the config, so it works before
/// `host::install`.
pub(super) fn log_prefix(config: &ShellConfig) -> &'static str {
    (config.host)().identity.log_prefix
}

/// Show `message` in the shell's native start-up error box. A hidden run keeps the reason in
/// `startup.log` and on stderr only.
pub(super) fn show_startup_error(config: &ShellConfig, title: &str, message: &str) {
    let prefix = log_prefix(config);
    // A hidden run has nobody to close a modal box.
    if startup::hidden() {
        write_startup_diag(&format!("{title}: {message}"));
        eprintln!("[{prefix}] {title}: {message}");
        return;
    }
    use rightkit_tauri_shell::startup_error::{MacosDialog, StartupErrorOptions};
    let options = StartupErrorOptions::new()
        .macos_dialog(MacosDialog::DialogStop)
        .windows_foreground(true)
        .stderr_prefix(format!("[{prefix}] "))
        .failure_note(true);
    rightkit_tauri_shell::startup_error::show_with(title, message, &options);
}

/// Start the app and run it until it exits. `extension` is what the entry point adds.
pub fn run(config: &'static ShellConfig, extension: &dyn StartupExtension) {
    let prefix = log_prefix(config);
    // First: the choices must hold before any store is opened or the core is started.
    startup::choose(prefix, extension);
    // The helper that restarts the app after a data move waits and launches here, and does no more.
    let relaunch = rightkit_tauri_shell::relaunch::Protocol::new(config.relaunch_flag);
    if let Some(code) = rightkit_tauri_shell::relaunch::dispatch(&relaunch) {
        std::process::exit(code);
    }
    // The mail host first: everything below reads it.
    let installed = host::install((config.host)())
        .and_then(|()| host::install_crash_hook(rightkit_crash::ProcessKind::Window));
    if let Err(e) = installed {
        eprintln!("[{prefix}] {e}");
        return;
    }
    // DevTools process-start guard: before the single-instance claim, the DB and any webview.
    // It refuses a remote-debugging launch argument or WebView2 policy in every build.
    let guard = rightkit_tauri_shell::devtools::guard_process_start().map_err(|e| e.to_string());
    if let Err(reason) = guard {
        write_startup_diag(&format!("DevTools process-start guard refused: {reason}"));
        eprintln!("[{prefix}] DevTools process-start guard refused: {reason}");
        return;
    }
    // ── Single instance: arbitrate before the DB opens ───────────────────
    let _instance_guard = match rightkit_tauri_shell::instance::arbitrate(
        config.instance_id,
        host().identity.app_version,
        std::sync::Arc::new(desktop::on_second_instance),
    ) {
        rightkit_tauri_shell::instance::Arbitration::Primary(hosted) => Some(hosted),
        rightkit_tauri_shell::instance::Arbitration::Secondary => return,
        rightkit_tauri_shell::instance::Arbitration::Unavailable(reason) => {
            eprintln!("[{prefix}] single-instance arbitration unavailable: {reason}");
            None
        }
        rightkit_tauri_shell::instance::Arbitration::InvalidAppId(reason) => {
            eprintln!("[{prefix}] single-instance disabled, invalid app id: {reason}");
            None
        }
    };
    rightkit_tauri_shell::open_url::capture_launch_args();

    // An interrupted test session leaves its copy of the data in place, with work that would now
    // be sent. The program that runs a session is held; every other start waits for the restore.
    // Nothing is logged: that would write into the folder still to be restored.
    if !rightkit_mail_engine::outside::held() && startup::session_unrestored(config) {
        eprintln!("[{prefix}] not started: a test session is not restored");
        show_startup_error(
            config,
            config.copy.could_not_start,
            config.copy.session_unrestored,
        );
        return;
    }

    // The database moves, and is first upgraded, behind its own window: before a webview profile,
    // a log or the core touches the data folder.
    match data_move::check() {
        Ok(data_move::Start::Move(job)) => {
            return move_window::run(config, Some(job), relaunch);
        }
        Ok(data_move::Start::Prepare) => {
            return move_window::run(config, None, relaunch);
        }
        Ok(data_move::Start::OldLeft(old_dir)) => move_window::tell_old_left(config, &old_dir),
        Ok(data_move::Start::Use) => {}
        Err(e) => {
            eprintln!("[{prefix}] data folder refused: {e}");
            show_startup_error(
                config,
                config.copy.could_not_start,
                &format!("{e}\n\n{}", config.copy.nothing_deleted),
            );
            return;
        }
    }

    window::configure_webview2_profile();

    // An unreadable lock preference is not "disabled": it stays locked (`verify_at_startup`).
    let lock = crate::verify_at_startup();
    if STARTUP_LOCK.set(lock.status).is_err() {
        write_startup_diag("start-up lock status already set");
    }
    // Engine split, Move 9: the core owns the database, always. The shell has verified the lock
    // above; it hands the outcome to the core, supervises it and opens nothing itself. When the
    // core cannot start there is nothing to run, so the user gets a visible error, not a silent
    // exit.
    let limit = rightkit_mail_engine::ipc::READY_TIMEOUT;
    if let Err(e) = rightkit_mail_engine::ipc::start(lock.locked, limit, false) {
        let core = host().identity.core_exe_stem;
        write_startup_diag(&format!("{core} did not start: {e}"));
        eprintln!("[{prefix}] {core} did not start: {e}");
        show_startup_error(
            config,
            config.copy.could_not_start,
            &format!(
                "{}\n\n{e}\n\n{}",
                config.copy.engine_not_started, config.copy.startup_help
            ),
        );
        return;
    }

    // The shell plugin goes first: hardened webview, DevTools denial and the webview idle machine.
    // Single-instance arbitration stays above, before the DB opens.
    window::wait_for_webview2_profile();
    let mut builder = tauri::Builder::default().plugin(super::plugin::plugin(config));
    builder = extension.attach(builder);
    // The renderer can call this plugin directly, so a held run does not register it.
    if !rightkit_mail_engine::outside::held() {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }

    let app = builder
        // Cached, normalized remote images are served straight to the webview
        // (<image scheme>://localhost/<url-hash>): bytes never cross IPC as base64 text.
        .register_asynchronous_uri_scheme_protocol(host().image_scheme, crate::image_protocol)
        .setup(move |app| {
            // The host services need the shell plugin (built above) and the engine that app_setup
            // manages.
            window::app_setup(app, config).and_then(|()| {
                services::install_host_services(app.handle(), config)
                    .map_err(Box::<dyn std::error::Error>::from)
            })
        })
        // One handler for the mail commands and the shell's own: `rk_shell_*` (the idle note, the
        // badge and tray tooltip, the caption buttons and native theme, ...), the host services
        // (`rightkit_license_*`, `rightkit_update_*`, `rightkit_legal_receipt_*`,
        // `rightkit_settings_*`, `rightkit_secrets_*`, `rightkit_logs_*`,
        // `rightkit_crash_window_error`), `rk_shell_notify` and `rk_shell_autostart`. It refuses
        // outside changes while they are held. The services answer `unsupported` until
        // services::install_host_services runs in setup.
        .invoke_handler(crate::invoke_handler())
        .build((config.context)());
    let app = match app {
        Ok(app) => app,
        Err(e) => {
            write_startup_diag(&format!("the app could not be built: {e}"));
            eprintln!("[{prefix}] the app could not be built: {e}");
            rightkit_mail_engine::ipc::shutdown();
            show_startup_error(
                config,
                config.copy.could_not_start,
                &format!("{e}\n\n{}", config.copy.startup_help),
            );
            return;
        }
    };
    app.run(|_app, event| {
        rightkit_tauri_shell::open_url::handle_run_event(&event);
        // Backstop for every exit path (updater restart, OS shutdown): end the core in order, and
        // do not read its exit as a crash. `finish_quit` has normally done this already.
        if matches!(event, tauri::RunEvent::Exit) {
            rightkit_mail_engine::ipc::shutdown();
        }
    });
}
