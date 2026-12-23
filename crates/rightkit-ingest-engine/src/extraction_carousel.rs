use super::extraction_documents::with_ocr_engine;
use super::*;

pub(super) fn process_carousel(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.carousel_needs_output_folder,
        ));
    }

    emit(
        sink,
        &job.id,
        Stage::Downloading,
        20,
        Some(crate::text().jobs.stage_opening_carousel),
        EmitOpts::default(),
    );
    let out_dir = PathBuf::from(&settings.output_dir);
    let shortcode =
        crate::browser::instagram_shortcode(&job.input).unwrap_or_else(|| job.id.clone());
    let slide_dir = out_dir.join(&shortcode);
    let profile_dir = instagram_profile_dir(auth);
    let cancelled = || cancel_token.load(Ordering::SeqCst);
    let progress = |pct: u8, msg: &str| {
        emit(
            sink,
            &job.id,
            Stage::Downloading,
            pct,
            Some(msg),
            EmitOpts::default(),
        );
    };
    let out = crate::extraction::with_fetcher(|fetcher| {
        let env = rightkit_media_fetch::carousel::CarouselEnv {
            fetcher,
            web: &crate::public_web::EnginePublicWeb,
            selector_memory_path: crate::app_data_root().join("selector_memory.json"),
            text: &crate::text().fetch,
        };
        if wants_images(job) {
            rightkit_media_fetch::carousel::scrape_carousel_originals_cancelable(
                &env,
                &job.input,
                &slide_dir,
                profile_dir.as_deref(),
                cancelled,
                progress,
            )
        } else {
            rightkit_media_fetch::carousel::scrape_carousel_cancelable(
                &env,
                &job.input,
                &slide_dir,
                profile_dir.as_deref(),
                cancelled,
                progress,
            )
        }
    })
    .map_err(|error| carousel_err(error, &rightkit_ingest_protocol::host::host().text.fetch))?;
    // The scrape swapped the new slides in. Armed from here, so a cancel, OCR
    // failure or gated write below removes the new folder. A failed or cancelled
    // scrape never reaches here, so the earlier slides survive it.
    let slide_guard = SlideDirGuard::new(slide_dir.clone());
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    // #248: an images job keeps the scraped slides as the output: no OCR.
    if wants_images(job) {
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
            out.caption.as_deref(),
            &slide_dir,
            &out.slides,
            &out.fallback,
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
    if let Some(caption) = out
        .caption
        .as_ref()
        .filter(|caption| !caption.trim().is_empty())
    {
        parts.push(format!("[caption]\n{}", caption.trim()));
    }
    for (i, slide) in out.slides.iter().enumerate() {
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
        return Err(ExtractionError::other(crate::text().jobs.carousel_no_text));
    }
    if let Some(err) = carousel_text_gate(&text, &rightkit_ingest_protocol::host::host().text.fetch)
    {
        return Err(err);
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
        out.caption.as_deref(),
        &text,
        &slide_dir,
        entitlements,
    );
    // Keep the folder only when the write was not gated: a cancel or remove
    // that landed during the write means persist discarded the outputs.
    if written.is_ok() && !cancel_token.load(Ordering::SeqCst) && !persist_gate_closed() {
        slide_guard.keep();
    }
    written
}
