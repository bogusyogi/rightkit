//! The renderer crash sink over `rightkit-crash`, without host services (feature `crash`).
//!
//! `@rightkit/logs` `installWindowCrashCapture` sends each webview error to the command
//! `rightkit_crash_window_error`. Six apps hand-wrote it because the shell's own sink needed the whole
//! `host-services` stack. This module registers the same command once for an app that only wants the
//! sink: the app configures the native recording once with [`install`], and [`crate::handler!`] lists
//! the command whenever feature `crash` is on.
//!
//! ```ignore
//! let config = CrashConfig::new("MyApp", env!("CARGO_PKG_VERSION"), app_data.join("crashes"));
//! crash_commands::install(app.handle(), config, WindowErrorGate::default());   // in the app's setup
//! // invoke_handler: rightkit_tauri_shell::handler![...]                      // lists the sink itself
//! ```
//!
//! # Who may report, and where the report goes
//!
//! [`crash_route`] picks one of three answers for each call:
//!
//! * [`CrashRoute::Host`]: host services are installed and a `crate::host::CrashHostService` is
//!   registered. The central caller policy decides who may report and the owner's service redacts and
//!   rate-limits, exactly as before this module existed. It wins over a sink.
//! * [`CrashRoute::Sink`]: a [`CrashSink`] is managed ([`install`]). The caller must pass the sink's
//!   [`SinkCaller`] rule (by default an app webview, [`crate::caller_gate::require_app_caller`]); the
//!   sink then records on a blocking thread.
//! * [`CrashRoute::Unsupported`]: neither. The command answers `unsupported`, never a silent success.
//!
//! The renderer is untrusted: `rightkit-crash` bounds, scrubs and rate-limits every report
//! ([`WindowErrorGate`]), and nothing is returned to the page.

use rightkit_crash::{record_window_error, CrashConfig, WindowErrorGate, WindowErrorReport};
use tauri::{AppHandle, Manager, Runtime, Webview, Wry};

use crate::error::ShellError;

/// Which webviews a [`CrashSink`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SinkCaller {
    /// Only an app webview ([`crate::caller_gate::require_app_caller`]).
    #[default]
    AppWebview,
    /// Every webview the capability ACL lets reach the command.
    AnyWebview,
}

type RecordHook = Box<dyn Fn(&WindowErrorReport) + Send + Sync>;

/// The native recording of renderer errors: the crash configuration (where reports go and what is
/// redacted) and the rate limit shared by every report of the process.
pub struct CrashSink {
    config: CrashConfig,
    gate: WindowErrorGate,
    caller: SinkCaller,
    on_record: Option<RecordHook>,
}

impl CrashSink {
    pub fn new(config: CrashConfig, gate: WindowErrorGate) -> Self {
        Self {
            config,
            gate,
            caller: SinkCaller::default(),
            on_record: None,
        }
    }

    /// Replace the caller rule.
    pub fn with_caller(mut self, caller: SinkCaller) -> Self {
        self.caller = caller;
        self
    }

    /// The caller rule.
    pub fn caller(&self) -> SinkCaller {
        self.caller
    }

    /// Replace the rate limit.
    pub fn with_gate(mut self, gate: WindowErrorGate) -> Self {
        self.gate = gate;
        self
    }

    /// Call `hook` after each report, also one the rate limit refused, for the host's own log. The
    /// report is untrusted: log [`WindowErrorReport::kind_name`], not its text.
    pub fn with_on_record(
        mut self,
        hook: impl Fn(&WindowErrorReport) + Send + Sync + 'static,
    ) -> Self {
        self.on_record = Some(Box::new(hook));
        self
    }

    /// Record one renderer error as a window crash report, unless the gate refuses it. No path or
    /// recording state is returned to the renderer.
    pub fn record(&self, report: WindowErrorReport) {
        let _ = record_window_error(&self.config, &self.gate, &report);
        if let Some(hook) = &self.on_record {
            hook(&report);
        }
    }
}

