//! #248: standalone image downloads (`MediaAction::Images`).
//!
//! An `Images` job saves a post's pictures into a per-post folder under the
//! output directory and completes with one history row that lists them: no
//! OCR, no transcription. Instagram posts and carousels reuse the staged
//! carousel scrape; TikTok photo posts reuse the slideshow parser; X posts
//! read the post page's media tags. Every other source (video, audio, local
//! files, articles, Threads) is rejected with a typed unsupported error.

use super::extraction_carousel::process_carousel;
use super::*;
use rightkit_ingest_protocol::{ImageDownloadMeta, MEDIA_ACTION_DOWNLOAD_IMAGES};
use rightkit_media_fetch::tiktok::download_image_with_referer;
use rightkit_media_fetch::x_post::{parse_x_post_images, x_status_id};

/// Entry for every `Images` job (called from `process_whole`). Returns the
/// kind the job is relabelled to: image posts are carousels in the Library.
pub(super) fn process_images(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<Option<Kind>, ExtractionError> {
    match images_route(job.media, job.kind, &job.input) {
        ImagesRoute::NotImages => Err(ExtractionError::other(
            "internal: process_images called for a job that did not ask for images",
        )),
        ImagesRoute::Unsupported => Err(images_unsupported(
            job.kind,
            &rightkit_ingest_protocol::host::host().text.fetch,
        )),
        ImagesRoute::InstagramCarousel => {
            process_carousel(sink, settings, auth, entitlements, job, cancel_token)
                .map(|_| Some(Kind::Carousel))
        }
        ImagesRoute::TikTokPost => super::extraction_social::process_tiktok_images(
            sink,
            settings,
            entitlements,
            job,
            cancel_token,
        )
        .map(|_| Some(Kind::Carousel)),
        ImagesRoute::XPost => {
            process_x_images(sink, settings, job, cancel_token).map(|_| Some(Kind::Carousel))
        }
    }
}

fn process_x_images(
    sink: &dyn EventSink,
    settings: &Settings,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.images_need_output_folder,
        ));
    }
    let out_dir = PathBuf::from(&settings.output_dir);
    emit(
        sink,
        &job.id,
        Stage::Downloading,
        20,
        Some(crate::text().jobs.stage_fetching_post),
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
        .ok_or_else(|| ExtractionError::other(crate::text().jobs.x_page_empty))?;
    let urls = parse_x_post_images(html);
    if urls.is_empty() {
        return Err(ExtractionError::other(crate::text().jobs.x_no_images));
    }
    let dir = out_dir.join(format!(
        "x-{}",
        x_status_id(&job.input).unwrap_or_else(|| job.id.clone())
    ));
    if dir.exists() {
        remove_dir_all_retrying(&dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    }
    std::fs::create_dir_all(&dir).map_err(|e| ExtractionError::other(e.to_string()))?;
    let guard = SlideDirGuard::new(dir.clone());
    emit(
        sink,
        &job.id,
        Stage::Downloading,
        40,
        Some(crate::text().jobs.stage_downloading_images),
        EmitOpts::default(),
    );
    let mut files = Vec::new();
    for (i, url) in urls.iter().enumerate() {
        if cancel_token.load(Ordering::SeqCst) {
            return Err(ExtractionError::cancelled());
        }
        let base = dir.join(format!("image_{:02}", i + 1));
        let ext = download_image_with_referer(
            &crate::public_web::EnginePublicWeb,
            url,
            &base,
            "https://x.com/",
        )
        .map_err(|e| {
            ExtractionError::other(
                crate::text()
                    .jobs
                    .x_image_failed
                    .replace("{image}", &(i + 1).to_string())
                    .replace("{images}", &urls.len().to_string())
                    .replace("{error}", &e.to_string()),
            )
        })?;
        let path = base.with_extension(ext);
        rightkit_fs::publish_replacing(&base, &path)
            .map_err(|e| ExtractionError::other(e.to_string()))?;
        files.push(path);
    }
    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some(crate::text().jobs.stage_saving),
        EmitOpts::default(),
    );
    let written = write_image_outputs(&out_dir, job, extract.title.as_deref(), &dir, &files, &[]);
    if written.is_ok() && !cancel_token.load(Ordering::SeqCst) && !persist_gate_closed() {
        guard.keep();
    }
    written
}

