//! Turning the displays off from a shortcut, without any keep-awake: the computer's own power
//! policy stays in charge. [`DisplayOff`] is the rule: wait until every key is up, let input
//! settle, fire once, and cancel on a new key or a pointer move. [`turn_off`] is the platform
//! effect. On Windows, [`windows`] drives both from a global shortcut.

use std::time::{Duration, Instant};

/// The action's stable id in a host's shortcut list. It has no default shortcut.
pub const ACTION_ID: &str = "display.sleep";
/// How long input must stay quiet after the last key is released.
pub const SETTLE: Duration = Duration::from_millis(300);
/// How far the pointer may move on either axis while settling.
pub const POINTER_SLOP: i32 = 8;
/// A key still down this long after the request cancels it.
pub const RELEASE_LIMIT: Duration = Duration::from_secs(5);
/// How long the system has to report the displays off.
pub const OBSERVE_LIMIT: Duration = Duration::from_secs(5);

/// What became of a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The system accepted the request; the displays are not yet known to be off.
    Requested,
    ObservedOff,
    NotObserved,
    Woke,
    Cancelled(Cancel),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancel {
    KeyDown,
    PointerMoved,
    KeysHeld,
}

/// What the host does after a sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing is pending.
    Idle,
    /// Sample again shortly.
    Wait,
    /// Call [`turn_off`] now, then [`DisplayOff::fired`].
    Fire,
    Report(Outcome),
}

#[derive(Clone, Copy, Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Release {
        since: Instant,
    },
    Settle {
        since: Instant,
        pointer: (i32, i32),
    },
    Firing,
    Observe {
        since: Instant,
    },
    Off,
}

/// One display-off request at a time, on a clock the caller supplies.
#[derive(Debug)]
pub struct DisplayOff {
    observes: bool,
    phase: Phase,
}

impl DisplayOff {
    /// `observes` says whether the host reports the display state through
    /// [`observed`](Self::observed); without it a request ends at [`Outcome::Requested`].
    pub const fn new(observes: bool) -> Self {
        Self {
            observes,
            phase: Phase::Idle,
        }
    }

    /// Starts a request. False, changing nothing, while one is pending: a repeat of the shortcut.
    pub fn request(&mut self, now: Instant) -> bool {
        let free = matches!(self.phase, Phase::Idle | Phase::Off);
        if free {
            self.phase = Phase::Release { since: now };
        }
        free
    }

    /// Feeds the current input: whether any keyboard key is down, and where the pointer is.
    pub fn sample(&mut self, now: Instant, key_down: bool, pointer: (i32, i32)) -> Step {
        match self.phase {
            Phase::Idle | Phase::Off => Step::Idle,
            Phase::Release { since } if key_down => {
                if now.duration_since(since) < RELEASE_LIMIT {
                    Step::Wait
                } else {
                    self.cancel(Cancel::KeysHeld)
                }
            }
            Phase::Release { .. } => {
                self.phase = Phase::Settle {
                    since: now,
                    pointer,
                };
                Step::Wait
            }
            Phase::Settle { .. } if key_down => self.cancel(Cancel::KeyDown),
            Phase::Settle { pointer: from, .. }
                if (pointer.0 - from.0).abs() > POINTER_SLOP
                    || (pointer.1 - from.1).abs() > POINTER_SLOP =>
            {
                self.cancel(Cancel::PointerMoved)
            }
            Phase::Settle { since, .. } if now.duration_since(since) >= SETTLE => {
                self.phase = Phase::Firing;
                Step::Fire
            }
            Phase::Settle { .. } | Phase::Firing => Step::Wait,
            Phase::Observe { since } if now.duration_since(since) >= OBSERVE_LIMIT => {
                self.phase = Phase::Idle;
                Step::Report(Outcome::NotObserved)
            }
            Phase::Observe { .. } => Step::Wait,
        }
    }

    /// The answer of [`turn_off`] after [`Step::Fire`].
    pub fn fired(&mut self, now: Instant, result: Result<(), String>) -> Outcome {
        match result {
            Ok(()) => {
                self.phase = if self.observes {
                    Phase::Observe { since: now }
                } else {
                    Phase::Idle
                };
                Outcome::Requested
            }
            Err(error) => {
                self.phase = Phase::Idle;
                Outcome::Failed(error)
            }
        }
    }

