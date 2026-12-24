//! Timers on a window of the calling thread: one-shot arming, an interval that is re-armed only
//! when it changes, and the paired 1 ms system timer period that frame timers need.

use crate::diag;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// Arms (or re-arms) timer `id` of `window`, which gets a `WM_TIMER` every `ms`; false when the
/// system refuses.
pub fn set(window: HWND, id: usize, ms: u32) -> bool {
    // SAFETY: SetTimer is given no callback and no pointers, only a window handle, a timer id and
    // an interval; a handle that has gone makes it return 0 and nothing else.
    unsafe { SetTimer(Some(window), id, ms, None) != 0 }
}

/// Stops timer `id` of `window`; one that is not armed is left alone.
pub fn kill(window: HWND, id: usize) {
    // SAFETY: KillTimer is given no pointers, only a window handle and a timer id; an id that is
    // not armed, or a handle that has gone, makes it return an error and nothing else.
    let killed = unsafe { KillTimer(Some(window), id) };
    drop(killed);
}

/// The interval one repeating timer is armed with.
#[derive(Default)]
pub struct Interval(AtomicU32);

impl Interval {
    pub const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// Arms timer `id` of `window` at `ms`, unless it already runs at `ms`. A refusal is reported
    /// to the error sink under `context`, leaves the next call to try again and returns false.
    pub fn arm(&self, window: HWND, id: usize, ms: u32, context: &str) -> bool {
        if self.0.swap(ms, Ordering::Relaxed) == ms {
            return true;
        }
        if !set(window, id, ms) {
            diag::last_error("SetTimer", context);
            self.0.store(0, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// Whether this process holds the 1 ms system timer period, so that every begin has one end.
#[derive(Default)]
pub struct FinePeriod(AtomicBool);

impl FinePeriod {
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Takes or gives back the period; asking for what is already so does nothing.
    pub fn set(&self, wanted: bool) {
        if self.0.swap(wanted, Ordering::Relaxed) == wanted {
            return;
        }
        if wanted {
            // SAFETY: the call takes only a period in milliseconds and no pointers; the flag
            // pairs every begin with one end.
            unsafe { timeBeginPeriod(1) };
        } else {
            // SAFETY: as above.
            unsafe { timeEndPeriod(1) };
        }
    }
}
