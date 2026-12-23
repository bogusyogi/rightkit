use super::*;

thread_local! {
    /// The compute lane's OCR engine: loaded on first use, then kept for every
    /// scanned page, image, carousel slide and social slide that lane handles.
    /// Thread-owned, so it needs no Mutex (#186).
    static LANE_OCR: std::cell::RefCell<Option<OcrEngine>> =
        const { std::cell::RefCell::new(None) };
}

/// Load the OCR engine. An isolated process gets its own suite root injected, so the Windows
/// fallback's model store and lease never touch the real per-user folders.
fn load_ocr_engine() -> Result<OcrEngine, String> {
    match rightkit_ingest_protocol::suite_root_override() {
        Some(root) => OcrEngine::load_in_suite(&root),
        None => OcrEngine::load_default(),
    }
}

/// Run `f` on the lane's OCR engine, loading the engine on first use. Only a
/// failed load is returned as `Err`; `f` returns its own result.
pub(super) fn with_ocr_engine<T>(
    f: impl FnOnce(&mut OcrEngine) -> T,
) -> Result<T, ExtractionError> {
    LANE_OCR.with(|slot| {
        let mut guard = slot.borrow_mut();
        load_once(
            &mut *guard,
            || load_ocr_engine().map_err(ExtractionError::other),
            f,
        )
    })
}

/// Load `slot` once, then run `f` on it. A failed load leaves the slot empty,
/// so the next call tries again.
fn load_once<T, R, E>(
    slot: &mut Option<T>,
    load: impl FnOnce() -> Result<T, E>,
    f: impl FnOnce(&mut T) -> R,
) -> Result<R, E> {
    let engine = match slot {
        Some(engine) => engine,
        None => slot.insert(load()?),
    };
    Ok(f(engine))
}

/// The app's sentences about PDFs and images.
fn text() -> &'static rightkit_ingest_protocol::host::DocumentText {
    &rightkit_ingest_protocol::host::host().text.documents
}

/// One page of the saved text under its heading.
fn page_text(page: usize, body: &str) -> String {
    let heading = text().page_heading.replace("{page}", &page.to_string());
    format!("{heading}\n{body}")
}

pub(super) fn process_pdf(
    sink: &dyn EventSink,
    settings: &Settings,
    entitlements: &EntitlementsSnapshot,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(text().pdf_needs_output_folder));
    }
    let path = Path::new(&job.input);
    if !path.exists() {
        return Err(ExtractionError::other(
            text().file_missing.replace("{path}", &job.input),
        ));
    }

    emit(
        sink,
        &job.id,
        Stage::Transcribing,
        40,
        Some(text().stage_pdf),
        EmitOpts::default(),
    );
    // Per-page pipeline: a page with a text layer keeps its native text; an
    // image-only page renders + OCRs one at a time. This fixes three audited
    // bugs at once: scanned pages inside mixed PDFs were silently skipped
    // (the old code OCR'd only when the WHOLE document had no text layer),
    // every page was rendered+buffered upfront, and an all-failed OCR run
    // reported success with only the failure note as content.
    // One PDF stack: PDFium both extracts the text layer and renders scanned
    // pages. Without PDFium there is no text path (audit Z3, #190); the
    // rightkit-pdf text fallback is gone.
    let document = with_pdf_document(path, |doc| {
        extract_pdf_document_text(doc, sink, &job.id, entitlements, cancel_token)
    })
    .map_err(|bind_err| {
        ExtractionError::other(
            text()
                .pdfium_missing
                .replace("{error}", &bind_err.to_string()),
        )
    })??;

    // Cancel check immediately before Writing/persistence: a job cancelled
    // during page extraction/OCR must not still save output and history.
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some(text().stage_saving),
        EmitOpts::default(),
    );
    write_text_outputs(Path::new(&settings.output_dir), job, None, &document)
}

