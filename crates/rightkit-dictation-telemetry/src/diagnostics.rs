//! The diagnostics a user exports or sends: the dictation logs and crash reports, redacted, in one
//! archive.
//!
//! [`Diagnostics`] owns the sources, the limits and the order of the steps. The application gives
//! its name, its non-secret settings, its allow list and its wording in [`DiagnosticsSpec`].

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_child_process::reveal::{self, PathScope};
use rightkit_crash::export::{
    export_archive, ExportLimits, ExportMode, ExportNames, ExportRequest, LogFile, ReportAllowList,
};
use rightkit_logs::{
    BundleMetadata, CollectionPolicy, DiagnosticsBundle, LogSource, RedactionPolicy,
};
use rightkit_transcript_library::file_store::AtomicWrite;
use serde_json::{json, Value};

use crate::telemetry;

const LIMITS: ExportLimits = ExportLimits {
    log_tail_bytes: 10 * 1024 * 1024,
    max_staged_bytes: 128 * 1024 * 1024,
    max_archive_bytes: 128 * 1024 * 1024,
    max_native_file_bytes: 16 * 1024 * 1024,
    max_native_files: 4,
    max_report_bytes: 256 * 1024,
    max_reports: 32,
    max_report_total_bytes: 4 * 1024 * 1024,
};

/// Keys of a dictation log record whose value is something the user said or selected.
const CONTENT_KEYS: [&str; 6] = [
    "text",
    "phrase",
    "query",
    "raw_text",
    "probe_text",
    "selected_text",
];

/// Threads the dictation runtime and its framework name. Every report allow list trusts them.
const RUNTIME_THREADS: &[&str] = &[
    "tokio-runtime-worker",
    "rightkit-telemetry-writer",
    "legacy-telemetry-cleanup",
    "silero_vad_load",
    "coreml-frontend-lookahead",
    "engine-prewarm",
    "engine-event-consumer",
    "engine-rewarm",
    "engine-info-restart",
    "model-update-prompt",
    "hr-asr-reload-coordinator",
    "hr-engine-command-probe-log",
    "dictation-engine-events",
    "dictation-engine-lifecycle",
    "hr-engine-worker",
    "hr-engine-worker-events",
    "hr-file-transcribe",
    "hr-kws-worker",
    "hr-main-asr-worker",
    "hr-owner-diagnostics",
    "hr-sidecar-bridge",
    "hr-speech-accept",
    "hr-speech-conn",
    "hr-speech-file",
    "hr-speech-queue",
    "hr-speech-send",
    "hr-speech-yield",
];
/// Crates of the dictation runtime and its framework a stack frame may start with.
const RUNTIME_SYMBOL_ROOTS: &[&str] = &[
    "rightkit_dictation_command_host",
    "rightkit_dictation_inference",
    "rightkit_dictation_runtime",
    "rightkit_dictation_telemetry",
    "rightkit_dictation_models",
    "rightkit_dictation_app_runtime",
    "rightkit_dictation_engine",
    "tauri",
    "tokio",
];

/// What one application supplies.
#[derive(Clone, Copy)]
pub struct DiagnosticsSpec {
    /// Names the archive (`<app_name>-diagnostics.zip`) and the bundle.
    pub app_name: &'static str,
    pub app_version: &'static str,
    /// A file of the application's data folder.
    pub data_file: fn(&str) -> PathBuf,
    /// The settings that are safe to share.
    pub settings: fn() -> Value,
    /// Log events left out of the archive because they carry content.
    pub content_events: &'static [&'static str],
    /// The crash report values that are kept as they are. The dictation runtime's own thread names
    /// and crates are added to `threads` and `symbol_roots`.
    pub report_allow: ReportAllowList<'static>,
    /// What the archive says about its redaction.
    pub redaction_note: &'static str,
    /// What the archive says about native dumps that are in it.
    pub native_included_note: &'static str,
    /// What the archive says about native dumps that are not in it.
    pub native_excluded_note: &'static str,
    pub upload_url: &'static str,
    pub max_upload_bytes: u64,
}

/// The diagnostics of one application, for a `static`.
pub struct Diagnostics(pub DiagnosticsSpec);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn open_scope(path: &Path) -> Result<PathScope, String> {
    PathScope::new([path]).map_err(|error| error.to_string())
}

/// Open `path`, and nothing outside it, in the system's file manager.
pub fn open_folder(path: &Path) -> Result<(), String> {
    open_scope(path)
        .and_then(|scope| reveal::open_folder(path, &scope).map_err(|error| error.to_string()))
        .map_err(|error| format!("open diagnostics folder: {error}"))
}

