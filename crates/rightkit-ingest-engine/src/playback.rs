//! Source-preserving compatibility playback (#26), run inside the engine so the
//! FFmpeg child and its cancel token live in the process that owns media tools.
//!
//! Containers are remuxed and audio converted to AAC; video bytes are copied.
//! Unsupported video codecs stay explicit errors instead of silent quality loss.
//!
//! The app owns policy here: transcript-row lookup, media-kind choice and the
//! installed FFmpeg path. The shell keeps the app cache scope (it passes
//! `cache_root`) and the asset-protocol allowlist. Mechanics (argument building,
//! the owned FFmpeg child, cancellation, the request registry and the
//! fingerprinted derivative cache) come from `rightkit-playback`.
use rightkit_ffmpeg::{
    resolve_ffmpeg, verify_ffmpeg, ArtifactCatalog, MediaError, ResolutionRequest, VerifiedFfmpeg,
};
use rightkit_ingest_protocol::{EngineError, Settings};
use rightkit_playback::{compatibility_copy, MediaKind, PlaybackRegistry, PlaybackSource};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn playback_error(message: impl Into<String>) -> EngineError {
    EngineError::new("playback", message)
}

/// A failure the user reads: the code, then the app's sentence.
fn playback_refusal(code: &str, text: &str) -> EngineError {
    playback_error(format!("{code}: {text}"))
}

/// Cancel the in-flight preparation with this id. Unknown ids are a no-op.
pub fn cancel(request_id: &str) {
    PlaybackRegistry::shared().cancel(request_id);
}

/// Build (or reuse) the compatibility copy for transcript `id`'s saved media.
/// Blocks until FFmpeg finishes or `cancel` fires; call off the request loop.
pub fn prepare(
    settings: &Settings,
    resource_dir: &str,
    id: &str,
    request_id: &str,
    cache_root: &Path,
) -> Result<PathBuf, EngineError> {
    if !PlaybackRegistry::valid_request_id(request_id) {
        return Err(playback_refusal(
            "PLAYBACK_REQUEST",
            crate::text().files.playback_request_invalid,
        ));
    }
    let row = crate::history::get_transcript_row(settings, id)
        .map_err(|e| EngineError::new("transcript", e))?;
    let source = row.media_path.as_deref().ok_or_else(|| {
        playback_refusal("PLAYBACK_MISSING", crate::text().files.playback_no_media)
    })?;
    let source = rightkit_fs::plain::canonicalize_plain(source).map_err(|_| {
        playback_refusal("PLAYBACK_MISSING", crate::text().files.playback_media_gone)
    })?;
    let kind = if is_audio_media(
        &source,
        row.media_action.as_deref(),
        row.media_meta.as_deref(),
    ) {
        MediaKind::Audio
    } else {
        MediaKind::Video
    };
    let ffmpeg = verified_installed_ffmpeg(Path::new(resource_dir))?;
    let request = PlaybackRegistry::shared()
        .begin(request_id)
        .map_err(|e| playback_error(e.to_string()))?;
    // `request` stays alive across the copy so the registry entry (and its
    // cancel token) is released only when the copy has ended.
    let spec = PlaybackSource::new(source).with_kind(kind);
    compatibility_copy(ffmpeg.path(), &spec, cache_root, request.token())
        .map_err(|e| playback_error(e.to_string()))
}

/// Audio vs video choice. Old audio requests could save combined MP4s, so a
/// known video container wins over the historical audio label.
pub(crate) fn is_audio_media(
    source: &Path,
    media_action: Option<&str>,
    media_meta: Option<&str>,
) -> bool {
    let ext = source
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    let video_container = ext
        .as_deref()
        .is_some_and(rightkit_media_fetch::detect::is_video_container_ext);
    if video_container {
        return false;
    }
    media_action.is_some_and(|value| value.ends_with("_audio"))
        || media_meta
            .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
            .is_some_and(|meta| meta["kind"] == "audio")
        || ext
            .as_deref()
            .is_some_and(rightkit_media_fetch::detect::is_audio_ext)
}

/// The catalogued FFmpeg build the app bundles: its own LGPL build with dav1d on
/// macOS (`scripts/ffmpeg-runtime.json`), the plain decode build elsewhere.
#[cfg(target_os = "macos")]
const FFMPEG_VARIANT: &str = rightkit_ffmpeg::DECODE_AV1_VARIANT;
#[cfg(not(target_os = "macos"))]
const FFMPEG_VARIANT: &str = rightkit_ffmpeg::DECODE_VARIANT;

