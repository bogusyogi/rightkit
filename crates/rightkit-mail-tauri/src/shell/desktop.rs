//! Native shell features (cross-platform): mailto deep-link, single-instance focus and the
//! second-launch notice. Tray, menu, badge, window reveal, close-to-tray and the quit gate belong
//! to `rightkit-tauri-shell`; this module only answers the app's part of them.

use std::sync::{Mutex, OnceLock, PoisonError};

use tauri::{AppHandle, Emitter, Listener};

use super::startup;

/// The app handle and the event that carries a `mailto:` URL to the renderer.
static MAIL_LINKS: OnceLock<(AppHandle, &'static str)> = OnceLock::new();
/// `mailto:` URLs kept for a renderer that cannot open them yet: events are not buffered, and a
/// link that starts the app arrives before the page listens. `None` once the renderer is ready.
static WAITING_LINKS: Mutex<Option<Vec<String>>> = Mutex::new(Some(Vec::new()));
/// The most links kept waiting; later ones are not.
const MAX_WAITING_LINKS: usize = 8;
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
    // The renderer emits `<mailto_event>-ready` once it listens and has an account to write from.
    app.listen_any(format!("{mailto_event}-ready"), |_| send_waiting_links());
    rightkit_tauri_shell::notify::set_app_id(toast_app_id);
    rightkit_tauri_shell::open_url::on_open_url(emit_mailto);
    emit_mailto(&rightkit_tauri_shell::open_url::current_urls());
}

/// Open a link clicked in an email: an address in the composer, a web page in the system browser.
/// Anything else, and every web page while outside changes are held, opens nothing.
pub(super) fn open_link(url: &str) {
    if is_mailto(url) {
        emit_mailto(&[url.to_owned()]);
        return;
    }
    if rightkit_mail_engine::outside::refuse("external link").is_err() {
        return;
    }
    let url = url.to_owned();
    // The system handler can stall: keep it off the window's thread.
    tauri::async_runtime::spawn_blocking(move || {
        use rightkit_tauri_shell::opener::{open_checked, SystemOpener};
        if let Err(e) = open_checked(&SystemOpener, &url) {
            rightkit_mail_engine::write_perf_diag(&format!("email link not opened: {e}"));
        }
    });
}

/// Whether `url` is an address for the composer rather than a page.
pub(super) fn is_mailto(url: &str) -> bool {
    url.starts_with("mailto:")
}

/// Send each address to the renderer. Until it is ready a copy is kept and sent again then.
pub(super) fn emit_mailto(urls: &[String]) {
    for url in urls.iter().filter(|url| is_mailto(url)) {
        let mut waiting = WAITING_LINKS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(links) = waiting.as_mut() {
            if links.len() < MAX_WAITING_LINKS {
                links.push(url.clone());
            }
        }
        drop(waiting);
        send_link(url);
    }
}

fn send_waiting_links() {
    let waiting = WAITING_LINKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    for url in waiting.iter().flatten() {
        send_link(url);
    }
}

fn send_link(url: &str) {
    let Some((app, event)) = MAIL_LINKS.get() else {
        return;
    };
    if let Err(e) = app.emit(event, url.to_owned()) {
        rightkit_mail_engine::write_perf_diag(&format!(
            "mailto link not handed to the window: {e}"
        ));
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
