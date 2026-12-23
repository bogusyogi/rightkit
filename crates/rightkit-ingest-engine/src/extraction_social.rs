//! WS-8: X/Twitter and TikTok extraction paths.
//!
//! - `process_social_media` — media pipeline (yt-dlp + ASR + outputs) with
//!   platform-scoped sign-in state. This intentionally mirrors
//!   `extraction_audio::process_audio`; that file is being edited in a
//!   parallel lane, so the platform-cookie version lives here instead of in a
//!   shared refactor. Integrator note: once both lanes land, the two
//!   functions should be unified around a cookie-source parameter.
//! - `process_tiktok` — routes `/photo/` posts to the slide+OCR path (the
//!   plan's carousel analogue) and everything else to `process_social_media`.
//! - `process_x_post_extract` — logged-out HTML post-text parse
//!   (`rightkit_media_fetch::x_post`) with a signed-in profile-browser fallback, used by
//!   `process_article` for X status URLs.

use super::*;

use super::extraction_documents::with_ocr_engine;
use rightkit_media_fetch::source_auth::{
    is_x_host, platform_cookies_file, platform_cookies_from_browser, platform_profile_dir,
    SourcePlatform,
};
use rightkit_media_fetch::tiktok::{
    download_slide_image, is_tiktok_photo_url, parse_tiktok_slideshow, tiktok_photo_as_video_url,
    tiktok_post_id, MAX_SLIDES,
};
use rightkit_media_fetch::x_post::{compose_text, parse_x_post, X_POST_TEXT_JS};

// ---------------------------------------------------------------------------
// Error mapping: platform-scoped needs_auth, gated on `source_auth` (Pro).
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Media pipeline (X videos, TikTok videos, TikTok photo-as-video).
// ---------------------------------------------------------------------------

