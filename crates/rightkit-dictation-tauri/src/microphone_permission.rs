//! The microphone permission host of a Tauri shell: the consent status and request run on the
//! application's handle, and the Windows Settings round trip belongs to one session per process.
//!
//! The application keeps the command entry points and the "permission granted" event.

use std::sync::Arc;

use rightkit_audio::setup::permissions::{self, PermissionHost};
use tauri::{AppHandle, Runtime};

/// One per process: put it in a `static`.
pub struct MicrophonePermissions {
    sink: fn(&str, &str),
    #[cfg(windows)]
    session: std::sync::OnceLock<permissions::MicrophonePermissionSession>,
}

impl MicrophonePermissions {
    pub const fn new(sink: fn(&str, &str)) -> Self {
        Self {
            sink,
            #[cfg(windows)]
            session: std::sync::OnceLock::new(),
        }
    }

    fn host<R: Runtime>(
        &self,
        app: AppHandle<R>,
        on_granted: Arc<dyn Fn() + Send + Sync>,
    ) -> PermissionHost {
        PermissionHost {
            event_sink: self.sink,
            run_on_main_thread: Arc::new(move |job| {
                app.run_on_main_thread(job)
                    .map_err(|error| error.to_string())
            }),
            on_granted,
        }
    }

    /// The consent status. Blocking: run it off the async runtime.
    pub fn status<R: Runtime>(
        &self,
        app: AppHandle<R>,
        on_granted: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<String, String> {
        permissions::microphone_access_status(&self.host(app, on_granted))
    }

    /// Ask for consent. `on_granted` runs when a grant arrives after the user was sent to Windows
    /// Settings. Blocking: run it off the async runtime.
    pub fn request<R: Runtime>(
        &self,
        app: AppHandle<R>,
        on_granted: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<String, String> {
        let host = self.host(app, on_granted);
        #[cfg(windows)]
        {
            self.session
                .get_or_init(permissions::MicrophonePermissionSession::new)
                .request(&host)
        }
        #[cfg(not(windows))]
        {
            permissions::request_microphone_access(&host)
        }
    }

    /// End a pending Windows Settings round trip. Nothing to do before the first request, or off
    /// Windows.
    pub fn cancel(&self) {
        #[cfg(windows)]
        if let Some(session) = self.session.get() {
            session.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_before_any_request_does_nothing() {
        static PERMISSIONS: MicrophonePermissions =
            MicrophonePermissions::new(|_, _| panic!("nothing to report"));
        PERMISSIONS.cancel();
        #[cfg(windows)]
        assert!(PERMISSIONS.session.get().is_none());
    }
}
