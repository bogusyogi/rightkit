//! Background update checks belong to the installed app: a session its owner drives never polls.

use tauri::{AppHandle, Runtime};

use crate::background_update::{self, Host};

/// Logged instead of starting the loop.
pub const EVENT_BACKGROUND_SKIPPED: &str = "background_updates_skipped";

/// [`background_update::start`], except in an owner session.
pub fn start_outside_owner_session<R: Runtime>(
    app: AppHandle<R>,
    host: Host<R>,
    owner_session: bool,
) {
    if owner_session {
        (host.sink)(EVENT_BACKGROUND_SKIPPED, "owner_session");
        return;
    }
    background_update::start(app, host);
}
