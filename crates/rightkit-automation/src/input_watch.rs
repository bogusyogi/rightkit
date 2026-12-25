//! Detecting the owner's own keyboard and mouse use (AG-12, RK-13).
//!
//! An agent that takes the foreground must stop the moment the owner touches the keyboard or the mouse.
//! [`InputWatch`] is a count that rises with every keyboard or mouse event the owner's hardware made and
//! that the agent's own synthetic events do not raise, where the OS can tell them apart:
//!
//! * macOS: the HID system state counters (`CGEventSourceCounterForEventType`). Events the agent posts to
//!   one process (`CGEventPostToPid`) never reach them. Events posted at the HID tap (the foreground tier)
//!   do, so [`InputWatch::counts_own_events`] is true there and [`OwnerInput`] re-bases after each of the
//!   agent's own events instead of reading them as the owner's.
//! * Windows: a low-level keyboard and mouse hook on a dedicated thread that counts an event only when its
//!   `injected` flag (`LLKHF_INJECTED`, `LLMHF_INJECTED`) is clear. The hook reads one flags word per event
//!   and counts it; it never reads or keeps a key code, a position or a character.
//! * Anywhere else: [`InputWatch::count`] is `None`, which means unknown, never "no input".
//!
//! Off unless the caller turns it on with `Automation::set_input_watch`. Whether an agent may watch
//! the owner's input at all, and whether a low-level hook is acceptable on Windows, is a decision for
//! the owner; this module only provides the mechanism.

use std::cell::Cell;
use std::sync::Arc;

/// A count of the owner's own input events.
pub trait InputWatch: Send + Sync {
    /// Events the owner's own keyboard and mouse have produced since the watch began, or `None` when
    /// this platform or this watch cannot tell. The value only means something compared with an earlier
    /// reading from the same watch.
    fn count(&self) -> Option<u64>;

    /// True when the agent's own foreground events also raise [`InputWatch::count`] (macOS), so a
    /// caller must re-base the count after sending one.
    fn counts_own_events(&self) -> bool {
        false
    }
}

/// One act's view of the owner's input: the count when the act began, and whether the owner used the
/// keyboard or mouse since.
pub struct OwnerInput {
    watch: Option<Arc<dyn InputWatch>>,
    base: Cell<Option<u64>>,
}

impl OwnerInput {
    /// Take the starting count. With no watch, [`OwnerInput::used`] is always false.
    pub fn begin(watch: Option<Arc<dyn InputWatch>>) -> Self {
        let base = watch.as_ref().and_then(|w| w.count());
        Self {
            watch,
            base: Cell::new(base),
        }
    }

    /// True when the count rose since the act began (or since the last [`OwnerInput::own_event_sent`]).
    /// An unknown count is not claimed to be input.
    pub fn used(&self) -> bool {
        match (self.base.get(), self.watch.as_ref().and_then(|w| w.count())) {
            (Some(before), Some(now)) => now != before,
            _ => false,
        }
    }

    /// The agent sent an event of its own: where such events raise the count, take the count again so
    /// they are not read as the owner's.
    pub fn own_event_sent(&self) {
        if let Some(watch) = &self.watch {
            if watch.counts_own_events() {
                self.base.set(watch.count());
            }
        }
    }
}

/// The system's watch: see the module notes. At most one is live per process on Windows (the hooks are
/// process-wide); a second `start` while one lives reports unknown, and so does one made while the
/// thread of an earlier watch that started too late, or could not be told to stop, is still running.
pub struct SystemInputWatch {
    live: bool,
    #[cfg(windows)]
    hook: Option<Hook>,
}

impl SystemInputWatch {
    pub fn start() -> Self {
        #[cfg(windows)]
        {
            let hook = windows_hook::start();
            Self {
                live: hook.is_some(),
                hook,
            }
        }
        #[cfg(not(windows))]
        {
            Self {
                live: cfg!(target_os = "macos"),
            }
        }
    }
}