pub(super) fn process_social_media(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    platform: SourcePlatform,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    let id = &job.id;
    reject_images_for_media(job, &rightkit_ingest_protocol::host::host().text.fetch)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.social_needs_output_folder,
        ));
    }

    let is_local = matches!(job.kind, Kind::LocalFile);
    guard_remote_audio_input(&EnginePublicWeb, is_local, &job.input)
        .map_err(ExtractionError::other)?;
    let out_dir = PathBuf::from(&settings.output_dir);
    let work = out_dir.join("_work").join(id);
    std::fs::create_dir_all(&work).map_err(|e| ExtractionError::other(e.to_string()))?;
    let work_guard = WorkDirGuard(work.clone());

    emit(
        sink,
        id,
        Stage::Downloading,
        10,
        Some(crate::text().jobs.stage_downloading),
        EmitOpts::default(),
    );

    let tools = Tools {
        ffmpeg: ffmpeg_path(),
        deno: deno_path(),
        ytdlp_cmd: default_ytdlp_cmd(),
    };
    // Platform-scoped sign-in: the platform's own browser profile (yt-dlp
    // --cookies-from-browser) first, then a platform Netscape cookies file,
    // then the user's global cookies file — never another platform's session.
    // Signed-in sources are a Pro surface: on Free (source_auth off) NO
    // cookies are applied at all, mirroring process_audio's gate.
    let cookies_allowed = entitlements.source_auth;
    let cookies_from_browser = if cookies_allowed {
        platform_cookies_from_browser(&crate::auth_layout(), auth, platform)
    } else {
        None
    };
    let opts = FetchOpts {
        is_local,
        cookies: if cookies_from_browser.is_some() {
            None
        } else if cookies_allowed {
            platform_cookies_file(&crate::auth_layout(), auth, platform)
                .or_else(|| settings.cookies_path.as_ref().map(PathBuf::from))
        } else {
            None
        },
        cookies_from_browser,
        work_dir: work.clone(),
    };
    if !is_local {
        tracing::info!(
            target: "rightkit_ingest_engine::extraction::social",
            job_id = %id,
            platform = platform.label(),
            cookie_source = %match (&opts.cookies_from_browser, &opts.cookies) {
                (Some(spec), _) => format!("browser-profile ({spec})"),
                (None, Some(p)) => format!("netscape-file ({})", p.display()),
                (None, None) => "none".to_string(),
            },
            "cookie source"
        );
    }
    let plan = FetchPlan::from_media_spec(job.media);
    let fetch = fetch_media_cancelable(
        &job.input,
        &opts,
        &tools,
        &plan,
        &crate::text().fetch,
        |_stage, pct, msg| {
            let stage_pct = 10 + (pct as u32 * 39 / 100) as u8;
            emit(
                sink,
                id,
                Stage::Downloading,
                stage_pct,
                Some(msg),
                EmitOpts::default(),
            );
        },
        || cancel_token.load(Ordering::SeqCst),
    )
    .map_err(|e| {
        social_error(
            e,
            platform,
            entitlements,
            &rightkit_ingest_protocol::host::host().text.fetch,
        )
    })?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    let persisted_media = if matches!(plan.download, MediaDownload::None) {
        None
    } else {
        let source = fetch
            .media_path
            .as_deref()
            .ok_or_else(|| ExtractionError::other(crate::text().jobs.download_without_media))?;
        Some(persist_social_media(
            &crate::history::history_settings(settings).media_download_dir(&out_dir),
            source,
            job,
            fetch.title.as_deref(),
            plan,
            &tools.ffmpeg,
        )?)
    };

    if !plan.needs_wav {
        emit(
            sink,
            id,
            Stage::Writing,
            95,
            Some(crate::text().jobs.stage_saving_download),
            EmitOpts::default(),
        );
        let media = persisted_media
            .as_ref()
            .ok_or_else(|| ExtractionError::other(crate::text().jobs.download_not_kept))?;
        persist_social_media_history(
            &out_dir,
            job,
            fetch.title.as_deref(),
            fetch.duration_s,
            media,
        )?;
        if settings.keep_media {
            work_guard.disarm();
        }
        return Ok(());
    }

    // Free tier: cap transcription at `max_transcript_seconds` by trimming the
    // normalized WAV before ASR — the same entitlement process_audio enforces.
    // Media persistence above already kept the full source.
    let mut wav_path = fetch
        .wav_path
        .as_deref()
        .ok_or_else(|| ExtractionError::other(crate::text().jobs.no_speech_audio))?
        .to_path_buf();
    let mut truncated_at_s = None;
    if let Some(cap_s) = entitlements.max_transcript_seconds {
        let source_duration_s = fetch
            .duration_s
            .or_else(|| probe_media_duration_s(&tools.ffmpeg, &wav_path));
        if source_duration_s.is_some_and(|d| d > f64::from(cap_s)) {
            let capped = work.join("capped.wav");
            trim_wav_to_seconds(&tools.ffmpeg, &wav_path, &capped, f64::from(cap_s))?;
            wav_path = capped;
            truncated_at_s = Some(f64::from(cap_s));
        }
    }

    emit(
        sink,
        id,
        Stage::Transcribing,
        60,
        Some(crate::text().jobs.stage_transcribing),
        EmitOpts::default(),
    );
    // Same HeardRight-only route as `process_audio`.
    let out = crate::asr::transcribe(wav_path.as_path(), cancel_token, &|pct, msg| {
        emit(
            sink,
            id,
            Stage::Transcribing,
            pct,
            Some(msg),
            EmitOpts::default(),
        );
    })
    .map_err(ExtractionError::other)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    emit(
        sink,
        id,
        Stage::Writing,
        90,
        Some(crate::text().jobs.stage_saving),
        EmitOpts::default(),
    );
    write_asr_outputs(
        &out_dir,
        job,
        fetch.title.as_deref(),
        fetch.duration_s,
        &out,
        entitlements,
        truncated_at_s,
    )?;
    if let Some(media) = persisted_media.as_ref() {
        persist_social_media_history(
            &out_dir,
            job,
            fetch.title.as_deref(),
            fetch.duration_s,
            media,
        )?;
    }
    if settings.keep_media {
        work_guard.disarm();
    }
    Ok(())
}

#[derive(Debug)]
struct PersistedSocialMedia {
    path: PathBuf,
    meta: String,
    action: String,
}

