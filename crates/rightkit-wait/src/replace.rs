//! A looping worker that is replaced when it stops reporting progress. The stuck one cannot be
//! killed, so it leaves when it next sees a newer generation, and no more than a set number are
//! alive at once.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::Wait;

fn millis() -> u64 {
    static STARTED: OnceLock<Instant> = OnceLock::new();
    let started = STARTED.get_or_init(Instant::now);
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The progress of one worker.
#[derive(Debug, Default)]
pub struct Replaceable {
    generation: AtomicU64,
    progress: AtomicU64,
    stage: AtomicU64,
    workers: AtomicU64,
}

/// How a silent worker is judged.
#[derive(Clone, Copy, Debug)]
pub struct Watch {
    pub stall: Duration,
    /// Workers alive, stuck ones included, at which no further one is started.
    pub most: u64,
    /// The pause while a worker may still be on time.
    pub pause: Wait,
    /// The pause while `most` workers are alive.
    pub full: Wait,
    pub full_pause: Duration,
}

/// A worker that was judged stuck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stuck {
    pub idle: Duration,
    /// The last stage it reported.
    pub stage: usize,
    /// The generation of its replacement.
    pub generation: u64,
}

/// Counts a worker as alive until dropped.
#[derive(Debug)]
pub struct Alive<'a>(&'a AtomicU64);

impl Drop for Alive<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Replaceable {
    pub const fn new() -> Self {
        Replaceable {
            generation: AtomicU64::new(0),
            progress: AtomicU64::new(0),
            stage: AtomicU64::new(0),
            workers: AtomicU64::new(0),
        }
    }

    pub fn note(&self, stage: usize) {
        self.stage
            .store(u64::try_from(stage).unwrap_or(u64::MAX), Ordering::SeqCst);
        self.progress.store(millis(), Ordering::SeqCst);
    }

    /// The generation of the first worker.
    pub fn first(&self) -> u64 {
        self.note(0);
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Whether the worker of `generation` has not been replaced.
    pub fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    pub fn enter(&self) -> Alive<'_> {
        self.workers.fetch_add(1, Ordering::SeqCst);
        Alive(&self.workers)
    }

    /// Block until the worker is stuck and there is room to replace it.
    pub fn stuck(&self, watch: &Watch) -> Stuck {
        let limit = u64::try_from(watch.stall.as_millis()).unwrap_or(u64::MAX);
        loop {
            let idle = millis().saturating_sub(self.progress.load(Ordering::SeqCst));
            if idle < limit {
                watch.pause.settle(Duration::from_millis(limit - idle));
                continue;
            }
            let stage = usize::try_from(self.stage.load(Ordering::SeqCst)).unwrap_or(usize::MAX);
            if self.workers.load(Ordering::SeqCst) >= watch.most {
                watch.full.settle(watch.full_pause);
                continue;
            }
            self.progress.store(millis(), Ordering::SeqCst);
            return Stuck {
                idle: Duration::from_millis(idle),
                stage,
                generation: self.generation.fetch_add(1, Ordering::SeqCst) + 1,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WATCH: Watch = Watch {
        stall: Duration::from_millis(20),
        most: 2,
        pause: crate::named("test pause"),
        full: crate::named("test full"),
        full_pause: Duration::from_millis(5),
    };

    #[test]
    fn a_silent_worker_is_replaced() {
        let worker = Replaceable::new();
        let first = worker.first();
        let _alive = worker.enter();
        worker.note(3);
        let stuck = worker.stuck(&WATCH);
        assert_eq!(stuck.stage, 3);
        assert_eq!(stuck.generation, first + 1);
        assert!(stuck.idle >= WATCH.stall);
        assert!(!worker.current(first));
    }
}
