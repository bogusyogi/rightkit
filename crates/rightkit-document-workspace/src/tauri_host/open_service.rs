//! The app's local `open` service, for its command line and `right-ctl`: it answers only the listed
//! callers, returns no file content and no path, and refuses while the app's gate is closed. The
//! command itself is `rightkit_agent_tools::file_open`; this starts and holds it.

use std::sync::Mutex;

use rightkit_agent_tools::file_open::OpenService;
use rightkit_daemon::Hosted;
use rightkit_logs::Level;
use rightkit_tauri_shell::{open_paths, startup_extension};
use tauri::{AppHandle, Manager};

use super::DocumentHost;

/// Held for the app's lifetime; dropping it ends the service.
struct ServiceHold {
    _service: Mutex<Hosted>,
}

/// Serve `open` off the calling thread. Call from `setup`, after [`super::manage`]. A hidden start is
/// a test session and must not answer for the installed app. A service that cannot start is logged;
/// the app itself is unaffected.
pub fn start(app: &AppHandle, service: OpenService, unlocked: fn() -> Result<bool, String>) {
    if startup_extension::hidden() {
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        let opener = handle.clone();
        let hosted = service.serve(
            unlocked,
            rightkit_docs::files::is_openable_format,
            move |path| open_paths::deliver(&opener, vec![path]),
        );
        match hosted {
            Ok(hosted) => {
                handle.manage(ServiceHold {
                    _service: Mutex::new(hosted),
                });
            }
            Err(error) => (handle.state::<DocumentHost>().log.detail)(
                "command_service_not_started",
                Level::Warn,
                &error,
            ),
        }
    });
}
