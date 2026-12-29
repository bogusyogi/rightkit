//! The content-stream walk and the grouping of positioned glyphs into islands.

use super::*;

/// One coarse axis-aligned painted-content entry from §5.3's painted-bounds inventory. Kept
/// local to this module (not [`crate::model::PaintedBounds`]'s exact shape, which is
/// `pub(crate)`-visible but not part of the wire graph) since only [`may_join`]'s
/// `has_intervening_painted_content` consumes it here; §8's layout-collision reuse of the same
/// inventory belongs to `compose.rs`, which will build its own from the same walker inputs.
pub(super) struct PaintedBoundsEntry {
    pub(super) page: u32,
    pub(super) bounds: PdfRect,
}

/// Deepest `q` nesting the walker follows. Real producers stay in the tens (viewers document 28);
/// a content stream of millions of unbalanced `q` would otherwise grow the stack without bound.
/// A page that nests deeper is refused as malformed content.
pub(super) const MAX_GRAPHICS_STATE_DEPTH: usize = 1 << 16;

/// The graphics state `q` saves and `Q` restores. ISO 32000-1 8.4.2 and 9.3.1 put the text state
/// parameters - font and size (`Tf`), `Tc`, `Tw`, `Tz`, `TL`, `Ts`, `Tr` - in the graphics state,
/// so `Q` brings them back together with the CTM and the paint; the text matrix and text line
/// matrix are not part of it and `Q` leaves them alone.
pub(super) struct SavedGraphicsState {
    pub(super) ctm: Matrix,
    pub(super) paint: PaintState,
    pub(super) font: Option<Rc<dyn TextStateFont>>,
    pub(super) font_size: f64,
    pub(super) char_spacing: f64,
    pub(super) word_spacing: f64,
    pub(super) horizontal_scale: f64,
    pub(super) leading: f64,
    pub(super) text_rise: f64,
    pub(super) render_mode: TextRenderMode,
}

impl SavedGraphicsState {
    pub(super) fn capture(ctm: Matrix, paint: &PaintState, text: &TextState) -> SavedGraphicsState {
        SavedGraphicsState {
            ctm,
            paint: paint.clone(),
            font: text.font.clone(),
            font_size: text.font_size,
            char_spacing: text.char_spacing,
            word_spacing: text.word_spacing,
            horizontal_scale: text.horizontal_scale,
            leading: text.leading,
            text_rise: text.text_rise,
            render_mode: text.render_mode,
        }
    }

    /// Writes the saved state back. The text matrices are deliberately not touched.
    pub(super) fn restore(self, ctm: &mut Matrix, paint: &mut PaintState, text: &mut TextState) {
        *ctm = self.ctm;
        *paint = self.paint;
        text.font = self.font;
        text.font_size = self.font_size;
        text.char_spacing = self.char_spacing;
        text.word_spacing = self.word_spacing;
        text.horizontal_scale = self.horizontal_scale;
        text.leading = self.leading;
        text.text_rise = self.text_rise;
        text.render_mode = self.render_mode;
    }
}

/// Most numeric `TJ` items one page may push into gap provenance, however they are grouped. Each
/// item is moved into the gap in front of the next real string, never copied, so retained state is
/// linear in the items; this bound turns "linear in a 64 MiB stream of `0 0 0 ...`" into a fixed
/// few megabytes. Past it a gap simply has no provenance, which only makes its island
/// `positioned_text_run` (not editable).
pub(super) const MAX_GAP_NUMBERS_PER_PAGE: usize = 1 << 20;

/// Numeric `TJ` items seen since the last non-empty string was shown, with no positioning/state
/// operator in between: the adjustments that act before the next string, across empty strings and
/// across show operators (`[(a) -333] TJ (b) Tj`).
#[derive(Debug)]
pub(super) struct TrailingGaps {
    pub(super) numbers: Vec<GapNumber>,
    /// Items were dropped (the page budget ran out) since the gap began, so `numbers` is not the
    /// whole gap.
    pub(super) truncated: bool,
    /// Items this page may still record.
    pub(super) budget: usize,
}

impl TrailingGaps {
    pub(super) fn new() -> TrailingGaps {
        TrailingGaps::with_budget(MAX_GAP_NUMBERS_PER_PAGE)
    }

    pub(super) fn with_budget(budget: usize) -> TrailingGaps {
        TrailingGaps {
            numbers: Vec::new(),
            truncated: false,
            budget,
        }
    }

    /// A positioning/state operator ends the gap: its numbers explain nothing after it.
    pub(super) fn clear(&mut self) {
        self.numbers.clear();
        self.truncated = false;
    }

    pub(super) fn push(&mut self, number: GapNumber) {
        if self.budget == 0 {
            self.truncated = true;
            return;
        }
        self.budget -= 1;
        self.numbers.push(number);
    }

    /// Moves the accumulated numbers out for the next *real* glyph-bearing string and starts a new
    /// gap. An empty string must never call this (it shows nothing, so the numbers still belong
    /// to the next real string): cloning here once per empty operand retained a copy of the whole
    /// gap per operand, which is quadratic. A gap that lost items to the budget is reported empty
    /// rather than partial, because a partial list would pass for the whole gap.
    pub(super) fn take(&mut self) -> Vec<GapNumber> {
        let numbers = std::mem::take(&mut self.numbers);
        if std::mem::take(&mut self.truncated) {
            return Vec::new();
        }
        numbers
    }
}

