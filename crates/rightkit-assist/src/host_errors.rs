//! The assistant's refusals as the job errors a host answers with.

use rightkit_job_queue::JobError;

use crate::host_pass::ReplayRefusal;

/// An [`ApiError`](crate::owner_api::ApiError) or a [`ReplayRefusal`] as the job error a host
/// answers with. `storage` answers for the store's own message, which the host logs and does not
/// show.
pub fn job_error(
    refusal: impl Into<ReplayRefusal>,
    storage: impl FnOnce(String) -> JobError,
) -> JobError {
    match refusal.into() {
        ReplayRefusal::BadInput(message) => JobError::bad_input(message),
        ReplayRefusal::Refused { code, message } => JobError::new(code, message),
        ReplayRefusal::Storage(message) => storage(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner_api::ApiError;

    fn hidden(_: String) -> JobError {
        JobError::new("unavailable", "not shown")
    }

    #[test]
    fn a_refusal_keeps_its_code_and_a_store_failure_is_the_hosts_to_answer() {
        let refused = job_error(
            ApiError::Refused {
                code: "not_found",
                message: "gone".into(),
            },
            hidden,
        );
        assert_eq!(
            (refused.code.as_str(), refused.message.as_str()),
            ("not_found", "gone")
        );
        assert_eq!(
            job_error(ApiError::BadInput("which".into()), hidden).code,
            "bad_input"
        );
        let stored = job_error(ReplayRefusal::Storage("/private/path".into()), hidden);
        assert_eq!(stored.message, "not shown");
    }
}
