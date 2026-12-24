//! Small steps of an app's `run()` that carry logic: the onboarding and model gate, logged thread
//! spawns, the deferred launch splash, renderer readiness, and the log lines of the webview,
//! page-load and hang watchers. Every line goes through the host's sink.

use crate::hub_window::EventSink;
use crate::idle::{IdleFailure, IdleTransition};
use crate::startup::{
    HubStartupWording, LegalGateLatch, Line, ParkMode, ReadinessPark, SplashPlan,
};
use tauri::webview::PageLoadPayload;
use tauri::{AppHandle, Runtime, Webview, WebviewWindow};

/// The log lines of [`run_gated`]: one event, one detail per reason the gate is held.
#[derive(Debug, Clone, Copy)]
pub struct GateLines {
    pub event: &'static str,
    pub waiting_onboarding: &'static str,
    pub waiting_models: &'static str,
}

/// Run `open` once onboarding is complete and the runtime models are present; otherwise log why
/// not. Onboarding is reported first.
pub fn run_gated(
    onboarding_complete: bool,
    runtime_ready: bool,
    lines: GateLines,
    sink: EventSink,
    open: impl FnOnce(),
) {
    if !onboarding_complete {
        sink(lines.event, lines.waiting_onboarding);
    } else if !runtime_ready {
        sink(lines.event, lines.waiting_models);
    } else {
        open();
    }
}

/// Run `work` on a named thread; a spawn failure is logged as `failed_event` and the work is skipped.
pub fn spawn_logged(
    name: &str,
    failed_event: &str,
    sink: EventSink,
    work: impl FnOnce() + Send + 'static,
) {
    if let Err(error) = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(work)
    {
        sink(failed_event, &error.to_string());
    }
}

/// Run a startup crash recovery, logging its start, its failure (as `error_event`) and its duration.
pub fn run_logged_recovery(
    worker: &str,
    error_event: &str,
    sink: EventSink,
    recover: impl FnOnce() -> Result<(), String>,
) {
    let started = std::time::Instant::now();
    sink("startup_recovery_started", &format!("worker={worker}"));
    let outcome = if let Err(error) = recover() {
        sink(error_event, &error);
        "error"
    } else {
        "ok"
    };
    sink(
        "startup_recovery_completed",
        &format!(
            "outcome={outcome} elapsed_ms={}",
            started.elapsed().as_millis()
        ),
    );
}

/// Carry out a [`SplashPlan`]: `show(visible)` when the splash is wanted, then hold `latch` and log
/// `deferred` when it waits for the legal acceptance.
pub fn present_splash(
    plan: SplashPlan,
    latch: &LegalGateLatch,
    deferred: Line,
    sink: EventSink,
    show: impl FnOnce(bool),
) {
    if plan.build {
        show(plan.visible);
    }
    if plan.hold_for_legal_gate {
        latch.hold();
        sink(deferred.0, deferred.1);
    }
}

/// A renderer surface of window `label` reported ready: mark it and park the hidden window when it
/// was the last one. An unknown surface name is an error.
pub fn report_surface_ready<R: Runtime>(
    park: &ReadinessPark,
    app: &AppHandle<R>,
    label: &str,
    surface: &str,
    suspend: &dyn Fn(&WebviewWindow<R>),
    wording: &HubStartupWording,
    sink: EventSink,
) -> Result<(), String> {
    if !park.mark(surface) {
        return Err(format!("unknown {label} readiness surface: {surface}"));
    }
    wording.report_park(park.try_park(app, label, suspend), sink);
    Ok(())
}

/// [`report_surface_ready`] for a [`ParkMode`]: a window parked at once waits for no surface, so
/// its report is accepted and ignored.
pub fn report_surface_ready_in<R: Runtime>(
    mode: ParkMode<'_>,
    app: &AppHandle<R>,
    label: &str,
    surface: &str,
    suspend: &dyn Fn(&WebviewWindow<R>),
    wording: &HubStartupWording,
    sink: EventSink,
) -> Result<(), String> {
    match mode {
        ParkMode::Immediate => Ok(()),
        ParkMode::Readiness(park) => {
            report_surface_ready(park, app, label, surface, suspend, wording, sink)
        }
    }
}