fn persist_social_media(
    media_dir: &Path,
    source: &Path,
    job: &JobInfo,
    title: Option<&str>,
    plan: FetchPlan,
    ffmpeg: &Path,
) -> Result<PersistedSocialMedia, ExtractionError> {
    std::fs::create_dir_all(media_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    let source_ext = source
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("media")
        .to_ascii_lowercase();
    let destination = media_dir.join(format!("{}.{}", file_stem(job, title), source_ext));
    // Same volume: the owner's durable replace. Anything else (another volume, a refusal) takes
    // the verified copy below.
    match rightkit_fs::publish_replacing(source, &destination) {
        Ok(()) => {}
        // The owner may have already moved the source or replaced the target before failing: report
        // its error rather than copying a source that is gone or overwriting a placed file.
        Err(e) if e.target_replaced() || !source.exists() => {
            return Err(ExtractionError::other(format!(
                "save downloaded media: {e}"
            )));
        }
        Err(_) => {
            rightkit_fs::verified::copy_verified(
                source,
                &destination,
                rightkit_fs::atomic::AtomicWriteOptions::default(),
                None,
            )
            .map_err(|e| ExtractionError::other(format!("save downloaded media: {e}")))?;
            std::fs::remove_file(source)
                .map_err(|e| ExtractionError::other(format!("clean downloaded media: {e}")))?;
        }
    }
    // WS-7: same playable-sibling remux as the URL-media path.
    let destination = remux_for_webview(ffmpeg, &destination).unwrap_or(destination);
    let extension = destination
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or(source_ext);
    let bytes = std::fs::metadata(&destination)
        .map_err(|e| ExtractionError::other(format!("inspect downloaded media: {e}")))?
        .len();
    let (kind, quality) = match plan.download {
        MediaDownload::Audio(quality) => ("audio", format!("{quality:?}").to_ascii_lowercase()),
        MediaDownload::Video(quality) => ("video", format!("{quality:?}").to_ascii_lowercase()),
        MediaDownload::None => ("none", "none".to_string()),
    };
    let action = match (job.media.map(|spec| spec.action), kind) {
        (Some(MediaAction::Both), "audio") => "both_audio",
        (Some(MediaAction::Both), "video") => "both_video",
        (_, "audio") => "download_audio",
        (_, "video") => "download_video",
        _ => "transcribe",
    }
    .to_string();
    let meta = serde_json::json!({
        "container": extension,
        "bytes": bytes,
        "kind": kind,
        "quality": quality,
        "stream_copy": kind == "video",
    })
    .to_string();
    Ok(PersistedSocialMedia {
        path: destination,
        meta,
        action,
    })
}

fn persist_social_media_history(
    out_dir: &Path,
    job: &JobInfo,
    title: Option<&str>,
    duration_s: Option<f64>,
    media: &PersistedSocialMedia,
) -> Result<(), ExtractionError> {
    let shared = crate::history::shared_store(&out_dir.join("history.db"))
        .map_err(|e| ExtractionError::other(format!("open history for download: {e}")))?;
    let store = shared.lock();
    let mut record = store
        .get(&job.id)
        .map_err(|e| ExtractionError::other(format!("read download history: {e}")))?
        .unwrap_or_else(|| HistoryRecord {
            id: job.id.clone(),
            url: job.input.clone(),
            kind: job.kind.as_str().to_string(),
            title: title.map(|value| value.chars().take(80).collect()),
            lang: None,
            duration_s,
            created_at: now_epoch_secs().to_string(),
            txt_path: None,
            md_path: None,
            srt_path: None,
            slide_dir: None,
            tags: None,
            snippet: None,
            media_path: None,
            media_meta: None,
            media_action: None,
            srt_text: None,
            truncated_at_s: None,
        });
    record.media_path = Some(path_to_string(&media.path));
    record.media_meta = Some(media.meta.clone());
    record.media_action = Some(media.action.clone());
    let saved = store
        .upsert(&record)
        .map_err(|e| ExtractionError::other(format!("save download history: {e}")));
    saved
}

// ---------------------------------------------------------------------------
// TikTok entry point: /photo/ → slide+OCR path; everything else → media.
// ---------------------------------------------------------------------------

/// Route a TikTok job. `/photo/` slideshow URLs (and resolved shortlinks that
/// land on one) go through the slide+OCR carousel analogue; video posts and
/// explicit media-download requests take the yt-dlp media path.
pub(super) fn process_tiktok(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<Option<Kind>, ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    // Media-download requests (download/both) want the media file itself, not
    // OCR'd slides — send them to the /video/ media path directly.
    let wants_media_download = job
        .media
        .is_some_and(|spec| !matches!(spec.action, MediaAction::Transcribe));

    if is_tiktok_photo_url(&job.input) && !wants_media_download {
        match process_tiktok_slideshow(sink, settings, entitlements, job, cancel_token) {
            Ok(()) => return Ok(Some(Kind::Carousel)),
            Err(err) if matches!(err.error_kind, ErrorKind::Cancelled) => return Err(err),
            Err(slide_err) => {
                // The /video/ form of the same post is a real slideshow video
                // (probe probe-tt-photo-video-form) — fall back to it rather
                // than failing the job.
                tracing::info!(
                    target: "rightkit_ingest_engine::extraction::social",
                    job_id = %job.id,
                    error = %slide_err.error,
                    "tiktok slideshow path failed; retrying as /video/ media"
                );
            }
        }
    }

    // /photo/ → /video/ rewrite for the media path (evidence-backed).
    let media_job = if is_tiktok_photo_url(&job.input) {
        JobInfo {
            input: tiktok_photo_as_video_url(&job.input),
            ..job.clone()
        }
    } else {
        job.clone()
    };

    match process_social_media(
        sink,
        settings,
        auth,
        entitlements,
        &media_job,
        SourcePlatform::TikTok,
        cancel_token,
    ) {
        Ok(()) => Ok(None),
        Err(err) => {
            // A shortlink or non-/photo/ URL that yt-dlp rejects: resolve its
            // final URL — when it lands on a /photo/ post, run the slideshow
            // path on the canonical URL.
            if should_retry_as_slideshow(&err) && !is_tiktok_photo_url(&job.input) {
                if let Ok(final_url) = resolve_public_redirects_for_browser(&job.input) {
                    if is_tiktok_photo_url(&final_url) {
                        let slide_job = JobInfo {
                            input: final_url,
                            ..job.clone()
                        };
                        return process_tiktok_slideshow(
                            sink,
                            settings,
                            entitlements,
                            &slide_job,
                            cancel_token,
                        )
                        .map(|_| Some(Kind::Carousel));
                    }
                }
            }
            Err(err)
        }
    }
}

/// #248: save a TikTok photo post's images. A `/photo/` URL (or a shortlink
/// that resolves to one) runs the slideshow download without OCR; a video
/// post has no still images and fails as unsupported.
pub(super) fn process_tiktok_images(
    sink: &dyn EventSink,
    settings: &Settings,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    let photo_url = if is_tiktok_photo_url(&job.input) {
        Some(job.input.clone())
    } else {
        resolve_public_redirects_for_browser(&job.input)
            .ok()
            .filter(|url| is_tiktok_photo_url(url))
    };
    let Some(input) = photo_url else {
        return Err(images_unsupported(
            job.kind,
            &rightkit_ingest_protocol::host::host().text.fetch,
        ));
    };
    let slide_job = JobInfo {
        input,
        ..job.clone()
    };
    process_tiktok_slideshow(sink, settings, entitlements, &slide_job, cancel_token)
}

/// The slide+OCR path for `/@user/photo/<id>` posts: fetch the post page,
/// pull the slide image list from its embedded JSON, download each slide,
/// OCR it, and persist through the same writer Instagram carousels use.
fn process_tiktok_slideshow(
    sink: &dyn EventSink,
    settings: &Settings,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.slideshow_needs_output_folder,
        ));
    }
    let out_dir = PathBuf::from(&settings.output_dir);

    emit(
        sink,
        &job.id,
        Stage::Downloading,
        20,
        Some(crate::text().jobs.stage_fetching_slideshow),
        EmitOpts::default(),
    );
    let extract = fetch_article_with_fallbacks(
        &job.input,
        || cancel_token.load(Ordering::SeqCst),
        |pct, msg| {
            emit(
                sink,
                &job.id,
                Stage::Downloading,
                pct,
                Some(msg),
                EmitOpts::default(),
            );
        },
    )
    .map_err(ExtractionError::other)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    let html = extract
        .html
        .as_deref()
        .ok_or_else(|| ExtractionError::other(crate::text().jobs.slideshow_page_empty))?;
    let show = parse_tiktok_slideshow(html)
        .ok_or_else(|| ExtractionError::other(crate::text().jobs.slideshow_no_images))?;

    let slide_dir = out_dir.join(format!(
        "tiktok-{}",
        tiktok_post_id(&job.input).unwrap_or_else(|| job.id.clone())
    ));
    if slide_dir.exists() {
        remove_dir_all_retrying(&slide_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    }
    std::fs::create_dir_all(&slide_dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    // Removes the slide folder on any cancel or failure below; kept on success.
    let slide_guard = SlideDirGuard::new(slide_dir.clone());

    emit(
        sink,
        &job.id,
        Stage::Downloading,
        35,
        Some(crate::text().jobs.stage_downloading_slides),
        EmitOpts::default(),
    );
    let mut slides = Vec::new();
    for (i, url) in show.images.iter().take(MAX_SLIDES).enumerate() {
        if cancel_token.load(Ordering::SeqCst) {
            return Err(ExtractionError::cancelled());
        }
        let dest_base = slide_dir.join(format!("slide_{:02}", i + 1));
        // Extension comes from the response Content-Type, not the URL —
        // signed CDN paths carry no reliable suffix.
        match download_slide_image(&crate::public_web::EnginePublicWeb, url, &dest_base) {
            Ok(ext) => {
                let slide_path = dest_base.with_extension(ext);
                match rightkit_fs::publish_replacing(&dest_base, &slide_path) {
                    Ok(()) => slides.push(slide_path),
                    Err(e) => {
                        // The old `let _ =` kept a path that did not exist; treat it like a failed
                        // download and continue with the remaining slides.
                        tracing::warn!(
                            target: "rightkit_ingest_engine::extraction::social",
                            job_id = %job.id,
                            slide = i + 1,
                            error = %e,
                            "tiktok slide could not be saved under its final name; continuing"
                        );
                    }
                }
            }
            Err(e) => {
                tracing::warn!(
                    target: "rightkit_ingest_engine::extraction::social",
                    job_id = %job.id,
                    slide = i + 1,
                    error = %e,
                    "tiktok slide download failed; continuing with remaining slides"
                );
            }
        }
    }
    if slides.is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.slideshow_downloads_failed,
        ));
    }
    // #248: an images job saves the files and stops: no OCR. It must hold
    // every image of the post, so a partial download fails the job.
    if wants_images(job) {
        let expected = show.images.len().min(MAX_SLIDES);
        if slides.len() < expected {
            return Err(ExtractionError::other(
                crate::text()
                    .jobs
                    .slideshow_incomplete
                    .replace("{saved}", &slides.len().to_string())
                    .replace("{images}", &expected.to_string()),
            ));
        }
        emit(
            sink,
            &job.id,
            Stage::Writing,
            90,
            Some(crate::text().jobs.stage_saving),
            EmitOpts::default(),
        );
        let written = write_image_outputs(
            &out_dir,
            job,
            show.caption.as_deref(),
            &slide_dir,
            &slides,
            &[],
        );
        if written.is_ok() && !cancel_token.load(Ordering::SeqCst) && !persist_gate_closed() {
            slide_guard.keep();
        }
        return written;
    }

    emit(
        sink,
        &job.id,
        Stage::Transcribing,
        60,
        Some(crate::text().jobs.stage_reading_slides),
        EmitOpts::default(),
    );
    // Load the lane engine up front so a missing OCR fails the job, as before.
    with_ocr_engine(|_| ())?;
    let mut parts = Vec::new();
    if let Some(caption) = show
        .caption
        .as_ref()
        .filter(|caption| !caption.trim().is_empty())
    {
        parts.push(format!("[caption]\n{}", caption.trim()));
    }
    for (i, slide) in slides.iter().enumerate() {
        if cancel_token.load(Ordering::SeqCst) {
            return Err(ExtractionError::cancelled());
        }
        if let Ok(img) = image::open(slide).map(|image| image.into_rgb8()) {
            if let Ok(Ok(text)) = with_ocr_engine(|engine| engine.run(&img)) {
                let text = text.trim();
                if !text.is_empty() {
                    parts.push(format!("[slide {}]\n{}", i + 1, text));
                }
            }
        }
    }
    let text = parts.join("\n\n");
    if text.trim().is_empty() {
        return Err(ExtractionError::other(crate::text().jobs.slideshow_no_text));
    }

    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some(crate::text().jobs.stage_saving),
        EmitOpts::default(),
    );
    let written = write_carousel_outputs(
        &out_dir,
        job,
        show.caption.as_deref(),
        &text,
        &slide_dir,
        entitlements,
    );
    if written.is_ok() && !cancel_token.load(Ordering::SeqCst) && !persist_gate_closed() {
        slide_guard.keep();
    }
    written
}

