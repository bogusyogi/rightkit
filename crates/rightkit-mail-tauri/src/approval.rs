//! Telling the user's window that an agent asked to send, forward or delete.
//! Event, window and OS notification carry the approval id or fixed text only:
//! the card fetches its content itself, by id, once the window asks.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use rightkit_tauri_shell::notify::{self, NotificationRequest, NotificationState};
use tauri::Emitter;

use crate::MailTauriConfig;

/// How many announced ids are remembered. A pending approval lives minutes, so this is far more
/// than can be pending at once.
const REMEMBERED: usize = 256;

/// The ids this window has already been told about, oldest first. The engine re-sends every
/// pending approval each time the shell's event pump subscribes (and a restarted engine does too),
/// so without this one approval would show the window and post a notification again on every
/// reconnect.
struct Announced {
    ids: VecDeque<String>,
}

impl Announced {
    /// True the first time `id` is seen; false for every repeat while it is remembered.
    fn first_time(&mut self, id: &str) -> bool {
        if self.ids.iter().any(|seen| seen == id) {
            return false;
        }
        if self.ids.len() >= REMEMBERED {
            self.ids.pop_front();
        }
        self.ids.push_back(id.to_string());
        true
    }

    /// Drop `id`, so the engine's next re-send announces it again.
    fn forget(&mut self, id: &str) {
        self.ids.retain(|seen| seen != id);
    }
}

static ANNOUNCED: Mutex<Announced> = Mutex::new(Announced {
    ids: VecDeque::new(),
});

static NOTIFICATIONS: OnceLock<NotificationState> = OnceLock::new();

pub(crate) fn announce(app: &tauri::AppHandle, config: &MailTauriConfig, approval_id: &str) {
    let fresh = ANNOUNCED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .first_time(approval_id);
    if !fresh {
        return;
    }
    let event = rightkit_mail_engine::host::host().events.approval_pending;
    if let Err(e) = app.emit(event, approval_id.to_string()) {
        rightkit_mail_engine::write_perf_diag(&format!("approval not handed to the window: {e}"));
        ANNOUNCED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .forget(approval_id);
    }
    rightkit_tauri_shell::windows::reveal(app, None);
    let (title, body) = (config.approval_title, config.approval_body);
    // The notification can wait on an OS permission prompt: keep it off the
    // transport thread so the agent's reply is not delayed.
    std::thread::spawn(move || {
        if let Err(e) = post(title, body, true) {
            rightkit_mail_engine::write_perf_diag(&format!("approval notification not shown: {e}"));
        }
    });
}

/// Post a native notification on the calling thread, which must not be the main thread: macOS may
/// wait on the permission prompt. The app sets the toast id (`notify::set_app_id`).
pub(crate) fn post(title: &str, body: &str, sound: bool) -> Result<(), String> {
    let state = NOTIFICATIONS.get_or_init(NotificationState::new);
    let request = NotificationRequest {
        title: title.to_string(),
        body: body.to_string(),
        navigate_path: None,
        sound_enabled: sound,
        sound_name: None,
        bypass_do_not_disturb: false,
    };
    notify::post(&request, state, false)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