/// Log one page load: `label=<l> url=<u> kind=<k>`.
pub fn log_page_load<R: Runtime>(
    webview: &Webview<R>,
    payload: &PageLoadPayload<'_>,
    sink: EventSink,
) {
    sink(
        "page_load",
        &format!(
            "label={} url={} kind={:?}",
            webview.label(),
            payload.url(),
            payload.event()
        ),
    );
}

/// Log a failed webview idle action.
pub fn log_idle_failure(failure: &IdleFailure, sink: EventSink) {
    sink(
        "webview2_idle_error",
        &format!(
            "phase={:?} window={} error={}",
            failure.phase, failure.window, failure.error
        ),
    );
}

/// Log a webview suspend or resume.
pub fn log_idle_transition(transition: &IdleTransition, sink: EventSink) {
    sink(
        "webview2_idle_transition",
        &format!(
            "kind={:?} window={} elapsed_ms={}",
            transition.kind,
            transition.window,
            transition.elapsed.as_millis()
        ),
    );
}

/// The log lines of [`report_accessibility_trust`].
#[derive(Debug, Clone, Copy)]
pub struct AccessibilityWording {
    pub event: &'static str,
    pub granted: &'static str,
    pub missing: &'static str,
    /// Logged when the grant is missing after onboarding, before the main window is shown.
    pub repair: Line,
}

/// Log the accessibility grant. When it is missing although onboarding is complete (revoked), log
/// the repair line and `show` the main window. Onboarding is read only when the grant is missing.
pub fn report_accessibility_trust(
    trusted: bool,
    wording: &AccessibilityWording,
    onboarding_complete: impl FnOnce() -> bool,
    sink: EventSink,
    show: impl FnOnce(),
) {
    sink(
        wording.event,
        if trusted {
            wording.granted
        } else {
            wording.missing
        },
    );
    if !trusted && onboarding_complete() {
        sink(wording.repair.0, wording.repair.1);
        show();
    }
}

/// On a page load of window `label`: when it is the main window, the app's startup is ready for it
/// and onboarding is incomplete, `show` it and log `shown`.
pub fn reveal_main_for_onboarding(
    label: &str,
    main_label: &str,
    startup_ready: bool,
    onboarding_complete: impl FnOnce() -> bool,
    shown: Line,
    sink: EventSink,
    show: impl FnOnce(),
) {
    if label == main_label && startup_ready && !onboarding_complete() {
        show();
        sink(shown.0, shown.1);
    }
}

/// The run events of an app that stays resident: an exit that nobody asked for with a code (the last
/// window closing) is prevented, and `on_exit` runs when the app really exits.
pub fn handle_resident_run_event(event: tauri::RunEvent, on_exit: impl FnOnce()) {
    match event {
        tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        tauri::RunEvent::Exit => on_exit(),
        _ => {}
    }
}

/// A plugin that keeps external links, and the context menu outside editable fields, out of the
/// webview. Nothing else is blocked.
pub fn external_link_plugin<R: Runtime>(name: &'static str) -> tauri::plugin::TauriPlugin<R> {
    let script = crate::harden::Hardening {
        block_context_menu: true,
        allow_editable_menu: true,
        block_reload: false,
        block_print: false,
        block_view_source: false,
        block_zoom: false,
        block_history_nav: false,
        block_drop_navigation: false,
        intercept_external_links: true,
        disable_browser_accelerators: false,
    }
    .script();
    tauri::plugin::Builder::<R, ()>::new(name)
        .js_init_script(script)
        .build()
}

