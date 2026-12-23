//! Whether this process may change anything outside the app's own files: Google, the OS
//! credential store, the licence server, paid services and the system browser.
//!
//! One way only: [`hold`] is never undone, and no argument, environment variable or setting calls
//! it. The shell takes it from its start-up extension (`startup`), the core from the handshake.
//! The released entry point never asks for it.

use std::sync::atomic::{AtomicBool, Ordering};

/// The one text of every refusal.
pub const HELD: &str = rightkit_google_apis::google::WRITES_HELD;

static OUTSIDE_HELD: AtomicBool = AtomicBool::new(false);

/// Hold every outside change for the rest of this process. Before anything that could make one.
pub fn hold() {
    OUTSIDE_HELD.store(true, Ordering::SeqCst);
    rightkit_google_apis::google::hold_writes(log_refusal);
}

pub fn held() -> bool {
    OUTSIDE_HELD.load(Ordering::SeqCst)
}

/// `Err` with [`HELD`] while held, and one log line. `what` names the operation and never carries
/// content, an address or a secret.
pub fn refuse(what: &str) -> Result<(), String> {
    if !held() {
        return Ok(());
    }
    log_refusal(what);
    Err(HELD.to_string())
}

pub fn log_refusal(what: &str) {
    crate::write_perf_diag(&format!("outside changes held: refused {what}"));
}
