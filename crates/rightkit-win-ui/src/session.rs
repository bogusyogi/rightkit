//! The messages after which hooks and registrations may be gone: resume from sleep, the session
//! unlocking and the taskbar coming back, delivered to a window of the host's.

use crate::diag;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
use windows::core::{BOOL, w};

const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 0x7;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_UNLOCK: usize = 0x8;

#[link(name = "wtsapi32")]
unsafe extern "system" {
    fn WTSRegisterSessionNotification(hwnd: HWND, flags: u32) -> BOOL;
}

/// What one window was registered for.
#[derive(Default)]
pub struct SessionNotices {
    taskbar_created: AtomicU32,
}

impl SessionNotices {
    pub const fn new() -> Self {
        Self {
            taskbar_created: AtomicU32::new(0),
        }
    }

    /// Asks for this session's notices on `window` and learns the taskbar's message. A refusal is
    /// reported to the error sink under `context`.
    pub fn register(&self, window: HWND, context: &str) {
        // SAFETY: registering a name, and this session's notices for a window of this process.
        unsafe {
            self.taskbar_created.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            if !WTSRegisterSessionNotification(window, 0).as_bool() {
                diag::last_error("WTSRegisterSessionNotification", context);
            }
        }
    }

    /// For the window procedure: `Some` when the message is one of these, with what to return.
    pub fn came_back(&self, message: u32, wparam: usize) -> Option<LRESULT> {
        match message {
            WM_POWERBROADCAST
                if matches!(wparam, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC) =>
            {
                Some(LRESULT(1))
            }
            WM_WTSSESSION_CHANGE if wparam == WTS_SESSION_UNLOCK => Some(LRESULT(0)),
            message if message != 0 && message == self.taskbar_created.load(Ordering::Relaxed) => {
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
