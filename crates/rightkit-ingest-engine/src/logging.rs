//! S-7: structured logging init for the engine process.
//!
//! Wires the `tracing` facade to a daily JSONL file at
//! `<app_data_root()>/logs/<engine>.YYYY-MM-DD.jsonl` (file sink
//! only; no stderr or stdout output). The filter is rightkit-logs' standard one:
//! `RUST_LOG` (e.g. `RUST_LOG=debug`) when set and valid, otherwise `info`.
//!
//! Two entry points:
//! - [`init`] — desktop stdio path: file at `RUST_LOG` (default `info`).
//! - [`init_quiet`] — headless CLI: file at warn+.
//! - [`logs_dir`] — resolve `<app_data>/logs`, used by tests to point to a
//!   tempdir without touching `app_data_root()`.
//!
//! Stdout is never a tracing sink: the engine's stdout carries the framed
//! protocol. Nothing is written to stderr either, because the previous stderr
//! layer was inert after init (its non-blocking guard was dropped at the end
//! of init).

use std::path::{Path, PathBuf};

use rightkit_logs::{tracing_layer_checked, TracingFileConfig, TracingGuard};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Registry};

/// Daily files kept, today's included.
const MAX_LOG_FILES: usize = 3;

/// Queue depth matching the `tracing-appender` buffered-lines limit the engine used before.
const QUEUE_LINES: usize = 128_000;

/// Initialize the tracing subscriber for the desktop stdio path: file sink at
/// `RUST_LOG` through rightkit-logs (default `info`).
///
/// Returns the file [`TracingGuard`]; hold it for the lifetime of the process
/// so the writer thread flushes accepted lines before exit.
pub fn init(app_data_root: &Path) -> Result<TracingGuard, LoggingError> {
    install(app_data_root, Mode::Desktop)
}

/// Initialize for headless CLI runs — file only at warn+. The CLI writes
/// results to stdout and its own progress to stderr, so tracing must not add
/// routing noise there. The file layer still captures warn+ for diagnosis.
pub fn init_quiet(app_data_root: &Path) -> Result<TracingGuard, LoggingError> {
    install(app_data_root, Mode::Quiet)
}

#[derive(Copy, Clone)]
enum Mode {
    /// Desktop stdio mode — file at env-filter level.
    Desktop,
    /// Headless CLI — file at warn+.
    Quiet,
}

fn install(app_data_root: &Path, mode: Mode) -> Result<TracingGuard, LoggingError> {
    // Desktop uses the env directive; Quiet (CLI) is fixed at warn+.
    let directive = match mode {
        Mode::Desktop => None,
        Mode::Quiet => Some("warn".to_string()),
    };

    // File layer — daily JSONL at <app_data>/logs/<engine>.YYYY-MM-DD.jsonl.
    let log_dir = logs_dir(app_data_root)?;
    let mut config =
        TracingFileConfig::new(&log_dir, rightkit_ingest_protocol::host::host().engine_name);
    config.max_files = MAX_LOG_FILES;
    config.queue_lines = QUEUE_LINES;
    config.env_filter = directive;
    let (file_layer, file_guard) = tracing_layer_checked::<Registry>(config)?;

    // `try_init` (vs `init`) lets other crates' tests that also install a
    // subscriber coexist without panicking — whichever wins is fine for a
    // single-process test.
    let _ = Registry::default().with(file_layer).try_init();

    Ok(file_guard)
}

/// The file-layer guard `main` creates, kept so the `ClearLogs` request clears the daily family
/// through the same writer. [`release`] drops it so queued lines flush before exit.
static FILE_GUARD: std::sync::Mutex<Option<TracingGuard>> = std::sync::Mutex::new(None);

/// Keep the file-layer guard for the rest of the process.
pub fn retain(guard: TracingGuard) {
    *file_guard() = Some(guard);
}

/// Clear the engine's daily log family through its own writer (`TracingGuard::clear`). Errors
/// when no writer is retained.
pub fn clear_file_log() -> std::io::Result<()> {
    match file_guard().as_ref() {
        Some(guard) => guard.clear(),
        None => Err(std::io::Error::other("engine log writer is not running")),
    }
}

/// Drop the retained guard, flushing every accepted line.
pub fn release() {
    let guard = file_guard().take();
    drop(guard);
}

fn file_guard() -> std::sync::MutexGuard<'static, Option<TracingGuard>> {
    FILE_GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Resolve `<app_data_root>/logs` and ensure it exists.
pub fn logs_dir(app_data_root: &Path) -> Result<PathBuf, LoggingError> {
    let dir = app_data_root.join("logs");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[derive(Debug)]
pub enum LoggingError {
    Io(std::io::Error),
}

impl std::fmt::Display for LoggingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoggingError::Io(e) => write!(f, "io error: {e}"),
        }
    }
}

impl std::error::Error for LoggingError {}

impl From<std::io::Error> for LoggingError {
    fn from(e: std::io::Error) -> Self {
        LoggingError::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_host::install_test_host;

    #[test]
    fn clear_goes_through_the_retained_writer_and_needs_one() {
        install_test_host();
        let root = tempfile::tempdir().expect("temp root");
        assert!(clear_file_log().is_err(), "no writer before retain");
        let logs = logs_dir(root.path()).expect("logs dir");
        let old = logs.join(format!(
            "{}.2000-01-01.jsonl",
            rightkit_ingest_protocol::host::host().engine_name
        ));
        std::fs::write(&old, b"old\n").expect("fixture");
        retain(init(root.path()).expect("file layer"));
        clear_file_log().expect("clear succeeds");
        assert!(!old.exists(), "inactive daily file removed");
        release();
        assert!(clear_file_log().is_err(), "no writer after release");
    }
}
