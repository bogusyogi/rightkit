use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::ocr::OcrEngine;
use rightkit_library::{HistoryRecord, Store};
use rightkit_media_fetch::{fetch_media_cancelable, FetchOpts, FetchPlan, MediaDownload, Tools};

use crate::enrichment::{ArticleMeta, Enrichment, EnrichmentInput, SourceDomain};
use crate::event_sink::{emit, EmitOpts, EventSink};
use rightkit_ingest_protocol::{
    AuthStateSnapshot, EntitlementsSnapshot, ErrorKind, JobInfo, Kind, MediaAction, Settings, Stage,
};

mod article;
mod output;
mod output_article;
mod output_asr;
pub(crate) mod paths;
mod pdf;
use article::*;
pub(crate) use output::install_persist_gate;
use output::*;
use output_article::*;
use output_asr::*;
use paths::*;
use pdf::*;

pub(crate) use rightkit_media_fetch::extraction::remove_dir_all_retrying;
pub use rightkit_media_fetch::extraction::ExtractionError;
use rightkit_media_fetch::extraction::{
    audio_error_for_job, auth_required_error, carousel_err, carousel_text_gate,
    guard_remote_audio_input, images_route, images_unsupported, is_instagram_job,
    probe_media_duration_s, publish_staged_media, reject_images_for_media, remux_for_webview,
    should_fall_back_to_article, should_retry_as_slideshow, should_try_instagram_carousel,
    social_error, stage_downloaded_media, trim_wav_to_seconds, wants_images,
    x_profile_browser_config, ImagesRoute, PersistedMedia, PublishedMedia, StagedMedia,
    WorkDirGuard,
};
use rightkit_media_fetch::slide_folder::SlideFolder;

use crate::public_web::EnginePublicWeb;

/// The folder for a post's images could not be made, swapped or put back.
fn folder_error(error: rightkit_fs::FsError) -> ExtractionError {
    ExtractionError::other(error.to_string())
}

/// WS-3 fetch-pool output: media jobs split at the yt-dlp/normalize seam so
/// N fetch workers feed a single compute worker. `Terminal` covers jobs the
/// fetch stage completes outright (download-only); `Passthrough` carries a
/// kind whose fetch isn't separable (article/pdf/image/social/carousel — all
/// run wholesale on the compute thread) plus a fallback kind when the media
/// fetch proved the URL isn't media (VideoUrl→Article, InstagramPost→
/// Carousel).
pub enum FetchStage {
    Terminal(Option<Kind>),
    Prepared(rightkit_ingest_protocol::PreparedArtifact),
    Passthrough(Option<Kind>),
}

/// What the single compute worker consumes — either a fetch-prepared media
/// job or a whole-job run for kinds the fetch stage doesn't split.
pub enum ComputeWork {
    Prepared(rightkit_ingest_protocol::PreparedArtifact),
    Whole,
}

