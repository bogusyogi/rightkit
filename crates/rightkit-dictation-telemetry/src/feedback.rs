//! Re-export of the shared feedback transport in `rightkit-feedback`.

pub use rightkit_feedback::feedback::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reexports_resolve_to_the_shared_items() {
        let endpoint: FeedbackEndpoint = rightkit_feedback::feedback::FeedbackEndpoint {
            url: "https://example.invalid/feedback",
            header_prefix: "x-app-",
        };
        assert_eq!(endpoint.header_prefix, "x-app-");
        assert_eq!(
            submit_feedback as usize,
            rightkit_feedback::feedback::submit_feedback as usize
        );
        assert_eq!(
            new_submission_id as usize,
            rightkit_feedback::feedback::new_submission_id as usize
        );
        assert_eq!(
            upload_diagnostics_archive as usize,
            rightkit_feedback::feedback::upload_diagnostics_archive as usize
        );
        assert_eq!(
            configure_feedback_endpoint as usize,
            rightkit_feedback::feedback::configure_feedback_endpoint as usize
        );
    }
}