/// Walker state that survives from one `/Contents` stream into the next.
pub(super) struct WalkState {
    pub(super) gs_stack: Vec<SavedGraphicsState>,
    pub(super) ctm: Matrix,
    pub(super) paint: PaintState,
    pub(super) text_state: TextState,
    pub(super) path_points: Vec<(f64, f64)>,
    /// Set by any text-positioning/state operator, consumed by the next show operator.
    pub(super) break_pending: bool,
    pub(super) trailing: TrailingGaps,
}

impl WalkState {
    pub(super) fn new() -> WalkState {
        WalkState {
            gs_stack: Vec::new(),
            ctm: Matrix::IDENTITY,
            paint: PaintState {
                render_mode: TextRenderMode::Fill,
                fill_color: None,
                stroke_color: None,
            },
            text_state: TextState::new(),
            path_points: Vec::new(),
            break_pending: true,
            trailing: TrailingGaps::new(),
        }
    }
}

/// `Tc`/`Tw`/`Tz` in force at one show operator, keyed by the operator's address. The island
/// layout reads it so a replacement is measured with the same pen advance the walker used.
#[derive(Clone)]
pub(super) struct GlyphSpacing {
    pub(super) char_spacing: f64,
    pub(super) word_spacing: f64,
    pub(super) horizontal_scale: f64,
    /// Numeric `TJ` items immediately before this string operand, in the same array.
    pub(super) preceding: Vec<GapNumber>,
    /// A text-positioning or state operator (`Td`, `Tm`, `Tf`, `cm`, `q`, ...) ran between the
    /// previous show operator and this one.
    pub(super) break_before: bool,
    /// The string is shown by `'` or `"`, which move to the next line as well (see
    /// [`is_line_moving_show`]).
    pub(super) line_move: bool,
}

/// True for the show operators that also move to the next line: `'` and `"`. A `TJ` number can
/// carry a glyph's pen advance but not that line move, so the composer refuses to remove glyphs
/// they show (`compose::remove_glyphs_keeping_pen`), and inspection must not advertise a
/// substitution edit for text they show (`substitution_editable`). Both read this one predicate.
#[doc(hidden)]
pub fn is_line_moving_show(operator: &str) -> bool {
    matches!(operator, "'" | "\"")
}

pub(super) type SpacingKey = ((u32, u16), u32, u32, u32);

pub(super) fn spacing_key(source: &SourceAddress) -> SpacingKey {
    (
        source.stream_ref,
        source.contents_index,
        source.operator_index,
        source.operand_index,
    )
}