use rightkit_ingest_protocol::ffmpeg_binary_name;

/// The FFmpeg playback runs: the approved LGPL build staged in the app's
/// `runtime` folder, resolved and verified by rightkit-ffmpeg (catalog digest for
/// this host, then the `-version` build probe). Nothing is downloaded.
fn verified_installed_ffmpeg(resource_dir: &Path) -> Result<VerifiedFfmpeg, EngineError> {
    const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
    let catalog = ArtifactCatalog::embedded()
        .map_err(|e| playback_error(format!("PLAYBACK_RUNTIME: {e}")))?;
    let artifact = catalog
        .approved_for(
            rightkit_ffmpeg::Tool::Ffmpeg,
            FFMPEG_VARIANT,
            std::env::consts::OS,
            std::env::consts::ARCH,
        )
        .map_err(|e| playback_error(format!("PLAYBACK_RUNTIME: {e}")))?;
    let request = ResolutionRequest {
        override_path: None,
        bundled_paths: vec![bundled_ffmpeg_path(resource_dir)],
        development_path: None,
        allow_development_path: false,
    };
    let resolved = resolve_ffmpeg(artifact, &request).map_err(ffmpeg_error)?;
    verify_ffmpeg(resolved, PROBE_TIMEOUT).map_err(ffmpeg_error)
}

fn bundled_ffmpeg_path(resource_dir: &Path) -> PathBuf {
    resource_dir.join("runtime").join(ffmpeg_binary_name())
}

fn ffmpeg_error(error: MediaError) -> EngineError {
    match error {
        MediaError::ArtifactNotFound => playback_refusal(
            "PLAYBACK_RUNTIME",
            crate::text().files.playback_ffmpeg_missing,
        ),
        other => playback_refusal(
            "PLAYBACK_RUNTIME",
            &crate::text()
                .files
                .playback_ffmpeg_unverified
                .replace("{error}", &other.to_string()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_container_beats_audio_label() {
        let mp4 = Path::new("clip.MP4");
        assert!(!is_audio_media(mp4, Some("save_audio"), None));
        assert!(!is_audio_media(mp4, None, Some(r#"{"kind":"audio"}"#)));
    }

    #[test]
    fn audio_detected_by_action_meta_or_extension() {
        let bare = Path::new("clip.bin");
        assert!(is_audio_media(bare, Some("download_audio"), None));
        assert!(is_audio_media(bare, None, Some(r#"{"kind":"audio"}"#)));
        assert!(is_audio_media(Path::new("a.OPUS"), None, None));
        assert!(!is_audio_media(
            bare,
            Some("download_video"),
            Some("not json")
        ));
        assert!(!is_audio_media(bare, None, None));
    }

    #[test]
    fn bundled_ffmpeg_lives_in_runtime_folder() {
        let path = bundled_ffmpeg_path(Path::new("res"));
        assert_eq!(
            path,
            Path::new("res").join("runtime").join(ffmpeg_binary_name())
        );
    }

    #[test]
    fn missing_ffmpeg_maps_to_stable_runtime_error() {
        let err = ffmpeg_error(MediaError::ArtifactNotFound);
        assert_eq!(err.code, "playback");
        assert!(err.message.starts_with("PLAYBACK_RUNTIME:"));
    }

    #[test]
    fn invalid_request_id_is_rejected_before_any_lookup() {
        let err = prepare(&Settings::default(), "res", "t", "", Path::new("cache"))
            .expect_err("empty request id is invalid");
        assert_eq!(err.code, "playback");
        assert!(err.message.starts_with("PLAYBACK_REQUEST:"));
    }

    // A cancel that arrives before its request starts is remembered: the next start with that
    // id fails as cancelled, and only that one. The registry is process-wide, so this id is
    // used by this test alone.
    #[test]
    fn a_cancel_before_the_request_starts_cancels_that_start_once() {
        use rightkit_playback::PlaybackError;
        let id = "playback-cancel-before-start";
        cancel(id);
        let registry = PlaybackRegistry::shared();
        assert!(matches!(registry.begin(id), Err(PlaybackError::Cancelled)));
        let again = registry
            .begin(id)
            .expect("the early cancel was spent by the first start");
        assert!(!again.token().is_cancelled());
    }
}
