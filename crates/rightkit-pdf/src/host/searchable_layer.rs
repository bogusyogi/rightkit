//! Searchable PDF for the host: the text recognised on scanned pages is written as an invisible
//! text layer over the page image, so search, selection and copy work and the page looks the same.
//!
//! Each recognised line is drawn in text render mode 3 (invisible) in Helvetica with
//! WinAnsiEncoding. The line is placed on the box the recogniser reported and stretched
//! horizontally (`Tz`) so its advance matches that box. The page image and everything else on the
//! page is left as it was: the layer is appended in its own `q ... Q` block.
//!
//! Coordinates: each line box is normalised (0..1 of the page as rendered with its own `/Rotate`,
//! origin top-left), which is the rectangle the OCR backend reports.
//!
//! A line with a character WinAnsi cannot encode is not written and is listed in
//! [`SearchableReport::lines_skipped`]: it is never dropped without a report. The result is read
//! back before it is returned: page count unchanged and the layer present on every written page.
//!
//! Uses lopdf only. Declared in `host/mod.rs` without a feature flag.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::{Deserialize, Serialize};

use crate::inspect::{deref_obj, load_pdf, object_number, resolve_inherited, standard14_width};
use crate::scan::page_box;

/// Most pages in one call.
pub const MAX_PAGES: usize = 2_000;
/// Most lines on one page.
pub const MAX_LINES_PER_PAGE: usize = 5_000;
/// Most characters in one line.
pub const MAX_LINE_CHARS: usize = 2_000;

const FONT_NAME: &str = "RkSearchHelv";
const HELVETICA: &[u8] = b"Helvetica";
/// Width used for a code the Helvetica metrics table does not hold (it covers 0x20 to 0x7E). It
/// only changes spacing inside a line, which is stretched to its box anyway.
const FALLBACK_WIDTH: f64 = 556.0;
/// Helvetica ascent plus descent, in ems (0.718 + 0.207): the height an OCR line box covers.
const LINE_EMS: f64 = 0.925;
/// Helvetica descent, in ems: where the baseline sits above the bottom of the line box.
const DESCENT_EMS: f64 = 0.207;
/// Slack allowed on a normalised coordinate, for rounding in the recogniser's output.
const RECT_SLACK: f64 = 0.01;

/// Errors of the searchable-layer host. Every one means nothing is reported as written.
#[derive(Debug, thiserror::Error)]
pub enum SearchableError {
    #[error("no recognised text to write")]
    NoText,
    #[error("too many pages ({0}); the limit is 2000")]
    TooManyPages(usize),
    #[error("page {page}: too many lines ({count}); the limit is 5000")]
    TooManyLines { page: u32, count: usize },
    #[error("page {page}: a line is longer than 2000 characters")]
    LineTooLong { page: u32 },
    #[error("page {page}: a line box is not a finite rectangle inside the page")]
    InvalidRect { page: u32 },
    #[error("page {page} is listed more than once")]
    DuplicatePage { page: u32 },
    #[error("page {0} does not exist")]
    PageOutOfRange(u32),
    #[error("page {page}: {reason}")]
    UnsupportedPage { page: u32, reason: &'static str },
    #[error("PDF could not be parsed: {0}")]
    Parse(String),
    #[error("encrypted PDF cannot get a text layer")]
    Encrypted,
    #[error("written file failed verification: {0}")]
    Verification(String),
    #[error("serialize failed: {0}")]
    Write(String),
}

impl SearchableError {
    /// Stable snake_case code.
    pub fn code(&self) -> &'static str {
        match self {
            SearchableError::NoText => "no_text",
            SearchableError::TooManyPages(_) => "too_many_pages",
            SearchableError::TooManyLines { .. } => "too_many_lines",
            SearchableError::LineTooLong { .. } => "line_too_long",
            SearchableError::InvalidRect { .. } => "invalid_rect",
            SearchableError::DuplicatePage { .. } => "duplicate_page",
            SearchableError::PageOutOfRange(_) => "page_out_of_range",
            SearchableError::UnsupportedPage { .. } => "unsupported_page",
            SearchableError::Parse(_) => "parse",
            SearchableError::Encrypted => "encrypted",
            SearchableError::Verification(_) => "verification_failed",
            SearchableError::Write(_) => "write",
        }
    }
}

/// A line box, normalised to the rendered page (0..1, origin top-left).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchableRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One recognised line.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchableLine {
    pub text: String,
    pub rect: SearchableRect,
}

