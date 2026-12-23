//! Stopping a process the caller adopted and did not start.

use std::num::NonZeroU32;

use crate::{AdoptedIdentity, AdoptedSignal, CloseRequest};

/// Asks `pid` to close, or forces it when `escalate` is set or it has no window to ask. Returns a
/// short account of what happened, for a log.
pub fn stop_adopted(pid: u32, escalate: bool) -> String {
    match NonZeroU32::new(pid).map(AdoptedIdentity::capture) {
        Some(Ok(Some(identity))) => {
            let asked = if escalate {
                None
            } else {
                match identity.request_close() {
                    Ok(CloseRequest::NoWindow) => None,
                    Ok(done) => Some(format!("{done:?}")),
                    Err(error) => Some(format!("close request failed: {error}")),
                }
            };
            match asked {
                Some(done) => done,
                None => match identity.signal(AdoptedSignal::Force) {
                    Ok(done) => format!("force {done:?}"),
                    Err(error) => format!("force failed: {error}"),
                },
            }
        }
        Some(Ok(None)) => "gone".to_string(),
        Some(Err(error)) => format!("identity unreadable: {error}"),
        None => "no pid".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::stop_adopted;

    #[test]
    fn pid_zero_is_no_process() {
        assert_eq!(stop_adopted(0, false), "no pid");
    }
}
