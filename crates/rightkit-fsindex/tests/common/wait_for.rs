use crate::settled::settled;
use rightkit_fsindex::Index;
use std::time::{Duration, Instant};

/// Poll (flushing the change feed) until `f` holds and the index is settled, or 20 s pass.
pub fn wait_for(idx: &Index, what: &str, f: impl Fn(&Index) -> bool) {
    let t = Instant::now();
    loop {
        idx.flush();
        if f(idx) && settled(idx) {
            return;
        }
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "timed out waiting for: {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
