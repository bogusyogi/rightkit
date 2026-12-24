//! The resident drive health service: which mounts are read, one sample at a time, the alerts it
//! raises and the background loop. The host supplies its folder, switch, mount list and alert sink.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use crate::drive_health::{self, Alert, Report};
#[cfg(windows)]
use crate::drive_health_windows;
use crate::drive_watch::now_secs;

/// How long the loop waits between passes; the sampling interval itself is kept by `refresh`.
const PASS_EVERY: Duration = Duration::from_secs(120);

static SAMPLING: Mutex<()> = Mutex::new(());

/// What the application supplies to the service.
pub struct Service {
    /// The folder holding the history and alert log.
    pub dir: fn() -> PathBuf,
    pub enabled: fn() -> bool,
    /// Whether this process may write that folder; a process that may not never samples.
    pub owns: fn() -> bool,
    /// Every mounted volume.
    pub mounts: fn() -> Vec<String>,
    /// Whether a mount is a disk image, which has no drive to read.
    pub is_disk_image: fn(&str) -> bool,
    pub alert: fn(&Alert),
}

fn tool_candidates() -> Vec<PathBuf> {
    drive_health::tool_candidates(std::env::current_exe().ok().as_deref())
}

impl Service {
    fn drive_mounts(&self) -> Vec<String> {
        drive_health::drive_mounts((self.mounts)(), self.is_disk_image)
    }

    fn sample(&self, mounts: &[String]) -> Vec<Alert> {
        if !(self.owns)() {
            return Vec::new();
        }
        let _guard = SAMPLING.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        {
            drive_health_windows::refresh(&(self.dir)(), &tool_candidates(), mounts, now_secs())
        }
        #[cfg(not(windows))]
        {
            drive_health::refresh(&(self.dir)(), &tool_candidates(), mounts, now_secs(), false)
        }
    }

    fn tell(&self, mounts: &[String]) {
        for alert in self.sample(mounts) {
            (self.alert)(&alert);
        }
    }

    /// Sample `mounts` when due and the switch is on, then return the saved view of them.
    pub fn report(&self, mounts: &[String]) -> Report {
        if (self.enabled)() {
            self.tell(mounts);
        }
        #[cfg(windows)]
        {
            drive_health_windows::report(&(self.dir)(), mounts, now_secs())
        }
        #[cfg(not(windows))]
        {
            drive_health::report(&(self.dir)(), &tool_candidates(), mounts, now_secs())
        }
    }

    /// The background loop. Never returns; the host gives it a thread of its own.
    pub fn run(&self) -> ! {
        loop {
            if (self.enabled)() {
                self.tell(&self.drive_mounts());
            }
            rightkit_wait::named("health start_background pause").settle(PASS_EVERY);
        }
    }
}
