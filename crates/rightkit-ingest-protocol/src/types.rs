use serde::{Deserialize, Serialize};

// Frontend ↔ Rust contract (mirrors src-tauri/src/contract.rs + src/contract.ts)
// ---------------------------------------------------------------------------

pub use rightkit_library::{
    HistorySort, TranscriptImport, TranscriptVariant, TranscriptVariantInfo, TranscriptVariantKind,
    HISTORY_PAGE_MAX, HISTORY_PAGE_SIZE,
};
pub use rightkit_media_fetch::protocol::{
    entitlements_snapshot_for_tier, AuthStateSnapshot, EntitlementsSnapshot, ErrorKind,
    ImageDownloadMeta, JobInfo, Kind, LicenseTier, PreparedArtifact, Stage,
    FREE_CONCURRENT_DOWNLOADS, FREE_MAX_TRANSCRIPT_SECONDS, MEDIA_ACTION_DOWNLOAD_IMAGES,
    PRO_CONCURRENT_DOWNLOADS,
};
pub use rightkit_media_fetch::{AudioQuality, MediaAction, MediaSpec, VideoQuality};

// NOTE: the frontend `DisplayJob` (src/contract.ts) adds a UI-only `msg` field
// that is NOT part of the `JobInfo` wire struct. Do not add a Rust field named `msg` there
// without reconciling the TS type: a silent name collision would let the engine
// overwrite the frontend's derived status line.

/// A submit refused because the same normalized URL is already queued or
/// running (#109). `existing_job_id` names the job that is already doing the
/// work. A finished job never matches: an explicit re-run is always allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateSubmission {
    /// The input the caller submitted, as given.
    pub input: String,
    /// Id of the active job that already covers this URL.
    pub existing_job_id: String,
}

/// Typed result of a queue submit: either the job was queued, or it was
/// skipped as a duplicate of an active job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitOutcome {
    Queued,
    Duplicate(DuplicateSubmission),
}

/// Prefix that marks a duplicate inside the string rejection the engine RPC
/// carries (`SubmitJobs` replies list refusals as strings).
pub const DUPLICATE_REJECTION_PREFIX: &str = "duplicate_submission:";

/// Encode a duplicate as the engine's string rejection. Round-trips through
/// [`parse_duplicate_rejection`].
pub fn duplicate_rejection_text(duplicate: &DuplicateSubmission) -> String {
    // serde_json cannot fail for a struct of two strings.
    let json = serde_json::to_string(duplicate).unwrap_or_default();
    format!("{DUPLICATE_REJECTION_PREFIX}{json}")
}

