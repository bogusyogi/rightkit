//! Authoritative PDF source graph extraction (Dispatch B, lane B1).
//!
//! Owns `docs/PDF-EDITOR-NOW.md` §5.2's stateful per-stream content-stream walker
//! (`visit_text_show`), §5.3's text-island grouping (`may_join`) and coarse painted-bounds
//! inventory, and the `#[tauri::command] inspect_pdf_page` entry point that assembles a
//! [`PdfPageGraph`] for one page.
//!
//! Every wire/model type this file builds against (`PdfPageGraph`, `PdfTextIsland`,
//! `PdfSourceLocator`, `PdfSourceSpan`, `Matrix`, `TextState`, `PositionedGlyph`,
//! `TextStateFont`, digest helpers, `PdfEditError`) is owned by `model.rs` — this file only
//! produces values of those types; it defines no new wire shape.
//!
//! Deliberate scope/judgment calls not fully pinned by §5.2/§5.3 (see final dispatch report for
//! the complete list):
//! - identity crosses Tauri as a plain `path: String` + `State<'_, PathBroker>`, authorized
//!   in-body via `commands::common::authorize_existing_for_read` — matching every existing
//!   command in this codebase (`pdf_text_edit.rs`), not the `AuthorizedPath`/`AppState` types
//!   sketched in §5.2's illustrative signature, which do not exist in this codebase;
//! - path-authorization failures map to [`PdfEditError::MalformedContent`] for lack of a
//!   dedicated "access denied" variant in the frozen §11 taxonomy;
//! - `quads` emits one device-space quad per glyph (not one bounding box per island), so the
//!   frontend can render exact per-glyph highlight geometry without loss;
//! - fill color is tracked only through `rg`/`g`/`k`; color-space (`cs`/`scn`) operators are out
//!   of scope for now and leave `fill_color` at its last plain-operator value;
//! - writing direction is always reported as `LeftToRight` per §7.3's LTR-only scope — vertical/
//!   RTL detection is not attempted;
//! - a `Tj`/`TJ`/`'`/`"` operand whose active font is unresolved, or whose active CTM/text
//!   matrix is singular, contributes a synthetic uneditable [`PdfTextIsland`] (empty text/spans,
//!   `editable: false`, typed `rejection`) rather than aborting the whole page;
//! - missing/partial `ToUnicode` on a CID font degrades to an empty `unicode` string per
//!   unmapped glyph (still geometrically positioned) rather than rejecting the run outright.
//!
//! ## Editability (`PdfTextIsland::editable`)
//!
//! `editable` answers "can a replacement be written through this island's own font?". The
//! decision lives in one place, `ReverseTable` (built once per font in `resolve_page_fonts`),
//! and the composer's in-place write reads the same table, so the page graph and `compose_candidate`
//! cannot disagree. A font that can never be re-encoded makes the island `editable: false` with a
//! typed [`PdfEditBlocker`]; a replacement that merely needs a glyph the subset lacks stays
//! editable and fails at compose time with `PdfEditError::MissingGlyphs` naming the characters.
#![cfg_attr(not(feature = "edit"), allow(dead_code))]

pub mod text;

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::model::{
    compute_island_digest, document_sha256, expected_text_digest, sha256_hex, DecodedGlyph,
    GapNumber, GlyphSourceAddress, IslandLayout, Matrix, PaintState, PdfColor, PdfEditBlocker,
    PdfEditError, PdfPageGraph, PdfRect, PdfSourceLocator, PdfSourceSpan, PdfTextAppearance,
    PdfTextGap, PdfTextIsland, PositionedGlyph, RunItem, SourceAddress, TextRenderMode, TextState,
    TextStateFont, WritingDirection,
};

mod fonts;
mod walk;
#[doc(hidden)]
pub use fonts::*;
#[doc(hidden)]
pub use walk::*;

/// Mirrors `pdf_text_edit.rs`'s own bound: plenty for real ToUnicode CMaps / simple-font
/// encodings while bounding malicious compressed font streams.
const MAX_FONT_ENCODING_BYTES: usize = 16 * 1024 * 1024;