impl InputWatch for SystemInputWatch {
    fn count(&self) -> Option<u64> {
        if !self.live {
            return None;
        }
        #[cfg(target_os = "macos")]
        {
            Some(mac::counter())
        }
        #[cfg(windows)]
        {
            self.hook.as_ref().map(|_| windows_hook::owner_events())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            None
        }
    }

    fn counts_own_events(&self) -> bool {
        cfg!(target_os = "macos")
    }
}

#[cfg(target_os = "macos")]
mod mac {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        /// `state`: CGEventSourceStateID (int32). `event_type`: CGEventType (uint32).
        fn CGEventSourceCounterForEventType(state: i32, event_type: u32) -> u32;
    }

    /// kCGEventSourceStateHIDSystemState.
    const HID_SYSTEM_STATE: i32 = 1;
    /// Mouse buttons down and up, moves and drags, scroll, key down and up, modifier changes.
    const TYPES: [u32; 13] = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26];

    /// The sum of the HID system state counters of the owner's input event types.
    pub fn counter() -> u64 {
        TYPES
            .iter()
            .map(|t| {
                // SAFETY: a counter query with plain integers; no pointers, nothing is read or posted.
                u64::from(unsafe { CGEventSourceCounterForEventType(HID_SYSTEM_STATE, *t) })
            })
            .sum()
    }
}

/// Waits for the hook thread to report its thread id. A thread that refused is joined. A late one
/// is not: nobody holds its id to post `WM_QUIT`, so a join could block for good. Dropping `ready`
/// fails its rendezvous send, and it unhooks and exits.
#[cfg(any(windows, test))]
fn await_hook(
    ready: std::sync::mpsc::Receiver<Option<u32>>,
    join: std::thread::JoinHandle<()>,
    wait: std::time::Duration,
) -> Option<(u32, std::thread::JoinHandle<()>)> {
    use std::sync::mpsc::RecvTimeoutError;
    match ready.recv_timeout(wait) {
        Ok(Some(thread_id)) => Some((thread_id, join)),
        Ok(None) | Err(RecvTimeoutError::Disconnected) => {
            let _ = join.join();
            None
        }
        Err(RecvTimeoutError::Timeout) => None,
    }
}

/// The right to run the one hook thread. It is owned by that thread, so it is free again only when
/// the thread has ended (by return or by panic), or when the thread could not be spawned.
#[cfg(any(windows, test))]
struct Permit(&'static std::sync::atomic::AtomicBool);

#[cfg(any(windows, test))]
impl Permit {
    fn take(active: &'static std::sync::atomic::AtomicBool) -> Option<Self> {
        use std::sync::atomic::Ordering;
        active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(active))
    }
}

#[cfg(any(windows, test))]
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A running hook thread. Dropping it asks the thread to stop and, if the request was accepted,
/// joins it.
#[cfg(any(windows, test))]
struct Hook {
    thread_id: u32,
    /// Posts the stop message to the thread; false when it was not accepted.
    stop: fn(u32) -> bool,
    join: Option<std::thread::JoinHandle<()>>,
}

#[cfg(any(windows, test))]
impl Drop for Hook {
    fn drop(&mut self) {
        let accepted = (self.stop)(self.thread_id);
        if let Some(join) = self.join.take() {
            // A thread that was not told to stop may never end: it is left running and keeps
            // its permit, so no second hook starts beside it.
            if accepted {
                let _ = join.join();
            }
        }
    }
}

/// Runs `work` on the one hook thread and waits up to `wait` for it to report. `work` installs the
/// hooks, sends its thread id (`None` when refused), pumps until told to stop and removes the hooks.
/// `None` when the permit is taken, the thread cannot start, refuses or reports too late.
#[cfg(any(windows, test))]
fn start_hook(
    active: &'static std::sync::atomic::AtomicBool,
    wait: std::time::Duration,
    stop: fn(u32) -> bool,
    work: impl FnOnce(std::sync::mpsc::SyncSender<Option<u32>>) + Send + 'static,
) -> Option<Hook> {
    let permit = Permit::take(active)?;
    // Rendezvous: the send fails once the caller has stopped waiting.
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(0);
    let join = std::thread::Builder::new()
        .name("rightkit-input-watch".into())
        .spawn(move || {
            let _permit = permit;
            work(ready_tx);
        })
        .ok()?;
    let (thread_id, join) = await_hook(ready_rx, join, wait)?;
    Some(Hook {
        thread_id,
        stop,
        join: Some(join),
    })
}