/// Fetch stage (WS-3): the network-bound half a fetch-pool thread runs.
pub fn process_fetch(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<FetchStage, ExtractionError> {
    // WS-6: attach is defined only for local-media transcription attempts —
    // a saved download's `media_path` re-entering the audio pipeline.
    // Anything else carrying `attach_to` is a malformed submission: reject at
    // the dispatch edge (both the fused `process()` and the staged queue
    // flow through here) so no other path can write into a foreign row.
    if job.attach_to.is_some()
        && (!matches!(job.kind, Kind::LocalFile) || is_pdf(&job.input) || is_image(&job.input))
    {
        return Err(ExtractionError::other(
            "attach_to is only supported for saved-media transcription",
        ));
    }
    // #248: image saves never enter the yt-dlp/ASR fetch stage; the whole job
    // runs on the compute thread (and unsupported sources fail there, typed).
    if wants_images(job) {
        return Ok(FetchStage::Passthrough(None));
    }
    match job.kind {
        Kind::InstagramPost => {
            match fetch_audio_media(sink, settings, auth, entitlements, job, cancel_token) {
                Ok(AudioFetch::Terminal) => Ok(FetchStage::Terminal(None)),
                Ok(AudioFetch::Prepared(artifact)) => Ok(FetchStage::Prepared(artifact)),
                Err(err) if should_try_instagram_carousel(&err.error, &crate::text().fetch) => {
                    Ok(FetchStage::Passthrough(Some(Kind::Carousel)))
                }
                Err(err) => Err(err),
            }
        }
        // The platform-scoped social pipeline keeps its fused fetch+compute —
        // X/TikTok video jobs run wholesale on the compute thread.
        Kind::VideoUrl if is_x_host(&job.input) => Ok(FetchStage::Passthrough(None)),
        Kind::VideoUrl => {
            match fetch_audio_media(sink, settings, auth, entitlements, job, cancel_token) {
                Ok(AudioFetch::Terminal) => Ok(FetchStage::Terminal(None)),
                Ok(AudioFetch::Prepared(artifact)) => Ok(FetchStage::Prepared(artifact)),
                Err(err)
                    if job
                        .media
                        .is_none_or(|spec| matches!(spec.action, MediaAction::Transcribe))
                        && should_fall_back_to_article(&err, &crate::text().fetch) =>
                {
                    Ok(FetchStage::Passthrough(Some(Kind::Article)))
                }
                Err(err) => Err(err),
            }
        }
        Kind::Reel | Kind::YouTube | Kind::Facebook | Kind::MediaUrl => {
            match fetch_audio_media(sink, settings, auth, entitlements, job, cancel_token) {
                Ok(AudioFetch::Terminal) => Ok(FetchStage::Terminal(None)),
                Ok(AudioFetch::Prepared(artifact)) => Ok(FetchStage::Prepared(artifact)),
                Err(err) => Err(err),
            }
        }
        Kind::LocalFile if is_pdf(&job.input) || is_image(&job.input) => {
            Ok(FetchStage::Passthrough(None))
        }
        Kind::LocalFile => {
            match fetch_audio_media(sink, settings, auth, entitlements, job, cancel_token) {
                Ok(AudioFetch::Terminal) => Ok(FetchStage::Terminal(None)),
                Ok(AudioFetch::Prepared(artifact)) => Ok(FetchStage::Prepared(artifact)),
                Err(err) => Err(err),
            }
        }
        _ => Ok(FetchStage::Passthrough(None)),
    }
}

/// Compute stage (WS-3): the single worker consumes fetch-prepared media or
/// runs a pass-through kind wholesale.
pub fn process_compute(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    work: ComputeWork,
    cancel_token: &AtomicBool,
) -> Result<Option<Kind>, ExtractionError> {
    match work {
        ComputeWork::Prepared(artifact) => {
            compute_audio_transcript(sink, settings, entitlements, job, artifact, cancel_token)
                .map(|_| None)
        }
        ComputeWork::Whole => process_whole(sink, settings, auth, entitlements, job, cancel_token),
    }
}

/// Fused entry kept for whole-job callers (queue Passthrough jobs, tests,
/// the WS-6 attach path). The two-stage queue calls `process_fetch` /
/// `process_compute` directly.
pub fn process(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<Option<Kind>, ExtractionError> {
    match process_fetch(sink, settings, auth, entitlements, job, cancel_token)? {
        FetchStage::Terminal(kind) => Ok(kind),
        FetchStage::Prepared(artifact) => process_compute(
            sink,
            settings,
            auth,
            entitlements,
            job,
            ComputeWork::Prepared(artifact),
            cancel_token,
        ),
        FetchStage::Passthrough(kind_override) => {
            let job = match kind_override {
                Some(kind) => JobInfo {
                    kind,
                    ..job.clone()
                },
                None => job.clone(),
            };
            process_whole(sink, settings, auth, entitlements, &job, cancel_token)
        }
    }
}

/// The pre-WS-3 arm dispatch — runs a whole job on one thread. Passthrough
/// kinds execute here wholesale; media arms keep their fused fetch+compute
/// for direct callers (they're unreachable via `process()`'s staged path).
fn process_whole(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<Option<Kind>, ExtractionError> {
    if wants_images(job) {
        return process_images(sink, settings, auth, entitlements, job, cancel_token);
    }
    match job.kind {
        Kind::Article => {
            process_article(sink, settings, auth, entitlements, job, cancel_token).map(|_| None)
        }
        Kind::Threads => process_threads(sink, settings, auth, job, cancel_token).map(|_| None),
        Kind::Carousel => process_carousel(sink, settings, auth, entitlements, job, cancel_token)
            .map(|_| Some(Kind::Carousel)),
        Kind::InstagramPost => {
            match process_audio(sink, settings, auth, entitlements, job, cancel_token) {
                Ok(()) => Ok(None),
                Err(err) if should_try_instagram_carousel(&err.error, &crate::text().fetch) => {
                    process_carousel(sink, settings, auth, entitlements, job, cancel_token)
                        .map(|_| Some(Kind::Carousel))
                }
                Err(err) => Err(err),
            }
        }
        // A host on the `is_video_host()` allowlist is a *guess* that the URL
        // carries media. When yt-dlp reports it does not (an artist's merch
        // page, a show index, a profile), extract the page as an article
        // instead of failing — and re-label the job so the UI and history say
        // Article, not VideoUrl. Same shape as the InstagramPost → Carousel
        // fallback above.
        Kind::VideoUrl => {
            // X hosts get the platform-scoped pipeline: the X browser profile /
            // cookies file feed yt-dlp's session, and auth-shaped failures
            // report X's needs_auth (Pro-gated via source_auth). Other hosts
            // keep the generic audio pipeline.
            let media_result = if is_x_host(&job.input) {
                process_social_media(
                    sink,
                    settings,
                    auth,
                    entitlements,
                    job,
                    SourcePlatform::X,
                    cancel_token,
                )
            } else {
                process_audio(sink, settings, auth, entitlements, job, cancel_token)
            };
            match media_result {
                Ok(()) => Ok(None),
                Err(err)
                    if job
                        .media
                        .is_none_or(|spec| matches!(spec.action, MediaAction::Transcribe))
                        && should_fall_back_to_article(&err, &crate::text().fetch) =>
                {
                    let article_job = JobInfo {
                        kind: Kind::Article,
                        ..job.clone()
                    };
                    process_article(
                        sink,
                        settings,
                        auth,
                        entitlements,
                        &article_job,
                        cancel_token,
                    )
                    .map(|_| Some(Kind::Article))
                }
                Err(err) => Err(err),
            }
        }
        // TikTok gets its own arm: /photo/ slideshows take the slide+OCR
        // carousel analogue inside process_tiktok; videos and media-download
        // requests take the platform-scoped yt-dlp path.
        Kind::TikTok => process_tiktok(sink, settings, auth, entitlements, job, cancel_token),
        Kind::Reel | Kind::YouTube | Kind::Facebook | Kind::MediaUrl => {
            process_audio(sink, settings, auth, entitlements, job, cancel_token).map(|_| None)
        }
        Kind::LocalFile if is_pdf(&job.input) => {
            process_pdf(sink, settings, entitlements, job, cancel_token).map(|_| None)
        }
        Kind::LocalFile if is_image(&job.input) => {
            process_image(sink, settings, job, cancel_token).map(|_| None)
        }
        Kind::LocalFile => {
            process_audio(sink, settings, auth, entitlements, job, cancel_token).map(|_| None)
        }
        _ => Err(ExtractionError::unsupported(
            job.kind,
            &rightkit_ingest_protocol::host::host().text.fetch,
        )),
    }
}

#[path = "extraction_article_flow.rs"]
mod extraction_article_flow;
#[path = "extraction_audio.rs"]
mod extraction_audio;
#[path = "extraction_carousel.rs"]
mod extraction_carousel;
#[path = "extraction_documents.rs"]
mod extraction_documents;
#[path = "extraction_images.rs"]
mod extraction_images;
#[path = "extraction_social.rs"]
mod extraction_social;

use extraction_article_flow::{process_article, process_threads};
use extraction_audio::{compute_audio_transcript, fetch_audio_media, process_audio, AudioFetch};
use extraction_carousel::process_carousel;
use extraction_documents::{process_image, process_pdf};
use extraction_images::{process_images, write_image_outputs};
use extraction_social::{process_social_media, process_tiktok, process_x_post_extract};
use rightkit_media_fetch::source_auth::{is_x_host, SourcePlatform};

pub(crate) use article::{resolve_public_redirects_for_browser, with_fetcher, EngineBrowsers};
pub(crate) use output::path_to_string;

fn is_pdf(input: &str) -> bool {
    input.to_ascii_lowercase().ends_with(".pdf")
}

fn is_image(input: &str) -> bool {
    // Extensions the bundled `image` build can actually decode — webp is
    // intentionally absent (native libwebp); a .webp file should fail as an
    // unsupported format rather than route to a decoder that can't read it.
    let l = input.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff"]
        .iter()
        .any(|ext| l.ends_with(ext))
}

#[cfg(test)]
mod tests;
