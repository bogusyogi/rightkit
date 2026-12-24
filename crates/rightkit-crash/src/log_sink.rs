//! The crash configuration of an app whose crash record is one scrubbed line in its own log: no
//! report file, no backtrace, no stack, thread or process id.

use std::path::PathBuf;

use serde_json::Value;

use crate::CrashConfig;

/// A [`CrashConfig`] that hands each report to `record` as `(event, line)`. The event is
/// `renderer_crash` for a window report and `rust_panic` otherwise; the line is the message and
/// `file:line`, scrubbed, with quoted text removed. Nothing is written to `crash_dir`.
pub fn log_line_config(
    app_name: impl Into<String>,
    app_version: impl Into<String>,
    crash_dir: impl Into<PathBuf>,
    record: impl Fn(&'static str, String) + Send + Sync + 'static,
) -> CrashConfig {
    CrashConfig::new(app_name, app_version, crash_dir)
        .write_report_file(false)
        .capture_backtrace(false)
        .with_sink(move |report: Value| {
            let (event, line) = log_line(&report);
            record(event, line);
        })
}

fn log_line(report: &Value) -> (&'static str, String) {
    let text = |key: &str| report.get(key).and_then(Value::as_str).unwrap_or_default();
    // A report's location is `file:line:column`; the line keeps `file:line`.
    let location = text("location");
    let location = location.rsplit_once(':').map_or(location, |(line, _)| line);
    // A panic message can quote user content and paths carry the account name; the line is what a
    // diagnostics export shares, so scrub both.
    let line = rightkit_logs::redact_quoted(&rightkit_logs::scrub_text(&format!(
        "{} at {location}",
        text("message")
    )));
    let event = if text("process_kind") == "window" {
        "renderer_crash"
    } else {
        "rust_panic"
    };
    (event, line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_line_drops_the_column_quoted_text_and_the_account_name() {
        let (event, line) = log_line(&json!({
            "message": "cannot read \"a private sentence\" under /Users/ada/notes",
            "location": "src/open.rs:12:9",
            "backtrace": "frame",
        }));
        assert_eq!(event, "rust_panic");
        assert!(line.ends_with(" at src/open.rs:12"), "{line}");
        for kept_out in ["private sentence", "/Users/ada", "frame", ":12:9"] {
            assert!(!line.contains(kept_out), "{line}");
        }
    }

    #[test]
    fn a_window_report_is_a_renderer_crash() {
        let (event, _) = log_line(&json!({ "message": "boom", "process_kind": "window" }));
        assert_eq!(event, "renderer_crash");
    }
}
