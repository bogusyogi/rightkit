#![deny(unsafe_code)]

#[cfg(feature = "timeline")]
pub mod activity;
pub mod android;
mod atomic;
mod changed;
mod child_logs;
mod classes;
mod collect;
mod consent;
mod detached;
mod event;
mod host;
pub mod identity;
mod known;
pub mod kv;
pub mod line_log;
#[cfg(feature = "log-bridge")]
mod log_bridge;
mod outbox;
mod privacy_scan;
mod recent;
mod redact;
mod rotate;
pub mod scrub;
pub mod secrets;
mod series;
pub mod source_guard;
#[cfg(feature = "tracing")]
mod stderr_fmt;
#[cfg(feature = "tracing")]
mod stderr_tracing;
mod store;
pub mod switch_log;
pub mod system;
mod textlog;
#[cfg(feature = "timeline")]
pub mod timeline;
#[cfg(feature = "tracing")]
mod tracing_file;
mod upload;
mod value_writer;
mod webview_batch;
mod writer;

pub use changed::ChangedLines;
pub use child_logs::{stderr_sink, EventFile};
pub use classes::{ClassRetention, ClassRule, ClassedLog};
pub use collect::{
    collect_diagnostics, prepare_diagnostic_events, BundleMetadata, CollectionPolicy,
    CollectionStats, DiagnosticsBundle, LogSource, PreparedEvents, SourceDiagnostics,
};
pub use consent::{Consent, ConsentStore};
pub use detached::{DetachedLog, DrainReport, Drainer};
pub use event::{cap_batch, EventRecord, Level, DEFAULT_BATCH_CAP, LOGS_DROPPED_EVENT};
pub use host::{
    DiagnosticHost, DiagnosticService, HostOperation, HostOperationError, LogHost, LogService,
};
pub use known::{KnownSecrets, KNOWN_SECRET_MARKER};
#[cfg(feature = "log-bridge")]
pub use log_bridge::init_log_bridge;
pub use outbox::{EnqueueError, Outbox, OutboxConfig, OutboxEvent, OutboxHealth, OutboxStatus};
pub use privacy_scan::{
    scan_privacy, scan_store_privacy, PrivacyFinding, PrivacyKind, PrivacyReport,
};
pub use recent::RecentJsonl;
pub use redact::RedactionPolicy;
pub use rotate::{rotated_generation_path, RotatedNaming};
pub use scrub::{
    redact_json_pairs, redact_json_pairs_with_marker, redact_quoted, redact_url_text,
    redact_value_with_keys, scrub_text, scrub_text_counted, scrub_text_report, scrub_text_with,
    scrub_value, scrub_value_counted, RedactionCounts, ScrubOptions,
};
#[cfg(feature = "token-hash")]
pub use scrub::{redact_key_tokens, redact_key_tokens_with, KeyTokenRule};
pub use series::{
    MetricsConfig, MetricsStore, Point, Sample, SeriesKind, Tier, LATENCY_BUCKETS_MS,
};
#[cfg(feature = "tracing")]
pub use stderr_fmt::stderr_layer;
#[cfg(feature = "tracing")]
pub use stderr_tracing::{install_stderr_tracing, install_stderr_tracing_or_noop};
pub use store::{
    read_capped_text, read_last_lines, read_line_tail, tail_bytes, JsonlStore, JsonlStoreConfig,
    LineCutoff, LineTail, RetainReport, StoreStatus,
};
pub use textlog::{capture_stderr, RotatingTextWriter, StderrCapture, StderrLine};
#[cfg(feature = "tracing")]
pub use tracing_file::{
    collect_tracing_diagnostics, install_tracing, install_tracing_or_noop, tracing_layer,
    tracing_layer_checked, tracing_log_sources, LogWriterStatus, TracingFileConfig, TracingGuard,
};
#[cfg(feature = "http")]
pub use upload::HttpTransport;
pub use upload::{
    backoff_secs, validate_endpoint, EndpointError, FlushReport, FlushState, HttpOutcome,
    Scheduler, Telemetry, Transport, TransportError, UploadConfig, Uploader,
    PAYLOAD_SCHEMA_VERSION,
};
pub use value_writer::{LogSink, ValueWriter, ValueWriterConfig, WriterError};
pub use webview_batch::{webview_batch, WebviewEvent};
pub use writer::{AsyncWriter, FailureReporting, FailureStatus, StderrReporter};

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod last_lines_tests {
    #[test]
    fn keeps_the_end_and_says_when_it_cut() {
        let path = std::env::temp_dir().join(format!("last-lines-{}", std::process::id()));
        std::fs::write(&path, "one\ntwo\nthree\n").expect("write");
        let file = std::fs::File::open(&path).expect("open");
        let (lines, truncated) = super::read_last_lines(file, 1024, 2, 3).expect("read");
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(lines, ["two", "thr"]);
        assert!(truncated);
    }
}
