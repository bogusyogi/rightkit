//! The ordered quit of a dictation app.

use std::time::Duration;

use rightkit_media_control as media;

use crate::runtime_lock::runtime_lock;

const MEDIA_RESTORE_TIMEOUT: Duration = Duration::from_secs(1);
#[cfg(windows)]
const DELIVERY_SHUTDOWN_BUDGET: Duration = Duration::from_millis(250);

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

#[cfg(any(windows, test))]
fn release_in_order(permission: impl FnOnce(), delivery: impl FnOnce(), media: impl FnOnce()) {
    permission();
    delivery();
    media();
}

/// For a host that exits without quitting the engine's runtime: end a pending microphone
/// permission round trip, stop the delivery worker, then give paused media back, each bounded.
#[cfg(windows)]
pub fn release_before_exit(permissions: &crate::microphone_permission::MicrophonePermissions) {
    release_in_order(
        || permissions.cancel(),
        || {
            rightkit_dictation_command_host::paste_delivery::windows_uia_shutdown(
                DELIVERY_SHUTDOWN_BUDGET,
            )
        },
        || {
            media::restore_any_blocking("app_quit", MEDIA_RESTORE_TIMEOUT);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_permission_ends_before_delivery_and_media_is_given_back_last() {
        let order = RefCell::new(Vec::new());
        release_in_order(
            || order.borrow_mut().push("permission"),
            || order.borrow_mut().push("delivery"),
            || order.borrow_mut().push("media"),
        );
        assert_eq!(*order.borrow(), ["permission", "delivery", "media"]);
    }
}
