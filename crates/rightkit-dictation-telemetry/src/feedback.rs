//! Re-export of the shared feedback transport in `rightkit-feedback`.

pub use rightkit_feedback::feedback::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn other_version() -> &'static str {
        "0.0.1"
    }

    #[test]
    fn the_reexport_shares_the_transport_state_and_the_host_app_version() {
        assert!(configure_feedback_app_version(crate::host_app_version));
        assert!(!rightkit_feedback::feedback::configure_feedback_app_version(other_version));
        assert!(configure_feedback_endpoint(FeedbackEndpoint {
            url: "https://feedback.example.invalid/v1",
            header_prefix: "x-dictation-",
        }));
        assert!(!rightkit_feedback::feedback::configure_feedback_endpoint(
            rightkit_feedback::feedback::FeedbackEndpoint {
                url: "https://other.example.invalid",
                header_prefix: "x-other-",
            }
        ));
        let headers = diagnostics_upload_headers(crate::host_app_version(), None, Some("sub-3"));
        assert!(headers.contains(&("x-dictation-app-version".to_string(), "0.0.0".to_string())));
        assert!(headers.contains(&("x-dictation-install-id".to_string(), "sub-3".to_string())));
        assert_eq!(
            submit_feedback("", None, "sub-3"),
            Err("feedback message is empty".to_string())
        );
    }
}