pub(super) fn glyph_spacing_key(source: &GlyphSourceAddress) -> SpacingKey {
    (
        source.stream_ref,
        source.contents_index,
        source.operator_index,
        source.operand_index,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn walk_stream(
    stream: &PageStream,
    content: &Content,
    page: u32,
    document_sha256: &str,
    fonts: &HashMap<Vec<u8>, Rc<BuiltFont>>,
    ext_gstates: &HashMap<Vec<u8>, bool>,
    state: WalkState,
    glyphs: &mut Vec<PositionedGlyph>,
    painted_bounds: &mut Vec<PaintedBoundsEntry>,
    rejections: &mut Vec<PdfTextIsland>,
    spacing: &mut HashMap<SpacingKey, GlyphSpacing>,
) -> Result<WalkState, PdfEditError> {
    let WalkState {
        mut gs_stack,
        mut ctm,
        mut paint,
        mut text_state,
        mut path_points,
        mut break_pending,
        mut trailing,
    } = state;

    for (op_idx, op) in content.operations.iter().enumerate() {
        let source = SourceAddress {
            stream_ref: stream.stream_ref,
            contents_index: stream.contents_index,
            operator_index: op_idx as u32,
            operand_index: 0,
        };

        // Anything that can move or restyle the pen between two shows is a break in the run.
        if matches!(
            op.operator.as_str(),
            "Td" | "TD"
                | "Tm"
                | "T*"
                | "'"
                | "\""
                | "Tf"
                | "Tc"
                | "Tw"
                | "Tz"
                | "TL"
                | "Ts"
                | "Tr"
                | "cm"
                | "q"
                | "Q"
                | "BT"
                | "ET"
        ) {
            break_pending = true;
            trailing.clear();
        }
        match op.operator.as_str() {
            "gs" => {
                // An ExtGState may set the font (`/Font [ref size]`), which no `Tf` announces: the
                // walker would keep decoding through the previous font. A gs that sets it - or one
                // this page's resources cannot resolve - drops the active font and is a seam in
                // the run; text shown until the next `Tf` is an unresolved-font island.
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                let sets_font = name
                    .and_then(|n| ext_gstates.get(n).copied())
                    .unwrap_or(true);
                if sets_font {
                    text_state.font = None;
                    break_pending = true;
                    trailing.clear();
                }
            }
            "q" => {
                if gs_stack.len() >= MAX_GRAPHICS_STATE_DEPTH {
                    return Err(PdfEditError::MalformedContent);
                }
                gs_stack.push(SavedGraphicsState::capture(ctm, &paint, &text_state));
            }
            "Q" => {
                if let Some(saved) = gs_stack.pop() {
                    saved.restore(&mut ctm, &mut paint, &mut text_state);
                }
            }
            "cm" => {
                if let Some(m) = matrix_from_operands(&op.operands) {
                    ctm = m.then(ctm);
                }
            }
            "BT" => {
                text_state.ctm = ctm;
                text_state.begin_text();
            }
            "ET" => {}
            "Tm" => {
                if let Some(m) = matrix_from_operands(&op.operands) {
                    text_state.set_tm(m);
                }
            }
            "Td" => {
                if let [tx, ty] = operand_numbers(&op.operands).as_slice() {
                    text_state.move_line(*tx, *ty);
                }
            }
            "TD" => {
                if let [tx, ty] = operand_numbers(&op.operands).as_slice() {
                    text_state.leading = -*ty;
                    text_state.move_line(*tx, *ty);
                }
            }
            "T*" => text_state.next_line(),
            "TL" => {
                if let [tl] = operand_numbers(&op.operands).as_slice() {
                    text_state.leading = *tl;
                }
            }
            "Tc" => {
                if let [tc] = operand_numbers(&op.operands).as_slice() {
                    text_state.char_spacing = *tc;
                }
            }
            "Tw" => {
                if let [tw] = operand_numbers(&op.operands).as_slice() {
                    text_state.word_spacing = *tw;
                }
            }
            "Tz" => {
                if let [tz] = operand_numbers(&op.operands).as_slice() {
                    text_state.horizontal_scale = *tz / 100.0;
                }
            }
            "Ts" => {
                if let [ts] = operand_numbers(&op.operands).as_slice() {
                    text_state.text_rise = *ts;
                }
            }
            "Tr" => {
                if let [tr] = operand_numbers(&op.operands).as_slice() {
                    let mode = TextRenderMode::from_operand(*tr as i64);
                    text_state.render_mode = mode;
                    paint.render_mode = mode;
                }
            }
            "Tf" => {
                if let Some(Object::Name(name)) = op.operands.first() {
                    text_state.font = fonts
                        .get(name)
                        .map(|f| Rc::clone(f) as Rc<dyn TextStateFont>);
                }
                if let Some(size) = op.operands.get(1).and_then(object_number) {
                    text_state.font_size = size;
                }
            }
            "rg" => {
                let n = operand_numbers(&op.operands);
                if let [r, g, b] = n.as_slice() {
                    paint.fill_color = Some([*r, *g, *b, 1.0]);
                }
            }
            "g" => {
                if let [gray] = operand_numbers(&op.operands).as_slice() {
                    paint.fill_color = Some([*gray, *gray, *gray, 1.0]);
                }
            }
            "k" => {
                let n = operand_numbers(&op.operands);
                if let [c, m, y, kk] = n.as_slice() {
                    paint.fill_color = Some([
                        (1.0 - c) * (1.0 - kk),
                        (1.0 - m) * (1.0 - kk),
                        (1.0 - y) * (1.0 - kk),
                        1.0,
                    ]);
                }
            }
            "Tj" => {
                text_state.ctm = ctm;
                if let Some(operand) = op.operands.first() {
                    // An empty string shows nothing: the adjustments before it still belong to
                    // the gap in front of the next real string, so they are neither copied nor
                    // taken here.
                    let preceding = if is_empty_string(operand) {
                        Vec::new()
                    } else {
                        trailing.take()
                    };
                    show_operand(
                        &mut text_state,
                        &source,
                        0,
                        operand,
                        page,
                        document_sha256,
                        &paint,
                        glyphs,
                        rejections,
                        spacing,
                        preceding,
                        &mut break_pending,
                    )?;
                }
            }
            "'" => {
                text_state.ctm = ctm;
                text_state.next_line();
                if let Some(operand) = op.operands.first() {
                    show_operand(
                        &mut text_state,
                        &source,
                        0,
                        operand,
                        page,
                        document_sha256,
                        &paint,
                        glyphs,
                        rejections,
                        spacing,
                        Vec::new(),
                        &mut break_pending,
                    )?;
                }
            }
            "\"" => {
                text_state.ctm = ctm;
                let nums = operand_numbers(&op.operands);
                if nums.len() >= 2 {
                    text_state.word_spacing = nums[0];
                    text_state.char_spacing = nums[1];
                }
                text_state.next_line();
                if let Some(operand) = op.operands.get(2) {
                    show_operand(
                        &mut text_state,
                        &source,
                        0,
                        operand,
                        page,
                        document_sha256,
                        &paint,
                        glyphs,
                        rejections,
                        spacing,
                        Vec::new(),
                        &mut break_pending,
                    )?;
                }
            }
            "TJ" => {
                text_state.ctm = ctm;
                if let Some(Object::Array(items)) = op.operands.first() {
                    for (item_idx, item) in items.iter().enumerate() {
                        match item {
                            Object::String(..) => {
                                // An empty string shows nothing: the adjustments around it still
                                // belong to the gap before the next real string, so they stay in
                                // `trailing` (cloning them here per empty operand is quadratic
                                // in an array of empty strings). Only a real string takes them.
                                let preceding = if is_empty_string(item) {
                                    Vec::new()
                                } else {
                                    trailing.take()
                                };
                                show_operand(
                                    &mut text_state,
                                    &source,
                                    item_idx as u32,
                                    item,
                                    page,
                                    document_sha256,
                                    &paint,
                                    glyphs,
                                    rejections,
                                    spacing,
                                    preceding,
                                    &mut break_pending,
                                )?;
                            }
                            Object::Integer(_) | Object::Real(_) => {
                                let value = object_number(item).unwrap_or(0.0);
                                trailing.push(GapNumber {
                                    operator_index: op_idx as u32,
                                    item_index: item_idx as u32,
                                    value,
                                });
                                let adj = -(value / 1000.0)
                                    * text_state.font_size
                                    * text_state.horizontal_scale;
                                text_state.text_matrix.translate_text(adj, 0.0);
                            }
                            _ => {}
                        }
                    }
                }
            }
            "m" | "l" => {
                let n = operand_numbers(&op.operands);
                if n.len() == 2 {
                    path_points.push(ctm.transform((n[0], n[1])));
                }
            }
            "c" => {
                let n = operand_numbers(&op.operands);
                if n.len() == 6 {
                    path_points.push(ctm.transform((n[0], n[1])));
                    path_points.push(ctm.transform((n[2], n[3])));
                    path_points.push(ctm.transform((n[4], n[5])));
                }
            }
            "v" | "y" => {
                let n = operand_numbers(&op.operands);
                if n.len() == 4 {
                    path_points.push(ctm.transform((n[0], n[1])));
                    path_points.push(ctm.transform((n[2], n[3])));
                }
            }
            "re" => {
                let n = operand_numbers(&op.operands);
                if n.len() == 4 {
                    let (x, y, w, h) = (n[0], n[1], n[2], n[3]);
                    for corner in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)] {
                        path_points.push(ctm.transform(corner));
                    }
                }
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                if let Some(bounds) = bounds_from_points(&path_points) {
                    painted_bounds.push(PaintedBoundsEntry { page, bounds });
                }
                path_points.clear();
            }
            "n" => path_points.clear(),
            "Do" => {
                let corners =
                    [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|p| ctm.transform(p));
                if let Some(bounds) = bounds_from_points(&corners) {
                    painted_bounds.push(PaintedBoundsEntry { page, bounds });
                }
            }
            _ => {}
        }

        // `'` and `"` show their string as operand 0 of the operator.
        if is_line_moving_show(&op.operator) {
            if let Some(entry) = spacing.get_mut(&spacing_key(&source)) {
                entry.line_move = true;
            }
        }
    }

    Ok(WalkState {
        gs_stack,
        ctm,
        paint,
        text_state,
        path_points,
        break_pending,
        trailing,
    })
}