/// Extract text page-by-page: text-layer pages keep their native text,
/// image-only pages render + OCR one at a time. Returns `Err` when no page
/// yields text — including the all-OCR-failed case, which used to succeed
/// with only the failure note as transcript content.
fn extract_pdf_document_text(
    doc: &pdfium_render::prelude::PdfDocument<'_>,
    sink: &dyn EventSink,
    id: &str,
    entitlements: &EntitlementsSnapshot,
    cancel_token: &AtomicBool,
) -> Result<String, ExtractionError> {
    let page_count = doc.pages().len();
    let mut parts: Vec<String> = Vec::new();
    let mut ocr_failures = 0usize;
    let mut skipped_ocr_pages = 0usize;
    for i in 0..page_count {
        if cancel_token.load(Ordering::SeqCst) {
            return Err(ExtractionError::cancelled());
        }
        let page = doc
            .pages()
            .get(i)
            .map_err(|e| ExtractionError::other(format!("pdf page {}: {e}", i + 1)))?;
        let text_layer = page
            .text()
            .ok()
            .map(|text| text.all())
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        if let Some(text_layer) = text_layer {
            parts.push(page_text(i as usize + 1, &text_layer));
            continue;
        }
        // Image-only page — this is where the entitlement actually matters:
        // a fully text-layer PDF works on Free without ever reaching here.
        // On Free a mixed PDF still delivers its text-layer pages with a
        // note (an all-scanned PDF errors below), matching the pre-pipeline
        // behavior rather than failing a job that has usable output.
        if !entitlements.scanned_pdf_ocr {
            skipped_ocr_pages += 1;
            continue;
        }
        emit(
            sink,
            id,
            Stage::Transcribing,
            50 + ((i64::from(i) * 35) / i64::from(page_count).max(1)) as u8,
            Some(
                &text()
                    .stage_ocr_page
                    .replace("{page}", &(i + 1).to_string())
                    .replace("{pages}", &page_count.to_string()),
            ),
            EmitOpts::default(),
        );
        let img = render_pdf_page_bitmap(&page, i as usize + 1).map_err(ExtractionError::other)?;
        match with_ocr_engine(|engine| engine.run(&img))? {
            Ok(recognized) => {
                let recognized = recognized.trim();
                if !recognized.is_empty() {
                    parts.push(page_text(i as usize + 1, recognized));
                }
            }
            Err(e) => {
                ocr_failures += 1;
                tracing::warn!(
                    target: "rightkit_ingest_engine::extraction::documents",
                    page = i + 1,
                    error = %e,
                    stage = "ocr",
                    "scanned-pdf OCR failed"
                );
            }
        }
    }
    let page_count = u16::try_from(page_count).unwrap_or(u16::MAX);
    assemble_pdf_text(parts, page_count, skipped_ocr_pages, ocr_failures)
}

/// Join the per-page parts into the document transcript. Fails when no page
/// yielded text; otherwise appends a note for each skipped or failed page set,
/// so partial output is never presented as complete.
fn assemble_pdf_text(
    mut parts: Vec<String>,
    page_count: u16,
    skipped_ocr_pages: usize,
    ocr_failures: usize,
) -> Result<String, ExtractionError> {
    if parts.is_empty() {
        if skipped_ocr_pages > 0 && ocr_failures == 0 {
            return Err(ExtractionError::other(text().scanned_pages_need_pro));
        }
        return Err(ExtractionError::other(
            text()
                .no_pdf_text
                .replace("{pages}", &page_count.to_string())
                .replace("{failures}", &ocr_failures.to_string()),
        ));
    }
    if skipped_ocr_pages > 0 {
        parts.push(
            text()
                .pages_skipped
                .replace("{pages}", &skipped_ocr_pages.to_string()),
        );
    }
    if ocr_failures > 0 {
        parts.push(
            text()
                .pages_failed
                .replace("{failures}", &ocr_failures.to_string())
                .replace("{pages}", &page_count.to_string()),
        );
    }
    Ok(parts.join("\n\n"))
}

