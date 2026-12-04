//! A low-level mouse hook on its own thread: the event source that replaces the pill driver's
//! 50 ms button polls (`config::pointer_events`).
//!
//! `WH_MOUSE_LL` calls the hook procedure on the thread that installed the hook, and only while
//! that thread pumps messages, so the hook lives on a dedicated thread whose whole life is
//! `GetMessageW`. The procedure does no work: it reads the button, the point and the injected flag
//! from the system's `MSLLHOOKSTRUCT`, hands a [`Press`] to the sink and calls the next hook, well
//! inside the system's hook time limit. A press the sink cannot take (the sink slot is being
//! replaced) is dropped, never waited for.
//!
//! The hook reads only the left and right button-down messages and the point; it never reads a
//! key, never records, and nothing it sees leaves the process.
//!
//! The pattern (thread id for `WM_QUIT`, hook and unhook on the pumping thread, one live hook per
//! process) is the one `rightkit-automation::input_watch` already ships.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, TryLockError};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_QUIT,
    WM_RBUTTONDOWN,
};

/// `HC_ACTION`: the hook procedure's `code` for an event to process.
const HC_ACTION: i32 = 0;

/// One button press, in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Press {
    /// The press was a right-button message; otherwise it was a left-button message.
    pub right: bool,
    pub x: i32,
    pub y: i32,
}

type Sink = Arc<dyn Fn(Press) + Send + Sync>;

/// The live hook's sink. The hook procedure has no context argument, so it reaches the sink here.
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
/// At most one hook of this module is live in the process.
static ACTIVE: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION && lparam.0 != 0 {
        let message = wparam.0 as u32;
        if message == WM_LBUTTONDOWN || message == WM_RBUTTONDOWN {
            // SAFETY: for a low-level mouse hook with `code == HC_ACTION`, `lparam` points to an
            // MSLLHOOKSTRUCT that lives for this call. An unaligned read cannot fault on alignment.
            let info = unsafe { std::ptr::read_unaligned(lparam.0 as *const MSLLHOOKSTRUCT) };
            let sink = match SINK.try_lock() {
                Ok(guard) => guard.clone(),
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().clone(),
                Err(TryLockError::WouldBlock) => None,
            };
            if let Some(sink) = sink {
                // A panic must not unwind out of an `extern "system"` function.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    sink(Press {
                        right: message == WM_RBUTTONDOWN,
                        x: info.pt.x,
                        y: info.pt.y,
                    })
                }));
            }
        }
    }
    // SAFETY: passes the arguments through unchanged, as the hook contract requires.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// The hook thread. Dropping it ends the message loop, removes the hook and joins the thread.
pub(crate) struct MouseHook {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl MouseHook {
    /// Start the hook with `sink` called on the hook thread for every button press. `None` when
    /// another hook of this module is live, the thread cannot start or the system refuses the hook;
    /// the caller keeps polling in that case.
    pub(crate) fn start(thread_name: String, sink: Sink) -> Option<MouseHook> {
        if ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return None;
        }
        *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink);
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                // SAFETY: the hook is installed and removed on this thread, which runs the message
                // loop a low-level hook needs; the procedure above is `extern "system"`.
                unsafe {
                    let thread_id = GetCurrentThreadId();
                    let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0);
                    let mut message = MSG::default();
                    // Creates this thread's message queue, so a `WM_QUIT` posted at once is not lost.
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                    let _ = tx.send(hook.is_ok().then_some(thread_id));
                    if hook.is_ok() {
                        // Ends on WM_QUIT (0) or an error (-1).
                        while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
                    }
                    if let Ok(hook) = hook {
                        let _ = UnhookWindowsHookEx(hook);
                    }
                }
            });
        let Ok(join) = spawned else {
            Self::release();
            return None;
        };
        // `SetWindowsHookExW` returns at once; the thread answers before it enters its loop. An
        // `Err` means the thread ended without answering (a panic): treat it as a refused hook.
        match rx.recv() {
            Ok(Some(thread_id)) => Some(MouseHook {
                thread_id,
                join: Some(join),
            }),
            _ => {
                let _ = join.join();
                Self::release();
                None
            }
        }
    }

    fn release() {
        *SINK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

impl Drop for MouseHook {
    fn drop(&mut self) {
        // Stop delivering first, so nothing reaches a queue that is closing.
        *SINK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // SAFETY: posts WM_QUIT to the hook thread's own queue, which ends its message loop.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        ACTIVE.store(false, Ordering::SeqCst);
    }
}
