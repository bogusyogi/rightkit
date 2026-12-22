//! The app window at setup: icon, traffic lights, tray action, deep link, and the WebView2
//! profile folder.

use rightkit_mail_engine::write_startup_diag;
use tauri::Manager;

use super::{desktop, run, ShellConfig};

pub(super) fn app_setup(
    app: &mut tauri::App,
    config: &'static ShellConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    // Event bridge, engine handle and lock health; the engine was started in `run`.
    // The agent service lives in the core (Move 7), so the shell hosts no agent channel.
    crate::setup(
        app,
        crate::MailTauriConfig {
            main_label: config.main_label,
            approval_title: config.approval_title,
            approval_body: config.approval_body,
            startup_lock: run::startup_lock,
        },
    )?;

    // macOS: center the native traffic lights in the app's titlebar. The
    // window is created hidden and shown from JS, which clobbers the
    // config `trafficLightPosition`; the shell's `TrafficLights` re-pins them
    // on resize and focus so they survive show().
    #[cfg(target_os = "macos")]
    {
        if let (Some(win), Some(shell)) = (
            app.get_webview_window(config.main_label),
            app.try_state::<rightkit_tauri_shell::ShellState>(),
        ) {
            let (x, y) = config.traffic_light_inset;
            shell.traffic.set_inset(&win, x, y);
        }
    }
    // A link in an email asks for a new window. macOS routes that through the shell's navigation
    // policy; WebView2 would open a window of its own, so it is answered here.
    if let Some(window) = app.get_webview_window(config.main_label) {
        rightkit_tauri_shell::windows::route_new_windows_with(&window, |url| {
            desktop::open_link(url);
            true
        });
    }
    let default_window_icon = app.default_window_icon().cloned();
    for (label, window) in app.webview_windows() {
        apply_window_icon(&window, default_window_icon.clone(), &label);
    }
    let handle = app.handle().clone();
    let icon = default_window_icon.clone().map(|icon| icon.to_owned());
    let main_label = config.main_label;
    if let Err(e) = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(main_label) {
            apply_window_icon(&window, icon, main_label);
        } else {
            write_startup_diag("window icon retry skipped: main window not found");
        }
    }) {
        write_startup_diag(&format!("window icon retry queue failed: {e}"));
    }
    // Tray, macOS menu, close-to-tray and the quit gate come from the shell plugin; only the
    // Compose tray item needs the window revealed here.
    desktop::listen_tray_actions(app.handle(), config.tray_compose_id);
    // ── mailto deep-link ────────────────────────────────────────────
    desktop::setup_deep_link(app.handle(), config.toast_app_id, config.mailto_event);
    Ok(())
}

fn apply_window_icon<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    icon: Option<tauri::image::Image<'_>>,
    label: &str,
) {
    let Some(icon) = icon else {
        write_startup_diag(&format!(
            "window icon skipped for {label}: default icon missing"
        ));
        return;
    };

    // Tauri's `set_icon`, plus WM_SETICON (small, small2, big) on Windows so the taskbar does not
    // keep a cached icon (rightkit-tauri-shell 0.8.2).
    if let Err(e) = rightkit_tauri_shell::startup_error::set_window_icon_native(window, &icon) {
        write_startup_diag(&format!("window icon failed for {label}: {e}"));
    } else {
        write_startup_diag(&format!("window icon applied for {label}"));
    }
}

#[cfg(target_os = "windows")]
pub(super) fn configure_webview2_profile() {
    let dir = rightkit_mail_store::db::data_dir().join("webview2");
    if rightkit_fs::ensure_private_dir(&dir).is_err() {
        write_startup_diag("WebView2 managed profile folder setup failed");
        return;
    }
    // Keep WebView2 state beside the app data instead of the runtime's
    // default `<bundle id>\EBWebView` profile, which can become a startup
    // bottleneck and surface as a visible Windows "Not Responding" window.
    // The shell validates the folder (absolute, no `..`) and sets WebView2's
    // user-data-folder variable for this process (`webview2_env::apply`). It runs
    // from `run()` before any webview, thread or Tokio runtime exists.
    let profile = rightkit_tauri_shell::webview2_env::ProfileEnv::new().user_data_folder(dir);
    match rightkit_tauri_shell::webview2_env::apply(&profile) {
        Ok(()) => write_startup_diag("WebView2 profile set to the managed folder"),
        Err(_) => write_startup_diag("WebView2 managed profile setup failed"),
    }
}

#[cfg(not(target_os = "windows"))]
pub(super) fn configure_webview2_profile() {
    // WKWebView manages its own profile on macOS; no override needed.
}
