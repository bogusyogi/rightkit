//! One-line summaries of a report for a host's own log. They carry no message text and no stack.

use serde_json::Value;
use std::panic::PanicHookInfo;

/// `file:line` of a panic, empty when the panic carries none.
pub fn panic_location(info: &PanicHookInfo<'_>) -> String {
    info.location()
        .map_or_else(String::new, |at| format!("{}:{}", at.file(), at.line()))
}

/// Puts a panic hook in front of those installed so far: a panic on a thread `contained` names
/// is only logged, as `("error", "panic", [thread, at])` with `thread` as its name; every other
/// panic goes on to the earlier hooks.
pub fn contain_panics(
    contained: fn() -> bool,
    thread: &'static str,
    log: fn(&str, &str, &[(&str, &str)]),
) {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if contained() {
            let at = panic_location(info);
            log("error", "panic", &[("thread", thread), ("at", &at)]);
            return;
        }
        earlier(info);
    }));
}

/// `thread=<t> loc=<l> msg_len=<n>` for a panic report; the message is counted, never copied.
pub fn panic_log_line(report: &Value) -> String {
    let field = |name: &str| report.get(name).and_then(|v| v.as_str()).unwrap_or("");
    format!(
        "thread={} loc={} msg_len={}",
        field("thread"),
        field("location"),
        field("message").chars().count()
    )
}

/// The thread and location of a panic report, for a host's structured log; no message text.
pub fn report_place(report: &Value) -> Value {
    serde_json::json!({
        "thread": report["thread"],
        "location": report["location"],
    })
}

/// `kind=window_error` or `kind=window_rejection` for a renderer report; any other kind reads as
/// `window_error`.
pub fn window_error_log_line(report: &Value) -> String {
    let kind = match report.get("kind").and_then(|v| v.as_str()) {
        Some("window_rejection") => "window_rejection",
        _ => "window_error",
    };
    format!("kind={kind}")
}

/// The event and fields a host logs for a renderer report: `web.unhandled_rejection` for a
/// rejected promise, else `web.uncaught_error`. `surface` names the host's window.
pub fn window_log_entry(report: &Value, surface: &str) -> (&'static str, Value) {
    let name = match report["kind"].as_str() {
        Some("window_rejection") => "web.unhandled_rejection",
        _ => "web.uncaught_error",
    };
    let fields = serde_json::json!({
        "surface": surface,
        "kind": report["kind"],
        "location": report["location"],
    });
    (name, fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_renderer_report_is_logged_by_kind_without_its_message() {
        let report = json!({"kind": "window_rejection", "location": "a.js:1", "message": "secret"});
        assert_eq!(
            window_log_entry(&report, "main"),
            (
                "web.unhandled_rejection",
                json!({"surface": "main", "kind": "window_rejection", "location": "a.js:1"})
            )
        );
        assert_eq!(
            window_log_entry(&json!({"kind": "window_error"}), "main").0,
            "web.uncaught_error"
        );
    }

    #[test]
    fn lines_carry_no_message_text() {
        let report =
            json!({"thread": "main", "location": "a.rs:1", "message": "secret", "kind": "x"});
        assert_eq!(panic_log_line(&report), "thread=main loc=a.rs:1 msg_len=6");
        assert_eq!(
            report_place(&report),
            json!({"thread": "main", "location": "a.rs:1"})
        );
        assert_eq!(window_error_log_line(&report), "kind=window_error");
        assert_eq!(
            window_error_log_line(&json!({"kind": "window_rejection"})),
            "kind=window_rejection"
        );
    }
}
