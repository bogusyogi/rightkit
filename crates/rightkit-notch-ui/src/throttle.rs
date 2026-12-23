//! Keeping repeated diagnostics quiet.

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
