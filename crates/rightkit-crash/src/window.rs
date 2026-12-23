//! Renderer and webview error capture (opt-in feature `window-errors`).
//!
//! The JavaScript side (`@rightkit/logs` `installWindowCrashCapture`) scrubs and rate-limits
//! `window.onerror` and `unhandledrejection` events and sends them to an app-registered Tauri
//! command. That command calls [`record_window_error`], which records a [`crate::CrashReport`]
//! with `process_kind = window` through [`crate::record_report`], so the owner scrub, known-secret
//! redaction, retention and sink all apply. The Rust side bounds and rate-limits again because
//! the webview is not a trusted caller. Nothing is recorded unless the app wires the command.

use crate::hook::{record_report, CrashConfig, ProcessKind};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Largest message accepted from the webview, in characters.
pub const MAX_WINDOW_MESSAGE_CHARS: usize = 1_000;
/// Largest stack accepted from the webview, in bytes.
pub const MAX_WINDOW_STACK_BYTES: usize = 8 * 1024;
const MAX_SOURCE_CHARS: usize = 120;

/// One renderer error as sent by the webview. Untrusted: every field is bounded and scrubbed.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WindowErrorReport {
    /// `error` or `unhandledrejection`; anything else is recorded as `error`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub stack: String,
    /// Script file name and position, if the browser gave one. Never a full URL with a query.
    #[serde(default)]
    pub source: Option<String>,
}

impl WindowErrorReport {
    /// `unhandledrejection` for a rejection report, `error` for anything else.
    pub fn kind_name(&self) -> &'static str {
        if self.kind == "unhandledrejection" {
            "unhandledrejection"
        } else {
            "error"
        }
    }
}

/// Rate limit for webview reports: at most `max_per_window` in any `window`, and `max_total` for
/// the life of the gate (the process). Share one gate for the whole app.
#[derive(Debug)]
pub struct WindowErrorGate {
    window: Duration,
    max_per_window: u32,
    max_total: u32,
    state: Mutex<GateState>,
}

#[derive(Debug)]
struct GateState {
    started: Option<Instant>,
    in_window: u32,
    total: u32,
}

impl Default for WindowErrorGate {
    fn default() -> Self {
        Self::new(Duration::from_secs(60), 5, 25)
    }
}

impl WindowErrorGate {
    pub fn new(window: Duration, max_per_window: u32, max_total: u32) -> Self {
        Self {
            window,
            max_per_window,
            max_total,
            state: Mutex::new(GateState {
                started: None,
                in_window: 0,
                total: 0,
            }),
        }
    }

    /// Whether one more report may be recorded now. Counts it when it may.
    pub fn allow(&self) -> bool {
        self.allow_at(Instant::now())
    }

    pub(crate) fn allow_at(&self, now: Instant) -> bool {
        let mut s = match self.state.lock() {
            Ok(s) => s,
            Err(poisoned) => poisoned.into_inner(),
        };
        if s.total >= self.max_total {
            return false;
        }
        match s.started {
            Some(start) if now.saturating_duration_since(start) < self.window => {}
            _ => {
                s.started = Some(now);
                s.in_window = 0;
            }
        }
        if s.in_window >= self.max_per_window {
            return false;
        }
        s.in_window += 1;
        s.total += 1;
        true
    }
}

const OMITTED_MESSAGE: &str = "[oversized window message omitted]";
const OMITTED_STACK: &str = "[oversized window stack omitted]";
const OMITTED_SOURCE: &str = "[oversized window source omitted]";

// Never truncate before scrubbing: a partial credential may evade both pattern & known-value
// redaction. Inspect only enough input to reject an oversized field, then scrub accepted input.
fn bounded_message(text: &str) -> &str {
    if text.chars().nth(MAX_WINDOW_MESSAGE_CHARS).is_some() {
        OMITTED_MESSAGE
    } else {
        text
    }
}

fn bounded_stack(text: &str) -> &str {
    if text.len() > MAX_WINDOW_STACK_BYTES {
        OMITTED_STACK
    } else {
        text
    }
}

fn bounded_source(text: &str) -> &str {
    for (count, ch) in text.chars().take(MAX_SOURCE_CHARS + 1).enumerate() {
        if ch == '?' || ch == '#' {
            // Removing a suffix could expose a fragment of a configured secret.
            return OMITTED_SOURCE;
        }
        if count == MAX_SOURCE_CHARS {
            return OMITTED_SOURCE;
        }
    }
    text
}

