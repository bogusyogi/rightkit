//! The ordered quit of a dictation app.

use std::time::Duration;

use rightkit_media_control as media;

use crate::runtime_lock::runtime_lock;

const MEDIA_RESTORE_TIMEOUT: Duration = Duration::from_secs(1);

/// What only the application can stop.
pub struct QuitHost {
    /// Close the application's open credential key slots.
    pub close_keys: fn(),
    /// Shut its native pill down, on a platform where a quit does that.
    pub shutdown_pill: Option<fn()>,
}

/// Close the keys, stop the resident engine, shut the pill down, give paused media back, exit.
pub fn quit_application<R: tauri::Runtime>(app: &tauri::AppHandle<R>, host: &QuitHost) {
    (host.close_keys)();
    if let Ok(mut runtime) = runtime_lock() {
        runtime.shutdown_resident_backend();
    }
    if let Some(shutdown_pill) = host.shutdown_pill {
        shutdown_pill();
    }
    media::restore_any_blocking("app_quit", MEDIA_RESTORE_TIMEOUT);
    app.exit(0)
}