/// Decode a string rejection produced by [`duplicate_rejection_text`]. Any
/// other rejection (or a malformed payload) returns `None`.
pub fn parse_duplicate_rejection(reason: &str) -> Option<DuplicateSubmission> {
    let json = reason.strip_prefix(DUPLICATE_REJECTION_PREFIX)?;
    serde_json::from_str(json).ok()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobEvent {
    pub id: String,
    pub stage: Stage,
    pub pct: u8,
    pub msg: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub error_kind: Option<ErrorKind>,
    #[serde(default)]
    pub needs_auth: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobKindEvent {
    pub id: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryRow {
    pub id: String,
    pub url: String,
    pub kind: Kind,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub duration_s: Option<f64>,
    pub created_at: String,
    pub txt_path: Option<String>,
    pub md_path: Option<String>,
    pub srt_path: Option<String>,
    pub slide_dir: Option<String>,
    pub snippet: Option<String>,
    pub media_path: Option<String>,
    pub media_meta: Option<String>,
    pub media_action: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptDetail {
    pub id: String,
    pub url: String,
    pub kind: Kind,
    pub title: Option<String>,
    /// Full text on `GetTranscriptFull`; a bounded preview on `GetTranscript`
    /// (see `variants` and `GetTranscriptVariant` for the full text).
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub md_text: Option<String>,
    #[serde(default)]
    pub timed_text: Option<String>,
    #[serde(default)]
    pub timed_md_text: Option<String>,
    #[serde(default)]
    pub srt: Option<String>,
    pub slides: Vec<String>,
    pub media_path: Option<String>,
    pub media_meta: Option<String>,
    pub media_action: Option<String>,
    /// Per-variant availability and byte size. Empty on `GetTranscriptFull`.
    #[serde(default)]
    pub variants: Vec<TranscriptVariantInfo>,
    /// Seconds into the source where Free-tier transcription stopped. `None`
    /// means the transcript covers the full source (Pro or shorter than cap).
    #[serde(default)]
    pub truncated_at_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub output_dir: String,
    pub cookies_path: Option<String>,
    pub ort_dylib_path: Option<String>,
    pub keep_media: bool,
    /// Retained for the persisted settings.json format. This engine holds no speech model
    /// (speech runs in the speech service), so the engine ignores it.
    #[serde(default)]
    pub model_dir: Option<String>,
    /// Optional override for the downloads folder (kept audio/video). When
    /// unset, the engine uses the OS Downloads folder, then `output_dir/downloads`.
    #[serde(default)]
    pub downloads_dir: Option<String>,
    /// Also save a trimmed `.fit.md` (focused article copy) for each article.
    /// Defaults on; a file that lacks the key keeps the default.
    #[serde(default = "default_article_fit_copy")]
    pub article_fit_copy: bool,
    /// Minutes the speech model stays loaded after the last job before it is
    /// released so another Right Suite app can use it. `0` never unloads. A
    /// file that lacks the key keeps the default (1 minute).
    #[serde(default = "default_model_idle_minutes")]
    pub model_idle_minutes: u32,
}

fn default_article_fit_copy() -> bool {
    true
}

/// Default speech-model idle unload, in minutes.
pub const DEFAULT_MODEL_IDLE_MINUTES: u32 = 1;

fn default_model_idle_minutes() -> u32 {
    DEFAULT_MODEL_IDLE_MINUTES
}

impl Default for Settings {
    fn default() -> Self {
        // The shell's `app_data_root()` is the source of truth for default
        // paths; the engine binary reimplements this on its side because
        // contract.rs is the Tauri shell's helper. We do not duplicate the
        // path-resolution code here — defaulting an empty Settings is fine
        // because the shell always constructs Settings from disk before
        // sending it across the wire. The protocol only needs a default
        // for serde roundtrip tests.
        Self {
            output_dir: String::new(),
            cookies_path: None,
            ort_dylib_path: None,
            keep_media: true,
            model_dir: None,
            downloads_dir: None,
            article_fit_copy: true,
            model_idle_minutes: DEFAULT_MODEL_IDLE_MINUTES,
        }
    }
}

/// Version of the headless doctor JSON contract. Keep this independent from
/// the desktop RPC version: agents consume doctor output directly.
pub const DOCTOR_CLI_CONTRACT_VERSION: u32 = 1;

/// Version of the capability-name vocabulary advertised by doctor.
pub const DOCTOR_CAPABILITY_VERSION: u32 = 1;

/// Stable, versioned capability identifiers returned by doctor. The existing
/// `supported_modalities` field remains unchanged for older clients.
pub const DOCTOR_CAPABILITY_NAMES: &[&str] = &[
    "transcribe_v1",
    "extract_v1",
    "youtube_v1",
    "instagram_reel_v1",
    "instagram_carousel_v1",
    "article_v1",
    "image_ocr_v1",
    "pdf_v1",
    "threads_v1",
    "x_v1",
    "tiktok_v1",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    /// Host app/engine build version.
    pub app_version: String,
    /// Version of the JSON contract consumed by the standalone CLI.
    pub cli_contract_version: u32,
    /// Version of the capability-name vocabulary in `capabilities`.
    pub capability_version: u32,
    /// Stable capability identifiers, each carrying its vocabulary version.
    pub capabilities: Vec<String>,
    pub directml: bool,
    /// True while a speech service is running; this engine holds no speech model.
    pub model_ok: bool,
    pub ort_dylib_ok: bool,
    pub ytdlp: bool,
    pub ffmpeg: bool,
    pub cookies_present: bool,
    pub notes: Vec<String>,

    // --- Capability layer additions (additive; desktop + headless CLI) ---
    /// ASR engine identifier. Always `heardright`: speech runs only in that service.
    #[serde(default)]
    pub asr_engine: String,
    /// Active backend. Always `heardright`.
    #[serde(default)]
    pub active_asr_backend: Option<String>,
    /// Whether transcription produces usable timings/SRT/VTT (the service returns word timings).
    #[serde(default)]
    pub asr_timings_supported: bool,
    /// Whether a speech service is running (same value as `model_ok`). The name is
    /// historical.
    #[serde(default)]
    pub tdt_model_ok: bool,
    /// Article extraction tiers available (http, browser-header, tls, browser + filters)
    #[serde(default)]
    pub article_backends: Vec<String>,
    /// OCR engine + model present and usable for images/PDFs.
    #[serde(default)]
    pub ocr_available: bool,
    /// High-level modalities that should work when the basic tools are present.
    #[serde(default)]
    pub supported_modalities: Vec<String>,
    /// Short locked-backend visibility note for agents.
    #[serde(default)]
    pub routing_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhisperRuntimeStatus {
    pub os: String,
    pub arch: String,
    pub gpu_names: Vec<String>,
    pub preferred_backends: Vec<String>,
    pub installed_backend: Option<String>,
    pub cli_path: Option<String>,
    pub runtime_root: String,
    pub model_ok: bool,
    pub model_path: String,
    pub tdt_model_ok: bool,
    pub tdt_model_path: Option<String>,
    /// Whether transcription can emit word timings (SRT/VTT). True: the speech service returns them.
    pub tdt_has_timing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthStatus {
    pub platform: String,
    pub profile_dir: String,
    pub profile_present: bool,
    pub exported_cookies_path: Option<String>,
    pub exported_cookies_present: bool,
    pub last_error: Option<String>,
}

// ---------------------------------------------------------------------------
// Engine init / runtime snapshots
// ---------------------------------------------------------------------------

/// Resolved path set the shell hands to the engine on Init. The engine sets the
/// same env vars the shell sets today in `src-tauri/src/main.rs::setup` so the
/// rest of the engine codebase is env-var-driven (matches the dogfood runner).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnginePaths {
    pub resource_dir: String,
    pub app_data_dir: String,
    pub model_path: String,
    pub tdt_model_dir: Option<String>,
    pub ort_dylib_path: Option<String>,
    pub pdfium_path: Option<String>,
    pub tls_client_path: Option<String>,
    pub whisper_runtime_root: String,
    pub ffmpeg: Option<String>,
    pub ytdlp: Option<String>,
}

impl From<&AuthStatus> for AuthStateSnapshot {
    fn from(status: &AuthStatus) -> Self {
        Self {
            platform: Some(status.platform.clone()),
            profile_dir: Some(status.profile_dir.clone()),
            profile_present: status.profile_present,
            exported_cookies_path: status.exported_cookies_path.clone(),
            exported_cookies_present: status.exported_cookies_present,
        }
    }
}

/// Shared Free/Pro gate for a job's media request, applied at submit time by the shell AND
/// re-checked inside the engine so headless CLI callers can't bypass it. The message names
/// the installed product.
pub fn validate_media_spec(
    media: Option<&MediaSpec>,
    entitlements: &EntitlementsSnapshot,
) -> Result<(), String> {
    rightkit_media_fetch::protocol::validate_media_spec(
        media,
        entitlements,
        crate::host::host().product,
    )
}

/// Transcript export formats the shell can write via `save_transcript_as`.
/// `is_timed` marks the formats gated behind `timed_formats` (Pro): SRT/VTT,
/// timed text, timed markdown, and the JSON bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Txt,
    Md,
    TxtTimed,
    MdTimed,
    Srt,
    Vtt,
    Json,
}

impl ExportFormat {
    pub fn parse(raw: &str) -> Option<ExportFormat> {
        match raw {
            "txt" => Some(ExportFormat::Txt),
            "md" => Some(ExportFormat::Md),
            "txt_time" | "txtTime" => Some(ExportFormat::TxtTimed),
            "md_time" | "mdTime" => Some(ExportFormat::MdTimed),
            "srt" => Some(ExportFormat::Srt),
            "vtt" => Some(ExportFormat::Vtt),
            "json" => Some(ExportFormat::Json),
            _ => None,
        }
    }

    pub fn is_timed(self) -> bool {
        matches!(
            self,
            ExportFormat::TxtTimed
                | ExportFormat::MdTimed
                | ExportFormat::Srt
                | ExportFormat::Vtt
                | ExportFormat::Json
        )
    }
}

/// One page of history rows. `next_cursor` is `Some` while more rows may
/// remain; pass it back as `cursor` to continue. A page can be short (even
/// empty) with a cursor when a text search skipped many non-matching rows.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HistoryPage {
    pub rows: Vec<HistoryRow>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    /// Rows matching the request's query, across all pages. Set on the first
    /// page (no cursor) only; `None` on continuation pages and from engines
    /// that predate it.
    #[serde(default)]
    pub total: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::install_host;
    use serde_json::json;
    use std::collections::HashSet;

    fn dup(input: &str, existing_job_id: &str) -> DuplicateSubmission {
        DuplicateSubmission {
            input: input.to_string(),
            existing_job_id: existing_job_id.to_string(),
        }
    }

    fn free() -> EntitlementsSnapshot {
        entitlements_snapshot_for_tier(LicenseTier::Free)
    }

    fn pro() -> EntitlementsSnapshot {
        entitlements_snapshot_for_tier(LicenseTier::Pro)
    }

    fn spec(action: MediaAction, video: Option<VideoQuality>) -> MediaSpec {
        MediaSpec {
            action,
            video,
            audio: None,
        }
    }

    #[test]
    fn duplicate_rejection_round_trips_through_its_text_form() {
        let original = dup("https://example.com/a?b=1&c=\"x\"", "job-1");
        let text = duplicate_rejection_text(&original);
        assert!(text.starts_with(DUPLICATE_REJECTION_PREFIX));
        assert_eq!(parse_duplicate_rejection(&text), Some(original));
    }

    #[test]
    fn duplicate_rejection_round_trips_inputs_that_contain_the_prefix_or_unicode() {
        let original = dup(
            "duplicate_submission:{\"x\":1}\nnewline é 日本",
            "job-\"2\"",
        );
        let text = duplicate_rejection_text(&original);
        assert_eq!(parse_duplicate_rejection(&text), Some(original));
    }

    #[test]
    fn parse_duplicate_rejection_refuses_every_other_reason() {
        let valid_json = r#"{"input":"a","existing_job_id":"b"}"#;
        let refused = [
            String::new(),
            "queue is full".to_string(),
            valid_json.to_string(),
            DUPLICATE_REJECTION_PREFIX.to_string(),
            format!("{DUPLICATE_REJECTION_PREFIX}{{bad json"),
            format!("{DUPLICATE_REJECTION_PREFIX}{{\"input\":\"a\"}}"),
            format!("{DUPLICATE_REJECTION_PREFIX}{{\"input\":1,\"existing_job_id\":\"b\"}}"),
            format!("Duplicate_submission:{valid_json}"),
            format!(" {DUPLICATE_REJECTION_PREFIX}{valid_json}"),
        ];
        for reason in &refused {
            assert_eq!(
                parse_duplicate_rejection(reason),
                None,
                "reason: {reason:?}"
            );
        }
    }

    #[test]
    fn parse_duplicate_rejection_ignores_unknown_fields() {
        let reason = format!(
            "{DUPLICATE_REJECTION_PREFIX}{{\"input\":\"a\",\"existing_job_id\":\"b\",\"future\":true}}"
        );
        assert_eq!(parse_duplicate_rejection(&reason), Some(dup("a", "b")));
    }

    #[test]
    fn duplicate_submission_json_uses_snake_case_keys() {
        assert_eq!(
            serde_json::to_value(dup("a", "b")).unwrap(),
            json!({"input": "a", "existing_job_id": "b"})
        );
    }

    #[test]
    fn export_format_parses_each_documented_name_and_alias() {
        let cases = [
            ("txt", ExportFormat::Txt),
            ("md", ExportFormat::Md),
            ("txt_time", ExportFormat::TxtTimed),
            ("txtTime", ExportFormat::TxtTimed),
            ("md_time", ExportFormat::MdTimed),
            ("mdTime", ExportFormat::MdTimed),
            ("srt", ExportFormat::Srt),
            ("vtt", ExportFormat::Vtt),
            ("json", ExportFormat::Json),
        ];
        for (raw, want) in cases {
            assert_eq!(ExportFormat::parse(raw), Some(want), "{raw}");
        }
    }

    #[test]
    fn export_format_refuses_unknown_empty_and_differently_cased_names() {
        for raw in [
            "", "TXT", "Json", " md", "md ", "text", "md_timed", "docx", "srt\n",
        ] {
            assert_eq!(ExportFormat::parse(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn export_format_timed_set_is_exactly_the_pro_gated_formats() {
        for format in [
            ExportFormat::Srt,
            ExportFormat::Vtt,
            ExportFormat::TxtTimed,
            ExportFormat::MdTimed,
            ExportFormat::Json,
        ] {
            assert!(format.is_timed(), "{format:?}");
        }
        for format in [ExportFormat::Txt, ExportFormat::Md] {
            assert!(!format.is_timed(), "{format:?}");
        }
    }

    #[test]
    fn history_page_default_is_an_empty_last_page() {
        let page = HistoryPage::default();
        assert!(page.rows.is_empty());
        assert_eq!(page.next_cursor, None);
        assert_eq!(page.total, None);
    }

    #[test]
    fn history_page_omitted_cursor_and_total_decode_as_none() {
        let page: HistoryPage = serde_json::from_value(json!({"rows": []})).unwrap();
        assert!(page.rows.is_empty());
        assert_eq!(page.next_cursor, None);
        assert_eq!(page.total, None);
    }

    #[test]
    fn history_page_requires_its_rows_list() {
        assert!(serde_json::from_value::<HistoryPage>(json!({"next_cursor": "c"})).is_err());
    }

    #[test]
    fn history_page_keeps_an_empty_page_that_still_has_a_cursor() {
        // A text search can skip many non-matching rows, so an empty page may carry a cursor.
        let page: HistoryPage =
            serde_json::from_value(json!({"rows": [], "next_cursor": "c2", "total": 0})).unwrap();
        assert!(page.rows.is_empty());
        assert_eq!(page.next_cursor.as_deref(), Some("c2"));
        assert_eq!(page.total, Some(0));
    }

    #[test]
    fn history_row_decodes_a_minimal_row_with_optional_fields_absent() {
        let row: HistoryRow = serde_json::from_value(
            json!({"id": "1", "url": "https://x.test/a", "kind": "article", "created_at": "1748995200"}),
        )
        .unwrap();
        assert_eq!(row.kind, Kind::Article);
        assert_eq!(row.title, None);
        assert_eq!(row.media_action, None);
    }

    #[test]
    fn history_row_rejects_a_wire_kind_outside_the_closed_set() {
        let result = serde_json::from_value::<HistoryRow>(
            json!({"id": "1", "url": "u", "kind": "future_kind", "created_at": "0"}),
        );
        assert!(result.is_err());
    }

    #[test]
    fn job_event_pct_accepts_the_full_u8_range_and_rejects_more() {
        let event = |pct: u64| json!({"id": "j", "stage": "queued", "pct": pct, "msg": null, "error": null});
        assert!(serde_json::from_value::<JobEvent>(event(0)).is_ok());
        assert!(serde_json::from_value::<JobEvent>(event(255)).is_ok());
        assert!(serde_json::from_value::<JobEvent>(event(256)).is_err());
    }

    #[test]
    fn stage_wire_names_are_snake_case_and_closed() {
        let cases = [
            (Stage::Queued, "queued"),
            (Stage::Detecting, "detecting"),
            (Stage::Downloading, "downloading"),
            (Stage::Fetched, "fetched"),
            (Stage::Transcribing, "transcribing"),
            (Stage::Writing, "writing"),
            (Stage::Done, "done"),
            (Stage::Error, "error"),
            (Stage::Cancelled, "cancelled"),
        ];
        for (stage, name) in cases {
            assert_eq!(serde_json::to_value(stage).unwrap(), json!(name));
            assert_eq!(serde_json::from_value::<Stage>(json!(name)).unwrap(), stage);
        }
        assert!(serde_json::from_value::<Stage>(json!("Queued")).is_err());
    }

    #[test]
    fn error_kind_wire_names_are_snake_case_and_closed() {
        let cases = [
            (ErrorKind::NeedsAuth, "needs_auth"),
            (ErrorKind::Blocked, "blocked"),
            (ErrorKind::RateLimited, "rate_limited"),
            (ErrorKind::NoMedia, "no_media"),
            (ErrorKind::NoTextLayer, "no_text_layer"),
            (ErrorKind::Unsupported, "unsupported"),
            (ErrorKind::Timeout, "timeout"),
            (ErrorKind::Cancelled, "cancelled"),
            (ErrorKind::Other, "other"),
        ];
        for (kind, name) in cases {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
            assert_eq!(
                serde_json::from_value::<ErrorKind>(json!(name)).unwrap(),
                kind
            );
        }
        assert!(serde_json::from_value::<ErrorKind>(json!("needs-auth")).is_err());
    }

    const ALL_KINDS: [Kind; 12] = [
        Kind::Reel,
        Kind::InstagramPost,
        Kind::Carousel,
        Kind::YouTube,
        Kind::TikTok,
        Kind::Threads,
        Kind::Facebook,
        Kind::VideoUrl,
        Kind::MediaUrl,
        Kind::Article,
        Kind::LocalFile,
        Kind::Unknown,
    ];

    #[test]
    fn kind_serde_name_and_history_tag_agree_for_every_kind() {
        for kind in ALL_KINDS {
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                json!(kind.as_str()),
                "{kind:?}"
            );
            assert_eq!(Kind::from_tag(kind.as_str()), kind, "{kind:?}");
        }
    }

    #[test]
    fn kind_from_tag_maps_unrecognised_tags_to_unknown() {
        for tag in ["", "YouTube", "youtube ", "instagram_reel", "bogus"] {
            assert_eq!(Kind::from_tag(tag), Kind::Unknown, "{tag:?}");
        }
    }

    #[test]
    fn transcript_detail_omitted_text_and_variants_take_their_defaults() {
        let detail: TranscriptDetail = serde_json::from_value(json!({
            "id": "1", "url": "u", "kind": "youtube", "title": null, "slides": [],
            "media_path": null, "media_meta": null, "media_action": null
        }))
        .unwrap();
        assert_eq!(detail.kind, Kind::YouTube);
        assert_eq!(detail.text, "");
        assert_eq!(detail.md_text, None);
        assert_eq!(detail.srt, None);
        assert!(detail.variants.is_empty());
        assert_eq!(detail.truncated_at_s, None);
    }

    #[test]
    fn transcript_detail_requires_the_slides_list() {
        let result = serde_json::from_value::<TranscriptDetail>(json!({
            "id": "1", "url": "u", "kind": "article", "title": null,
            "media_path": null, "media_meta": null, "media_action": null
        }));
        assert!(result.is_err());
    }

    #[test]
    fn transcript_detail_variant_kinds_use_snake_case_and_keep_the_cap() {
        let detail: TranscriptDetail = serde_json::from_value(json!({
            "id": "1", "url": "u", "kind": "reel", "title": null, "slides": [],
            "media_path": null, "media_meta": null, "media_action": null,
            "variants": [{"kind": "timed_md_text", "bytes": 12}],
            "truncated_at_s": 1800.5
        }))
        .unwrap();
        assert_eq!(detail.variants.len(), 1);
        assert_eq!(detail.variants[0].kind, TranscriptVariantKind::TimedMdText);
        assert_eq!(detail.variants[0].bytes, 12);
        assert_eq!(detail.truncated_at_s, Some(1800.5));
    }

    #[test]
    fn settings_default_is_the_empty_root_with_the_documented_defaults() {
        let settings = Settings::default();
        assert_eq!(settings.output_dir, "");
        assert_eq!(settings.cookies_path, None);
        assert_eq!(settings.ort_dylib_path, None);
        assert!(settings.keep_media);
        assert_eq!(settings.model_dir, None);
        assert_eq!(settings.downloads_dir, None);
        assert!(settings.article_fit_copy);
        assert_eq!(settings.model_idle_minutes, 1);
    }

    #[test]
    fn settings_file_without_optional_keys_takes_the_serde_defaults() {
        let settings: Settings =
            serde_json::from_value(json!({"output_dir": "/out", "keep_media": false})).unwrap();
        assert_eq!(settings.output_dir, "/out");
        assert!(!settings.keep_media);
        assert!(settings.article_fit_copy);
        assert_eq!(settings.model_idle_minutes, 1);
        assert_eq!(settings.model_dir, None);
        assert_eq!(settings.downloads_dir, None);
    }

    #[test]
    fn settings_requires_output_dir_and_keep_media() {
        assert!(serde_json::from_value::<Settings>(json!({"keep_media": true})).is_err());
        assert!(serde_json::from_value::<Settings>(json!({"output_dir": "/o"})).is_err());
    }

    #[test]
    fn settings_model_idle_minutes_accepts_zero_and_u32_max_and_rejects_out_of_range() {
        let with_idle = |value: serde_json::Value| {
            serde_json::from_value::<Settings>(
                json!({"output_dir": "/o", "keep_media": true, "model_idle_minutes": value}),
            )
        };
        assert_eq!(with_idle(json!(0)).unwrap().model_idle_minutes, 0);
        assert_eq!(
            with_idle(json!(u32::MAX)).unwrap().model_idle_minutes,
            u32::MAX
        );
        assert!(with_idle(json!(-1)).is_err());
        assert!(with_idle(json!(u64::from(u32::MAX) + 1)).is_err());
    }

    #[test]
    fn settings_round_trip_keeps_every_field() {
        let original = Settings {
            output_dir: "/o".into(),
            cookies_path: Some("/c".into()),
            ort_dylib_path: Some("/ort".into()),
            keep_media: false,
            model_dir: Some("/m".into()),
            downloads_dir: Some("/d".into()),
            article_fit_copy: false,
            model_idle_minutes: 0,
        };
        let value = serde_json::to_value(&original).unwrap();
        let back: Settings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), value);
    }

    #[test]
    fn doctor_report_from_an_older_engine_takes_defaults_for_additive_fields() {
        let report: DoctorReport = serde_json::from_value(json!({
            "app_version": "1.2.3",
            "cli_contract_version": 1,
            "capability_version": 1,
            "capabilities": ["transcribe_v1"],
            "directml": false,
            "model_ok": true,
            "ort_dylib_ok": true,
            "ytdlp": true,
            "ffmpeg": false,
            "cookies_present": false,
            "notes": []
        }))
        .unwrap();
        assert_eq!(report.capabilities, vec!["transcribe_v1".to_string()]);
        assert_eq!(report.asr_engine, "");
        assert_eq!(report.active_asr_backend, None);
        assert!(!report.asr_timings_supported);
        assert!(!report.tdt_model_ok);
        assert!(report.article_backends.is_empty());
        assert!(!report.ocr_available);
        assert!(report.supported_modalities.is_empty());
        assert_eq!(report.routing_note, None);
    }

    #[test]
    fn doctor_capability_names_are_unique_and_carry_the_vocabulary_version() {
        let suffix = format!("_v{DOCTOR_CAPABILITY_VERSION}");
        let mut seen = HashSet::new();
        for name in DOCTOR_CAPABILITY_NAMES {
            assert!(name.ends_with(suffix.as_str()), "{name}");
            assert!(seen.insert(*name), "duplicate capability {name}");
        }
    }

    #[test]
    fn auth_status_maps_every_snapshot_field_and_drops_the_last_error() {
        let status = AuthStatus {
            platform: "instagram".into(),
            profile_dir: "/profiles/ig".into(),
            profile_present: true,
            exported_cookies_path: Some("/c.txt".into()),
            exported_cookies_present: false,
            last_error: Some("boom".into()),
        };
        let snapshot = AuthStateSnapshot::from(&status);
        assert_eq!(snapshot.platform.as_deref(), Some("instagram"));
        assert_eq!(snapshot.profile_dir.as_deref(), Some("/profiles/ig"));
        assert!(snapshot.profile_present);
        assert_eq!(snapshot.exported_cookies_path.as_deref(), Some("/c.txt"));
        assert!(!snapshot.exported_cookies_present);
    }

    #[test]
    fn validate_media_spec_accepts_a_request_with_no_media() {
        install_host();
        assert_eq!(validate_media_spec(None, &free()), Ok(()));
    }

    #[test]
    fn validate_media_spec_refuses_combined_output_on_free_and_names_the_product() {
        install_host();
        let both = spec(MediaAction::Both, None);
        assert_eq!(
            validate_media_spec(Some(&both), &free()),
            Err(
                "Transcript + download together needs Test Product Pro. Upgrade in Settings."
                    .to_string()
            )
        );
        assert_eq!(validate_media_spec(Some(&both), &pro()), Ok(()));
    }

    #[test]
    fn validate_media_spec_allows_single_outputs_and_mid_quality_on_free() {
        install_host();
        for action in [
            MediaAction::Transcribe,
            MediaAction::Download,
            MediaAction::Images,
        ] {
            let request = spec(action, Some(VideoQuality::P1080));
            assert_eq!(
                validate_media_spec(Some(&request), &free()),
                Ok(()),
                "{action:?}"
            );
        }
        let at_720 = spec(MediaAction::Download, Some(VideoQuality::P720));
        assert_eq!(validate_media_spec(Some(&at_720), &free()), Ok(()));
    }

    #[test]
    fn validate_media_spec_gates_4k_and_source_quality_on_pro() {
        install_host();
        for video in [VideoQuality::P2160, VideoQuality::Source] {
            let request = spec(MediaAction::Download, Some(video));
            assert_eq!(
                validate_media_spec(Some(&request), &free()),
                Err(
                    "4K and source-quality downloads need Test Product Pro. Upgrade in Settings."
                        .to_string()
                ),
                "{video:?}"
            );
            assert_eq!(
                validate_media_spec(Some(&request), &pro()),
                Ok(()),
                "{video:?}"
            );
        }
    }
}