/// Most decoded content bytes one page may present, summed over every `/Contents` entry **as
/// listed**: a stream referenced a thousand times is decoded a thousand times and charged a
/// thousand times. Real pages are kilobytes to a few megabytes; a vector map is tens of
/// megabytes. A stream is decoded with the remaining budget as its limit, so no buffer larger than
/// what is left is ever allocated, and only one decoded stream is held at a time.
#[doc(hidden)]
pub const MAX_PAGE_CONTENT_BYTES: usize = 64 * 1024 * 1024;

/// Most content-stream bytes one page may **parse** across all its streams, charged one byte per
/// possible token (the field is still called `tokens`). Every object `Content::decode` builds - an
/// operator, a number, a name, a string, an array or dictionary - starts at a byte of its own, so
/// the number of objects can never exceed the number of bytes: `0q0q0q...` is one object per byte,
/// and no byte scan that guessed at token boundaries could be sure of counting it. Charging the
/// bytes themselves cannot undercount, needs no scan, and is charged **before** the parse allocates.
///
/// This is the tighter of the two page limits ([`MAX_PAGE_CONTENT_BYTES`] bounds only the decode
/// buffer). Real pages (a dense text page is tens to hundreds of kilobytes, a vector map a few
/// megabytes) stay below it; a page whose decoded content is larger is refused as malformed. What
/// a hostile stream can make `Content::decode` allocate is therefore at most this many `lopdf`
/// objects; the memory that is per object has not been measured.
#[doc(hidden)]
pub const MAX_CONTENT_TOKENS_PER_PAGE: usize = 1 << 23;

/// Most glyphs one page may decode. A dense page holds tens of thousands; a hostile content stream
/// can show hundreds of millions of codes, each costing a retained `PositionedGlyph`.
const MAX_GLYPHS_PER_PAGE: usize = 1 << 21;

/// Most decoded Unicode bytes one page may accumulate across all its glyphs (a ligature or
/// `ToUnicode` string longer than a character counts its full length).
const MAX_DECODED_BYTES_PER_PAGE: usize = 8 * 1024 * 1024;

/// Longest `ToUnicode` destination, in UTF-16 units, the reader keeps. Real destinations are one
/// character or a short ligature expansion; a longer one is not read and makes the CMap inexact.
const MAX_CMAP_DESTINATION_UNITS: usize = 64;

/// Most fonts one page resolves. A page names a handful to a few dozen; a resource dictionary of
/// tens of thousands of fonts is hostile. Fonts past the cap are not built, so text shown through
/// them becomes a typed unresolved-font island.
const MAX_FONTS_PER_PAGE: usize = 512;

/// Most decoded `ToUnicode` bytes all fonts of one page may present together (each font is also
/// bounded by [`MAX_FONT_ENCODING_BYTES`]).
const MAX_PAGE_CMAP_BYTES: usize = 32 * 1024 * 1024;

/// Most `ToUnicode` code assignments, and most `/W` width assignments, all fonts of one page may
/// perform together (each font is also bounded by its own per-font budget).
const MAX_PAGE_CMAP_ASSIGNMENTS: usize = 1 << 21;
const MAX_PAGE_CID_WIDTH_ASSIGNMENTS: usize = 1 << 21;

/// Most tokens one `bfchar`/`bfrange` block may tokenize. A real CMap has at most a few hundred
/// thousand; past it the block is cut off and the table is inexact.
const MAX_CMAP_TOKENS_PER_BLOCK: usize = 1 << 19;

/// What the fonts of one page may still spend, shared by every font the page resolves. Exhaustion
/// never aborts: the font whose work ran out is built from what was read and marked inexact
/// (displayed, never re-encoded), exactly as for the per-font budgets.
#[derive(Debug)]
struct FontWork {
    cmap_bytes: usize,
    cmap_assignments: usize,
    width_assignments: usize,
}

