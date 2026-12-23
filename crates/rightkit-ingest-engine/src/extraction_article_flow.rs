use super::*;

pub(super) fn process_article(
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
            crate::text().jobs.article_needs_output_folder,
        ));
    }

    emit(
        sink,
        &job.id,
        Stage::Downloading,
        20,
        Some(crate::text().jobs.stage_fetching_page),
        EmitOpts::default(),
    );
    let out_dir = PathBuf::from(&settings.output_dir);
    // X status URLs get their own extractor: readability turns the logged-out
    // SPA shell into a hollow title-only artifact, while the real post text
    // sits in og:description / the embedded stream (probe-x-text evidence) or,
    // when logged-out yields nothing, behind the user's X profile sign-in.
    let mut extract = if rightkit_media_fetch::x_post::is_x_post_url(&job.input) {
        process_x_post_extract(sink, auth, entitlements, job, cancel_token)?
    } else {
        fetch_article_with_fallbacks(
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
        .map_err(ExtractionError::other)?
    };
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    // The focused copy is optional. Its filter runs inside the fetch chain
    // (no settings there), so the output is dropped here, before the replay
    // save and before `.fit.md` is written. Off means no `.fit.md` anywhere.
    if !settings.article_fit_copy {
        extract.fit_text = None;
    }

    let _ = save_article_replay(&out_dir, &job.id, &job.input, Some(&extract), None);
    let text = extract.text.trim();
    if text.is_empty() {
        return Err(ExtractionError::other(crate::text().jobs.no_page_text));
    }

    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some(crate::text().jobs.stage_saving),
        EmitOpts::default(),
    );
    write_article_outputs(&out_dir, job, &extract, entitlements)?;

    Ok(())
}

pub(super) fn process_threads(
    sink: &dyn EventSink,
    settings: &Settings,
    auth: &AuthStateSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(
            crate::text().jobs.threads_needs_output_folder,
        ));
    }

    emit(
        sink,
        &job.id,
        Stage::Downloading,
        30,
        Some(crate::text().jobs.stage_opening_thread),
        EmitOpts::default(),
    );
    let profile_dir = threads_profile_dir(auth);
    let text = scrape_threads_cancelable(&job.input, profile_dir.as_deref(), || {
        cancel_token.load(Ordering::SeqCst)
    })?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }

    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some(crate::text().jobs.stage_saving),
        EmitOpts::default(),
    );
    let out_dir = PathBuf::from(&settings.output_dir);
    write_text_outputs(&out_dir, job, None, &text)?;
    let _ = save_text_replay(&out_dir, &job.id, &job.input, "threads", Some(&text), None);
    Ok(())
}
