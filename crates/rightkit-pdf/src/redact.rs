//! Redaction: remove content under marked areas, fail closed (feature `redact`).
//!
//! A mark is a page and a rectangle in PDF user space (the space islands and quads report, before
//! `/Rotate`). [`apply_marks`] takes the source bytes and returns new bytes in which the marked
//! content no longer exists in the file. It does not draw a box over it: the box is painted last,
//! after the content has been removed and checked, and is only a visual.
//!
//! Design reference: pdfcraft `crates/redact` (MIT OR Apache-2.0; no code is copied): glyphs are
//! cut from `Tj`/`TJ` and the text after them does not move. This is a new implementation on this
//! crate's page walker, not a port of its code.
//!
//! # What is guaranteed
//!
//! When [`apply_marks`] returns `Ok`, for every marked page, in the returned bytes:
//!
//! 1. **Text.** No glyph whose bounding quad overlaps a mark (any overlap of non-zero area) is
//!    shown by any `Tj`, `TJ`, `'` or `"` operator of the page's content streams. The bytes of those
//!    glyphs are gone from the stream, so text extraction (`extract`, the island walker, any
//!    other reader of the content stream) cannot return them. The check is a second walk of the
//!    written document, with the marks shrunk by 0.05 pt so rounding of the replacement numbers
//!    cannot fail it. **A removed run is one position move**: between two things still shown there
//!    is one `TJ` number, or one `Tm` where the run crossed a line move, and no other operator of
//!    its own. State changes made between two shown things collapse to their final value, a
//!    setting, `q`, text object or marked-content group that only removed content used is not
//!    written, and where nothing shown depends on the move there is none.
//!    **Fonts.** A font that drew a removed glyph holds no character-map entry, width, glyph name or
//!    glyph outline for a code no longer shown anywhere in the file, and its codes are numbered from
//!    the redacted document alone. An embedded simple TrueType or CFF font that needs new codes is
//!    written again as Type0/`Identity-H`. Where that cannot be done the redaction is refused
//!    (`UnsupportedFont`: embedded Type1, Type 3, Type0 encodings other than `Identity-H`, a code
//!    whose glyph cannot be found). Resources a marked page no longer uses leave its lists.
//! 2. **Images.** Pixels outside every mark are shown content. A JPEG (gray or RGB, 8 bit) under a
//!    mark is painted over, its masks too, and stored losslessly; the marked place gets its own
//!    copy. A CMYK JPEG, JPEG 2000, fax or JBIG2 image under a mark refuses the redaction
//!    (`UnsupportedImage`). Any other image under a mark is removed **whole**. A codec image clear
//!    of every mark keeps its data without what is not picture. An image no longer drawn leaves
//!    every resource list that does not draw it, and with that the file, unless something still
//!    uses it ([`RedactReport::objects_kept`] counts those). The same goes for a form XObject
//!    removed whole and what it drew, for a form that nothing draws, and for any image or pattern
//!    that a marked page lists and nothing draws or paints with.
//! 3. **Vector paths.** A path-painting operator (`S s f F f* B B* b b*`) whose path bounds
//!    (widened by half the line width for strokes) overlap a mark is removed together with its
//!    path construction. Bounds are of the control points, so they are never smaller than the path.
//!    **Clips.** A clip is written only when something shown is drawn inside it. A clip made under
//!    a mark (a rectangle wholly inside one, any other path that reaches into one, a text clip that
//!    lost a glyph) that content still uses refuses the page (`ClipInUse`).
//! 4. **Annotations** (links, notes, widgets, stamps) whose `/Rect` overlaps a mark are removed
//!    from the file, a note with its popup. A mark on any widget of a form field clears the field on
//!    every widget it has, on its parent too when the value sits there: values, rich values, chosen
//!    options, captions, appearances, and names or tooltips that repeat what was removed. A field
//!    goes with its last widget on a page, and the form's `/XFA` copy goes with it. A field elsewhere
//!    that still shows removed text refuses the redaction by name (`FieldRepeats`). The values, and
//!    what removed annotations said, count as removed text. An annotation under a mark that no page
//!    lists is removed too.
//! 5. **Hidden text.** `/ActualText`, `/Alt` and `/E` entries are removed from the
//!    marked-content property lists (`BDC`), inline or named, of every marked page, because
//!    extractors read them in
//!    place of the glyphs. What a page holds but does not show counts as page content: content and
//!    annotations of layers that are off are removed from every page, and each annotation keeps only
//!    the appearance it shows. A form, pattern or appearance with content of an off layer refuses
//!    the redaction (`HiddenContent`).
//! 6. **Full rewrite.** The result is written whole from the loaded objects. Earlier revisions of
//!    an incrementally saved file are not carried, replaced content streams are not kept, and
//!    unreferenced objects (removed images, old page content) are pruned. Every stream is stored as
//!    the encoding of what it decodes to; image codec data is stored without what is not picture
//!    (JPEG application segments but JFIF without thumbnail, ICC and Adobe; comments; bytes after
//!    the end; extra JPEG 2000 boxes and codestream comments; JBIG2 extension segments; fax data
//!    stays as it is). A stream that cannot be read so refuses the redaction, naming the page and
//!    object (`UnreadableStream`): an indirect or unknown filter or parameter, an external file, a
//!    filtered inline image, malformed codec data. Signatures of the source are invalid in the
//!    result ([`RedactReport::signatures_invalidated`]).
//! 7. **Thumbnails.** The `/Thumb` of a marked page is removed: it shows the redacted pixels.
//! 8. With `sanitize` (default on) the file holds what showing its pages needs: the catalog keeps
//!    `/Pages`, `/AcroForm` (without `/XFA`), `/OCProperties` (layer names blanked),
//!    `/OutputIntents`, `/Lang` and `/ViewerPreferences`; pages keep their boxes, resources, content, group and annotations.
//!    Bookmarks, named destinations, article threads, page labels, the structure tree,
//!    attachments and file or media annotations, XMP and private data on any object, thumbnails,
//!    `/Info`, scripts and every action but going somewhere are gone. A link that used a named
//!    destination is given the destination itself.
//! 9. **The removed text.** No string or stream of the file holds the text of the removed glyphs
//!    (a run of 3 or more letters and digits without regard to case and spacing, or a word of 4 or
//!    more of it), except as text a page shows outside every mark. Where one does, nothing is
//!    returned. Annotation appearances are read through their fonts. A shorter piece is looked for
//!    as whole words in appearances and in displayed strings (`/Contents`, field values and the
//!    like), never in binary data. Binary data (images, font programs, colour profiles, CMaps) is
//!    searched for runs of 6 or more, with their case.
//!
//! # What is refused (fail closed)
//!
//! Anything the walker cannot place or cannot cut is an error and nothing is returned:
//! text it cannot position (`UnlocatableText`: no resolvable font, singular matrix, a code without
//! a width), a glyph whose advance cannot be written as a `TJ` number, a content stream that does
//! not parse strictly, a content stream shared by two pages, a form XObject or shading that
//! overlaps a mark (unless [`RedactOptions::remove_unsupported`], which removes the `Do` or `sh`
//! operator whole), an inline image that overlaps a mark, an encrypted document, a removed image that
//! content which cannot be read may still use, and a result whose second walk still finds content
//! under a mark, a thumbnail of a marked page, an annotation under a mark that no page lists, or an
//! image, form or pattern that a marked page lists and nothing uses.
//!
//! # What is not covered
//!
//! - Text, images or paths drawn **inside a form XObject** are not read: a form that overlaps a mark
//!   is refused or removed whole, never edited. A form that does not overlap is left alone.
//! - A **soft mask's group** is treated the same way, at the place where the mask is set: one that
//!   reaches a mark refuses the page. Masks set inside tiling patterns are not placed; what their
//!   groups write is searched for removed text all the same.
//! - **The total width of a removed run** shows, as the gap it leaves or the number that keeps the
//!   following text in place.
//! - **Everything outside the marks** stays, with what it says; so do annotations outside every
//!   mark (refused when they repeat the removed text).
//! - Fonts that drew no removed glyph are not touched.
//! - A tiling pattern a removed path was painted with, when something else still paints with it.
//! - With `sanitize` off: `/Properties` lists, the form's `/XFA` copy when no widget is marked.
//! - An entry that a marked page lists, no readable content uses, and content that cannot be read
//!   may use: it stays, and [`verify_redacted_against`] does not refuse it.
//! - Pixels of an image outside every mark are untouched, as is a page's `/Rotate`. A picture
//!   placed at a slant is painted over the box around the mark, which is more than the mark.
//! - The removed text where it is written as glyph codes (a font without a Unicode map), right to
//!   left, in a picture, in a comment of readable content, in a dictionary key or a name that is
//!   not a destination, or as text shown by a form that a page draws.
//! - [`verify_redacted_against`] knows the removed text only from its `removed_text` argument.
//! - Sub-glyph precision: a glyph is removed when its bounding quad overlaps, not when its ink does.
//!   Marks are not placed for the user: the caller picks the rectangle (for example from island
//!   quads).
//!
//! The next save must be this output: callers stage the returned bytes through the ordinary save
//! path (`save::stage_prepared_save` with no expected-text checks).

#[cfg(test)]
mod bar;
mod fields;
mod fonts;
mod hidden;
mod images;
mod leftover;
mod rebuild;
mod runs;
mod simple;
mod stored;

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use serde::{Deserialize, Serialize};

use crate::inspect::{
    deref_obj, load_pdf, object_number, page_content_stream_ids, resolve_inherited,
    walk_page_graph, ContentBudget, MAX_INHERIT_DEPTH, MAX_PAGE_CONTENT_BYTES,
};
use crate::model::{Matrix, PdfEditError, PdfRect};

/// Errors of redaction. Every one means nothing was produced. Each message about a document names
/// the page, the reason and what the person can do.
#[derive(Debug, thiserror::Error)]
pub enum RedactError {
    #[error("no marks to apply. Mark an area first.")]
    NoMarks,
    #[error("invalid mark: {0}. Draw the area again.")]
    InvalidMark(String),
    #[error("PDF could not be parsed: {0}. Print the document to PDF and redact that copy.")]
    Parse(String),
    #[error("the PDF is encrypted, so no page can be redacted. Save a copy without a password and redact that.")]
    Encrypted,
    #[error("page {0} does not exist. Remove that mark.")]
    PageOutOfRange(u32),
    #[error("page {page}: content is malformed or could not be read strictly. Print the document to PDF and redact that copy.")]
    MalformedContent { page: u32 },
    #[error("page {page}: a content stream is shared with another page. Print the document to PDF and redact that copy.")]
    SharedContentStream { page: u32 },
    #[error("page {page}: text that cannot be positioned (font or matrix unresolved). Print the document to PDF and redact that copy.")]
    UnlocatableText { page: u32 },
    #[error("page {page}: a letter under a mark cannot be removed without moving the text after it. Print the document to PDF and redact that copy.")]
    CannotKeepPosition { page: u32 },
    #[error("page {page}: {kind} overlaps a mark and cannot be cut. Move the mark off it, or print the document to PDF and redact that copy.")]
    UnsupportedContent { page: u32, kind: &'static str },
    #[error("page {page}: a mark covers a {kind}, which cannot be blacked out. Move the mark off the picture, or print the document to PDF and redact that copy.")]
    UnsupportedImage { page: u32, kind: &'static str },
    #[error("page {page}: the marks cover more or larger pictures than one redaction reads; those of {pages} pages fit before this one. Mark at most that many pages with pictures at a time (on a single page, smaller areas), then redact the saved copy for the rest.")]
    ImageBudget {
        page: u32,
        /// Pages with pictures under marks that were taken on before this one.
        pages: usize,
    },
    #[error("page {page}: the copy could not be confirmed clean ({what}). Do not share it as redacted; print the document to PDF and redact that copy.")]
    VerificationFailed { page: u32, what: &'static str },
    #[error("page {page}: the text written in the font \"{font}\" cannot be read, so the copy cannot be confirmed clean. Print the document to PDF and redact that copy.")]
    UnreadableFont { page: u32, font: String },
    #[error("page {page}: the form field \"{field}\" still shows text you removed. Mark that field too, then redact again.")]
    FieldRepeats { page: u32, field: String },
    #[error("this check needs the removed text, so it cannot be made from the marks alone. Redact the original again.")]
    NeedsRemovedText,
    #[error("serialize failed: {0}. No copy was made; try again.")]
    Write(String),
    #[error("page {page}: object {id} {generation} R holds data that cannot be read and checked. Print the document to PDF and redact that copy.")]
    UnreadableStream { page: u32, id: u32, generation: u16 },
    #[error("page {page}: the marked letters cannot be taken out of this {kind} (object {id} {generation} R). Print the document to PDF and redact that copy.")]
    UnsupportedFont {
        page: u32,
        id: u32,
        generation: u16,
        kind: &'static str,
    },
    #[error("page {page}: a shape under a mark also clips content that stays. Move the mark, or print the document to PDF and redact that copy.")]
    ClipInUse { page: u32 },
    #[error("page {page}: content of a layer that is off cannot be removed (object {id} {generation} R). Print the document to PDF and redact that copy.")]
    HiddenContent { page: u32, id: u32, generation: u16 },
}

impl RedactError {
    /// Stable snake_case code.
    pub fn code(&self) -> &'static str {
        match self {
            RedactError::NoMarks => "no_marks",
            RedactError::InvalidMark(_) => "invalid_mark",
            RedactError::Parse(_) => "parse",
            RedactError::Encrypted => "encrypted",
            RedactError::PageOutOfRange(_) => "page_out_of_range",
            RedactError::MalformedContent { .. } => "malformed_content",
            RedactError::SharedContentStream { .. } => "shared_content_stream",
            RedactError::UnlocatableText { .. } => "unlocatable_text",
            RedactError::CannotKeepPosition { .. } => "cannot_keep_position",
            RedactError::UnsupportedContent { .. } => "unsupported_content",
            RedactError::UnsupportedImage { .. } => "unsupported_image",
            RedactError::ImageBudget { .. } => "image_budget",
            RedactError::VerificationFailed { .. } => "verification_failed",
            RedactError::FieldRepeats { .. } => "field_repeats",
            RedactError::NeedsRemovedText => "needs_removed_text",
            RedactError::Write(_) => "write",
            RedactError::UnreadableStream { .. } => "unreadable_stream",
            RedactError::UnsupportedFont { .. } => "unsupported_font",
            RedactError::UnreadableFont { .. } => "unreadable_font",
            RedactError::ClipInUse { .. } => "clip_in_use",
            RedactError::HiddenContent { .. } => "hidden_content",
        }
    }

    /// Gives an error that names only an object the page that leads to it, or the first marked page.
    fn located(mut self, source: &[u8], marks: &[RedactMark]) -> Self {
        if let RedactError::UnreadableStream {
            page,
            id,
            generation,
        }
        | RedactError::UnsupportedFont {
            page,
            id,
            generation,
            ..
        }
        | RedactError::HiddenContent {
            page,
            id,
            generation,
        } = &mut self
        {
            let target = (*id, *generation);
            let found = load_pdf(source)
                .ok()
                .and_then(|doc| page_using(&doc, target));
            *page = found.unwrap_or_else(|| marks.iter().map(|mark| mark.page).min().unwrap_or(1));
        }
        self
    }
}

/// The first page from which `target` is reached.
fn page_using(doc: &Document, target: ObjectId) -> Option<u32> {
    fn follow(object: &Object, out: &mut Vec<ObjectId>) {
        let dict = match object {
            Object::Reference(id) => return out.push(*id),
            Object::Array(items) => return items.iter().for_each(|item| follow(item, out)),
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => return,
        };
        for (key, value) in dict.iter() {
            if !matches!(key.as_slice(), b"Parent" | b"P") {
                follow(value, out);
            }
        }
    }
    let pages = doc.get_pages();
    let mut seen: HashSet<ObjectId> = pages.values().copied().collect();
    for (number, page_id) in pages {
        let mut queue = vec![page_id];
        while let Some(id) = queue.pop() {
            if id == target {
                return Some(number);
            }
            let Ok(object) = doc.get_object(id) else {
                continue;
            };
            let mut next = Vec::new();
            follow(object, &mut next);
            queue.extend(next.into_iter().filter(|id| seen.insert(*id)));
        }
    }
    None
}

fn unreadable(id: ObjectId) -> RedactError {
    RedactError::UnreadableStream {
        page: 0,
        id: id.0,
        generation: id.1,
    }
}

/// One marked area: page (1-based) and rectangle in PDF user space.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RedactMark {
    pub id: u64,
    pub page: u32,
    pub rect: PdfRect,
}

fn validate_rect(rect: &PdfRect) -> Result<(), RedactError> {
    let finite = [rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|v| v.is_finite() && v.abs() < 1e7);
    if !finite || rect.width <= 0.0 || rect.height <= 0.0 {
        return Err(RedactError::InvalidMark(
            "a mark needs a finite rectangle with positive width and height".to_string(),
        ));
    }
    Ok(())
}

/// The marks a host holds before applying them. Plain data: a host may keep its own list and pass
/// [`RedactMark`] values straight to [`apply_marks`].
#[derive(Clone, Debug, Default)]
pub struct RedactMarks {
    marks: Vec<RedactMark>,
    next_id: u64,
}

impl RedactMarks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a mark and returns its id.
    pub fn add(&mut self, page: u32, rect: PdfRect) -> Result<u64, RedactError> {
        if page == 0 {
            return Err(RedactError::InvalidMark("pages are 1-based".to_string()));
        }
        validate_rect(&rect)?;
        self.next_id += 1;
        self.marks.push(RedactMark {
            id: self.next_id,
            page,
            rect,
        });
        Ok(self.next_id)
    }

    /// Removes one mark; false when no mark has that id.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.marks.len();
        self.marks.retain(|mark| mark.id != id);
        self.marks.len() != before
    }

    /// Removes every mark of `page`; returns how many.
    pub fn clear_page(&mut self, page: u32) -> usize {
        let before = self.marks.len();
        self.marks.retain(|mark| mark.page != page);
        before - self.marks.len()
    }

    /// Removes every mark.
    pub fn clear(&mut self) {
        self.marks.clear();
    }

    pub fn marks(&self) -> &[RedactMark] {
        &self.marks
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }
}

/// How [`apply_marks`] behaves.
#[derive(Clone, Debug)]
pub struct RedactOptions {
    /// Colour (RGB, 0..=1) of the box painted over each mark after the content is removed.
    /// `None` paints nothing; the area is then blank (and path checks include every path).
    pub fill: Option<[f64; 3]>,
    /// Remove a form XObject `Do` or a shading `sh` that overlaps a mark whole instead of refusing.
    /// Off by default: it can remove content far outside the mark.
    pub remove_unsupported: bool,
    /// Remove hidden-information entries (see the module documentation). On by default.
    pub sanitize: bool,
}

impl Default for RedactOptions {
    fn default() -> Self {
        RedactOptions {
            fill: Some([0.0, 0.0, 0.0]),
            remove_unsupported: false,
            sanitize: true,
        }
    }
}

/// Text cut from under a mark, with the mark's page. `Debug` does not print the text.
#[derive(Clone, PartialEq, Eq)]
pub struct RemovedText {
    pub page: u32,
    pub text: String,
}

impl std::fmt::Debug for RemovedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RemovedText(page {})", self.page)
    }
}

/// What [`apply_marks`] did.
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedactReport {
    pub pages: Vec<u32>,
    pub glyphs_removed: usize,
    pub images_removed: usize,
    pub paths_removed: usize,
    pub unsupported_removed: usize,
    pub annotations_removed: usize,
    pub hidden_text_entries_removed: usize,
    /// Images and forms no longer drawn under a mark whose data is still in the file, because
    /// something else uses them, or may: mostly a page or a form that draws them outside every mark.
    pub objects_kept: usize,
    /// Signatures in the source. Each is invalid in the redacted copy.
    pub signatures_invalidated: usize,
    /// Names of the hidden-information entries removed: `Page/Thumb` always, the rest by `sanitize`.
    pub sanitized: Vec<String>,
}

#[derive(Debug)]
pub struct RedactOutcome {
    pub bytes: Vec<u8>,
    pub report: RedactReport,
    /// The text that was cut: as sensitive as the source, so not part of the report.
    pub removed_text: Vec<RemovedText>,
}

// ---------------------------------------------------------------------------------------------
// Planning: one read-only walk of a page that decides what must change.
// ---------------------------------------------------------------------------------------------

