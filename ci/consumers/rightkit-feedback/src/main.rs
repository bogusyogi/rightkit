use rightkit_feedback::feedback::{
    configure_feedback_app_version, configure_feedback_endpoint, diagnostics_upload_headers,
    new_submission_id, submit_feedback, FeedbackEndpoint,
};
use rightkit_feedback::http_client::status_display;

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn version() -> &'static str {
    "9.9.9"
}

fn main() {
    check(
        "the endpoint configures once",
        configure_feedback_endpoint(FeedbackEndpoint {
            url: "https://feedback.invalid/v1/feedback",
            header_prefix: "x-recipe-",
        }),
    );
    check(
        "a second endpoint is refused",
        !configure_feedback_endpoint(FeedbackEndpoint {
            url: "https://feedback.invalid/other",
            header_prefix: "x-other-",
        }),
    );
    check(
        "the app version provider configures once",
        configure_feedback_app_version(version),
    );
    check(
        "a second app version provider is refused",
        !configure_feedback_app_version(version),
    );
    let first = new_submission_id();
    let second = new_submission_id();
    check(
        "a submission id is fresh on every call",
        !first.is_empty() && first != second,
    );
    check(
        "an empty message is refused before any request",
        submit_feedback("   ", None, &first) == Err("feedback message is empty".to_string()),
    );
    check(
        "a message over 4000 characters is refused",
        submit_feedback(&"a".repeat(4001), None, &first)
            == Err("feedback message exceeds 4000 chars".to_string()),
    );
    check(
        "a contact over 200 characters is refused",
        submit_feedback("hello", Some(&"c".repeat(201)), &first)
            == Err("contact exceeds 200 chars".to_string()),
    );
    let headers = diagnostics_upload_headers("1.2.3", Some("fb-1"), Some("sub-1"));
    let has = |name: &str, value: &str| headers.iter().any(|(n, v)| n == name && v == value);
    check(
        "the diagnostics upload is a zip",
        has("content-type", "application/zip"),
    );
    check(
        "the headers carry the configured prefix, app version and feedback id",
        has("x-recipe-app-version", "1.2.3")
            && has("x-recipe-feedback-id", "fb-1")
            && has("x-recipe-install-id", "sub-1"),
    );
    check(
        "a status is spelled as the http crate spells it",
        status_display(202) == "202 Accepted" && status_display(404) == "404 Not Found",
    );
    println!("OK rightkit-feedback 0.1.0 (registry consumer, public API)");
}