    /// The system's own report that the displays went off or came on.
    pub fn observed(&mut self, off: bool) -> Option<Outcome> {
        match (self.phase, off) {
            (Phase::Observe { .. }, true) => {
                self.phase = Phase::Off;
                Some(Outcome::ObservedOff)
            }
            (Phase::Off, false) => {
                self.phase = Phase::Idle;
                Some(Outcome::Woke)
            }
            _ => None,
        }
    }

    fn cancel(&mut self, why: Cancel) -> Step {
        self.phase = Phase::Idle;
        Step::Report(Outcome::Cancelled(why))
    }
}

/// Asks the system to turn the displays off. `window` is used on Windows only: a window of the
/// calling application whose procedure passes `WM_SYSCOMMAND` on to the default one.
#[cfg(windows)]
pub fn turn_off(window: isize) -> Result<(), String> {
    use ::windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use ::windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND};
    if window == 0 {
        return Err("no window to post to".to_string());
    }
    // SAFETY: posting passes values only; a stale handle is refused with an error.
    unsafe {
        PostMessageW(
            Some(HWND(window as *mut core::ffi::c_void)),
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER as usize),
            LPARAM(2),
        )
    }
    .map_err(|error| error.to_string())
}

/// Asks the system to turn the displays off.
#[cfg(target_os = "macos")]
pub fn turn_off(_window: isize) -> Result<(), String> {
    let mut command = std::process::Command::new("/usr/bin/pmset");
    command.arg("displaysleepnow");
    rightkit_child_process::run_or_stderr(&mut command).map(|_| ())
}

/// Not supported on this system.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn turn_off(_window: isize) -> Result<(), String> {
    Err("unsupported".to_string())
}

#[cfg(windows)]
pub mod windows {
    //! The global shortcut of [`ACTION_ID`](super::ACTION_ID) and the input polling behind it.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    use ::windows::Win32::Foundation::POINT;
    use ::windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use ::windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    use rightkit_hotkeys::windows::GlobalHotkeys;
    use rightkit_hotkeys::{Chord, portable};
    use rightkit_power::Power;

    use super::{DisplayOff, Outcome, Step, turn_off};

    const POLL: Duration = Duration::from_millis(20);

    /// What the application supplies.
    #[derive(Clone, Copy)]
    pub struct Host {
        /// The window the request is posted to; 0 when there is none.
        pub window: fn() -> isize,
        pub report: fn(&Outcome),
    }

    static STATE: Mutex<DisplayOff> = Mutex::new(DisplayOff::new(true));
    static POWER: OnceLock<Power> = OnceLock::new();
    static REPORT: OnceLock<fn(&Outcome)> = OnceLock::new();
    static REFUSED: AtomicBool = AtomicBool::new(false);
    static HELD: Mutex<Option<(GlobalHotkeys, Option<Chord>)>> = Mutex::new(None);

    fn state() -> std::sync::MutexGuard<'static, DisplayOff> {
        STATE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds the shortcut chosen for [`ACTION_ID`](super::ACTION_ID) in the host's `id=shortcut`
    /// list; none is held until one is chosen. Call again when the list changes.
    pub fn set_shortcut(chosen: &[String], host: Host) -> Result<(), String> {
        let wanted = portable::chosen(chosen, super::ACTION_ID).and_then(portable::parse);
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if wanted.is_none() {
            REFUSED.store(false, Ordering::Relaxed);
        }
        if held.is_none() {
            if wanted.is_none() {
                return Ok(());
            }
            *held = Some((GlobalHotkeys::new(move |_| request(host))?, None));
        }
        let Some((kit, current)) = held.as_mut() else {
            return Ok(());
        };
        if *current == wanted {
            return Ok(());
        }
        if let Some(old) = current.take() {
            let _ = kit.unregister(&old);
        }
        if let Some(chord) = wanted {
            let registered = kit.register(&chord);
            REFUSED.store(registered.is_err(), Ordering::Relaxed);
            registered.map_err(|error| error.message())?;
            *current = Some(chord);
        }
        Ok(())
    }