/// Deepest `q` nesting followed.
const MAX_DEPTH: usize = 1 << 16;
/// Marks are shrunk by this much when the written document is checked, so the rounding of the
/// replacement `TJ` numbers cannot make a neighbour glyph that only touched a mark overlap it.
const VERIFY_SHRINK: f64 = 0.05;

enum Action {
    Delete,
    Replace(Vec<Operation>),
}

struct StreamPlan {
    id: ObjectId,
    ops: Vec<Operation>,
    actions: BTreeMap<usize, Action>,
}

/// A place that draws an image to be painted over.
struct Paint {
    stream_index: usize,
    op_index: usize,
    image: ObjectId,
    areas: Vec<images::Area>,
}

#[derive(Default)]
struct PagePlan {
    streams: Vec<StreamPlan>,
    /// The text of each unbroken run of glyphs to be cut.
    text: Vec<String>,
    annots: Vec<usize>,
    /// Those of `annots` that are under a mark.
    marked: Vec<usize>,
    paints: Vec<Paint>,
    /// Why this page cannot be redacted.
    refused: Option<RedactError>,
    glyphs: usize,
    images: usize,
    paths: usize,
    unsupported: usize,
    hidden_text: usize,
    /// The XObjects whose `Do` is removed.
    xobjects: HashSet<ObjectId>,
}

impl PagePlan {
    /// True when nothing under a mark remains to cut (hidden-text entries are idempotent and do
    /// not count).
    fn is_clean(&self) -> bool {
        self.glyphs == 0
            && self.images == 0
            && self.paths == 0
            && self.unsupported == 0
            && self.annots.is_empty()
    }

    fn what(&self) -> &'static str {
        if self.glyphs > 0 {
            "text"
        } else if self.images > 0 {
            "image"
        } else if self.paths > 0 {
            "vector path"
        } else if self.unsupported > 0 {
            "unsupported content"
        } else {
            "annotation"
        }
    }
}

enum XKind {
    Image,
    Form {
        bbox: Option<[f64; 4]>,
        matrix: Matrix,
    },
    Other,
}

fn numbers(operands: &[Object]) -> Vec<f64> {
    operands.iter().filter_map(object_number).collect()
}

fn matrix_of(numbers: &[f64]) -> Option<Matrix> {
    if numbers.len() != 6 || numbers.iter().any(|v| !v.is_finite()) {
        return None;
    }
    Some(Matrix {
        a: numbers[0],
        b: numbers[1],
        c: numbers[2],
        d: numbers[3],
        e: numbers[4],
        f: numbers[5],
    })
}

fn bounds_of(points: &[(f64, f64)]) -> Option<PdfRect> {
    // One point that is not a finite number leaves the extent unknown.
    if points.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
        return None;
    }
    let mut iter = points.iter();
    let first = iter.next()?;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.0, first.1, first.0, first.1);
    for (x, y) in iter {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    Some(PdfRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    })
}

fn quad_bounds(quad: &[f64; 8]) -> Option<PdfRect> {
    let points: Vec<(f64, f64)> = quad.chunks(2).map(|p| (p[0], p[1])).collect();
    bounds_of(&points)
}

fn hits(rects: &[PdfRect], bounds: &PdfRect) -> bool {
    rects.iter().any(|rect| rect.intersects(*bounds))
}

/// Overlap test for something with unknown or zero-area bounds: a degenerate extent still counts
/// when it lies inside a mark, so a line or a point cannot hide under one.
fn hits_inclusive(rects: &[PdfRect], bounds: &PdfRect) -> bool {
    rects.iter().any(|rect| {
        rect.x <= bounds.x + bounds.width
            && bounds.x <= rect.x + rect.width
            && rect.y <= bounds.y + bounds.height
            && bounds.y <= rect.y + rect.height
    })
}

fn xobject_kinds(doc: &Document, page: &Dictionary) -> HashMap<Vec<u8>, XKind> {
    let mut out = HashMap::new();
    let xobjects = resolve_inherited(doc, page, b"Resources")
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|r| r.get(b"XObject").ok())
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok());
    let Some(xobjects) = xobjects else {
        return out;
    };
    for (name, value) in xobjects.iter() {
        let Some(stream) = deref_obj(doc, value).and_then(|o| o.as_stream().ok()) else {
            continue;
        };
        let kind = match stream
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| deref_obj(doc, o)?.as_name().ok())
        {
            Some(b"Image") => XKind::Image,
            Some(b"Form") => {
                let bbox = stream
                    .dict
                    .get(b"BBox")
                    .ok()
                    .and_then(|o| deref_obj(doc, o))
                    .and_then(|o| o.as_array().ok())
                    .map(|a| numbers(a))
                    .filter(|n| n.len() == 4 && n.iter().all(|v| v.is_finite()))
                    .map(|n| [n[0], n[1], n[2], n[3]]);
                let matrix = stream
                    .dict
                    .get(b"Matrix")
                    .ok()
                    .and_then(|o| deref_obj(doc, o))
                    .and_then(|o| o.as_array().ok())
                    .and_then(|a| matrix_of(&numbers(a)))
                    .unwrap_or(Matrix::IDENTITY);
                XKind::Form { bbox, matrix }
            }
            _ => XKind::Other,
        };
        out.insert(name.clone(), kind);
    }
    out
}

/// The XObjects `resources` lists, by resource name.
fn xobject_ids(doc: &Document, resources: Option<&Object>) -> HashMap<Vec<u8>, ObjectId> {
    let listed = resources
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|r| r.get(b"XObject").ok())
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok());
    let Some(listed) = listed else {
        return HashMap::new();
    };
    listed
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), value.as_reference().ok()?)))
        .collect()
}

/// The property list `name` of the page's resources.
fn property_list<'a>(
    doc: &'a Document,
    page: &'a Dictionary,
    name: &[u8],
) -> Option<&'a Dictionary> {
    let resources = deref_obj(doc, resolve_inherited(doc, page, b"Resources")?)?;
    let lists = deref_obj(doc, resources.as_dict().ok()?.get(b"Properties").ok()?)?;
    deref_obj(doc, lists.as_dict().ok()?.get(name).ok()?)?
        .as_dict()
        .ok()
}

fn annotation_rect(doc: &Document, annot: &Object) -> Option<PdfRect> {
    let dict = deref_obj(doc, annot)?.as_dict().ok()?;
    let rect = deref_obj(doc, dict.get(b"Rect").ok()?)?.as_array().ok()?;
    let n = numbers(rect);
    if n.len() != 4 {
        return None;
    }
    bounds_of(&[(n[0], n[1]), (n[2], n[3])])
}

/// True when an annotation's Rect holds a number that is not finite: its place is unknown, so it
/// counts as a hit rather than as nothing.
fn annotation_rect_is_unknown(doc: &Document, annot: &Object) -> bool {
    let Some(rect) = deref_obj(doc, annot)
        .and_then(|o| o.as_dict().ok())
        .and_then(|dict| dict.get(b"Rect").ok())
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
    else {
        return false;
    };
    numbers(rect).iter().any(|n| !n.is_finite())
}

fn number_object(value: f64) -> Object {
    if value.fract().abs() < 1e-9 && value.abs() < 1e9 {
        Object::Integer(value.round() as i64)
    } else {
        Object::Real(value as f32)
    }
}

/// Splits `bytes` around the glyph ranges in `ranges`: kept runs stay strings, each removed glyph
/// becomes the `TJ` number that moves the pen as the glyph did, after a boolean that marks its
/// place for [`runs::rewrite`].
fn split_string(
    bytes: &[u8],
    format: StringFormat,
    ranges: &[(u32, u32, f64)],
) -> Option<Vec<Object>> {
    let mut ranges = ranges.to_vec();
    ranges.sort_by_key(|(start, end, _)| (*start, *end));
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for (start, end, adjust) in ranges {
        let (start, end) = (start as usize, end as usize);
        if start < cursor || end < start || end > bytes.len() {
            return None;
        }
        if start > cursor {
            out.push(Object::String(bytes[cursor..start].to_vec(), format));
        }
        out.push(Object::Boolean(true));
        out.push(number_object(adjust));
        cursor = end;
    }
    if cursor < bytes.len() {
        out.push(Object::String(bytes[cursor..].to_vec(), format));
    }
    Some(out)
}

type GlyphTargets = BTreeMap<u32, Vec<(u32, u32, f64)>>;

/// The operations that replace show operator `op` once the glyphs in `targets` (by operand index)
/// are cut. `'` and `"` become their definitions (`T*` then show, plus `Tw` and `Tc`) so the show
/// can be a `TJ`.
fn rewrite_show(op: &Operation, targets: &GlyphTargets) -> Option<Vec<Operation>> {
    match op.operator.as_str() {
        "Tj" | "'" | "\"" => {
            let (string_index, mut out) = match op.operator.as_str() {
                "Tj" => (0usize, Vec::new()),
                "'" => (0usize, vec![Operation::new("T*", vec![])]),
                _ => (
                    2usize,
                    vec![
                        Operation::new("Tw", vec![op.operands.first()?.clone()]),
                        Operation::new("Tc", vec![op.operands.get(1)?.clone()]),
                        Operation::new("T*", vec![]),
                    ],
                ),
            };
            let Object::String(bytes, format) = op.operands.get(string_index)? else {
                return None;
            };
            let items = split_string(bytes, *format, targets.get(&0)?)?;
            out.push(Operation::new("TJ", vec![Object::Array(items)]));
            Some(out)
        }
        "TJ" => {
            let Object::Array(items) = op.operands.first()? else {
                return None;
            };
            let mut new_items = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match (item, targets.get(&(index as u32))) {
                    (Object::String(bytes, format), Some(ranges)) => {
                        new_items.extend(split_string(bytes, *format, ranges)?)
                    }
                    _ => new_items.push(item.clone()),
                }
            }
            Some(vec![Operation::new("TJ", vec![Object::Array(new_items)])])
        }
        _ => None,
    }
}

fn handle_unsupported(
    plan: &mut PagePlan,
    page: u32,
    options: &RedactOptions,
    kind: &'static str,
    actions: &mut BTreeMap<usize, Action>,
    op_index: usize,
) -> Result<(), RedactError> {
    if !options.remove_unsupported {
        return Err(RedactError::UnsupportedContent { page, kind });
    }
    plan.unsupported += 1;
    actions.insert(op_index, Action::Delete);
    Ok(())
}

