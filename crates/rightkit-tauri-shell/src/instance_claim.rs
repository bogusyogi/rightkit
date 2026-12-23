//! Single-instance arbitration with its outcomes decided: a second process exits, and a claim that
//! could not be made is an error the host reports.

use std::sync::{Arc, Mutex};

use crate::instance;

/// The held claim. Keep it for the process lifetime and [`release`](Self::release) it at exit.
pub struct InstanceGuard(Mutex<Option<instance::Arbitration>>);

impl InstanceGuard {
    pub fn release(&self) {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }
}

/// Claim `app_id`; a later launch calls `on_second` with its argument vector. Exits the process with
/// code 0 when another instance holds the claim.
///
/// # Errors
///
/// The claim is unavailable or `app_id` is invalid; the string is the reason.
pub fn claim(
    app_id: &str,
    version: &str,
    on_second: impl Fn(Vec<String>) + Send + Sync + 'static,
) -> Result<InstanceGuard, String> {
    let on_second = Arc::new(move |launch: instance::SecondInstance| on_second(launch.argv));
    match instance::arbitrate(app_id, version, on_second) {
        instance::Arbitration::Primary(hosted) => Ok(InstanceGuard(Mutex::new(Some(
            instance::Arbitration::Primary(hosted),
        )))),
        instance::Arbitration::Secondary => std::process::exit(0),
        instance::Arbitration::Unavailable(reason) => Err(reason),
        instance::Arbitration::InvalidAppId(invalid) => Err(invalid.to_string()),
    }
}