/// The recognised lines of one scanned page (1-based).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchablePage {
    pub page: u32,
    pub lines: Vec<SearchableLine>,
}

/// A line that was not written, and why. `line` is its index in the page's list.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkippedLine {
    pub page: u32,
    pub line: usize,
    pub reason: &'static str,
}

/// What [`add_text_layer`] wrote.
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchableReport {
    /// Pages that received a text layer, in the order given.
    pub pages: Vec<u32>,
    pub lines_written: usize,
    pub lines_skipped: Vec<SkippedLine>,
}

#[derive(Debug)]
pub struct SearchableOutcome {
    pub bytes: Vec<u8>,
    pub report: SearchableReport,
}

/// Writes the lines as an invisible text layer on each given page and returns the new bytes.
pub fn add_text_layer(
    source: &[u8],
    pages: &[SearchablePage],
) -> Result<SearchableOutcome, SearchableError> {
    validate(pages)?;
    let mut doc = load_pdf(source).map_err(|e| SearchableError::Parse(e.to_string()))?;
    if crate::inspect::is_protected(&doc) {
        return Err(SearchableError::Encrypted);
    }
    let page_ids = doc.get_pages();
    let original_count = page_ids.len();
    let mut report = SearchableReport::default();
    let mut layers: Vec<(u32, String)> = Vec::new();

    for page in pages {
        let page_id = *page_ids
            .get(&page.page)
            .ok_or(SearchableError::PageOutOfRange(page.page))?;
        let geometry = page_geometry(&doc, page_id, page.page)?;

        let mut operators = String::new();
        let mut written = 0usize;
        for (index, line) in page.lines.iter().enumerate() {
            match line_operators(&geometry, line) {
                Ok(Some(text)) => {
                    operators.push_str(&text);
                    written += 1;
                }
                Ok(None) => {}
                Err(reason) => report.lines_skipped.push(SkippedLine {
                    page: page.page,
                    line: index,
                    reason,
                }),
            }
        }
        if written == 0 {
            continue;
        }
        ensure_font(&mut doc, page_id, page.page)?;
        append_layer(&mut doc, page_id, page.page, &operators)?;
        layers.push((page.page, layer_body(&operators)));
        report.lines_written += written;
        report.pages.push(page.page);
    }

    if report.pages.is_empty() {
        return Err(SearchableError::NoText);
    }
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|e| SearchableError::Write(e.to_string()))?;
    verify_written(&bytes, original_count, &layers)?;
    Ok(SearchableOutcome { bytes, report })
}

fn validate(pages: &[SearchablePage]) -> Result<(), SearchableError> {
    if pages.is_empty() {
        return Err(SearchableError::NoText);
    }
    if pages.len() > MAX_PAGES {
        return Err(SearchableError::TooManyPages(pages.len()));
    }
    let mut seen: HashSet<u32> = HashSet::with_capacity(pages.len());
    for page in pages {
        if page.page == 0 {
            return Err(SearchableError::PageOutOfRange(0));
        }
        if !seen.insert(page.page) {
            return Err(SearchableError::DuplicatePage { page: page.page });
        }
        if page.lines.len() > MAX_LINES_PER_PAGE {
            return Err(SearchableError::TooManyLines {
                page: page.page,
                count: page.lines.len(),
            });
        }
        for line in &page.lines {
            if line.text.chars().count() > MAX_LINE_CHARS {
                return Err(SearchableError::LineTooLong { page: page.page });
            }
            let r = line.rect;
            let finite = [r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite());
            let inside = r.x >= -RECT_SLACK
                && r.y >= -RECT_SLACK
                && r.x <= 1.0 + RECT_SLACK
                && r.y <= 1.0 + RECT_SLACK
                && r.width > 0.0
                && r.height > 0.0
                && r.width <= 1.0 + RECT_SLACK
                && r.height <= 1.0 + RECT_SLACK;
            if !finite || !inside {
                return Err(SearchableError::InvalidRect { page: page.page });
            }
        }
    }
    Ok(())
}

/// Where a page's rendered image sits: its box in user space and its rotation.
#[derive(Clone, Copy, Debug)]
struct PageGeometry {
    x0: f64,
    y0: f64,
    width: f64,
    height: f64,
    rotate: i64,
}

impl PageGeometry {
    /// Maps a point of the rendered page (u right, v down, both 0..1 from the top-left) to user
    /// space, for each of the four rotations.
    fn user_point(&self, u: f64, v: f64) -> (f64, f64) {
        let (a, b) = match self.rotate {
            90 => (v, u),
            180 => (1.0 - u, v),
            270 => (1.0 - v, 1.0 - u),
            _ => (u, 1.0 - v),
        };
        (self.x0 + a * self.width, self.y0 + b * self.height)
    }

