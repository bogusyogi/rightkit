//! Native shell features (cross-platform): mailto deep-link, single-instance focus and the
//! second-launch notice. Tray, menu, badge, window reveal, close-to-tray and the quit gate belong
//! to `rightkit-tauri-shell`; this module only answers the app's part of them.

use std::sync::OnceLock;

use tauri::{AppHandle, Emitter, Listener};

use super::startup;

/// The app handle and the event that carries a `mailto:` URL to the renderer.
static MAIL_LINKS: OnceLock<(AppHandle, &'static str)> = OnceLock::new();
static NOTIFICATIONS: OnceLock<rightkit_tauri_shell::notify::NotificationState> = OnceLock::new();

/// The shell menu callback: bring the window up for the items in `ids`, which open something in
/// it. The renderer receives the same click as `rightkit-shell://menu`.
#[cfg(target_os = "macos")]
pub fn reveal_on_menu(
    ids: &'static [&'static str],
) -> impl Fn(&AppHandle, &str) + Send + Sync + 'static {
    move |app, id| {
        if ids.contains(&id) {
            rightkit_tauri_shell::windows::reveal(app, None);
        }
    }
}

/// Reveal the window when the Compose tray item is clicked. The renderer hears the same event and
/// opens the composer; revealing here keeps a suspended, hidden webview from never seeing it.
pub(super) fn listen_tray_actions(app: &AppHandle, compose_id: &'static str) {
    let handle = app.clone();
    app.listen(rightkit_tauri_shell::EVENT_TRAY, move |event| {
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(event.payload()) else {
            return;
        };
        if payload["kind"] == "menu" && payload["id"] == compose_id {
            rightkit_tauri_shell::windows::reveal(&handle, None);
        }
    });
}

// ──────────────────────────────────────────────────────────────────────────────
// mailto / deep-link handler
// ──────────────────────────────────────────────────────────────────────────────

/// A second launch forwarded its argv here: focus this instance. The hub routes any
/// mailto: argv to the front end, so do not emit them here.
pub(super) fn on_second_instance(launch: rightkit_tauri_shell::instance::SecondInstance) {
    if let Some(notice) = startup::second_launch_notice() {
        // Off this service thread: posting may wait on the OS.
        std::thread::spawn(move || {
            let title = rightkit_mail_engine::host::host()
                .identity
                .product_name
                .to_string();
            if let Err(e) = post_notification(title, notice.to_string()) {
                rightkit_mail_engine::write_startup_diag(&format!(
                    "second-launch notice not shown: {e}"
                ));
            }
        });
        return;
    }
    if let Some((app, _)) = MAIL_LINKS.get() {
        rightkit_tauri_shell::windows::reveal_with(
            app,
            None,
            rightkit_tauri_shell::lifecycle::RevealSource::SecondInstance,
        );
    }
    rightkit_tauri_shell::open_url::deliver_second_instance(&launch.argv);
}

pub(super) fn setup_deep_link(
    app: &AppHandle,
    toast_app_id: &'static str,
    mailto_event: &'static str,
) {
    if MAIL_LINKS.set((app.clone(), mailto_event)).is_err() {
        rightkit_mail_engine::write_startup_diag(
            "deep link already set up; the first window handle stays",
        );
    }
    rightkit_tauri_shell::notify::set_app_id(toast_app_id);
    #[cfg(windows)]
    if let (Ok(()), Ok(exe)) = (
        rightkit_mail_engine::outside::refuse("mailto registration"),
        std::env::current_exe(),
    ) {
        // Windows has no bundle-level registration here; register mailto for the
        // current user on each start. A failure is logged: mail still opens in the app.
        if let Err(e) = rightkit_tauri_shell::deep_link::register_scheme("mailto", &exe) {
            rightkit_mail_engine::write_startup_diag(&format!("mailto registration failed: {e}"));
        }
    }
    rightkit_tauri_shell::open_url::on_open_url(emit_mailto);
    emit_mailto(&rightkit_tauri_shell::open_url::current_urls());
}

fn emit_mailto(urls: &[String]) {
    let Some((app, event)) = MAIL_LINKS.get() else {
        return;
    };
    for url in urls.iter().filter(|url| url.starts_with("mailto:")) {
        if let Err(e) = app.emit(event, url.clone()) {
            rightkit_mail_engine::write_perf_diag(&format!(
                "mailto link not handed to the window: {e}"
            ));
        }
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// Native notification
// ──────────────────────────────────────────────────────────────────────────────

/// Post a native notification now, on the calling thread (which must not be the
/// main thread: macOS may wait on the permission prompt). Used by the second-launch notice; the
/// renderer's notifications go through the shell's `rk_shell_notify`.
fn post_notification(title: String, body: String) -> Result<(), String> {
    let state = NOTIFICATIONS.get_or_init(rightkit_tauri_shell::notify::NotificationState::new);
    let request = rightkit_tauri_shell::notify::NotificationRequest {
        title,
        body,
        navigate_path: None,
        sound_enabled: true,
        sound_name: None,
        bypass_do_not_disturb: false,
    };
    rightkit_tauri_shell::notify::post(&request, state, false)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
