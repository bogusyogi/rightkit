//! Redaction for the host: typed areas from the page, applied by the engine, and a verification
//! that the caller runs on the bytes it is about to publish and on the bytes it reads back.
//!
//! The engine ([`crate::redact`]) removes glyphs, images, vector paths and annotations under each
//! area and fails closed. This module adds the boundary rules: the area list is bounded and each
//! area is validated through [`RedactMarks`]; an empty list is refused; and
//! [`verify_saved_against`] returns an error for any content the engine still finds under an area, so a host never reports
//! a redaction as complete on a failed check.
//!
//! Both checks search for the removed text. It is as sensitive as the source, so it never goes to
//! the page: the host keeps it here, by the digest of the candidate, for the read-back.
//!
//! Gated on the `redact` feature (declared in `host/mod.rs`).

use std::sync::{Mutex, PoisonError};

use serde::Deserialize;

use crate::redact::{
    self, RedactError, RedactMark, RedactMarks, RedactOptions, RedactOutcome, RemovedText,
};

/// Most redactions whose removed text is kept for the read-back.
const REMEMBERED: usize = 16;

/// The removed text of each candidate, by its digest, oldest first.
static CHECKED: Mutex<Vec<(String, Vec<RemovedText>)>> = Mutex::new(Vec::new());

/// Keeps the removed text of the candidate `bytes`.
pub(super) fn remember(bytes: &[u8], removed_text: Vec<RemovedText>) {
    let digest = crate::model::document_sha256(bytes);
    let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    checked.retain(|(known, _)| *known != digest);
    if checked.len() >= REMEMBERED {
        checked.remove(0);
    }
    checked.push((digest, removed_text));
}

/// Drops the removed text of the candidate `bytes`: it is what the redaction was made to hide.
pub(super) fn forget(bytes: &[u8]) {
    let digest = crate::model::document_sha256(bytes);
    let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    checked.retain(|(known, _)| *known != digest);
}

/// The removed text of the candidate that `bytes` are.
pub(super) fn removed_from(bytes: &[u8]) -> Option<Vec<RemovedText>> {
    let digest = crate::model::document_sha256(bytes);
    let checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    checked
        .iter()
        .find(|(known, _)| *known == digest)
        .map(|(_, removed_text)| removed_text.clone())
}

/// Most areas accepted in one redaction.
pub const MAX_AREAS: usize = 500;

/// One marked area as the page sends it: a 1-based page and a rectangle in PDF user space (before
/// `/Rotate`, the space the page's own text positions use).
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactAreaInput {
    pub page: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Validates the areas through [`RedactMarks`] and returns them as marks. Nothing is applied here.
pub fn marks_from_areas(areas: &[RedactAreaInput]) -> Result<Vec<RedactMark>, RedactError> {
    if areas.is_empty() {
        return Err(RedactError::NoMarks);
    }
    if areas.len() > MAX_AREAS {
        return Err(RedactError::InvalidMark(format!(
            "{} areas given; the limit is 500",
            areas.len()
        )));
    }
    let mut marks = RedactMarks::new();
    for area in areas {
        let rect = crate::model::PdfRect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        };
        marks.add(area.page, rect)?;
    }
    Ok(marks.marks().to_vec())
}

/// Removes the content under every area and returns the new bytes, painted boxes included.
/// Default options: a black box over each area and the document's hidden-information entries
/// removed. The report lists what was removed.
pub fn apply(source: &[u8], areas: &[RedactAreaInput]) -> Result<RedactOutcome, RedactError> {
    let marks = marks_from_areas(areas)?;
    redact::apply_marks(source, &marks, &RedactOptions::default())
}

/// A saved file cannot be checked from the areas alone: the removed text has to be looked for.
/// Always [`RedactError::NeedsRemovedText`].
///
/// ```
/// use rightkit_pdf::{host::redact_apply::verify_saved, redact::RedactError};
/// assert!(matches!(verify_saved(b"", &[]), Err(RedactError::NeedsRemovedText)));
/// ```
#[deprecated(note = "needs the removed text: use verify_saved_against")]
pub fn verify_saved(_bytes: &[u8], _areas: &[RedactAreaInput]) -> Result<(), RedactError> {
    Err(RedactError::NeedsRemovedText)
}

/// Confirms that `bytes` (a candidate before staging, or a file read back after a save) holds no
/// content under any area and nowhere the `removed_text` of the redaction that made it. Any finding
/// is an error: the caller must not report the save as a redaction.
pub fn verify_saved_against(
    bytes: &[u8],
    areas: &[RedactAreaInput],
    removed_text: &[RemovedText],
) -> Result<(), RedactError> {
    let marks = marks_from_areas(areas)?;
    redact::verify_redacted_against(bytes, &marks, &RedactOptions::default(), removed_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::build_one_page_pdf;
    use lopdf::{dictionary, Object};

    #[test]
    fn a_saved_file_is_searched_for_the_removed_text() {
        let mut source = Vec::new();
        build_one_page_pdf(b"BT /F1 12 Tf 72 700 Td (Project Falcon) Tj ET")
            .save_to(&mut source)
            .unwrap();
        let areas = [RedactAreaInput {
            page: 1,
            x: 60.0,
            y: 690.0,
            width: 200.0,
            height: 30.0,
        }];
        let outcome = apply(&source, &areas).unwrap();
        verify_saved_against(&outcome.bytes, &areas, &outcome.removed_text).unwrap();

        // The same file with the text in a note away from every area.
        let mut doc = crate::inspect::load_pdf(&outcome.bytes).unwrap();
        let rect: Vec<Object> = [400, 400, 450, 420].map(Object::Integer).into();
        let note = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => rect,
            "Contents" => Object::string_literal("Falcon"),
        });
        let page = *doc.get_pages().get(&1).unwrap();
        let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        page.set("Annots", vec![Object::Reference(note)]);
        let mut changed = Vec::new();
        doc.save_to(&mut changed).unwrap();
        assert!(verify_saved_against(&changed, &areas, &outcome.removed_text).is_err());

        assert!(removed_from(&changed).is_none());
        remember(&outcome.bytes, outcome.removed_text.clone());
        assert_eq!(removed_from(&outcome.bytes), Some(outcome.removed_text));
    }
}
