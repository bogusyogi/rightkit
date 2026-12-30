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
mod tests;
