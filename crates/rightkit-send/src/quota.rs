//! Limits on what a receiver takes without asking: a rolling count and byte window, a free-space
//! reserve, and a destination folder that is a real folder. The host owns the numbers.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

/// Sends and bytes taken within the last `span`.
pub struct RollingQuota {
    taken: VecDeque<(Instant, u64)>,
    max_sends: usize,
    max_bytes: u64,
    span: Duration,
}

impl RollingQuota {
    pub const fn new(max_sends: usize, max_bytes: u64, span: Duration) -> Self {
        RollingQuota {
            taken: VecDeque::new(),
            max_sends,
            max_bytes,
            span,
        }
    }

    /// Count one send of `bytes`. `false`, counting nothing, when it would pass either limit.
    pub fn take(&mut self, bytes: u64) -> bool {
        while self
            .taken
            .front()
            .is_some_and(|(at, _)| at.elapsed() >= self.span)
        {
            self.taken.pop_front();
        }
        let used: u64 = self.taken.iter().map(|(_, b)| *b).sum();
        if self.taken.len() >= self.max_sends || used.saturating_add(bytes) > self.max_bytes {
            return false;
        }
        self.taken.push_back((Instant::now(), bytes));
        true
    }
}

/// Whether `bytes` fit while leaving the larger of `min_reserve` and a twentieth of the volume.
pub fn fits_with_reserve(total: u64, available: u64, bytes: u64, min_reserve: u64) -> bool {
    let reserve = min_reserve.max(total / 20);
    available >= bytes.saturating_add(reserve)
}

/// Why a destination folder is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderProblem {
    /// Something else, a symlink included, sits at the path.
    NotAFolder,
    Failed,
}

/// Make `folder` (its parent must exist) or accept the one there, never a symlink.
pub fn real_folder(folder: &Path) -> Result<(), FolderProblem> {
    let real = |f: &Path| {
        std::fs::symlink_metadata(f).map(|m| m.is_dir() && !m.file_type().is_symlink())
    };
    match real(folder) {
        Ok(true) => return Ok(()),
        Ok(false) => return Err(FolderProblem::NotAFolder),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(FolderProblem::Failed),
    }
    match std::fs::create_dir(folder) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(FolderProblem::Failed),
    }
    match real(folder) {
        Ok(true) => Ok(()),
        _ => Err(FolderProblem::NotAFolder),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_stops_at_the_count_and_at_the_bytes() {
        let mut quota = RollingQuota::new(2, 10, Duration::from_secs(3600));
        assert!(!quota.take(11));
        assert!(quota.take(10));
        assert!(!quota.take(1));
        assert!(quota.take(0));
        assert!(!quota.take(0));
    }

    #[test]
    fn an_old_send_leaves_the_window() {
        let mut quota = RollingQuota::new(1, 10, Duration::ZERO);
        assert!(quota.take(10));
        assert!(quota.take(10));
    }

    #[test]
    fn the_reserve_is_the_larger_of_the_floor_and_a_twentieth() {
        assert!(fits_with_reserve(100, 15, 5, 10));
        assert!(!fits_with_reserve(100, 14, 5, 10));
        assert!(fits_with_reserve(1000, 55, 5, 10));
        assert!(!fits_with_reserve(1000, 54, 5, 10));
        assert!(!fits_with_reserve(100, u64::MAX - 1, u64::MAX, 10));
    }
}
