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

#[cfg(feature = "edit")]
pub mod commit;
#[cfg(feature = "edit")]
pub mod compose;
#[cfg(feature = "extract")]
pub mod extract;
#[cfg(feature = "fonts")]
pub mod font;
#[cfg(feature = "forms")]
pub mod forms;
#[cfg(feature = "host")]
pub mod host;
pub mod inspect;
#[cfg(feature = "merge")]
pub mod merge;
pub mod model;
#[cfg(feature = "optimize")]
pub mod optimize;
#[cfg(feature = "merge")]
pub mod organize;
#[cfg(feature = "raster")]
pub mod raster;
#[cfg(feature = "redact")]
pub mod redact;
#[cfg(feature = "edit")]
pub mod save;
pub mod scan;
#[cfg(test)]
mod test_fixtures;
pub mod write;

/// A file with only an owner password opens without one, and every entry that would read it out or
/// write it again must still refuse it.
#[cfg(test)]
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

    #[test]
    fn the_page_graph_refuses_it() {
        let refused = crate::inspect::page_graph_from_bytes(&owner_protected(), 1).err();
        assert!(
            matches!(refused, Some(crate::model::PdfEditError::EncryptedDocument)),
            "{refused:?}"
        );
    }

    #[test]
    fn scan_classification_refuses_it() {
        use crate::scan::{classify_page, scanned_pages, RasterError};
        let bytes = owner_protected();
        assert!(matches!(scanned_pages(&bytes), Err(RasterError::Encrypted)));
        assert!(matches!(
            classify_page(&bytes, 1),
            Err(RasterError::Encrypted)
        ));
    }

    #[cfg(feature = "edit")]
    #[test]
    fn editing_refuses_it() {
        let fonts = crate::font::FontCatalog::discover();
        let refused =
            crate::compose::compose_candidate_on_base("", &owner_protected(), &[], &fonts).err();
        assert!(
            matches!(refused, Some(crate::model::PdfEditError::EncryptedDocument)),
            "{refused:?}"
        );
    }

    #[cfg(feature = "merge")]
    #[test]
    fn merging_refuses_it() {
        use crate::merge::{merge_pdfs, MergeError};
        let bytes = owner_protected();
        assert!(matches!(
            merge_pdfs(&[bytes.as_slice()]),
            Err(MergeError::Encrypted(0))
        ));
    }

    #[cfg(feature = "forms")]
    #[test]
    fn forms_refuse_it() {
        use crate::forms::{list_fields, FormError};
        assert!(matches!(
            list_fields(&owner_protected()),
            Err(FormError::Encrypted)
        ));
    }

    #[cfg(feature = "optimize")]
    #[test]
    fn optimising_refuses_it() {
        use crate::optimize::{optimize, OptimizeError, OptimizeOptions};
        let refused = optimize(&owner_protected(), &OptimizeOptions::default());
        assert!(matches!(refused, Err(OptimizeError::Encrypted)));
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