#[cfg(windows)]
mod windows_hook {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT, WM_USER,
    };

    /// `HC_ACTION`: the hook procedure's `code` for an event to process.
    const HC_ACTION: i32 = 0;
    /// `LLKHF_INJECTED` in `KBDLLHOOKSTRUCT::flags`.
    const KEY_INJECTED: u32 = 0x10;
    /// `LLMHF_INJECTED` in `MSLLHOOKSTRUCT::flags`.
    const MOUSE_INJECTED: u32 = 0x01;
    /// Index of the `flags` word as a `u32`: `KBDLLHOOKSTRUCT { vkCode, scanCode, flags, .. }`.
    const KEY_FLAGS_INDEX: usize = 2;
    /// Index of the `flags` word as a `u32`: `MSLLHOOKSTRUCT { pt (two i32), mouseData, flags, .. }`.
    const MOUSE_FLAGS_INDEX: usize = 3;

    static OWNER_EVENTS: AtomicU64 = AtomicU64::new(0);
    static ACTIVE: AtomicBool = AtomicBool::new(false);

    pub fn owner_events() -> u64 {
        OWNER_EVENTS.load(Ordering::Relaxed)
    }

    /// Counts the event when its injected bit is clear. Only the flags word is read.
    fn count_if_owner(lparam: LPARAM, index: usize, injected: u32) {
        if lparam.0 == 0 {
            return;
        }
        // SAFETY: for a low-level hook with `code == HC_ACTION`, `lparam` points to a
        // KBDLLHOOKSTRUCT or MSLLHOOKSTRUCT that lives for the call; both start with 32-bit words and
        // the indexed word is inside the struct. An unaligned read cannot fault on alignment.
        let flags = unsafe { std::ptr::read_unaligned((lparam.0 as *const u32).add(index)) };
        if flags & injected == 0 {
            OWNER_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
    }

    unsafe extern "system" fn on_keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION {
            count_if_owner(lparam, KEY_FLAGS_INDEX, KEY_INJECTED);
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION {
            count_if_owner(lparam, MOUSE_FLAGS_INDEX, MOUSE_INJECTED);
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// `None` when another hook of this module is live or its thread has not ended yet, the thread
    /// cannot start or reports too late, or a hook is refused.
    pub(super) fn start() -> Option<super::Hook> {
        super::start_hook(&ACTIVE, Duration::from_secs(2), post_quit, |ready| {
            // SAFETY: both hooks are installed and removed on this thread, which runs the message
            // loop low-level hooks need; the procedures above are `extern "system"`. `message` is
            // a live local for each call that writes to it.
            unsafe {
                let thread_id = GetCurrentThreadId();
                let mut message = MSG::default();
                // Creates this thread's message queue before its id is reported, so a stop posted
                // straight after `start` returns has a queue to land in.
                let _ = PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE);
                let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_keyboard), None, 0);
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0);
                let both = keyboard.is_ok() && mouse.is_ok();
                let awaited = ready.send(both.then_some(thread_id)).is_ok();
                if both && awaited {
                    while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
                }
                if let Ok(hook) = keyboard {
                    let _ = UnhookWindowsHookEx(hook);
                }
                if let Ok(hook) = mouse {
                    let _ = UnhookWindowsHookEx(hook);
                }
            }
        })
    }

    /// Posts `WM_QUIT`, which ends the hook thread's message loop. False when it was not accepted.
    fn post_quit(thread_id: u32) -> bool {
        // SAFETY: plain integers, no pointers. The caller still holds the thread's handle, so the
        // id cannot have been reused for another thread.
        unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
    }
}

