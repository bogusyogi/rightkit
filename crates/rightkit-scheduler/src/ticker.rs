//! The thread that runs a host's schedule tick.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Runs `tick` now and then every `every`, on a thread named `name`, until `stop` is set. A panic in
/// `tick` calls `panicked` and the loop goes on.
pub fn spawn(
    name: &str,
    stop: &'static AtomicBool,
    every: Duration,
    tick: impl Fn() + Send + 'static,
    panicked: fn(),
) -> std::io::Result<()> {
    stop.store(false, Ordering::Relaxed);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let began = Instant::now();
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(&tick)).is_err() {
                    panicked();
                }
                while began.elapsed() < every && !stop.load(Ordering::Relaxed) {
                    rightkit_wait::named("scheduler ticker pause")
                        .settle(Duration::from_millis(500));
                }
            }
        })
        .map(|_| ())
}