/// Reads page `page` and decides every change. `ignore_paths` leaves vector paths out of the
/// decision: the final check of a written document must not count the box this module painted.
fn plan_page(
    doc: &Document,
    page: u32,
    rects: &[PdfRect],
    options: &RedactOptions,
    ignore_paths: bool,
    off: &HashSet<ObjectId>,
    pictures: &mut images::Budget,
) -> Result<PagePlan, RedactError> {
    let malformed = || RedactError::MalformedContent { page };
    let page_id = *doc
        .get_pages()
        .get(&page)
        .ok_or(RedactError::PageOutOfRange(page))?;
    let page_dict = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .ok_or_else(malformed)?;

    let mut plan = PagePlan::default();

    // Annotations first: they do not depend on the content.
    if let Some(Object::Array(annots)) = page_dict
        .get(b"Annots")
        .ok()
        .and_then(|o| deref_obj(doc, o))
    {
        for (index, annot) in annots.iter().enumerate() {
            let marked = annotation_rect(doc, annot)
                .is_some_and(|rect| hits_inclusive(rects, &rect))
                || annotation_rect_is_unknown(doc, annot);
            if marked {
                plan.marked.push(index);
            }
            if hidden::annotation_hidden(doc, annot, off)? || marked {
                plan.annots.push(index);
            }
        }
    }

    if !page_dict.has(b"Contents") {
        return Ok(plan);
    }
    let stream_ids = page_content_stream_ids(doc, page_id).map_err(|_| malformed())?;
    let mut distinct = HashSet::new();
    if !stream_ids.iter().all(|id| distinct.insert(*id)) {
        return Err(malformed());
    }

    let mut budget = ContentBudget::new();
    let mut decoded = Vec::with_capacity(stream_ids.len());
    for id in &stream_ids {
        let content = budget.content(doc, *id, true).map_err(|_| malformed())?;
        decoded.push(content.operations);
    }
    let resources = resolve_inherited(doc, page_dict, b"Resources");
    let names = hidden::hidden_names(doc, resources, off)?;
    let unseen = hidden::hidden_ops(&decoded, &names).ok_or(RedactError::HiddenContent {
        page,
        id: page_id.0,
        generation: page_id.1,
    })?;
    // A soft mask's group is drawn where the mask is set, and is not edited.
    if hidden::soft_mask_reaches(doc, resources, &decoded, rects).ok_or_else(malformed)? {
        plan.unsupported += 1;
        plan.refused = Some(RedactError::UnsupportedContent {
            page,
            kind: "soft mask group",
        });
    }

    // Text: every glyph the page graph placed, with where it came from.
    let graph = walk_page_graph(doc, "redact", page).map_err(|error| match error {
        PdfEditError::EncryptedDocument => RedactError::Encrypted,
        _ => malformed(),
    })?;
    let mut targets: HashMap<(usize, usize), GlyphTargets> = HashMap::new();
    for island in &graph.islands {
        // A show the walker could not place leaves an island with no glyphs: where its text sits
        // is unknown, so no mark on this page can be promised.
        if island.quads.is_empty() {
            return Err(RedactError::UnlocatableText { page });
        }
        let glyphs = island.run.iter().filter(|item| item.glyph.is_some());
        if glyphs.count() != island.quads.len() {
            return Err(RedactError::UnlocatableText { page });
        }
        let mut quads = island.quads.iter();
        let mut cut = String::new();
        for item in &island.run {
            let Some(address) = item.glyph else {
                if !cut.is_empty() {
                    cut.push(' ');
                }
                continue;
            };
            // A letter with no position cannot be shown to lie outside the marks.
            let bounds = quads
                .next()
                .and_then(quad_bounds)
                .ok_or(RedactError::UnlocatableText { page })?;
            let marked = hits(rects, &bounds);
            let off_layer = unseen.contains(&(
                address.contents_index as usize,
                address.operator_index as usize,
            ));
            if !marked && !cut.is_empty() {
                plan.text.push(std::mem::take(&mut cut));
            }
            if !marked && !off_layer {
                continue;
            }
            let adjust = item
                .pen_adjust
                .ok_or(RedactError::CannotKeepPosition { page })?;
            let stream_index = address.contents_index as usize;
            if stream_ids.get(stream_index).map(|id| (id.0, id.1)) != Some(address.stream_ref) {
                return Err(malformed());
            }
            targets
                .entry((stream_index, address.operator_index as usize))
                .or_default()
                .entry(address.operand_index)
                .or_default()
                .push((address.glyph_start, address.glyph_end, adjust));
            plan.glyphs += 1;
            if marked {
                cut.push_str(&item.text);
            }
        }
        if !cut.is_empty() {
            plan.text.push(cut);
        }
    }

    // Everything else, in one pass over the streams as one logical content stream.
    let xobjects = xobject_kinds(doc, page_dict);
    let xobject_ids = xobject_ids(doc, resolve_inherited(doc, page_dict, b"Resources"));
    let mut ctm = Matrix::IDENTITY;
    let mut line_width = 1.0f64;
    let mut stack: Vec<(Matrix, f64)> = Vec::new();
    let mut path_points: Vec<(f64, f64)> = Vec::new();
    let mut path_ops: Vec<(usize, usize)> = Vec::new();
    let mut path_clip = false;
    let mut all_actions: Vec<BTreeMap<usize, Action>> = Vec::new();
    let mut all_ops: Vec<Vec<Operation>> = Vec::new();
    for _ in &stream_ids {
        all_actions.push(BTreeMap::new());
    }

    for (stream_index, ops) in decoded.into_iter().enumerate() {
        for (op_index, op) in ops.iter().enumerate() {
            if let Some(found) = targets.remove(&(stream_index, op_index)) {
                let replacement = rewrite_show(op, &found).ok_or_else(malformed)?;
                all_actions[stream_index].insert(op_index, Action::Replace(replacement));
                continue;
            }
            let n = numbers(&op.operands);
            let off_layer = unseen.contains(&(stream_index, op_index));
            match op.operator.as_str() {
                "q" => {
                    if stack.len() >= MAX_DEPTH {
                        return Err(malformed());
                    }
                    stack.push((ctm, line_width));
                }
                "Q" => {
                    if let Some((saved, width)) = stack.pop() {
                        ctm = saved;
                        line_width = width;
                    }
                }
                // Where the things after it are drawn would not be known.
                "cm" => ctm = matrix_of(&n).ok_or_else(malformed)?.then(ctm),
                "w" => {
                    if let Some(w) = n.first().filter(|w| w.is_finite()) {
                        line_width = *w;
                    }
                }
                "m" | "l" if n.len() == 2 => {
                    path_points.push(ctm.transform((n[0], n[1])));
                    path_ops.push((stream_index, op_index));
                }
                "c" if n.len() == 6 => {
                    for pair in n.chunks(2) {
                        path_points.push(ctm.transform((pair[0], pair[1])));
                    }
                    path_ops.push((stream_index, op_index));
                }
                "v" | "y" if n.len() == 4 => {
                    for pair in n.chunks(2) {
                        path_points.push(ctm.transform((pair[0], pair[1])));
                    }
                    path_ops.push((stream_index, op_index));
                }
                "re" if n.len() == 4 => {
                    let (x, y, w, h) = (n[0], n[1], n[2], n[3]);
                    for corner in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)] {
                        path_points.push(ctm.transform(corner));
                    }
                    path_ops.push((stream_index, op_index));
                }
                "h" => path_ops.push((stream_index, op_index)),
                "W" | "W*" => path_clip = true,
                "n" => {
                    path_points.clear();
                    path_ops.clear();
                    path_clip = false;
                }
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                    let stroked =
                        matches!(op.operator.as_str(), "S" | "s" | "B" | "B*" | "b" | "b*");
                    let bounds = bounds_of(&path_points).map(|b| {
                        if !stroked {
                            return b;
                        }
                        let scale = (ctm.a * ctm.d - ctm.b * ctm.c).abs().sqrt();
                        let half = (line_width.abs() * scale / 2.0).max(0.0);
                        PdfRect {
                            x: b.x - half,
                            y: b.y - half,
                            width: b.width + 2.0 * half,
                            height: b.height + 2.0 * half,
                        }
                    });
                    if off_layer
                        || (!ignore_paths
                            && !path_points.is_empty()
                            && bounds.is_none_or(|b| hits_inclusive(rects, &b)))
                    {
                        plan.paths += 1;
                        if path_clip {
                            // Keep the clip, paint nothing.
                            all_actions[stream_index].insert(
                                op_index,
                                Action::Replace(vec![Operation::new("n", vec![])]),
                            );
                        } else {
                            for (s, o) in path_ops.drain(..) {
                                all_actions[s].insert(o, Action::Delete);
                            }
                            all_actions[stream_index].insert(op_index, Action::Delete);
                        }
                    }
                    path_points.clear();
                    path_ops.clear();
                    path_clip = false;
                }
                "sh" if off_layer => {
                    plan.unsupported += 1;
                    all_actions[stream_index].insert(op_index, Action::Delete);
                }
                "BI" | "Do" if off_layer => {
                    let name = op.operands.first().and_then(|o| o.as_name().ok());
                    plan.xobjects
                        .extend(name.and_then(|name| xobject_ids.get(name)));
                    plan.images += 1;
                    all_actions[stream_index].insert(op_index, Action::Delete);
                }
                "sh" => {
                    // A shading fills the whole clip: its extent is not known here.
                    handle_unsupported(
                        &mut plan,
                        page,
                        options,
                        "shading",
                        &mut all_actions[stream_index],
                        op_index,
                    )?;
                }
                "BI" => {
                    let corners =
                        [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|p| ctm.transform(p));
                    if bounds_of(&corners).is_none_or(|b| hits_inclusive(rects, &b)) {
                        // The operator, its data and `EI` are separate operations: no clean cut.
                        return Err(RedactError::UnsupportedContent {
                            page,
                            kind: "inline image",
                        });
                    }
                }
                "Do" => {
                    let name = op.operands.first().and_then(|o| o.as_name().ok());
                    let kind = name.and_then(|name| xobjects.get(name));
                    let id = name.and_then(|name| xobject_ids.get(name));
                    match kind {
                        Some(XKind::Image) => {
                            match images::touch(doc, id.copied(), ctm, rects, pictures) {
                                images::Touch::Clear => {}
                                images::Touch::OverBudget => {
                                    plan.images += 1;
                                    plan.refused
                                        .get_or_insert(RedactError::ImageBudget { page, pages: 0 });
                                }
                                images::Touch::Refuse(kind) => {
                                    plan.images += 1;
                                    plan.refused.get_or_insert(RedactError::UnsupportedImage {
                                        page,
                                        kind,
                                    });
                                }
                                images::Touch::Remove => {
                                    plan.images += 1;
                                    plan.xobjects.extend(id);
                                    all_actions[stream_index].insert(op_index, Action::Delete);
                                }
                                images::Touch::Paint(areas) => {
                                    plan.images += 1;
                                    plan.xobjects.extend(id);
                                    plan.paints.extend(id.map(|&image| Paint {
                                        stream_index,
                                        op_index,
                                        image,
                                        areas,
                                    }));
                                }
                            }
                        }
                        Some(XKind::Form { bbox, matrix }) => {
                            // A form with no usable BBox has an unknown extent: it counts as a hit.
                            let hit = match bbox {
                                None => true,
                                Some([x0, y0, x1, y1]) => {
                                    let to_page = matrix.then(ctm);
                                    let corners = [(*x0, *y0), (*x1, *y0), (*x1, *y1), (*x0, *y1)]
                                        .map(|p| to_page.transform(p));
                                    bounds_of(&corners).is_none_or(|b| hits_inclusive(rects, &b))
                                }
                            };
                            if hit {
                                handle_unsupported(
                                    &mut plan,
                                    page,
                                    options,
                                    "form XObject",
                                    &mut all_actions[stream_index],
                                    op_index,
                                )?;
                                plan.xobjects.extend(id);
                            }
                        }
                        Some(XKind::Other) | None => {}
                    }
                }
                "BDC" | "DP" => {
                    // Written inline, or named in the page's property lists.
                    let props = match op.operands.get(1) {
                        Some(Object::Dictionary(props)) => Some(props),
                        Some(Object::Name(name)) => property_list(doc, page_dict, name),
                        _ => None,
                    };
                    if let Some(props) = props {
                        let mut cleaned = props.clone();
                        let mut removed = 0;
                        for key in [&b"ActualText"[..], b"Alt", b"E"] {
                            if cleaned.remove(key).is_some() {
                                removed += 1;
                            }
                        }
                        if removed > 0 {
                            plan.hidden_text += removed;
                            let mut operands = op.operands.clone();
                            // Content cannot refer to objects, so a referenced number, boolean or
                            // name is inlined. Anything that can hold text is left out: it was not
                            // checked for what the redaction removes.
                            let mut written = Dictionary::new();
                            for (key, value) in cleaned.iter() {
                                let inlined = match value {
                                    Object::Reference(id) => match doc.get_object(*id) {
                                        Ok(
                                            target @ (Object::Integer(_)
                                            | Object::Real(_)
                                            | Object::Boolean(_)
                                            | Object::Name(_)),
                                        ) => target.clone(),
                                        _ => continue,
                                    },
                                    other => other.clone(),
                                };
                                written.set(key.clone(), inlined);
                            }
                            operands[1] = Object::Dictionary(written);
                            all_actions[stream_index].insert(
                                op_index,
                                Action::Replace(vec![Operation::new(&op.operator, operands)]),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        all_ops.push(ops);
    }
    if !targets.is_empty() {
        // An address the strict parse does not have.
        return Err(malformed());
    }
    for ((id, ops), actions) in stream_ids.iter().zip(all_ops).zip(all_actions) {
        plan.streams.push(StreamPlan {
            id: *id,
            ops,
            actions,
        });
    }
    Ok(plan)
}

// ---------------------------------------------------------------------------------------------
// Applying
// ---------------------------------------------------------------------------------------------

/// What [`apply_plan`] did to a page.
struct Applied {
    /// The annotation objects taken off it.
    annotations: Vec<ObjectId>,
    /// Those of them that were under a mark.
    marked: Vec<ObjectId>,
    /// The `q` the new content leaves open.
    open: usize,
}

/// Applies `plan` to the page.
fn apply_plan(
    doc: &mut Document,
    page_id: ObjectId,
    plan: PagePlan,
    rects: &[PdfRect],
    page: u32,
) -> Result<Applied, RedactError> {
    let mut annotations = Vec::new();
    let mut marked = Vec::new();
    let mut streams: Vec<(ObjectId, Vec<Operation>)> = Vec::new();
    let mut planned = plan.streams;
    for paint in plan.paints {
        let refused = |kind| RedactError::UnsupportedImage { page, kind };
        let copy = images::painted_copy(doc, paint.image, &paint.areas).map_err(refused)?;
        let name = images::name_on_page(doc, page_id, copy)
            .ok_or(RedactError::MalformedContent { page })?;
        let draw = Operation::new("Do", vec![Object::Name(name)]);
        let stream = planned
            .get_mut(paint.stream_index)
            .ok_or(RedactError::MalformedContent { page })?;
        stream
            .actions
            .insert(paint.op_index, Action::Replace(vec![draw]));
    }
    for stream_plan in planned {
        let StreamPlan {
            id,
            ops,
            mut actions,
        } = stream_plan;
        let mut out: Vec<Operation> = Vec::with_capacity(ops.len());
        for (index, op) in ops.into_iter().enumerate() {
            match actions.remove(&index) {
                None => out.push(op),
                Some(Action::Delete) => {}
                Some(Action::Replace(new_ops)) => out.extend(new_ops),
            }
        }
        streams.push((id, out));
    }
    // A removed run may cross operators and streams, so the page's content is written as one.
    let whole: Vec<Operation> = streams
        .iter_mut()
        .flat_map(|(_, ops)| std::mem::take(ops))
        .collect();
    let (rewritten, open) = runs::rewrite(whole, &runs::font_sizes(doc, page_id), rects)
        .ok_or(RedactError::ClipInUse { page })?;
    if let Some(first) = streams.first_mut() {
        first.1 = rewritten;
    }
    for (id, ops) in streams {
        let bytes = Content { operations: ops }
            .encode()
            .map_err(|e| RedactError::Write(e.to_string()))?;
        match doc.get_object_mut(id) {
            Ok(Object::Stream(stream)) => stream.set_plain_content(bytes),
            _ => return Err(RedactError::Write("content stream vanished".to_string())),
        }
    }
    if !plan.annots.is_empty() {
        let remaining: Vec<Object> = {
            let page = doc
                .get_object(page_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .ok_or_else(|| RedactError::Write("page vanished".to_string()))?;
            match page.get(b"Annots").ok().and_then(|o| deref_obj(doc, o)) {
                Some(Object::Array(items)) => {
                    let gone = plan.annots.iter().filter_map(|index| items.get(*index));
                    annotations.extend(gone.filter_map(|item| item.as_reference().ok()));
                    let under = plan.marked.iter().filter_map(|index| items.get(*index));
                    marked.extend(under.filter_map(|item| item.as_reference().ok()));
                    items
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| !plan.annots.contains(index))
                        .map(|(_, item)| item.clone())
                        .collect()
                }
                _ => Vec::new(),
            }
        };
        if let Ok(Object::Dictionary(page)) = doc.get_object_mut(page_id) {
            if remaining.is_empty() {
                page.remove(b"Annots");
            } else {
                page.set("Annots", Object::Array(remaining));
            }
        }
    }
    Ok(Applied {
        annotations,
        marked,
        open,
    })
}

/// The resource lists whose entries hold data that content draws or paints with.
const LISTS: [&[u8]; 5] = [b"XObject", b"Pattern", b"Font", b"ExtGState", b"Properties"];
/// How often unused entries are looked for: dropping one can leave another without a user.
const MAX_PASSES: usize = 32;

/// Where a resource list is stored: an object and the keys that lead to the list inside it.
type Slot = (ObjectId, Vec<&'static [u8]>);
/// An entry of a resource list: which of [`LISTS`], and the name.
type ListName = (&'static [u8], Vec<u8>);
/// Objects to take out of every list that does not use them: those removed from under a mark, with
/// the page, and those a marked page only listed (`None`).
type Unwanted = BTreeMap<ObjectId, Option<u32>>;

/// Most content read to find what a document uses. Past it, content counts as unreadable.
const MAX_DOCUMENT_BYTES: usize = 8 * MAX_PAGE_CONTENT_BYTES;

/// What content streams, read as one, use; `None` when they cannot be read.
#[derive(Default)]
struct Parsed {
    uses: HashMap<Vec<ObjectId>, Option<HashSet<ListName>>>,
    bytes: usize,
}

/// Content and the object whose `/Resources` it uses.
struct ContentUser {
    /// `None` for content without resources of its own, which uses those of whatever shows it.
    holder: Option<ObjectId>,
    /// Read as one stream; `None` when they cannot be found.
    streams: Option<Vec<ObjectId>>,
}

/// An entry of a resource list that no content with that list uses.
struct Unused {
    slot: Slot,
    name: Vec<u8>,
    target: ObjectId,
    /// Some content with that list cannot be read, so it may use the entry after all.
    unreadable: bool,
}

fn dict_of(object: &Object) -> Option<&Dictionary> {
    match object {
        Object::Dictionary(dict) => Some(dict),
        Object::Stream(stream) => Some(&stream.dict),
        _ => None,
    }
}

fn dict_at<'a>(doc: &'a Document, slot: &Slot) -> Option<&'a Dictionary> {
    let mut dict = dict_of(doc.get_object(slot.0).ok()?)?;
    for key in &slot.1 {
        dict = dict.get(key).ok()?.as_dict().ok()?;
    }
    Some(dict)
}

fn dict_at_mut<'a>(doc: &'a mut Document, slot: &Slot) -> Option<&'a mut Dictionary> {
    let mut dict = match doc.get_object_mut(slot.0).ok()? {
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &mut stream.dict,
        _ => return None,
    };
    for key in &slot.1 {
        dict = dict.get_mut(key).ok()?.as_dict_mut().ok()?;
    }
    Some(dict)
}

/// Where the list `kind` of the resources of `holder` is stored.
fn list_slot(doc: &Document, holder: ObjectId, kind: &'static [u8]) -> Option<Slot> {
    let mut slot: Slot = (holder, Vec::new());
    for key in [&b"Resources"[..], kind] {
        match dict_at(doc, &slot)?.get(key).ok()? {
            Object::Reference(id) => slot = (*id, Vec::new()),
            _ => slot.1.push(key),
        }
    }
    dict_at(doc, &slot).map(|_| slot)
}

/// The page, or the node above it, that has the page's `/Resources`.
fn resources_holder(doc: &Document, page_id: ObjectId) -> Option<ObjectId> {
    let mut id = page_id;
    for _ in 0..=MAX_INHERIT_DEPTH {
        let dict = doc.get_object(id).ok()?.as_dict().ok()?;
        if dict.has(b"Resources") {
            return Some(id);
        }
        id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// Every content of the document: pages, forms and appearances, tiling patterns, Type 3 glyphs.
fn content_users(doc: &Document) -> Vec<ContentUser> {
    let mut users = Vec::new();
    for page_id in doc.page_iter() {
        let Some(holder) = resources_holder(doc, page_id) else {
            continue;
        };
        let empty = doc
            .get_object(page_id)
            .is_ok_and(|page| page.as_dict().is_ok_and(|page| !page.has(b"Contents")));
        users.push(ContentUser {
            holder: Some(holder),
            streams: if empty {
                Some(Vec::new())
            } else {
                page_content_stream_ids(doc, page_id).ok()
            },
        });
    }
    for (id, object) in &doc.objects {
        let Some(dict) = dict_of(object) else {
            continue;
        };
        let holder = dict.has(b"Resources").then_some(*id);
        let entry = |key: &[u8]| dict.get(key).ok().and_then(|o| deref_obj(doc, o));
        if object.as_stream().is_ok() {
            let form = entry(b"Subtype").is_some_and(|o| o.as_name().is_ok_and(|n| n == b"Form"));
            if holder.is_some() || form || dict.has(b"PatternType") {
                users.push(ContentUser {
                    holder,
                    streams: Some(vec![*id]),
                });
            }
        } else if let Some(Object::Dictionary(glyphs)) = entry(b"CharProcs") {
            users.extend(glyphs.iter().filter_map(|(_, glyph)| {
                Some(ContentUser {
                    holder,
                    streams: Some(vec![glyph.as_reference().ok()?]),
                })
            }));
        }
    }
    users
}

/// The entries of [`LISTS`] that `streams`, read as one, use. A pattern counts only when something
/// is painted while it is the colour, a font only when something is shown or drawn while it is set. `None` when the content cannot be read.
fn read_uses(doc: &Document, streams: &[ObjectId], total: &mut usize) -> Option<HashSet<ListName>> {
    let mut budget = ContentBudget::new();
    let mut bytes = Vec::new();
    for id in streams {
        if *total > MAX_DOCUMENT_BYTES {
            return None;
        }
        let Ok(stream) = budget.decode_stream(doc, *id) else {
            // A stream that inflates past the limit cost work too.
            *total += MAX_PAGE_CONTENT_BYTES / 8;
            return None;
        };
        *total += stream.len();
        bytes.extend(stream);
        bytes.push(b'\n');
    }
    let content = budget.parse(&bytes, true).ok()?;
    // Operators by position, so a name is copied once however often it paints.
    let mut used: HashSet<usize> = HashSet::new();
    let mut colours: [Option<usize>; 2] = [None, None];
    let mut font: Option<usize> = None;
    let mut stack = Vec::new();
    for (index, op) in content.operations.iter().enumerate() {
        match op.operator.as_str() {
            "q" if stack.len() >= MAX_DEPTH => return None,
            "q" => stack.push((colours, font)),
            "Q" => (colours, font) = stack.pop().unwrap_or((colours, font)),
            "Tf" => font = Some(index),
            "gs" | "BDC" | "DP" => {
                used.insert(index);
            }
            "scn" => colours[0] = Some(index),
            "SCN" => colours[1] = Some(index),
            "cs" | "sc" | "g" | "rg" | "k" => colours[0] = None,
            "CS" | "SC" | "G" | "RG" | "K" => colours[1] = None,
            // Text that was cut leaves a `TJ` of numbers, which paints nothing.
            "Tj" | "TJ" | "'" | "\"" if !shows_text(op) => {}
            "Tj" | "TJ" | "'" | "\"" => {
                used.extend(colours.iter().flatten());
                used.extend(font);
            }
            "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "S" | "s" | "BI" => {
                used.extend(colours.iter().flatten())
            }
            "Do" => {
                used.extend(colours.iter().flatten());
                // A form without a `Tf` of its own shows with the font in force.
                used.extend(font);
                used.insert(index);
            }
            _ => {}
        }
    }
    let names = used.into_iter().filter_map(|index| {
        let op = &content.operations[index];
        let (kind, operand) = match op.operator.as_str() {
            "Do" => (LISTS[0], op.operands.first()),
            "Tf" => (LISTS[2], op.operands.first()),
            "gs" => (LISTS[3], op.operands.first()),
            "BDC" | "DP" => (LISTS[4], op.operands.get(1)),
            _ => (LISTS[1], op.operands.last()),
        };
        Some((kind, operand?.as_name().ok()?.to_vec()))
    });
    Some(names.collect())
}

fn shows_text(op: &Operation) -> bool {
    let text = |o: &Object| matches!(o, Object::String(text, _) if !text.is_empty());
    op.operands.iter().any(|operand| match operand {
        Object::Array(items) => items.iter().any(text),
        other => text(other),
    })
}

fn uses<'a>(
    doc: &Document,
    streams: Option<&[ObjectId]>,
    parsed: &'a mut Parsed,
) -> Option<&'a HashSet<ListName>> {
    let streams = streams?;
    let Parsed { uses, bytes } = parsed;
    uses.entry(streams.to_vec())
        .or_insert_with(|| read_uses(doc, streams, bytes))
        .as_ref()
}