pub(super) fn is_empty_string(obj: &Object) -> bool {
    matches!(obj, Object::String(bytes, _) if bytes.is_empty())
}

/// Shows one `Tj`/`TJ`-item/`'`/`"` string operand: resolves the active font/matrix validity,
/// then either appends positioned glyphs (success) or records a typed uneditable island
/// (unresolved font, or singular CTM/text matrix) — §5.2's "typed uneditable islands" contract.
#[allow(clippy::too_many_arguments)]
pub(super) fn show_operand(
    text_state: &mut TextState,
    source: &SourceAddress,
    operand_index: u32,
    operand: &Object,
    page: u32,
    document_sha256: &str,
    paint: &PaintState,
    glyphs: &mut Vec<PositionedGlyph>,
    rejections: &mut Vec<PdfTextIsland>,
    spacing: &mut HashMap<SpacingKey, GlyphSpacing>,
    preceding: Vec<GapNumber>,
    break_pending: &mut bool,
) -> Result<(), PdfEditError> {
    let mut source_op = source.clone();
    source_op.operand_index = operand_index;

    if text_state.font.is_none() {
        rejections.push(rejected_island(
            document_sha256,
            page,
            rejections.len(),
            PdfEditError::UnsupportedEncoding,
            Some(PdfEditBlocker::UnsupportedFontType),
        ));
        return Ok(());
    }
    if is_singular(text_state.ctm) || is_singular(text_state.text_matrix) {
        rejections.push(rejected_island(
            document_sha256,
            page,
            rejections.len(),
            PdfEditError::UnsupportedTransform,
            None,
        ));
        return Ok(());
    }

    // An empty string produces no glyph, so nothing ever looks its spacing up; recording one per
    // empty operand would only grow the map.
    if !is_empty_string(operand) {
        spacing.insert(
            spacing_key(&source_op),
            GlyphSpacing {
                char_spacing: text_state.char_spacing,
                word_spacing: text_state.word_spacing,
                horizontal_scale: text_state.horizontal_scale,
                preceding,
                break_before: false,
                line_move: false,
            },
        );
    }

    let before = glyphs.len();
    let shown = visit_text_show(text_state, &source_op, operand, page, paint, glyphs);
    if shown.is_ok() && glyphs.len() > before {
        if let Some(entry) = spacing.get_mut(&spacing_key(&source_op)) {
            entry.break_before = std::mem::take(break_pending);
        }
    }
    if let Err(error) = shown {
        glyphs.truncate(before);
        // An exhausted decode budget refuses the whole page: it is hostile or absurd input, not a
        // font quirk to record as one more uneditable island.
        if matches!(error, PdfEditError::TextOverflow) {
            return Err(error);
        }
        // `decode_show_operand` raises UnsupportedEncoding only for a code the font has no
        // authoritative width for; other failures (odd-length operand, degenerate quad) have no
        // font-level blocker.
        let blocker = matches!(error, PdfEditError::UnsupportedEncoding)
            .then_some(PdfEditBlocker::MissingMetrics);
        rejections.push(rejected_island(
            document_sha256,
            page,
            rejections.len(),
            PdfEditError::UnsupportedEncoding,
            blocker,
        ));
    }
    Ok(())
}

pub(super) fn is_singular(m: Matrix) -> bool {
    (m.a * m.d - m.b * m.c).abs() < 1e-9
}