// ---------------------------------------------------------------------------
// X post-text path used by process_article.
// ---------------------------------------------------------------------------

/// Extract an `ArticleExtract` for an X status URL. Order matches the probe
/// evidence and the plan: (1) logged-out page fetch + X-specific parse — the
/// path `probe-x-text` proved serves `og:description` with the real post
/// text; (2) when the user signed in to X (Pro) and the logged-out pass
/// yields no post text, retry inside the X browser profile where the session
/// cookie renders the timeline; (3) otherwise report the platform's
/// sign-in/upstream error.
pub(super) fn process_x_post_extract(
    sink: &dyn EventSink,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<ArticleExtract, ExtractionError> {
    let mut last_error = match fetch_article_with_fallbacks(
        &job.input,
        || cancel_token.load(Ordering::SeqCst),
        |pct, msg| {
            emit(
                sink,
                &job.id,
                Stage::Downloading,
                pct,
                Some(msg),
                EmitOpts::default(),
            );
        },
    ) {
        Ok(mut extract) => {
            if let Some(html) = extract.html.as_deref() {
                if let Some(post) = parse_x_post(html, &extract.metadata.url) {
                    let text = compose_text(&post);
                    let (pruned, fit) = apply_article_filters(&text);
                    extract.title = post.title.clone().or(extract.title);
                    extract.text = pruned;
                    extract.fit_text = Some(fit);
                    return Ok(extract);
                }
            }
            crate::text().jobs.x_no_text.to_string()
        }
        Err(e) => e,
    };

    // Signed-in retry: an X profile exists only when the user completed the
    // Pro sign-in flow — use it before reporting sign-in as the fix.
    if let Some(profile) = platform_profile_dir(&crate::auth_layout(), auth, SourcePlatform::X) {
        match scrape_x_post_with_profile(entitlements, job, &profile, cancel_token) {
            Ok(extract) => return Ok(extract),
            Err(e) => {
                if matches!(e.error_kind, ErrorKind::Cancelled) {
                    return Err(e);
                }
                // A real auth wall inside the signed-in session still reports
                // needs_auth (expired session → re-sign-in fixes it).
                if e.needs_auth.is_some() {
                    return Err(e);
                }
                last_error = crate::text()
                    .jobs
                    .x_retry_failed
                    .replace("{error}", &last_error)
                    .replace("{retry}", &e.error);
            }
        }
    }

    Err(if is_x_host(&job.input) {
        auth_required_error(
            SourcePlatform::X,
            entitlements,
            &rightkit_ingest_protocol::host::host().text.fetch,
        )
    } else {
        ExtractionError::other(last_error)
    })
}

/// Drive the signed-in X browser profile at a status URL and return the post
/// text as an `ArticleExtract`. Mirrors `scrape_threads_cancelable`'s shape:
/// open the profile browser, check the login wall, eval the X extraction JS.
fn scrape_x_post_with_profile(
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    profile_dir: &Path,
    cancel_token: &AtomicBool,
) -> Result<ArticleExtract, ExtractionError> {
    let safe_url =
        resolve_public_redirects_for_browser(&job.input).map_err(ExtractionError::other)?;
    // Pin the browser to the vetted address of the final URL (#81).
    let host_pin =
        crate::browser::pin::resolve_browser_host_pin(&safe_url).map_err(ExtractionError::other)?;
    let browser: Box<dyn crate::browser::HeadlessBrowser> =
        crate::browser::new_backend(x_profile_browser_config(profile_dir, host_pin));
    let started = Instant::now();
    let is_cancelled =
        || cancel_token.load(Ordering::SeqCst) || started.elapsed() >= BROWSER_SCRAPE_TIMEOUT;
    if let Err(err) = browser.open(&safe_url, &is_cancelled) {
        let _ = browser.close();
        return Err(ExtractionError::other(err));
    }
    check_browser_timeout(started).map_err(ExtractionError::other)?;
    let _ = browser.wait_for_selector("body", &is_cancelled);
    if is_login_wall(&*browser, &is_cancelled) {
        let _ = browser.close();
        return Err(auth_required_error(
            SourcePlatform::X,
            entitlements,
            &rightkit_ingest_protocol::host::host().text.fetch,
        ));
    }
    let raw = browser.eval(X_POST_TEXT_JS, &is_cancelled);
    let _ = browser.close();
    let raw = raw.map_err(ExtractionError::other)?;
    let parsed: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| ExtractionError::other(format!("x post eval parse: {e}")))?;
    let text = parsed
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.x_signed_in_no_text,
        ));
    }
    let title = parsed
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let (pruned, fit) = apply_article_filters(&text);
    Ok(ArticleExtract {
        title,
        text: pruned,
        fit_text: Some(fit),
        source: ArticleSource::BrowserFallback,
        metadata: FetchMetadata {
            url: safe_url,
            status: None,
            content_type: None,
            elapsed_ms: started.elapsed().as_millis(),
            bytes_read: 0,
            resource_policy: resource_policy(&job.input),
        },
        html: None,
    })
}