    /// Unit vector of the rendered page's reading direction (left to right), in user space.
    fn reading_direction(&self) -> (f64, f64) {
        match self.rotate {
            90 => (0.0, 1.0),
            180 => (-1.0, 0.0),
            270 => (0.0, -1.0),
            _ => (1.0, 0.0),
        }
    }

    /// Width and height of the rendered page in points.
    fn rendered_size(&self) -> (f64, f64) {
        if self.rotate == 90 || self.rotate == 270 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

fn page_dict(doc: &Document, page_id: ObjectId, page: u32) -> Result<&Dictionary, SearchableError> {
    doc.get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .ok_or(SearchableError::UnsupportedPage {
            page,
            reason: "the page object cannot be read",
        })
}

fn page_geometry(
    doc: &Document,
    page_id: ObjectId,
    page: u32,
) -> Result<PageGeometry, SearchableError> {
    let [x0, y0, x1, y1] = page_box(doc, page_id);
    let width = x1 - x0;
    let height = y1 - y0;
    if !(width > 0.0 && height > 0.0) {
        return Err(SearchableError::UnsupportedPage {
            page,
            reason: "the page has an empty box",
        });
    }
    let dict = page_dict(doc, page_id, page)?;
    let rotate = resolve_inherited(doc, dict, b"Rotate")
        .and_then(|o| deref_obj(doc, o))
        .and_then(object_number)
        .map_or(0, |r| r.round() as i64)
        .rem_euclid(360);
    if rotate % 90 != 0 {
        return Err(SearchableError::UnsupportedPage {
            page,
            reason: "the page rotation is not a multiple of 90 degrees",
        });
    }
    Ok(PageGeometry {
        x0,
        y0,
        width,
        height,
        rotate,
    })
}

/// The operators for one line, `Ok(None)` for a line with no text, or the reason it is skipped.
fn line_operators(
    geometry: &PageGeometry,
    line: &SearchableLine,
) -> Result<Option<String>, &'static str> {
    let text = line.text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bytes = encode_win_ansi(text)
        .ok_or("the line has characters that this text layer cannot encode")?;

    let r = line.rect;
    let (rendered_w, rendered_h) = geometry.rendered_size();
    let box_width = r.width * rendered_w;
    let box_height = r.height * rendered_h;
    let font_size = box_height / LINE_EMS;
    if !(font_size.is_finite() && font_size > 0.0) {
        return Err("the line box has no height");
    }
    let natural: f64 = bytes.iter().map(|b| glyph_width(*b)).sum::<f64>() / 1000.0 * font_size;
    if !(natural.is_finite() && natural > 0.0) {
        return Err("the line has no measurable width");
    }
    let stretch = box_width / natural * 100.0;
    if !(stretch.is_finite() && stretch > 0.0) {
        return Err("the line box has no width");
    }

    let (ex, ey) = geometry.reading_direction();
    let (ux, uy) = (-ey, ex);
    let left = r.x.clamp(0.0, 1.0);
    let bottom = (r.y + r.height).clamp(0.0, 1.0);
    let (bx, by) = geometry.user_point(left, bottom);
    let descent = DESCENT_EMS * font_size;
    let (ox, oy) = (bx + ux * descent, by + uy * descent);

    Ok(Some(format!(
        "BT /{FONT_NAME} {font_size:.3} Tf 3 Tr {stretch:.3} Tz {ex:.5} {ey:.5} {ux:.5} {uy:.5} {ox:.4} {oy:.4} Tm ({}) Tj ET\n",
        escape(&bytes)
    )))
}

fn glyph_width(code: u8) -> f64 {
    standard14_width(HELVETICA, u32::from(code)).unwrap_or(FALLBACK_WIDTH)
}

/// WinAnsiEncoding bytes for the characters this layer shows. Line breaks and tabs become spaces;
/// the typographic punctuation OCR commonly returns maps to its WinAnsi code. Any other character
/// returns `None`.
fn encode_win_ansi(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let code = match ch {
            '\t' | '\n' | '\r' => b' ',
            ' '..='~' => ch as u8,
            '\u{a0}'..='\u{ff}' => ch as u8,
            '\u{20ac}' => 0x80,
            '\u{2026}' => 0x85,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201c}' => 0x93,
            '\u{201d}' => 0x94,
            '\u{2022}' => 0x95,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            _ => return None,
        };
        out.push(code);
    }
    Some(out)
}