/// §5.2's `visit_text_show`: decodes one show operand through the active font and appends one
/// [`PositionedGlyph`] per glyph, advancing `state.text_matrix` per PDF spec 9.4.3/9.4.4.
pub(super) fn visit_text_show(
    state: &mut TextState,
    source: &SourceAddress,
    operand: &Object,
    page: u32,
    paint: &PaintState,
    out: &mut Vec<PositionedGlyph>,
) -> Result<(), PdfEditError> {
    let font = state.font.clone().ok_or(PdfEditError::MalformedContent)?;
    let decoded = font.decode_show_operand(operand)?;

    for glyph in decoded {
        let text_matrix = state.text_matrix;
        let quad = state.glyph_quad(&glyph, text_matrix)?;
        let origin = state.origin();
        // `Tw` follows the encoded byte, not the character: single-byte code 32 only (see
        // `takes_word_spacing`).
        let advance = font.advance(glyph.cid, state.font_size)
            + state.char_spacing
            + if glyph_takes_word_spacing(glyph.cid, glyph.source_range) {
                state.word_spacing
            } else {
                0.0
            };

        out.push(PositionedGlyph {
            page,
            unicode: glyph.unicode,
            cid: glyph.cid,
            origin,
            quad,
            source: source.with_glyph(glyph.source_range),
            font_id: font.id().to_string(),
            font_size: state.font_size,
            pen_advance: advance,
            text_matrix,
            ctm: state.ctm,
            writing_direction: WritingDirection::LeftToRight,
            paint: paint.clone(),
        });

        state
            .text_matrix
            .translate_text(advance * state.horizontal_scale, 0.0);
    }
    Ok(())
}

pub(super) fn rejected_island(
    document_sha256: &str,
    page: u32,
    index: usize,
    reason: PdfEditError,
    blocker: Option<PdfEditBlocker>,
) -> PdfTextIsland {
    PdfTextIsland {
        id: format!("rejected-{page}-{index}"),
        text: String::new(),
        quads: Vec::new(),
        baseline: [0.0, 0.0, 0.0, 0.0],
        appearance: PdfTextAppearance {
            font_id: "unknown".to_string(),
            family: "unknown".to_string(),
            size_pt: 0.0,
            color: PdfColor {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                alpha: 1.0,
            },
        },
        locator: PdfSourceLocator {
            document_sha256: document_sha256.to_string(),
            page,
            spans: Vec::new(),
            island_digest: sha256_hex(format!("rejected-{page}-{index}").as_bytes()),
        },
        editable: false,
        rejection: Some(reason),
        edit_blocker: blocker,
        substitution_editable: false,
        layout: None,
        gaps: Vec::new(),
        run: Vec::new(),
    }
}

pub(super) fn matrix_from_operands(operands: &[Object]) -> Option<Matrix> {
    let nums = operand_numbers(operands);
    if let [a, b, c, d, e, f] = nums.as_slice() {
        Some(Matrix {
            a: *a,
            b: *b,
            c: *c,
            d: *d,
            e: *e,
            f: *f,
        })
    } else {
        None
    }
}

pub(super) fn operand_numbers(operands: &[Object]) -> Vec<f64> {
    operands.iter().filter_map(object_number).collect()
}

pub(super) fn bounds_from_points(points: &[(f64, f64)]) -> Option<PdfRect> {
    if points.is_empty() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(x, y) in points {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    Some(PdfRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    })
}

// -------------------------------------------------------------------------------------------
// §5.3 — Text-island grouping + painted-bounds collision
// -------------------------------------------------------------------------------------------

pub(super) fn quad_x_extent(quad: &[f64; 8]) -> (f64, f64) {
    // Corners are stored as (x,y) pairs, so every even index is an x component.
    let xs = [quad[0], quad[2], quad[4], quad[6]];
    (
        xs.iter().cloned().fold(f64::INFINITY, f64::min),
        xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    )
}

pub(super) fn projected_gap(left: &PositionedGlyph, right: &PositionedGlyph) -> f64 {
    let (_, left_end) = quad_x_extent(&left.quad);
    let (right_start, _) = quad_x_extent(&right.quad);
    right_start - left_end
}

pub(super) fn baseline_distance(left: &PositionedGlyph, right: &PositionedGlyph) -> f64 {
    (left.origin.1 - right.origin.1).abs()
}

/// The em of one glyph in device space: its `Tf` size (text space) times the length of one
/// text-space unit along its baseline (`glyph_axis`, the `(a, b)` row of text matrix x CTM). Every
/// distance the grouping compares it with - gaps, baseline offsets, quads - is device space, so a
/// text-space size on a page under `0.1 0 0 0.1 0 0 cm` would make every tolerance ten times too
/// loose. A glyph whose scale or size is zero or not finite has no usable em and counts as 1.0.
pub(super) fn glyph_em(glyph: &PositionedGlyph) -> f64 {
    let axis = glyph_axis(glyph);
    let em = (glyph.font_size * axis.0.hypot(axis.1)).abs();
    if em.is_finite() && em > 0.0 {
        em
    } else {
        1.0
    }
}

/// The em the join tolerances of two neighbouring glyphs are measured in: the larger of the two,
/// in device space.
pub(super) fn join_em(left: &PositionedGlyph, right: &PositionedGlyph) -> f64 {
    glyph_em(left).max(glyph_em(right))
}

pub(super) fn has_intervening_painted_content(
    left: &PositionedGlyph,
    right: &PositionedGlyph,
    painted_bounds: &[PaintedBoundsEntry],
) -> bool {
    let (_, left_end) = quad_x_extent(&left.quad);
    let (right_start, _) = quad_x_extent(&right.quad);
    if right_start <= left_end {
        return false;
    }
    let em = join_em(left, right);
    let y_min = left.origin.1.min(right.origin.1) - em * 0.5;
    let y_max = left.origin.1.max(right.origin.1) + em * 0.5;
    let gap_rect = PdfRect {
        x: left_end,
        y: y_min,
        width: right_start - left_end,
        height: (y_max - y_min).max(0.01),
    };
    painted_bounds
        .iter()
        .any(|pb| pb.page == left.page && pb.bounds.intersects(gap_rect))
}