impl FontWork {
    fn new() -> FontWork {
        FontWork {
            cmap_bytes: MAX_PAGE_CMAP_BYTES,
            cmap_assignments: MAX_PAGE_CMAP_ASSIGNMENTS,
            width_assignments: MAX_PAGE_CID_WIDTH_ASSIGNMENTS,
        }
    }
}

/// What a page walk may still decode: glyph count and decoded Unicode bytes, aggregated over every
/// show operand of the page. Exhaustion is a typed refusal ([`PdfEditError::TextOverflow`]).
#[derive(Clone, Copy, Debug)]
struct DecodeBudget {
    glyphs: usize,
    bytes: usize,
}

/// One page's [`DecodeBudget`], shared by every font of that page (the walker reaches fonts only
/// through the public `TextStateFont` trait, whose signature carries no budget).
#[derive(Clone, Debug)]
struct SharedDecodeBudget(Rc<Cell<DecodeBudget>>);

impl SharedDecodeBudget {
    fn new() -> SharedDecodeBudget {
        SharedDecodeBudget(Rc::new(Cell::new(DecodeBudget::new())))
    }

    fn with<T>(
        &self,
        charge: impl FnOnce(&mut DecodeBudget) -> Result<T, PdfEditError>,
    ) -> Result<T, PdfEditError> {
        let mut budget = self.0.get();
        let out = charge(&mut budget);
        self.0.set(budget);
        out
    }
}

impl DecodeBudget {
    fn new() -> DecodeBudget {
        DecodeBudget {
            glyphs: MAX_GLYPHS_PER_PAGE,
            bytes: MAX_DECODED_BYTES_PER_PAGE,
        }
    }

    /// Refuses an operand that alone would exceed the glyphs still available. Called before any
    /// per-glyph storage is reserved, so the reservation is never larger than the budget.
    fn ensure_glyphs(&self, count: usize) -> Result<(), PdfEditError> {
        if count > self.glyphs {
            return Err(PdfEditError::TextOverflow);
        }
        Ok(())
    }

    /// Charges one glyph whose decoded text is `unicode_bytes` long, before anything is cloned.
    fn charge(&mut self, unicode_bytes: usize) -> Result<(), PdfEditError> {
        if self.glyphs == 0 || unicode_bytes > self.bytes {
            return Err(PdfEditError::TextOverflow);
        }
        self.glyphs -= 1;
        self.bytes -= unicode_bytes;
        Ok(())
    }
}

/// What all fonts one page uses may spend: their number, the work of building them, and the text
/// they decode. The forms a page paints draw on the page's own.
struct PageFontBudget {
    fonts: usize,
    work: FontWork,
    decode: SharedDecodeBudget,
    /// For reading text only: a code with no width in the file gets [`GUESSED_WIDTH_1000`], where
    /// the page graph refuses the string.
    guess_widths: bool,
}

/// About the mean width of a Latin text font.
const GUESSED_WIDTH_1000: f64 = 500.0;

impl PageFontBudget {
    fn new() -> PageFontBudget {
        PageFontBudget {
            fonts: MAX_FONTS_PER_PAGE,
            work: FontWork::new(),
            decode: SharedDecodeBudget::new(),
            guess_widths: false,
        }
    }
}

/// Most bytes any one stream **while the document loads** (an object stream) may decode to. A real
/// object stream is kilobytes to a few megabytes; a flate stream that claims more is a
/// decompression bomb and is refused as malformed content instead of being allocated. The loader
/// is `lopdf`'s, which applies the limit per stream and builds its object-stream index from the
/// decoded bytes, so a lower limit is also a lower ceiling on that index. Page content streams are
/// decoded later under the page's own aggregate [`MAX_PAGE_CONTENT_BYTES`].
#[doc(hidden)]
pub const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

/// Loads a document with every stream's decoded size bounded by [`MAX_DECOMPRESSED_BYTES`].
#[doc(hidden)]
pub fn load_pdf(bytes: &[u8]) -> Result<Document, lopdf::Error> {
    Document::load_mem_with_options(
        bytes,
        lopdf::LoadOptions::with_max_decompressed_size(MAX_DECOMPRESSED_BYTES),
    )
}