/// The redaction of every log an export contains: the standard policy and the content keys.
pub fn redaction() -> RedactionPolicy {
    let mut policy = RedactionPolicy::default();
    for key in CONTENT_KEYS {
        policy.additional_exact_keys.insert(key.to_string());
    }
    policy
}

/// The engine's two logs.
pub fn engine_sources() -> Vec<LogSource> {
    vec![
        LogSource::new("engine", telemetry::engine_log_path()),
        LogSource::new("engine-command", telemetry::engine_command_log_path()),
    ]
}

/// The logs next to the application's own.
pub fn extra_sources() -> Vec<LogSource> {
    let mut sources = engine_sources();
    sources.push(LogSource::new(
        "onboarding-recognition-setup",
        telemetry::onboarding_calibration_log_path(),
    ));
    sources
}

/// A redacted bundle of the dictation logs, without crash reports.
#[derive(Clone, Copy)]
pub struct BundleSpec {
    pub app_name: &'static str,
    pub app_version: &'static str,
    /// The settings that are safe to share.
    pub settings: fn() -> Value,
    /// The logs next to the application's own: [`engine_sources`] or [`extra_sources`].
    pub sources: fn() -> Vec<LogSource>,
}

impl BundleSpec {
    fn collect(&self) -> DiagnosticsBundle {
        let mut sources = vec![LogSource::new("app", telemetry::log_path())];
        sources.extend((self.sources)());
        rightkit_logs::collect_diagnostics(
            &sources,
            BundleMetadata {
                app_name: self.app_name.to_string(),
                app_version: self.app_version.to_string(),
                build: "release".to_string(),
                os: format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
                settings: (self.settings)(),
            },
            &CollectionPolicy {
                redaction: redaction(),
                ..CollectionPolicy::default()
            },
        )
    }

    /// The bundle as readable JSON.
    pub fn read(&self) -> Result<String, String> {
        telemetry::flush_pending_logs()?;
        serde_json::to_string_pretty(&self.collect())
            .map_err(|_| "serialize diagnostics failed".to_string())
    }

    /// Write [`BundleSpec::read`] to `<folder>/<file_prefix>-<unix ms>.json`, show it in the
    /// system's file manager and answer with its path.
    pub fn export_and_reveal(
        &self,
        folder: &Path,
        file_prefix: &str,
        write: AtomicWrite,
    ) -> Result<String, String> {
        let text = self.read()?;
        let path = folder.join(format!("{file_prefix}-{}.json", now_ms()));
        write(&path, text.as_bytes())
            .map_err(|error| format!("write diagnostics export: {error}"))?;
        open_scope(folder)
            .and_then(|scope| reveal::reveal(&path, &scope).map_err(|error| error.to_string()))
            .map_err(|error| format!("reveal diagnostics export: {error}"))?;
        Ok(path.to_string_lossy().into_owned())
    }
}

/// Writes the renderer's records through the telemetry writer, in its order.
pub struct TelemetrySink;

impl rightkit_logs::LogSink for TelemetrySink {
    fn append(&self, value: Value) -> bool {
        telemetry::append_or_stderr(value);
        true
    }

    fn append_sync(&self, value: &Value) -> std::io::Result<()> {
        telemetry::append_or_stderr(value.clone());
        telemetry::flush_pending_logs().map_err(std::io::Error::other)
    }

    fn flush(&self, _timeout: Duration) -> bool {
        telemetry::flush_pending_logs().is_ok()
    }

    fn clear(&self) -> std::io::Result<()> {
        telemetry::clear_local_logs().map_err(std::io::Error::other)
    }
}

impl Diagnostics {
    fn bundle(&self) -> BundleSpec {
        BundleSpec {
            app_name: self.0.app_name,
            app_version: self.0.app_version,
            settings: self.0.settings,
            sources: extra_sources,
        }
    }

    fn names(&self) -> ExportNames {
        let base = format!("{}-diagnostics", self.0.app_name);
        ExportNames {
            archive: format!("{base}.zip"),
            fingerprint: format!(".{base}.sha256"),
            upload_archive_prefix: format!("{base}-upload-"),
            staging_dir: base,
        }
    }

    fn manifest(&self, native: bool) -> serde_json::Map<String, Value> {
        let mut fields = serde_json::Map::new();
        for (key, value) in [
            ("app_name", self.0.app_name),
            ("app_version", self.0.app_version),
            ("redaction", self.0.redaction_note),
            (
                "native_crash_artifacts",
                if native {
                    self.0.native_included_note
                } else {
                    self.0.native_excluded_note
                },
            ),
        ] {
            fields.insert(key.to_string(), json!(value));
        }
        fields
    }

