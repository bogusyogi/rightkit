//! S-7: structured logging init for the Tauri shell.
//!
//! Wires the `tracing` facade to a daily JSONL file at
//! `<app_data_root()>/logs/<log family>.YYYY-MM-DD.jsonl` (file sink only; no
//! stderr or stdout output). The filter is rightkit-logs' standard one: `RUST_LOG`
//! (e.g. `RUST_LOG=debug`) when set and valid, otherwise `info`.
//!
//! Idempotent: `try_init` lets other crates' tests that also install a
//! subscriber coexist without panicking.
//!
//! The stderr/protocol contract lives in `engine_supervisor.rs`
//! (`log_stderr_line`); this module is shell-only.

use std::io;
use std::path::Path;

use rightkit_logs::{tracing_layer_checked, TracingFileConfig, TracingGuard};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Registry};

/// Daily files kept, today's included.
const MAX_LOG_FILES: usize = 3;

/// Queue depth matching the `tracing-appender` buffered-lines limit the app used before.
const QUEUE_LINES: usize = 128_000;

/// Initialize the tracing subscriber: daily JSONL file writer at
/// `<app_data_root()>/logs/<log family>.YYYY-MM-DD.jsonl` (3 files retained),
/// filtered by `RUST_LOG` through rightkit-logs (default `info`).
///
/// Returns the [`TracingGuard`] for the file layer; it MUST be held for the
/// lifetime of the process so the writer thread flushes accepted lines before
/// exit. Dropping it early loses lines still queued for the file. rightkit-logs
/// creates the log directory and reports an unopenable file as an error.
pub fn init(app_data_root: &Path) -> io::Result<TracingGuard> {
    let mut config = TracingFileConfig::new(
        app_data_root.join("logs"),
        crate::shell_config::config().log_family,
    );
    config.max_files = MAX_LOG_FILES;
    config.queue_lines = QUEUE_LINES;
    // `env_filter` stays `None`: rightkit-logs reads `RUST_LOG`, then `info`.
    let (file_layer, file_guard) = tracing_layer_checked::<Registry>(config)?;

    // No stderr layer: the previous one was inert after init (its non-blocking
    // guard was dropped at the end of init), so nothing reached stderr.
    let _ = Registry::default().with(file_layer).try_init();

    Ok(file_guard)
}

/// The shell's file-layer guard, kept for the process so the diagnostics clear reaches the
/// writer through [`clear_file_log`]. Tauri's `run` ends the process without returning from
/// `main`, so the guard was never dropped there either.
static FILE_GUARD: std::sync::Mutex<Option<TracingGuard>> = std::sync::Mutex::new(None);

/// Initialize the tracing subscriber, or continue without a log file. The shell
/// uses this path so a disk-write failure cannot wedge startup — diagnostic logs
/// are valuable but not essential. On failure no file log is written and
/// [`clear_file_log`] reports that.
pub fn init_or_warn(app_data_root: &Path) {
    match init(app_data_root) {
        Ok(guard) => *file_guard() = Some(guard),
        Err(error) => {
            eprintln!(
                "[{}] logging init failed: {error}; continuing without log file",
                crate::shell_config::config().log_family
            );
        }
    }
}

/// Clear the shell's daily log family through its own writer (`TracingGuard::clear`).
pub fn clear_file_log() -> io::Result<()> {
    match file_guard().as_ref() {
        Some(guard) => guard.clear(),
        None => Err(io::Error::other("log file writer is not running")),
    }
}

fn file_guard() -> std::sync::MutexGuard<'static, Option<TracingGuard>> {
    FILE_GUARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::install_for_tests;

    #[test]
    fn init_creates_the_logs_folder_under_the_app_data_root() {
        install_for_tests();
        let root = std::env::temp_dir().join(format!("ingest-logging-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create temp root");
        // `try_init` may be a no-op when another test already installed a subscriber;
        // the file layer is still built and its folder created first.
        let result = init(&root);
        let built = result.is_ok();
        drop(result);
        assert!(built, "file layer should build under a writable root");
        assert!(root.join("logs").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }
}
