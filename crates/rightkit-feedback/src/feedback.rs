//! User-initiated feedback. The explicit Send click is the consent; nothing is queued and
//! nothing is stored. The server requires an id on every submission, so each send carries a
//! fresh random one (`new_submission_id`): it is never persisted, so no identifier survives
//! the send or links two sends.

use chrono::{SecondsFormat, Utc};
use serde_json::json;
use std::time::Duration;

/// Where feedback and diagnostics uploads go, and the prefix of the metadata headers the
/// server reads (for example `x-myapp-`). Configured once by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedbackEndpoint {
    /// Absolute URL of the feedback endpoint.
    pub url: &'static str,
    /// Lower-case metadata header prefix, ending in `-`.
    pub header_prefix: &'static str,
}

static ENDPOINT: std::sync::OnceLock<FeedbackEndpoint> = std::sync::OnceLock::new();
static APP_VERSION: std::sync::OnceLock<fn() -> &'static str> = std::sync::OnceLock::new();

const DEFAULT_APP_VERSION: &str = "0.0.0";

/// Configure the feedback endpoint once at startup. Returns false when one was already set.
pub fn configure_feedback_endpoint(endpoint: FeedbackEndpoint) -> bool {
    ENDPOINT.set(endpoint).is_ok()
}

/// Install the host's app-version provider once at startup. Returns false when one was
/// already set. The provider is read on every submission.
pub fn configure_feedback_app_version(provider: fn() -> &'static str) -> bool {
    APP_VERSION.set(provider).is_ok()
}

fn endpoint() -> Result<&'static FeedbackEndpoint, String> {
    ENDPOINT
        .get()
        .ok_or_else(|| "feedback endpoint not configured".to_string())
}

fn app_version() -> &'static str {
    APP_VERSION
        .get()
        .copied()
        .map_or(DEFAULT_APP_VERSION, |provider| provider())
}

/// Header prefix of the configured endpoint (`x-app-` when none is configured).
fn header_prefix() -> &'static str {
    ENDPOINT
        .get()
        .map_or("x-app-", |endpoint| endpoint.header_prefix)
}

fn header_name(suffix: &str) -> String {
    format!("{}{suffix}", header_prefix())
}

pub(crate) const MAX_FEEDBACK_MESSAGE_CHARS: usize = 4000;
pub(crate) const MAX_FEEDBACK_CONTACT_CHARS: usize = 200;

/// A fresh random UUID v4 for one submission. The same id goes on the feedback and on the
/// diagnostics upload attached to it. Never stored.
pub fn new_submission_id() -> String {
    rightkit_logs::identity::random_uuid()
}

/// The metadata headers of one diagnostics upload. The server requires the `install-id` header
/// to be a UUID v4: the id of the feedback submission this upload is attached to, or a fresh
/// random one for a standalone upload. Never stored, so no identifier survives the send.
pub fn diagnostics_upload_headers(
    app_version: &str,
    feedback_id: Option<&str>,
    submission_id: Option<&str>,
) -> Vec<(String, String)> {
    let install_id = submission_id
        .map(str::to_owned)
        .unwrap_or_else(new_submission_id);
    let mut headers = vec![
        ("content-type".to_string(), "application/zip".to_string()),
        (
            header_name("occurred-at"),
            Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        ),
        (header_name("app-version"), app_version.to_string()),
        (header_name("platform"), std::env::consts::OS.to_string()),
        (header_name("install-id"), install_id),
    ];
    if let Some(feedback_id) = feedback_id {
        headers.push((header_name("feedback-id"), feedback_id.to_string()));
    }
    headers
}

/// The JSON body of one feedback submission.
pub(crate) fn feedback_payload(
    message: &str,
    contact: Option<&str>,
    submission_id: &str,
) -> serde_json::Value {
    json!({
        "schema_version": 1,
        "install_id": submission_id,
        "occurred_at": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        "app_version": app_version(),
        "platform": std::env::consts::OS,
        "message": message,
        "contact": contact,
    })
}

