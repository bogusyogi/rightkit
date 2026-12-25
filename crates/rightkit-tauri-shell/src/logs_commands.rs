//! The renderer-facing log commands over `rightkit-logs` (feature `logs`, Orthic-Labs/rightkit#390).
//!
//! Shared renderer log commands:
//! `rightkit_logs_write`, `rightkit_logs_collect`, `rightkit_logs_clear`, `rightkit_logs_tail`,
//! `rightkit_logs_clear_named` and `rightkit_logs_reveal`, the names the
//! `@rightkit/logs` JS client invokes (`RIGHTKIT_LOGS_*_COMMAND`). They are shared here once. The
//! renderer sends no path and no URL: everything that decides where logs live and what leaves them is
//! configured natively on a [`LogsRuntime`] the app registers with [`install`].
//!
//! ```ignore
//! let mut config = LogsConfig::new("MyApp", env!("CARGO_PKG_VERSION"), app_data.join("logs/events.jsonl"));
//! config.build = "release".into(); // there is no debug build
//! logs_commands::install(app.handle(), config)?;           // in the app's setup
//! // invoke_handler: rightkit_tauri_shell::handler![...]   // lists the log commands itself
//! ```
//!
//! With the `logs` feature on, [`crate::handler!`] registers the log commands; an app no longer
//! lists them (the candidate that asked apps to list them was never published).
//!
//! # What a write does
//!
//! * The batch is checked (each record an object with a valid event name and size, never the shell's
//!   own `logs_dropped` marker), redacted by key ([`RedactionPolicy`]) and scrubbed
//!   ([`rightkit_logs::scrub_text`], [`rightkit_logs::redact_url_text`]) before anything is stored.
//! * [`cap_batch`] keeps the newest `batch_cap` ([`DEFAULT_BATCH_CAP`]) records and puts one
//!   `logs_dropped` warning first when it dropped any, so the gap shows in the log.
//! * The recording gate ([`LogsRuntime::set_recording`]) is the app's diagnostics switch. While off,
//!   nothing is stored, errors included, and nothing counts as dropped.
//! * Records below `error` go through the non-blocking [`AsyncWriter`]. An `error` record is
//!   appended synchronously with [`JsonlStore::append`], so it is in the file when the command
//!   answers; the writer's queue is flushed first, bounded by [`ORDER_FLUSH_TIMEOUT`], to keep the
//!   file in arrival order.
//! * [`AsyncWriter::flush`] is a bounded acknowledgement that earlier records were attempted. It is
//!   never a durability claim, and no field of the report says "durable" for the queued records.
//!
//! Every command first checks its caller, then answers [`ShellError::Unsupported`] when no
//! [`LogsRuntime`] was registered. The check is [`crate::caller_gate::require_app_caller`] (an app
//! webview only); when the app installed host services (feature `host-services`) it is the
//! `logs` service's trust in the central `HostCallerPolicy` instead (trusted labels and origins,
//! enabled actions `write`, `collect`, `clear` (both clear commands), `tail`, `reveal`), which is
//! never weaker than the app caller gate.
//!
//! # What a clear does
//!
//! [`LogsRuntime::clear`] clears the renderer log (reported as `renderer`) and then every
//! [`ClearSource`] in [`LogsConfig::clear_sources`], in order, and never stops at a failure. It
//! answers a [`ClearReport`]: the sources it cleared and, for each one that failed, the source name
//! and an error text scrubbed with [`scrub_text`] and [`redact_url_text`] (user names and URL
//! secrets do not leave). `rightkit_logs_clear` answers that report when every source cleared and
//! rejects with the failed sources named when any did not, so the `@rightkit/logs` client, which
//! awaits the invoke, never mistakes a partial clear for a full one.
//!
//! * [`ClearSource::jsonl`] removes one JSONL log and its rotated predecessor (the engine log, say).
//! * A `tracing` family is a closure over the app's own guard (this crate does not enable the
//!   `tracing` feature of `rightkit-logs`):
//!
//! ```ignore
//! let guard = Arc::new(rightkit_logs::install_tracing(TracingFileConfig::new(dir, "shell"))?);
//! let shell = Arc::clone(&guard);
//! config.clear_sources.push(ClearSource::new("shell", move || shell.clear()));
//! config.clear_sources.push(ClearSource::jsonl("engine", app_data.join("logs/engine.jsonl")));
//! ```
//!
//! # An app's own log queue (`sink`, `record_filter`, `primary_source_name`)
//!
//! An app that already owns one ordered, gated queue over several JSONL files (a
//! [`rightkit_logs::ValueWriter`]) registers it as [`LogsConfig::sink`]. Then [`LogsRuntime::write`]
//! hands every checked record to the sink (`append`, or `append_sync` for an `error`, after a
//! bounded `flush` to keep order), [`LogsRuntime::collect`] flushes the sink before it reads the
//! files, and [`LogsRuntime::clear`] clears the primary source through `sink.clear()`, which
//! removes every file the sink owns in queue order. The shell then builds no second writer that
//! appends to those files. [`LogsConfig::record_filter`] sees each renderer record (as JSON)
//! before key redaction and may rewrite it or drop it (`None`, counted as `filtered`).
//! [`LogsConfig::primary_source_name`] names the primary source in the bundle and the clear
//! report (default `renderer`). The recording gate of the sink is the app's to set on the sink;
//! [`LogsRuntime::set_recording`] gates the shell's own write path.
//!
//! # The settings snapshot
//!
//! [`LogsConfig::settings`] is a closure the app registers to describe its non-secret settings.
//! Each [`LogsRuntime::collect`] calls it and puts the value in `metadata.settings` of the bundle,
//! key-redacted with [`LogsConfig::redaction`] and scrubbed like every other collected string. A
//! closure that panics yields `{"error":"settings snapshot unavailable"}` instead of failing the
//! collect. With no closure the field stays `{}`.

use std::fmt;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rightkit_logs::{
    cap_batch, collect_diagnostics, redact_url_text, scrub_text, AsyncWriter, BundleMetadata,
    CollectionPolicy, DiagnosticsBundle, EventRecord, JsonlStore, Level, LogSink, LogSource,
    RedactionPolicy, StoreStatus, DEFAULT_BATCH_CAP, LOGS_DROPPED_EVENT,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager, Webview, Wry};

use crate::error::ShellError;

/// Largest serialised record accepted from the renderer, in bytes.
pub const MAX_EVENT_BYTES: usize = 16 * 1024;
/// Longest event name accepted from the renderer, in bytes.
pub const MAX_EVENT_NAME_BYTES: usize = 128;
/// How long a write waits for the queue to drain before an `error` record is appended, to keep
/// arrival order. The wait is an acknowledgement bound, not a durability claim.
pub const ORDER_FLUSH_TIMEOUT: Duration = Duration::from_millis(250);

/// Largest tail `rightkit_logs_tail` returns from a [`NamedLog`], in bytes read from the file.
pub const MAX_TAIL_BYTES: u64 = 1024 * 1024;

/// A log file the window may tail, clear and reveal by name. The app names it natively; the window
/// sends only the name and never a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedLog {
    pub name: String,
    pub path: PathBuf,
}

impl NamedLog {
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
        }
    }
}

/// Key fragments every app adds on top of the default policy: a collected bundle never carries a
/// path, root, URL, query, free text, command output or document body (`html`) field.
pub const SUITE_KEY_FRAGMENTS: [&str; 7] =
    ["path", "root", "url", "query", "text", "output", "html"];

/// A hook that sees each renderer record before key redaction: it returns the record to keep
/// (possibly rewritten) or `None` to drop it.
pub type RecordFilter = Arc<dyn Fn(Value) -> Option<Value> + Send + Sync>;

