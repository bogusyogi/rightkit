//! Route the window-query helper's diagnostics to a host's log with closed values only.

use std::sync::OnceLock;

static SINK: OnceLock<fn(&str, &str)> = OnceLock::new();

fn code(value: &str) -> &str {
    let closed = !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_');
    if closed {
        value
    } else {
        "unrecognized"
    }
}

fn forward(phase: &str, pid: u32, detail: &str) {
    if let Some(sink) = SINK.get() {
        sink(
            "window_query_helper",
            &format!("phase={} pid={pid} detail={}", code(phase), code(detail)),
        );
    }
}

/// Log each diagnostic as `window_query_helper` through `sink`. The first sink stays.
pub fn log_window_queries_to(sink: fn(&str, &str)) {
    let _ = SINK.set(sink);
    super::set_window_query_diagnostic_hook(forward);
}
