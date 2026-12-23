//! The mail engine of a desktop mail app, without its UI toolkit: the process that owns the
//! database, the method table it serves, the private IPC between it and the app's shell, sync,
//! outbox, background jobs and the agent service.
//!
//! Everything that names a product comes from the host ([`host::MailHostConfig`]). Every process
//! calls [`host::install`] first; the engine process calls only [`core_main`].

// The mail store (database, schema, sync apply, attachment cache) is `rightkit-mail-store`; these
// aliases keep the `crate::db` paths. This crate's side of its host seam is `store_host`.
pub(crate) use rightkit_mail_store::{attach_cache, db, safety};
// Google Workspace clients live in rightkit-google-apis; these aliases keep `crate::gmail` paths.
pub(crate) use rightkit_google_apis::{
    attachments, calendar, drafts, drive, filters, gmail, google, labels, mail_settings, meet,
    people, tasks,
};
pub(crate) use rightkit_time::stamp as utc_stamp;

// Agent surface: gate, registry, audit and read handlers, served over the rightkit-daemon
// transport (`agent::service`).
mod agent;
mod ai;
mod app_lock_transition;
mod blocking;
pub mod build_info;
mod core_ipc;
mod crash;
mod credential_store;
pub mod data_move;
mod db_compaction;
mod db_gate;
mod diag;
mod downloads;
pub use downloads::downloads_dir;
mod engine_api;
mod fts_rebuild_job;
pub mod host;
pub mod logs;
pub mod outside;
mod pro_gate;
mod runtime;
mod semantic_job;
mod store_host;
mod sync;
#[cfg(test)]
mod test_support;
mod translate;
mod wal_checkpoint;
mod webimg;

pub use crate::ai::AiAction;
pub use crate::blocking::run_blocking;
pub use crate::core_ipc::MAX_PAYLOAD_BYTES;
pub use crate::crash::crash_config;
pub use crate::diag::redact_diag_line;

/// The engine process's entry point. It installs the host and the crash hook itself and returns
/// the process exit code; the binary calls nothing before it.
pub fn core_main(config: host::MailHostConfig) -> i32 {
    core_ipc::core_main(config)
}

/// The shell's half of the engine process: start it, call it, end it.
pub mod ipc {
    pub use crate::core_ipc::shell_mode::{
        engine, last_known_lock_status, shutdown, start, PREPARE_TIMEOUT, READY_TIMEOUT,
    };
}

/// The call surface the shell's commands use.
pub mod engine {
    pub use crate::engine_api::drafts::SendReq;
    pub use crate::engine_api::lock::{LOCK_GENERATION, LOCK_STATUS, SET_LOCK, SET_LOCK_ENABLED};
    pub use crate::engine_api::maintenance::ROTATE_DB_KEY;
    pub use crate::engine_api::{forward, Engine, EngineError, EngineTransport};
}

/// Engine events and the names the frontend listens for.
pub mod events {
    pub use crate::runtime::event_map::wire_message;
    pub use crate::runtime::events::{event_hub, EventSink, RuntimeEvent};
}

/// The health snapshot and the registry that builds it.
pub mod health {
    pub use crate::runtime::health::{
        DbHealth, OauthHealth, OutboxHealth, RuntimeHealthSnapshot, ServiceHealth, SubsystemStatus,
        SyncHealth, TimingStat, WebviewHealth,
    };
    pub use crate::runtime::host::{RuntimeHost, SERVICE_NAMES};
    pub use crate::runtime::service::{RuntimeService, ServicePhase};
    pub use crate::runtime::services::app_lock::AppLockService;
}

/// The stored app-lock preference.
pub mod lock {
    pub use crate::app_lock_transition::{is_enabled, lock_preference};
}

/// Named items in the OS credential store.
pub mod credentials {
    pub use crate::credential_store::{
        db_key_change_pending, read_named, read_named_result, write_named,
    };
}

/// The licence client the shell's licence commands run over.
pub mod licence {
    pub use crate::pro_gate::license_client;
}

/// The remote and inline image cache.
pub mod images {
    pub use crate::webimg::{
        cache_inline_image, cached_image, clear_cache, fetch_remote_image, FetchOutcome,
    };
}

/// Translation with the user's own key.
pub mod translation {
    pub use crate::translate::{translate, TranslateResult};
}

use std::sync::Mutex;

pub(crate) struct DbInner {
    pub conn: Option<rightkit_db::rusqlite::Connection>,
    pub path: String,
    pub error: Option<String>,
}