/// Native configuration of a [`LogsRuntime`].
#[derive(Clone)]
pub struct LogsConfig {
    pub app_name: String,
    pub app_version: String,
    /// `"debug"` or `"release"`, as the bundle metadata states it.
    pub build: String,
    /// The renderer's JSONL log file.
    pub log_path: PathBuf,
    /// Size at which the log rotates; `0` disables rotation.
    pub max_file_bytes: u64,
    /// Bounded queue of the non-blocking writer.
    pub queue_capacity: usize,
    /// Most records one write keeps (see [`cap_batch`]).
    pub batch_cap: usize,
    /// Create the log owner-only (see [`JsonlStore::with_owner_only`]). Default off.
    pub owner_only: bool,
    /// Redaction applied to every written and collected record.
    pub redaction: RedactionPolicy,
    /// Bounds of a collected bundle. Its `redaction` is replaced by [`LogsConfig::redaction`].
    pub collection: CollectionPolicy,
    /// Other logs the app owns, collected next to the renderer log (for example the engine log).
    pub extra_sources: Vec<LogSource>,
    /// What [`LogsRuntime::clear`] clears after the renderer log, in order (see [`ClearSource`]).
    /// Add every extra source and every `tracing` family the app collects or writes.
    pub clear_sources: Vec<ClearSource>,
    /// The app's non-secret settings for the bundle's `metadata.settings` (see
    /// [`SettingsSnapshot`]). `None` leaves the field `{}`.
    pub settings: Option<SettingsSnapshot>,
    /// The app's own queue over its log files. `Some`: writes, the flush before a collect and the
    /// clear go through it instead of the shell's own store and writer (see the module
    /// documentation). `None`: the shell's store and writer, as before.
    pub sink: Option<Arc<dyn LogSink>>,
    /// Applied to every renderer record before key redaction; `None` from it drops the record.
    pub record_filter: Option<RecordFilter>,
    /// What the primary log is called in the bundle and in the [`ClearReport`]. Default `renderer`.
    pub primary_source_name: String,
    /// The log files the window may tail, clear and reveal by name (see [`NamedLog`]). Empty by
    /// default. When two entries share a name, the first one is used.
    pub named_logs: Vec<NamedLog>,
}

impl fmt::Debug for LogsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogsConfig")
            .field("app_name", &self.app_name)
            .field("app_version", &self.app_version)
            .field("build", &self.build)
            .field("log_path", &self.log_path)
            .field("max_file_bytes", &self.max_file_bytes)
            .field("queue_capacity", &self.queue_capacity)
            .field("batch_cap", &self.batch_cap)
            .field("owner_only", &self.owner_only)
            .field("redaction", &self.redaction)
            .field("collection", &self.collection)
            .field("extra_sources", &self.extra_sources)
            .field("clear_sources", &self.clear_sources)
            .field("settings", &self.settings)
            .field("sink", &self.sink.is_some())
            .field("record_filter", &self.record_filter.is_some())
            .field("primary_source_name", &self.primary_source_name)
            .field("named_logs", &self.named_logs)
            .finish()
    }
}

/// One log that [`LogsRuntime::clear`] clears besides the renderer log: a name for the report and
/// what clears it. The renderer cannot name or add one; the app configures them natively.
#[derive(Clone)]
pub struct ClearSource {
    name: String,
    clear: Arc<dyn Fn() -> io::Result<()> + Send + Sync>,
}

impl ClearSource {
    /// A source cleared by `clear`, for example a `tracing` family:
    /// `ClearSource::new("shell", move || guard.clear())` over the app's
    /// `Arc<rightkit_logs::TracingGuard>`.
    pub fn new(
        name: impl Into<String>,
        clear: impl Fn() -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            clear: Arc::new(clear),
        }
    }

    /// A JSONL log at `path`: removes that file and its one rotated predecessor through
    /// [`JsonlStore::clear`]. A log that is already absent clears successfully. For a log that
    /// keeps more rotated files use [`ClearSource::jsonl_generations`].
    pub fn jsonl(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self::jsonl_generations(name, path, 1)
    }

    /// Like [`ClearSource::jsonl`] for a log written with `generations` rotated predecessors
    /// (`.1` through `.N`): every one of them is removed.
    pub fn jsonl_generations(
        name: impl Into<String>,
        path: impl Into<PathBuf>,
        generations: u32,
    ) -> Self {
        let store = JsonlStore::new(path, 0).with_generations(generations);
        Self::new(name, move || store.clear())
    }

    /// The name the [`ClearReport`] uses.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Debug for ClearSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClearSource")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Describes the app's non-secret settings for a collected bundle. Called on every collect, so it
/// reports the settings as they are then; its value is redacted and scrubbed before it is stored.
#[derive(Clone)]
pub struct SettingsSnapshot(Arc<dyn Fn() -> Value + Send + Sync>);

impl SettingsSnapshot {
    pub fn new(snapshot: impl Fn() -> Value + Send + Sync + 'static) -> Self {
        Self(Arc::new(snapshot))
    }
}

impl fmt::Debug for SettingsSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SettingsSnapshot").finish_non_exhaustive()
    }
}

impl LogsConfig {
    /// The configuration the six apps share: a 4 MiB log, a 1024-record queue,
    /// [`DEFAULT_BATCH_CAP`], the default collection bounds and [`SUITE_KEY_FRAGMENTS`] redacted.
    pub fn new(
        app_name: impl Into<String>,
        app_version: impl Into<String>,
        log_path: impl Into<PathBuf>,
    ) -> Self {
        let mut redaction = RedactionPolicy::default();
        for fragment in SUITE_KEY_FRAGMENTS {
            redaction
                .additional_key_fragments
                .insert(fragment.to_owned());
        }
        Self {
            app_name: app_name.into(),
            app_version: app_version.into(),
            build: "release".into(),
            log_path: log_path.into(),
            max_file_bytes: 4 * 1024 * 1024,
            queue_capacity: 1024,
            batch_cap: DEFAULT_BATCH_CAP,
            owner_only: false,
            redaction,
            collection: CollectionPolicy::default(),
            extra_sources: Vec::new(),
            clear_sources: Vec::new(),
            settings: None,
            sink: None,
            record_filter: None,
            primary_source_name: "renderer".into(),
            named_logs: Vec::new(),
        }
    }

    /// Add log files the window may tail, clear and reveal by name (see [`NamedLog`]). Clearing
    /// every log with [`LogsRuntime::clear`] does not include them: add a [`ClearSource`] for that.
    #[must_use]
    pub fn with_named_logs(mut self, logs: impl IntoIterator<Item = NamedLog>) -> Self {
        self.named_logs.extend(logs);
        self
    }
}

/// What one write did with its batch. Counts only; nothing here claims the queued records are on
/// disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteReport {
    /// Records the renderer sent.
    pub received: usize,
    /// Dropped by the recording gate (nothing is stored while it is off).
    pub muted: usize,
    /// Not an object, a bad event name, the reserved `logs_dropped` name. A record whose other fields do not
    /// parse (a bad level, say) is kept as a Warn, not counted here.
    pub invalid: usize,
    /// Serialised larger than [`MAX_EVENT_BYTES`].
    pub oversize: usize,
    /// Dropped by [`LogsConfig::record_filter`].
    pub filtered: usize,
    /// Dropped by [`cap_batch`] (the batch also starts with one `logs_dropped` record).
    pub capped: usize,
    /// Queued on the non-blocking writer.
    pub queued: usize,
    /// Refused by a full writer queue.
    pub queue_dropped: usize,
    /// `error` records appended synchronously.
    pub errors_appended: usize,
    /// `error` records whose synchronous append failed.
    pub errors_failed: usize,
}