pub(super) fn process_image(
    sink: &dyn EventSink,
    settings: &Settings,
    job: &JobInfo,
    cancel_token: &AtomicBool,
) -> Result<(), ExtractionError> {
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    if settings.output_dir.trim().is_empty() {
        return Err(ExtractionError::other(text().image_needs_output_folder));
    }
    let path = Path::new(&job.input);
    if !path.exists() {
        return Err(ExtractionError::other(
            text().file_missing.replace("{path}", &job.input),
        ));
    }

    emit(
        sink,
        &job.id,
        Stage::Transcribing,
        40,
        Some(text().stage_image),
        EmitOpts::default(),
    );
    let img = image::open(path)
        .map(|image| image.into_rgb8())
        .map_err(|e| ExtractionError::other(format!("open image: {e}")))?;
    let recognized = with_ocr_engine(|engine| engine.run(&img))?.map_err(ExtractionError::other)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    let recognized = recognized.trim();
    if recognized.is_empty() {
        return Err(ExtractionError::other(text().no_image_text));
    }

    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some(text().stage_saving),
        EmitOpts::default(),
    );
    write_text_outputs(Path::new(&settings.output_dir), job, None, recognized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assemble(
        parts: &[(usize, &str)],
        pages: u16,
        skipped: usize,
        failures: usize,
    ) -> Result<String, ExtractionError> {
        crate::test_host::install_test_host();
        let parts = parts.iter().map(|(n, body)| page_text(*n, body)).collect();
        assemble_pdf_text(parts, pages, skipped, failures)
    }

    #[test]
    fn text_pages_join_with_blank_lines_and_no_notes() {
        let out = assemble(&[(1, "one"), (2, "two")], 2, 0, 0).unwrap();
        assert_eq!(out, "page_heading: 1\none\n\npage_heading: 2\ntwo");
    }

    #[test]
    fn all_ocr_failed_is_an_error_not_a_note_only_transcript() {
        let err = assemble(&[], 4, 0, 4).unwrap_err();
        assert_eq!(err.error, "no_pdf_text: 4 4");
    }

    #[test]
    fn skipped_and_failed_pages_with_no_text_is_a_failure_with_both_counts() {
        let err = assemble(&[], 5, 2, 3).unwrap_err();
        assert_eq!(err.error, "no_pdf_text: 5 3");
    }

    #[test]
    fn all_pages_skipped_on_free_reports_the_pro_requirement() {
        let err = assemble(&[], 3, 3, 0).unwrap_err();
        assert_eq!(err.error, "scanned_pages_need_pro");
    }

    #[test]
    fn skipped_pages_next_to_text_add_a_pro_note() {
        let out = assemble(&[(1, "text")], 3, 2, 0).unwrap();
        assert!(out.ends_with("\n\npages_skipped: 2"), "{out}");
        assert!(!out.contains("pages_failed"));
    }

    #[test]
    fn ocr_failures_next_to_text_mark_the_output_partial() {
        let out = assemble(&[(1, "text")], 4, 0, 1).unwrap();
        assert!(out.ends_with("\n\npages_failed: 1 4"), "{out}");
        assert!(!out.contains("pages_skipped"));
    }

    #[test]
    fn ocr_engine_is_loaded_once_and_reused() {
        let mut slot: Option<u32> = None;
        let mut loads = 0;
        let first = load_once(
            &mut slot,
            || {
                loads += 1;
                Ok::<u32, String>(7)
            },
            |engine| *engine + 1,
        );
        let second = load_once(
            &mut slot,
            || {
                loads += 1;
                Ok::<u32, String>(7)
            },
            |engine| *engine + 2,
        );
        assert_eq!(first, Ok(8));
        assert_eq!(second, Ok(9));
        assert_eq!(loads, 1);
    }

    #[test]
    fn failed_ocr_load_is_not_kept_and_is_retried() {
        let mut slot: Option<u32> = None;
        let failed = load_once(
            &mut slot,
            || Err::<u32, &str>("no OCR language pack"),
            |e| *e,
        );
        assert_eq!(failed, Err("no OCR language pack"));
        assert!(slot.is_none());
        let retried = load_once(&mut slot, || Ok::<u32, &str>(3), |e| *e);
        assert_eq!(retried, Ok(3));
    }
}
