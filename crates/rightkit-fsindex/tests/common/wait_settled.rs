use crate::settled::settled;
use rightkit_fsindex::Index;
use std::time::{Duration, Instant};

/// Flush and poll until the index is settled or 20 s pass.
pub fn wait_settled(idx: &Index) {
    let t = Instant::now();
    loop {
        idx.flush();
        if settled(idx) {
            return;
        }
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "timed out waiting for pending relists or rescan"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