    fn threads(&self) -> Vec<&'static str> {
        [RUNTIME_THREADS, self.0.report_allow.threads].concat()
    }

    fn symbol_roots(&self) -> Vec<&'static str> {
        [RUNTIME_SYMBOL_ROOTS, self.0.report_allow.symbol_roots].concat()
    }

    fn archive(&self, mode: ExportMode, native: bool) -> Result<PathBuf, String> {
        telemetry::flush_pending_logs()?;
        let summary = serde_json::to_value(self.bundle().collect())
            .map_err(|_| "serialize diagnostics summary failed".to_string())?;
        let logs: Vec<LogFile> = [
            telemetry::log_path(),
            telemetry::engine_log_path(),
            telemetry::engine_command_log_path(),
            telemetry::onboarding_calibration_log_path(),
        ]
        .into_iter()
        .map(|current| LogFile {
            rotated: rightkit_logs::rotated_generation_path(&current, 1),
            current,
        })
        .collect();
        let crash_dir = (self.0.data_file)("crash");
        let threads = self.threads();
        let symbol_roots = self.symbol_roots();
        let report_allow = ReportAllowList {
            threads: &threads,
            symbol_roots: &symbol_roots,
            ..self.0.report_allow
        };
        export_archive(&ExportRequest {
            root: &(self.0.data_file)("diagnostics-exports"),
            names: &self.names(),
            limits: LIMITS,
            mode,
            logs: &logs,
            content_events: self.0.content_events,
            sanitize: &|value| {
                *value = rightkit_dictation_core::redact_diagnostic_event(std::mem::take(value));
            },
            redaction: &redaction(),
            summary_name: "diagnostics-summary.json",
            summary: &summary,
            crash_dir: Some(crash_dir.as_path()),
            report_allow: &report_allow,
            include_native_dumps: native,
            manifest_fields: &self.manifest(native),
            exported_at_ms: now_ms(),
        })
    }

    /// Write the archive for the user. Native dumps can hold memory contents, so they are in it
    /// only when the user asked for them.
    pub fn export(&self, include_native_dumps: bool) -> Result<PathBuf, String> {
        self.archive(ExportMode::Local, include_native_dumps)
    }

    /// [`Diagnostics::export`], then show the archive in the system's file manager.
    pub fn export_and_reveal(&self, include_native_dumps: bool) -> Result<String, String> {
        let archive = self.export(include_native_dumps)?;
        let folder = archive
            .parent()
            .ok_or_else(|| "reveal diagnostics ZIP: archive has no parent folder".to_string())?;
        open_scope(folder)
            .and_then(|scope| reveal::reveal(&archive, &scope).map_err(|error| error.to_string()))
            .map_err(|error| format!("reveal diagnostics ZIP: {error}"))?;
        Ok(archive.to_string_lossy().into_owned())
    }

    /// Upload an archive, which never holds a native dump, optionally tied to a feedback message.
    pub fn send(
        &self,
        feedback_id: Option<&str>,
        submission_id: Option<&str>,
    ) -> Result<String, String> {
        let archive = self.archive(ExportMode::Upload, false)?;
        crate::feedback::upload_diagnostics_archive(
            &archive,
            self.0.upload_url,
            self.0.max_upload_bytes,
            self.0.app_version,
            feedback_id,
            submission_id,
        )
    }

    /// The bundle as readable JSON.
    pub fn read(&self) -> Result<String, String> {
        self.bundle().read()
    }
}

/// The non-secret dictation settings a diagnostics report carries: the platform and an allow list
/// of settings values. Lists are reported by their length only.
pub fn settings_projection(
    settings: &rightkit_dictation_core::settings::SettingsBlob,
) -> serde_json::Value {
    let platform_snapshot = crate::system_identity::current().diagnostics_json();
    serde_json::json!({
        "platform": platform_snapshot,
        "diagnostics_enabled": settings.diagnostics_enabled,
        "developer_mode": settings.developer_mode,
        "asr_compute_profile": settings.asr_compute_profile,
        "asr_detailed_telemetry": settings.asr_detailed_telemetry,
        "diagnostic_audio_capture": settings.diagnostic_audio_capture,
        "diagnostic_unredacted_logs": settings.diagnostic_unredacted_logs,
        "asr_backend": settings.asr_backend,
        "dictation_language": settings.dictation_language,
        "transcript_cleanup": settings.transcript_cleanup,
        "ai_polish_enabled": settings.ai_polish_enabled,
        "ai_polish_mode": settings.ai_polish_mode,
        "delivery_method": settings.delivery_method,
        "screenshot_destination": settings.screenshot_destination,
        "audio_conditioning": settings.audio_conditioning,
        "push_to_talk": settings.push_to_talk,
        "middle_mouse_recording": settings.middle_mouse_recording,
        "onboarding_complete": settings.onboarding_complete,
        "onboarding_version": settings.onboarding_version,
        "settings_schema_version": settings.schema_version,
        "snippets_count": settings.snippets.as_ref().map_or(0, |items| items.len()),
        "replacements_count": settings.replacements.as_ref().map_or(0, |items| items.len()),
        "extra_key_count": settings.extras.len()
    })
}