/// What one clear did, source by source. Names only: a failure carries its error text scrubbed of
/// user names and URL secrets, and nothing here says what the source held.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearReport {
    /// Sources cleared, in the order they ran (`renderer` first).
    pub cleared: Vec<String>,
    /// Sources that failed. Every source is attempted, so a failure never hides a later one.
    pub failed: Vec<ClearFailure>,
}

/// One source [`LogsRuntime::clear`] could not clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearFailure {
    pub source: String,
    /// The error, passed through [`scrub_text`] and [`redact_url_text`].
    pub error: String,
}

impl ClearReport {
    /// True when no source failed.
    pub fn is_complete(&self) -> bool {
        self.failed.is_empty()
    }

    /// The command's answer: the report when complete, otherwise an error naming every failed
    /// source (`clear failed for: <source> (<error>), ...`), so a partial clear is never a success.
    pub fn into_result(self) -> Result<Self, ShellError> {
        if self.is_complete() {
            return Ok(self);
        }
        let failed: Vec<String> = self
            .failed
            .iter()
            .map(|f| format!("{} ({})", f.source, f.error))
            .collect();
        Err(ShellError::Other(format!(
            "clear failed for: {}",
            failed.join(", ")
        )))
    }
}

/// The renderer's collect options. Only bounded numeric knobs exist: no path, URL or policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CollectOptions {
    /// Fewer events than the native policy allows; never more.
    pub max_events: Option<usize>,
}

/// The configured logging runtime: store, writer, recording gate and collect policy. Plain Rust, no
/// Tauri types, so it is tested without a webview.
pub struct LogsRuntime {
    store: Arc<JsonlStore>,
    writer: AsyncWriter,
    sources: Vec<LogSource>,
    metadata: BundleMetadata,
    policy: CollectionPolicy,
    redaction: RedactionPolicy,
    batch_cap: usize,
    clear_sources: Vec<ClearSource>,
    settings: Option<SettingsSnapshot>,
    sink: Option<Arc<dyn LogSink>>,
    record_filter: Option<RecordFilter>,
    primary_name: String,
    named_logs: Vec<NamedLog>,
}