/// The unused entries in the lists of the `marked` pages, and those for `unwanted` in any list.
fn unused_entries(
    doc: &Document,
    marked: &[ObjectId],
    unwanted: &Unwanted,
    parsed: &mut Parsed,
) -> Vec<Unused> {
    let users = content_users(doc);
    let mut lists: BTreeMap<(&'static [u8], Slot), Vec<&ContentUser>> = BTreeMap::new();
    for user in &users {
        for kind in LISTS {
            if let Some(slot) = user.holder.and_then(|id| list_slot(doc, id, kind)) {
                lists.entry((kind, slot)).or_default().push(user);
            }
        }
    }
    let marked: HashSet<Slot> = marked
        .iter()
        .filter_map(|page| resources_holder(doc, *page))
        .flat_map(|holder| LISTS.map(|kind| list_slot(doc, holder, kind)))
        .flatten()
        .collect();
    // Content without resources of its own may use a name of any list.
    let mut anywhere: HashSet<ListName> = HashSet::new();
    let mut anywhere_unreadable = false;
    for user in users.iter().filter(|user| user.holder.is_none()) {
        match uses(doc, user.streams.as_deref(), parsed) {
            Some(names) => anywhere.extend(names.iter().cloned()),
            None => anywhere_unreadable = true,
        }
    }
    let mut unused = Vec::new();
    for ((kind, slot), users) in lists {
        let all = marked.contains(&slot);
        let mut left: Vec<(ListName, ObjectId)> = dict_at(doc, &slot)
            .into_iter()
            .flat_map(|list| list.iter())
            .filter_map(|(name, value)| Some(((kind, name.clone()), value.as_reference().ok()?)))
            .filter(|(name, id)| (all || unwanted.contains_key(id)) && !anywhere.contains(name))
            .collect();
        let mut unreadable = anywhere_unreadable;
        for user in users {
            if left.is_empty() {
                break;
            }
            match uses(doc, user.streams.as_deref(), parsed) {
                Some(names) => left.retain(|(name, _)| !names.contains(name)),
                None => unreadable = true,
            }
        }
        unused.extend(left.into_iter().map(|((_, name), target)| Unused {
            slot: slot.clone(),
            name,
            target,
            unreadable,
        }));
    }
    unused
}

/// Adds `found` to `unwanted`, with what those objects draw or paint with.
fn add_unwanted(
    doc: &Document,
    mut found: Vec<(ObjectId, Option<u32>)>,
    unwanted: &mut Unwanted,
    parsed: &mut Parsed,
) {
    while let Some((id, page)) = found.pop() {
        if unwanted.contains_key(&id) {
            continue;
        }
        unwanted.insert(id, page);
        for kind in LISTS {
            let Some(slot) = list_slot(doc, id, kind) else {
                continue;
            };
            let names = uses(doc, Some(&[id]), parsed);
            for (name, value) in dict_at(doc, &slot).into_iter().flat_map(|list| list.iter()) {
                let used = names.is_none_or(|names| names.contains(&(kind, name.clone())));
                if let (true, Ok(target)) = (used, value.as_reference()) {
                    found.push((target, page));
                }
            }
        }
    }
}

/// Takes the XObjects in `removed` (with the page each was removed from) and what they drew out of
/// every resource list that does not use them, does the same with whatever the lists of the
/// `marked` pages name and nothing there uses, and prunes. Returns how many of the removed objects
/// something else still uses.
fn drop_unused(
    doc: &mut Document,
    removed: BTreeMap<ObjectId, u32>,
    marked: &[ObjectId],
) -> Result<usize, RedactError> {
    let mut parsed = Parsed::default();
    let mut unwanted = Unwanted::new();
    let removed = removed.into_iter().map(|(id, page)| (id, Some(page)));
    add_unwanted(doc, removed.collect(), &mut unwanted, &mut parsed);
    for _ in 0..MAX_PASSES {
        doc.prune_objects();
        let (unknown, unused): (Vec<Unused>, Vec<Unused>) =
            unused_entries(doc, marked, &unwanted, &mut parsed)
                .into_iter()
                .partition(|entry| entry.unreadable);
        if unused.is_empty() {
            let mut pages = unknown
                .iter()
                .filter_map(|entry| unwanted.get(&entry.target));
            if let Some(page) = pages.find_map(|page| *page) {
                return Err(RedactError::MalformedContent { page });
            }
            // Images, forms and patterns: the streams.
            let kept = unwanted.iter().filter(|(id, page)| {
                page.is_some() && doc.get_object(**id).is_ok_and(|o| o.as_stream().is_ok())
            });
            return Ok(kept.count());
        }
        let found = unused.iter().map(|entry| (entry.target, None)).collect();
        add_unwanted(doc, found, &mut unwanted, &mut parsed);
        for entry in unused {
            if let Some(list) = dict_at_mut(doc, &entry.slot) {
                list.remove(&entry.name);
            }
        }
    }
    Err(RedactError::Write(
        "resource lists did not settle".to_string(),
    ))
}

/// The annotations the pages list.
fn listed_annotations(doc: &Document) -> HashSet<ObjectId> {
    doc.page_iter()
        .filter_map(|page_id| {
            let page = doc.get_object(page_id).ok()?.as_dict().ok()?;
            deref_obj(doc, page.get(b"Annots").ok()?)?.as_array().ok()
        })
        .flatten()
        .filter_map(|annot| annot.as_reference().ok())
        .collect()
}

/// Annotations under a mark that no page lists, with the page of the mark: a form or a popup can
/// still name one that was only taken off its page.
fn unlisted_annotations(
    doc: &Document,
    groups: &BTreeMap<u32, Vec<PdfRect>>,
    pages: &BTreeMap<u32, ObjectId>,
) -> Vec<(ObjectId, u32)> {
    let listed = listed_annotations(doc);
    doc.objects
        .iter()
        .filter(|(id, _)| !listed.contains(*id))
        .filter_map(|(id, object)| {
            let dict = object.as_dict().ok()?;
            dict.get(b"Subtype").ok()?;
            let rect = annotation_rect(doc, object);
            let unknown = rect.is_none() && annotation_rect_is_unknown(doc, object);
            if rect.is_none() && !unknown {
                return None;
            }
            let on = dict.get(b"P").and_then(Object::as_reference).ok();
            let (page, _) = groups.iter().find(|(page, rects)| {
                on.is_none_or(|on| pages.get(*page) == Some(&on))
                    && (unknown
                        || rect
                            .as_ref()
                            .is_some_and(|rect| hits_inclusive(rects, rect)))
            })?;
            Some((*id, *page))
        })
        .collect()
}

/// Deletes `annotations` with their popups, the form fields no page shows any more, and every
/// reference to them.
fn drop_annotations(doc: &mut Document, annotations: Vec<ObjectId>) {
    let is = |doc: &Document, id: ObjectId, subtype: &[u8]| {
        let dict = doc.get_object(id).ok().and_then(dict_of);
        let name = dict.and_then(|dict| deref_obj(doc, dict.get(b"Subtype").ok()?));
        name.is_some_and(|name| name.as_name().is_ok_and(|name| name == subtype))
    };
    let popups: Vec<ObjectId> = annotations
        .iter()
        .filter_map(|id| {
            let note = doc.get_object(*id).ok()?.as_dict().ok()?;
            note.get(b"Popup").ok()?.as_reference().ok()
        })
        .filter(|id| is(doc, *id, b"Popup"))
        .collect();
    let widgets = annotations.iter().any(|id| is(doc, *id, b"Widget"));
    let mut gone: HashSet<ObjectId> = annotations.into_iter().chain(popups).collect();
    if gone.is_empty() {
        return;
    }
    if widgets {
        drop_fields(doc, &mut gone);
    }
    for id in &gone {
        doc.objects.remove(id);
    }
    for object in doc.objects.values_mut() {
        forget(object, &gone);
    }
}

/// Adds to `gone` the form fields that lost a widget and have none left on a page, and drops the
/// form's XFA copy, which repeats the values. Of a field that stays only for the fields below it,
/// the value goes.
fn drop_fields(doc: &mut Document, gone: &mut HashSet<ObjectId>) {
    let root = doc.trailer.get(b"Root").and_then(Object::as_reference);
    let Ok(root) = root else { return };
    let mut form: Slot = (root, Vec::new());
    match dict_at(doc, &form).and_then(|catalog| catalog.get(b"AcroForm").ok()) {
        Some(Object::Reference(id)) => form = (*id, Vec::new()),
        Some(_) => form.1.push(b"AcroForm"),
        None => return,
    }
    let read: &Document = doc;
    let children = |id: ObjectId, dict: Option<&Dictionary>, key: &[u8]| -> Vec<ObjectId> {
        let kids = dict.and_then(|dict| deref_obj(read, dict.get(key).ok()?)?.as_array().ok());
        let kids = kids.into_iter().flatten();
        kids.filter_map(|kid| kid.as_reference().ok())
            .filter(|kid| *kid != id)
            .collect()
    };
    let dict = |id: ObjectId| read.get_object(id).ok()?.as_dict().ok();
    let listed = listed_annotations(read);
    // A widget can name a field that does not name it back.
    let mut named: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    for id in listed.iter().chain(gone.iter()) {
        let field = dict(*id).and_then(|widget| widget.get(b"Parent").ok()?.as_reference().ok());
        if let Some(field) = field {
            named.entry(field).or_default().push(*id);
        }
    }
    // Parents before the fields below them, each once.
    let mut order: Vec<(ObjectId, Vec<ObjectId>)> = Vec::new();
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut queue = children(form.0, dict_at(read, &form), b"Fields");
    while let Some(id) = queue.pop() {
        if seen.insert(id) {
            let mut kids = children(id, dict(id), b"Kids");
            kids.extend(named.remove(&id).into_iter().flatten());
            queue.extend(&kids);
            order.push((id, kids));
        }
    }
    let mut lost: HashSet<ObjectId> = HashSet::new();
    let mut shown: HashSet<ObjectId> = HashSet::new();
    let mut cleared: Vec<ObjectId> = Vec::new();
    for (id, kids) in order.iter().rev() {
        if gone.contains(id) {
            lost.insert(*id);
            continue;
        }
        let on_page = |id: &ObjectId| listed.contains(id) && !gone.contains(id);
        if on_page(id) || kids.iter().any(|kid| shown.contains(kid) || on_page(kid)) {
            shown.insert(*id);
        }
        if !kids.iter().any(|kid| lost.contains(kid)) {
            continue;
        }
        lost.insert(*id);
        if shown.contains(id) {
            continue;
        }
        let mut left = kids.iter().filter(|kid| !gone.contains(*kid));
        if left.any(|kid| dict(*kid).is_some_and(|kid| kid.has(b"T"))) {
            cleared.push(*id);
        } else {
            gone.insert(*id);
        }
    }
    for id in cleared {
        if let Some(field) = dict_at_mut(doc, &(id, Vec::new())) {
            for key in [&b"V"[..], b"DV", b"RV"] {
                field.remove(key);
            }
        }
    }
    if let Some(form) = dict_at_mut(doc, &form) {
        form.remove(b"XFA");
    }
}

/// Removes every reference to an object in `gone`.
fn forget(object: &mut Object, gone: &HashSet<ObjectId>) {
    let named = |o: &Object| matches!(o, Object::Reference(id) if gone.contains(id));
    let dict = match object {
        Object::Array(items) => {
            items.retain(|item| !named(item));
            items.iter_mut().for_each(|item| forget(item, gone));
            return;
        }
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &mut stream.dict,
        _ => return,
    };
    let names = dict.iter().filter(|(_, value)| named(value));
    let names: Vec<Vec<u8>> = names.map(|(name, _)| name.clone()).collect();
    for name in names {
        dict.remove(&name);
    }
    dict.iter_mut().for_each(|(_, value)| forget(value, gone));
}

/// Wraps the page's content so the boxes are painted in default user space, and paints them.
fn add_overlay(
    doc: &mut Document,
    page_id: ObjectId,
    rects: &[PdfRect],
    fill: [f64; 3],
    end_depth: usize,
) -> Result<(), RedactError> {
    let existing = page_content_stream_ids(doc, page_id)
        .map_err(|_| RedactError::Write("page contents unreadable".to_string()))
        .or_else(|error| {
            let has_contents = doc
                .get_object(page_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .is_some_and(|p| p.has(b"Contents"));
            if has_contents {
                Err(error)
            } else {
                Ok(Vec::new())
            }
        })?;
    let head = doc.add_object(Stream::new(Dictionary::new(), b"q".to_vec()));
    let mut tail = String::new();
    // The head `q` plus any the page left open: back to default user space.
    for _ in 0..=end_depth {
        tail.push_str("Q\n");
    }
    tail.push_str(&format!("q\n{} {} {} rg\n", fill[0], fill[1], fill[2]));
    for rect in rects {
        tail.push_str(&format!(
            "{} {} {} {} re\n",
            rect.x, rect.y, rect.width, rect.height
        ));
    }
    tail.push_str("f\nQ");
    let tail_id = doc.add_object(Stream::new(Dictionary::new(), tail.into_bytes()));
    let mut refs = Vec::with_capacity(existing.len() + 2);
    refs.push(Object::Reference(head));
    refs.extend(existing.into_iter().map(Object::Reference));
    refs.push(Object::Reference(tail_id));
    match doc.get_object_mut(page_id) {
        Ok(Object::Dictionary(page)) => {
            page.set("Contents", Object::Array(refs));
            Ok(())
        }
        _ => Err(RedactError::Write("page vanished".to_string())),
    }
}

fn group_by_page(marks: &[RedactMark]) -> Result<BTreeMap<u32, Vec<PdfRect>>, RedactError> {
    if marks.is_empty() {
        return Err(RedactError::NoMarks);
    }
    let mut groups: BTreeMap<u32, Vec<PdfRect>> = BTreeMap::new();
    for mark in marks {
        if mark.page == 0 {
            return Err(RedactError::InvalidMark("pages are 1-based".to_string()));
        }
        validate_rect(&mark.rect)?;
        groups.entry(mark.page).or_default().push(mark.rect);
    }
    Ok(groups)
}

fn shrunk(rects: &[PdfRect]) -> Vec<PdfRect> {
    rects
        .iter()
        .map(|r| {
            let dx = VERIFY_SHRINK.min(r.width / 4.0);
            let dy = VERIFY_SHRINK.min(r.height / 4.0);
            PdfRect {
                x: r.x + dx,
                y: r.y + dy,
                width: r.width - 2.0 * dx,
                height: r.height - 2.0 * dy,
            }
        })
        .collect()
}

/// Content streams used by more than one page (or twice by one) cannot be edited for one page.
fn shared_streams(doc: &Document) -> HashSet<ObjectId> {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut shared = HashSet::new();
    for page_id in doc.page_iter() {
        for id in doc.get_page_contents(page_id) {
            if !seen.insert(id) {
                shared.insert(id);
            }
        }
    }
    shared
}

/// A page's `/Contents` parts are one stream split at token boundaries (ISO 32000-1 7.8.2), which
/// need not be operator boundaries: the first part is given the whole and the others nothing, so
/// that every reader below finds whole operators. Only what [`stored::decoded`] has read is written
/// back: a part it cannot read refuses the redaction, on any page. Parts that two pages share, or
/// that are too long together, are left as they are, to the refusal that names them.
fn join_contents(doc: &mut Document) -> Result<(), RedactError> {
    let shared = shared_streams(doc);
    let pages: Vec<ObjectId> = doc.page_iter().collect();
    for page_id in pages {
        let Ok(parts) = page_content_stream_ids(doc, page_id) else {
            continue;
        };
        if parts.len() < 2 || parts.iter().any(|id| shared.contains(id)) {
            continue;
        }
        let mut whole = Vec::new();
        for id in &parts {
            let part = doc
                .get_object(*id)
                .ok()
                .and_then(|o| o.as_stream().ok())
                .and_then(stored::decoded)
                .ok_or_else(|| unreadable(*id))?;
            whole.extend(part);
            whole.push(b'\n');
            if whole.len() > MAX_PAGE_CONTENT_BYTES {
                break;
            }
        }
        if whole.len() > MAX_PAGE_CONTENT_BYTES {
            continue;
        }
        for id in parts {
            if let Ok(Object::Stream(stream)) = doc.get_object_mut(id) {
                // The first takes the whole; the rest are left empty.
                stream.set_plain_content(std::mem::take(&mut whole));
            }
        }
    }
    Ok(())
}

/// Removes the content under `marks` and returns the new document bytes. See the module
/// documentation for exactly what is guaranteed and refused.
pub fn apply_marks(
    source: &[u8],
    marks: &[RedactMark],
    options: &RedactOptions,
) -> Result<RedactOutcome, RedactError> {
    apply(source, marks, options).map_err(|error| error.located(source, marks))
}

fn apply(
    source: &[u8],
    marks: &[RedactMark],
    options: &RedactOptions,
) -> Result<RedactOutcome, RedactError> {
    let groups = group_by_page(marks)?;
    let mut doc = load_pdf(source).map_err(|e| RedactError::Parse(e.to_string()))?;
    if crate::inspect::is_protected(&doc) {
        return Err(RedactError::Encrypted);
    }
    rebuild::own_annotations(&mut doc);
    fonts::own_resources(&mut doc);
    join_contents(&mut doc)?;
    let off = hidden::off_layers(&doc);
    // What each font showed before anything is removed.
    let before = fonts::census(&doc);
    let pages = doc.get_pages();
    for page in groups.keys() {
        if !pages.contains_key(page) {
            return Err(RedactError::PageOutOfRange(*page));
        }
    }
    // The marked pages, and those with something in a layer that is off.
    let mut work = groups.clone();
    for (page, id) in &pages {
        if !work.contains_key(page) && hidden::page_uses_hidden(&doc, *id, &off)? {
            work.insert(*page, Vec::new());
        }
    }
    let shared = shared_streams(&doc);
    let mut report = RedactReport {
        signatures_invalidated: doc
            .objects
            .values()
            .filter(|o| o.as_dict().is_ok_and(|d| d.has(b"ByteRange")))
            .count(),
        ..RedactReport::default()
    };
    let mut end_depths: BTreeMap<u32, usize> = BTreeMap::new();
    let mut xobjects: BTreeMap<ObjectId, u32> = BTreeMap::new();
    let mut removed: Vec<RemovedText> = Vec::new();
    let unlisted = unlisted_annotations(&doc, &groups, &pages);
    report.annotations_removed = unlisted.len();
    // Annotations under a mark, with the page of the mark.
    let mut under: Vec<(ObjectId, u32)> = unlisted.clone();
    let mut annotations: Vec<ObjectId> = unlisted.into_iter().map(|(id, _)| id).collect();

    let mut pictures = images::Budget::new();
    // Pages whose pictures under marks were all taken on.
    let mut with_pictures = 0usize;
    for (page, rects) in &work {
        let mut plan = plan_page(&doc, *page, rects, options, false, &off, &mut pictures)?;
        if let Some(mut refused) = plan.refused.take() {
            if let RedactError::ImageBudget { pages, .. } = &mut refused {
                *pages = with_pictures;
            }
            return Err(refused);
        }
        with_pictures += usize::from(plan.images > 0);
        if plan.streams.iter().any(|s| shared.contains(&s.id)) {
            return Err(RedactError::SharedContentStream { page: *page });
        }
        report.glyphs_removed += plan.glyphs;
        report.images_removed += plan.images;
        report.paths_removed += plan.paths;
        report.unsupported_removed += plan.unsupported;
        report.annotations_removed += plan.annots.len();
        report.hidden_text_entries_removed += plan.hidden_text;
        // Each run, and all of the page's together: a heading may be several runs.
        let joined = (plan.text.len() > 1).then(|| plan.text.join(" "));
        removed.extend(
            plan.text
                .iter()
                .cloned()
                .chain(joined)
                .map(|text| RemovedText { page: *page, text }),
        );
        xobjects.extend(plan.xobjects.iter().map(|id| (*id, *page)));
        let applied = apply_plan(&mut doc, pages[page], plan, rects, *page)?;
        annotations.extend(applied.annotations);
        under.extend(applied.marked.into_iter().map(|id| (id, *page)));
        end_depths.insert(*page, applied.open);
        report.pages.push(*page);
    }
    // What is no longer shown must not stay in the file because something still names it.
    let edited: Vec<ObjectId> = work.keys().map(|page| pages[page]).collect();
    // A field under a mark is cleared on every widget it has, before any of them goes.
    fields::clear(&mut doc, &under, &mut removed);
    drop_annotations(&mut doc, annotations);
    hidden::keep_shown_appearances(&mut doc);
    hidden::drop_undrawn_forms(&mut doc);
    for page_id in &edited {
        if let Ok(Object::Dictionary(page)) = doc.get_object_mut(*page_id) {
            if page.remove(b"Thumb").is_some() {
                report.sanitized.push("Page/Thumb".to_string());
            }
        }
    }
    if options.sanitize {
        report
            .sanitized
            .extend(rebuild::keep_what_pages_need(&mut doc));
        report.sanitized.sort();
        report.sanitized.dedup();
    }
    report.objects_kept = drop_unused(&mut doc, xobjects, &edited)?;
    hidden::check_other_content(&doc, &off)?;
    doc.prune_objects();
    fonts::scrub(&mut doc, &before)?;
    doc.prune_objects();

    // Check the edited document before anything is painted over it.
    let mut pictures = images::Budget::new();
    for (page, rects) in &work {
        let rects = shrunk(rects);
        let check = plan_page(&doc, *page, &rects, options, false, &off, &mut pictures)?;
        if !check.is_clean() {
            return Err(RedactError::VerificationFailed {
                page: *page,
                what: check.what(),
            });
        }
    }

    if let Some(fill) = options.fill {
        for (page, rects) in &groups {
            add_overlay(&mut doc, pages[page], rects, fill, end_depths[page])?;
        }
    }
    doc.prune_objects();
    stored::canonicalize(&mut doc)?;
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|e| RedactError::Write(e.to_string()))?;

    // And the bytes as written: what a reader will open.
    verify(&bytes, marks, options, &removed)?;
    Ok(RedactOutcome {
        bytes,
        report,
        removed_text: removed,
    })
}

/// A written document cannot be checked from the marks alone: the removed text has to be looked
/// for. Always [`RedactError::NeedsRemovedText`].
///
/// ```
/// use rightkit_pdf::redact::{verify_redacted, RedactError, RedactOptions};
/// let answer = verify_redacted(b"", &[], &RedactOptions::default());
/// assert!(matches!(answer, Err(RedactError::NeedsRemovedText)));
/// ```
#[deprecated(note = "needs the removed text: use verify_redacted_against")]
pub fn verify_redacted(
    _bytes: &[u8],
    _marks: &[RedactMark],
    _options: &RedactOptions,
) -> Result<(), RedactError> {
    Err(RedactError::NeedsRemovedText)
}

/// Re-reads `bytes` and confirms no glyph, image pixel, form, shading or (without a painted box)
/// path remains under `marks`, and that nothing that was there is still in the file unseen: no
/// image, form or pattern that a marked page lists and nothing uses, no annotation or form field
/// under a mark that no page lists, no thumbnail of a marked page. [`apply_marks`] runs this on its
/// own output; hosts can run it on a file they are about to publish. A marked page that cannot be
/// read fails closed.
///
/// Every string and stream of the file is searched for `removed_text`
/// ([`RedactOutcome::removed_text`] of the redaction that made it), and a stream that cannot be
/// decoded, or stores more than it decodes to, fails closed. The text of a marked page
/// must hold at most one number between two shown strings, and with [`RedactOptions::sanitize`]
/// nothing that sanitizing removes may be left.
pub fn verify_redacted_against(
    bytes: &[u8],
    marks: &[RedactMark],
    options: &RedactOptions,
    removed_text: &[RemovedText],
) -> Result<(), RedactError> {
    verify(bytes, marks, options, removed_text).map_err(|error| error.located(bytes, marks))
}

fn verify(
    bytes: &[u8],
    marks: &[RedactMark],
    options: &RedactOptions,
    removed_text: &[RemovedText],
) -> Result<(), RedactError> {
    let mut groups = group_by_page(marks)?;
    for rects in groups.values_mut() {
        *rects = shrunk(rects);
    }
    let mut doc = load_pdf(bytes).map_err(|e| RedactError::Parse(e.to_string()))?;
    if crate::inspect::is_protected(&doc) {
        return Err(RedactError::Encrypted);
    }
    let failed = |page: u32, what: &'static str| RedactError::VerificationFailed { page, what };
    rebuild::own_annotations(&mut doc);
    fonts::own_resources(&mut doc);
    let off = hidden::off_layers(&doc);
    let pages = doc.get_pages();
    let mut work = groups.clone();
    for (page, id) in &pages {
        if !work.contains_key(page) && hidden::page_uses_hidden(&doc, *id, &off)? {
            work.insert(*page, Vec::new());
        }
    }
    let mut pictures = images::Budget::new();
    for (page, rects) in &work {
        let painted = options.fill.is_some();
        let check = plan_page(&doc, *page, rects, options, painted, &off, &mut pictures)?;
        if !check.is_clean() {
            return Err(failed(*page, check.what()));
        }
        let mut ops = check.streams.iter().flat_map(|stream| &stream.ops);
        if ops.any(|op| !runs::is_merged(op)) {
            return Err(failed(*page, "a run written as more than one number"));
        }
    }
    if let Some((_, page)) = unlisted_annotations(&doc, &groups, &pages).first() {
        return Err(failed(*page, "annotation or form field no page lists"));
    }
    let first = groups.keys().next().copied().unwrap_or(1);
    if hidden::keep_shown_appearances(&mut doc) > 0 {
        return Err(failed(first, "an appearance the page does not show"));
    }
    hidden::check_other_content(&doc, &off)?;
    stored::check(&doc)?;
    // Before pruning: what nothing refers to is still in the file.
    let mut appearances = fonts::appearance_text(&doc)?;
    // What a soft mask's group writes is not page text: it is looked for like an appearance.
    appearances.extend(fonts::text_of(&doc, hidden::soft_mask_groups(&doc))?);
    if let Some((page, field)) = fields::repeating(&doc, removed_text)? {
        return Err(RedactError::FieldRepeats { page, field });
    }
    match leftover::find(&doc, removed_text, &appearances) {
        Some(leftover::Left::Text(page)) => {
            return Err(failed(page, "removed text elsewhere in the file"))
        }
        Some(leftover::Left::Unreadable(page)) => {
            return Err(failed(page, "a stream that cannot be searched"))
        }
        None => {}
    }
    doc.prune_objects();
    let mut parsed = Parsed::default();
    let marked: Vec<ObjectId> = groups.keys().map(|page| pages[page]).collect();
    let mut unused = unused_entries(&doc, &marked, &Unwanted::new(), &mut parsed);
    unused.retain(|entry| !entry.unreadable);
    for (page, id) in groups.keys().zip(marked) {
        let thumb = doc.get_object(id).ok().and_then(dict_of);
        if thumb.is_some_and(|dict| dict.has(b"Thumb")) {
            return Err(failed(*page, "thumbnail"));
        }
        let holder = resources_holder(&doc, id);
        let lists = LISTS.map(|kind| holder.and_then(|holder| list_slot(&doc, holder, kind)));
        let mut lists = lists.iter().flatten();
        if lists.any(|slot| unused.iter().any(|entry| entry.slot == *slot)) {
            return Err(failed(*page, "a resource nothing uses"));
        }
    }
    if options.sanitize && !rebuild::keep_what_pages_need(&mut doc).is_empty() {
        let page = groups.keys().next().copied().unwrap_or(1);
        return Err(failed(page, "hidden information that sanitizing removes"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::page_graph_from_bytes;
    use crate::test_fixtures::build_one_page_pdf;
    use lopdf::dictionary;

    fn save(mut doc: Document) -> Vec<u8> {
        let mut out = Vec::new();
        doc.save_to(&mut out).expect("fixture saves");
        out
    }

    fn mark(page: u32, x: f64, y: f64, width: f64, height: f64) -> RedactMark {
        RedactMark {
            id: 1,
            page,
            rect: PdfRect {
                x,
                y,
                width,
                height,
            },
        }
    }

    fn page_text(bytes: &[u8]) -> String {
        let graph = page_graph_from_bytes(bytes, 1).expect("page reads");
        graph
            .islands
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn an_annotation_with_a_non_finite_rect_has_no_known_place() {
        let doc = Document::with_version("1.5");
        let annot = Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Text",
            "Rect" => vec![0.into(), 0.into(), Object::Real(f32::INFINITY), 10.into()],
        });
        assert!(annotation_rect(&doc, &annot).is_none());
        assert!(annotation_rect_is_unknown(&doc, &annot));
        let placed = Object::Dictionary(dictionary! {
            "Subtype" => "Text",
            "Rect" => vec![0.into(), 0.into(), 5.into(), 10.into()],
        });
        assert!(!annotation_rect_is_unknown(&doc, &placed));
    }

    #[test]
    fn a_letter_with_no_finite_position_is_not_reported_redacted() {
        use crate::test_fixtures::custom_page_pdf;
        // Thirty scalings by 10^12 overflow the matrix, so no letter has a position.
        let content = format!(
            "q {}BT /F1 100 Tf 100 500 Td (ABC) Tj ET Q",
            "1000000000000 0 0 1000000000000 0 0 cm ".repeat(30)
        );
        let doc = custom_page_pdf(
            |doc| {
                let font = doc.add_object(dictionary! {
                    "Type" => "Font",
                    "Subtype" => "Type1",
                    "BaseFont" => "Helvetica",
                    "Encoding" => "WinAnsiEncoding",
                });
                vec![("F1", font)]
            },
            &[content.as_bytes()],
            false,
        );
        let bytes = save(doc);
        let outcome = apply_marks(
            &bytes,
            &[mark(1, 0.0, 0.0, 612.0, 792.0)],
            &RedactOptions::default(),
        );
        assert!(outcome.is_err(), "reported as redacted");
    }

    #[test]
    fn redaction_reads_a_referenced_width_like_a_direct_one() {
        use crate::test_fixtures::custom_page_pdf;
        let redacted = |referenced: bool| -> Result<String, String> {
            let mut doc = custom_page_pdf(
                |doc| {
                    let middle = if referenced {
                        Object::Reference(doc.add_object(Object::Integer(900)))
                    } else {
                        Object::Integer(900)
                    };
                    let font = doc.add_object(dictionary! {
                        "Type" => "Font",
                        "Subtype" => "Type1",
                        "BaseFont" => "Helvetica",
                        "Encoding" => "WinAnsiEncoding",
                        "FirstChar" => 65,
                        "LastChar" => 67,
                        "Widths" => vec![900.into(), middle, 900.into()],
                    });
                    vec![("F1", font)]
                },
                &[b"BT /F1 100 Tf 100 500 Td (ABC) Tj ET"],
                false,
            );
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).map_err(|e| e.to_string())?;
            // The third letter starts at x = 100 + 2 * 90.
            let mark = RedactMark {
                id: 1,
                page: 1,
                rect: PdfRect {
                    x: 300.0,
                    y: 500.0,
                    width: 50.0,
                    height: 60.0,
                },
            };
            let outcome = apply_marks(&bytes, &[mark], &RedactOptions::default())
                .map_err(|e| e.to_string())?;
            let graph = page_graph_from_bytes(&outcome.bytes, 1).map_err(|e| e.to_string())?;
            Ok(graph.islands.iter().map(|i| i.text.as_str()).collect())
        };
        let direct = redacted(false);
        assert!(
            direct.as_ref().is_ok_and(|text| !text.contains('C')),
            "{direct:?}"
        );
        assert_eq!(redacted(true), direct);
    }

    #[test]
    fn marks_validate_and_clear() {
        let mut marks = RedactMarks::new();
        assert!(marks
            .add(
                1,
                PdfRect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 5.0
                }
            )
            .is_err());
        let rect = PdfRect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        let a = marks.add(1, rect).unwrap();
        let _b = marks.add(2, rect).unwrap();
        assert!(marks.remove(a));
        assert!(!marks.remove(a));
        assert_eq!(marks.clear_page(2), 1);
        assert!(marks.is_empty());
    }

    #[test]
    fn cuts_the_text_under_a_mark_and_keeps_the_rest_in_place() {
        // Helvetica 12 pt from x = 72: "Hello " ends at about 102.7 pt, "World" follows.
        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (Hello World) Tj ET",
        ));
        let outcome = apply_marks(
            &source,
            &[mark(1, 100.0, 695.0, 100.0, 20.0)],
            &RedactOptions::default(),
        )
        .expect("redaction applies");
        assert!(outcome.report.glyphs_removed >= 5);
        let text = page_text(&outcome.bytes);
        assert!(text.contains("Hello"), "kept text: {text}");
        assert!(!text.contains("World"), "removed text: {text}");
        // The bytes of the removed word are not in any stream either.
        let doc = load_pdf(&outcome.bytes).unwrap();
        let raw: Vec<u8> = doc
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .flat_map(|s| s.decompressed_content().unwrap_or_default())
            .collect();
        assert!(!raw.windows(5).any(|w| w == b"World"));
    }

    #[test]
    fn text_outside_every_mark_is_untouched() {
        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (Keep) Tj ET BT /F1 12 Tf 72 100 Td (Drop) Tj ET",
        ));
        let outcome = apply_marks(
            &source,
            &[mark(1, 60.0, 90.0, 200.0, 30.0)],
            &RedactOptions::default(),
        )
        .unwrap();
        let text = page_text(&outcome.bytes);
        assert!(text.contains("Keep") && !text.contains("Drop"), "{text}");
    }

    #[test]
    fn quote_operators_are_expanded_not_refused() {
        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 14 TL 72 700 Td (Line one) Tj (Secret) ' ET",
        ));
        // The second line sits one leading (14 pt) below the first.
        let outcome = apply_marks(
            &source,
            &[mark(1, 60.0, 680.0, 200.0, 12.0)],
            &RedactOptions::default(),
        )
        .unwrap();
        let text = page_text(&outcome.bytes);
        assert!(
            text.contains("Line one") && !text.contains("Secret"),
            "{text}"
        );
    }

    /// Draws `/Im0` over 200..300 in both directions, which [`image_mark`] hits.
    const DRAWN: &[u8] = b"q 100 0 0 100 200 200 cm /Im0 Do Q";

    fn image_mark() -> [RedactMark; 1] {
        [mark(1, 250.0, 250.0, 20.0, 20.0)]
    }

    /// An image whose pixels read `SECRETPX`, with a soft mask that reads `SOFTMASK`.
    fn add_image(doc: &mut Document) -> ObjectId {
        let gray = |pixels: &[u8]| {
            Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image", "Width" => 8, "Height" => 1,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
                },
                pixels.to_vec(),
            )
        };
        let mask = doc.add_object(gray(b"SOFTMASK"));
        let mut image = gray(b"SECRETPX");
        image.dict.set("SMask", mask);
        doc.add_object(image)
    }

    fn set_xobjects(doc: &mut Document, xobjects: Dictionary) {
        set_list(doc, "XObject", xobjects);
    }

    fn set_list(doc: &mut Document, kind: &str, list: Dictionary) {
        let page_id = *doc.get_pages().get(&1).unwrap();
        let page = doc.get_object(page_id).unwrap().as_dict().unwrap();
        let resources_id = page.get(b"Resources").unwrap().as_reference().unwrap();
        let resources = doc.get_object_mut(resources_id).unwrap();
        resources.as_dict_mut().unwrap().set(kind, list);
    }

    /// A page that shares the first page's resources.
    fn add_page(doc: &mut Document, content: &[u8]) {
        let first = *doc.get_pages().get(&1).unwrap();
        let mut page = doc.get_object(first).unwrap().as_dict().unwrap().clone();
        let content = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
        page.set("Contents", content);
        let parent = page.get(b"Parent").unwrap().as_reference().unwrap();
        let page = doc.add_object(page);
        let pages = doc.get_object_mut(parent).unwrap().as_dict_mut().unwrap();
        pages.set(
            "Kids",
            vec![Object::Reference(first), Object::Reference(page)],
        );
        pages.set("Count", 2);
    }

    /// A form that draws `image` from its own resources.
    fn add_form(doc: &mut Document, image: ObjectId) -> ObjectId {
        let bbox: Vec<Object> = [0, 0, 50, 50].map(Object::Integer).into();
        doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox,
                "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => image } },
            },
            b"/Im1 Do".to_vec(),
        ))
    }

    /// Is `needle` in any string or decoded stream of the file, reachable or not?
    fn holds(bytes: &[u8], needle: &[u8]) -> bool {
        fn within(object: &Object, needle: &[u8]) -> bool {
            let has = |bytes: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
            match object {
                Object::String(text, _) => has(text),
                Object::Name(name) => has(name),
                Object::Array(items) => items.iter().any(|o| within(o, needle)),
                Object::Dictionary(dict) => dict.iter().any(|(_, o)| within(o, needle)),
                Object::Stream(stream) => {
                    stream.dict.iter().any(|(_, o)| within(o, needle))
                        || has(&stream.content)
                        || stream.decompressed_content().is_ok_and(|b| has(&b))
                }
                _ => false,
            }
        }
        let doc = load_pdf(bytes).unwrap();
        let found = doc.objects.values().any(|o| within(o, needle));
        found
    }

    fn redacted(doc: Document, marks: &[RedactMark]) -> RedactOutcome {
        apply_marks(&save(doc), marks, &RedactOptions::default()).expect("redaction applies")
    }

    #[test]
    fn an_image_under_a_mark_is_removed_and_the_object_pruned() {
        let mut doc = build_one_page_pdf(DRAWN);
        let image = add_image(&mut doc);
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        let outcome = redacted(doc, &image_mark());
        assert_eq!(outcome.report.images_removed, 1);
        assert_eq!(outcome.report.objects_kept, 0);
        assert!(!holds(&outcome.bytes, b"SECRETPX"));
        assert!(!holds(&outcome.bytes, b"SOFTMASK"));
    }

    #[test]
    fn a_removed_image_leaves_every_list_that_no_longer_draws_it() {
        // A second page and an undrawn form name the same image.
        let mut doc = build_one_page_pdf(DRAWN);
        let image = add_image(&mut doc);
        let form = add_form(&mut doc, image);
        set_xobjects(&mut doc, dictionary! { "Im0" => image, "Fm0" => form });
        add_page(&mut doc, b"");
        let outcome = redacted(doc, &image_mark());
        assert_eq!(outcome.report.objects_kept, 0);
        assert!(!holds(&outcome.bytes, b"SECRETPX"));
    }

    #[test]
    fn an_image_still_drawn_outside_the_mark_stays_and_is_reported() {
        let same_page = [DRAWN, b" q 50 0 0 50 400 600 cm /Im0 Do Q"].concat();
        let in_a_form = [DRAWN, b" /Fm0 Do"].concat();
        for (first, second) in [
            (&same_page[..], &b""[..]),
            (&in_a_form[..], &b""[..]),
            (DRAWN, DRAWN),
        ] {
            let mut doc = build_one_page_pdf(first);
            let image = add_image(&mut doc);
            let form = add_form(&mut doc, image);
            set_xobjects(&mut doc, dictionary! { "Im0" => image, "Fm0" => form });
            add_page(&mut doc, second);
            let outcome = redacted(doc, &image_mark());
            assert_eq!(outcome.report.images_removed, 1);
            assert_eq!(outcome.report.objects_kept, 1);
            assert!(holds(&outcome.bytes, b"SECRETPX"));
        }
    }

    #[test]
    fn a_file_that_still_lists_an_undrawn_image_is_refused_and_can_be_redacted_again() {
        // What an earlier version wrote: the operator is gone, the image is not. A second page
        // lists it in resources of its own.
        let mut doc = build_one_page_pdf(b"");
        let image = add_image(&mut doc);
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        add_page(&mut doc, b"");
        let second = *doc.get_pages().get(&2).unwrap();
        let page = doc.get_object_mut(second).unwrap().as_dict_mut().unwrap();
        let own = dictionary! { "XObject" => dictionary! { "Im9" => image } };
        page.set("Resources", own);
        let old = save(doc);
        let options = RedactOptions::default();
        assert!(matches!(
            verify_redacted_against(&old, &image_mark(), &options, &[]),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));
        let again = apply_marks(&old, &image_mark(), &options).unwrap();
        assert!(!holds(&again.bytes, b"SECRETPX"));
    }

    /// Every way a visible object is used without a `Do` of its own name on the page.
    #[test]
    fn what_is_still_visible_stays_although_the_page_does_not_draw_it_by_name() {
        let mut doc =
            build_one_page_pdf(&[DRAWN, b" /Fm0 Do q 9 0 0 9 400 600 cm /Im1 Do Q"].concat());
        let removed = add_image(&mut doc);
        let other = |doc: &mut Document, pixels: &[u8]| {
            let id = add_image(doc);
            let image = doc.get_object_mut(id).unwrap().as_stream_mut().unwrap();
            image.content = pixels.to_vec();
            image.dict.remove(b"SMask");
            id
        };
        let mask = other(&mut doc, b"SHOWMASK");
        let masked = other(&mut doc, b"SHOWIMG1");
        let image = doc.get_object_mut(masked).unwrap().as_stream_mut().unwrap();
        image.dict.set("SMask", mask);
        // The form has no resources of its own: it draws the page's `/Im2`.
        let in_form = other(&mut doc, b"SHOWIMG2");
        let form = add_form(&mut doc, in_form);
        let stream = doc.get_object_mut(form).unwrap().as_stream_mut().unwrap();
        stream.dict.remove(b"Resources");
        stream.content = b"/Im2 Do".to_vec();
        set_xobjects(
            &mut doc,
            dictionary! {
                "Im0" => removed, "Im1" => masked, "Im2" => in_form, "Fm0" => form, "Mask" => mask,
            },
        );
        let outcome = redacted(doc, &image_mark());
        assert!(!holds(&outcome.bytes, b"SECRETPX"));
        for pixels in [&b"SHOWMASK"[..], b"SHOWIMG1", b"SHOWIMG2"] {
            assert!(holds(&outcome.bytes, pixels), "{pixels:?}");
        }
        assert_eq!(outcome.report.objects_kept, 0);
    }

    #[test]
    fn an_image_behind_undrawn_forms_leaves_with_them() {
        let mut doc = build_one_page_pdf(DRAWN);
        let image = add_image(&mut doc);
        let inner = add_form(&mut doc, image);
        let outer = add_form(&mut doc, inner);
        set_xobjects(&mut doc, dictionary! { "Im0" => image, "Fm0" => outer });
        let outcome = redacted(doc, &image_mark());
        assert!(!holds(&outcome.bytes, b"SECRETPX"));
    }

    #[test]
    fn an_image_in_a_removed_form_leaves_the_other_pages_lists() {
        let mut doc = build_one_page_pdf(b"/Fm0 Do");
        let image = add_image(&mut doc);
        let form = add_form(&mut doc, image);
        set_xobjects(&mut doc, dictionary! { "Fm0" => form });
        add_page(&mut doc, b"");
        let second = *doc.get_pages().get(&2).unwrap();
        let page = doc.get_object_mut(second).unwrap().as_dict_mut().unwrap();
        let own = dictionary! { "XObject" => dictionary! { "Im0" => image } };
        page.set("Resources", own);
        let options = RedactOptions {
            remove_unsupported: true,
            ..RedactOptions::default()
        };
        let marks = [mark(1, 10.0, 10.0, 10.0, 10.0)];
        let outcome = apply_marks(&save(doc), &marks, &options).unwrap();
        assert!(!holds(&outcome.bytes, b"SECRETPX"));
    }

    #[test]
    fn a_page_whose_operands_cross_its_streams_does_not_stop_the_redaction() {
        let mut doc = build_one_page_pdf(DRAWN);
        let image = add_image(&mut doc);
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        add_page(&mut doc, b"q 50 0 0 50 10");
        let second = *doc.get_pages().get(&2).unwrap();
        let rest = doc.add_object(Stream::new(dictionary! {}, b"10 cm /Im0 Do Q".to_vec()));
        let page = doc.get_object_mut(second).unwrap().as_dict_mut().unwrap();
        let first = page.get(b"Contents").unwrap().clone();
        page.set("Contents", vec![first, Object::Reference(rest)]);
        let outcome = redacted(doc, &image_mark());
        assert_eq!(outcome.report.objects_kept, 1);
        assert!(holds(&outcome.bytes, b"SECRETPX"));
    }

    #[test]
    fn a_pattern_leaves_with_the_last_path_painted_with_it() {
        const FILL: &str = "/Pattern cs /P0 scn 100 100 50 50 re f";
        const TEXT: &str = "/Pattern cs /P0 scn BT /F1 12 Tf 100 100 Td (Secret) Tj";
        for (content, stays) in [
            (FILL.to_string(), false),
            (format!("{FILL} 0 g 400 400 50 50 re f"), false),
            (format!("{FILL} 400 400 50 50 re f"), true),
            (format!("{TEXT} ET"), false),
            (format!("{TEXT} 0 300 Td (Shown) Tj ET"), true),
        ] {
            let mut doc = build_one_page_pdf(content.as_bytes());
            let image = add_image(&mut doc);
            let pattern = add_form(&mut doc, image);
            let tile = doc
                .get_object_mut(pattern)
                .unwrap()
                .as_stream_mut()
                .unwrap();
            tile.dict.remove(b"Subtype");
            tile.dict.set("Type", "Pattern");
            tile.dict.set("PatternType", 1);
            set_list(&mut doc, "Pattern", dictionary! { "P0" => pattern });
            // A second page lists the pattern in resources of its own and does not use it.
            add_page(&mut doc, b"");
            let second = *doc.get_pages().get(&2).unwrap();
            let page = doc.get_object_mut(second).unwrap().as_dict_mut().unwrap();
            let own = dictionary! { "Pattern" => dictionary! { "P9" => pattern } };
            page.set("Resources", own);
            let outcome = redacted(doc, &[mark(1, 90.0, 90.0, 80.0, 80.0)]);
            assert!(outcome.report.paths_removed + outcome.report.glyphs_removed > 0);
            assert_eq!(holds(&outcome.bytes, b"SECRETPX"), stays, "{content}");
        }
    }

    #[test]
    fn a_thumbnail_of_a_marked_page_leaves_without_sanitize_too() {
        let mut doc = build_one_page_pdf(b"");
        let thumb = add_image(&mut doc);
        let page_id = *doc.get_pages().get(&1).unwrap();
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        page.set("Thumb", thumb);
        let source = save(doc);
        let options = RedactOptions {
            sanitize: false,
            ..RedactOptions::default()
        };
        assert!(verify_redacted_against(&source, &image_mark(), &options, &[]).is_err());
        let outcome = apply_marks(&source, &image_mark(), &options).unwrap();
        assert!(!holds(&outcome.bytes, b"SECRETPX"));
    }

    #[test]
    fn a_note_leaves_with_its_popup_and_a_popup_does_not_keep_one() {
        let marks = [mark(1, 100.0, 100.0, 50.0, 20.0)];
        let options = RedactOptions::default();
        for listed in [true, false] {
            let mut doc = build_one_page_pdf(b"");
            let page_id = *doc.get_pages().get(&1).unwrap();
            let popup = doc.new_object_id();
            let rect = |rect: [i64; 4]| Vec::from(rect.map(Object::Integer));
            let note = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Text", "Rect" => rect([100, 100, 120, 120]),
                "Contents" => Object::string_literal("Secret"), "Popup" => popup,
            });
            doc.set_object(
                popup,
                dictionary! {
                    "Type" => "Annot", "Subtype" => "Popup", "Rect" => rect([400, 400, 500, 500]),
                    "Parent" => note,
                },
            );
            let mut annots = vec![Object::Reference(popup)];
            if listed {
                annots.push(Object::Reference(note));
            }
            let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
            page.set("Annots", annots);
            let source = save(doc);
            assert!(verify_redacted_against(&source, &marks, &options, &[]).is_err());
            let outcome = apply_marks(&source, &marks, &options).unwrap();
            assert_eq!(outcome.report.annotations_removed, 1);
            assert!(!holds(&outcome.bytes, b"Secret"));
            assert!(!holds(&outcome.bytes, b"Popup"));
        }
    }

    /// A page with one text field, shown by a widget at each of `rects`. Its value, default value,
    /// XFA copy and appearances read `Secret`. Without `on_page` the page does not list the widgets.
    fn with_field(rects: &[[i64; 4]], on_page: bool) -> Vec<u8> {
        let mut doc = build_one_page_pdf(b"");
        let page_id = *doc.get_pages().get(&1).unwrap();
        let field = doc.new_object_id();
        let widgets: Vec<Object> = rects
            .iter()
            .map(|rect| {
                let look = doc.add_object(Stream::new(
                    dictionary! { "Type" => "XObject", "Subtype" => "Form" },
                    b"BT (Secret) Tj ET".to_vec(),
                ));
                let rect: Vec<Object> = rect.map(Object::Integer).into();
                Object::Reference(doc.add_object(dictionary! {
                    "Type" => "Annot", "Subtype" => "Widget", "Rect" => rect, "P" => page_id,
                    "Parent" => field, "AP" => dictionary! { "N" => look },
                }))
            })
            .collect();
        doc.set_object(
            field,
            dictionary! {
                "FT" => "Tx", "T" => Object::string_literal("name"), "Kids" => widgets.clone(),
                "V" => Object::string_literal("Secret"),
                "DV" => Object::string_literal("Secret"),
            },
        );
        let xfa = doc.add_object(Stream::new(dictionary! {}, b"<v>Secret</v>".to_vec()));
        let form = dictionary! { "Fields" => vec![Object::Reference(field)], "XFA" => xfa };
        doc.catalog_mut().unwrap().set("AcroForm", form);
        if on_page {
            let page = doc.get_object_mut(page_id).unwrap();
            page.as_dict_mut().unwrap().set("Annots", widgets);
        }
        save(doc)
    }

    #[test]
    fn a_form_field_leaves_with_its_last_widget_value_and_all() {
        let marks = [mark(1, 100.0, 100.0, 50.0, 20.0)];
        let options = RedactOptions::default();
        let source = with_field(&[[100, 100, 150, 120]], true);
        assert!(holds(&source, b"Secret"));
        let outcome = apply_marks(&source, &marks, &options).unwrap();
        assert_eq!(outcome.report.annotations_removed, 1);
        assert!(!holds(&outcome.bytes, b"Secret"));

        // A second widget clear of the mark stays, and shows nothing of the field.
        let source = with_field(&[[100, 100, 150, 120], [100, 400, 150, 420]], true);
        let outcome = apply_marks(&source, &marks, &options).unwrap();
        assert_eq!(outcome.report.annotations_removed, 1);
        assert!(!holds(&outcome.bytes, b"Secret"));
    }

    #[test]
    fn a_field_leaves_although_a_widget_no_page_shows_or_a_broken_tree_holds_it() {
        let marks = [mark(1, 100.0, 100.0, 50.0, 20.0)];
        let source = with_field(&[[100, 100, 150, 120], [100, 400, 150, 420]], true);
        let mut doc = load_pdf(&source).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        let first = page.get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        page.set("Annots", vec![first.clone()]);
        for object in doc.objects.values_mut() {
            let Ok(dict) = object.as_dict_mut() else {
                continue;
            };
            let widget = Object::Name(b"Widget".to_vec());
            if dict.get(b"Subtype").is_ok_and(|kind| *kind == widget) {
                dict.remove(b"Parent");
            }
            if let Ok(Object::Array(kids)) = dict.get_mut(b"Kids") {
                if kids.contains(&first) {
                    kids.push(first.clone());
                }
            }
        }
        let outcome = redacted(doc, &marks);
        assert!(!holds(&outcome.bytes, b"Secret"));
    }

    #[test]
    fn a_file_whose_form_still_names_a_removed_widget_is_refused_and_can_be_redacted_again() {
        let marks = [mark(1, 100.0, 100.0, 50.0, 20.0)];
        let options = RedactOptions::default();
        let old = with_field(&[[100, 100, 150, 120]], false);
        assert!(matches!(
            verify_redacted_against(&old, &marks, &options, &[]),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));
        let again = apply_marks(&old, &marks, &options).unwrap();
        assert!(!holds(&again.bytes, b"Secret"));
    }

    #[test]
    fn a_covered_path_is_removed() {
        let source = save(build_one_page_pdf(b"0.5 g 100 100 50 50 re f"));
        let outcome = apply_marks(
            &source,
            &[mark(1, 90.0, 90.0, 80.0, 80.0)],
            &RedactOptions::default(),
        )
        .unwrap();
        assert_eq!(outcome.report.paths_removed, 1);
    }

    #[test]
    fn text_that_cannot_be_placed_refuses_the_page() {
        // No `Tf`: the walker has no font, so where the text sits is unknown.
        let source = save(build_one_page_pdf(b"BT 72 700 Td (x) Tj ET"));
        let error = apply_marks(
            &source,
            &[mark(1, 0.0, 0.0, 10.0, 10.0)],
            &RedactOptions::default(),
        )
        .unwrap_err();
        assert!(
            matches!(error, RedactError::UnlocatableText { page: 1 }),
            "{error}"
        );
    }

    #[test]
    fn a_form_under_a_mark_is_refused_unless_removal_is_allowed() {
        let mut doc = build_one_page_pdf(b"/Fm0 Do");
        let form = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => Object::Array(vec![Object::Integer(0), Object::Integer(0), Object::Integer(100), Object::Integer(100)]),
            },
            b"0 0 50 50 re f".to_vec(),
        ));
        let page_id = *doc.get_pages().get(&1).unwrap();
        let resources_id = doc
            .get_object(page_id)
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_reference()
            .unwrap();
        if let Ok(Object::Dictionary(resources)) = doc.get_object_mut(resources_id) {
            resources.set("XObject", dictionary! { "Fm0" => form });
        }
        let source = save(doc);
        let marks = [mark(1, 10.0, 10.0, 10.0, 10.0)];
        let error = apply_marks(&source, &marks, &RedactOptions::default()).unwrap_err();
        assert!(matches!(
            error,
            RedactError::UnsupportedContent {
                kind: "form XObject",
                ..
            }
        ));
        let allowed = RedactOptions {
            remove_unsupported: true,
            ..RedactOptions::default()
        };
        let outcome = apply_marks(&source, &marks, &allowed).unwrap();
        assert_eq!(outcome.report.unsupported_removed, 1);
        assert!(!holds(&outcome.bytes, b"0 0 50 50 re"));
    }

    /// A heading at the top of the page and a bookmark for it, with a link and a named destination.
    fn with_bookmark(title: &str) -> Document {
        let mut doc = build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (Project Falcon) Tj ET BT /F1 12 Tf 72 100 Td (Appendix) Tj ET",
        );
        let page_id = *doc.get_pages().get(&1).unwrap();
        let dest: Vec<Object> = vec![Object::Reference(page_id), "Fit".into()];
        let outlines = doc.new_object_id();
        let item = doc.add_object(dictionary! {
            "Title" => lopdf::text_string(title), "Parent" => outlines, "Dest" => dest.clone(),
        });
        doc.set_object(
            outlines,
            dictionary! { "Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1 },
        );
        let rect: Vec<Object> = [400, 400, 450, 420].map(Object::Integer).into();
        let link = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => rect,
            "Dest" => Object::string_literal("project-falcon"),
        });
        let names: Vec<Object> = vec![
            Object::string_literal("project-falcon"),
            Object::Array(dest),
        ];
        let tree = dictionary! { "Names" => names };
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        page.set("Annots", vec![Object::Reference(link)]);
        let catalog = doc.catalog_mut().unwrap();
        catalog.set("Outlines", outlines);
        catalog.set("Names", dictionary! { "Dests" => tree });
        doc
    }

    fn heading_mark() -> [RedactMark; 1] {
        [mark(1, 60.0, 690.0, 200.0, 30.0)]
    }

    fn holds_in_any_spelling(bytes: &[u8], word: &str) -> bool {
        let utf16: Vec<u8> = word.encode_utf16().flat_map(u16::to_be_bytes).collect();
        holds(bytes, word.as_bytes()) || holds(bytes, &utf16)
    }

    #[test]
    fn a_bookmark_of_a_redacted_heading_is_nowhere_in_the_saved_file() {
        // An ASCII title, and one written as a UTF-16BE hex string, both in object streams.
        for title in ["Project Falcon", "Project Falcon \u{2014} overview"] {
            let mut source = Vec::new();
            with_bookmark(title).save_modern(&mut source).unwrap();
            let outcome = apply_marks(&source, &heading_mark(), &RedactOptions::default()).unwrap();
            for word in ["Falcon", "falcon", "Project"] {
                assert!(!holds_in_any_spelling(&outcome.bytes, word), "{word}");
            }
            assert!(outcome.report.sanitized.contains(&"Outlines".to_string()));
            // The link still goes where it went.
            let doc = load_pdf(&outcome.bytes).unwrap();
            assert!(doc.objects.values().any(|o| o
                .as_dict()
                .is_ok_and(|d| d.get(b"Dest").is_ok_and(|dest| dest.as_array().is_ok()))));
        }
    }

    #[test]
    fn verification_finds_removed_text_in_any_string_or_stream() {
        let marks = heading_mark();
        let kept = RedactOptions {
            sanitize: false,
            ..RedactOptions::default()
        };
        // Without sanitizing, the bookmark stays, so nothing is returned.
        let source = save(with_bookmark("PROJECT FALCON"));
        assert!(matches!(
            apply_marks(&source, &marks, &kept),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));

        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (Project Falcon) Tj ET",
        ));
        let clean = apply_marks(&source, &marks, &RedactOptions::default()).unwrap();
        let text = &clean.removed_text;
        verify_redacted_against(&clean.bytes, &marks, &RedactOptions::default(), text)
            .expect("clean output passes");

        // The same text in a stream under an entry of no known meaning; only the search sees it.
        let check = RedactOptions {
            sanitize: false,
            ..RedactOptions::default()
        };
        for payload in [
            &b"Falcon"[..],
            b"<FEFF00460061006C0063006F006E>",
            b"(Fal\\143on)",
            b"\0F\0a\0l\0c\0o\0n",
            b"<x>F&#97;lcon</x>",
        ] {
            let mut doc = load_pdf(&clean.bytes).unwrap();
            let padded = [payload, &[b' '; 200]].concat();
            let mut stream = Stream::new(dictionary! {}, padded);
            stream.compress().unwrap();
            let stream = doc.add_object(stream);
            doc.catalog_mut().unwrap().set("Unheard", stream);
            assert!(verify_redacted_against(&save(doc), &marks, &check, text).is_err());
        }
    }

    /// A redacted copy of a page that read `Project Falcon`, both words removed.
    fn without_falcon() -> RedactOutcome {
        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (Project Falcon) Tj ET",
        ));
        apply_marks(&source, &heading_mark(), &RedactOptions::default()).unwrap()
    }

    #[test]
    fn a_stream_that_only_calls_itself_the_index_is_searched_like_the_rest() {
        let clean = without_falcon();
        let check = RedactOptions {
            sanitize: false,
            ..RedactOptions::default()
        };
        // Short of the whole run, in another case or spelled in hex.
        for payload in [&b"falcon"[..], b"FALCON", b"<46616c636f6e>"] {
            let mut doc = load_pdf(&clean.bytes).unwrap();
            let stream = Stream::new(dictionary! { "Type" => "XRex" }, payload.to_vec());
            let stream = doc.add_object(stream);
            doc.catalog_mut().unwrap().set("Unheard", stream);
            // The writer leaves out a stream that says it is an index: name it one afterwards.
            let mut bytes = save(doc);
            let at = bytes
                .windows(10)
                .position(|window| window == b"/Type/XRex")
                .expect("written by the writer");
            bytes[at..at + 10].copy_from_slice(b"/Type/XRef");
            let answer =
                verify_redacted_against(&bytes, &heading_mark(), &check, &clean.removed_text);
            assert!(
                matches!(answer, Err(RedactError::VerificationFailed { page: 1, .. })),
                "{payload:?}: {answer:?}"
            );
        }
    }

    #[test]
    fn the_files_own_index_is_its_entries_and_nothing_refers_to_it() {
        let clean = without_falcon();
        let doc = load_pdf(&clean.bytes).unwrap();
        let own = stored::own_index(&doc).expect("the index that startxref names");

        let mut held = doc.clone();
        held.catalog_mut().unwrap().set("Held", own);
        assert_eq!(stored::own_index(&held), None);

        // The same file with a word after the index's entries.
        let find = |bytes: &[u8], wanted: &[u8]| {
            bytes
                .windows(wanted.len())
                .position(|window| window == wanted)
                .expect("written by the writer")
        };
        let at = doc.xref_start + find(&clean.bytes[doc.xref_start..], b"/Length ") + 8;
        let digits = clean.bytes[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let length: usize = std::str::from_utf8(&clean.bytes[at..at + digits])
            .unwrap()
            .parse()
            .unwrap();
        let end = clean
            .bytes
            .windows(10)
            .rposition(|window| window == b"\nendstream")
            .unwrap();
        let mut bytes = clean.bytes.clone();
        bytes.splice(end..end, *b"falcon");
        bytes.splice(at..at + digits, (length + 6).to_string().into_bytes());
        assert_eq!(stored::own_index(&load_pdf(&bytes).unwrap()), None);
        assert!(verify_redacted_against(
            &bytes,
            &heading_mark(),
            &RedactOptions::default(),
            &clean.removed_text
        )
        .is_err());
    }

    /// The second page is not marked: its parts are joined all the same.
    #[test]
    fn a_content_part_that_cannot_be_read_refuses_the_redaction_on_any_page() {
        for indirect_parameters in [false, true] {
            let mut doc = build_one_page_pdf(b"");
            add_page(&mut doc, b"");
            let mut part = Stream::new(
                dictionary! {},
                [&b"0 0 9 9 re f"[..], &[b' '; 200]].concat(),
            );
            part.compress().unwrap();
            if indirect_parameters {
                let parameters = doc.add_object(dictionary! { "Predictor" => 1 });
                part.dict.set("DecodeParms", parameters);
            } else {
                let filter = doc.add_object(Object::Name(b"FlateDecode".to_vec()));
                part.dict.set("Filter", filter);
            }
            let part = doc.add_object(part);
            let other = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
            let second = *doc.get_pages().get(&2).unwrap();
            let page = doc.get_object_mut(second).unwrap().as_dict_mut().unwrap();
            page.set("Contents", vec![part.into(), Object::Reference(other)]);
            let marks = [mark(1, 10.0, 10.0, 10.0, 10.0)];
            let error = apply_marks(&save(doc), &marks, &RedactOptions::default())
                .expect_err("a part that cannot be read");
            assert!(
                matches!(error, RedactError::UnreadableStream { page: 2, .. }),
                "{error}"
            );
        }
    }

    #[test]
    fn text_still_shown_elsewhere_does_not_stop_a_redaction() {
        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (Falcon) Tj ET BT /F1 12 Tf 72 100 Td (Falcon) Tj ET",
        ));
        let outcome = apply_marks(&source, &heading_mark(), &RedactOptions::default()).unwrap();
        assert!(page_text(&outcome.bytes).contains("Falcon"));
    }

    #[test]
    fn a_removed_run_is_one_number_whatever_drew_it() {
        // Helvetica 12 pt from x = 72: "Pay " ends at 96.01; "mi" and "wr" both end at 108.67.
        let marks = [mark(1, 96.5, 695.0, 11.5, 20.0)];
        let redact = |content: &str| {
            apply_marks(
                &save(build_one_page_pdf(content.as_bytes())),
                &marks,
                &RedactOptions::default(),
            )
            .unwrap()
            .bytes
        };
        let drawn = |a: &str, b: &str, wa: f64, wb: f64| {
            let x = 96.012 + wa;
            [
                format!("BT /F1 12 Tf 72 700 Td (Pay {a}{b} now) Tj ET"),
                format!("BT /F1 12 Tf 72 700 Td (Pay ) Tj ({a}) Tj ({b}) Tj ( now) Tj ET"),
                format!(
                    "BT /F1 12 Tf 72 700 Td (Pay ) Tj 24.012 0 Td ({a}) Tj {wa} 0 Td ({b}) Tj \
                     {wb} 0 Td ( now) Tj ET"
                ),
                format!(
                    "BT /F1 12 Tf 72 700 Td (Pay ) Tj ET q BT /F1 12 Tf 96.012 700 Td ({a}) Tj \
                     ET Q q BT /F1 12 Tf {x} 700 Td ({b}) Tj ET Q BT /F1 12 Tf 108.672 700 Td \
                     ( now) Tj ET"
                ),
            ]
        };
        let first = drawn("m", "i", 9.996, 2.664);
        let second = drawn("w", "r", 8.664, 3.996);
        for (first, second) in first.iter().zip(&second) {
            let bytes = redact(first);
            assert!(page_text(&bytes).contains("now"), "{first}");
            assert_eq!(bytes, redact(second), "{first}");
        }
        // A run written as two numbers is refused.
        let spelled = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td [(Pay ) -833 -222 ( now)] TJ ET",
        ));
        assert!(matches!(
            verify_redacted_against(&spelled, &marks, &RedactOptions::default(), &[]),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));
    }

    #[test]
    fn a_removed_run_at_the_end_of_a_line_leaves_no_number() {
        let marks = [mark(1, 96.5, 695.0, 200.0, 20.0)];
        let redact = |word: &str| {
            let content = format!("BT /F1 12 Tf 72 700 Td (Pay {word}) Tj ET");
            let source = save(build_one_page_pdf(content.as_bytes()));
            apply_marks(&source, &marks, &RedactOptions::default())
                .unwrap()
                .bytes
        };
        assert_eq!(redact("mi"), redact("wwwwwwww"));
    }

    /// A page with a heading and a form field under marks, and one marker (`row-…`) in each place
    /// a sanitized copy leaves out.
    fn with_everything() -> (Vec<u8>, [RedactMark; 2]) {
        let mut doc = build_one_page_pdf(
            b"/Span <</ActualText (row-inline)>> DP q 10 0 0 10 10 10 cm /Im0 Do Q \
              /P /Prop BDC 0 0 1 1 re n EMC BT /F1 12 Tf 72 700 Td (Heading) Tj ET",
        );
        add_page(&mut doc, b"");
        let page_id = *doc.get_pages().get(&1).unwrap();
        let second = *doc.get_pages().get(&2).unwrap();
        let text = Object::string_literal;
        let script = |marker: &str| {
            dictionary! { "S" => "JavaScript", "JS" => Object::string_literal(marker) }
        };
        let stream = |doc: &mut Document, marker: &str| {
            doc.add_object(Stream::new(dictionary! {}, marker.as_bytes().to_vec()))
        };

        let root = doc.new_object_id();
        let element = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => root,
            "ActualText" => text("row-structure"), "Alt" => text("row-alt"),
        });
        doc.set_object(
            root,
            dictionary! { "Type" => "StructTreeRoot", "K" => element },
        );
        let dest: Vec<Object> = vec![page_id.into(), "Fit".into()];
        let outlines = doc.new_object_id();
        let item = doc.add_object(dictionary! {
            "Title" => text("row-outline"), "Parent" => outlines, "SE" => element,
        });
        doc.set_object(
            outlines,
            dictionary! { "First" => item, "Last" => item, "Count" => 1 },
        );

        let embedded = stream(&mut doc, "row-embedded");
        let file = doc.add_object(dictionary! {
            "Type" => "Filespec", "F" => text("row-file"), "EF" => dictionary! { "F" => embedded },
        });
        let xmp = stream(&mut doc, "row-xmp");
        let image = add_image(&mut doc);
        let image_dict = &mut doc
            .get_object_mut(image)
            .unwrap()
            .as_stream_mut()
            .unwrap()
            .dict;
        image_dict.set("PieceInfo", dictionary! { "Data" => text("row-piece") });
        image_dict.set("AF", vec![Object::Reference(file)]);
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        set_list(
            &mut doc,
            "Properties",
            dictionary! { "Prop" => dictionary! { "ActualText" => text("row-properties") } },
        );
        let font = doc
            .objects
            .iter()
            .find(|(_, o)| o.as_dict().is_ok_and(|d| d.has(b"BaseFont")))
            .map(|(id, _)| *id)
            .unwrap();
        let font = doc.get_object_mut(font).unwrap().as_dict_mut().unwrap();
        font.set("Metadata", xmp);

        let thumb = doc.add_object(Stream::new(
            dictionary! { "Width" => 9, "Height" => 1 },
            b"row-thumb".to_vec(),
        ));
        let page = doc.get_object_mut(second).unwrap().as_dict_mut().unwrap();
        page.set("Thumb", thumb);

        let rect = |r: [i64; 4]| Object::Array(r.map(Object::Integer).into());
        let attachment = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "FileAttachment", "Rect" => rect([300, 300, 320, 320]),
            "FS" => file, "Contents" => text("row-attachment"),
        });
        let go = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => rect([300, 400, 320, 420]),
            "A" => dictionary! {
                "S" => "GoTo", "D" => dest.clone(),
                "SD" => vec![Object::Reference(element), "Fit".into()],
            },
        });
        let run = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => rect([300, 500, 320, 520]),
            "A" => script("row-link-script"),
        });
        let field = doc.add_object(dictionary! {
            "FT" => "Tx", "T" => text("name"), "V" => text("row-field"),
        });
        // The widget is written inside `/Annots`, not as an object.
        let widget = dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Rect" => rect([100, 100, 150, 120]),
            "Parent" => field,
        };
        let annots: Vec<Object> = vec![
            attachment.into(),
            go.into(),
            run.into(),
            Object::Dictionary(widget),
        ];
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        page.set("Annots", annots);
        page.set("AA", dictionary! { "O" => script("row-page-script") });

        let layer = doc.add_object(dictionary! { "Type" => "OCG", "Name" => text("row-layer") });
        let xfa = stream(&mut doc, "row-xfa");
        let info = doc.add_object(dictionary! { "Title" => text("row-info") });
        doc.trailer.set("Info", info);
        let names = |name: &str, value: Object| {
            dictionary! { "Names" => vec![Object::string_literal(name), value] }
        };
        let trees = dictionary! {
            "Dests" => names("row-destination", Object::Array(dest)),
            "JavaScript" => names("row-script-name", script("row-named-script").into()),
            "EmbeddedFiles" => names("row-file-name", file.into()),
        };
        let thread = dictionary! { "I" => dictionary! { "Title" => text("row-thread") } };
        let labels: Vec<Object> = vec![0.into(), dictionary! { "P" => text("row-label") }.into()];
        let order: Vec<Object> = vec![text("row-group"), layer.into()];
        let catalog = doc.catalog_mut().unwrap();
        catalog.set("Outlines", outlines);
        catalog.set("StructTreeRoot", root);
        catalog.set("Names", trees);
        catalog.set("Threads", vec![Object::Dictionary(thread)]);
        catalog.set("PageLabels", dictionary! { "Nums" => labels });
        catalog.set("OpenAction", script("row-open-script"));
        catalog.set(
            "OCProperties",
            dictionary! {
                "OCGs" => vec![Object::Reference(layer)],
                "D" => dictionary! { "Order" => order },
            },
        );
        catalog.set(
            "AcroForm",
            dictionary! { "Fields" => vec![Object::Reference(field)], "XFA" => xfa },
        );
        let [heading] = heading_mark();
        (save(doc), [heading, mark(1, 100.0, 100.0, 50.0, 20.0)])
    }

    #[test]
    fn a_sanitized_copy_holds_only_what_its_pages_need() {
        let (source, marks) = with_everything();
        let outcome = apply_marks(&source, &marks, &RedactOptions::default()).unwrap();
        for row in [
            "row-outline",
            "row-destination",
            "row-thread",
            "row-structure",
            "row-alt",
            "row-inline",
            "row-properties",
            "row-label",
            "row-open-script",
            "row-page-script",
            "row-link-script",
            "row-script-name",
            "row-named-script",
            "row-info",
            "row-xmp",
            "row-piece",
            "row-file",
            "row-file-name",
            "row-embedded",
            "row-attachment",
            "row-thumb",
            "row-layer",
            "row-group",
            "row-field",
            "row-xfa",
        ] {
            assert!(holds(&source, row.as_bytes()), "fixture: {row}");
            assert!(!holds(&outcome.bytes, row.as_bytes()), "kept: {row}");
        }
        assert!(holds(&outcome.bytes, b"Im0"));
        assert!(holds(&outcome.bytes, b"SECRETPX"), "a drawn image stays");
        assert!(verify_redacted_against(&source, &marks, &RedactOptions::default(), &[]).is_err());
    }

    #[test]
    fn an_earlier_revision_is_not_carried() {
        let source = save(build_one_page_pdf(
            b"BT /F1 12 Tf 72 700 Td (row-revision) Tj ET",
        ));
        let previous = load_pdf(&source).unwrap();
        let page = *previous.get_pages().get(&1).unwrap();
        let content = previous.get_page_contents(page)[0];
        let mut update = lopdf::IncrementalDocument::create_from(source, previous);
        update.opt_clone_object_to_new_document(content).unwrap();
        update
            .new_document
            .get_object_mut(content)
            .unwrap()
            .as_stream_mut()
            .unwrap()
            .set_plain_content(b"BT /F1 12 Tf 72 100 Td (Now) Tj ET".to_vec());
        let mut bytes = Vec::new();
        update.save_to(&mut bytes).unwrap();
        let has = |bytes: &[u8]| bytes.windows(12).any(|w| w == b"row-revision");
        assert!(has(&bytes));
        let outcome = apply_marks(&bytes, &heading_mark(), &RedactOptions::default()).unwrap();
        assert!(!has(&outcome.bytes));
    }

    fn redacted_content(content: &str, marks: &[RedactMark]) -> Vec<u8> {
        let source = save(build_one_page_pdf(content.as_bytes()));
        apply_marks(&source, marks, &RedactOptions::default())
            .expect("redaction applies")
            .bytes
    }

    #[test]
    fn a_stream_that_cannot_be_decoded_refuses_the_file_and_names_the_object() {
        for indirect in [false, true] {
            let mut doc = build_one_page_pdf(b"q 100 0 0 100 200 200 cm /Im0 Do Q");
            let image = add_image(&mut doc);
            set_xobjects(&mut doc, dictionary! { "Im0" => image });
            let filter = if indirect {
                Object::Reference(doc.add_object(Object::Name(b"FlateDecode".to_vec())))
            } else {
                Object::Name(b"DCTDecode".to_vec())
            };
            let stream = doc.get_object_mut(image).unwrap().as_stream_mut().unwrap();
            stream.dict.set("Filter", filter);
            let marks = [mark(1, 10.0, 10.0, 10.0, 10.0)];
            let error = apply_marks(&save(doc), &marks, &RedactOptions::default()).unwrap_err();
            assert!(
                matches!(error, RedactError::UnreadableStream { .. }),
                "{error}"
            );
        }
    }

    #[test]
    fn a_short_removed_piece_is_searched_in_shown_text_and_not_in_data() {
        // "No " ends at 90.67 pt; "42" follows.
        let marks = [mark(1, 91.5, 695.0, 11.0, 20.0)];
        let build = |note: Option<&str>| {
            let mut doc = build_one_page_pdf(b"BT /F1 12 Tf 72 700 Td (No 42) Tj ET");
            let profile = doc.add_object(Stream::new(
                dictionary! { "N" => 3 },
                b"table 42 of the profile".to_vec(),
            ));
            let intent = dictionary! { "DestOutputProfile" => profile };
            let catalog = doc.catalog_mut().unwrap();
            catalog.set("OutputIntents", vec![Object::Dictionary(intent)]);
            if let Some(note) = note {
                let rect: Vec<Object> = [400, 400, 450, 420].map(Object::Integer).into();
                let link = doc.add_object(dictionary! {
                    "Type" => "Annot", "Subtype" => "Link", "Rect" => rect,
                    "Contents" => Object::string_literal(note),
                });
                let page = *doc.get_pages().get(&1).unwrap();
                let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
                page.set("Annots", vec![Object::Reference(link)]);
            }
            save(doc)
        };
        let options = RedactOptions::default();
        apply_marks(&build(None), &marks, &options).expect("data is not text");
        assert!(matches!(
            apply_marks(&build(Some("row 42")), &marks, &options),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));
        apply_marks(&build(Some("row 1420")), &marks, &options).expect("another word");
    }

    #[test]
    fn a_removed_run_writes_the_same_operators_whatever_it_held() {
        // "Pay " ends at 96.01; `aa` and `ffff` advance alike.
        let marks = [mark(1, 96.5, 695.0, 11.5, 20.0)];
        let styled = |run: &str| {
            format!("BT /F1 12 Tf 72 700 Td (Pay ) Tj 87 Tz {run} 100 Tz 0 g ( now) Tj ET")
        };
        assert_eq!(
            redacted_content(&styled("0.5 g (aa) Tj"), &marks),
            redacted_content(
                &styled("(ff) Tj 1 0 0 rg /Span BMC (f) Tj EMC /F1 12 Tf (f) Tj"),
                &marks
            ),
        );
        // Line moves inside the run: one move to where the kept text is shown.
        let marks = [mark(1, 96.5, 695.0, 24.0, 20.0)];
        let moved = |run: &str| format!("BT /F1 12 Tf 72 700 Td (Pay ) Tj {run} ( now) Tj ET");
        assert_eq!(
            redacted_content(&moved("30 0 Td (aa) Tj 20 0 Td"), &marks),
            redacted_content(&moved("35 0 Td (ff) Tj 3 0 Td (ff) Tj 12 0 Td"), &marks),
        );
    }

    /// A page in a Type0 font with a TrueType program of `A`..`D`, `X`, `Y` as CIDs 1..6.
    #[cfg(feature = "fonts")]
    fn with_subset_font(content: &str) -> Vec<u8> {
        use crate::test_fixtures::{build_test_ttf, custom_page_pdf, identity_h_font};
        let letters = ['A', 'B', 'C', 'D', 'X', 'Y'];
        let glyphs: Vec<(char, u16)> = letters.iter().copied().zip(1u16..).collect();
        let program = build_test_ttf(0, &glyphs, 500);
        let widths: Vec<(u32, i64)> = (1..=6).map(|cid| (cid, 500)).collect();
        let mapped: Vec<(u32, char)> = (1..).zip(letters).collect();
        let doc = custom_page_pdf(
            |d| {
                let font = identity_h_font(d, &widths, &mapped);
                let program = d.add_object(Stream::new(dictionary! {}, program));
                let descriptor = d.add_object(dictionary! {
                    "Type" => "FontDescriptor", "FontName" => "ABCDEF+Cid", "FontFile2" => program,
                });
                let parts = d.get_object(font).unwrap().as_dict().unwrap();
                let cid = parts.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
                    .as_reference()
                    .unwrap();
                let cid = d.get_object_mut(cid).unwrap().as_dict_mut().unwrap();
                cid.set("FontDescriptor", descriptor);
                vec![("F1", font)]
            },
            &[content.as_bytes()],
            false,
        );
        save(doc)
    }

    #[cfg(feature = "fonts")]
    #[test]
    fn a_subset_font_keeps_nothing_of_the_removed_letters() {
        let marks = [mark(1, 70.0, 695.0, 20.0, 20.0)];
        let redact = |word: &str| {
            let content = format!("BT /F1 12 Tf 72 700 Td <{word}> Tj 100 0 Td <00050006> Tj ET");
            apply_marks(
                &with_subset_font(&content),
                &marks,
                &RedactOptions::default(),
            )
            .expect("redaction applies")
            .bytes
        };
        let bytes = redact("00010002");
        // Nothing in the file depends on which letters were removed.
        assert_eq!(bytes, redact("00030004"));
        let doc = load_pdf(&bytes).unwrap();
        let program = doc
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter_map(|s| s.decompressed_content().ok().or(Some(s.content.clone())))
            .find(|b| b.starts_with(&[0, 1, 0, 0]))
            .expect("the subset program");
        let face = ttf_parser::Face::parse(&program, 0).unwrap();
        assert_eq!(face.number_of_glyphs(), 3, ".notdef, X and Y");
        for letter in [b"<0041>", b"<0042>"] {
            assert!(!holds(&bytes, letter));
        }
    }

    #[test]
    fn a_simple_embedded_font_that_would_keep_a_removed_glyph_is_refused() {
        use crate::test_fixtures::{custom_page_pdf, subset_type1_font};
        let encoding = Object::Name(b"WinAnsiEncoding".to_vec());
        let doc = custom_page_pdf(
            |d| {
                let font = subset_type1_font(d, 97, &[500, 500], Some(encoding), None);
                vec![("F1", font)]
            },
            &[b"BT /F1 12 Tf 72 700 Td (ab) Tj ET"],
            false,
        );
        let marks = [mark(1, 79.0, 695.0, 4.0, 20.0)];
        let error = apply_marks(&save(doc), &marks, &RedactOptions::default()).unwrap_err();
        assert!(
            matches!(error, RedactError::UnsupportedFont { .. }),
            "{error}"
        );
    }

    #[test]
    fn a_clip_made_under_a_mark_is_removed_or_refuses() {
        let marks = [mark(1, 90.0, 90.0, 50.0, 50.0)];
        let shape = "q 100 100 m 110 130 l 120 100 l h W n";
        let unused = format!("{shape} 90 90 50 50 re f Q");
        let bytes = redacted_content(&unused, &marks);
        assert!(!holds(&bytes, b"110 130 l"));

        let options = RedactOptions::default();
        for content in [
            format!("{shape} 300 300 10 10 re f Q"),
            "q BT /F1 12 Tf 7 Tr 92 100 Td (Secret) Tj ET 300 300 10 10 re f Q".to_string(),
        ] {
            let source = save(build_one_page_pdf(content.as_bytes()));
            let error = apply_marks(&source, &marks, &options).unwrap_err();
            assert!(
                matches!(error, RedactError::ClipInUse { page: 1 }),
                "{content}: {error}"
            );
        }
    }

    #[test]
    fn layers_that_are_off_and_appearances_not_shown_are_not_kept() {
        let mut doc = build_one_page_pdf(
            b"/OC /L0 BDC BT /F1 12 Tf 72 500 Td (row-layer-text) Tj ET EMC \
              BT /F1 12 Tf 72 700 Td (Heading) Tj ET",
        );
        let layer = doc.add_object(dictionary! { "Type" => "OCG" });
        set_list(&mut doc, "Properties", dictionary! { "L0" => layer });
        let catalog = doc.catalog_mut().unwrap();
        catalog.set(
            "OCProperties",
            dictionary! {
                "OCGs" => vec![Object::Reference(layer)],
                "D" => dictionary! { "OFF" => vec![Object::Reference(layer)] },
            },
        );
        let look = |doc: &mut Document, text: &str| {
            doc.add_object(Stream::new(
                dictionary! { "Type" => "XObject", "Subtype" => "Form" },
                format!("BT ({text}) Tj ET").into_bytes(),
            ))
        };
        let (on, off, down) = (
            look(&mut doc, "row-on"),
            look(&mut doc, "row-off"),
            look(&mut doc, "row-down"),
        );
        let rect: Vec<Object> = [300, 300, 320, 320].map(Object::Integer).into();
        let widget = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Rect" => rect, "AS" => "Off",
            "AP" => dictionary! {
                "N" => dictionary! { "Yes" => on, "Off" => off },
                "D" => down,
            },
        });
        let page = *doc.get_pages().get(&1).unwrap();
        let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        page.set("Annots", vec![Object::Reference(widget)]);
        let outcome = redacted(doc, &[mark(1, 400.0, 100.0, 10.0, 10.0)]);
        for gone in [&b"row-layer-text"[..], b"row-on", b"row-down"] {
            assert!(!holds(&outcome.bytes, gone), "{gone:?}");
        }
        assert!(holds(&outcome.bytes, b"row-off"));
        assert!(holds(&outcome.bytes, b"Heading"));
    }

    #[test]
    fn the_language_and_viewer_settings_stay_and_signatures_are_counted() {
        let mut doc = build_one_page_pdf(b"");
        let signature = doc.add_object(dictionary! {
            "Type" => "Sig", "ByteRange" => vec![Object::Integer(0); 4],
        });
        let field = doc.add_object(dictionary! { "FT" => "Sig", "V" => signature });
        let catalog = doc.catalog_mut().unwrap();
        catalog.set(
            "AcroForm",
            dictionary! { "Fields" => vec![Object::Reference(field)] },
        );
        catalog.set("Lang", Object::string_literal("de-DE"));
        catalog.set(
            "ViewerPreferences",
            dictionary! { "DisplayDocTitle" => true },
        );
        let outcome = redacted(doc, &[mark(1, 10.0, 10.0, 10.0, 10.0)]);
        assert_eq!(outcome.report.signatures_invalidated, 1);
        let doc = load_pdf(&outcome.bytes).unwrap();
        let catalog = doc.catalog().unwrap();
        assert!(catalog.has(b"Lang") && catalog.has(b"ViewerPreferences"));
    }

    fn rect_array(rect: [i64; 4]) -> Object {
        Object::Array(rect.map(Object::Integer).into())
    }

    /// Lists `annots` on page `page`.
    fn annotate(doc: &mut Document, page: u32, annots: &[ObjectId]) {
        let id = doc.get_pages()[&page];
        let page = doc.get_object_mut(id).unwrap().as_dict_mut().unwrap();
        let annots: Vec<Object> = annots.iter().map(|id| Object::Reference(*id)).collect();
        page.set("Annots", annots);
    }

    fn text(value: &str) -> Object {
        Object::string_literal(value)
    }

    fn field_mark() -> [RedactMark; 1] {
        [mark(1, 100.0, 100.0, 50.0, 20.0)]
    }

    #[test]
    fn a_mark_on_a_widget_clears_its_hidden_twin_on_another_page() {
        let mut doc = build_one_page_pdf(b"");
        add_page(&mut doc, b"");
        let field = doc.new_object_id();
        let shown = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => field,
            "Rect" => rect_array([100, 100, 150, 120]),
        });
        let twin = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "F" => 2,
            "Rect" => rect_array([100, 400, 150, 420]),
            "MK" => dictionary! { "CA" => text("Vermilion") },
        });
        doc.set_object(
            field,
            dictionary! {
                "FT" => "Tx", "T" => text("who"), "V" => text("Vermilion"),
                "TU" => text("Vermilion desk"), "Kids" => vec![shown.into(), twin.into()],
            },
        );
        let form = dictionary! { "Fields" => vec![Object::Reference(field)] };
        doc.catalog_mut().unwrap().set("AcroForm", form);
        annotate(&mut doc, 1, &[shown]);
        annotate(&mut doc, 2, &[twin]);
        let outcome = redacted(doc, &field_mark());
        assert_eq!(outcome.report.annotations_removed, 1);
        assert!(!holds(&outcome.bytes, b"Vermilion"));
        assert!(outcome.removed_text.iter().any(|t| t.text == "Vermilion"));
    }

    #[test]
    fn a_value_at_the_parent_is_cleared_from_every_widget_that_inherits_it() {
        let mut doc = build_one_page_pdf(b"");
        let parent = doc.new_object_id();
        let kid = |doc: &mut Document, name: &str, rect: [i64; 4]| {
            let look = doc.add_object(Stream::new(
                dictionary! { "Type" => "XObject", "Subtype" => "Form" },
                b"BT (Ochre-7731) Tj ET".to_vec(),
            ));
            doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "Parent" => parent, "T" => text(name),
                "Rect" => rect_array(rect), "AP" => dictionary! { "N" => look },
            })
        };
        let first = kid(&mut doc, "name", [100, 100, 150, 120]);
        let second = kid(&mut doc, "copy", [100, 400, 150, 420]);
        doc.set_object(
            parent,
            dictionary! {
                "FT" => "Tx", "T" => text("person"), "V" => text("Ochre-7731"),
                "Kids" => vec![first.into(), second.into()],
            },
        );
        let form = dictionary! { "Fields" => vec![Object::Reference(parent)] };
        doc.catalog_mut().unwrap().set("AcroForm", form);
        annotate(&mut doc, 1, &[first, second]);
        let outcome = redacted(doc, &field_mark());
        assert!(!holds(&outcome.bytes, b"Ochre-7731"));
    }

    #[test]
    fn what_a_removed_comment_said_is_searched_for_like_page_text() {
        let build = |elsewhere: bool| {
            let mut doc = build_one_page_pdf(b"");
            let note = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "FreeText",
                "Rect" => rect_array([100, 100, 120, 120]),
                "RC" => text("<body><p>Cerulean harbour</p></body>"),
            });
            let mut annots = vec![note];
            if elsewhere {
                annots.push(doc.add_object(dictionary! {
                    "Type" => "Annot", "Subtype" => "Link",
                    "Rect" => rect_array([400, 400, 450, 420]),
                    "Contents" => text("see Cerulean"),
                }));
            }
            annotate(&mut doc, 1, &annots);
            save(doc)
        };
        let options = RedactOptions::default();
        let outcome = apply_marks(&build(false), &field_mark(), &options).unwrap();
        assert!(!holds(&outcome.bytes, b"Cerulean"));
        assert!(matches!(
            apply_marks(&build(true), &field_mark(), &options),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));
    }

    #[test]
    fn a_field_that_repeats_a_removed_value_refuses_and_is_named() {
        let mut doc = build_one_page_pdf(b"");
        let field = |doc: &mut Document, name: &str, rect: [i64; 4]| {
            doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => text(name),
                "Rect" => rect_array(rect), "V" => text("Harbour 4471"),
            })
        };
        let source = field(&mut doc, "source", [100, 100, 150, 120]);
        let total = field(&mut doc, "total", [100, 400, 150, 420]);
        let fields: Vec<Object> = vec![source.into(), total.into()];
        let form = dictionary! { "Fields" => fields };
        doc.catalog_mut().unwrap().set("AcroForm", form);
        annotate(&mut doc, 1, &[source, total]);
        let error = apply_marks(&save(doc), &field_mark(), &RedactOptions::default()).unwrap_err();
        assert!(
            matches!(&error, RedactError::FieldRepeats { page: 1, field } if field == "total"),
            "{error}"
        );
    }

    #[test]
    fn a_form_that_nothing_draws_leaves_the_file() {
        let mut doc = build_one_page_pdf(b"BT /F1 12 Tf 72 700 Td (Obsidian) Tj ET");
        let form = doc.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => rect_array([0, 0, 9, 9]) },
            b"BT (Obsidian) Tj ET".to_vec(),
        ));
        set_xobjects(&mut doc, dictionary! { "Fm9" => form });
        let outcome = redacted(doc, &heading_mark());
        assert!(!holds(&outcome.bytes, b"Obsidian"));
    }

    /// A 16x8 gray JPEG, 200 left of the middle and 50 right of it, with metadata, a comment and
    /// bytes after its end.
    fn jpeg_with_extras() -> Vec<u8> {
        use image::{ExtendedColorType, ImageEncoder};
        let pixels: Vec<u8> = (0..128)
            .map(|at| if at % 16 < 8 { 200 } else { 50 })
            .collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
            .write_image(&pixels, 16, 8, ExtendedColorType::L8)
            .unwrap();
        let segment = |marker: u8, body: &[u8]| {
            let length = (body.len() as u16 + 2).to_be_bytes();
            [&[0xFF, marker][..], &length, body].concat()
        };
        let extras = [
            segment(0xE1, b"Exif\0\0row-exif"),
            segment(0xFE, b"row-comment"),
        ]
        .concat();
        jpeg.splice(2..2, extras);
        jpeg.extend(b"row-after-end");
        jpeg
    }

    fn jpeg_image(doc: &mut Document, data: Vec<u8>, space: &str, filter: &str) -> ObjectId {
        doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 16, "Height" => 8,
                "ColorSpace" => space, "BitsPerComponent" => 8, "Filter" => filter,
            },
            data,
        ))
    }

    /// The stored filter and decoded or raw bytes of every image.
    fn images_of(bytes: &[u8]) -> Vec<(bool, Vec<u8>)> {
        let doc = load_pdf(bytes).unwrap();
        doc.objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| {
                s.dict
                    .get(b"Subtype")
                    .is_ok_and(|o| o.as_name().is_ok_and(|n| n == b"Image"))
            })
            .map(|s| {
                let coded = s
                    .dict
                    .get(b"Filter")
                    .is_ok_and(|o| o.as_name().is_ok_and(|n| n == b"DCTDecode"));
                let data = if coded {
                    s.content.clone()
                } else {
                    s.decompressed_content().unwrap_or(s.content.clone())
                };
                (coded, data)
            })
            .collect()
    }

    #[test]
    fn a_marked_place_of_a_shared_jpeg_is_painted_in_its_own_copy() {
        let content = [DRAWN, b" q 100 0 0 100 400 600 cm /Im0 Do Q"].concat();
        let mut doc = build_one_page_pdf(&content);
        let image = jpeg_image(&mut doc, jpeg_with_extras(), "DeviceGray", "DCTDecode");
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        // The left half of the first place.
        let marks = [mark(1, 200.0, 200.0, 50.0, 100.0)];
        let outcome = redacted(doc, &marks);
        for gone in [&b"row-exif"[..], b"row-comment", b"row-after-end"] {
            assert!(!holds(&outcome.bytes, gone), "{gone:?}");
        }
        let images = images_of(&outcome.bytes);
        assert_eq!(images.len(), 2);
        let (_, painted) = images.iter().find(|(coded, _)| !coded).expect("the copy");
        for (at, &pixel) in painted.iter().enumerate() {
            if at % 16 < 8 {
                assert_eq!(pixel, 0, "pixel {at}");
            } else {
                assert!(pixel.abs_diff(50) < 4, "pixel {at} is {pixel}");
            }
        }
        verify_redacted_against(
            &outcome.bytes,
            &marks,
            &RedactOptions::default(),
            &outcome.removed_text,
        )
        .expect("a painted image passes");
        // A second mark on the copy paints it again.
        let more = [mark(1, 250.0, 200.0, 25.0, 100.0)];
        let again = apply_marks(&outcome.bytes, &more, &RedactOptions::default()).unwrap();
        assert!(images_of(&again.bytes)
            .iter()
            .any(|(coded, data)| !coded && data[..12].iter().all(|&p| p == 0)));
    }

    #[test]
    fn a_cmyk_or_jpeg_2000_image_under_a_mark_refuses_and_says_which() {
        let sof = [
            8, 0, 8, 0, 16, 4, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 4, 0x11, 0,
        ];
        let sos = [4, 1, 0, 2, 0, 3, 0, 4, 0, 0, 63, 0];
        let mut cmyk = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 20];
        cmyk.extend(sof);
        cmyk.extend([0xFF, 0xDA, 0, 14]);
        cmyk.extend(sos);
        cmyk.extend([0x12, 0xFF, 0xD9]);
        for (data, space, filter, kind) in [
            (cmyk, "DeviceCMYK", "DCTDecode", "CMYK JPEG image"),
            (
                b"not read".to_vec(),
                "DeviceGray",
                "JPXDecode",
                "JPEG 2000 image",
            ),
        ] {
            let mut doc = build_one_page_pdf(DRAWN);
            let image = jpeg_image(&mut doc, data, space, filter);
            set_xobjects(&mut doc, dictionary! { "Im0" => image });
            let error =
                apply_marks(&save(doc), &image_mark(), &RedactOptions::default()).unwrap_err();
            assert!(
                matches!(error, RedactError::UnsupportedImage { page: 1, kind: k } if k == kind),
                "{error}"
            );
        }
    }

    /// A page in a simple TrueType font with `WinAnsiEncoding` that holds `A`..`H` and space.
    #[cfg(feature = "fonts")]
    fn with_simple_truetype(content: &str) -> Vec<u8> {
        with_simple_truetype_of(" ABCDEFGH", content)
    }

    /// [`with_simple_truetype`] with a program that has glyphs for `letters` alone.
    #[cfg(feature = "fonts")]
    fn with_simple_truetype_of(letters: &str, content: &str) -> Vec<u8> {
        use crate::test_fixtures::{build_test_ttf, custom_page_pdf};
        let glyphs: Vec<(char, u16)> = letters.chars().zip(1u16..).collect();
        let program = build_test_ttf(0, &glyphs, 500);
        let doc = custom_page_pdf(
            |d| {
                let program = d.add_object(Stream::new(dictionary! {}, program));
                let descriptor = d.add_object(dictionary! {
                    "Type" => "FontDescriptor", "FontName" => "ABCDEF+Simple", "Flags" => 32,
                    "FontFile2" => program,
                });
                let widths: Vec<Object> = (32..=72).map(|_| Object::Integer(500)).collect();
                let font = d.add_object(dictionary! {
                    "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "ABCDEF+Simple",
                    "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 72,
                    "Widths" => widths, "FontDescriptor" => descriptor,
                });
                vec![("F1", font)]
            },
            &[content.as_bytes()],
            false,
        );
        save(doc)
    }

    #[cfg(feature = "fonts")]
    #[test]
    fn a_simple_font_that_lost_a_letter_is_written_again_and_nothing_moves() {
        // 10 pt, half-em letters, 3 pt word spacing: `CD` is at 90..100.
        let marks = [mark(1, 90.5, 695.0, 9.0, 20.0)];
        let redact = |word: &str| {
            let content = format!("BT /F1 10 Tf 3 Tw 72 700 Td (AB {word} EF) Tj ET");
            apply_marks(
                &with_simple_truetype(&content),
                &marks,
                &RedactOptions::default(),
            )
            .expect("redaction applies")
            .bytes
        };
        let bytes = redact("CD");
        assert_eq!(bytes, redact("GH"));
        let graph = page_graph_from_bytes(&bytes, 1).unwrap();
        let mut left: Vec<f64> = graph
            .islands
            .iter()
            .flat_map(|island| island.quads.iter())
            .filter_map(quad_bounds)
            .map(|bounds| bounds.x)
            .collect();
        left.sort_by(f64::total_cmp);
        let expected = [72.0, 77.0, 82.0, 100.0, 108.0, 113.0];
        assert_eq!(left.len(), expected.len(), "{left:?}");
        for (found, expected) in left.iter().zip(expected) {
            assert!((found - expected).abs() < 0.01, "{left:?}");
        }
        assert!(page_text(&bytes).contains("EF"));
        assert!(!holds(&bytes, b"WinAnsiEncoding"));
        assert!(holds(&bytes, b"Identity-H"));
    }

    #[cfg(feature = "fonts")]
    #[test]
    fn a_space_the_font_has_no_glyph_for_is_moved_over_and_not_drawn() {
        let source = with_simple_truetype_of(
            "ABCDEFGH",
            "BT /F1 10 Tf 3 Tw 1 Tc 72 700 Td (AB CD EF) Tj ET",
        );
        let left = |bytes: &[u8]| {
            let graph = page_graph_from_bytes(bytes, 1).unwrap();
            let mut left: Vec<f64> = graph
                .islands
                .iter()
                .flat_map(|island| island.quads.iter())
                .filter_map(quad_bounds)
                .map(|bounds| bounds.x)
                .collect();
            left.sort_by(f64::total_cmp);
            left
        };
        // Letters advance 6 pt and a space 9: `AB` at 72 and 78, `CD` at 93, `EF` at 114.
        let marks = [mark(1, 93.5, 695.0, 9.0, 20.0)];
        let bytes = apply_marks(&source, &marks, &RedactOptions::default())
            .expect("redaction applies")
            .bytes;
        let found = left(&bytes);
        let expected = [72.0, 78.0, 114.0, 120.0];
        assert_eq!(found.len(), expected.len(), "a space is drawn: {found:?}");
        for (found, expected) in found.iter().zip(expected) {
            assert!((found - expected).abs() < 0.01, "{found} is not {expected}");
        }
    }

    /// A page with `content`, whose graphics state `GS0` sets a soft mask by a group with `box_`
    /// and `group`.
    fn with_soft_mask(content: &str, box_: [i64; 4], group: &str) -> Vec<u8> {
        let mut doc = build_one_page_pdf(content.as_bytes());
        let form = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form", "BBox" => rect_array(box_),
                "Group" => dictionary! { "S" => "Transparency" },
            },
            group.as_bytes().to_vec(),
        ));
        let mask = dictionary! { "Type" => "Mask", "S" => "Luminosity", "G" => form };
        set_list(
            &mut doc,
            "ExtGState",
            dictionary! { "GS0" => dictionary! { "SMask" => mask } },
        );
        save(doc)
    }

    #[test]
    fn a_soft_mask_group_is_content_where_it_is_set() {
        // A square clear of the mark is painted through it.
        let content = "q 1 0 0 1 0 600 cm /GS0 gs 300 -300 9 9 re f Q \
                       BT /F1 12 Tf 72 700 Td (Sesame) Tj ET";
        let group = "BT /F1 12 Tf 72 100 Td (Hidden) Tj ET";
        // The group's box is at 90..120 and the mask is set 600 pt higher: under the mark.
        let under = with_soft_mask(content, [72, 90, 300, 120], group);
        let options = RedactOptions::default();
        let error = apply_marks(&under, &heading_mark(), &options).unwrap_err();
        assert!(
            matches!(
                error,
                RedactError::UnsupportedContent {
                    page: 1,
                    kind: "soft mask group"
                }
            ),
            "{error}"
        );
        // Set where the group stays clear of the mark, it does not stop the redaction.
        let clear = with_soft_mask(
            "/GS0 gs 300 300 9 9 re f BT /F1 12 Tf 72 700 Td (Sesame) Tj ET",
            [72, 90, 300, 120],
            group,
        );
        apply_marks(&clear, &heading_mark(), &options).expect("clear of the mark");
    }

    #[test]
    fn what_a_soft_mask_group_writes_is_searched_for_like_page_text() {
        let source = with_soft_mask(
            "/GS0 gs 300 300 9 9 re f BT /F1 12 Tf 72 700 Td (Sesame) Tj ET",
            [300, 300, 350, 350],
            "BT /F1 12 Tf 310 310 Td (Sesame) Tj ET",
        );
        assert!(matches!(
            apply_marks(&source, &heading_mark(), &RedactOptions::default()),
            Err(RedactError::VerificationFailed { page: 1, .. })
        ));
    }

    #[test]
    fn a_600_dpi_colour_page_under_a_mark_is_painted() {
        use image::{ExtendedColorType, ImageEncoder};
        // A4 at 600 dpi: about 104 MB of samples.
        let (width, height) = (4961usize, 7016usize);
        let jpeg = {
            let pixels = vec![200u8; width * height * 3];
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
                .write_image(&pixels, 4961, 7016, ExtendedColorType::Rgb8)
                .unwrap();
            jpeg
        };
        let mut doc = build_one_page_pdf(b"q 595 0 0 842 0 0 cm /Im0 Do Q");
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 4961, "Height" => 7016,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
            },
            jpeg,
        ));
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        let outcome = redacted(doc, &[mark(1, 100.0, 100.0, 100.0, 20.0)]);
        let images = images_of(&outcome.bytes);
        let [(false, samples)] = images.as_slice() else {
            panic!("one painted picture");
        };
        assert_eq!(samples.len(), width * height * 3);
        // The pixel at (150, 110) in page points, and one far from the mark.
        let marked = (height * (842 - 110) / 842) * width + width * 150 / 595;
        assert_eq!(samples[marked * 3], 0);
        assert!(samples[(100 * width + 100) * 3].abs_diff(200) < 4);
    }

    #[test]
    fn pictures_under_marks_are_bounded_in_number_and_in_bytes() {
        let drawn =
            |times: usize| format!("q 100 0 0 100 200 200 cm{} Q", " /Im0 Do".repeat(times));
        let refused = |doc: Document| {
            let error = apply_marks(&save(doc), &image_mark(), &RedactOptions::default())
                .expect_err("past the budget");
            assert!(
                matches!(error, RedactError::ImageBudget { page: 1, pages: 0 }),
                "{error}"
            );
        };

        let mut doc = build_one_page_pdf(drawn(4097).as_bytes());
        let image = add_image(&mut doc);
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        refused(doc);

        // 201 MB by its dictionary, thirty times over.
        let mut doc = build_one_page_pdf(drawn(30).as_bytes());
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 8192, "Height" => 8192,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
            },
            b"SHORTPIX".to_vec(),
        ));
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        refused(doc);

        // 1 GB on each of two pages: the first fits in 1.5 GiB, and the message counts it.
        let mut doc = build_one_page_pdf(drawn(5).as_bytes());
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 8192, "Height" => 8192,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
            },
            b"SHORTPIX".to_vec(),
        ));
        set_xobjects(&mut doc, dictionary! { "Im0" => image });
        add_page(&mut doc, drawn(5).as_bytes());
        let marks = [image_mark()[0].clone(), mark(2, 250.0, 250.0, 20.0, 20.0)];
        let error = apply_marks(&save(doc), &marks, &RedactOptions::default())
            .expect_err("past the budget");
        assert!(
            matches!(error, RedactError::ImageBudget { page: 2, pages: 1 }),
            "{error}"
        );
        assert!(
            error.to_string().contains("those of 1 pages fit"),
            "{error}"
        );
    }

    /// A page's parts are one stream, split wherever a token ends.
    #[test]
    fn content_split_between_an_operand_and_its_operator_is_read_whole() {
        let mut doc = build_one_page_pdf(b"BT /F1 12 Tf 72 700 Td (Secret)");
        let page_id = *doc.get_pages().get(&1).unwrap();
        let rest = doc.add_object(Stream::new(
            dictionary! {},
            b"Tj 0 -600 Td (Kept) Tj ET".to_vec(),
        ));
        let page = doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        let first = page.get(b"Contents").unwrap().clone();
        page.set("Contents", vec![first, Object::Reference(rest)]);
        let outcome = redacted(doc, &heading_mark());
        assert!(!holds(&outcome.bytes, b"Secret"));
        assert!(page_text(&outcome.bytes).contains("Kept"));
    }

    #[test]
    fn no_marks_and_missing_pages_are_typed_errors() {
        let source = save(build_one_page_pdf(b"BT /F1 12 Tf 72 700 Td (x) Tj ET"));
        assert!(matches!(
            apply_marks(&source, &[], &RedactOptions::default()),
            Err(RedactError::NoMarks)
        ));
        assert!(matches!(
            apply_marks(
                &source,
                &[mark(9, 0.0, 0.0, 1.0, 1.0)],
                &RedactOptions::default()
            ),
            Err(RedactError::PageOutOfRange(9))
        ));
    }
}
