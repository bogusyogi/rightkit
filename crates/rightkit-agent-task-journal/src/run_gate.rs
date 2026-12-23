//! The limits and the stop of one agent run with tools (feature `tool-broker`): how many calls it
//! may make, how long it may act (time spent waiting for the person does not count), whether it may
//! still act, and the waits for the person. What each refusal says, and what may be approved, are
//! the host's.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::{RunCtl, RunState};

/// Why a run makes no more calls, in the order it is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Finished,
    Parked,
    Cancelled,
    TimeLimit,
    CallLimit,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Finished | Refusal::Parked => "run_ended",
            Refusal::Cancelled => "cancelled",
            Refusal::TimeLimit => "limit_time",
            Refusal::CallLimit => "limit_calls",
        }
    }
}

/// How a wait for the person ended.
#[derive(Debug, PartialEq, Eq)]
pub enum OwnerWait<T> {
    Answered(T),
    Stopped,
    TimedOut,
}

/// The bounds of one wait for the person.
#[derive(Clone, Copy)]
pub struct WaitBounds {
    /// This wait alone.
    pub one: Duration,
    /// Every wait of the run together.
    pub total: Duration,
    pub poll: Duration,
    /// The name a hang diagnostic shows for the pause.
    pub label: &'static str,
}

/// The names and pace of the watch over a running program.
#[derive(Clone, Copy)]
pub struct Watch {
    pub beat_every: Duration,
    /// Past the backstop plus this the lease is left to expire.
    pub beat_grace: Duration,
    pub label: &'static str,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct RunGate {
    started: Instant,
    max_active: Duration,
    max_calls: u32,
    waited: Mutex<Duration>,
    calls: AtomicU32,
    refused: AtomicU32,
    done: AtomicBool,
    parked: AtomicBool,
    ended: Mutex<Option<&'static str>>,
}

impl RunGate {
    pub fn new(started: Instant, max_active: Duration, max_calls: u32) -> RunGate {
        RunGate {
            started,
            max_active,
            max_calls,
            waited: Mutex::new(Duration::ZERO),
            calls: AtomicU32::new(0),
            refused: AtomicU32::new(0),
            done: AtomicBool::new(false),
            parked: AtomicBool::new(false),
            ended: Mutex::new(None),
        }
    }

    /// Whether another call may run. `cancelled` is asked only for a run that is neither finished
    /// nor parked.
    pub fn admit(&self, cancelled: impl FnOnce() -> bool) -> Result<(), Refusal> {
        if self.done.load(Ordering::SeqCst) {
            return Err(Refusal::Finished);
        }
        if self.parked.load(Ordering::SeqCst) {
            return Err(Refusal::Parked);
        }
        let refusal = if cancelled() {
            Refusal::Cancelled
        } else if self.started.elapsed().saturating_sub(self.waited()) > self.max_active {
            Refusal::TimeLimit
        } else if self.calls() >= self.max_calls {
            Refusal::CallLimit
        } else {
            return Ok(());
        };
        self.end(refusal.code());
        Err(refusal)
    }

    /// Counts one call and answers its number, from 1.
    pub fn next_call(&self) -> u32 {
        self.calls.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn count_refused(&self) {
        self.refused.fetch_add(1, Ordering::SeqCst);
    }

    pub fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn refused(&self) -> u32 {
        self.refused.load(Ordering::SeqCst)
    }

    pub fn waited(&self) -> Duration {
        *lock(&self.waited)
    }

    /// Records why the run was cut short; the first reason stays.
    pub fn end(&self, why: &'static str) {
        lock(&self.ended).get_or_insert(why);
    }

    pub fn ended(&self) -> Option<&'static str> {
        *lock(&self.ended)
    }

    pub fn done(&self) -> &AtomicBool {
        &self.done
    }

    pub fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    pub fn park(&self) {
        self.parked.store(true, Ordering::SeqCst);
    }

    pub fn parked(&self) -> bool {
        self.parked.load(Ordering::SeqCst)
    }

    /// Polls `answer` while the task waits for the person, until it answers, the run stops or a
    /// bound is passed. The time counts as waiting, not acting.
    pub fn wait_for_owner<T>(
        &self,
        ctl: &RunCtl<'_>,
        bounds: WaitBounds,
        stop_asked: impl Fn() -> bool,
        mut answer: impl FnMut() -> Option<T>,
    ) -> OwnerWait<T> {
        let began = Instant::now();
        let outcome = loop {
            if let Some(found) = answer() {
                break OwnerWait::Answered(found);
            }
            if self.done.load(Ordering::SeqCst) || stop_asked() || ctl.state() != RunState::Waiting
            {
                break OwnerWait::Stopped;
            }
            if began.elapsed() > bounds.one || self.waited() + began.elapsed() > bounds.total {
                break OwnerWait::TimedOut;
            }
            rightkit_wait::named(bounds.label).settle(bounds.poll);
        };
        *lock(&self.waited) += began.elapsed();
        outcome
    }

    /// Beats the task's lease while the program runs, and on a stop or a cancel ends the run and
    /// calls `kill` once with whether it was the stop of every run. `backstop` is the program's
    /// own time limit.
    pub fn watch(
        &self,
        ctl: &RunCtl<'_>,
        backstop: Duration,
        watch: Watch,
        stop_asked: impl Fn() -> bool,
        kill: impl FnOnce(bool),
    ) {
        let mut last_beat = Instant::now();
        while !self.done.load(Ordering::SeqCst) {
            if last_beat.elapsed() >= watch.beat_every
                && self.started.elapsed() <= backstop + watch.beat_grace
            {
                last_beat = Instant::now();
                ctl.beat();
            }
            let stopped = stop_asked();
            if stopped || ctl.state() == RunState::Stopped {
                self.end(Refusal::Cancelled.code());
                kill(stopped);
                return;
            }
            rightkit_wait::named(watch.label).settle(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_run_is_refused_before_anything_is_asked() {
        let gate = RunGate::new(Instant::now(), Duration::from_secs(60), 1);
        gate.finish();
        assert_eq!(gate.admit(|| panic!("asked")), Err(Refusal::Finished));
        assert_eq!(gate.ended(), None);
    }

    #[test]
    fn the_call_limit_ends_the_run() {
        let gate = RunGate::new(Instant::now(), Duration::from_secs(60), 1);
        assert_eq!(gate.admit(|| false), Ok(()));
        assert_eq!(gate.next_call(), 1);
        assert_eq!(gate.admit(|| false), Err(Refusal::CallLimit));
        assert_eq!(gate.ended(), Some("limit_calls"));
    }
}