/// Replace every string leaf with its scrubbed form: free-text identifiers first
/// ([`scrub_text`]), then URLs and secret parameters ([`redact_url_text`]).
pub fn sanitize_strings(value: &mut Value) {
    match value {
        Value::String(text) => {
            let clean = redact_url_text(&scrub_text(text));
            if clean != *text {
                *text = clean;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(sanitize_strings),
        Value::Object(map) => map.values_mut().for_each(sanitize_strings),
        _ => {}
    }
}

/// True for a usable event name: non-empty, bounded, no control characters, and not the marker name
/// only [`cap_batch`] may write.
pub fn valid_event_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_EVENT_NAME_BYTES
        && !name.chars().any(char::is_control)
        && name != LOGS_DROPPED_EVENT
}

/// A batch after checking, before the cap: the usable records and the counts of what was refused.
#[derive(Debug, Default)]
pub struct PreparedBatch {
    pub records: Vec<EventRecord>,
    pub invalid: usize,
    pub oversize: usize,
    pub filtered: usize,
}

/// Check, redact and scrub a renderer batch (see the module documentation).
pub fn prepare_batch(events: Vec<Value>, redaction: &RedactionPolicy) -> PreparedBatch {
    prepare_batch_filtered(events, redaction, None)
}

/// [`prepare_batch`] with a [`RecordFilter`] applied to each record before key redaction.
pub fn prepare_batch_filtered(
    events: Vec<Value>,
    redaction: &RedactionPolicy,
    filter: Option<&RecordFilter>,
) -> PreparedBatch {
    let mut out = PreparedBatch::default();
    for mut event in events {
        if !event.is_object() {
            out.invalid += 1;
            continue;
        }
        if let Some(filter) = filter {
            match catch_unwind(AssertUnwindSafe(|| filter(event))) {
                Ok(Some(kept)) => event = kept,
                Ok(None) => {
                    out.filtered += 1;
                    continue;
                }
                Err(_) => {
                    out.invalid += 1;
                    continue;
                }
            }
            if !event.is_object() {
                out.invalid += 1;
                continue;
            }
        }
        let size = serde_json::to_vec(&event).map_or(usize::MAX, |bytes| bytes.len());
        if size > MAX_EVENT_BYTES {
            out.oversize += 1;
            continue;
        }
        redaction.redact_value(&mut event);
        // A record that does not parse is kept as a Warn carrying its event name (or `unknown`), never
        // dropped: the renderer's report that something happened outlives its malformed fields.
        let name = event
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let mut record = serde_json::from_value::<EventRecord>(event).unwrap_or_else(|_| {
            let ts_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            EventRecord::new(ts_ms, Level::Warn, name)
        });
        if !valid_event_name(&record.event) {
            out.invalid += 1;
            continue;
        }
        for field in record.fields.values_mut() {
            sanitize_strings(field);
        }
        out.records.push(record);
    }
    out
}

impl LogsRuntime {
    /// Build the store and spawn the writer. The log file is created by the first append.
    pub fn new(config: LogsConfig) -> io::Result<Self> {
        let mut store = JsonlStore::new(config.log_path.clone(), config.max_file_bytes);
        if config.owner_only {
            store = store.with_owner_only(true);
        }
        let store = Arc::new(store);
        let writer = AsyncWriter::spawn(Arc::clone(&store), config.queue_capacity)?;
        let primary_name = if config.primary_source_name.is_empty() {
            "renderer".to_owned()
        } else {
            config.primary_source_name
        };
        let mut sources = vec![LogSource::new(primary_name.clone(), config.log_path)];
        sources.extend(config.extra_sources);
        let mut policy = config.collection;
        policy.redaction = config.redaction.clone();
        Ok(Self {
            store,
            writer,
            sources,
            metadata: BundleMetadata {
                app_name: config.app_name,
                app_version: config.app_version,
                build: config.build,
                os: std::env::consts::OS.to_owned(),
                settings: Value::Object(Default::default()),
            },
            policy,
            redaction: config.redaction,
            batch_cap: config.batch_cap.max(1),
            clear_sources: config.clear_sources,
            settings: config.settings,
            sink: config.sink,
            record_filter: config.record_filter,
            primary_name,
            named_logs: config.named_logs,
        })
    }

    fn named_log(&self, name: &str) -> Result<&NamedLog, ShellError> {
        self.named_logs
            .iter()
            .find(|log| log.name == name)
            .ok_or_else(|| ShellError::Invalid("unknown log name".into()))
    }

    /// The end of the [`NamedLog`] called `name`: at most `max_bytes` (never more than
    /// [`MAX_TAIL_BYTES`]) are read from the end of the file. A character cut by either edge of the
    /// window is dropped, and other invalid UTF-8 reads as U+FFFD. A log that does not exist yet is
    /// empty. The text is returned as the file holds it, with no redaction.
    pub fn tail_named(&self, name: &str, max_bytes: u64) -> Result<String, ShellError> {
        let log = self.named_log(name)?;
        match std::fs::symlink_metadata(&log.path) {
            Ok(meta) if !meta.is_file() => {
                return Err(ShellError::Invalid("the log is not a regular file".into()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
            Err(error) => return Err(named_log_error("read", &error)),
        }
        let bytes = rightkit_logs::tail_bytes(&log.path, max_bytes.min(MAX_TAIL_BYTES))
            .map_err(|error| named_log_error("read", &error))?;
        Ok(tail_text(&bytes))
    }

    /// Remove the [`NamedLog`] called `name` and its `.1` rotated predecessor through
    /// [`JsonlStore::clear`]. A log that is already absent clears successfully. This goes straight
    /// to the files, not through the [`LogsConfig::sink`].
    pub fn clear_named(&self, name: &str) -> Result<(), ShellError> {
        let log = self.named_log(name)?;
        JsonlStore::new(log.path.clone(), 0)
            .clear()
            .map_err(|error| named_log_error("clear", &error))
    }

    /// Show the [`NamedLog`] called `name` in the system file manager, or its folder when the file
    /// does not exist yet.
    pub fn reveal_named(&self, name: &str) -> Result<(), ShellError> {
        use rightkit_child_process::reveal::{reveal, PathScope};

        let log = self.named_log(name)?;
        let folder = log
            .path
            .parent()
            .ok_or_else(|| ShellError::Invalid("the log has no folder".into()))?;
        let target = match std::fs::symlink_metadata(&log.path) {
            Ok(_) => log.path.as_path(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => folder,
            Err(error) => return Err(named_log_error("reveal", &error)),
        };
        let scope = PathScope::new([folder]).map_err(|error| named_log_error("reveal", &error))?;
        reveal(target, &scope).map_err(|error| named_log_error("reveal", &error))
    }

    /// The app's diagnostics switch. Off: writes store nothing (errors included) and count nothing as
    /// dropped. Records already queued are still written.
    pub fn set_recording(&self, enabled: bool) {
        self.writer.set_recording(enabled);
    }

    pub fn recording(&self) -> bool {
        self.writer.recording()
    }

    /// The store, for the app's own synchronous records.
    pub fn store(&self) -> &Arc<JsonlStore> {
        &self.store
    }

    /// The non-blocking writer, for the app's own records.
    pub fn writer(&self) -> &AsyncWriter {
        &self.writer
    }

    /// Failures the store absorbed (see [`StoreStatus`]).
    pub fn store_status(&self) -> StoreStatus {
        self.store.status()
    }

    /// Wait up to `timeout` for the writer to attempt everything queued before this call. A bounded
    /// acknowledgement only: `true` is not a claim that the records are on stable storage.
    pub fn flush(&self, timeout: Duration) -> bool {
        self.writer.flush(timeout)
    }

    /// Store a renderer batch (see the module documentation). Blocking: an `error` record is
    /// appended on the calling thread.
    pub fn write(&self, events: Vec<Value>) -> WriteReport {
        let mut report = WriteReport {
            received: events.len(),
            ..WriteReport::default()
        };
        if !self.writer.recording() {
            report.muted = report.received;
            return report;
        }
        let prepared = prepare_batch_filtered(events, &self.redaction, self.record_filter.as_ref());
        report.invalid = prepared.invalid;
        report.oversize = prepared.oversize;
        report.filtered = prepared.filtered;
        let before = prepared.records.len();
        let batch = cap_batch(prepared.records, self.batch_cap);
        // `cap_batch` counts its marker toward the cap; it exists only when it dropped records.
        report.capped = if before > self.batch_cap.max(1) {
            before - (batch.len() - 1)
        } else {
            0
        };
        let mut unflushed = false;
        for record in batch {
            if let Some(sink) = &self.sink {
                let Ok(value) = serde_json::to_value(&record) else {
                    report.invalid += 1;
                    continue;
                };
                if record.level == Level::Error {
                    if unflushed {
                        sink.flush(ORDER_FLUSH_TIMEOUT);
                        unflushed = false;
                    }
                    match sink.append_sync(&value) {
                        Ok(()) => report.errors_appended += 1,
                        Err(_) => report.errors_failed += 1,
                    }
                } else if sink.append(value) {
                    report.queued += 1;
                    unflushed = true;
                } else {
                    report.queue_dropped += 1;
                }
                continue;
            }
            if record.level == Level::Error {
                if unflushed {
                    // Arrival order across the two paths. Bounded; a miss only reorders.
                    self.writer.flush(ORDER_FLUSH_TIMEOUT);
                    unflushed = false;
                }
                match self.store.append(&record) {
                    Ok(()) => report.errors_appended += 1,
                    Err(_) => report.errors_failed += 1,
                }
            } else if self.writer.append(record) {
                report.queued += 1;
                unflushed = true;
            } else {
                report.queue_dropped += 1;
            }
        }
        report
    }

    /// The support bundle: the renderer log and the extra sources, bounded by the collect policy,
    /// key-redacted and scrubbed ([`sanitize_strings`]) a second time over the collected text. The
    /// settings snapshot, when configured, is taken now (see the module documentation).
    pub fn collect(&self, options: Option<CollectOptions>) -> DiagnosticsBundle {
        let mut policy = self.policy.clone();
        if let Some(max) = options.and_then(|o| o.max_events) {
            policy.max_events = max.clamp(1, self.policy.max_events.max(1));
        }
        let mut metadata = self.metadata.clone();
        if let Some(settings) = &self.settings {
            metadata.settings = self.settings_value(settings);
        }
        if let Some(sink) = &self.sink {
            // The sink's files are read from disk: let everything queued so far reach them first.
            sink.flush(ORDER_FLUSH_TIMEOUT);
        }
        let mut bundle = collect_diagnostics(&self.sources, metadata, &policy);
        sanitize_strings(&mut bundle.metadata.settings);
        for source in &mut bundle.sources {
            source.events.iter_mut().for_each(sanitize_strings);
        }
        bundle
    }

    /// The settings snapshot, key-redacted then scrubbed. A snapshot that panics is replaced by an
    /// error object: the support bundle is worth more without settings than not at all.
    fn settings_value(&self, settings: &SettingsSnapshot) -> Value {
        let mut value = catch_unwind(AssertUnwindSafe(|| (settings.0)()))
            .unwrap_or_else(|_| serde_json::json!({"error": "settings snapshot unavailable"}));
        self.redaction.redact_value(&mut value);
        sanitize_strings(&mut value);
        value
    }

    /// Clear the primary log (`renderer` unless [`LogsConfig::primary_source_name`] says otherwise; through
    /// the [`LogsConfig::sink`] when there is one) and then every [`LogsConfig::clear_sources`] entry, in
    /// order. A source that fails, or panics, is reported and the rest still run.
    pub fn clear(&self) -> ClearReport {
        let mut report = ClearReport::default();
        match &self.sink {
            Some(sink) => attempt_clear(&mut report, &self.primary_name, || sink.clear()),
            None => attempt_clear(&mut report, &self.primary_name, || self.store.clear()),
        }
        for source in &self.clear_sources {
            attempt_clear(&mut report, &source.name, || (source.clear)());
        }
        report
    }
}

/// A failed operation on a named log. The text is scrubbed, so no user name leaves with it.
fn named_log_error(action: &str, error: &io::Error) -> ShellError {
    let message = format!(
        "{action} log: {}",
        redact_url_text(&scrub_text(&error.to_string()))
    );
    match error.kind() {
        io::ErrorKind::NotFound => ShellError::FileNotFound(message),
        io::ErrorKind::PermissionDenied => ShellError::PermissionDenied(message),
        _ => ShellError::Io(message),
    }
}

/// Text of a byte tail whose edges may fall inside a UTF-8 character.
fn tail_text(bytes: &[u8]) -> String {
    // A window that starts inside a character starts with up to three continuation bytes.
    let start = bytes
        .iter()
        .take(3)
        .take_while(|&&byte| byte & 0b1100_0000 == 0b1000_0000)
        .count();
    let mut bytes = &bytes[start..];
    // A write in progress can leave the last character incomplete.
    if let Err(error) = std::str::from_utf8(bytes) {
        if error.error_len().is_none() {
            bytes = &bytes[..error.valid_up_to()];
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Run one clear and record its outcome in `report`.
fn attempt_clear(report: &mut ClearReport, name: &str, clear: impl FnOnce() -> io::Result<()>) {
    match catch_unwind(AssertUnwindSafe(clear)) {
        Ok(Ok(())) => report.cleared.push(name.to_owned()),
        Ok(Err(error)) => report.failed.push(ClearFailure {
            source: name.to_owned(),
            error: redact_url_text(&scrub_text(&error.to_string())),
        }),
        Err(_) => report.failed.push(ClearFailure {
            source: name.to_owned(),
            error: "clear panicked".to_owned(),
        }),
    }
}

/// Create the runtime and register it as managed state for the commands. When the app set up the
/// [`early`] appender, the runtime adopts its recording switch.
pub fn install(app: &AppHandle<Wry>, config: LogsConfig) -> io::Result<()> {
    let runtime = LogsRuntime::new(config)?;
    early::adopt(&runtime);
    let _ = app.manage(runtime);
    Ok(())
}

/// The app's own native records, before and after the runtime exists, in one value the app keeps in
/// a `static`.
///
/// Until [`NativeLog::install`] a record is appended synchronously to the file, under the
/// diagnostics choice `persisted_enabled` answers; that is asked once, on first need, so an "off"
/// choice survives a relaunch before any record is written. After it, records go through the managed
/// [`LogsRuntime`] (same file, writer and gate as the renderer's). Unlike [`early`], the gate starts
/// from what was persisted rather than off, and a failed early append is reported on stderr as
/// `<stderr_prefix>early log not written (<error>)`. Records are stored as given, with no
/// redaction: keep them to event names, levels and non-sensitive details.
pub struct NativeLog {
    log_path: fn() -> PathBuf,
    max_file_bytes: u64,
    persisted_enabled: fn() -> bool,
    stderr_prefix: &'static str,
    app: OnceLock<AppHandle<Wry>>,
    gate: OnceLock<AtomicBool>,
    early_store: OnceLock<JsonlStore>,
}

impl NativeLog {
    /// `log_path` and `max_file_bytes` must be those of the [`LogsConfig`] later installed.
    pub const fn new(
        log_path: fn() -> PathBuf,
        max_file_bytes: u64,
        persisted_enabled: fn() -> bool,
        stderr_prefix: &'static str,
    ) -> Self {
        Self {
            log_path,
            max_file_bytes,
            persisted_enabled,
            stderr_prefix,
            app: OnceLock::new(),
            gate: OnceLock::new(),
            early_store: OnceLock::new(),
        }
    }

    fn gate(&self) -> &AtomicBool {
        self.gate
            .get_or_init(|| AtomicBool::new((self.persisted_enabled)()))
    }

    fn runtime(&self) -> Option<tauri::State<'_, LogsRuntime>> {
        self.app.get()?.try_state::<LogsRuntime>()
    }

    /// [`install`] the runtime with the gate as it stands and send later records through it. Call
    /// once, in `setup`.
    pub fn install(&self, app: &AppHandle<Wry>, config: LogsConfig) -> Result<(), String> {
        install(app, config).map_err(|error| error.to_string())?;
        if let Some(runtime) = app.try_state::<LogsRuntime>() {
            runtime.set_recording(self.gate().load(Ordering::Relaxed));
        }
        if self.app.set(app.clone()).is_err() {
            return Err("logs are already installed".to_string());
        }
        Ok(())
    }

    /// The diagnostics switch, for both the early path and the runtime.
    pub fn set_enabled(&self, enabled: bool) {
        self.gate().store(enabled, Ordering::Relaxed);
        if let Some(runtime) = self.runtime() {
            runtime.set_recording(enabled);
        }
    }

    /// Store one record; nothing while the switch is off.
    pub fn append(&self, event: EventRecord) {
        if let Some(runtime) = self.runtime() {
            let is_error = event.level == Level::Error;
            if runtime.writer().append(event) && is_error {
                // Error records come from startup failures and panic hooks that may abort the
                // process next; wait briefly so they reach the file.
                runtime.flush(ORDER_FLUSH_TIMEOUT);
            }
            return;
        }
        if self.gate().load(Ordering::Relaxed) {
            let store = self
                .early_store
                .get_or_init(|| JsonlStore::new((self.log_path)(), self.max_file_bytes));
            if let Err(error) = store.append(&event) {
                eprintln!("{}early log not written ({error})", self.stderr_prefix);
            }
        }
    }

    pub fn record(&self, event: impl Into<String>, level: Level) {
        self.append(EventRecord::new(now_ms(), level, event));
    }

    /// Record an event with a free-form `detail` field (an error text, a panic location).
    pub fn record_detail(&self, event: impl Into<String>, level: Level, detail: impl Into<String>) {
        self.append(
            EventRecord::new(now_ms(), level, event)
                .with_field("detail", Value::String(detail.into())),
        );
    }

    /// Record, as a warning, a step whose failure changes nothing for the caller.
    pub fn note_failure<T, E: fmt::Display>(&self, event: &str, result: Result<T, E>) {
        if let Err(error) = result {
            self.record_detail(event, Level::Warn, error.to_string());
        }
    }
}

/// One app event carrying only the fields whose keys are in `allowed`; the rest are dropped.
pub fn allowed_event(
    now_ms: i64,
    level: Level,
    event: &str,
    fields: &[(&str, &str)],
    allowed: &[&str],
) -> EventRecord {
    let mut record = EventRecord::new(now_ms, level, event);
    for (key, value) in fields {
        if allowed.contains(key) {
            record = record.with_field(*key, Value::String((*value).to_string()));
        }
    }
    record
}

/// Append an [`allowed_event`] stamped now to the managed runtime's store; without a runtime it is
/// reported on stderr.
pub fn record_allowed(
    app: &AppHandle<Wry>,
    level: Level,
    event: &str,
    fields: &[(&str, &str)],
    allowed: &[&str],
) {
    let now_ms = now_ms();
    match app.try_state::<LogsRuntime>() {
        Some(runtime) => {
            runtime
                .store()
                .append_best_effort(&allowed_event(now_ms, level, event, fields, allowed));
        }
        None => eprintln!("[logs] no log runtime: shell event {event} was not recorded"),
    }
}

/// Install the runtime with its event file at `logs/events.jsonl` under the app data directory.
///
/// # Errors
///
/// The directory could not be resolved, or the runtime could not be installed.
pub fn install_in_data_dir(app: &AppHandle<Wry>, name: &str, version: &str) -> Result<(), String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("app data dir: {error}"))?;
    let config = LogsConfig::new(name, version, root.join("logs").join("events.jsonl"));
    install(app, config).map_err(|error| error.to_string())
}

/// [`record_allowed`] for the outcome of one step: `result` is `ok` or `failed`, `code` the code of
/// that outcome, and the level follows it.
pub fn record_outcome(
    app: &AppHandle<Wry>,
    event: &str,
    succeeded: bool,
    success_code: &str,
    failure_code: &str,
    allowed: &[&str],
) {
    let (level, result, code) = if succeeded {
        (Level::Info, "ok", success_code)
    } else {
        (Level::Error, "failed", failure_code)
    };
    record_allowed(
        app,
        level,
        event,
        &[("result", result), ("code", code)],
        allowed,
    );
}

/// Append one record with its fields, stamped now. Nothing happens before the runtime is installed.
pub fn record_fields(
    app: &AppHandle<Wry>,
    level: Level,
    event: &str,
    fields: impl IntoIterator<Item = (String, Value)>,
) {
    let Some(runtime) = app.try_state::<LogsRuntime>() else {
        return;
    };
    let mut record = EventRecord::new(now_ms(), level, event);
    for (key, value) in fields {
        record = record.with_field(key, value);
    }
    runtime.store().append_best_effort(&record);
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// A process-global appender for records written before the runtime exists: the panic hook and
/// startup errors, which have no `AppHandle` to reach a [`LogsRuntime`] through.
///
/// [`configure`](early::configure) it first thing in `main` with the same file and size limit as the
/// [`LogsConfig`] the app will install; [`append`](early::append) then writes each record
/// synchronously to that file (so a record written just before an abort is not lost) while the
/// gate set by [`set_recording`](early::set_recording) is on. It writes nothing until the app has
/// switched recording on, so an app whose diagnostics choice is "off" stays silent. When
/// [`install`] runs, the runtime takes over the same file and adopts the switch; the app can keep
/// calling [`append`](early::append) for records with no runtime in reach. Records are appended
/// as given, with no redaction: keep them to event names, levels and non-sensitive details.
pub mod early {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    use rightkit_logs::{EventRecord, JsonlStore};

    use super::LogsRuntime;

    static STORE: OnceLock<JsonlStore> = OnceLock::new();
    static RECORDING: AtomicBool = AtomicBool::new(false);
    static GATE_SET: AtomicBool = AtomicBool::new(false);

    /// Point the early appender at `log_path`, rotating at `max_file_bytes` (`0` disables rotation).
    /// The first call wins; returns `false` when it was already configured.
    pub fn configure(log_path: impl Into<PathBuf>, max_file_bytes: u64) -> bool {
        STORE.set(JsonlStore::new(log_path, max_file_bytes)).is_ok()
    }

    /// The diagnostics gate of the early path (default off). Records are appended only while on.
    pub fn set_recording(enabled: bool) {
        GATE_SET.store(true, Ordering::Relaxed);
        RECORDING.store(enabled, Ordering::Relaxed);
    }

    /// Append `event` when the early appender is configured and recording; absorbs failure.
    pub fn append(event: &EventRecord) {
        if !RECORDING.load(Ordering::Relaxed) {
            return;
        }
        if let Some(store) = STORE.get() {
            store.append_best_effort(event);
        }
    }

    /// The runtime starts with the gate the app set on the early path, when it set one.
    pub(super) fn adopt(runtime: &LogsRuntime) {
        if GATE_SET.load(Ordering::Relaxed) {
            runtime.set_recording(RECORDING.load(Ordering::Relaxed));
        }
    }
}

/// A command whose state was never registered is `unsupported`, not a silent success.
pub fn require_registered(registered: bool) -> Result<(), ShellError> {
    if registered {
        Ok(())
    } else {
        Err(ShellError::Unsupported(
            "diagnostic logging is not configured".into(),
        ))
    }
}

/// The caller check of every log command: the central host policy when host services are
/// installed, the shell-wide app caller gate otherwise.
fn authorize(webview: &Webview<Wry>, action: &str) -> Result<(), ShellError> {
    #[cfg(feature = "host-services")]
    crate::host::authorize_or_app_gate(webview, crate::host::ServiceId::LOGS, action)?;
    #[cfg(not(feature = "host-services"))]
    {
        let _ = action;
        crate::caller_gate::require_app_caller(webview)?;
    }
    Ok(())
}

fn runtime_of(app: &AppHandle<Wry>) -> Result<(), ShellError> {
    require_registered(app.try_state::<LogsRuntime>().is_some())
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ShellError> + Send + 'static,
) -> Result<T, ShellError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| ShellError::Other(e.to_string()))?
}

/// Store a batch of renderer records (`{ events }`). Answers the [`WriteReport`].
#[tauri::command]
pub async fn rightkit_logs_write(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    events: Vec<Value>,
) -> Result<WriteReport, ShellError> {
    authorize(&webview, "write")?;
    runtime_of(&app)?;
    blocking(move || Ok(app.state::<LogsRuntime>().write(events))).await
}

/// Collect the support bundle (`{ opts }`, optional).
#[tauri::command]
pub async fn rightkit_logs_collect(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    opts: Option<CollectOptions>,
) -> Result<DiagnosticsBundle, ShellError> {
    authorize(&webview, "collect")?;
    runtime_of(&app)?;
    blocking(move || Ok(app.state::<LogsRuntime>().collect(opts))).await
}

/// Clear the renderer log and every configured clear source. Answers the [`ClearReport`] when all
/// cleared; rejects naming each failed source after attempting all of them, otherwise.
#[tauri::command]
pub async fn rightkit_logs_clear(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<ClearReport, ShellError> {
    authorize(&webview, "clear")?;
    runtime_of(&app)?;
    blocking(move || app.state::<LogsRuntime>().clear().into_result()).await
}

/// The end of a named log (`{ name, maxBytes }`, see [`LogsRuntime::tail_named`]).
#[tauri::command]
pub async fn rightkit_logs_tail(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    name: String,
    max_bytes: u64,
) -> Result<String, ShellError> {
    authorize(&webview, "tail")?;
    runtime_of(&app)?;
    blocking(move || app.state::<LogsRuntime>().tail_named(&name, max_bytes)).await
}

/// Clear one named log (`{ name }`, see [`LogsRuntime::clear_named`]).
#[tauri::command]
pub async fn rightkit_logs_clear_named(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    name: String,
) -> Result<(), ShellError> {
    authorize(&webview, "clear")?;
    runtime_of(&app)?;
    blocking(move || app.state::<LogsRuntime>().clear_named(&name)).await
}

/// Show one named log in the system file manager (`{ name }`, see
/// [`LogsRuntime::reveal_named`]).
#[tauri::command]
pub async fn rightkit_logs_reveal(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    name: String,
) -> Result<(), ShellError> {
    authorize(&webview, "reveal")?;
    runtime_of(&app)?;
    blocking(move || app.state::<LogsRuntime>().reveal_named(&name)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unparseable_record_is_kept_as_warn_with_its_name() {
        let batch = prepare_batch(
            vec![
                json!({"event": "ui_click", "level": "loud", "ts_ms": "yesterday"}),
                json!({"event": "ok", "level": "info", "ts_ms": 1}),
                json!({"level": "loud"}),
                json!("not an object"),
            ],
            &RedactionPolicy::default(),
        );
        assert_eq!(batch.invalid, 1);
        assert_eq!(batch.records.len(), 3);
        assert_eq!(batch.records[0].event, "ui_click");
        assert_eq!(batch.records[0].level, Level::Warn);
        assert_eq!(batch.records[1].event, "ok");
        assert_eq!(batch.records[2].event, "unknown");
    }
}

// The renderer log commands' core: batch checks, the cap with its `logs_dropped` marker, the recording
// gate, synchronous error records, the scrubbed support bundle, and the clear sources. Runs on
// `LogsRuntime`, which has no Tauri types; the command wrappers only add the caller check.
#[cfg(test)]
mod runtime_tests {
    use super::{
        prepare_batch, require_registered, sanitize_strings, valid_event_name, ClearSource,
        CollectOptions, LogsConfig, LogsRuntime, SettingsSnapshot, MAX_EVENT_BYTES,
    };
    use crate::error::ShellError;
    use rightkit_logs::LOGS_DROPPED_EVENT;
    use serde_json::{json, Value};
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    fn event(n: i64, level: &str, name: &str) -> Value {
        json!({"schema_version": 1, "ts_ms": n, "level": level, "event": name})
    }

    fn config(dir: &Path) -> LogsConfig {
        LogsConfig::new("DemoApp", "1.2.3", dir.join("logs").join("events.jsonl"))
    }

    fn runtime(dir: &Path, batch_cap: usize) -> LogsRuntime {
        let mut config = config(dir);
        config.batch_cap = batch_cap;
        LogsRuntime::new(config).unwrap()
    }

    fn lines(rt: &LogsRuntime) -> Vec<Value> {
        match std::fs::read_to_string(rt.store().path()) {
            Ok(text) => text
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn names(rt: &LogsRuntime) -> Vec<String> {
        lines(rt)
            .iter()
            .map(|v| v["event"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn bad_records_are_counted_and_a_named_one_that_fails_to_parse_is_kept_as_a_warning() {
        let rt_dir = tempfile::tempdir().unwrap();
        let rt = runtime(rt_dir.path(), 500);
        let huge = json!({
            "schema_version": 1, "ts_ms": 1, "level": "info", "event": "big",
            "blob": "x".repeat(MAX_EVENT_BYTES + 1)
        });
        let report = rt.write(vec![
            event(1, "info", "ok_one"),
            json!("not an object"),
            json!({"schema_version": 1, "ts_ms": 2, "level": "loud", "event": "bad_level"}),
            json!({"schema_version": 1, "ts_ms": 3, "level": "info"}),
            event(4, "info", ""),
            // Only the shell writes the marker; the renderer cannot forge one.
            event(5, "warn", LOGS_DROPPED_EVENT),
            huge,
            event(6, "info", "ok_two"),
        ]);
        assert_eq!(report.received, 8);
        // Refused: the non-object, the empty name and the forged marker.
        assert_eq!(report.invalid, 3);
        assert_eq!(report.oversize, 1);
        assert_eq!(report.queued, 4);
        assert!(rt.flush(Duration::from_secs(5)));
        assert_eq!(names(&rt), ["ok_one", "bad_level", "unknown", "ok_two"]);
        let stored = lines(&rt);
        assert_eq!(stored[1]["level"], "warn");
        assert_eq!(stored[2]["level"], "warn");
    }

    #[test]
    fn event_names_are_bounded_plain_text() {
        assert!(valid_event_name("app_started"));
        assert!(!valid_event_name(""));
        assert!(!valid_event_name("a\nb"));
        assert!(!valid_event_name(&"n".repeat(129)));
        assert!(!valid_event_name(LOGS_DROPPED_EVENT));
    }

    #[test]
    fn a_batch_over_the_cap_keeps_the_newest_and_leads_with_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime(dir.path(), 10);
        let batch: Vec<Value> = (0..25)
            .map(|n| event(n, "info", &format!("e{n}")))
            .collect();
        let report = rt.write(batch);
        // Ten records fit: the marker plus the newest nine; sixteen were dropped.
        assert_eq!(report.capped, 16);
        assert_eq!(report.queued, 10);
        assert!(rt.flush(Duration::from_secs(5)));
        let written = lines(&rt);
        assert_eq!(written.len(), 10);
        assert_eq!(written[0]["event"], LOGS_DROPPED_EVENT);
        assert_eq!(written[0]["level"], "warn");
        assert_eq!(written[0]["dropped"], 16);
        assert_eq!(written[1]["event"], "e16");
        assert_eq!(written[9]["event"], "e24");
    }

    #[test]
    fn the_recording_gate_stores_nothing_and_counts_no_drop() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime(dir.path(), 500);
        assert!(rt.recording());
        rt.set_recording(false);
        let report = rt.write(vec![
            event(1, "info", "muted_info"),
            event(2, "error", "muted_error"),
        ]);
        assert_eq!(report.muted, 2);
        assert_eq!(
            report.queued + report.errors_appended + report.queue_dropped,
            0
        );
        assert_eq!(rt.writer().dropped(), 0);
        assert!(rt.flush(Duration::from_secs(5)));
        assert!(
            lines(&rt).is_empty(),
            "nothing is stored while the gate is off"
        );
        rt.set_recording(true);
        rt.write(vec![event(3, "info", "heard")]);
        assert!(rt.flush(Duration::from_secs(5)));
        assert_eq!(names(&rt), ["heard"]);
    }

    #[test]
    fn error_records_are_appended_synchronously_and_in_arrival_order() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime(dir.path(), 500);
        let report = rt.write(vec![
            event(1, "info", "before"),
            event(2, "error", "boom"),
            event(3, "info", "after"),
        ]);
        assert_eq!(report.errors_appended, 1);
        assert_eq!(report.errors_failed, 0);
        // No flush: the error line is already on disk, and the record queued before it precedes it.
        let at_return = names(&rt);
        assert!(at_return.contains(&"boom".to_owned()), "{at_return:?}");
        let before = at_return.iter().position(|n| n == "before").unwrap();
        let boom = at_return.iter().position(|n| n == "boom").unwrap();
        assert!(before < boom);
        assert!(rt.flush(Duration::from_secs(5)));
        assert_eq!(names(&rt), ["before", "boom", "after"]);
    }

    #[test]
    fn sensitive_keys_and_text_are_redacted_before_they_are_stored() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime(dir.path(), 500);
        let mut e = event(1, "info", "navigated");
        e["note"] = json!("opened https://example.test/cb?access_token=SECRETVALUE&x=1");
        e["file_path"] = json!("/Users/ada/private/plan.docx");
        e["api_key"] = json!("sk-abcdefghijklmnopqrstuvwxyz");
        e["detail"] = json!({"url": "https://example.test/a?b=c", "count": 3});
        rt.write(vec![e]);
        assert!(rt.flush(Duration::from_secs(5)));
        let stored = lines(&rt).remove(0);
        let text = stored.to_string();
        assert!(!text.contains("SECRETVALUE"), "{text}");
        assert!(!text.contains("plan.docx"), "{text}");
        assert!(!text.contains("sk-abcdef"), "{text}");
        assert!(!text.contains("b=c"), "{text}");
        assert_eq!(stored["detail"]["count"], 3);
        assert!(stored["note"].as_str().unwrap().contains("example.test"));
    }

    #[test]
    fn prepare_batch_checks_before_the_cap() {
        let config = LogsConfig::new("DemoApp", "1", "events.jsonl");
        let prepared = prepare_batch(
            vec![event(1, "info", "a"), json!(7), event(2, "debug", "b")],
            &config.redaction,
        );
        assert_eq!(prepared.records.len(), 2);
        assert_eq!(prepared.invalid, 1);
        assert_eq!(prepared.oversize, 0);
    }

    #[test]
    fn sanitize_strings_reaches_every_leaf() {
        let mut v = json!({"a": ["see https://h.test/p?token=ABC123"], "n": 5, "o": {"s": "mail ada@example.com"}});
        sanitize_strings(&mut v);
        let text = v.to_string();
        assert!(!text.contains("ABC123"), "{text}");
        assert!(!text.contains("ada@example.com"), "{text}");
        assert_eq!(v["n"], 5);
    }

    #[test]
    fn the_support_bundle_is_bounded_scrubbed_and_carries_the_native_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime(dir.path(), 500);
        let mut batch: Vec<Value> = (0..20)
            .map(|n| event(n, "info", &format!("e{n}")))
            .collect();
        batch[19]["note"] = json!("see https://example.test/x?code=ZZZ999");
        rt.write(batch);
        assert!(rt.flush(Duration::from_secs(5)));

        let bundle = rt.collect(None);
        assert_eq!(bundle.metadata.app_name, "DemoApp");
        assert_eq!(bundle.metadata.app_version, "1.2.3");
        assert_eq!(bundle.sources.len(), 1);
        assert_eq!(bundle.sources[0].name, "renderer");
        assert_eq!(bundle.sources[0].events.len(), 20);
        assert!(!serde_json::to_string(&bundle).unwrap().contains("ZZZ999"));

        // The renderer may ask for fewer events, never more than the native policy.
        let few = rt.collect(Some(CollectOptions {
            max_events: Some(5),
        }));
        assert_eq!(few.sources[0].events.len(), 5);
        let many = rt.collect(Some(CollectOptions {
            max_events: Some(usize::MAX),
        }));
        assert_eq!(many.sources[0].events.len(), 20);
    }

    #[test]
    fn the_support_bundle_carries_the_settings_snapshot_redacted_and_scrubbed() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut config = config(dir.path());
        config.settings = Some(SettingsSnapshot::new({
            let calls = Arc::clone(&calls);
            move || {
                json!({
                    "theme": "dark",
                    "collects": calls.fetch_add(1, Ordering::SeqCst) + 1,
                    "api_key": "sk-abcdefghijklmnopqrstuvwxyz",
                    "log_path": "/Users/ada/private/events.jsonl",
                    "endpoint": "https://example.test/cb?code=ZZZ999",
                    "nested": {"auth_token": "tok-123", "retries": 3}
                })
            }
        }));
        let rt = LogsRuntime::new(config).unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "taken at collect, not at build"
        );

        let settings = rt.collect(None).metadata.settings;
        assert_eq!(settings["theme"], "dark");
        assert_eq!(settings["collects"], 1);
        assert_eq!(settings["nested"]["retries"], 3);
        let text = settings.to_string();
        for leaked in ["sk-abcdef", "/Users/ada", "ZZZ999", "tok-123"] {
            assert!(!text.contains(leaked), "{leaked} in {text}");
        }
        assert_ne!(settings["api_key"], "sk-abcdefghijklmnopqrstuvwxyz");
        assert_ne!(settings["log_path"], "/Users/ada/private/events.jsonl");
        // Every collect asks again, so the bundle shows the settings as they are then.
        assert_eq!(rt.collect(None).metadata.settings["collects"], 2);
    }

    #[test]
    fn a_panicking_settings_snapshot_yields_the_error_object_and_the_bundle_still_builds() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.settings = Some(SettingsSnapshot::new(|| panic!("settings are locked")));
        let rt = LogsRuntime::new(config).unwrap();
        rt.write(vec![event(1, "info", "a")]);
        assert!(rt.flush(Duration::from_secs(5)));

        let bundle = rt.collect(None);

        assert_eq!(
            bundle.metadata.settings,
            json!({"error": "settings snapshot unavailable"})
        );
        assert_eq!(bundle.sources[0].events.len(), 1);
    }

    #[test]
    fn a_runtime_without_a_settings_snapshot_keeps_an_empty_object() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime(dir.path(), 500);
        assert_eq!(rt.collect(None).metadata.settings, json!({}));
    }

    #[test]
    fn collect_options_carry_no_path_or_url() {
        let ok: CollectOptions = serde_json::from_str(r#"{"maxEvents":3}"#).unwrap();
        assert_eq!(ok.max_events, Some(3));
        assert_eq!(
            serde_json::from_str::<CollectOptions>("{}").unwrap(),
            CollectOptions::default()
        );
        for hostile in [
            r#"{"path":"C:\\x"}"#,
            r#"{"url":"https://example.test"}"#,
            r#"{"maxEvents":3,"logPath":"/etc/passwd"}"#,
        ] {
            assert!(
                serde_json::from_str::<CollectOptions>(hostile).is_err(),
                "{hostile}"
            );
        }
    }

    /// Seed a JSONL log and its rotated predecessor.
    fn seed_jsonl(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "{\"event\":\"now\"}\n").unwrap();
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".1");
        std::fs::write(rotated, "{\"event\":\"before\"}\n").unwrap();
    }

    #[test]
    fn an_absent_jsonl_source_clears_successfully() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.clear_sources = vec![ClearSource::jsonl("engine", dir.path().join("none.jsonl"))];
        let report = LogsRuntime::new(config).unwrap().clear();
        assert_eq!(report.cleared, ["renderer", "engine"]);
        assert!(report.is_complete());
    }

    #[test]
    fn a_failing_source_is_reported_and_does_not_stop_the_sources_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let ran_last = Arc::new(AtomicBool::new(false));
        let mut config = config(dir.path());
        config.clear_sources = vec![
            ClearSource::new("first", || Ok(())),
            ClearSource::new("broken", || {
                Err(io::Error::other(
                    "cannot remove /Users/ada/private/plan.jsonl: https://example.test/x?token=ABC123",
                ))
            }),
            ClearSource::new("panics", || panic!("clear source exploded")),
            ClearSource::new("last", {
                let ran_last = Arc::clone(&ran_last);
                move || {
                    ran_last.store(true, Ordering::SeqCst);
                    Ok(())
                }
            }),
        ];
        let rt = LogsRuntime::new(config).unwrap();

        let report = rt.clear();

        assert!(ran_last.load(Ordering::SeqCst), "a later source still ran");
        assert_eq!(report.cleared, ["renderer", "first", "last"]);
        let failed: Vec<&str> = report.failed.iter().map(|f| f.source.as_str()).collect();
        assert_eq!(failed, ["broken", "panics"]);
        assert!(!report.is_complete());
        // The scrubbers remove the user name and the URL secret from the report and the rejection.
        let wire = serde_json::to_string(&report).unwrap();
        for leaked in ["/Users/ada", "ABC123", "exploded"] {
            assert!(!wire.contains(leaked), "{leaked} in {wire}");
        }
        match report.into_result() {
            Err(ShellError::Other(message)) => {
                assert!(
                    message.starts_with("clear failed for: broken ("),
                    "{message}"
                );
                assert!(message.contains("), panics (clear panicked)"), "{message}");
                assert!(!message.contains("ABC123"), "{message}");
            }
            other => panic!("a partial clear must be an error, got {other:?}"),
        }
    }

    #[test]
    fn a_command_without_registered_state_is_unsupported() {
        assert!(require_registered(true).is_ok());
        match require_registered(false) {
            Err(ShellError::Unsupported(message)) => assert!(message.contains("not configured")),
            other => panic!("expected unsupported, got {other:?}"),
        }
    }

    #[test]
    fn a_jsonl_source_with_more_generations_clears_every_rotated_file() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("engine.jsonl");
        seed_jsonl(&log);
        for n in 2..=3 {
            let mut rotated = log.as_os_str().to_owned();
            rotated.push(format!(".{n}"));
            std::fs::write(rotated, "{\"event\":\"older\"}\n").unwrap();
        }
        let mut config = LogsConfig::new(
            "DemoApp",
            "1.2.3",
            dir.path().join("logs").join("events.jsonl"),
        );
        config.clear_sources = vec![ClearSource::jsonl_generations("engine", &log, 3)];
        let report = LogsRuntime::new(config).unwrap().clear();
        assert!(report.is_complete(), "{report:?}");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("engine.jsonl"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

#[cfg(test)]
mod early_log_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::LazyLock;

    #[test]
    fn early_records_follow_the_persisted_choice_asked_once() {
        static DIR: LazyLock<tempfile::TempDir> =
            LazyLock::new(|| tempfile::tempdir().expect("folder"));
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn path() -> PathBuf {
            DIR.path().join("events.jsonl")
        }
        fn off() -> bool {
            ASKED.fetch_add(1, Ordering::SeqCst);
            false
        }
        let log = NativeLog::new(path, 1024 * 1024, off, "test: ");
        assert_eq!(ASKED.load(Ordering::SeqCst), 0);
        log.record("muted", Level::Error);
        assert!(!path().exists());
        log.set_enabled(true);
        log.record_detail("heard", Level::Error, "why");
        log.note_failure("fine", Ok::<(), &str>(()));
        log.note_failure("step_failed", Err::<(), _>("broke"));
        let text = std::fs::read_to_string(path()).expect("log");
        assert!(!text.contains("muted") && !text.contains("fine"));
        assert!(text.contains("heard") && text.contains("why"));
        assert!(text.contains("step_failed") && text.contains("broke"));
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_persisted_on_choice_records_before_setup() {
        static DIR: LazyLock<tempfile::TempDir> =
            LazyLock::new(|| tempfile::tempdir().expect("folder"));
        fn path() -> PathBuf {
            DIR.path().join("events.jsonl")
        }
        let log = NativeLog::new(path, 0, || true, "test: ");
        log.record("boot", Level::Info);
        assert!(std::fs::read_to_string(path())
            .expect("log")
            .contains("boot"));
        log.set_enabled(false);
        log.record("after", Level::Info);
        assert!(!std::fs::read_to_string(path())
            .expect("log")
            .contains("after"));
    }
}