/// Persist an `Images` job: one history row (kind carousel, `slide_dir` = the
/// image folder, `media_path` = the first file, `media_action` =
/// `download_images`, `media_meta` = [`ImageDownloadMeta`] JSON) plus the
/// jobs.jsonl audit line. The files are already on disk in `dir`.
pub(crate) fn write_image_outputs(
    out_dir: &Path,
    job: &JobInfo,
    title: Option<&str>,
    dir: &Path,
    files: &[PathBuf],
    fallback: &[u32],
) -> Result<(), ExtractionError> {
    if persist_gate_closed() {
        return Err(ExtractionError::cancelled());
    }
    if files.is_empty() {
        return Err(ExtractionError::other(crate::text().jobs.no_images_saved));
    }
    let row_job = JobInfo {
        kind: Kind::Carousel,
        ..job.clone()
    };
    let meta = ImageDownloadMeta {
        kind: "images".to_string(),
        count: files.len() as u32,
        bytes: files
            .iter()
            .filter_map(|file| std::fs::metadata(file).ok())
            .map(|meta| meta.len())
            .sum(),
        files: files.iter().map(|file| path_to_string(file)).collect(),
        fallback: fallback.to_vec(),
    };
    let meta_json = serde_json::to_string(&meta)
        .map_err(|e| ExtractionError::other(format!("encode image metadata: {e}")))?;
    append_job_jsonl(out_dir, &row_job, title, &[("images", dir)], None);
    let shared = crate::history::shared_store(&crate::history::db_path_in(out_dir))
        .map_err(|e| ExtractionError::other(format!("open history for images: {e}")))?;
    let store = shared.lock();
    let saved = store
        .upsert(&HistoryRecord {
            id: job.id.clone(),
            url: job.input.clone(),
            kind: row_job.kind.as_str().to_string(),
            title: persisted_title(title),
            lang: None,
            duration_s: None,
            created_at: now_epoch_secs().to_string(),
            txt_path: None,
            md_path: None,
            srt_path: None,
            slide_dir: Some(path_to_string(dir)),
            tags: None,
            snippet: Some(
                crate::text()
                    .jobs
                    .images_saved
                    .replace("{images}", &files.len().to_string()),
            ),
            media_path: files.first().map(|file| path_to_string(file)),
            media_meta: Some(meta_json),
            media_action: Some(MEDIA_ACTION_DOWNLOAD_IMAGES.to_string()),
            srt_text: None,
            truncated_at_s: None,
        })
        .map_err(|e| ExtractionError::other(format!("save image history: {e}")));
    saved
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_ingest_protocol::{JobInfo, Kind, MediaAction, MediaSpec, Stage};
    use rightkit_library::{HistoryRow, Store};
    use std::path::PathBuf;

    fn job(kind: Kind, input: &str) -> JobInfo {
        JobInfo {
            id: "job1".into(),
            input: input.into(),
            kind,
            stage: Stage::Queued,
            pct: 0,
            title: None,
            error: None,
            error_kind: None,
            needs_auth: None,
            media: Some(MediaSpec {
                action: MediaAction::Images,
                ..MediaSpec::default()
            }),
            attach_to: None,
            prepared: None,
        }
    }

    #[test]
    fn empty_image_list_is_an_error_not_a_row() {
        let root = tempfile::tempdir().unwrap();
        let j = job(Kind::TikTok, "https://tiktok.com/@u/photo/1");
        assert!(write_image_outputs(root.path(), &j, None, root.path(), &[], &[]).is_err());
    }

    #[test]
    fn image_job_writes_a_history_row_listing_the_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("AbC");
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = (1..=2)
            .map(|i| {
                let p = dir.join(format!("slide_{i:02}.png"));
                std::fs::write(&p, b"12345").unwrap();
                p
            })
            .collect();
        let j = job(Kind::InstagramPost, "https://instagram.com/p/AbC/");
        write_image_outputs(root.path(), &j, Some("cap"), &dir, &files, &[1]).unwrap();

        let rec = Store::open(&root.path().join("history.db"))
            .unwrap()
            .get("job1")
            .unwrap()
            .expect("row");
        assert_eq!(rec.kind, "carousel");
        assert_eq!(
            rec.media_action.as_deref(),
            Some(MEDIA_ACTION_DOWNLOAD_IMAGES)
        );
        assert_eq!(
            rec.slide_dir.as_deref(),
            Some(path_to_string(&dir).as_str())
        );
        assert!(rec.txt_path.is_none());
        let row = HistoryRow::from(rec);
        let meta = ImageDownloadMeta::from_row_meta(
            row.media_action.as_deref(),
            row.media_meta.as_deref(),
        )
        .expect("image meta");
        assert_eq!(meta.count, 2);
        assert_eq!(meta.bytes, 10);
        assert_eq!(meta.fallback, vec![1]);
        assert_eq!(
            meta.files,
            files.iter().map(|f| path_to_string(f)).collect::<Vec<_>>()
        );
    }
}