/// Manage a [`CrashSink`] for the command. `false` when one was already installed (the first one
/// stays).
pub fn install<R: Runtime>(app: &AppHandle<R>, config: CrashConfig, gate: WindowErrorGate) -> bool {
    install_sink(app, CrashSink::new(config, gate))
}

/// [`install`] with a [`CrashSink`] the host built, for one with its own [`SinkCaller`] rule or
/// [`CrashSink::with_on_record`] hook.
pub fn install_sink<R: Runtime>(app: &AppHandle<R>, sink: CrashSink) -> bool {
    app.manage(sink)
}

/// Which owner takes a renderer error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashRoute {
    /// The host crash service, behind the central caller policy.
    Host,
    /// The managed [`CrashSink`], behind the app caller gate.
    Sink,
    /// Nothing is registered.
    Unsupported,
}

/// The route for what is registered. The host service wins, so an app that registered one keeps the
/// owner's caller policy even when it also installed a sink.
pub fn crash_route(host_registered: bool, sink_registered: bool) -> CrashRoute {
    if host_registered {
        CrashRoute::Host
    } else if sink_registered {
        CrashRoute::Sink
    } else {
        CrashRoute::Unsupported
    }
}

/// The route for the state `app` manages. A host route needs host services installed with a
/// `crate::host::CrashHostService` registered (feature `host-services`); without that feature it is
/// never taken.
pub fn route_for<R: Runtime>(app: &AppHandle<R>) -> CrashRoute {
    crash_route(host_registered(app), app.try_state::<CrashSink>().is_some())
}

#[cfg(feature = "host-services")]
fn host_registered<R: Runtime>(app: &AppHandle<R>) -> bool {
    use crate::host::{CrashHostService, HostServices, ServiceId};
    app.try_state::<HostServices>()
        .is_some_and(|host| host.service::<CrashHostService>(ServiceId::CRASH).is_some())
}

#[cfg(not(feature = "host-services"))]
fn host_registered<R: Runtime>(_app: &AppHandle<R>) -> bool {
    false
}

/// What the caller check chose: the owner that records the report.
enum Target {
    #[cfg(feature = "host-services")]
    Host(std::sync::Arc<crate::host::CrashHostService>),
    Sink,
}

/// Check the caller for the route `route_for` picks, and only then hand back the recorder.
fn crash_service(webview: &Webview<Wry>, action: &str) -> Result<Target, ShellError> {
    match route_for(webview.app_handle()) {
        #[cfg(feature = "host-services")]
        CrashRoute::Host => crate::host::crash::crash_service(webview, action)
            .map(Target::Host)
            .map_err(from_host),
        #[cfg(not(feature = "host-services"))]
        CrashRoute::Host => {
            let _ = action;
            Err(not_configured())
        }
        CrashRoute::Sink => {
            if webview.state::<CrashSink>().caller() == SinkCaller::AppWebview {
                crate::caller_gate::require_app_caller(webview)?;
            }
            Ok(Target::Sink)
        }
        CrashRoute::Unsupported => Err(not_configured()),
    }
}

fn not_configured() -> ShellError {
    ShellError::Unsupported("renderer crash capture is not configured".into())
}

/// A host refusal in the shell's error type. The wire shape is the same: `{ code, message }`.
#[cfg(feature = "host-services")]
fn from_host(error: crate::host::HostError) -> ShellError {
    match error.code {
        "permission_denied" => ShellError::PermissionDenied(error.message),
        "unsupported" => ShellError::Unsupported(error.message),
        "invalid" => ShellError::Invalid(error.message),
        _ => ShellError::Other(error.message),
    }
}

/// Record one renderer error (`{ report }`). Nothing is returned to the page.
#[tauri::command]
pub async fn rightkit_crash_window_error(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    report: WindowErrorReport,
) -> Result<(), ShellError> {
    let target = crash_service(&webview, "window_error")?;
    tauri::async_runtime::spawn_blocking(move || match target {
        #[cfg(feature = "host-services")]
        Target::Host(service) => service.record(report),
        Target::Sink => app.state::<CrashSink>().record(report),
    })
    .await
    .map_err(|e| ShellError::Other(e.to_string()))
}

#[cfg(test)]
mod caller_tests {
    use super::*;

