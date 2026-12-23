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
        return Err(ExtractionError::other(
            "sidecar PDF extraction requires an output directory",
        ));
    }
    let path = Path::new(&job.input);
    if !path.exists() {
        return Err(ExtractionError::other(format!(
            "file not found: {}",
            job.input
        )));
    }

    emit(
        sink,
        &job.id,
        Stage::Transcribing,
        40,
        Some("extracting pdf text"),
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
    let text = with_pdf_document(path, |doc| {
        extract_pdf_document_text(doc, sink, &job.id, entitlements, cancel_token)
    })
    .map_err(|bind_err| {
        ExtractionError::other(format!(
            "pdf extract failed: PDFium unavailable: {bind_err}"
        ))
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
        Some("saving"),
        EmitOpts::default(),
    );
    write_text_outputs(Path::new(&settings.output_dir), job, None, &text)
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
            parts.push(format!("[page {}]\n{}", i + 1, text_layer));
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
            Some(format!("ocr page {} of {}", i + 1, page_count).as_str()),
            EmitOpts::default(),
        );
        let img = render_pdf_page_bitmap(&page, i as usize + 1).map_err(ExtractionError::other)?;
        match with_ocr_engine(|engine| engine.run(&img))? {
            Ok(text) => {
                let text = text.trim();
                if !text.is_empty() {
                    parts.push(format!("[page {}]\n{}", i + 1, text));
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
            return Err(ExtractionError::other(format!(
                "Scanned-PDF OCR needs {} Pro. Text-layer PDFs work on Free.",
                rightkit_ingest_protocol::host::host().product
            )));
        }
        return Err(ExtractionError::other(format!(
            "no text extracted from pdf ({page_count} page(s), {ocr_failures} OCR failure(s))"
        )));
    }
    if skipped_ocr_pages > 0 {
        parts.push(format!(
            "[note] {skipped_ocr_pages} scanned page(s) skipped — OCR needs {} Pro.",
            rightkit_ingest_protocol::host::host().product
        ));
    }
    if ocr_failures > 0 {
        parts.push(format!(
            "[note] OCR failed on {ocr_failures} of {page_count} page(s); output is partial."
        ));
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
        return Err(ExtractionError::other(
            "sidecar image OCR requires an output directory",
        ));
    }
    let path = Path::new(&job.input);
    if !path.exists() {
        return Err(ExtractionError::other(format!(
            "file not found: {}",
            job.input
        )));
    }

    emit(
        sink,
        &job.id,
        Stage::Transcribing,
        40,
        Some("reading image (ocr)"),
        EmitOpts::default(),
    );
    let img = image::open(path)
        .map(|image| image.into_rgb8())
        .map_err(|e| ExtractionError::other(format!("open image: {e}")))?;
    let text = with_ocr_engine(|engine| engine.run(&img))?.map_err(ExtractionError::other)?;
    if cancel_token.load(Ordering::SeqCst) {
        return Err(ExtractionError::cancelled());
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(ExtractionError::other("no text found in image"));
    }

    emit(
        sink,
        &job.id,
        Stage::Writing,
        90,
        Some("saving"),
        EmitOpts::default(),
    );
    write_text_outputs(Path::new(&settings.output_dir), job, None, text)
}
