//! Keeping repeated diagnostics quiet, and measuring what stalls the window thread.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// At most `per_minute` passes in each minute-long window that starts with a pass.
pub fn within_budget(gate: &Mutex<(Option<Instant>, u32)>, per_minute: u32) -> bool {
    let mut gate = gate.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    match gate.0 {
        Some(start) if now.duration_since(start) < Duration::from_secs(60) => {
            if gate.1 >= per_minute {
                return false;
            }
            gate.1 += 1;
        }
        _ => *gate = (Some(now), 1),
    }
    true
}

/// One entry per `(subject, reason)`: the first is let through, repeats within `every` are held
/// and counted, and the next one let through carries that count.
pub struct RepeatGate {
    every: Duration,
    seen: Mutex<Vec<(isize, &'static str, Instant, u32)>>,
}

impl RepeatGate {
    pub const fn new(every: Duration) -> Self {
        Self {
            every,
            seen: Mutex::new(Vec::new()),
        }
    }

    pub fn due(&self, subject: isize, reason: &'static str) -> Option<u32> {
        self.due_at(subject, reason, Instant::now())
    }

    fn due_at(&self, subject: isize, reason: &'static str, now: Instant) -> Option<u32> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        match seen
            .iter_mut()
            .find(|(k, r, _, _)| *k == subject && *r == reason)
        {
            Some(entry) if now.duration_since(entry.2) < self.every => {
                entry.3 = entry.3.saturating_add(1);
                None
            }
            Some(entry) => {
                let held = entry.3;
                entry.2 = now;
                entry.3 = 0;
                Some(held)
            }
            None => {
                seen.push((subject, reason, now, 0));
                Some(0)
            }
        }
    }
}

/// Where a [`StallWatch`] writes: level, event name and fields.
pub type Log = fn(&str, &str, &[(&str, &str)]);

/// The event names a [`StallWatch`] logs under.
pub struct StallEvents {
    /// A refresh of the panels that took too long, with its slowest step.
    pub pass: &'static str,
    /// A card frame that took too long.
    pub frame: &'static str,
    /// A window message that took too long.
    pub message: &'static str,
    /// How long a hovered card took to come up.
    pub hover_open: &'static str,
}

type Budget = Mutex<(Option<Instant>, u32)>;
type Step = (&'static str, isize, Duration);

const NO_STEP: Step = ("none", 0, Duration::ZERO);
const WM_TIMER: u32 = 0x0113;

/// Measures the window thread's slow passes, frames and messages and how long a hovered card
/// takes, each logged only so often.
pub struct StallWatch {
    events: StallEvents,
    limit_ms: u128,
    frame_ms: u128,
    log: Log,
    slowest: Mutex<Step>,
    passes: Budget,
    frames: Budget,
    messages: Budget,
    opens: Budget,
    hover_began: Mutex<Option<Instant>>,
    queued_ms: AtomicU32,
    build_ms: AtomicU32,
}

impl StallWatch {
    /// A pass or message is slow from `limit_ms`, a card frame from `frame_ms`.
    pub const fn new(events: StallEvents, limit_ms: u128, frame_ms: u128, log: Log) -> Self {
        Self {
            events,
            limit_ms,
            frame_ms,
            log,
            slowest: Mutex::new(NO_STEP),
            passes: Mutex::new((None, 0)),
            frames: Mutex::new((None, 0)),
            messages: Mutex::new((None, 0)),
            opens: Mutex::new((None, 0)),
            hover_began: Mutex::new(None),
            queued_ms: AtomicU32::new(0),
            build_ms: AtomicU32::new(0),
        }
    }

    /// Runs `work` and keeps it when it is the slowest step so far.
    pub fn timed<T>(&self, step: &'static str, panel: isize, work: impl FnOnce() -> T) -> T {
        let began = Instant::now();
        let done = work();
        let took = began.elapsed();
        let mut slowest = self.slowest.lock().unwrap_or_else(PoisonError::into_inner);
        if took > slowest.2 {
            *slowest = (step, panel, took);
        }
        done
    }

    fn take_slowest(&self) -> Step {
        std::mem::replace(
            &mut *self.slowest.lock().unwrap_or_else(PoisonError::into_inner),
            NO_STEP,
        )
    }

    /// A pass starts: forget the steps before it.
    pub fn pass_started(&self) {
        self.take_slowest();
    }

    /// A pass took `total`; `monitor` names the panel of its slowest step.
    pub fn pass_done(&self, total: Duration, monitor: impl FnOnce(isize) -> Option<String>) {
        let (step, panel, took) = self.take_slowest();
        if total.as_millis() < self.limit_ms || !within_budget(&self.passes, 12) {
            return;
        }
        let monitor = monitor(panel).unwrap_or_else(|| "-".to_string());
        (self.log)(
            "warn",
            self.events.pass,
            &[
                ("panels_ms", &total.as_millis().to_string()),
                ("step", step),
                ("step_ms", &took.as_millis().to_string()),
                ("monitor", &monitor),
            ],
        );
    }

    /// A card frame was drawn: `glided` or still swelling by `slide` and `open`.
    pub fn frame_drawn(&self, drawn_ms: u128, total_ms: u128, glided: bool, slide: f32, open: f32) {
        if total_ms < self.frame_ms || !within_budget(&self.frames, 1) {
            return;
        }
        let kind = if glided {
            "glide"
        } else if slide < 0.999 || open < 0.999 {
            "swell"
        } else {
            "still"
        };
        (self.log)(
            "warn",
            self.events.frame,
            &[
                ("kind", kind),
                ("draw_ms", &drawn_ms.to_string()),
                ("total_ms", &total_ms.to_string()),
            ],
        );
    }

    /// The window procedure of `window` has handled `message`, which it began at `began`.
    pub fn message_done(&self, window: &str, message: u32, wparam: usize, began: Instant) {
        let took = began.elapsed().as_millis();
        if took < self.limit_ms || !within_budget(&self.messages, 12) {
            return;
        }
        let timer = if message == WM_TIMER {
            wparam.to_string()
        } else {
            String::from("-")
        };
        (self.log)(
            "warn",
            self.events.message,
            &[
                ("window", window),
                ("msg", &format!("0x{message:X}")),
                ("timer", &timer),
                ("ms", &took.to_string()),
                (
                    "queued_ms",
                    &self.queued_ms.load(Ordering::Relaxed).to_string(),
                ),
            ],
        );
    }

    /// The pointer message being handled: how long it waited in the queue is kept.
    #[cfg(windows)]
    pub fn pointer_moved(&self) {
        use windows::Win32::System::SystemInformation::GetTickCount;
        use windows::Win32::UI::WindowsAndMessaging::GetMessageTime;
        // SAFETY: both calls only read the clock and the current message's time stamp.
        let (sent, now) = unsafe { (GetMessageTime() as u32, GetTickCount()) };
        self.queued_ms
            .store(now.wrapping_sub(sent), Ordering::Relaxed);
    }

    /// That pointer message began a hover: the wait for its card counts from when it was sent.
    pub fn hover_started(&self) {
        let queued = self.queued_ms.load(Ordering::Relaxed);
        let back = Duration::from_millis(u64::from(queued.min(5_000)));
        let began = Instant::now()
            .checked_sub(back)
            .unwrap_or_else(Instant::now);
        *self
            .hover_began
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(began);
    }

    /// The card's content took `took` to build.
    pub fn built(&self, took: Duration) {
        self.build_ms.store(
            took.as_millis().min(u128::from(u32::MAX)) as u32,
            Ordering::Relaxed,
        );
    }

    /// A card is up; `hovered` when the pointer newly asked for it.
    pub fn card_opened(&self, hovered: bool, cell: usize, drawn_ms: u128, shown_ms: u128) {
        let began = self
            .hover_began
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(began) = began.filter(|b| hovered && b.elapsed() < Duration::from_secs(10)) else {
            return;
        };
        if !within_budget(&self.opens, 20) {
            return;
        }
        (self.log)(
            "info",
            self.events.hover_open,
            &[
                ("cell", &cell.to_string()),
                ("ms", &began.elapsed().as_millis().to_string()),
                (
                    "queued_ms",
                    &self.queued_ms.load(Ordering::Relaxed).to_string(),
                ),
                (
                    "panel_ms",
                    &self.build_ms.load(Ordering::Relaxed).to_string(),
                ),
                ("draw_ms", &drawn_ms.to_string()),
                ("shown_ms", &shown_ms.to_string()),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeat_is_held_and_counted_until_the_interval_passes() {
        let gate = RepeatGate::new(Duration::from_secs(10));
        let start = Instant::now();
        assert_eq!(gate.due_at(1, "covered", start), Some(0));
        assert_eq!(
            gate.due_at(1, "covered", start + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            gate.due_at(1, "cloaked", start + Duration::from_secs(1)),
            Some(0)
        );
        assert_eq!(
            gate.due_at(1, "covered", start + Duration::from_secs(11)),
            Some(1)
        );
    }

    #[test]
    fn the_budget_runs_out_within_a_minute() {
        let gate = Mutex::new((None, 0));
        assert!(within_budget(&gate, 2));
        assert!(within_budget(&gate, 2));
        assert!(!within_budget(&gate, 2));
    }
}