/// What one page may still decode and parse from its content streams (see
/// [`MAX_PAGE_CONTENT_BYTES`] and [`MAX_CONTENT_TOKENS_PER_PAGE`]). Every place that expands page
/// content - inspection, composition, the isolation wrapper's balance count - charges one of these
/// **before** it allocates, so repeated references to one stream cannot multiply the work.
/// Callers make one per page, except the text reader, which keeps one for its whole document.
#[derive(Debug)]
#[doc(hidden)]
pub struct ContentBudget {
    bytes: usize,
    tokens: usize,
}

impl ContentBudget {
    #[doc(hidden)]
    pub fn new() -> ContentBudget {
        ContentBudget {
            bytes: MAX_PAGE_CONTENT_BYTES,
            tokens: MAX_CONTENT_TOKENS_PER_PAGE,
        }
    }

    /// Decodes stream object `id`, never allocating more than the bytes still available. A stream
    /// whose stored size alone exceeds them is refused without decoding. Exhaustion is malformed
    /// content.
    #[doc(hidden)]
    pub fn decode_stream(
        &mut self,
        doc: &Document,
        id: ObjectId,
    ) -> Result<Vec<u8>, PdfEditError> {
        let stream = doc
            .get_object(id)
            .map_err(|_| PdfEditError::MalformedContent)?
            .as_stream()
            .map_err(|_| PdfEditError::MalformedContent)?;
        if stream.content.len() > self.bytes {
            return Err(PdfEditError::MalformedContent);
        }
        let bytes = stream
            .decompressed_content_with_limit(self.bytes)
            .map_err(|_| PdfEditError::MalformedContent)?;
        self.bytes = self
            .bytes
            .checked_sub(bytes.len())
            .ok_or(PdfEditError::MalformedContent)?;
        Ok(bytes)
    }

    /// Parses `bytes` into operations after charging one token per byte (see
    /// [`MAX_CONTENT_TOKENS_PER_PAGE`]). `strict` selects the composer's strict decoder over the
    /// walker's lenient one.
    #[doc(hidden)]
    pub fn parse(&mut self, bytes: &[u8], strict: bool) -> Result<Content, PdfEditError> {
        self.tokens = self
            .tokens
            .checked_sub(bytes.len())
            .ok_or(PdfEditError::MalformedContent)?;
        let content = if strict {
            Content::decode_strict(bytes)
        } else {
            Content::decode(bytes)
        };
        content.map_err(|_| PdfEditError::MalformedContent)
    }

    /// Decodes and parses stream `id`.
    #[doc(hidden)]
    pub fn content(
        &mut self,
        doc: &Document,
        id: ObjectId,
        strict: bool,
    ) -> Result<Content, PdfEditError> {
        let bytes = self.decode_stream(doc, id)?;
        self.parse(&bytes, strict)
    }

    /// Decodes and strictly parses stream `id` **to read its operators**, never to write it back.
    ///
    /// ISO 32000-1 7.8.2 lets a producer cut a page's `/Contents` at any boundary between lexical
    /// tokens, and that is not a boundary between operations: Acrobat-class producers end a stream
    /// with the operands of an operator that opens the next one (`/Artifact ` here and
    /// `<</MCID 5>>BDC` there, in the IRS forms). Parsed alone, such a stream ends in operands with
    /// no operator, which the strict parser refuses, although the page is well formed.
    ///
    /// So a stream that fails is tried once more with an operator appended, and is accepted only if
    /// that closes it: its tail is then operands and nothing else (a string, array or dictionary
    /// left open, or a byte no tokenizer reads, still fails). Operands hide no operator, so the
    /// operations returned are exactly the ones the stream holds; the appended one is dropped. The
    /// second parse is charged like the first, before it allocates.
    ///
    /// A stream about to be rewritten must not be read this way: its dangling operands would be
    /// lost when it is written back. The composer decodes those with [`Self::content`] and
    /// `strict`, which refuses them.
    #[doc(hidden)]
    pub fn content_to_read(
        &mut self,
        doc: &Document,
        id: ObjectId,
    ) -> Result<Content, PdfEditError> {
        let mut bytes = self.decode_stream(doc, id)?;
        if let Ok(content) = self.parse(&bytes, true) {
            return Ok(content);
        }
        // An exhausted charge fails here too: it left `tokens` as it was, below `bytes.len()`.
        self.tokens = self
            .tokens
            .checked_sub(bytes.len().saturating_add(OPERANDS_CLOSER.len()))
            .ok_or(PdfEditError::MalformedContent)?;
        bytes.reserve_exact(OPERANDS_CLOSER.len());
        bytes.extend_from_slice(OPERANDS_CLOSER);
        let mut content =
            Content::decode_strict(&bytes).map_err(|_| PdfEditError::MalformedContent)?;
        if content
            .operations
            .last()
            .is_some_and(|op| op.operator == "n")
        {
            content.operations.pop();
        }
        Ok(content)
    }
}

