//! Reads a walk may skip, and the bounded retry of a refused one.
use std::time::Duration;

/// An entry that went away during the walk, or that this user may not read. The build's scan leaves
/// such a one out and goes on, and so does the snapshot.
pub fn unreadable(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    ) || refused(error)
}

/// There, but not to be read: this user may not, or on Windows another program holds it without
/// sharing it.
pub fn refused(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || rightkit_fs::transient::is_transient_refusal(error)
}

/// Reads that were refused, tried again: a virus scanner or a program that is saving holds a file for
/// a moment only. One value bounds the waiting of a whole walk, so a tree full of files this user
/// may not read costs a second in all.
pub struct DeniedRetry {
    waits: u32,
}

impl Default for DeniedRetry {
    fn default() -> Self {
        Self::new()
    }
}

impl DeniedRetry {
    const WAIT: Duration = Duration::from_millis(50);
    const PER_READ: u32 = 3;

    pub fn new() -> Self {
        Self { waits: 20 }
    }

    pub fn read<T>(&mut self, mut read: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
        let mut answer = read();
        for _ in 0..Self::PER_READ {
            let denied = answer.as_ref().is_err_and(refused);
            if !denied || self.waits == 0 {
                break;
            }
            self.waits -= 1;
            std::thread::sleep(Self::WAIT);
            answer = read();
        }
        answer
    }
}