/// §5.3's `may_join`, adapted to concrete [`PositionedGlyph`] fields.
pub(super) fn may_join(
    left: &PositionedGlyph,
    right: &PositionedGlyph,
    painted_bounds: &[PaintedBoundsEntry],
) -> bool {
    let em = join_em(left, right);
    let baseline_tolerance = 0.5_f64.max(0.20 * em);
    let gap = projected_gap(left, right);

    left.page == right.page
        && left.writing_direction == right.writing_direction
        && baseline_distance(left, right) <= baseline_tolerance
        && gap >= -0.25 * em
        && gap <= 1.50 * em
        && left.paint == right.paint
        && !has_intervening_painted_content(left, right, painted_bounds)
}

pub(super) fn group_islands(
    page: u32,
    document_sha256: &str,
    mut glyphs: Vec<PositionedGlyph>,
    painted_bounds: &[PaintedBoundsEntry],
    fonts: &HashMap<Vec<u8>, Rc<BuiltFont>>,
    spacing: &HashMap<SpacingKey, GlyphSpacing>,
) -> Vec<PdfTextIsland> {
    let mut runs: Vec<Vec<PositionedGlyph>> = Vec::new();

    for glyph in glyphs.drain(..) {
        let can_join = runs
            .last()
            .and_then(|run| run.last())
            .map(|last| may_join(last, &glyph, painted_bounds))
            .unwrap_or(false);
        if can_join {
            runs.last_mut().expect("checked above").push(glyph);
        } else {
            runs.push(vec![glyph]);
        }
    }

    runs.into_iter()
        .enumerate()
        .map(|(idx, run)| build_island(page, document_sha256, idx, run, fonts, spacing))
        .collect()
}

pub(super) fn build_spans(run: &[PositionedGlyph]) -> Vec<PdfSourceSpan> {
    let mut spans: Vec<PdfSourceSpan> = Vec::new();
    for glyph in run {
        let addr = &glyph.source;
        if let Some(last) = spans.last_mut() {
            if last.stream_ref == addr.stream_ref
                && last.contents_index == addr.contents_index
                && last.operator_index == addr.operator_index
                && last.operand_index == addr.operand_index
                && last.glyph_end == addr.glyph_start
            {
                last.glyph_end = addr.glyph_end;
                last.expected_text.push_str(&glyph.unicode);
                continue;
            }
        }
        spans.push(PdfSourceSpan {
            stream_ref: addr.stream_ref,
            contents_index: addr.contents_index,
            operator_index: addr.operator_index,
            operand_index: addr.operand_index,
            glyph_start: addr.glyph_start,
            glyph_end: addr.glyph_end,
            expected_text: glyph.unicode.clone(),
            expected_digest: String::new(),
        });
    }
    // Hashed once per span: hashing while merging would cost the square of a long run.
    for span in &mut spans {
        span.expected_digest = expected_text_digest(&span.expected_text);
    }
    spans
}

/// Device-space length of the text-space x unit at a glyph: the `(a, b)` row of
/// `text matrix x CTM`, i.e. how far one text-space unit along the baseline moves on the page.
pub(super) fn glyph_axis(glyph: &PositionedGlyph) -> (f64, f64) {
    let combined = glyph.text_matrix.then(glyph.ctm);
    (combined.a, combined.b)
}

/// Relative tolerance when comparing sizes and scales across the glyphs of one island.
pub(super) const TEXT_STATE_TOLERANCE: f64 = 1e-6;

/// Absolute tolerance (text-space units) when comparing `Tc`/`Tw` across an island. Producers
/// nudge `Tw` by thousandths to justify a line; that is far below anything a fit check can see,
/// and the layout uses the first span's value.
pub(super) const SPACING_TOLERANCE: f64 = 0.01;

pub(super) fn same_value(a: f64, b: f64) -> bool {
    (a - b).abs() <= TEXT_STATE_TOLERANCE * a.abs().max(b.abs()).max(1.0)
}

