//! Named auto-reset events in the session namespace, and two small thread-input calls.

use crate::diag;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_HOTKEY};
use windows::core::PCWSTR;

fn handle(raw: usize) -> HANDLE {
    HANDLE(raw as *mut std::ffi::c_void)
}

/// Creates or opens the event `Local\\name`; 0 when it could not be had.
pub fn open(name: &str) -> usize {
    let name: Vec<u16> = format!("Local\\{name}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated name; auto-reset, initially not signaled.
    unsafe { CreateEventW(None, false, false, PCWSTR(name.as_ptr())) }
        .map_or(0, |event| event.0 as usize)
}

/// Sets the named event once.
pub fn signal(name: &str) {
    let event = open(name);
    if event != 0 {
        // SAFETY: a live event handle.
        if let Err(error) = unsafe { SetEvent(handle(event)) } {
            diag::win32_error("SetEvent", &error, "");
        }
        close(event);
    }
}

/// Waits for an event from `open`; `None` when there is no event to wait on.
pub fn wait(event: usize, milliseconds: u32) -> Option<bool> {
    if event == 0 {
        return None;
    }
    // SAFETY: a live event handle owned by the caller.
    Some(unsafe { WaitForSingleObject(handle(event), milliseconds) == WAIT_OBJECT_0 })
}

/// Waits for an event from `open` and says whether it was signalled. Without an event it still
/// waits `milliseconds`, so a loop whose event could not be opened keeps its pace.
pub fn wait_paced(event: usize, milliseconds: u32) -> bool {
    wait(event, milliseconds).unwrap_or_else(|| {
        rightkit_wait::named("the pacing a failed event open still owes the caller")
            .settle(std::time::Duration::from_millis(u64::from(milliseconds)));
        false
    })
}

/// A named event held open for the life of a loop.
pub struct Listener(usize);

impl Listener {
    pub fn open(name: &str) -> Self {
        Self(open(name))
    }

    /// [`wait_paced`] on the held event.
    pub fn wait(&self, milliseconds: u32) -> bool {
        wait_paced(self.0, milliseconds)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        close(self.0);
    }
}

/// Posts `WM_HOTKEY` with `id` to a window given by handle value, as a registered hot key would.
pub fn post_hotkey(window: isize, id: i32) {
    // SAFETY: posts to a window by handle; a stale handle only fails.
    drop(unsafe {
        PostMessageW(
            Some(HWND(window as *mut std::ffi::c_void)),
            WM_HOTKEY,
            WPARAM(id as usize),
            LPARAM(0),
        )
    });
}

/// Closes a handle from `open`, once.
pub fn close(event: usize) {
    if event != 0 {
        // SAFETY: a handle from `open`, closed once by its owner.
        if let Err(error) = unsafe { CloseHandle(handle(event)) } {
            diag::win32_error("CloseHandle", &error, "");
        }
    }
}

/// Posts a message without parameters to a window given by handle value; a zero handle is
/// nothing to post to.
pub fn try_post_message(window: isize, message: u32) -> windows::core::Result<()> {
    if window == 0 {
        return Ok(());
    }
    // SAFETY: PostMessageW tolerates a stale handle (it just fails).
    unsafe {
        PostMessageW(
            Some(HWND(window as *mut std::ffi::c_void)),
            message,
            WPARAM(0),
            LPARAM(0),
        )
    }
}

/// [`try_post_message`] for a caller to whom a window that has gone is no news.
pub fn post_message(window: isize, message: u32) {
    drop(try_post_message(window, message));
}

/// [`post_message`] that reports a post Windows refused to the error sink, with `context`.
pub fn post_message_or_report(window: isize, message: u32, context: &str) {
    if window != 0 {
        // SAFETY: PostMessageW tolerates a stale handle (it just fails).
        let posted = unsafe {
            PostMessageW(
                Some(HWND(window as *mut std::ffi::c_void)),
                message,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if let Err(error) = posted {
            diag::win32_error("PostMessageW", &error, context);
        }
    }
}

pub fn double_click_ms() -> u64 {
    // SAFETY: a plain query with no arguments.
    u64::from(unsafe { GetDoubleClickTime() })
}