/// One blocking POST; the host runs it off the UI thread. `submission_id` is this send's own
/// id from `new_submission_id`.
pub fn submit_feedback(
    message: &str,
    contact: Option<&str>,
    submission_id: &str,
) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("feedback message is empty".to_string());
    }
    if message.chars().count() > MAX_FEEDBACK_MESSAGE_CHARS {
        return Err(format!(
            "feedback message exceeds {MAX_FEEDBACK_MESSAGE_CHARS} chars"
        ));
    }
    let contact = contact.map(str::trim).filter(|value| !value.is_empty());
    if let Some(value) = contact {
        if value.chars().count() > MAX_FEEDBACK_CONTACT_CHARS {
            return Err(format!(
                "contact exceeds {MAX_FEEDBACK_CONTACT_CHARS} chars"
            ));
        }
    }
    let payload = feedback_payload(message, contact, submission_id);
    let body =
        serde_json::to_string(&payload).map_err(|error| format!("encode feedback: {error}"))?;
    let client = crate::http_client::parity_client(Duration::from_secs(10))?;
    let endpoint = endpoint()?;
    let request = rightkit_http::Request::post(endpoint.url)
        .header("content-type", "application/json")
        .body(body);
    let response = crate::http_client::send_head(&client, &request, true, "feedback send failed")?;
    accepted_report_id(
        response.status,
        response.header(&header_name("report-id")),
        "feedback",
    )
}

fn accepted_report_id(
    status: u16,
    report_id: Option<&str>,
    endpoint: &str,
) -> Result<String, String> {
    if status != 202 {
        return Err(format!(
            "{endpoint} endpoint returned {}",
            crate::http_client::status_display(status)
        ));
    }
    report_id
        .map(str::to_owned)
        .ok_or_else(|| format!("{endpoint} endpoint omitted report ID"))
}

/// Send one feedback note and then its diagnostics, paired by one fresh submission id.
///
/// Blocking, like [`submit_feedback`]; the host runs it off the UI thread. The feedback note
/// is sent first and its failure is returned as is. `send_diagnostics(report_id,
/// submission_id)` is the host's diagnostics upload (it builds the archive and calls
/// [`upload_diagnostics_archive`]); it runs only after the note was accepted. A diagnostics
/// failure never fails the feedback: it goes to `on_diagnostics_failure(report_id, error)`
/// and the feedback's report id is still returned.
pub fn submit_feedback_with_diagnostics(
    message: &str,
    contact: Option<&str>,
    send_diagnostics: impl FnOnce(&str, &str) -> Result<String, String>,
    on_diagnostics_failure: impl FnOnce(&str, &str),
) -> Result<String, String> {
    let submission_id = new_submission_id();
    attach_diagnostics(
        &submission_id,
        |submission_id| submit_feedback(message, contact, submission_id),
        send_diagnostics,
        on_diagnostics_failure,
    )
}

fn attach_diagnostics(
    submission_id: &str,
    submit: impl FnOnce(&str) -> Result<String, String>,
    send_diagnostics: impl FnOnce(&str, &str) -> Result<String, String>,
    on_diagnostics_failure: impl FnOnce(&str, &str),
) -> Result<String, String> {
    let report_id = submit(submission_id)?;
    if let Err(error) = send_diagnostics(report_id.as_str(), submission_id) {
        on_diagnostics_failure(report_id.as_str(), error.as_str());
    }
    Ok(report_id)
}

