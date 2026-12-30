//! What tells one state of a file from another, for the change diff and the symbol index.

use std::time::{Duration, SystemTime};

/// A file written this shortly before it was read may be written again within the same time stamp.
const SETTLED: Duration = Duration::from_secs(2);

/// What tells one state of a file from another. The change time cannot be set back by a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub modified: i64,
    pub changed: i64,
    pub inode: u64,
}

pub fn nanos(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as i64)
}

impl Stamp {
    pub fn of(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let (changed, inode) = {
            use std::os::unix::fs::MetadataExt;
            let changed = meta.ctime().saturating_mul(1_000_000_000) + meta.ctime_nsec();
            (changed, meta.ino())
        };
        #[cfg(not(unix))]
        let (changed, inode) = (meta.created().map_or(0, nanos), 0);
        Self {
            size: meta.len(),
            modified: meta.modified().map_or(0, nanos),
            changed,
            inode,
        }
    }

    /// Whether the file was last written long enough before `now` that a later write shows.
    pub fn is_settled(&self, now: i64) -> bool {
        now.saturating_sub(self.modified.max(self.changed)) > SETTLED.as_nanos() as i64
    }
}
