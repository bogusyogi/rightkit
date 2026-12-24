//! Named auto-reset events in the session namespace, and two small thread-input calls.

use crate::diag;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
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