/// What [`ContentBudget::content_to_read`] appends to a stream that does not parse as it stands: a
/// line break (so a trailing comment ends) and `n`, an operator that takes any operands.
const OPERANDS_CLOSER: &[u8] = b"\nn";

// -------------------------------------------------------------------------------------------
// Byte entry point
// -------------------------------------------------------------------------------------------

/// True for a document that is or was encrypted. The reader opens one that has only an owner
/// password and drops its `/Encrypt`: saving it would lose the owner's protection unnoticed.
#[doc(hidden)]
pub fn is_protected(doc: &Document) -> bool {
    doc.was_encrypted() || doc.is_encrypted()
}

/// Loads `bytes` as a PDF and walks page `page`, deriving the document digest itself.
///
/// This is the seam the app crate's `inspect_pdf_page` command calls, so the Tauri adapter never
/// needs `lopdf` in scope — it authorizes a path, reads it, and hands the bytes here.
pub fn page_graph_from_bytes(bytes: &[u8], page: u32) -> Result<PdfPageGraph, PdfEditError> {
    let doc = load_pdf(bytes).map_err(|_| PdfEditError::MalformedContent)?;
    let doc_sha256 = document_sha256(bytes);
    walk_page_graph(&doc, &doc_sha256, page)
}

// -------------------------------------------------------------------------------------------
// Page graph assembly
// -------------------------------------------------------------------------------------------