/// A PDF string body: parentheses and backslashes escaped, every other byte outside printable
/// ASCII written as an octal escape, so the content stream stays ASCII.
fn escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(char::from(b));
            }
            0x20..=0x7E => out.push(char::from(b)),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out
}

/// Adds the Helvetica resource to the page's own `/Resources`, keeping every entry it had and any
/// inherited ones.
fn ensure_font(doc: &mut Document, page_id: ObjectId, page: u32) -> Result<(), SearchableError> {
    let inherited: Dictionary = {
        let dict = page_dict(doc, page_id, page)?;
        resolve_inherited(doc, dict, b"Resources")
            .and_then(|o| deref_obj(doc, o))
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default()
    };
    let mut fonts: Dictionary = inherited
        .get(b"Font")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default();

    let mut helvetica = Dictionary::new();
    helvetica.set("Type", Object::Name(b"Font".to_vec()));
    helvetica.set("Subtype", Object::Name(b"Type1".to_vec()));
    helvetica.set("BaseFont", Object::Name(HELVETICA.to_vec()));
    helvetica.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
    let font_id = doc.add_object(Object::Dictionary(helvetica));
    fonts.set(FONT_NAME, Object::Reference(font_id));

    let mut resources = inherited;
    resources.set("Font", Object::Dictionary(fonts));
    let dict = doc
        .get_object_mut(page_id)
        .and_then(|o| o.as_dict_mut())
        .map_err(|_| SearchableError::UnsupportedPage {
            page,
            reason: "the page object cannot be written",
        })?;
    dict.set("Resources", Object::Dictionary(resources));
    Ok(())
}

/// Appends the layer as its own content stream after the page's existing ones.
fn append_layer(
    doc: &mut Document,
    page_id: ObjectId,
    page: u32,
    operators: &str,
) -> Result<(), SearchableError> {
    let mut contents: Vec<Object> = doc
        .get_page_contents(page_id)
        .into_iter()
        .map(Object::Reference)
        .collect();
    let body = layer_body(operators);
    let layer_id = doc.add_object(Stream::new(Dictionary::new(), body.into_bytes()));
    contents.push(Object::Reference(layer_id));
    let dict = doc
        .get_object_mut(page_id)
        .and_then(|o| o.as_dict_mut())
        .map_err(|_| SearchableError::UnsupportedPage {
            page,
            reason: "the page object cannot be written",
        })?;
    dict.set("Contents", Object::Array(contents));
    Ok(())
}

/// The content stream that carries one page's layer.
fn layer_body(operators: &str) -> String {
    format!("q\n{operators}Q\n")
}

/// Reads the written bytes back: same page count, and each written page ends with its own layer.
fn verify_written(
    bytes: &[u8],
    original_count: usize,
    layers: &[(u32, String)],
) -> Result<(), SearchableError> {
    let doc = load_pdf(bytes).map_err(|e| SearchableError::Verification(e.to_string()))?;
    let page_ids = doc.get_pages();
    if page_ids.len() != original_count {
        return Err(SearchableError::Verification(
            "the page count changed".to_string(),
        ));
    }
    for (page, body) in layers {
        let page_id = page_ids.get(page).ok_or_else(|| {
            SearchableError::Verification(format!("page {page} is missing after writing"))
        })?;
        // The layer is appended last, so it is the page's final content stream.
        let last = doc
            .get_page_contents(*page_id)
            .last()
            .and_then(|id| doc.get_object(*id).ok())
            .and_then(|o| o.as_stream().ok())
            .and_then(|s| s.get_plain_content().ok());
        if last.as_deref() != Some(body.as_bytes()) {
            return Err(SearchableError::Verification(format!(
                "page {page} has no text layer after writing"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::build_one_page_pdf_bytes;

    #[test]
    fn a_page_already_using_the_font_name_still_needs_its_own_layer() {
        // The page's content uses the font name, but no layer was appended after it.
        let bytes = build_one_page_pdf_bytes(b"BT /RkSearchHelv 12 Tf 72 700 Td (Old) Tj ET");
        let body = layer_body("BT /RkSearchHelv 12.000 Tf (Hi) Tj ET\n");
        let result = verify_written(&bytes, 1, &[(1, body)]);
        assert!(
            matches!(result, Err(SearchableError::Verification(_))),
            "{result:?}"
        );
    }
}
