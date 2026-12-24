//! The resident drive health service: which mounts are read, one sample at a time, the alerts it
//! raises and the background loop. The host supplies its folder, switch, mount list and alert sink.

use std::path::{Path, PathBuf};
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

/// The saved view of `mounts`, sampling nothing.
fn view(dir: &Path, mounts: &[String]) -> Report {
    #[cfg(windows)]
    {
        drive_health_windows::report(dir, mounts, now_secs())
    }
    #[cfg(not(windows))]
    {
        drive_health::report(dir, &tool_candidates(), mounts, now_secs())
    }
}

/// The saved view of the drives behind `mounted`, for a command line that only reads. `no_drive`
/// names the mounts with no drive of their own, such as a network share or a disk image.
pub fn saved_report(
    dir: &Path,
    mounted: impl IntoIterator<Item = String>,
    no_drive: impl Fn(&str) -> bool,
) -> Report {
    view(dir, &drive_health::drive_mounts(mounted, no_drive))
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
        view(&(self.dir)(), mounts)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_report_leaves_out_mounts_with_no_drive() {
        let dir = std::env::temp_dir().join("rightkit-drive-service-no-history");
        let mounted = ["/Volumes/Data", "/Volumes/Image"].map(String::from);
        let report = saved_report(&dir, mounted, |mount| mount.ends_with("Image"));
        let shown: Vec<&str> = report.drives.iter().map(|d| d.mount.as_str()).collect();
        assert_eq!(shown, ["/Volumes/Data"]);
    }
}