/// Start the main-thread hang watchdog (5 s threshold, `crash` receives the evidence) and, on
/// macOS, the 200 ms UI stall watchdog.
#[cfg(feature = "crash")]
pub fn install_hang_watchdogs(
    app: &AppHandle<tauri::Wry>,
    crash: rightkit_crash::CrashConfig,
    sink: EventSink,
) {
    use crate::crash_hang::{install_main_thread, MainThreadHang};
    use std::time::Duration;

    install_main_thread(
        app,
        crash,
        MainThreadHang {
            threshold: Duration::from_secs(5),
            check_interval: Duration::from_secs(1),
            loop_name: "main",
            recovered_event: "main_thread_stall_recovered",
            stall_event: "main_thread_stall",
            failed_event: "main_thread_hang_watchdog_failed",
        },
        sink,
    );
    #[cfg(target_os = "macos")]
    {
        use crate::watchdog::{install, WatchdogConfig, WatchdogEvent};
        install(
            app.clone(),
            WatchdogConfig {
                threshold: Duration::from_millis(200),
                heartbeat_interval: Duration::from_millis(50),
                poll_interval: Duration::from_millis(50),
                observer_gap: Duration::from_secs(1),
                on_stall: None,
                emit_event: false,
                capture: None,
                on_event: Some(std::sync::Arc::new(move |event: &WatchdogEvent| {
                    crate::watchdog_log::log_event(event, false, 60_000, sink)
                })),
                ..WatchdogConfig::default()
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn sink(event: &str, detail: &str) {
        LOG.lock().unwrap().push(format!("{event} {detail}"));
    }

    #[test]
    fn gate_opens_only_when_onboarded_and_ready() {
        let lines = GateLines {
            event: "gated",
            waiting_onboarding: "onboarding",
            waiting_models: "models",
        };
        let mut opened = 0;
        run_gated(false, false, lines, sink, || opened += 1);
        run_gated(true, false, lines, sink, || opened += 1);
        run_gated(true, true, lines, sink, || opened += 1);
        assert_eq!(opened, 1);
        assert_eq!(
            LOG.lock().unwrap().as_slice(),
            ["gated onboarding", "gated models"]
        );
    }

    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn seen(event: &str, detail: &str) {
        SEEN.lock().unwrap().push(format!("{event} {detail}"));
    }

    #[test]
    fn accessibility_and_page_load_reveal_only_when_needed() {
        let wording = AccessibilityWording {
            event: "ax",
            granted: "yes",
            missing: "no",
            repair: ("ax_repair", "revoked"),
        };
        let mut shown = 0;
        report_accessibility_trust(true, &wording, || true, seen, || shown += 1);
        report_accessibility_trust(false, &wording, || false, seen, || shown += 1);
        report_accessibility_trust(false, &wording, || true, seen, || shown += 1);
        assert_eq!(shown, 1);

        let line = ("shown", "onboarding");
        reveal_main_for_onboarding("other", "main", true, || false, line, seen, || shown += 1);
        reveal_main_for_onboarding("main", "main", false, || false, line, seen, || shown += 1);
        reveal_main_for_onboarding("main", "main", true, || true, line, seen, || shown += 1);
        reveal_main_for_onboarding("main", "main", true, || false, line, seen, || shown += 1);
        assert_eq!(shown, 2);
        assert_eq!(
            SEEN.lock().unwrap().as_slice(),
            [
                "ax yes",
                "ax no",
                "ax no",
                "ax_repair revoked",
                "shown onboarding"
            ]
        );
    }

    #[test]
    fn resident_exit_runs_the_shutdown_only_on_exit() {
        let mut exits = 0;
        handle_resident_run_event(tauri::RunEvent::Ready, || exits += 1);
        handle_resident_run_event(tauri::RunEvent::Exit, || exits += 1);
        assert_eq!(exits, 1);
    }

    #[test]
    fn webview_data_folder_is_set_only_when_it_can_be_created() {
        let root = std::env::temp_dir().join(format!("rk-webview-data-{}", std::process::id()));
        let folder = root.join("webview2");
        let builder = crate::Shell::builder("test").webview_data_directory_if_creatable(&folder);
        assert!(folder.is_dir());
        assert_eq!(
            builder.webview_data_directory.as_deref(),
            Some(folder.as_path())
        );

        let file = root.join("file");
        std::fs::write(&file, b"x").unwrap();
        let builder =
            crate::Shell::builder("test").webview_data_directory_if_creatable(file.join("child"));
        assert!(builder.webview_data_directory.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
