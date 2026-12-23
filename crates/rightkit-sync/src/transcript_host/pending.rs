//! Pure event latch used by the scheduler.
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

/// A cheap, lock-free pending-work latch.  Requests made while a cycle is in
/// flight set the bit again; the worker drains it on its next pass.
#[derive(Debug, Default)]
pub(crate) struct PendingWork {
    bits: AtomicU8,
    generation: AtomicU64,
}

impl PendingWork {
    pub(crate) fn request(&self, bits: u8) {
        if bits == 0 {
            return;
        }
        self.bits.fetch_or(bits, Ordering::AcqRel);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn requeue(&self, bits: u8) {
        self.bits.fetch_or(bits, Ordering::AcqRel);
    }

    pub(crate) fn take(&self) -> u8 {
        self.bits.swap(0, Ordering::AcqRel)
    }

    pub(crate) fn clear(&self) {
        self.bits.store(0, Ordering::Release);
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::super::scheduler::{PULL, PUSH};
    use super::*;

    #[test]
    fn pending_work_coalesces_and_drains_events_arriving_during_cycle() {
        let work = PendingWork::default();
        work.request(PULL);
        assert_eq!(work.take(), PULL);
        // A local save while a pull is active.
        work.request(PUSH);
        assert_eq!(work.take(), PUSH);
        assert_eq!(work.take(), 0);
    }

    #[test]
    fn pending_work_clear_stops_disabled_queue() {
        let work = PendingWork::default();
        work.request(PULL | PUSH);
        work.clear();
        assert_eq!(work.take(), 0);
    }

    #[test]
    fn retry_requeue_preserves_event_generation_and_other_direction() {
        let work = PendingWork::default();
        work.request(PULL);
        let generation = work.generation();
        assert_eq!(work.take(), PULL);
        work.requeue(PULL);
        assert_eq!(work.generation(), generation);
        work.request(PUSH);
        assert_eq!(work.take(), PULL | PUSH);
    }

    #[test]
    fn pending_work_generation_is_monotonic() {
        let work = PendingWork::default();
        let before = work.generation();
        work.request(PUSH);
        assert!(work.generation() > before);
    }
}
