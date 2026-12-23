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

#[cfg(test)]
mod tests {
    use super::{Event, MAX_WAIT, Wait, create, post_named, signal_named, wait_any};

    // Session-local event names unique to one test, so parallel tests never share an event.
    fn unique(label: &str) -> String {
        format!("RightKitSysF10-{label}-{}", std::process::id())
    }

    #[test]
    fn a_manual_reset_event_stays_signalled_until_it_is_reset() {
        let name = unique("manual");
        let event = create(&name, true).expect("the event is created");
        assert_eq!(event.wait(Some(0)), Wait::TimedOut);
        assert!(signal_named(&name), "the open event accepts a signal");
        assert_eq!(event.wait(Some(0)), Wait::Signaled);
        assert_eq!(event.wait(Some(0)), Wait::Signaled);
        event.reset();
        assert_eq!(event.wait(Some(0)), Wait::TimedOut);
    }

    #[test]
    fn an_auto_reset_event_is_consumed_by_one_wait() {
        let name = unique("auto");
        let event = create(&name, false).expect("the event is created");
        post_named(&name);
        assert_eq!(event.wait(Some(1000)), Wait::Signaled);
        assert_eq!(event.wait(Some(0)), Wait::TimedOut);
    }

    #[test]
    fn a_second_create_under_one_name_shares_the_signal_with_the_first() {
        let name = unique("shared");
        let first = create(&name, true).expect("the first event is created");
        let second = create(&name, true).expect("the second handle opens the same event");
        assert!(signal_named(&name));
        assert_eq!(first.wait(Some(1000)), Wait::Signaled);
        assert_eq!(second.wait(Some(1000)), Wait::Signaled);
    }

    #[test]
    fn a_post_with_no_open_handle_leaves_nothing_to_signal_later() {
        let name = unique("lost");
        post_named(&name);
        assert!(!signal_named(&name), "the event died with its only handle");
    }

    #[test]
    fn wait_any_refuses_an_empty_list_and_a_list_longer_than_max_wait() {
        assert_eq!(wait_any(&[]), None);
        let event = create(&unique("refused"), true).expect("the event is created");
        let too_many: Vec<Event> = vec![event; MAX_WAIT + 1];
        assert_eq!(wait_any(&too_many), None);
    }

    #[test]
    fn wait_any_returns_the_index_of_the_signalled_event_at_the_limit() {
        let names: Vec<String> = (0..MAX_WAIT)
            .map(|i| unique(&format!("limit-{i}")))
            .collect();
        let events: Vec<Event> = names
            .iter()
            .map(|name| create(name, true).expect("the event is created"))
            .collect();
        assert!(signal_named(&names[MAX_WAIT - 1]));
        assert_eq!(wait_any(&events), Some(MAX_WAIT - 1));
    }
}
