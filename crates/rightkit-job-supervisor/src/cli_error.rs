//! `JobError` as a CLI failure. It lives beside `JobError` (orphan rule).

use rightkit_app_cli::args::CliFailure;
use serde_json::json;

impl From<crate::JobError> for CliFailure {
    fn from(error: crate::JobError) -> Self {
        Self {
            body: Some(json!({"error": error.message, "code": error.code})),
            exit: 2,
        }
    }
}