/// LOCK ORDER (crate-wide; acquire left to right, never the reverse):
///   `transitions` gate -> `inner` (writer) -> `reader` (pool handle) -> `app_lock` (leaf).
/// The `reader` slot is held only to clone/replace the pool handle, never
/// while a query runs; the pool's internal mutex is a leaf below it.
/// Never hold `app_lock` while taking another lock, and never
/// hold any of these guards across an `.await`. To learn the DB path before
/// touching `reader`, read `inner` first and DROP it. Details and the
/// locked-state rules live in `db_gate.rs`.
pub(crate) struct AppState {
    /// Serialises lock/unlock/enable/disable/key-rotation (first in the order).
    pub transitions: db_gate::Transitions,
    pub inner: Mutex<DbInner>,
    /// Database path, readable without the writer mutex (a leaf lock; see
    /// `db_gate::set_db_path`). Empty means unknown: no read pool is created.
    pub db_path: std::sync::RwLock<String>,
    /// Pool of independent read-only connections to the same DB for hot UI
    /// queries (list/search/thread), so a slow read never blocks another.
    /// The Mutex guards only the pool HANDLE (clone it, release it, then
    /// query); WAL lets readers proceed while a sync write transaction is
    /// open. `None` if the pool couldn't be opened or the app is locked —
    /// callers fall back to `inner` (unlocked only). Lock/rekey close the pool.
    pub reader: Mutex<Option<rightkit_db::ReadPool>>,
    /// Native app-lock runtime. When enabled and locked, DB handles are absent
    /// so mail data is not loaded behind a UI-only overlay.
    pub app_lock: Mutex<rightkit_app_lock::AppLockRuntime>,
}

/// Append `message` (+ newline) to `path`, rotating to `<path>.1` when the
/// file reaches `max_bytes`. The previous `.1` backup is silently replaced.
pub fn append_rotating_log(
    path: &std::path::Path,
    max_bytes: u64,
    message: &str,
) -> std::io::Result<()> {
    rightkit_logs::RotatingTextWriter::new(path, max_bytes)
        .with_generations(1)
        .with_naming(rightkit_logs::RotatedNaming::Suffix)
        .write_line(message)
}

/// One line of `startup.log`, redacted; the first line of each process names the build.
pub fn write_startup_diag(message: &str) {
    let path = db::data_dir().join(host::host().files.startup_log);
    if let Some(parent) = path.parent() {
        if let Err(e) = rightkit_fs::ensure_private_dir(parent) {
            let prefix = host::host().identity.log_prefix;
            eprintln!("[{prefix}] log folder not prepared: {e}");
        }
    }
    // The first line each process writes names the build, so every installed
    // build is distinguishable from its log even at the same version.
    static IDENTIFIED: std::sync::Once = std::sync::Once::new();
    IDENTIFIED.call_once(|| {
        if let Err(e) = append_rotating_log(&path, 512_000, &(host::host().build)().log_line()) {
            let prefix = host::host().identity.log_prefix;
            eprintln!("[{prefix}] startup log not written: {e}");
        }
    });
    // startup.log is exportable support data: every line is scrubbed here, at the sink, whatever
    // the caller put in it (account ids, e-mail addresses, home-folder names, credentials).
    if let Err(e) = append_rotating_log(&path, 512_000, &diag::redact_diag_line(message)) {
        let prefix = host::host().identity.log_prefix;
        eprintln!("[{prefix}] startup log not written: {e}");
    }
}

/// The diagnostics log in the data folder.
pub fn diagnostics_log_path() -> std::path::PathBuf {
    db::data_dir().join(host::host().files.diagnostics_log)
}

/// One timestamped, redacted line of the diagnostics log.
pub fn write_perf_diag(message: &str) {
    let path = diagnostics_log_path();
    if let Some(parent) = path.parent() {
        if let Err(e) = rightkit_fs::ensure_private_dir(parent) {
            let prefix = host::host().identity.log_prefix;
            eprintln!("[{prefix}] log folder not prepared: {e}");
        }
    }
    let stamp = utc_stamp::rfc3339_millis();
    // Redact account emails and Gmail label ids before the line hits disk.
    // The privacy page lets users attach this log to support; raw emails
    // and label ids would be exportable PII. See `crate::diag`.
    let redacted = diag::redact_diag_line(message);
    if let Err(e) = append_rotating_log(
        &path,
        logs::MAX_DIAGNOSTICS_BYTES,
        &format!("{stamp} {redacted}"),
    ) {
        let prefix = host::host().identity.log_prefix;
        eprintln!("[{prefix}] diagnostics log not written: {e}");
    }
}

#[cfg(test)]
mod startup_diag_tests {
    // The line carries no `account=` or `label=` key: redacting one reads the token salt from
    // the OS credential store, which a test must not touch.

    #[test]
    fn startup_log_lines_are_scrubbed_at_the_sink() {
        crate::test_support::install_host();
        let folder = crate::db::data_dir();
        assert!(folder.starts_with(std::env::temp_dir()), "{folder:?}");

        super::write_startup_diag(
            "STARTUP_SCRUB_PROBE failed at C:\\Users\\jane\\x for jane.doe@example.com",
        );

        let text = std::fs::read_to_string(folder.join("startup.log")).unwrap();
        let line = text
            .lines()
            .rev()
            .find(|l| l.contains("STARTUP_SCRUB_PROBE"))
            .expect("the line was written");
        assert!(!line.contains("jane.doe@example.com"), "{line}");
        assert!(!line.contains("Users\\jane"), "{line}");
    }
}
