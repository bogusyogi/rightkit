//! Re-export of the shared feedback transport in `rightkit-feedback`.

pub use rightkit_feedback::feedback::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn shared_endpoint_url(
        endpoint: rightkit_feedback::feedback::FeedbackEndpoint,
    ) -> &'static str {
        endpoint.url
    }

    #[test]
    fn the_reexported_endpoint_is_the_shared_type() {
        let endpoint = FeedbackEndpoint {
            url: "https://example.invalid/feedback",
            header_prefix: "x-app-",
        };
        assert_eq!(
            shared_endpoint_url(endpoint),
            "https://example.invalid/feedback"
        );
    }
}
