//! Privacy-first crash capture for Right Suite apps.
//!
//! * `install_panic_hook` writes a **redacted** structured report on panic
//!   (works under `panic = "abort"`), optionally with a native process
//!   sample / minidump kept local.
//! * `pending` hands finished reports to the consented `rightkit_logs::Outbox`
//!   on the next launch; with no consent they stay on disk and are never sent.
//! * `bundle` builds a user-initiated support ZIP from already-redacted data
//!   (feature `support-bundle`, on by default).
//!
//! * `HangWatchdog` notices an event loop or UI thread that stops beating and records a `hang`
//!   report, an all-threads native capture and the scrubbed tail of the app's logs.
//! * `init_diagnostics` (feature `diagnostics`) wires one process's crash hook and daily-rolling
//!   `tracing` file logs under one app data root, so apps stop hand-wiring both.
//! * `record_android_exits` turns the Android exit history (native crash tombstones and ANRs the OS
//!   already recorded) into the same redacted reports on the next launch.
//! * `os_reports` lists the OS's own crash and resource reports about the app's processes (macOS
//!   DiagnosticReports, Windows Error Reporting), by name and time only.
//!
//! Merged from HeardRight `crash_dump.rs`, `crash_capture.rs`, `crash_report.rs`,
//! `panic_redact.rs`, `diagnostics_archive.rs` and `heardright-dump-helper`.

#![deny(unsafe_code)]

mod android;
#[cfg(feature = "support-bundle")]
mod archive;
#[cfg(feature = "support-bundle")]
mod bundle;
pub mod diag_list;
#[cfg(feature = "diagnostics")]
mod diagnostics;
pub mod dump_helper;
#[cfg(feature = "support-bundle")]
pub mod export;
mod hang;
mod hook;
mod log_sink;
mod native;
pub mod os_reports;
mod pending;
mod report;
mod retention;
mod summary;
#[cfg(test)]
mod test_support;
#[cfg(feature = "window-errors")]
mod window;
#[cfg(windows)]
pub mod window_pump;

pub use android::{
    record_android_exits, reduce_trace, unseen_exits, AndroidExit, AndroidExitReason,
};
#[cfg(feature = "support-bundle")]
pub use archive::create_zip;
#[cfg(feature = "support-bundle")]
pub use bundle::{
    admit_crash_artifacts, build_support_bundle, build_support_bundle_with_extras,
    build_support_bundle_with_sections, AdmittedCrashArtifacts, BundleExtras, BundleManifest,
    ExtraFile, SectionDigest, SupportBundleOptions,
};
#[cfg(feature = "diagnostics")]
pub use diagnostics::{init_diagnostics, Diagnostics, DiagnosticsConfig, CRASH_SUBDIR, LOG_SUBDIR};
pub use hang::{run_off_thread, HangEvent, HangOptions, HangWatchdog, Heartbeat};
pub use hook::{
    attach_report_sink, capture_native_for_pid, crash_dir_in, fallback_crash_dir,
    install_panic_hook, install_process_hook, record_helper_exit, record_report, recording_enabled,
    set_recording_enabled, CaughtPanicScope, CrashConfig, ProcessKind,
};
pub use log_sink::log_line_config;
pub use native::{capture_native, set_dump_helper, NativeCapture, DEFAULT_DUMP_HELPER};
pub use pending::{enqueue_pending, list_pending, EnqueueSummary, CRASH_EVENT_TYPE};
pub use report::{CrashReport, CRASH_SCHEMA_VERSION};
pub use retention::{prune, Retention};
pub use summary::{
    contain_panics, panic_location, panic_log_line, report_place, window_error_log_line,
    window_log_entry,
};
#[cfg(feature = "window-errors")]
pub use window::{
    record_window_error, WindowErrorGate, WindowErrorReport, MAX_WINDOW_MESSAGE_CHARS,
    MAX_WINDOW_STACK_BYTES,
};