/// Core inspection logic, separated from the Tauri command so it is directly unit-testable
/// against an in-memory `Document` with no filesystem/broker involved (mirrors
/// `pdf_text_edit.rs`'s `apply_text_edits`/`edit_pdf_text` split).
pub fn walk_page_graph(
    doc: &Document,
    document_sha256: &str,
    page: u32,
) -> Result<PdfPageGraph, PdfEditError> {
    if crate::inspect::is_protected(doc) {
        return Err(PdfEditError::EncryptedDocument);
    }

    let pages = doc.get_pages();
    let page_id = *pages.get(&page).ok_or(PdfEditError::MalformedContent)?;
    let page_obj = doc
        .get_object(page_id)
        .map_err(|_| PdfEditError::MalformedContent)?;
    let page_dict = page_obj
        .as_dict()
        .map_err(|_| PdfEditError::MalformedContent)?;

    let media_box = resolve_rect(doc, page_dict, b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let crop_box = resolve_rect(doc, page_dict, b"CropBox").unwrap_or(media_box);
    let rotation = resolve_rotation(doc, page_dict);

    let stream_ids = page_content_stream_ids(doc, page_id)?;
    let fonts = resolve_page_fonts(doc, page_id);
    let ext_gstates = ext_gstates(doc, page_resources(doc, page_dict));

    let mut glyphs: Vec<PositionedGlyph> = Vec::new();
    let mut painted_bounds: Vec<PaintedBoundsEntry> = Vec::new();
    let mut rejections: Vec<PdfTextIsland> = Vec::new();
    let mut spacing: HashMap<SpacingKey, GlyphSpacing> = HashMap::new();

    // A page's `/Contents` array is ONE logical content stream split at token boundaries (ISO
    // 32000-1 7.8.2): graphics and text state (`Tf`, `Tc`, `Tw`, `cm`, `q`...) carry from one
    // stream into the next. Each stream is still decoded and addressed separately (sparse writes
    // need the boundaries), but the walker state flows through them.
    let mut walk_state = WalkState::new();
    // One decoded stream is held at a time, and every decode and parse is charged to the page's
    // budget before it allocates (so a stream listed a thousand times costs a thousand charges).
    let mut budget = ContentBudget::new();
    for (index, id) in stream_ids.into_iter().enumerate() {
        let bytes = budget.decode_stream(doc, id)?;
        let content = budget.parse(&bytes, false)?;
        drop(bytes);
        let stream = PageStream {
            contents_index: index as u32,
            stream_ref: (id.0, id.1),
        };
        walk_state = walk_stream(
            &stream,
            &content,
            page,
            document_sha256,
            &fonts,
            &ext_gstates,
            walk_state,
            &mut glyphs,
            &mut painted_bounds,
            &mut rejections,
            &mut spacing,
        )?;
    }

    let mut islands = group_islands(
        page,
        document_sha256,
        glyphs,
        &painted_bounds,
        &fonts,
        &spacing,
    );
    islands.extend(rejections);

    Ok(PdfPageGraph {
        document_sha256: document_sha256.to_string(),
        page,
        media_box,
        crop_box,
        rotation,
        islands,
    })
}

/// The page's `/Resources`, inherited like any page attribute, through the bounded
/// [`resolve_inherited`].
fn page_resources<'a>(doc: &'a Document, page_dict: &'a Dictionary) -> Option<&'a Dictionary> {
    resolve_inherited(doc, page_dict, b"Resources")
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
}

/// The `/ExtGState` entries of `resources`, each mapped to whether it carries a `/Font`
/// (which switches the text font without a `Tf`).
fn ext_gstates(doc: &Document, resources: Option<&Dictionary>) -> HashMap<Vec<u8>, bool> {
    let mut out = HashMap::new();
    let Some(states) = resources
        .and_then(|r| r.get(b"ExtGState").ok())
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
    else {
        return out;
    };
    for (name, entry) in states.iter() {
        let sets_font = match deref_obj(doc, entry).and_then(|o| o.as_dict().ok()) {
            Some(dict) => dict.has(b"Font"),
            None => true, // unreadable: assume the worst
        };
        out.insert(name.clone(), sets_font);
    }
    out
}

/// The resource categories a content stream names (`Tf`, `Do`, `gs`, `cs`/`scn`, `sh`, `BDC`).
const RESOURCE_CATEGORIES: [&[u8]; 7] = [
    b"Font",
    b"XObject",
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
    b"Properties",
];

/// What one resource name resolves to on a page.
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum ResourceTarget {
    /// An indirect object that exists in the document.
    Reference(ObjectId),
    /// An inline object.
    Direct,
}

/// Every `(category, name)` a page's content can resolve, keyed by page number.
#[doc(hidden)]
pub type ResourceFingerprint = BTreeMap<u32, BTreeMap<(Vec<u8>, Vec<u8>), ResourceTarget>>;

/// What each page's *effective* resources resolve to: the nearest `/Resources` on the page or its
/// `/Parent` chain (bounded, see [`resolve_inherited`]), which is the dictionary a viewer uses,
/// never a merge of levels. A name whose indirect target does not exist is not recorded: it
/// resolved to nothing before and cannot be lost.
///
/// Bounded: the fingerprint holds one entry per (page, category, name), and a page tree whose
/// thousands of pages all inherit one resource dictionary of hundreds of thousands of names would
/// otherwise multiply into billions. Past [`MAX_FINGERPRINT_ENTRIES`] the fingerprint is refused
/// (a truncated one would pass "preserved" vacuously) as malformed content.
#[doc(hidden)]
pub fn resource_fingerprint(doc: &Document) -> Result<ResourceFingerprint, PdfEditError> {
    let mut out = ResourceFingerprint::new();
    let mut entries_left = MAX_FINGERPRINT_ENTRIES;
    for (number, page_id) in doc.get_pages() {
        let mut names = BTreeMap::new();
        let resources = doc
            .get_object(page_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|page| resolve_inherited(doc, page, b"Resources"))
            .and_then(|o| deref_obj(doc, o))
            .and_then(|o| o.as_dict().ok());
        if let Some(resources) = resources {
            for category in RESOURCE_CATEGORIES {
                let Some(group) = resources
                    .get(category)
                    .ok()
                    .and_then(|o| deref_obj(doc, o))
                    .and_then(|o| o.as_dict().ok())
                else {
                    continue;
                };
                for (name, entry) in group.iter() {
                    let target = match entry {
                        Object::Reference(id) => {
                            if doc.get_object(*id).is_err() {
                                continue;
                            }
                            ResourceTarget::Reference(*id)
                        }
                        _ => ResourceTarget::Direct,
                    };
                    entries_left = entries_left
                        .checked_sub(1)
                        .ok_or(PdfEditError::MalformedContent)?;
                    names.insert((category.to_vec(), name.clone()), target);
                }
            }
        }
        out.insert(number, names);
    }
    Ok(out)
}

/// Most (page, category, name) entries a [`ResourceFingerprint`] may hold.
const MAX_FINGERPRINT_ENTRIES: usize = 1 << 21;

/// True when every page in `before` still resolves every resource name it resolved, to the same
/// target. An edit may add resources (a new font); it must never hide one the page already used.
#[doc(hidden)]
pub fn resources_preserved(
    before: &ResourceFingerprint,
    after: &ResourceFingerprint,
) -> bool {
    before.iter().all(|(page, names)| {
        after.get(page).is_some_and(|now| {
            names
                .iter()
                .all(|(key, target)| now.get(key) == Some(target))
        })
    })
}

/// One page `/Contents` entry's address, kept separate rather than concatenated (per §5.2: "Do not
/// use lopdf get_page_content as source identity because concatenation destroys stream boundaries
/// required for sparse writes"). Its bytes are decoded one stream at a time, under the page's
/// [`ContentBudget`], and are not retained here.
struct PageStream {
    contents_index: u32,
    stream_ref: (u32, u16),
}

/// Resolves a page's `/Contents` value to its ordered content-stream object ids.
///
/// `/Contents` is a stream reference, a direct array of stream references, **or an indirect
/// reference to an array** of stream references (ISO 32000-1 7.7.3.3: "an array or a stream").
/// The indirect-array form is what Acrobat-class producers emit (e.g. `uscis-i9.pdf`, where
/// `/Contents 1636 0 R` is an array of eight streams); reading every `Reference` as one stream
/// made those pages fail with `MalformedContent`. Shared by inspection, composition and
/// save-verification so they cannot disagree about what a page contains.
#[doc(hidden)]
pub fn content_stream_ids(
    doc: &Document,
    contents: &Object,
) -> Result<Vec<ObjectId>, PdfEditError> {
    fn references(items: &[Object]) -> Vec<ObjectId> {
        items
            .iter()
            .filter_map(|o| match o {
                Object::Reference(id) => Some(*id),
                _ => None,
            })
            .collect()
    }
    Ok(match contents {
        Object::Reference(id) => match doc
            .get_object(*id)
            .map_err(|_| PdfEditError::MalformedContent)?
        {
            Object::Array(items) => references(items),
            // A stream (callers verify the type) - or a malformed target they will reject.
            _ => vec![*id],
        },
        Object::Array(items) => references(items),
        _ => Vec::new(),
    })
}

/// The page's ordered content-stream ids. Nothing is decoded here; each id may repeat, and each
/// occurrence is decoded (and charged) separately.
#[doc(hidden)]
pub fn page_content_stream_ids(
    doc: &Document,
    page_id: ObjectId,
) -> Result<Vec<ObjectId>, PdfEditError> {
    let page_obj = doc
        .get_object(page_id)
        .map_err(|_| PdfEditError::MalformedContent)?;
    let page_dict = page_obj
        .as_dict()
        .map_err(|_| PdfEditError::MalformedContent)?;
    let contents = page_dict
        .get(b"Contents")
        .map_err(|_| PdfEditError::MalformedContent)?;
    let ids = content_stream_ids(doc, contents)?;
    for id in &ids {
        doc.get_object(*id)
            .map_err(|_| PdfEditError::MalformedContent)?
            .as_stream()
            .map_err(|_| PdfEditError::MalformedContent)?;
    }
    Ok(ids)
}

// -------------------------------------------------------------------------------------------
// §5.2 — Page/crop box + rotation, with inheritance
// -------------------------------------------------------------------------------------------

/// Deepest `/Parent` chain followed when looking up an inherited page attribute. Real page trees
/// are a handful of levels; a chain longer than this is hostile or corrupt.
#[doc(hidden)]
pub const MAX_INHERIT_DEPTH: usize = 64;

/// Looks `key` up on `dict`, then up its `/Parent` chain. Bounded two ways: a visited set stops a
/// cycle (a page whose `/Parent` is itself, two nodes pointing at each other) and
/// [`MAX_INHERIT_DEPTH`] stops a very long acyclic chain. Either way the answer is `None`.
#[doc(hidden)]
pub fn resolve_inherited<'a>(
    doc: &'a Document,
    mut dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    for _ in 0..=MAX_INHERIT_DEPTH {
        if let Ok(v) = dict.get(key) {
            return Some(v);
        }
        let parent = dict.get(b"Parent").ok()?;
        let parent_id = match parent {
            Object::Reference(id) => *id,
            _ => return None,
        };
        if !seen.insert(parent_id) {
            return None;
        }
        let parent_obj = doc.get_object(parent_id).ok()?;
        dict = parent_obj.as_dict().ok()?;
    }
    None
}