/// Record one renderer error as a window crash report. Returns the report path, or `None` when
/// the gate refused it, recording is off, or nothing could be written. The report kind is
/// `window_error` or `window_rejection`; `process_kind` is always `window`.
pub fn record_window_error(
    config: &CrashConfig,
    gate: &WindowErrorGate,
    report: &WindowErrorReport,
) -> Option<PathBuf> {
    if !gate.allow() {
        return None;
    }
    let kind = if report.kind == "unhandledrejection" {
        "window_rejection"
    } else {
        "window_error"
    };
    let message = bounded_message(&report.message);
    let stack = bounded_stack(&report.stack);
    let source = report.source.as_deref().map(bounded_source);
    let mut config = config.clone().process_kind(ProcessKind::Window);
    // A JS error is not a process crash: never take a native sample/minidump per renderer error.
    config.native_capture = crate::NativeCapture::Off;
    record_report(&config, kind, message, source, "webview", stack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        crate::test_support::SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn config_with_sink(out: Arc<Mutex<Vec<serde_json::Value>>>) -> CrashConfig {
        CrashConfig::new("t", "1.0.0", std::env::temp_dir())
            .write_report_file(false)
            .with_sink(move |v| out.lock().unwrap().push(v))
    }

    #[test]
    fn gate_limits_per_window_and_total() {
        let gate = WindowErrorGate::new(Duration::from_secs(10), 2, 3);
        let t0 = Instant::now();
        assert!(gate.allow_at(t0));
        assert!(gate.allow_at(t0));
        assert!(!gate.allow_at(t0 + Duration::from_secs(1)));
        assert!(gate.allow_at(t0 + Duration::from_secs(11)));
        assert!(!gate.allow_at(t0 + Duration::from_secs(30)), "total cap");
    }

    #[test]
    fn records_window_report_scrubbed_and_capped() {
        let _serial = serial();
        let out = Arc::new(Mutex::new(Vec::new()));
        let config = config_with_sink(out.clone()).redact_values(vec!["hunter2-secret".into()]);
        let gate = WindowErrorGate::default();
        let report = WindowErrorReport {
            kind: "unhandledrejection".into(),
            message: format!("bad hunter2-secret {}", "x".repeat(5_000)),
            stack: "y".repeat(100_000),
            source: Some("app://index.js?token=abc#frag".into()),
        };
        record_window_error(&config, &gate, &report);
        let got = out.lock().unwrap();
        assert_eq!(got.len(), 1);
        let v = &got[0];
        assert_eq!(v["kind"], "window_rejection");
        assert_eq!(v["process_kind"], "window");
        assert_eq!(v["location"], OMITTED_SOURCE);
        let message = v["message"].as_str().unwrap();
        assert!(!message.contains("hunter2-secret"));
        assert!(message.chars().count() <= MAX_WINDOW_MESSAGE_CHARS);
        assert!(v["backtrace"].as_str().unwrap().len() <= MAX_WINDOW_STACK_BYTES + 16);
    }

    #[test]
    fn cap_straddling_credentials_are_omitted_in_every_field() {
        let _serial = serial();
        for (secret, known) in [
            ("0123456789abcdef0123456789abcdef", false),
            ("known/private/credential/value", true),
        ] {
            let out = Arc::new(Mutex::new(Vec::new()));
            let config = config_with_sink(out.clone()).redact_values(if known {
                vec![secret.into()]
            } else {
                Vec::new()
            });
            // One final character lies beyond each cap. Prefix truncation would expose a
            // credential fragment, including opaque hex shorter than the pattern threshold.
            let report = WindowErrorReport {
                message: format!(
                    "{}{}",
                    " ".repeat(MAX_WINDOW_MESSAGE_CHARS - secret.len() + 1),
                    secret
                ),
                stack: format!(
                    "{}{}",
                    " ".repeat(MAX_WINDOW_STACK_BYTES - secret.len() + 1),
                    secret
                ),
                source: Some(format!(
                    "{}{}",
                    " ".repeat(MAX_SOURCE_CHARS - secret.len() + 1),
                    secret
                )),
                ..Default::default()
            };
            record_window_error(&config, &WindowErrorGate::default(), &report);
            let got = out.lock().unwrap();
            assert_eq!(got[0]["message"], OMITTED_MESSAGE);
            assert_eq!(got[0]["backtrace"], OMITTED_STACK);
            assert_eq!(got[0]["location"], OMITTED_SOURCE);
            assert!(!got[0].to_string().contains(&secret[..secret.len() - 1]));
        }
    }

    #[test]
    fn accepted_fields_remain_intact_then_are_scrubbed() {
        let _serial = serial();
        let out = Arc::new(Mutex::new(Vec::new()));
        let secret = "private/credential";
        let config = config_with_sink(out.clone()).redact_values(vec![secret.into()]);
        let report = WindowErrorReport {
            message: format!("failure {secret}"),
            stack: format!("frame {secret}"),
            source: Some(format!("app://{secret}")),
            ..Default::default()
        };
        record_window_error(&config, &WindowErrorGate::default(), &report);
        let got = out.lock().unwrap();
        assert_eq!(got[0]["message"], "failure [redacted]");
        assert_eq!(got[0]["backtrace"], "frame [redacted]");
        assert_eq!(got[0]["location"], "app://[redacted]");
    }

    #[test]
    fn source_delimiters_do_not_expose_known_secret_prefixes() {
        let _serial = serial();
        for delimiter in ['?', '#'] {
            let out = Arc::new(Mutex::new(Vec::new()));
            let secret = format!("known/private{delimiter}credential/value");
            let config = config_with_sink(out.clone()).redact_values(vec![secret.clone()]);
            let report = WindowErrorReport {
                source: Some(format!("app://{secret}")),
                ..Default::default()
            };
            record_window_error(&config, &WindowErrorGate::default(), &report);
            let got = out.lock().unwrap();
            assert_eq!(got[0]["location"], OMITTED_SOURCE);
            assert!(!got[0].to_string().contains("known/private"));
        }
    }

    #[test]
    fn bounds_preserve_utf8_and_accept_exact_caps() {
        let message = "é".repeat(MAX_WINDOW_MESSAGE_CHARS);
        assert_eq!(bounded_message(&message), message);
        assert_eq!(bounded_message(&format!("{message}é")), OMITTED_MESSAGE);
        let stack = "é".repeat(MAX_WINDOW_STACK_BYTES / 2);
        assert_eq!(bounded_stack(&stack), stack);
        assert_eq!(bounded_stack(&format!("{stack}é")), OMITTED_STACK);
        let source = "é".repeat(MAX_SOURCE_CHARS);
        assert_eq!(bounded_source(&source), source);
        assert_eq!(bounded_source(&format!("{source}é")), OMITTED_SOURCE);
    }

    #[test]
    fn window_error_never_captures_native() {
        let _serial = serial();
        let out = Arc::new(Mutex::new(Vec::new()));
        let mut config = config_with_sink(out.clone());
        config.native_capture = crate::NativeCapture::Auto;
        record_window_error(
            &config,
            &WindowErrorGate::default(),
            &WindowErrorReport::default(),
        );
        let got = out.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0]["native_artifacts"]
            .as_array()
            .is_none_or(|a| a.is_empty()));
        assert!(got[0]["native_capture_note"].is_null());
    }

    #[test]
    fn unknown_kind_is_window_error() {
        let _serial = serial();
        let out = Arc::new(Mutex::new(Vec::new()));
        let config = config_with_sink(out.clone());
        let report = WindowErrorReport {
            kind: "../../etc".into(),
            ..Default::default()
        };
        record_window_error(&config, &WindowErrorGate::default(), &report);
        assert_eq!(out.lock().unwrap()[0]["kind"], "window_error");
    }

    #[test]
    fn refused_report_writes_nothing() {
        let _serial = serial();
        let out = Arc::new(Mutex::new(Vec::new()));
        let config = config_with_sink(out.clone());
        let gate = WindowErrorGate::new(Duration::from_secs(60), 1, 10);
        let report = WindowErrorReport::default();
        record_window_error(&config, &gate, &report);
        record_window_error(&config, &gate, &report);
        assert_eq!(
            out.lock().unwrap().len(),
            1,
            "second report is rate limited"
        );
    }
}
