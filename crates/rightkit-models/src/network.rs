//! Whether the connection in use is metered, so a download nobody asked for can wait.

/// `Some(true)` when the operating system says traffic on the current connection costs the user:
/// macOS and iOS "expensive" (a phone hotspot, cellular) or Low Data Mode; Windows a metered or
/// roaming connection, or a plan over its limit. `None` when there is no connection, the system does not say, or the
/// platform has no such answer. Asks the system on every call (macOS: up to [`ANSWER_LIMIT`]), so do
/// not call it from a tight loop.
pub fn is_metered() -> Option<bool> {
    system_answer()
}

/// The longest macOS and iOS are waited for.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub const ANSWER_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn system_answer() -> Option<bool> {
    use block2::{Block, RcBlock};
    use std::ffi::c_void;
    use std::sync::mpsc;

    /// `nw_path_status_satisfied`.
    const SATISFIED: i32 = 1;
    type UpdateHandler = Block<dyn Fn(*mut c_void)>;

    #[link(name = "Network", kind = "framework")]
    extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
        fn nw_path_monitor_set_update_handler(monitor: *mut c_void, handler: &UpdateHandler);
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_monitor_cancel(monitor: *mut c_void);
        fn nw_path_get_status(path: *mut c_void) -> i32;
        fn nw_path_is_expensive(path: *mut c_void) -> bool;
        fn nw_path_is_constrained(path: *mut c_void) -> bool;
        fn nw_release(object: *mut c_void);
    }
    extern "C" {
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut c_void;
    }

    let (answer, first) = mpsc::channel();
    let handler = RcBlock::new(move |path: *mut c_void| {
        // SAFETY: the system passes a valid path for the length of this call.
        let metered = unsafe {
            (nw_path_get_status(path) == SATISFIED)
                .then(|| nw_path_is_expensive(path) || nw_path_is_constrained(path))
        };
        // Later updates find the receiver gone; only the first answer is wanted.
        answer.send(metered).ok();
    });
    // SAFETY: the monitor is checked, used on this thread only, cancelled and released once. The
    // system copies the block and keeps it until the cancellation is done; it owns its `Sender`,
    // which may be used from the queue's thread.
    unsafe {
        let monitor = nw_path_monitor_create();
        if monitor.is_null() {
            return None;
        }
        nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(0, 0));
        nw_path_monitor_set_update_handler(monitor, &handler);
        nw_path_monitor_start(monitor);
        let metered = first.recv_timeout(ANSWER_LIMIT).ok().flatten();
        nw_path_monitor_cancel(monitor);
        nw_release(monitor);
        metered
    }
}

#[cfg(windows)]
fn system_answer() -> Option<bool> {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    // No profile means no connection.
    let cost = NetworkInformation::GetInternetConnectionProfile()
        .and_then(|profile| profile.GetConnectionCost())
        .ok()?;
    if cost.Roaming().unwrap_or(false) || cost.OverDataLimit().unwrap_or(false) {
        return Some(true);
    }
    match cost.NetworkCostType().ok()? {
        NetworkCostType::Unrestricted => Some(false),
        NetworkCostType::Fixed | NetworkCostType::Variable => Some(true),
        _ => None,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
fn system_answer() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks the real system, many times, from several threads: it must answer in time, without a
    /// crash, and give the same answer while the connection does not change.
    #[test]
    fn the_system_answers_the_same_from_every_thread() {
        let first = is_metered();
        let answers: Vec<Option<bool>> = std::thread::scope(|scope| {
            let running: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| (0..5).map(|_| is_metered()).collect::<Vec<_>>()))
                .collect();
            running
                .into_iter()
                .flat_map(|thread| thread.join().unwrap())
                .collect()
        });
        println!("metered: {first:?}");
        assert!(
            answers.iter().all(|a| *a == first),
            "{first:?} then {answers:?}"
        );
    }
}
