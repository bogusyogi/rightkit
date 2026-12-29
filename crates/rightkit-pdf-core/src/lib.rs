//! The platform-neutral engine of `rightkit-pdf`. Apps depend on `rightkit-pdf`, which
//! re-exports every module here under its old path.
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
//! | `scan`    | scanned-page detection (no text layer, page-sized image)          |
//! | `forms`   | (feature `forms`) AcroForm fields, set values, appearances        |
//! | `optimize`| (feature `optimize`) unused objects, measured image downsampling  |
//! | `write`   | build a new PDF: JPEG pages, ICC profiles, page sizes (`write_to` needs `edit`) |

#[cfg(feature = "edit")]
pub mod commit;
#[cfg(feature = "edit")]
pub mod compose;
#[cfg(feature = "fonts")]
pub mod font;
#[cfg(feature = "forms")]
pub mod forms;
pub mod inspect;
#[cfg(feature = "merge")]
pub mod merge;
pub mod model;
#[cfg(feature = "optimize")]
pub mod optimize;
#[cfg(feature = "merge")]
pub mod organize;
#[cfg(feature = "edit")]
pub mod save;
pub mod scan;
#[cfg(any(test, feature = "test-fixtures"))]
#[doc(hidden)]
pub mod test_fixtures;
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
}