/// Upload one host-created diagnostics archive after explicit user consent and delete it.
/// The archive is read once, never more than `max_bytes` + 1 bytes: the checked bytes are sent.
/// It is removed whether or not reading succeeds, since it exists only for this upload.
/// Removal is best effort.
/// Returns the server's report id
/// (header `<prefix>report-id`, the prefix set by [`configure_feedback_endpoint`]).
/// `upload_url` and `app_version` are host values.
pub fn upload_diagnostics_archive(
    archive: &std::path::Path,
    upload_url: &str,
    max_bytes: u64,
    app_version: &str,
    feedback_id: Option<&str>,
    submission_id: Option<&str>,
) -> Result<String, String> {
    let bytes =
        rightkit_crash::export::read_archive_bounded(archive, max_bytes).map_err(
            |error| match error {
                rightkit_crash::export::BoundedReadError::TooLarge => {
                    format!("diagnostics ZIP exceeds {} MB", max_bytes / 1024 / 1024)
                }
                rightkit_crash::export::BoundedReadError::Unreadable => {
                    "read diagnostics ZIP failed".to_string()
                }
            },
        );
    let _ = std::fs::remove_file(archive);
    let bytes = bytes?;
    let client = crate::http_client::parity_client(Duration::from_secs(30))?;
    let mut request = rightkit_http::Request::post(upload_url);
    for (name, value) in diagnostics_upload_headers(app_version, feedback_id, submission_id) {
        request = request.header(name, value);
    }
    let request = request.body(bytes);
    let response =
        crate::http_client::send_head(&client, &request, true, "diagnostics send failed")?;
    accepted_report_id(
        response.status,
        response.header(&header_name("report-id")),
        "diagnostics",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_version() -> &'static str {
        "9.4.1"
    }

    #[test]
    fn the_configured_endpoint_and_app_version_reach_every_request() {
        configure_feedback_endpoint(FeedbackEndpoint {
            url: "https://feedback.example.invalid/v1",
            header_prefix: "x-host-",
        });
        configure_feedback_app_version(host_version);
        let payload = feedback_payload("It works", Some("me@example.invalid"), "sub-1");
        assert_eq!(payload["app_version"], "9.4.1");
        assert_eq!(payload["install_id"], "sub-1");
        assert_eq!(payload["message"], "It works");
        assert_eq!(payload["contact"], "me@example.invalid");
        assert_eq!(payload["schema_version"], 1);
        let headers = diagnostics_upload_headers("9.4.1", Some("report-7"), Some("sub-1"));
        let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "content-type",
                "x-host-occurred-at",
                "x-host-app-version",
                "x-host-platform",
                "x-host-install-id",
                "x-host-feedback-id",
            ]
        );
        assert_eq!(header_name("report-id"), "x-host-report-id");
    }

    #[test]
    fn invalid_feedback_is_refused_before_any_request() {
        assert_eq!(
            submit_feedback("   ", None, "sub-2"),
            Err("feedback message is empty".to_string())
        );
        let long = "a".repeat(MAX_FEEDBACK_MESSAGE_CHARS + 1);
        assert_eq!(
            submit_feedback(&long, None, "sub-2"),
            Err(format!(
                "feedback message exceeds {MAX_FEEDBACK_MESSAGE_CHARS} chars"
            ))
        );
        let contact = "c".repeat(MAX_FEEDBACK_CONTACT_CHARS + 1);
        assert_eq!(
            submit_feedback("fine", Some(&contact), "sub-2"),
            Err(format!(
                "contact exceeds {MAX_FEEDBACK_CONTACT_CHARS} chars"
            ))
        );
    }

    #[test]
    fn only_a_202_with_a_report_id_is_accepted() {
        assert_eq!(
            accepted_report_id(202, Some("r-1"), "feedback"),
            Ok("r-1".to_string())
        );
        assert_eq!(
            accepted_report_id(202, None, "feedback"),
            Err("feedback endpoint omitted report ID".to_string())
        );
        assert_eq!(
            accepted_report_id(200, Some("r-1"), "feedback"),
            Err("feedback endpoint returned 200 OK".to_string())
        );
        assert_eq!(
            accepted_report_id(500, Some("r-1"), "diagnostics"),
            Err("diagnostics endpoint returned 500 Internal Server Error".to_string())
        );
    }

    #[test]
    fn the_note_and_its_diagnostics_share_one_submission_id() {
        let seen = std::cell::RefCell::new(Vec::new());
        let result = attach_diagnostics(
            "sub-9",
            |id| {
                seen.borrow_mut().push(format!("note {id}"));
                Ok("report-9".to_string())
            },
            |report, id| {
                seen.borrow_mut().push(format!("diagnostics {report} {id}"));
                Ok("diag-1".to_string())
            },
            |_, _| seen.borrow_mut().push("failure".to_string()),
        );
        assert_eq!(result, Ok("report-9".to_string()));
        assert_eq!(*seen.borrow(), ["note sub-9", "diagnostics report-9 sub-9"]);
    }

    #[test]
    fn a_diagnostics_failure_is_reported_and_never_fails_the_note() {
        let failures = std::cell::RefCell::new(Vec::new());
        let result = attach_diagnostics(
            "sub-10",
            |_| Ok("report-10".to_string()),
            |_, _| Err("diagnostics endpoint returned 413 Payload Too Large".to_string()),
            |report, error| {
                failures
                    .borrow_mut()
                    .push((report.to_string(), error.to_string()))
            },
        );
        assert_eq!(result, Ok("report-10".to_string()));
        assert_eq!(
            *failures.borrow(),
            [(
                "report-10".to_string(),
                "diagnostics endpoint returned 413 Payload Too Large".to_string()
            )]
        );
    }

    #[test]
    fn a_refused_note_sends_no_diagnostics() {
        let calls = std::cell::Cell::new(0);
        let result = attach_diagnostics(
            "sub-11",
            |_| Err("feedback endpoint returned 503 Service Unavailable".to_string()),
            |_, _| {
                calls.set(calls.get() + 1);
                Ok(String::new())
            },
            |_, _| calls.set(calls.get() + 1),
        );
        assert_eq!(
            result,
            Err("feedback endpoint returned 503 Service Unavailable".to_string())
        );
        assert_eq!(calls.get(), 0);
    }
}
