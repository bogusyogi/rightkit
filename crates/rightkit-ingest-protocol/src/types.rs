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
mod model_idle_tests {
    use super::*;

    #[test]
    fn model_idle_minutes_defaults_when_the_key_is_missing() {
        let settings: Settings =
            serde_json::from_str(r#"{"output_dir":"o","keep_media":true}"#).unwrap();
        assert_eq!(settings.model_idle_minutes, DEFAULT_MODEL_IDLE_MINUTES);
    }

    #[test]
    fn model_idle_minutes_round_trips_including_zero() {
        let settings = Settings {
            model_idle_minutes: 0,
            ..Settings::default()
        };
        let back: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(back.model_idle_minutes, 0);
    }
}
