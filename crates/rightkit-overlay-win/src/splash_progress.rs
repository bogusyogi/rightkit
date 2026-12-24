//! The moving parts of a splash card's state: a looping step loader and its transition clock, a
//! status message picked by how long the app has waited, and the once-a-second change check.
//! Stages, step count and timing are the app's.

use std::time::{Duration, Instant};

/// `stages` are `(seconds waited, message)` in ascending order. `C` is whatever clock text the
/// card shows; [`Self::second`] reports when it or the message changed.
#[derive(Clone, Debug)]
pub struct SplashProgress<C> {
    started: Instant,
    step: usize,
    prev_step: usize,
    step_changed: Instant,
    steps: usize,
    transition: Duration,
    stages: &'static [(u64, &'static str)],
    shown_message: &'static str,
    clock: C,
}

/// The message of the last stage whose time has come, the first one before that.
fn stage_message(stages: &[(u64, &'static str)], waited_secs: u64) -> &'static str {
    stages
        .iter()
        .rev()
        .find(|(at, _)| waited_secs >= *at)
        .or_else(|| stages.first())
        .map_or("", |(_, message)| *message)
}

impl<C: Clone + PartialEq> SplashProgress<C> {
    pub fn new(
        stages: &'static [(u64, &'static str)],
        steps: usize,
        transition_ms: u32,
        clock: C,
    ) -> Self {
        let now = Instant::now();
        Self {
            started: now,
            step: 0,
            prev_step: 0,
            step_changed: now,
            steps: steps.max(1),
            transition: Duration::from_millis(u64::from(transition_ms)),
            stages,
            shown_message: stage_message(stages, 0),
            clock,
        }
    }

    pub fn waited_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    pub fn message(&self) -> &'static str {
        stage_message(self.stages, self.waited_secs())
    }

    pub fn step_index(&self) -> usize {
        self.step
    }

    pub fn prev_step(&self) -> usize {
        self.prev_step
    }

    /// Progress of the current step's transition, `0.0..=1.0`, before any easing.
    pub fn step_progress(&self) -> f32 {
        (self.step_changed.elapsed().as_secs_f32() / self.transition.as_secs_f32()).clamp(0.0, 1.0)
    }

    pub fn clock(&self) -> &C {
        &self.clock
    }

    /// Moves the loader on one step.
    pub fn advance(&mut self) {
        self.prev_step = self.step;
        self.step = (self.step + 1) % self.steps;
        self.step_changed = Instant::now();
    }

    /// Takes the new clock and message; `true` when either differs from what was shown.
    pub fn second(&mut self, clock: C) -> bool {
        let message = self.message();
        let changed = clock != self.clock || message != self.shown_message;
        self.clock = clock;
        self.shown_message = message;
        changed
    }
}

/// A 12-hour time (`9:05 PM`) and a month/day/year date, as a taskbar clock shows them. `hour` is
/// `0..=23`; `am` and `pm` are the host's markers.
pub fn taskbar_clock(
    hour: u32,
    minute: u32,
    month: u32,
    day: u32,
    year: i32,
    am: &str,
    pm: &str,
) -> (String, String) {
    let marker = if hour >= 12 { pm } else { am };
    let hour = match hour % 12 {
        0 => 12,
        h => h,
    };
    (
        format!("{hour}:{minute:02} {marker}"),
        format!("{month}/{day}/{year}"),
    )
}

/// [`taskbar_clock`] of the machine's local time now.
#[cfg(windows)]
pub fn local_taskbar_clock(am: &str, pm: &str) -> (String, String) {
    let now = crate::native::local_time();
    taskbar_clock(
        u32::from(now.wHour),
        u32::from(now.wMinute),
        u32::from(now.wMonth),
        u32::from(now.wDay),
        i32::from(now.wYear),
        am,
        pm,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGES: [(u64, &str); 2] = [(0, "first"), (3, "second")];

    #[test]
    fn the_message_follows_the_time_waited() {
        assert_eq!(stage_message(&STAGES, 0), "first");
        assert_eq!(stage_message(&STAGES, 2), "first");
        assert_eq!(stage_message(&STAGES, 3), "second");
        assert_eq!(stage_message(&[], 3), "");
    }

    #[test]
    fn the_loader_wraps_and_remembers_the_step_it_left() {
        let mut progress = SplashProgress::new(&STAGES, 2, 180, 0u8);
        progress.advance();
        assert_eq!((progress.prev_step(), progress.step_index()), (0, 1));
        progress.advance();
        assert_eq!((progress.prev_step(), progress.step_index()), (1, 0));
    }

    #[test]
    fn a_second_reports_only_a_change() {
        let mut progress = SplashProgress::new(&STAGES, 2, 180, 1u8);
        assert!(!progress.second(1));
        assert!(progress.second(2));
        assert_eq!(*progress.clock(), 2);
    }

    #[test]
    fn the_clock_reads_like_a_taskbar() {
        let at = |hour| taskbar_clock(hour, 5, 1, 9, 2026, "AM", "PM").0;
        assert_eq!(at(0), "12:05 AM");
        assert_eq!(at(12), "12:05 PM");
        assert_eq!(at(21), "9:05 PM");
        assert_eq!(
            taskbar_clock(1, 0, 12, 31, 2026, "AM", "PM").1,
            "12/31/2026"
        );
    }
}