    #[test]
    fn a_sink_accepts_only_app_webviews_unless_told_otherwise() {
        let sink = CrashSink::new(
            CrashConfig::new("test", "0.0.0", std::env::temp_dir()),
            WindowErrorGate::default(),
        );
        assert_eq!(sink.caller(), SinkCaller::AppWebview);
        assert_eq!(
            sink.with_caller(SinkCaller::AnyWebview).caller(),
            SinkCaller::AnyWebview
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    type Captured = Arc<Mutex<Vec<serde_json::Value>>>;

    /// A configuration that hands each report to a capture instead of writing a file.
    fn capturing_config() -> (CrashConfig, Captured) {
        let out: Captured = Arc::default();
        let sink_out = Arc::clone(&out);
        let config = CrashConfig::new("DemoApp", "1.2.3", std::env::temp_dir())
            .write_report_file(false)
            .with_sink(move |report| sink_out.lock().unwrap().push(report));
        (config, out)
    }

    fn report(kind: &str, message: &str) -> WindowErrorReport {
        WindowErrorReport {
            kind: kind.into(),
            message: message.into(),
            stack: "at main (app://index.js:1:1)".into(),
            source: Some("app://index.js:1:1".into()),
        }
    }

    #[test]
    fn the_sink_records_one_window_report_for_a_renderer_error() {
        let (config, out) = capturing_config();
        let sink = CrashSink::new(config, WindowErrorGate::default());

        sink.record(report("error", "boom"));

        let got = out.lock().unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["kind"], "window_error");
        assert_eq!(got[0]["process_kind"], "window");
        assert_eq!(got[0]["message"], "boom");
    }

    #[test]
    fn an_unhandled_rejection_is_recorded_as_a_window_rejection() {
        let (config, out) = capturing_config();
        let sink = CrashSink::new(config, WindowErrorGate::default());

        sink.record(report("unhandledrejection", "nope"));

        assert_eq!(out.lock().unwrap()[0]["kind"], "window_rejection");
    }

    #[test]
    fn a_burst_beyond_the_gate_limit_is_rate_limited() {
        let (config, out) = capturing_config();
        // Two per minute, ten for the process: the third report of a burst is refused.
        let gate = WindowErrorGate::new(Duration::from_secs(60), 2, 10);
        let sink = CrashSink::new(config, gate);

        for n in 0..6 {
            sink.record(report("error", &format!("burst {n}")));
        }

        let got = out.lock().unwrap();
        assert_eq!(got.len(), 2, "only the gate's limit is recorded: {got:?}");
        assert_eq!(got[0]["message"], "burst 0");
        assert_eq!(got[1]["message"], "burst 1");
    }

    #[test]
    fn with_gate_replaces_the_rate_limit() {
        let (config, out) = capturing_config();
        let sink = CrashSink::new(config, WindowErrorGate::default())
            .with_gate(WindowErrorGate::new(Duration::from_secs(60), 1, 1));

        sink.record(report("error", "first"));
        sink.record(report("error", "second"));

        assert_eq!(out.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_record_hook_hears_every_report_also_a_rate_limited_one() {
        let (config, out) = capturing_config();
        let heard: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let log = Arc::clone(&heard);
        let gate = WindowErrorGate::new(Duration::from_secs(60), 1, 1);
        let sink = CrashSink::new(config, gate)
            .with_on_record(move |report| log.lock().unwrap().push(report.kind_name()));

        sink.record(report("error", "first"));
        sink.record(report("unhandledrejection", "second"));

        assert_eq!(out.lock().unwrap().len(), 1);
        assert_eq!(*heard.lock().unwrap(), ["error", "unhandledrejection"]);
    }

    #[test]
    fn a_host_service_wins_then_a_sink_then_nothing_is_unsupported() {
        assert_eq!(crash_route(true, true), CrashRoute::Host);
        assert_eq!(crash_route(true, false), CrashRoute::Host);
        assert_eq!(crash_route(false, true), CrashRoute::Sink);
        assert_eq!(crash_route(false, false), CrashRoute::Unsupported);
    }
}