/// The projected keys a bundle leaves out by default: where screenshots go and the first-run state.
pub const DEFAULT_OMIT: &[&str] = &[
    "screenshot_destination",
    "onboarding_complete",
    "onboarding_version",
];

/// [`settings_projection`] without the top-level keys in `omit`.
pub fn settings_projection_without(
    settings: &rightkit_dictation_core::settings::SettingsBlob,
    omit: &[&str],
) -> Value {
    let mut report = settings_projection(settings);
    if let Some(fields) = report.as_object_mut() {
        fields.retain(|key, _| !omit.contains(&key.as_str()));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_omissions_leave_the_bundle() {
        let report = settings_projection_without(&Default::default(), DEFAULT_OMIT);
        for key in DEFAULT_OMIT {
            assert!(report.get(*key).is_none(), "{key}");
        }
        assert!(report.get("delivery_method").is_some());
    }

    #[test]
    fn the_settings_projection_reports_lists_by_length_only() {
        let settings = rightkit_dictation_core::settings::SettingsBlob {
            replacements: Some(
                [("secret phrase".to_string(), "secret text".to_string())]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        };
        let report = settings_projection(&settings);
        assert_eq!(report["replacements_count"], 1);
        assert_eq!(report["snippets_count"], 0);
        assert!(!report.to_string().contains("secret"));
        let shorter = settings_projection_without(&settings, &["onboarding_version"]);
        assert!(shorter.get("onboarding_version").is_none());
        assert_eq!(
            shorter.as_object().map(|fields| fields.len() + 1),
            report.as_object().map(|fields| fields.len())
        );
    }

    const EXAMPLE: Diagnostics = Diagnostics(DiagnosticsSpec {
        app_name: "Example",
        app_version: "1.2.3",
        data_file: |name| std::env::temp_dir().join(name),
        settings: || json!({}),
        content_events: &[],
        report_allow: ReportAllowList {
            kinds: &[],
            process_kinds: &[],
            app_names: &[],
            versions: &[],
            threads: &[],
            source_files: &[],
            symbol_roots: &[],
        },
        redaction_note: "redacted",
        native_included_note: "included",
        native_excluded_note: "excluded",
        upload_url: "https://example.invalid",
        max_upload_bytes: 1,
    });

    #[test]
    fn the_runtime_names_join_the_application_allow_list() {
        let mut spec = EXAMPLE.0;
        spec.report_allow.threads = &["example-thread"];
        spec.report_allow.symbol_roots = &["example_crate"];
        let diagnostics = Diagnostics(spec);
        let threads = diagnostics.threads();
        assert_eq!(threads.len(), RUNTIME_THREADS.len() + 1);
        assert!(threads.contains(&"rightkit-telemetry-writer"));
        assert!(threads.contains(&"example-thread"));
        let roots = diagnostics.symbol_roots();
        assert_eq!(roots.len(), RUNTIME_SYMBOL_ROOTS.len() + 1);
        assert!(roots.contains(&"example_crate"));
        assert!(threads.len() <= 128 && roots.len() <= 128);
    }

    #[test]
    fn what_the_user_said_is_a_redacted_key() {
        let policy = redaction();
        for key in ["text", "raw_text", "selected_text"] {
            assert!(policy.additional_exact_keys.contains(key), "{key}");
        }
    }

    #[test]
    fn the_archive_carries_the_application_name() {
        let names = EXAMPLE.names();
        assert_eq!(names.archive, "Example-diagnostics.zip");
        assert_eq!(names.fingerprint, ".Example-diagnostics.sha256");
        assert_eq!(names.staging_dir, "Example-diagnostics");
        assert_eq!(names.upload_archive_prefix, "Example-diagnostics-upload-");
    }

    #[test]
    fn the_manifest_says_whether_native_dumps_are_inside() {
        assert_eq!(EXAMPLE.manifest(true)["native_crash_artifacts"], "included");
        assert_eq!(
            EXAMPLE.manifest(false)["native_crash_artifacts"],
            "excluded"
        );
    }
}
