use std::ffi::c_void;

type Handle = *mut c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(
        attributes: *const c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> Handle;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn ResetEvent(event: Handle) -> i32;
    fn CloseHandle(object: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    fn WaitForMultipleObjects(
        count: u32,
        handles: *const Handle,
        wait_all: i32,
        milliseconds: u32,
    ) -> u32;
}

const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;
const INFINITE: u32 = 0xFFFF_FFFF;
const EVENT_MODIFY_STATE: u32 = 0x0002;

pub const MAX_WAIT: usize = 64;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Signaled,
    TimedOut,
    Failed,
}

pub fn create(name: &str, manual_reset: bool) -> Option<Event> {
    let name = wide(name);
    // SAFETY: a NUL-terminated name that outlives the call; no security attributes.
    let handle =
        unsafe { CreateEventW(std::ptr::null(), i32::from(manual_reset), 0, name.as_ptr()) };
    (!handle.is_null()).then_some(Event(handle as usize))
}

pub fn post_named(name: &str) {
    let name = wide(name);
    // SAFETY: a NUL-terminated name; auto-reset, initially non-signaled.
    let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
    if !event.is_null() {
        // SAFETY: `event` is the live handle just created; it is closed right after the signal
        // (a waiter keeps the event alive).
        unsafe {
            SetEvent(event);
        }
        // SAFETY: `event` is the handle created above, closed exactly once.
        unsafe {
            CloseHandle(event);
        }
    }
}

pub fn signal_named(name: &str) -> bool {
    let name = wide(name);
    // SAFETY: a NUL-terminated name that outlives the call.
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if event.is_null() {
        return false;
    }
    // SAFETY: `event` is the live handle just opened.
    let signalled = unsafe { SetEvent(event) } != 0;
    // SAFETY: `event` is the handle opened above, closed exactly once.
    unsafe {
        CloseHandle(event);
    }
    signalled
}

impl Event {
    pub fn wait(self, timeout_ms: Option<u32>) -> Wait {
        // SAFETY: `self` came from `create`, a live event handle that is never closed.
        let result =
            unsafe { WaitForSingleObject(self.0 as Handle, timeout_ms.unwrap_or(INFINITE)) };
        match result {
            WAIT_OBJECT_0 => Wait::Signaled,
            WAIT_TIMEOUT => Wait::TimedOut,
            _ => Wait::Failed,
        }
    }

    pub fn reset(self) {
        // SAFETY: `self` came from `create`, a live event handle that is never closed.
        unsafe {
            ResetEvent(self.0 as Handle);
        }
    }
}

pub fn wait_any(events: &[Event]) -> Option<usize> {
    if events.is_empty() || events.len() > MAX_WAIT {
        return None;
    }
    let handles: Vec<Handle> = events.iter().map(|e| e.0 as Handle).collect();
    // SAFETY: `handles` holds 1..=64 live event handles (from `create`, never closed) and
    // `count` is its length.
    let result =
        unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
    let index = result.wrapping_sub(WAIT_OBJECT_0) as usize;
    (index < events.len()).then_some(index)
}