#[doc(hidden)]
pub fn deref_obj<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok(),
        other => Some(other),
    }
}

#[doc(hidden)]
pub fn object_number(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r as f64),
        _ => None,
    }
}

#[doc(hidden)]
pub fn resolve_rect(doc: &Document, page_dict: &Dictionary, key: &[u8]) -> Option<[f64; 4]> {
    let obj = resolve_inherited(doc, page_dict, key)?;
    let obj = deref_obj(doc, obj)?;
    let arr = obj.as_array().ok()?;
    let nums: Vec<f64> = arr
        .iter()
        .filter_map(|item| deref_obj(doc, item).and_then(object_number))
        .collect();
    if nums.len() != 4 {
        return None;
    }
    Some([nums[0], nums[1], nums[2], nums[3]])
}

#[doc(hidden)]
pub fn resolve_rotation(doc: &Document, page_dict: &Dictionary) -> i32 {
    resolve_inherited(doc, page_dict, b"Rotate")
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_i64().ok())
        .map(|r| (r as i32).rem_euclid(360))
        .unwrap_or(0)
}

// -------------------------------------------------------------------------------------------
// §7-adjacent — page font resolution into owned, 'static decode tables
//
// `TextState::font` is `Option<Rc<dyn TextStateFont>>` with no lifetime parameter, i.e. the
// trait object must be `'static`. lopdf's `Encoding<'a>` borrows from `Document`, so it cannot
// be stored directly on a long-lived font handle; instead every font is resolved ONCE per page,
// up front, into fully owned decode/width tables (`BuiltFont`), and the borrowed `Encoding`/
// `Document` reference is dropped before the content-stream walk begins.
// -------------------------------------------------------------------------------------------

#[cfg(test)]
#[path = "../tests/unit/inspect.rs"]
mod tests;

#[cfg(all(test, feature = "redact"))]
mod untyped_font_tests {
    use super::*;

    #[test]
    fn a_font_that_does_not_name_its_type_still_reads_its_codes() {
        let mut font = Dictionary::new();
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        let (width, map) = font_unicode(&Document::new(), &font);
        assert_eq!(width, 1);
        assert_eq!(map.get(&u32::from(b'A')).map(String::as_str), Some("A"));
    }
}
