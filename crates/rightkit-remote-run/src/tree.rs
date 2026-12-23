//! Stopping a command and everything it started.

use std::num::NonZeroU32;
use std::process::Child;
use std::time::Duration;

const STOP_GRACE: Duration = Duration::from_secs(5);

/// Ends `child` and its process tree, and ends `child` alone when the tree cannot be identified.
/// `kill_failed` hears a kill that failed for a reason other than the process having exited.
pub fn stop_tree(child: &mut Child, kill_failed: impl FnOnce(std::io::Error)) {
    let stopped = NonZeroU32::new(child.id())
        .and_then(|pid| {
            rightkit_child_process::AdoptedProcess::new(pid)
                .identity()
                .ok()
                .flatten()
        })
        .is_some_and(|identity| identity.terminate_tree(STOP_GRACE).is_ok());
    if stopped {
        return;
    }
    match child.kill() {
        Err(error) if error.kind() != std::io::ErrorKind::InvalidInput => kill_failed(error),
        _ => {}
    }
}
