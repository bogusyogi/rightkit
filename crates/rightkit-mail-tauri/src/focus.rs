//! Tells the engine whether the app window has focus, which sets how often it polls.

use std::sync::atomic::{AtomicBool, Ordering};

use rightkit_mail_engine::engine::Engine;
use tauri::{AppHandle, Manager, WindowEvent};

static FOCUSED: AtomicBool = AtomicBool::new(false);

pub(crate) fn watch(app: &AppHandle, main_label: &str) {
    let Some(window) = app.get_webview_window(main_label) else {
        rightkit_mail_engine::write_startup_diag("sync focus not watched: main window not found");
        return;
    };
    let handle = app.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Focused(focused) = event {
            FOCUSED.store(*focused, Ordering::Relaxed);
            send(&handle, *focused);
        }
    });
}

/// Say again that the window has focus. Nothing to say when it does not: that is the default.
pub(crate) fn resend(app: &AppHandle) {
    if FOCUSED.load(Ordering::Relaxed) {
        send(app, true);
    }
}

fn send(app: &AppHandle, focused: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(engine) = app.try_state::<Engine>() else {
            return;
        };
        let params = serde_json::json!({ "focused": focused });
        if let Err(e) =
            rightkit_mail_engine::engine::forward(&engine, "sync.set_focus", params).await
        {
            rightkit_mail_engine::write_perf_diag(&format!("sync focus not sent: {e}"));
        }
    });
}