/// The island-level half of the re-encodability decision. `None` means a replacement can be
/// written through the island's own font; `Some` is the typed reason it cannot. One replacement
/// string is written back at the island's first span, so every glyph must share the font, the
/// effective size (font size x text/CTM scale), the spacing and one content stream; otherwise the
/// result would look different from the source. The font-level half is `BuiltFont::reverse`.
pub(super) fn island_edit_blocker(
    run: &[PositionedGlyph],
    spans: &[PdfSourceSpan],
    items: &[RunItem],
    fonts: &HashMap<Vec<u8>, Rc<BuiltFont>>,
    spacing: &HashMap<SpacingKey, GlyphSpacing>,
) -> Option<PdfEditBlocker> {
    let first = &run[0];
    let first_axis = glyph_axis(first);
    let first_scale = first_axis.0.hypot(first_axis.1);
    let first_spacing = spacing.get(&glyph_spacing_key(&first.source));
    for glyph in run {
        let axis = glyph_axis(glyph);
        let glyph_spacing = spacing.get(&glyph_spacing_key(&glyph.source));
        let same_spacing = match (first_spacing, glyph_spacing) {
            (Some(a), Some(b)) => {
                (a.char_spacing - b.char_spacing).abs() <= SPACING_TOLERANCE
                    && (a.word_spacing - b.word_spacing).abs() <= SPACING_TOLERANCE
                    && same_value(a.horizontal_scale, b.horizontal_scale)
            }
            _ => false,
        };
        if glyph.font_id != first.font_id
            || !same_value(glyph.font_size, first.font_size)
            || !same_value(axis.0.hypot(axis.1), first_scale)
            || !same_spacing
        {
            return Some(PdfEditBlocker::MixedTextState);
        }
    }
    // A code the CMap does not map decodes to nothing, or to U+FFFD when the PDF library's
    // CMap decoder supplied its replacement character; either way the text would lose the glyph.
    if run
        .iter()
        .any(|glyph| glyph.unicode.is_empty() || glyph.unicode.contains('\u{FFFD}'))
    {
        return Some(PdfEditBlocker::UnmappedGlyphs);
    }
    if spans.iter().any(|span| {
        span.stream_ref != spans[0].stream_ref || span.contents_index != spans[0].contents_index
    }) {
        return Some(PdfEditBlocker::SpansAcrossStreams);
    }
    // A positioning or state operator between two operators of the run: the second operator's
    // glyphs are placed by that operator, so merging them into one string would move them.
    for pair in run.windows(2) {
        let (prev, cur) = (&pair[0].source, &pair[1].source);
        let new_operator = prev.stream_ref != cur.stream_ref
            || prev.contents_index != cur.contents_index
            || prev.operator_index != cur.operator_index;
        if new_operator
            && spacing
                .get(&glyph_spacing_key(cur))
                .is_some_and(|s| s.break_before)
        {
            return Some(PdfEditBlocker::PositionedTextRun);
        }
    }
    // A word gap made by a position move cannot be rebuilt if an edit touches it.
    if items
        .iter()
        .any(|item| item.glyph.is_none() && item.gap_numbers.is_none())
    {
        return Some(PdfEditBlocker::PositionedTextRun);
    }
    match fonts.get(first.font_id.as_bytes()) {
        None => Some(PdfEditBlocker::UnsupportedFontType),
        Some(font) => font.reverse.as_ref().err().copied(),
    }
}

/// A gap between two glyphs counts as a word space when its pen distance, beyond what `Tc`
/// already adds, exceeds this fraction of the em (font size x text/CTM scale).
///
/// TeX-class producers write no space glyphs: an inter-word space is a `TJ` adjustment of about
/// -250..-330 thousandths of an em (0.25-0.33 em), while kerns inside words stay under about
/// 0.1 em. Text extractors draw the same line: pdf.js/pdfminer.six treat a gap above roughly 0.1-0.3
/// em as a space (their defaults are expressed against glyph width or the em, from memory and not
/// re-verified here). 0.2 em sits between the two populations; it is the one tunable.
pub(super) const GAP_SPACE_EM: f64 = 0.2;

/// Tolerance (device points) when deciding that a gap is entirely explained by the `TJ`
/// adjustments in front of the next string rather than by a position move.
pub(super) const GAP_PROVENANCE_TOLERANCE_PT: f64 = 0.05;

/// The `TJ` number that moves the pen exactly as one shown glyph of text-space advance `advance`
/// did: a `TJ` number `n` moves it by `-(n / 1000) * font_size` (before `Tz`, which scales both
/// alike). `None` when `font_size` is zero or either value is not finite.
///
/// The number is chosen so the walker's own arithmetic reproduces the glyph's step bit for bit
/// whenever the file can say so: a whole number when that does (the usual case, an integer font
/// width with `Tc` and `Tw` at zero), else the closest value a PDF real (`f32`) holds. A removed
/// glyph then leaves every later glyph at the same text-matrix value, not merely a close one.
pub(super) fn pen_adjustment(advance: f64, font_size: f64) -> Option<f64> {
    if !(advance.is_finite() && font_size.is_finite() && font_size != 0.0) {
        return None;
    }
    let step = |number: f64| -(number / 1000.0) * font_size;
    let exact = -(advance / font_size) * 1000.0;
    let rounded = exact.round();
    if rounded.is_finite() && rounded.abs() < 1e9 && step(rounded) == advance {
        return Some(rounded);
    }
    let stored = f64::from(exact as f32);
    stored.is_finite().then_some(stored)
}

