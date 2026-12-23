//! Extracted from `extraction.rs` (audit decomposition). Behavior-preserving
//! code-motion; `use super::*` re-imports the crate-level deps and sibling items.
use super::*;

/// Open the PDF once, run `f` against the document, then close it. The
/// PdfDocument borrows the Pdfium bindings, so callers can't hold the document
/// past this scope — which is also what keeps page rendering lazy.
pub(crate) fn with_pdf_document<T>(
    path: &Path,
    f: impl FnOnce(&pdfium_render::prelude::PdfDocument<'_>) -> T,
) -> Result<T, String> {
    let pdfium = bind_pdfium()?;
    let doc = pdfium
        .load_pdf_from_file(path, None)
        .map_err(|e| format!("open pdf: {e}"))?;
    Ok(f(&doc))
}

/// Render one page of an already-open document. The per-page extraction
/// pipeline calls this only for image-only pages, so mixed PDFs never
/// buffer a bitmap for every page upfront.
pub(crate) fn render_pdf_page_bitmap(
    page: &pdfium_render::prelude::PdfPage<'_>,
    index: usize,
) -> Result<image::RgbImage, String> {
    let bitmap = page
        .render_with_config(
            &pdfium_render::prelude::PdfRenderConfig::new()
                .set_target_width(2000)
                .set_maximum_height(3000),
        )
        .map_err(|e| format!("render pdf page {index}: {e}"))?;
    let raw = bitmap.as_raw_bytes();
    let w = bitmap.width() as u32;
    let h = bitmap.height() as u32;
    let rgb: Vec<u8> = raw
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[2], px[1], px[0]])
        .collect();
    image::RgbImage::from_raw(w, h, rgb)
        .ok_or_else(|| format!("pdf page {index}: image buffer mismatch"))
}

pub(crate) fn bind_pdfium() -> Result<pdfium_render::prelude::Pdfium, String> {
    use pdfium_render::prelude::Pdfium;

    let mut errors = Vec::new();
    for path in pdfium_candidates() {
        if !path.exists() {
            continue;
        }
        if !library_path_in_install_bundle(&path) {
            errors.push(format!("{}: outside the installed bundle", path.display()));
            continue;
        }
        match Pdfium::bind_to_library(&path) {
            Ok(bindings) => return Ok(Pdfium::new(bindings)),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    // Installed builds never fall back to a system-wide PDFium search.
    errors.push("system library: system lookup is disabled in installed builds".to_string());
    Err(crate::text()
        .documents
        .pdfium_not_found
        .replace("{library}", pdfium_library_name())
        .replace("{tried}", &errors.join("; ")))
}

/// Installed builds load native libraries only from inside their own bundle:
/// the `.app` `Contents` directory on macOS (exe at `Contents/MacOS/<bin>`),
/// else the install directory beside the executable. The path is canonicalised
/// (symlinks resolved) first; a missing or outside path is refused.
pub(crate) fn library_path_in_install_bundle(path: &Path) -> bool {
    let Ok(exe) = std::env::current_exe().and_then(|exe| exe.canonicalize()) else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let in_macos_dir = dir.file_name().and_then(|n| n.to_str()) == Some("MacOS");
    let root = match dir.parent() {
        Some(contents)
            if in_macos_dir
                && contents.file_name().and_then(|n| n.to_str()) == Some("Contents") =>
        {
            contents
        }
        _ => dir,
    };
    path.canonicalize()
        .is_ok_and(|resolved| resolved.starts_with(root))
}

pub use rightkit_ingest_protocol::pdfium_library_name;

pub(crate) fn pdfium_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = crate::runtime::bundled_pdfium() {
        candidates.push(path);
    }
    candidates.push(app_data_root().join("runtime").join(pdfium_library_name()));
    candidates
}
