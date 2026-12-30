//! `JobError` on the `rightkit-daemon` wire. It lives beside `JobError` (orphan rule).

use rightkit_daemon::ServiceError;

impl From<crate::JobError> for ServiceError {
    fn from(e: crate::JobError) -> Self {
        let details = e.details().cloned().map(Box::new);
        Self {
            code: e.code,
            message: e.message,
            retryable: e.retryable,
            details,
        }
    }
}