/// Builds the island's run in reading order: real glyphs and, between them, a synthesised space
/// wherever the pen gap passes [`GAP_SPACE_EM`] and neither neighbour is a real space.
pub(super) fn build_run(run: &[PositionedGlyph], spacing: &HashMap<SpacingKey, GlyphSpacing>) -> Vec<RunItem> {
    let first_axis = glyph_axis(&run[0]);
    let first_scale = first_axis.0.hypot(first_axis.1);
    let unit = if first_scale > 0.0 {
        (first_axis.0 / first_scale, first_axis.1 / first_scale)
    } else {
        (1.0, 0.0)
    };
    let along = |x: f64, y: f64| x * unit.0 + y * unit.1;

    let mut items: Vec<RunItem> = Vec::with_capacity(run.len() * 2);
    for (index, glyph) in run.iter().enumerate() {
        let start = along(glyph.quad[0], glyph.quad[1]);
        let end = along(glyph.quad[2], glyph.quad[3]);
        if index > 0 {
            let prev = &run[index - 1];
            let prev_end = items.last().map(|item| item.end).unwrap_or(start);
            let prev_spacing = spacing.get(&glyph_spacing_key(&prev.source));
            let cur_spacing = spacing.get(&glyph_spacing_key(&glyph.source));
            let prev_axis = glyph_axis(prev);
            let prev_scale = prev_axis.0.hypot(prev_axis.1);
            let tc_dev = prev_spacing
                .map(|s| s.char_spacing * s.horizontal_scale * prev_scale)
                .unwrap_or(0.0);
            // A glyph that takes `Tw` (single-byte code 32) advances the pen by `Tw` as well, and
            // that jump is explained by the text state exactly as `Tc` is: it is not a gap.
            let tw_dev = if glyph_takes_word_spacing(
                prev.cid,
                (prev.source.glyph_start, prev.source.glyph_end),
            ) {
                prev_spacing
                    .map(|s| s.word_spacing * s.horizontal_scale * prev_scale)
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            let excess = start - prev_end - tc_dev - tw_dev;
            let em_dev = prev.font_size * prev_scale;
            let adjacent_space = prev.unicode.ends_with(' ') || glyph.unicode.starts_with(' ');
            if excess > GAP_SPACE_EM * em_dev && !adjacent_space {
                let cur_axis = glyph_axis(glyph);
                let cur_scale = cur_axis.0.hypot(cur_axis.1);
                let gap_numbers = cur_spacing.and_then(|s| {
                    let explained: f64 = s
                        .preceding
                        .iter()
                        .map(|n| -(n.value / 1000.0) * glyph.font_size * s.horizontal_scale)
                        .sum::<f64>()
                        * cur_scale;
                    (!s.preceding.is_empty()
                        && (excess - explained).abs() <= GAP_PROVENANCE_TOLERANCE_PT)
                        .then(|| s.preceding.clone())
                });
                items.push(RunItem {
                    glyph: None,
                    text: " ".to_string(),
                    start: prev_end,
                    end: start,
                    gap_numbers,
                    beyond_tc: excess,
                    word_space: false,
                    pen_adjust: None,
                    placement: None,
                });
            }
        }
        items.push(RunItem {
            glyph: Some(glyph.source),
            text: glyph.unicode.clone(),
            start,
            end,
            gap_numbers: None,
            beyond_tc: 0.0,
            word_space: glyph_takes_word_spacing(
                glyph.cid,
                (glyph.source.glyph_start, glyph.source.glyph_end),
            ),
            pen_adjust: pen_adjustment(glyph.pen_advance, glyph.font_size),
            placement: Some((glyph.text_matrix.then(glyph.ctm), glyph.font_size)),
        });
    }
    items
}

pub(super) fn build_island(
    page: u32,
    document_sha256: &str,
    index: usize,
    run: Vec<PositionedGlyph>,
    fonts: &HashMap<Vec<u8>, Rc<BuiltFont>>,
    spacing: &HashMap<SpacingKey, GlyphSpacing>,
) -> PdfTextIsland {
    let items = build_run(&run, spacing);
    let text: String = items.iter().map(|item| item.text.as_str()).collect();
    let mut gaps: Vec<PdfTextGap> = Vec::new();
    let mut char_index = 0usize;
    for item in &items {
        if item.glyph.is_none() {
            gaps.push(PdfTextGap {
                char_index,
                width_pt: item.beyond_tc,
            });
        }
        char_index += item.text.chars().count();
    }
    let quads: Vec<[f64; 8]> = run.iter().map(|g| g.quad).collect();
    let first = &run[0];
    let last = &run[run.len() - 1];
    let baseline = [first.origin.0, first.origin.1, last.origin.0, last.origin.1];

    let spans = build_spans(&run);
    let island_digest = compute_island_digest(
        &spans,
        &text,
        &first.font_id,
        &first.text_matrix,
        &first.ctm,
        &first.paint,
        &quads,
    );

    let appearance = PdfTextAppearance {
        font_id: first.font_id.clone(),
        family: first.font_id.clone(),
        size_pt: first.font_size,
        color: first
            .paint
            .fill_color
            .map(|[r, g, b, a]| PdfColor { r, g, b, alpha: a })
            .unwrap_or(PdfColor {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                alpha: 1.0,
            }),
    };

    let edit_blocker = island_edit_blocker(&run, &spans, &items, fonts, spacing);
    // The composer removes the old glyphs from one content stream per edit and refuses an island
    // whose spans live in several, and refuses glyphs shown by `'` or `"` (a `TJ` number cannot carry
    // their line move): a catalog-font substitution is only promised when neither applies. The
    // second test reads the predicate the composer's refusal reads.
    let one_stream = spans.iter().all(|span| {
        span.stream_ref == spans[0].stream_ref && span.contents_index == spans[0].contents_index
    });
    let shown_by_line_move = run.iter().any(|glyph| {
        spacing
            .get(&glyph_spacing_key(&glyph.source))
            .is_some_and(|glyph_spacing| glyph_spacing.line_move)
    });
    let substitution_editable = one_stream && !shown_by_line_move;
    let first_spacing = spacing.get(&glyph_spacing_key(&first.source)).cloned();
    let layout = first_spacing.map(|glyph_spacing| IslandLayout {
        axis: glyph_axis(first),
        placement: first.text_matrix.then(first.ctm),
        font_size: first.font_size,
        char_spacing: glyph_spacing.char_spacing,
        word_spacing: glyph_spacing.word_spacing,
        horizontal_scale: glyph_spacing.horizontal_scale,
    });

    PdfTextIsland {
        id: format!("island-{page}-{index}"),
        text,
        quads,
        baseline,
        appearance,
        locator: PdfSourceLocator {
            document_sha256: document_sha256.to_string(),
            page,
            spans,
            island_digest,
        },
        editable: edit_blocker.is_none(),
        rejection: edit_blocker.map(|_| PdfEditError::UnsupportedEncoding),
        edit_blocker,
        substitution_editable,
        layout,
        gaps,
        run: items,
    }
}
