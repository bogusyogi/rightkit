//! Holds one kill-on-close job per adopted process, so each dies with its host.

use std::sync::{Mutex, PoisonError};

use crate::WindowsJob;

#[derive(Default)]
pub struct JobKeeper {
    jobs: Mutex<Vec<WindowsJob>>,
}

impl JobKeeper {
    pub const fn new() -> Self {
        Self {
            jobs: Mutex::new(Vec::new()),
        }
    }

    /// Puts `pid` in a job of its own and keeps it, letting go of jobs that have emptied.
    pub fn adopt(&self, pid: u32) -> std::io::Result<()> {
        let job = WindowsJob::new(None)?;
        job.assign_process_id(pid)?;
        let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.retain(|held| !matches!(held.active_process_count(), Ok(0)));
        jobs.push(job);
        Ok(())
    }
}
