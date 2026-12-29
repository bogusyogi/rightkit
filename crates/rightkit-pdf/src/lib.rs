//! RightKit PDF engine: the pure, Tauri-free half of the PDF edit pipeline, extracted from
//! ViewRight's `crates/pdf` (the most mature donor), plus ScrapeRight text extraction and Legion
//! page merge as opt-in features.
//!
//! Every function takes bytes, paths, or in-memory `lopdf::Document`s and returns typed values.
//! Path authorization (the host's file broker) stays in the app; [`commit`] provides the atomic
//! disk write (through `rightkit-fs`) once the host has authorized a target.
//!
//! | module    | responsibility                                                    |
//! |-----------|-------------------------------------------------------------------|
//! | `model`   | wire types: commands, islands, locators, typed `PdfEditError`     |
//! | `inspect` | page graph walk: text islands with quads, fonts, source locators  |
//! | `inspect::text` | bounded plain text per page, forms included, no pdf-extract |
//! | `font`    | bundled + system font catalog, subsetting, ToUnicode              |
//! | `compose` | sparse-write composition of edit commands onto fresh bytes        |
//! | `save`    | candidate verification, single-use save tokens, commit resolution |
//! | `commit`  | (feature `edit`) lock, recheck and rightkit-fs replace of a token |
//! | `merge`   | (feature `merge`) merge PDFs, select/reorder pages                |
//! | `organize`| (feature `merge`) delete, reorder, rotate, insert pages; keeps outline and labels |
//! | `extract` | (feature `extract`) text extraction, whole-document and per page  |
//! | `scan`    | scanned-page detection (no text layer, page-sized image)          |
//! | `raster`  | (feature `raster`) render scanned pages to gray/RGBA/PNG for OCR  |
//! | `redact`  | (feature `redact`) remove content under marks, fail closed        |
//! | `forms`   | (feature `forms`) AcroForm fields, set values, appearances        |
//! | `optimize`| (feature `optimize`) unused objects, measured image downsampling  |
//! | `write`   | build a new PDF: JPEG pages, ICC profiles, page sizes (`write_to` needs `edit`) |

#[cfg(feature = "extract")]
pub mod extract;
#[cfg(feature = "host")]
pub mod host;
#[cfg(feature = "raster")]
pub mod raster;
#[cfg(feature = "redact")]
pub mod redact;
#[cfg(test)]
#[allow(dead_code)] // the core crate's fixtures; this crate uses some of them
#[path = "../../rightkit-pdf-core/tests/support/fixtures.rs"]
mod test_fixtures;

// The platform-neutral engine lives in `rightkit-pdf-core`; every path keeps its old name here.
#[cfg(feature = "edit")]
pub use rightkit_pdf_core::{commit, compose, save};
#[cfg(feature = "fonts")]
pub use rightkit_pdf_core::font;
#[cfg(feature = "forms")]
pub use rightkit_pdf_core::forms;
pub use rightkit_pdf_core::{inspect, model, scan, write};
#[cfg(feature = "merge")]
pub use rightkit_pdf_core::{merge, organize};
#[cfg(feature = "optimize")]
pub use rightkit_pdf_core::optimize;

/// A file with only an owner password opens without one, and every entry that would read it out or
/// write it again must still refuse it.
#[cfg(all(test, any(feature = "raster", feature = "redact", feature = "host")))]
mod owner_password_tests {
    use crate::test_fixtures::{custom_page_pdf, helvetica_font};
    use lopdf::{EncryptionState, EncryptionVersion, Object, Permissions};

    fn owner_protected() -> Vec<u8> {
        let mut doc = custom_page_pdf(
            |doc| vec![("F1", helvetica_font(doc))],
            &[b"BT /F1 12 Tf 72 700 Td (Kept) Tj ET"],
            false,
        );
        let id = Object::string_literal("0123456789abcdef");
        doc.trailer.set("ID", vec![id.clone(), id]);
        let state = EncryptionState::try_from(EncryptionVersion::V2 {
            document: &doc,
            owner_password: "owner",
            user_password: "",
            key_length: 128,
            permissions: Permissions::all(),
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }


    #[cfg(feature = "raster")]
    #[test]
    fn rasterizing_refuses_it() {
        use crate::raster::{rasterize_scanned_pages, RasterOptions};
        let refused = rasterize_scanned_pages(&owner_protected(), &RasterOptions::default());
        assert!(matches!(refused, Err(crate::scan::RasterError::Encrypted)));
    }

    #[cfg(feature = "redact")]
    #[test]
    fn redaction_refuses_it() {
        use crate::redact::{apply_marks, RedactError, RedactMark, RedactOptions};
        let mark = RedactMark {
            id: 1,
            page: 1,
            rect: crate::model::PdfRect {
                x: 60.0,
                y: 690.0,
                width: 100.0,
                height: 20.0,
            },
        };
        let refused = apply_marks(&owner_protected(), &[mark], &RedactOptions::default());
        assert!(matches!(refused, Err(RedactError::Encrypted)));
    }

    #[cfg(feature = "host")]
    #[test]
    fn a_searchable_layer_refuses_it() {
        use crate::host::searchable_layer::{add_text_layer, SearchableError, SearchablePage};
        let page = SearchablePage {
            page: 1,
            lines: Vec::new(),
        };
        let refused = add_text_layer(&owner_protected(), &[page]);
        assert!(matches!(refused, Err(SearchableError::Encrypted)));
    }
}
