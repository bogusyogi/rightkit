//! Redaction for the host: typed areas from the page, applied by the engine, and a verification
//! that the caller runs on the bytes it is about to publish and on the bytes it reads back.
//!
//! The engine ([`crate::redact`]) removes glyphs, images, vector paths and annotations under each
//! area and fails closed. This module adds the boundary rules: the area list is bounded and each
//! area is validated through [`RedactMarks`]; an empty list is refused; and [`verify_saved`]
//! returns an error for any content the engine still finds under an area, so a host never reports
//! a redaction as complete on a failed check.
//!
//! Gated on the `redact` feature (declared in `host/mod.rs`).

use serde::Deserialize;

use crate::redact::{self, RedactError, RedactMark, RedactMarks, RedactOptions, RedactOutcome};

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

/// Confirms that `bytes` (a candidate before staging, or a file read back after a save) holds no
/// content under any area. Any finding is an error: the caller must not report the save as a
/// redaction.
pub fn verify_saved(bytes: &[u8], areas: &[RedactAreaInput]) -> Result<(), RedactError> {
    let marks = marks_from_areas(areas)?;
    redact::verify_redacted(bytes, &marks, &RedactOptions::default())
}