#[cfg(test)]
mod await_hook_tests {
    use super::await_hook;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_hook_thread_that_never_reports_in_time_is_not_joined() {
        let (ready_tx, ready_rx) = mpsc::sync_channel(0);
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (late_tx, late_rx) = mpsc::channel();
        // Stands for a hook thread that stays busy past the wait, then reports.
        let hook_thread = std::thread::spawn(move || {
            let _ = release_rx.recv();
            let _ = late_tx.send(ready_tx.send(Some(1)).is_err());
        });
        // The wait runs on its own thread: a join of the busy thread never returns, and that has
        // to fail here rather than hang the suite.
        let (returned_tx, returned_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let refused = await_hook(ready_rx, hook_thread, Duration::from_millis(20)).is_none();
            let _ = returned_tx.send(refused);
        });
        assert_eq!(returned_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        let _ = release_tx.send(());
        assert_eq!(late_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    }
}

/// The hook lifecycle with a stand-in for the hook thread's work; no hook is installed.
#[cfg(test)]
mod hook_lifecycle_tests {
    use super::{start_hook, Hook};
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender};
    use std::time::Duration;

    const BOUND: Duration = Duration::from_secs(5);

    thread_local! {
        /// Dropped when its thread exits, which is after the thread has released its permit.
        static AT_EXIT: RefCell<Option<Sender<()>>> = const { RefCell::new(None) };
    }

    /// Runs `call` on its own thread, so that a call that blocks fails the test.
    fn bounded<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(call());
        });
        rx.recv_timeout(BOUND).expect("the call blocked")
    }

    fn reports_at_once(ready: SyncSender<Option<u32>>) {
        let _ = ready.send(Some(2));
    }

    fn start_now(active: &'static AtomicBool) -> Option<Hook> {
        bounded(move || start_hook(active, BOUND, |_| true, reports_at_once))
    }

    #[test]
    fn a_late_hook_thread_keeps_the_permit_until_it_ends() {
        static ACTIVE: AtomicBool = AtomicBool::new(false);
        let (report_tx, report_rx) = mpsc::channel::<()>();
        let (refused_tx, refused_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel::<()>();
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        let late = bounded(move || {
            start_hook(
                &ACTIVE,
                Duration::from_millis(20),
                |_| true,
                move |ready| {
                    AT_EXIT.set(Some(ended_tx));
                    let _ = report_rx.recv();
                    let _ = refused_tx.send(ready.send(Some(1)).is_err());
                    // Stands for removing the hooks.
                    let _ = finish_rx.recv();
                },
            )
        });
        assert!(late.is_none());
        assert!(start_now(&ACTIVE).is_none(), "still installing");
        let _ = report_tx.send(());
        assert_eq!(refused_rx.recv_timeout(BOUND), Ok(true));
        assert!(start_now(&ACTIVE).is_none(), "still removing");
        let _ = finish_tx.send(());
        assert_eq!(
            ended_rx.recv_timeout(BOUND),
            Err(RecvTimeoutError::Disconnected)
        );
        assert!(start_now(&ACTIVE).is_some());
    }

    #[test]
    fn a_refused_stop_message_neither_blocks_nor_frees_the_permit() {
        static ACTIVE: AtomicBool = AtomicBool::new(false);
        let (quit_tx, quit_rx) = mpsc::channel::<()>();
        let (ended_tx, ended_rx) = mpsc::channel::<()>();
        let hook = bounded(move || {
            start_hook(
                &ACTIVE,
                BOUND,
                |_| false,
                move |ready| {
                    AT_EXIT.set(Some(ended_tx));
                    let _ = ready.send(Some(1));
                    // Stands for the message loop.
                    let _ = quit_rx.recv();
                },
            )
        });
        let hook = hook.expect("the stand-in reported");
        bounded(move || drop(hook));
        assert!(start_now(&ACTIVE).is_none(), "the thread still runs");
        let _ = quit_tx.send(());
        assert_eq!(
            ended_rx.recv_timeout(BOUND),
            Err(RecvTimeoutError::Disconnected)
        );
        assert!(start_now(&ACTIVE).is_some());
    }
}