    /// Whether the chosen shortcut could not be registered.
    pub fn refused() -> bool {
        REFUSED.load(Ordering::Relaxed)
    }

    /// Follows the console display state, so a request ends off, not observed, or later woke.
    fn watch(report: fn(&Outcome)) {
        let _ = REPORT.set(report);
        POWER.get_or_init(|| Power::spawn(display_changed));
    }

    fn display_changed() {
        let (Some(power), Some(report)) = (POWER.get(), REPORT.get()) else {
            return;
        };
        let outcome = state().observed(power.conditions().display_off);
        if let Some(outcome) = outcome {
            report(&outcome);
        }
    }

    /// Turns the displays off once every key is up and input has settled. A repeat while one is
    /// pending does nothing.
    pub fn request(host: Host) {
        watch(host.report);
        if !state().request(Instant::now()) {
            return;
        }
        std::thread::spawn(move || {
            loop {
                let step = state().sample(Instant::now(), key_down(), pointer());
                match step {
                    Step::Wait => std::thread::sleep(POLL),
                    Step::Idle => return,
                    Step::Report(outcome) => return (host.report)(&outcome),
                    Step::Fire => {
                        let result = turn_off((host.window)());
                        let outcome = state().fired(Instant::now(), result);
                        (host.report)(&outcome);
                    }
                }
            }
        });
    }

    fn key_down() -> bool {
        // Virtual keys below 8 are mouse buttons.
        // SAFETY: reads the state of one virtual key; no pointers.
        (8..=254).any(|key| unsafe { GetAsyncKeyState(key) } < 0)
    }

    fn pointer() -> (i32, i32) {
        let mut point = POINT::default();
        // SAFETY: `point` outlives the call that fills it.
        let _ = unsafe { GetCursorPos(&mut point) };
        (point.x, point.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn it_fires_once_after_the_keys_are_up_and_input_settled() {
        let start = Instant::now();
        let mut off = DisplayOff::new(true);
        assert!(off.request(start));
        assert_eq!(off.sample(at(start, 900), true, (0, 0)), Step::Wait);
        assert!(!off.request(at(start, 910)));
        assert_eq!(off.sample(at(start, 1000), false, (0, 0)), Step::Wait);
        assert_eq!(off.sample(at(start, 1299), false, (8, -8)), Step::Wait);
        assert_eq!(off.sample(at(start, 1300), false, (8, -8)), Step::Fire);
        assert_eq!(off.sample(at(start, 1320), false, (8, -8)), Step::Wait);
        assert_eq!(off.fired(at(start, 1330), Ok(())), Outcome::Requested);
        assert_eq!(off.observed(true), Some(Outcome::ObservedOff));
        assert_eq!(off.observed(false), Some(Outcome::Woke));
    }

    #[test]
    fn a_new_key_a_moved_pointer_or_a_stuck_key_cancels() {
        let start = Instant::now();
        let mut off = DisplayOff::new(false);
        let mut settling = |key, pointer| {
            assert!(off.request(start));
            off.sample(start, false, (0, 0));
            off.sample(at(start, 100), key, pointer)
        };
        let cancelled = |why| Step::Report(Outcome::Cancelled(why));
        assert_eq!(settling(true, (0, 0)), cancelled(Cancel::KeyDown));
        assert_eq!(settling(false, (0, 9)), cancelled(Cancel::PointerMoved));
        assert!(off.request(start));
        assert_eq!(
            off.sample(start + RELEASE_LIMIT, true, (0, 0)),
            cancelled(Cancel::KeysHeld)
        );
    }

    #[test]
    fn an_accepted_request_that_is_never_seen_is_not_observed() {
        let start = Instant::now();
        let mut off = DisplayOff::new(true);
        off.request(start);
        off.sample(start, false, (0, 0));
        off.sample(start + SETTLE, false, (0, 0));
        off.fired(start + SETTLE, Ok(()));
        assert_eq!(
            off.sample(start + SETTLE + OBSERVE_LIMIT, false, (0, 0)),
            Step::Report(Outcome::NotObserved)
        );
    }
}
