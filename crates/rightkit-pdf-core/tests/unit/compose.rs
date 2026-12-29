use super::*;
use lopdf::{dictionary, Object as LObject};

use crate::model::{GlyphId, PdfColor, PdfEditCommand, PdfOcrBackgroundProof, PdfPageGraph};

// -----------------------------------------------------------------------------------
// Fixture builders — shared with the rest of the crate via `crate::test_fixtures`.
// -----------------------------------------------------------------------------------

use crate::test_fixtures::{build_one_page_pdf as build_pdf, pdf_bytes as doc_bytes};

/// [`super::decode_stream_content`] with a fresh page budget, for reading results back.
fn decode_stream_content(doc: &Document, id: ObjectId) -> Result<Content, PdfEditError> {
    super::decode_stream_content(doc, id, &mut ContentBudget::new())
}

fn locate_island(
    doc: &Document,
    sha: &str,
    page: u32,
    text: &str,
) -> crate::model::PdfTextIsland {
    let graph = walk_page_graph(doc, sha, page).expect("inspect fixture page");
    graph
        .islands
        .into_iter()
        .find(|isl| isl.text == text)
        .unwrap_or_else(|| panic!("no island with text {text:?}"))
}

struct FailingFontResolver;
impl PdfFontResolver for FailingFontResolver {
    fn resolve(&self, _id: &str) -> Result<ResolvedPdfFont, PdfEditError> {
        Err(PdfEditError::UnsupportedEncoding)
    }
    fn glyphs_for_text(
        &self,
        _font: &ResolvedPdfFont,
        _text: &str,
    ) -> Result<Vec<GlyphId>, PdfEditError> {
        Err(PdfEditError::UnsupportedEncoding)
    }
}

fn installable_font() -> Vec<u8> {
    // fsType 0 = installable; the shared builder carries the proven sfnt layout.
    crate::test_fixtures::build_test_ttf(
        0,
        &[('A', 1), ('B', 2), ('C', 3), ('H', 4), ('i', 5)],
        600,
    )
}

struct TestFontResolver {
    id: &'static str,
    bytes: Vec<u8>,
}

impl PdfFontResolver for TestFontResolver {
    fn resolve(&self, id: &str) -> Result<ResolvedPdfFont, PdfEditError> {
        if id != self.id {
            return Err(PdfEditError::UnsupportedEncoding);
        }
        Ok(ResolvedPdfFont {
            id: self.id.to_string(),
            family: "Test Font".to_string(),
            bytes: std::sync::Arc::from(self.bytes.clone()),
            face_index: 0,
            embeddable: true,
            subsettable: true,
        })
    }

    fn glyphs_for_text(
        &self,
        font: &ResolvedPdfFont,
        text: &str,
    ) -> Result<Vec<GlyphId>, PdfEditError> {
        // The mock shares `font.rs`'s real mapping so tests exercise the same
        // MissingGlyph/UnsupportedEncoding behavior the production resolver has.
        crate::font::glyph_ids_for_text(&font.bytes, font.face_index, text)
    }
}

fn appearance(font_id: &str, size_pt: f64) -> PdfTextAppearance {
    PdfTextAppearance {
        font_id: font_id.to_string(),
        family: font_id.to_string(),
        size_pt,
        color: PdfColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            alpha: 1.0,
        },
    }
}

/// The resolver every successful-embed test uses: catalog id `"test-font"` backed by the
/// installable five-glyph fixture font.
fn test_resolver() -> TestFontResolver {
    TestFontResolver {
        id: "test-font",
        bytes: installable_font(),
    }
}

/// A `ReplaceSourceText` command whose `before` mirrors `island` exactly (its text and
/// appearance — what a real edit session captures) and whose `after` carries the new
/// text/appearance. Mutate `island.locator` in place before calling to model a stale or
/// tampered locator.
fn replace_cmd(
    id: &str,
    island: &crate::model::PdfTextIsland,
    after_text: &str,
    after_appearance: PdfTextAppearance,
    available_bounds: PdfRect,
) -> PdfEditCommand {
    PdfEditCommand::ReplaceSourceText {
        id: id.to_string(),
        locator: island.locator.clone(),
        before: PdfTextEditState {
            text: island.text.clone(),
            appearance: island.appearance.clone(),
        },
        after: PdfTextEditState {
            text: after_text.to_string(),
            appearance: after_appearance,
        },
        available_bounds,
    }
}

/// Reopen a composed candidate's bytes and re-walk `page`'s island graph — the shared tail of
/// every compose-then-verify test. Also returns the reopened `Document` for tests that inspect
/// raw page objects (annotations, appended content streams).
fn reinspect(candidate: &ComposedCandidate, page: u32) -> (Document, PdfPageGraph) {
    let out = Document::load_mem(&candidate.bytes).expect("reopen candidate");
    let graph =
        walk_page_graph(&out, &document_sha256(&candidate.bytes), page).expect("reinspect");
    (out, graph)
}

// -----------------------------------------------------------------------------------
// §9.1 Exact operand patch
// -----------------------------------------------------------------------------------

#[test]
fn exact_operand_patch_replaces_single_tj_text_in_place() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hello");

    let command = replace_cmd(
        "edit-1",
        &island,
        "Howdy",
        island.appearance.clone(),
        PdfRect {
            x: 72.0,
            y: 695.0,
            width: 400.0,
            height: 20.0,
        },
    );

    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("exact patch composes");
    assert_eq!(candidate.affected_pages, vec![1]);

    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "Howdy"));
    assert!(!graph.islands.iter().any(|isl| isl.text == "Hello"));
}

#[test]
fn exact_operand_patch_rejects_overflow_before_mutating() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hi) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hi");

    // Tiny available rect: the long replacement cannot fit.
    let command = replace_cmd(
        "edit-overflow",
        &island,
        "This replacement text is far too long",
        island.appearance.clone(),
        PdfRect {
            x: 72.0,
            y: 695.0,
            width: 10.0,
            height: 10.0,
        },
    );

    let err = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("overflow must reject");
    assert!(matches!(err, PdfEditError::TextOverflow));
}

// -----------------------------------------------------------------------------------
// compose_candidate_on_base — composing on top of pdf.js's annotation incremental update
// -----------------------------------------------------------------------------------

#[test]
fn compose_candidate_on_base_preserves_annotations_while_editing_text() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hello");

    // Simulate pdf.js's `saveDocument()` incremental update landing on the frontend: same
    // document, but with a FreeText annotation now present on page 1's /Annots. This is the
    // `base` prepare_pdf_save composes on top of; `sha`/`island.locator` are still captured
    // against the original, unannotated `source` bytes, exactly as the real edit session does.
    let mut annotated = doc.clone();
    let page_id = *annotated.get_pages().get(&1).expect("page 1 exists");
    let annot_id = annotated.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "FreeText",
        "Rect" => LObject::Array(vec![
            LObject::Real(10.0),
            LObject::Real(10.0),
            LObject::Real(100.0),
            LObject::Real(30.0),
        ]),
        "Contents" => LObject::String(b"note".to_vec(), lopdf::StringFormat::Literal),
    });
    if let Ok(LObject::Dictionary(page_dict)) = annotated.get_object_mut(page_id) {
        page_dict.set("Annots", LObject::Array(vec![LObject::Reference(annot_id)]));
    }
    let base = doc_bytes(&annotated);

    let command = replace_cmd(
        "edit-1",
        &island,
        "Howdy",
        island.appearance.clone(),
        PdfRect {
            x: 72.0,
            y: 695.0,
            width: 400.0,
            height: 20.0,
        },
    );

    let candidate = compose_candidate_on_base(&sha, &base, &[command], &FailingFontResolver)
        .expect("compose on annotated base");

    let (out, graph) = reinspect(&candidate, 1);
    let out_page_id = *out.get_pages().get(&1).expect("page 1 exists in candidate");
    let out_page_dict = out
        .get_object(out_page_id)
        .expect("page object")
        .as_dict()
        .expect("page dict");
    assert!(
        out_page_dict.has(b"Annots"),
        "FreeText annotation must survive text composition"
    );

    assert!(graph.islands.iter().any(|isl| isl.text == "Howdy"));
    assert!(!graph.islands.iter().any(|isl| isl.text == "Hello"));
}

#[test]
fn compose_candidate_on_base_with_no_commands_returns_base_verbatim() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let base = doc_bytes(&doc);
    let sha = document_sha256(&base);
    let candidate = compose_candidate_on_base(&sha, &base, &[], &FailingFontResolver)
        .expect("empty commands compose trivially");
    assert_eq!(candidate.bytes, base);
    assert!(candidate.affected_pages.is_empty());
}

// -----------------------------------------------------------------------------------
// Stale source / digest mismatch
// -----------------------------------------------------------------------------------

#[test]
fn stale_document_sha256_is_rejected() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let mut island = locate_island(&doc, &sha, 1, "Hello");
    island.locator.document_sha256 =
        "0000000000000000000000000000000000000000000000000000000000000000".to_string();

    let command = replace_cmd(
        "edit-stale",
        &island,
        "Howdy",
        island.appearance.clone(),
        PdfRect {
            x: 72.0,
            y: 695.0,
            width: 400.0,
            height: 20.0,
        },
    );

    let err = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("stale source must reject");
    assert!(matches!(err, PdfEditError::StaleSource));
}

#[test]
fn tampered_island_digest_with_valid_document_sha_is_source_digest_mismatch() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let mut island = locate_island(&doc, &sha, 1, "Hello");

    // `document_sha256` still matches (nothing about the document actually changed), but the
    // specific island_digest given doesn't correspond to any island the fresh walk produces —
    // models "same visible text but changed operand digest" (§14.1).
    island.locator.island_digest = format!("{}-tampered", island.locator.island_digest);

    let command = replace_cmd(
        "edit-tampered",
        &island,
        "Howdy",
        island.appearance.clone(),
        PdfRect {
            x: 72.0,
            y: 695.0,
            width: 400.0,
            height: 20.0,
        },
    );

    let err = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("tampered digest must reject");
    assert!(matches!(err, PdfEditError::SourceDigestMismatch));
}

// -----------------------------------------------------------------------------------
// §9.2 Local text-object rewrite (split runs / changed appearance)
// -----------------------------------------------------------------------------------

#[test]
fn local_rewrite_replaces_adjacent_tj_operators_via_embedded_font_round_trip() {
    // Standard-14 metrics place the second run after the first; Td 0 0 would overlap it.
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (CAR YOU) Tj 55 0 Td ( LIST.) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "CAR YOU LIST.");
    // This fixture's grouping produces >1 span (two Tj operators), so exact-patch's
    // `one_operand` gate cannot apply regardless of appearance — always local rewrite.
    assert!(island.locator.spans.len() > 1);

    let resolver = test_resolver();
    let command = replace_cmd(
        "edit-split",
        &island,
        "Hi",
        appearance("test-font", 20.0),
        PdfRect {
            x: 72.0,
            y: 690.0,
            width: 400.0,
            height: 40.0,
        },
    );

    let candidate =
        compose_candidate(&source, &[command], &resolver).expect("local rewrite composes");
    let (_, graph) = reinspect(&candidate, 1);

    // The old run's text is gone (bytes blanked in place) and the new run round-trips through
    // the freshly embedded Type0/CIDFontType2/ToUnicode subset exactly as "Hi".
    assert!(!graph.islands.iter().any(|isl| isl.text == "CAR YOU LIST."));
    assert!(graph
        .islands
        .iter()
        .any(|isl| isl.text == "Hi" && isl.editable));
}

#[test]
fn local_rewrite_used_when_appearance_changes_even_for_single_span() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hello");
    assert_eq!(island.locator.spans.len(), 1);

    let resolver = test_resolver();
    // Different font_id/size than `before` — same_font_encoding is false, so this must
    // route to LocalTextObjectRewrite despite a single-span locator.
    let command = replace_cmd(
        "edit-appearance",
        &island,
        "Hi",
        appearance("test-font", 24.0),
        PdfRect {
            x: 72.0,
            y: 690.0,
            width: 400.0,
            height: 40.0,
        },
    );

    let candidate =
        compose_candidate(&source, &[command], &resolver).expect("compose succeeds");
    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));
}

// -----------------------------------------------------------------------------------
// §9.3 Add Text
// -----------------------------------------------------------------------------------

#[test]
fn add_text_appends_isolated_stream_without_touching_existing_content() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let source = doc_bytes(&doc);

    let resolver = test_resolver();
    let command = PdfEditCommand::AddText {
        id: "add-1".to_string(),
        page: 1,
        anchor: PdfPoint { x: 100.0, y: 100.0 },
        text: "Hi".to_string(),
        appearance: appearance("test-font", 18.0),
    };

    let candidate =
        compose_candidate(&source, &[command], &resolver).expect("add text composes");
    assert_eq!(candidate.affected_pages, vec![1]);

    let (_, graph) = reinspect(&candidate, 1);

    assert!(graph.islands.iter().any(|isl| isl.text == "Existing"));
    assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));
}

#[test]
fn add_text_on_a_page_without_contents_writes_the_text() {
    let mut doc = build_pdf(b"");
    let page_id = *doc.get_pages().get(&1).expect("page 1 exists");
    if let Ok(Object::Dictionary(dict)) = doc.get_object_mut(page_id) {
        dict.remove(b"Contents");
    }
    let source = doc_bytes(&doc);

    let resolver = test_resolver();
    let command = PdfEditCommand::AddText {
        id: "add-blank".to_string(),
        page: 1,
        anchor: PdfPoint { x: 100.0, y: 100.0 },
        text: "Hi".to_string(),
        appearance: appearance("test-font", 18.0),
    };

    let candidate = compose_candidate(&source, &[command], &resolver)
        .expect("add text on a blank page composes");
    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));
}

#[test]
fn add_text_with_an_anchor_outside_f32_range_is_refused() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let source = doc_bytes(&doc);
    let resolver = test_resolver();
    let command = PdfEditCommand::AddText {
        id: "add-huge".to_string(),
        page: 1,
        anchor: PdfPoint { x: 1e39, y: 100.0 },
        text: "Hi".to_string(),
        appearance: appearance("test-font", 18.0),
    };

    let err = compose_candidate(&source, &[command], &resolver)
        .expect_err("an anchor that is infinite as f32 must refuse");
    assert!(matches!(err, PdfEditError::MalformedContent), "{err:?}");
}

#[test]
fn add_text_missing_glyph_rejects_before_any_mutation() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let source = doc_bytes(&doc);
    // `installable_font` only maps A, B, C, H, i.
    let resolver = test_resolver();
    let command = PdfEditCommand::AddText {
        id: "add-missing".to_string(),
        page: 1,
        anchor: PdfPoint { x: 100.0, y: 100.0 },
        text: "Zzz".to_string(),
        appearance: appearance("test-font", 18.0),
    };

    let err = compose_candidate(&source, &[command], &resolver)
        .expect_err("missing glyph must reject");
    assert!(matches!(err, PdfEditError::MissingGlyph));
}

#[test]
fn add_text_unknown_font_id_rejects_with_unsupported_encoding() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let source = doc_bytes(&doc);
    let command = PdfEditCommand::AddText {
        id: "add-unknown-font".to_string(),
        page: 1,
        anchor: PdfPoint { x: 100.0, y: 100.0 },
        text: "Hi".to_string(),
        appearance: appearance("does-not-exist", 18.0),
    };

    let err = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("unknown font id must reject");
    assert!(matches!(err, PdfEditError::UnsupportedEncoding));
}

fn ocr_command(id: &str, line_id: &str, text: &str, rect: PdfRect) -> PdfEditCommand {
    PdfEditCommand::CorrectOcrLine {
        id: id.to_string(),
        page: 1,
        line_id: line_id.to_string(),
        rect,
        text: text.to_string(),
        appearance: appearance("test-font", 18.0),
        cover_color: PdfColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            alpha: 1.0,
        },
        background_proof: PdfOcrBackgroundProof::NearUniform,
    }
}

#[test]
fn correct_ocr_text_appends_cover_and_type0_text_stream() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let source = doc_bytes(&doc);
    let resolver = test_resolver();
    let command = ocr_command(
        "ocr-1",
        "line-1",
        "Hi",
        PdfRect {
            x: 100.0,
            y: 100.0,
            width: 100.0,
            height: 30.0,
        },
    );
    let candidate = compose_candidate(&source, &[command], &resolver).expect("compose OCR");
    let (out, graph) = reinspect(&candidate, 1);
    let page_id = out.get_pages()[&1];
    let page = out
        .get_object(page_id)
        .expect("page")
        .as_dict()
        .expect("dict");
    let contents = page
        .get(b"Contents")
        .expect("contents")
        .as_array()
        .expect("array");
    let stream_id = contents
        .last()
        .expect("new stream")
        .as_reference()
        .expect("ref");
    let stream = out
        .get_object(stream_id)
        .expect("stream")
        .as_stream()
        .expect("stream");
    let content = Content::decode(&stream.decompressed_content().expect("decode stream"))
        .expect("content operations");
    let operators: Vec<&str> = content
        .operations
        .iter()
        .map(|operation| operation.operator.as_str())
        .collect();
    assert_eq!(&operators[..5], &["q", "rg", "re", "f", "Q"]);
    assert!(operators.windows(2).any(|window| window == ["BT", "Tf"]));

    assert!(graph.islands.iter().any(|island| island.text == "Hi"));
}

#[test]
fn correct_ocr_text_duplicate_line_id_last_wins() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let source = doc_bytes(&doc);
    let resolver = test_resolver();
    let rect = PdfRect {
        x: 100.0,
        y: 100.0,
        width: 100.0,
        height: 30.0,
    };
    let commands = vec![
        ocr_command("ocr-old", "line-1", "Hi", rect),
        ocr_command("ocr-new", "line-1", "Hi", rect),
    ];
    let candidate = compose_candidate(&source, &commands, &resolver).expect("compose OCR");
    let (_, graph) = reinspect(&candidate, 1);
    assert_eq!(
        graph
            .islands
            .iter()
            .filter(|island| island.text == "Hi")
            .count(),
        1
    );
}

#[test]
fn correct_ocr_text_rejects_rotation_and_out_of_bounds_rect() {
    let mut rotated = build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
    let page_id = rotated.get_pages()[&1];
    rotated
        .get_object_mut(page_id)
        .expect("page")
        .as_dict_mut()
        .expect("dict")
        .set("Rotate", 90);
    let rotated_source = doc_bytes(&rotated);
    let resolver = test_resolver();
    let rect = PdfRect {
        x: 100.0,
        y: 100.0,
        width: 100.0,
        height: 30.0,
    };
    assert!(matches!(
        compose_candidate(
            &rotated_source,
            &[ocr_command("r", "line", "Hi", rect)],
            &resolver
        ),
        Err(PdfEditError::UnsupportedTransform)
    ));

    let source = doc_bytes(&build_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET"));
    let bad_rect = PdfRect {
        x: 600.0,
        y: 100.0,
        width: 100.0,
        height: 30.0,
    };
    assert!(matches!(
        compose_candidate(
            &source,
            &[ocr_command("b", "line", "Hi", bad_rect)],
            &resolver
        ),
        Err(PdfEditError::TextOverflow)
    ));
}

#[test]
fn empty_command_list_returns_source_bytes_unchanged() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let source = doc_bytes(&doc);
    let candidate = compose_candidate(&source, &[], &FailingFontResolver)
        .expect("empty batch always succeeds");
    assert_eq!(candidate.bytes, source);
    assert!(candidate.affected_pages.is_empty());
}
// -----------------------------------------------------------------------------------
// Honest editability, typed missing glyphs, exact overflow, multi-span and CID writes
// -----------------------------------------------------------------------------------

use crate::test_fixtures::{
    custom_page_pdf, differences_encoding, helvetica_font, identity_h_font, subset_type1_font,
};

/// Axis-aligned bounds of an island's glyph quads: exactly what a UI derives for "the
/// island's own box".
fn island_box(island: &crate::model::PdfTextIsland) -> PdfRect {
    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;
    for quad in &island.quads {
        for corner in 0..4 {
            min_x = min_x.min(quad[corner * 2]);
            max_x = max_x.max(quad[corner * 2]);
            min_y = min_y.min(quad[corner * 2 + 1]);
            max_y = max_y.max(quad[corner * 2 + 1]);
        }
    }
    PdfRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

const PAGE_WIDE: PdfRect = PdfRect {
    x: 0.0,
    y: 0.0,
    width: 612.0,
    height: 792.0,
};

#[test]
fn same_glyph_swap_fits_the_islands_own_box() {
    // Ledger #93: "Page 1: external link below" -> "Page 1: xternale link below" (same length,
    // same glyph multiset) was `text_overflow` in the island's own box and fine page-wide,
    // because the old fit check guessed half an em per character (27 x 12 = 324 pt) against a
    // box that is 286.8 pt of real Helvetica advances.
    let source = include_bytes!("../fixtures/proof-text-50page.pdf");
    let doc = Document::load_mem(source).expect("fixture");
    let sha = document_sha256(source);
    let island = locate_island(&doc, &sha, 1, "Page 1: external link below");
    assert!(island.editable, "{:?}", island.edit_blocker);
    let own = island_box(&island);
    assert!((own.width - 286.8).abs() < 0.01, "{}", own.width);

    for (label, bounds) in [("own box", own), ("page wide", PAGE_WIDE)] {
        let command = replace_cmd(
            "swap",
            &island,
            "Page 1: xternale link below",
            island.appearance.clone(),
            bounds,
        );
        let candidate = compose_candidate(source, &[command], &FailingFontResolver)
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        let (_, graph) = reinspect(&candidate, 1);
        assert!(
            graph
                .islands
                .iter()
                .any(|isl| isl.text == "Page 1: xternale link below"),
            "{label}"
        );
    }

    // The check is still real: one point narrower than the true width overflows.
    let narrow = PdfRect {
        width: own.width - 1.0,
        ..own
    };
    let command = replace_cmd(
        "swap",
        &island,
        "Page 1: xternale link below",
        island.appearance.clone(),
        narrow,
    );
    assert!(matches!(
        compose_candidate(source, &[command], &FailingFontResolver),
        Err(PdfEditError::TextOverflow)
    ));
}

#[test]
fn narrower_replacement_never_overflows_its_own_box_under_character_and_word_spacing() {
    let doc = build_pdf(b"BT /F1 12 Tf 1 Tc 3 Tw 72 700 Td (a b c) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "a b c");
    let own = island_box(&island);
    // Same widths in a different order: the spacing terms must match the walker's exactly.
    let command = replace_cmd("order", &island, "c b a", island.appearance.clone(), own);
    compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("same advance fits its own box");
}

fn subset_with_differences(first_widths: &[i64]) -> Document {
    let encoding = differences_encoding(
        None,
        true,
        vec![
            LObject::Integer(65),
            LObject::Name(b"A".to_vec()),
            LObject::Name(b"B".to_vec()),
        ],
    );
    custom_page_pdf(
        |d| {
            vec![(
                "F1",
                subset_type1_font(d, 65, first_widths, Some(encoding), None),
            )]
        },
        &[b"BT /F1 12 Tf 72 700 Td (AB) Tj ET"],
        false,
    )
}

#[test]
fn missing_glyph_error_names_every_character_the_subset_lacks() {
    let doc = subset_with_differences(&[500, 600, 700]);
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "AB");
    assert!(island.editable);

    let command = replace_cmd(
        "miss",
        &island,
        "ABC!C",
        island.appearance.clone(),
        PAGE_WIDE,
    );
    let error = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("missing glyphs are refused");
    assert_eq!(error.missing_chars(), Some(&['C', '!'][..]));
    assert_eq!(error.code(), "missing_glyph");
    assert!(error.to_string().contains("'C', '!'"), "{error}");
}

#[test]
fn graph_editable_and_compose_agree_for_every_island() {
    // F1: Helvetica (re-encodable). F2: an embedded symbolic subset with a built-in encoding
    // (never re-encodable). Replacing an island with its own text, same appearance, in its own
    // box must succeed exactly when the graph says `editable`.
    let doc = custom_page_pdf(
        |d| {
            vec![
                ("F1", helvetica_font(d)),
                ("F2", subset_type1_font(d, 65, &[500, 600], None, None)),
            ]
        },
        &[b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET BT /F2 12 Tf 72 600 Td (AB) Tj ET"],
        false,
    );
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let graph = walk_page_graph(&doc, &sha, 1).expect("graph");
    assert_eq!(graph.islands.len(), 2);
    for island in &graph.islands {
        let command = replace_cmd(
            "same",
            island,
            &island.text,
            island.appearance.clone(),
            island_box(island),
        );
        let outcome = compose_candidate(&source, &[command], &FailingFontResolver);
        if island.editable {
            assert!(outcome.is_ok(), "{}: {:?}", island.text, outcome.err());
        } else {
            assert!(
                matches!(outcome, Err(PdfEditError::UnsupportedEncoding)),
                "{}",
                island.text
            );
        }
    }
    assert_eq!(
        graph.islands.iter().filter(|i| i.editable).count(),
        1,
        "exactly the Helvetica island is editable"
    );
}

#[test]
fn kerned_tj_replacement_writes_one_run_into_the_first_span() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td [(Hel) -20 (lo)] TJ ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hello");
    assert_eq!(island.locator.spans.len(), 2);

    let command = replace_cmd(
        "kern",
        &island,
        "Help!",
        island.appearance.clone(),
        PAGE_WIDE,
    );
    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("multi-operand island composes in place");
    let (out, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "Help!"));
    assert!(!graph.islands.iter().any(|isl| isl.text.contains("lo")));

    // The numeric adjustment survives; the second string is blanked, not removed.
    let page_id = out.get_pages()[&1];
    let stream_id = content_stream_ids(
        &out,
        out.get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Contents")
            .expect("contents"),
    )
    .expect("ids")[0];
    let content = decode_stream_content(&out, stream_id).expect("content");
    let tj = content
        .operations
        .iter()
        .find(|op| op.operator == "TJ")
        .expect("TJ kept");
    let Some(Object::Array(items)) = tj.operands.first() else {
        panic!("TJ array");
    };
    // Only the changed tail is rewritten; "Hel" and the kern in front of it are untouched.
    assert!(matches!(&items[0], Object::String(b, _) if b == b"Hel"));
    assert!(matches!(&items[1], Object::Integer(-20)));
    assert!(matches!(&items[2], Object::String(b, _) if b == b"p!"));
}

#[test]
fn adjacent_tj_operators_replace_in_place_when_the_font_can_encode() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj (World) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "HelloWorld");
    assert_eq!(island.locator.spans.len(), 2);
    let command = replace_cmd(
        "two-tj",
        &island,
        "Hi there",
        island.appearance.clone(),
        PAGE_WIDE,
    );
    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("two Tj operators compose in place");
    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "Hi there"));
    assert!(!graph.islands.iter().any(|isl| isl.text.contains("World")));
}

#[test]
fn identity_h_island_is_rewritten_with_two_byte_codes_and_refuses_unknown_characters() {
    let doc = custom_page_pdf(
        |d| {
            vec![(
                "F1",
                identity_h_font(
                    d,
                    &[(1, 600), (2, 300), (3, 500)],
                    &[(1, 'H'), (2, 'i'), (3, '!')],
                ),
            )]
        },
        &[b"BT /F1 12 Tf 72 700 Td <00010002> Tj ET"],
        false,
    );
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hi");
    assert!(island.editable);

    let command = replace_cmd("cid", &island, "i!H", island.appearance.clone(), PAGE_WIDE);
    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("CID island composes in place");
    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "i!H"));

    let command = replace_cmd(
        "cid-miss",
        &island,
        "Hx",
        island.appearance.clone(),
        PAGE_WIDE,
    );
    let error = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("unknown character refused");
    assert_eq!(error.missing_chars(), Some(&['x'][..]));
}

#[test]
fn add_text_on_an_indirect_array_contents_page_keeps_the_stream_list_flat() {
    let doc = custom_page_pdf(
        |d| vec![("F1", helvetica_font(d))],
        &[b"BT /F1 12 Tf 72 700 Td ", b"(Existing) Tj ET"],
        true,
    );
    let source = doc_bytes(&doc);
    let command = PdfEditCommand::AddText {
        id: "add".to_string(),
        page: 1,
        anchor: PdfPoint { x: 100.0, y: 100.0 },
        text: "Hi".to_string(),
        appearance: appearance("test-font", 18.0),
    };
    let candidate =
        compose_candidate(&source, &[command], &test_resolver()).expect("add text composes");
    let (out, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|isl| isl.text == "Existing"));
    assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));

    let page_id = out.get_pages()[&1];
    let contents = out
        .get_object(page_id)
        .expect("page")
        .as_dict()
        .expect("dict")
        .get(b"Contents")
        .expect("contents")
        .as_array()
        .expect("a direct array now");
    // q wrapper, the two original streams, Q wrapper, the added stream.
    assert_eq!(contents.len(), 5);
    for item in contents {
        let id = item.as_reference().expect("reference");
        out.get_object(id)
            .expect("object")
            .as_stream()
            .expect("every entry is a stream, never the old array object");
    }
}

#[test]
fn unparseable_stream_tail_is_refused_rather_than_truncated_on_write() {
    // The lenient parser stops at the unterminated string and would drop it on rewrite.
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET (unterminated");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hello");
    let command = replace_cmd(
        "tail",
        &island,
        "Howdy",
        island.appearance.clone(),
        PAGE_WIDE,
    );
    assert!(matches!(
        compose_candidate(&source, &[command], &FailingFontResolver),
        Err(PdfEditError::MalformedContent)
    ));
}
// -----------------------------------------------------------------------------------
// TJ-positioned word gaps: synthesised spaces, byte-for-byte preservation, pen positions
// -----------------------------------------------------------------------------------

use crate::test_fixtures::tex_style_pdf;

const KERNED: &[u8] = b"BT /F1 10 Tf 72 700 Td [(hello) -333 (big) -333 (world)] TJ ET";

fn lefts(island: &crate::model::PdfTextIsland) -> Vec<f64> {
    island.quads.iter().map(|q| q[0]).collect()
}

/// The first `TJ` array of the first content stream, as strings (`"<n>"` for numbers).
fn tj_shape(candidate: &ComposedCandidate) -> Vec<String> {
    let (out, _) = reinspect(candidate, 1);
    let page_id = out.get_pages()[&1];
    let ids = content_stream_ids(
        &out,
        out.get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Contents")
            .expect("contents"),
    )
    .expect("ids");
    let content = decode_stream_content(&out, ids[0]).expect("content");
    let tj = content
        .operations
        .iter()
        .find(|op| op.operator == "TJ")
        .expect("TJ");
    let Some(Object::Array(items)) = tj.operands.first() else {
        panic!("TJ array");
    };
    items
        .iter()
        .map(|item| match item {
            Object::String(bytes, _) => String::from_utf8_lossy(bytes).into_owned(),
            Object::Integer(n) => format!("<{n}>"),
            Object::Real(n) => format!("<{n}>"),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn edit_text(
    doc: &Document,
    island: &crate::model::PdfTextIsland,
    after: &str,
) -> Result<ComposedCandidate, PdfEditError> {
    let command = replace_cmd(
        "gap",
        island,
        after,
        island.appearance.clone(),
        island_box_wide(island),
    );
    compose_candidate(&doc_bytes(doc), &[command], &FailingFontResolver)
}

/// The island's own box widened to the page, as the app does when the line has room.
fn island_box_wide(island: &crate::model::PdfTextIsland) -> PdfRect {
    let own = island_box(island);
    PdfRect {
        width: PAGE_WIDE.width - own.x,
        ..own
    }
}

#[test]
fn tj_word_gaps_become_spaces_in_island_text_with_recorded_widths() {
    let doc = tex_style_pdf(false, KERNED);
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello big world");
    assert!(island.editable, "{:?}", island.edit_blocker);
    assert_eq!(island.quads.len(), 13, "gaps are not glyphs");
    let gaps: Vec<(usize, f64)> = island
        .gaps
        .iter()
        .map(|g| (g.char_index, g.width_pt))
        .collect();
    assert_eq!(gaps.len(), 2);
    assert_eq!((gaps[0].0, gaps[1].0), (5, 9));
    assert!(
        (gaps[0].1 - 3.33).abs() < 0.01 && (gaps[1].1 - 3.33).abs() < 0.01,
        "{gaps:?}"
    );
    let json = serde_json::to_value(&island).expect("serializes");
    assert_eq!(json["gaps"][0]["charIndex"], 5);
}

#[test]
fn small_kerns_letter_spacing_and_real_spaces_do_not_become_gaps() {
    let doc = build_pdf(b"BT /F1 12 Tf 3 Tc 72 700 Td [(h) (e) (l) (l) (o)] TJ ET");
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello");
    assert!(island.gaps.is_empty());

    let doc = tex_style_pdf(true, b"BT /F1 10 Tf 72 700 Td [(hello ) -333 (big)] TJ ET");
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello big");
    assert!(
        island.gaps.is_empty(),
        "a real space already marks the word break"
    );
}

#[test]
fn word_rotation_keeps_every_gap_and_every_glyph_position() {
    for space_glyph in [false, true] {
        let doc = tex_style_pdf(space_glyph, KERNED);
        let sha = document_sha256(&doc_bytes(&doc));
        let island = locate_island(&doc, &sha, 1, "hello big world");
        let candidate = edit_text(&doc, &island, "hello big orldw").expect("composes");
        let (_, graph) = reinspect(&candidate, 1);
        let after = graph
            .islands
            .iter()
            .find(|i| i.text == "hello big orldw")
            .expect("island text equals the request, spaces included");
        assert_eq!(after.gaps.len(), 2);
        let (before_x, after_x) = (lefts(&island), lefts(after));
        assert_eq!(before_x.len(), after_x.len());
        for (b, a) in before_x.iter().zip(&after_x) {
            assert!((b - a).abs() < 0.01, "glyph moved: {b} -> {a}");
        }
        // The untouched words and both adjustments are byte for byte what they were.
        assert_eq!(
            tj_shape(&candidate),
            ["hello", "<-333>", "big", "<-333>", "orldw"]
        );
    }
}

#[test]
fn inserting_a_word_regenerates_a_gap_of_the_original_width() {
    let doc = tex_style_pdf(false, KERNED);
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello big world");
    let candidate = edit_text(&doc, &island, "hello a big world").expect("composes");
    assert_eq!(
        tj_shape(&candidate),
        ["hello", "<-333>", "a", "<-333>", "big", "<-333>", "world"]
    );
    let (_, graph) = reinspect(&candidate, 1);
    let after = graph
        .islands
        .iter()
        .find(|i| i.text == "hello a big world")
        .expect("exact text");
    let (b, a) = (lefts(&island), lefts(after));
    for i in 0..5 {
        assert!((b[i] - a[i]).abs() < 0.01, "hello moved");
    }
    // "big" and "world" move by exactly the inserted word plus one regenerated gap.
    let shift = 500.0 / 1000.0 * 10.0 + 3.33;
    for i in 5..13 {
        assert!((a[i + 1] - b[i] - shift).abs() < 0.01, "glyph {i}");
    }
}

#[test]
fn removing_a_word_drops_its_gap_instead_of_leaving_two() {
    let doc = tex_style_pdf(false, KERNED);
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello big world");
    let candidate = edit_text(&doc, &island, "hello world").expect("composes");
    assert_eq!(
        tj_shape(&candidate),
        ["hello", "<-333>", "", "<0>", "world"]
    );
    let (_, graph) = reinspect(&candidate, 1);
    let after = graph
        .islands
        .iter()
        .find(|i| i.text == "hello world")
        .expect("exact text");
    let (b, a) = (lefts(&island), lefts(after));
    let shift = 3.0 * 5.0 + 3.33;
    for i in 0..5 {
        assert!((b[i] - a[i]).abs() < 0.01, "hello moved");
    }
    for i in 8..13 {
        assert!((b[i] - a[i - 3] - shift).abs() < 0.01, "world glyph {i}");
    }
}

#[test]
fn a_real_space_glyph_is_used_when_the_font_has_one() {
    let doc = tex_style_pdf(true, b"BT /F1 10 Tf 72 700 Td [(hello) -333 (big)] TJ ET");
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello big");
    let candidate = edit_text(&doc, &island, "hello a big").expect("composes");
    assert_eq!(tj_shape(&candidate), ["hello", "<-333>", "a big"]);
    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|i| i.text == "hello a big"));
}

#[test]
fn a_new_space_with_no_glyph_and_no_reference_gap_is_refused_not_dropped() {
    let doc = tex_style_pdf(false, b"BT /F1 10 Tf 72 700 Td (hello) Tj ET");
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello");
    let error = edit_text(&doc, &island, "hello a").expect_err("refused");
    assert_eq!(error.missing_chars(), Some(&[' '][..]));
}

#[test]
fn a_gap_made_by_a_position_move_is_a_positioned_run_and_not_editable() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj 35 0 Td (World) Tj ET");
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "Hello World");
    assert_eq!(island.gaps.len(), 1);
    assert!(!island.editable);
    assert_eq!(
        island.edit_blocker,
        Some(crate::model::PdfEditBlocker::PositionedTextRun)
    );
    let error = edit_text(&doc, &island, "Hallo World").expect_err("refused");
    assert!(
        matches!(error, PdfEditError::UnsupportedEncoding),
        "{error}"
    );
}
#[test]
fn a_positioning_operator_between_two_show_operators_makes_the_run_positioned() {
    // "Hel" is 18 pt wide, so the Td lands "lo" flush against it: no gap, but a seam. Merging
    // both strings into one would move whatever the second operator positioned.
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hel) Tj 18 0 Td (lo) Tj ET");
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "Hello");
    assert!(!island.editable);
    assert_eq!(
        island.edit_blocker,
        Some(crate::model::PdfEditBlocker::PositionedTextRun)
    );
}

#[test]
fn same_length_edit_overwrites_glyphs_in_place_and_keeps_inner_kerns() {
    let doc = tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(h) 40 (e) 40 (llo) -333 (big)] TJ ET",
    );
    let sha = document_sha256(&doc_bytes(&doc));
    let island = locate_island(&doc, &sha, 1, "hello big");
    let candidate = edit_text(&doc, &island, "elloh big").expect("composes");
    assert_eq!(
        tj_shape(&candidate),
        ["e", "<40>", "l", "<40>", "loh", "<-333>", "big"]
    );
    let (_, graph) = reinspect(&candidate, 1);
    let after = graph
        .islands
        .iter()
        .find(|i| i.text == "elloh big")
        .expect("gap survives: exact text");
    for (b, a) in lefts(&island).iter().zip(lefts(after)) {
        assert!((b - a).abs() < 0.01);
    }
}

// -----------------------------------------------------------------------------------
// Astra read of 0.2.1, 2026-10-11: findings 2, 4, 5, 6, 7, 8 (composition side)
// -----------------------------------------------------------------------------------

#[test]
fn a_gap_inside_a_quote_operator_is_refused_as_unsupported_not_a_missing_space() {
    let mut content = Content {
        operations: vec![Operation {
            operator: "'".to_string(),
            operands: vec![Object::String(b"abc".to_vec(), StringFormat::Literal)],
        }],
    };
    let slot = GlyphSourceAddress {
        stream_ref: (1, 0),
        contents_index: 0,
        operator_index: 0,
        operand_index: 0,
        glyph_start: 0,
        glyph_end: 3,
    };
    let result = write_pieces(
        &mut content,
        &slot,
        (0, 3),
        &[b"abc".to_vec(), b"de".to_vec()],
        &[-100.0],
    );
    let error = result.expect_err("a quote operator cannot take a gap");
    assert!(
        matches!(error, PdfEditError::UnsupportedEncoding),
        "{error:?}"
    );
    assert!(error.missing_chars().is_none());
}

fn rect(width: f64) -> PdfRect {
    PdfRect {
        x: 72.0,
        y: 0.0,
        width,
        height: 800.0,
    }
}

/// The island whose text is `text` in the candidate's page 1, with its box width.
fn island_after(
    candidate: &ComposedCandidate,
    text: &str,
) -> (crate::model::PdfTextIsland, f64) {
    let (_, graph) = reinspect(candidate, 1);
    let island = graph
        .islands
        .into_iter()
        .find(|i| i.text == text)
        .unwrap_or_else(|| panic!("no island {text:?} in the candidate"));
    let width = island_box(&island).width;
    (island, width)
}

#[test]
fn finding2_array_cmap_edit_writes_the_codes_the_reader_sees() {
    // Codes 1,2,3 are A, Z, B. Only codes that decode to the requested letters may be written.
    let doc = custom_page_pdf(
        |d| {
            vec![(
                "F1",
                crate::test_fixtures::identity_h_font_with_cmap(
                    d,
                    &[(1, 500), (2, 500), (3, 500)],
                    crate::test_fixtures::raw_to_unicode_cmap(
                        "1 beginbfrange\n<0001> <0003> [<0041> <005A> <0042>]\nendbfrange",
                    ),
                ),
            )]
        },
        &[b"BT /F1 12 Tf 72 700 Td <000100020003> Tj ET"],
        false,
    );
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "AZB");

    // The old reader read ABC, so "ACB" was writable and landed on A, B, Z.
    let command = replace_cmd("c", &island, "ACB", island.appearance.clone(), PAGE_WIDE);
    let error = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect_err("C has no code in this font");
    assert_eq!(error.missing_chars(), Some(&['C'][..]));

    let command = replace_cmd("c", &island, "BZA", island.appearance.clone(), PAGE_WIDE);
    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("letters the font has");
    let (_, graph) = reinspect(&candidate, 1);
    assert!(graph.islands.iter().any(|i| i.text == "BZA"));
}

#[test]
fn finding4_flattened_edit_leaves_no_internal_kerns_and_fits_what_it_wrote() {
    // Replacing the kerned word "hello" with "aa" used to leave -100 -100 behind between the
    // blanked strings: the fit predicted 28.33 pt, the page drew 30.33 pt.
    let doc = tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(h) -100 (e) -100 (llo) -333 (big)] TJ ET",
    );
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "hello big");
    // 5 glyphs x 5 pt + 2 pt of kern + 3.33 pt gap + 3 x 5 pt.
    assert!((island_box(&island).width - 45.33).abs() < 0.01);

    let command = replace_cmd(
        "flat",
        &island,
        "aa big",
        island.appearance.clone(),
        rect(28.33),
    );
    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("fits the width it predicted");
    let (written, width) = island_after(&candidate, "aa big");
    assert!(
        (width - 28.33).abs() < 0.01,
        "predicted 28.33 pt, page draws {width} pt"
    );
    assert_eq!(written.gaps.len(), 1);
    // Every number between the old glyphs is zero; the gap before "big" is untouched.
    let shape = tj_shape(&candidate);
    assert!(shape.contains(&"<-333>".to_string()), "{shape:?}");
    assert!(!shape.contains(&"<-100>".to_string()), "{shape:?}");
}

#[test]
fn finding4_flatten_across_two_operators_zeroes_the_kerns_between_them() {
    let doc = tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(he) -100 (l)] TJ [(lo) -333 (big)] TJ ET",
    );
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "hello big");
    let command = replace_cmd(
        "flat2",
        &island,
        "aa big",
        island.appearance.clone(),
        rect(28.33),
    );
    let candidate =
        compose_candidate(&source, &[command], &FailingFontResolver).expect("composes");
    let (_, width) = island_after(&candidate, "aa big");
    assert!((width - 28.33).abs() < 0.01, "{width}");
}

#[test]
fn finding5_same_length_edit_that_adds_a_space_accounts_for_word_spacing() {
    // 10 Tw: the new space (2.5 pt wide) advances the pen 12.5 pt, so "a b" is 22.5 pt wide,
    // not the 12.5 pt the glyph-width difference alone predicts.
    let doc = tex_style_pdf(true, b"BT /F1 10 Tf 10 Tw 72 700 Td (axb) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "axb");
    let own = island_box(&island);
    assert!((own.width - 15.0).abs() < 0.01);

    let command = replace_cmd("tw", &island, "a b", island.appearance.clone(), own);
    assert!(matches!(
        compose_candidate(&source, &[command], &FailingFontResolver),
        Err(PdfEditError::TextOverflow)
    ));

    let command = replace_cmd("tw", &island, "a b", island.appearance.clone(), rect(22.5));
    let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
        .expect("fits when given the width it needs");
    let (_, width) = island_after(&candidate, "a b");
    assert!((width - 22.5).abs() < 0.01, "{width}");
}

#[test]
fn finding5_removing_a_space_shrinks_by_word_spacing_too() {
    let doc = tex_style_pdf(true, b"BT /F1 10 Tf 10 Tw 72 700 Td (a b) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "a b");
    assert!((island_box(&island).width - 22.5).abs() < 0.01);
    let command = replace_cmd("tw", &island, "axb", island.appearance.clone(), rect(15.0));
    let candidate =
        compose_candidate(&source, &[command], &FailingFontResolver).expect("narrower fits");
    let (_, width) = island_after(&candidate, "axb");
    assert!((width - 15.0).abs() < 0.01, "{width}");
}

#[test]
fn finding6_editing_one_page_leaves_a_page_that_shares_its_stream_alone() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = helvetica_font(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let shared = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET".to_vec(),
    ));
    let mut page_ids = Vec::new();
    for _ in 0..2 {
        page_ids.push(doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => shared,
            "Resources" => resources,
            "MediaBox" => Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(612),
                Object::Integer(792),
            ]),
        }));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => page_ids.iter().map(|id| Object::Reference(*id)).collect::<Vec<_>>(),
            "Count" => 2,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);

    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "Hello");
    let command = replace_cmd("p1", &island, "Howdy", island.appearance.clone(), PAGE_WIDE);
    let candidate =
        compose_candidate(&source, &[command], &FailingFontResolver).expect("composes");
    // Truthful: only page 1's content changed; page 2 got its own byte-identical copy.
    assert_eq!(candidate.affected_pages, vec![1]);

    let (_, page1) = reinspect(&candidate, 1);
    let (_, page2) = reinspect(&candidate, 2);
    assert!(page1.islands.iter().any(|i| i.text == "Howdy"));
    assert!(!page1.islands.iter().any(|i| i.text == "Hello"));
    assert!(
        page2.islands.iter().any(|i| i.text == "Hello"),
        "page 2 must still read Hello: {:?}",
        page2.islands.iter().map(|i| &i.text).collect::<Vec<_>>()
    );
    assert!(!page2.islands.iter().any(|i| i.text == "Howdy"));

    // A second command aimed at the other page, captured against the same pristine source,
    // is refused as stale (its stream was copied) rather than applied to the wrong page.
    let island2 = {
        let graph = walk_page_graph(&doc, &sha, 2).expect("page 2");
        graph.islands.into_iter().next().expect("island")
    };
    let c1 = replace_cmd("p1", &island, "Howdy", island.appearance.clone(), PAGE_WIDE);
    let c2 = replace_cmd("p2", &island2, "Hi", island2.appearance.clone(), PAGE_WIDE);
    let outcome = compose_candidate(&source, &[c1, c2], &FailingFontResolver);
    assert!(
        matches!(outcome, Err(PdfEditError::SourceDigestMismatch)),
        "{:?}",
        outcome.map(|c| c.affected_pages)
    );
}

#[test]
fn finding7_non_editable_island_with_unchanged_appearance_is_refused_by_the_composer() {
    // A Td between the strings makes this a positioned run. A *working* resolver for the
    // island's own font id is provided, so the refusal can only come from the blocker.
    let doc = build_pdf(b"BT /F1 10 Tf 72 700 Td (A) Tj 6.67 0 Td (B) Tj ET");
    let source = doc_bytes(&doc);
    let sha = document_sha256(&source);
    let island = locate_island(&doc, &sha, 1, "AB");
    assert!(!island.editable);
    assert_eq!(
        island.edit_blocker,
        Some(crate::model::PdfEditBlocker::PositionedTextRun)
    );
    let resolver = TestFontResolver {
        id: "F1",
        bytes: installable_font(),
    };
    // The resolver really would have produced a candidate for this text and appearance.
    assert!(resolver.resolve("F1").is_ok());
    assert!(resolver
        .glyphs_for_text(&resolver.resolve("F1").unwrap(), "AC")
        .is_ok());

    let command = replace_cmd("ac", &island, "AC", island.appearance.clone(), PAGE_WIDE);
    let outcome = compose_candidate(&source, &[command], &resolver);
    assert!(
        matches!(outcome, Err(PdfEditError::UnsupportedEncoding)),
        "{:?}",
        outcome.map(|c| c.bytes.len())
    );
}

#[test]
fn finding7_every_blocker_is_refused_before_strategy_selection() {
    // F1 Helvetica; F2 an embedded symbolic subset; mixed sizes; cross-stream split.
    let doc = custom_page_pdf(
        |d| {
            vec![
                ("F1", helvetica_font(d)),
                ("F2", subset_type1_font(d, 65, &[500, 600], None, None)),
            ]
        },
        &[
            b"BT /F2 12 Tf 72 600 Td (AB) Tj ET BT /F1 12 Tf 72 500 Td (Hel) Tj ET \
              BT /F1 12 Tf 72 400 Td (Big) Tj /F1 20 Tf (Bad) Tj ET",
            ],
            false,
        );
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let graph = walk_page_graph(&doc, &sha, 1).expect("graph");
        let resolver = TestFontResolver {
            id: "F1",
            bytes: installable_font(),
        };
        let mut refused = 0;
        for island in graph.islands.iter().filter(|i| !i.editable) {
            let command = replace_cmd(
                "same",
                island,
                &island.text,
                island.appearance.clone(),
                PAGE_WIDE,
            );
            assert!(
                matches!(
                    compose_candidate(&source, &[command], &resolver),
                    Err(PdfEditError::UnsupportedEncoding)
                ),
                "{:?} ({:?})",
                island.text,
                island.edit_blocker
            );
            refused += 1;
        }
        assert!(refused >= 2, "fixture must contain non-editable islands");
    }

    #[test]
    fn finding7_a_changed_appearance_still_redraws_a_non_editable_island() {
        // The explicit substitution request is unchanged (see also the split-run test above).
        let doc = build_pdf(b"BT /F1 10 Tf 72 700 Td (A) Tj 6.67 0 Td (B) Tj ET");
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "AB");
        assert!(!island.editable && island.substitution_editable);
        let command = replace_cmd(
            "sub",
            &island,
            "Hi",
            appearance("test-font", 12.0),
            PdfRect {
                x: 72.0,
                y: 690.0,
                width: 200.0,
                height: 30.0,
            },
        );
        compose_candidate(&source, &[command], &test_resolver()).expect("substitution composes");
    }

    #[test]
    fn finding8_repeated_spaces_in_a_space_less_font_are_refused_not_returned() {
        let doc = tex_style_pdf(false, b"BT /F1 10 Tf 72 700 Td [(hello) -333 (big)] TJ ET");
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "hello big");
        for after in ["hello  big", "hello big ", " hello big"] {
            let outcome = edit_text(&doc, &island, after);
            let error = outcome.expect_err(after);
            assert_eq!(error.missing_chars(), Some(&[' '][..]), "{after:?}");
        }
        // One space is still fine.
        edit_text(&doc, &island, "hello bog").expect("unchanged spacing");
    }

    #[test]
    fn composed_text_always_reads_back_as_requested_or_is_refused() {
        // The backstop behind 4, 5 and 8: verify_written rejects a write whose read-back differs.
        let doc = tex_style_pdf(true, b"BT /F1 10 Tf 72 700 Td (ab) Tj ET");
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "ab");
        // A document that does not contain the wanted text fails the check.
        let outcome = verify_written(&doc, 1, &island, "zz", PAGE_WIDE);
        assert!(matches!(outcome, Err(PdfEditError::VerificationFailed)));
        verify_written(&doc, 1, &island, "ab", PAGE_WIDE).expect("matches what is there");
    }
    // -----------------------------------------------------------------------------------
    // Second Astra read, 2026-10-11: findings 2, 4 and 7 (composition side)
    // -----------------------------------------------------------------------------------

    use crate::test_fixtures::{code_32_letter_font, code_5_space_font, inherited_resources_pdf};

    fn add_hi(id: &str) -> PdfEditCommand {
        PdfEditCommand::AddText {
            id: id.to_string(),
            page: 1,
            anchor: PdfPoint { x: 100.0, y: 100.0 },
            text: "Hi".to_string(),
            appearance: appearance("test-font", 18.0),
        }
    }

    /// The operations of the last content stream of `page` (the one `AddText` appends).
    fn appended_operations(doc: &Document, page: u32) -> Vec<Operation> {
        let page_id = doc.get_pages()[&page];
        let contents = doc
            .get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Contents")
            .expect("contents");
        let ids = content_stream_ids(doc, contents).expect("ids");
        decode_stream_content(doc, *ids.last().expect("a stream"))
            .expect("content")
            .operations
    }

    #[test]
    fn finding2_adding_a_font_to_a_page_that_inherits_its_resources_keeps_what_it_inherited() {
        // /Resources (F1 and Im1) live on the /Pages node only. The old composer gave the page a
        // /Resources holding just the new font, so F1 and Im1 stopped resolving.
        let doc = inherited_resources_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET /Im1 Do");
        let source = doc_bytes(&doc);
        let candidate = compose_candidate(&source, &[add_hi("a")], &test_resolver())
            .expect("add text composes");
        let (out, graph) = reinspect(&candidate, 1);

        let existing = graph
            .islands
            .iter()
            .find(|island| island.text == "Existing")
            .expect("the inherited font still decodes the existing line");
        assert!(existing.editable, "{:?}", existing.edit_blocker);
        assert!(graph.islands.iter().any(|island| island.text == "Hi"));

        let fingerprint = inspect::resource_fingerprint(&out).expect("fingerprint");
        let names: Vec<String> = fingerprint[&1]
            .keys()
            .map(|(category, name)| {
                format!(
                    "{}/{}",
                    String::from_utf8_lossy(category),
                    String::from_utf8_lossy(name)
                )
            })
            .collect();
        assert_eq!(names, ["Font/F1", "Font/VREdit1", "XObject/Im1"]);

        // The ancestor's own resources are untouched: a sibling page would still see only F1.
        let page_id = out.get_pages()[&1];
        let parent = out
            .get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Parent")
            .expect("parent")
            .as_reference()
            .expect("reference");
        let inherited_fonts = out
            .get_object(parent)
            .expect("pages")
            .as_dict()
            .expect("dict")
            .get(b"Resources")
            .expect("resources")
            .as_dict()
            .expect("dict")
            .get(b"Font")
            .expect("fonts")
            .as_dict()
            .expect("dict");
        assert_eq!(inherited_fonts.len(), 1);
        assert!(inherited_fonts.has(b"F1"));
    }

    #[test]
    fn finding2_a_second_added_text_extends_the_page_local_copy() {
        let doc = inherited_resources_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
        let source = doc_bytes(&doc);
        let candidate = compose_candidate(&source, &[add_hi("a"), add_hi("b")], &test_resolver())
            .expect("two adds compose");
        let (out, graph) = reinspect(&candidate, 1);
        assert!(graph.islands.iter().any(|island| island.text == "Existing"));
        let fingerprint = inspect::resource_fingerprint(&out).expect("fingerprint");
        let fonts: Vec<&[u8]> = fingerprint[&1]
            .keys()
            .filter(|(category, _)| category.as_slice() == b"Font")
            .map(|(_, name)| name.as_slice())
            .collect();
        assert_eq!(fonts, [&b"F1"[..], &b"VREdit1"[..], &b"VREdit2"[..]]);
    }

    #[test]
    fn finding2_an_unresolvable_resource_chain_is_refused_not_overwritten() {
        // /Pages -> page -> /Pages: the inherited /Resources cannot be found, so nothing may be
        // written over whatever they hold.
        let mut doc = inherited_resources_pdf(b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
        let page_id = doc.get_pages()[&1];
        let pages_id = doc
            .get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Parent")
            .expect("parent")
            .as_reference()
            .expect("reference");
        if let Ok(Object::Dictionary(pages)) = doc.get_object_mut(pages_id) {
            pages.remove(b"Resources");
            pages.set("Parent", Object::Reference(page_id));
        }
        let outcome = compose_candidate(&doc_bytes(&doc), &[add_hi("a")], &test_resolver());
        assert!(
            matches!(outcome, Err(PdfEditError::MalformedContent)),
            "{:?}",
            outcome.map(|c| c.bytes.len())
        );
    }

    #[test]
    fn finding7_added_text_does_not_inherit_the_pages_trailing_text_state() {
        // The page's last text object leaves invisible (3 Tr), spaced, narrowed and raised text
        // state behind; the appended stream used to inherit all of it.
        let doc = build_pdf(b"BT /F1 10 Tf 3 Tr 5 Tc 7 Tw 50 Tz 4 Ts (hidden) Tj ET");
        let source = doc_bytes(&doc);
        let candidate = compose_candidate(&source, &[add_hi("a")], &test_resolver())
            .expect("add text composes");
        let (out, graph) = reinspect(&candidate, 1);

        // What the walker measures for the added line: no extra spacing, full width, no rise.
        let added = graph
            .islands
            .iter()
            .find(|island| island.text == "Hi")
            .expect("added island");
        let layout = added.layout.expect("layout");
        assert_eq!(
            (
                layout.char_spacing,
                layout.word_spacing,
                layout.horizontal_scale
            ),
            (0.0, 0.0, 1.0)
        );
        assert!(
            (added.quads[0][1] - (100.0 - 0.25 * 18.0)).abs() < 1e-9,
            "no inherited text rise: {}",
            added.quads[0][1]
        );

        // What the page will draw: every parameter set explicitly inside an isolating q/Q.
        let ops = appended_operations(&out, 1);
        let names: Vec<&str> = ops.iter().map(|op| op.operator.as_str()).collect();
        assert_eq!(
            names,
            ["q", "BT", "Tf", "Tr", "Tc", "Tw", "Tz", "Ts", "rg", "Tm", "Tj", "ET", "Q"]
        );
        let operand = |name: &str| {
            ops.iter()
                .find(|op| op.operator == name)
                .map(|op| op.operands.clone())
        };
        assert_eq!(operand("Tr"), Some(vec![Object::Integer(0)]));
        assert_eq!(operand("Tc"), Some(vec![Object::Integer(0)]));
        assert_eq!(operand("Tw"), Some(vec![Object::Integer(0)]));
        assert_eq!(operand("Tz"), Some(vec![Object::Integer(100)]));
        assert_eq!(operand("Ts"), Some(vec![Object::Integer(0)]));
    }

    #[test]
    fn finding7_the_ocr_correction_text_block_resets_the_same_state() {
        let doc = build_pdf(b"BT /F1 10 Tf 3 Tr 5 Tc (hidden) Tj ET");
        let source = doc_bytes(&doc);
        let command = ocr_command(
            "ocr",
            "line-1",
            "Hi",
            PdfRect {
                x: 100.0,
                y: 100.0,
                width: 100.0,
                height: 30.0,
            },
        );
        let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
        let (out, _) = reinspect(&candidate, 1);
        let ops = appended_operations(&out, 1);
        let names: Vec<&str> = ops.iter().map(|op| op.operator.as_str()).collect();
        assert_eq!(
            names,
            [
                "q", "rg", "re", "f", "Q", // cover
                "q", "BT", "Tf", "Tr", "Tc", "Tw", "Tz", "Ts", "rg", "Tm", "Tj", "ET", "Q"
            ]
        );
    }

    // -----------------------------------------------------------------------------------
    // Third Astra read, 2026-10-11: findings 4 and 5
    // -----------------------------------------------------------------------------------

    /// Walks every `/Contents` stream of `page` in order and returns the nesting depth reached
    /// just before the last stream, the lowest depth seen, and how many streams the page has.
    fn nesting_before_last_stream(doc: &Document, page: u32) -> (i64, i64, usize) {
        let page_id = doc.get_pages()[&page];
        let contents = doc
            .get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Contents")
            .expect("contents");
        let ids = content_stream_ids(doc, contents).expect("ids");
        let (mut depth, mut lowest) = (0_i64, 0_i64);
        for id in &ids[..ids.len() - 1] {
            for op in decode_stream_content(doc, *id).expect("content").operations {
                match op.operator.as_str() {
                    "q" => depth += 1,
                    "Q" => {
                        depth -= 1;
                        lowest = lowest.min(depth);
                    }
                    _ => {}
                }
            }
        }
        (depth, lowest, ids.len())
    }

    #[test]
    fn finding4_added_text_runs_outside_the_original_graphics_state() {
        // A leftover clip, a transparency ExtGState, unclosed `q`s and stray `Q`s: each leaks into
        // a stream appended after it, and a clip cannot be undone from inside the new block.
        let cases: [(&str, &[u8]); 5] = [
            (
                "clip",
                b"0 0 1 1 re W n BT /F1 12 Tf 72 700 Td (Existing) Tj ET",
            ),
            ("alpha", b"/GS0 gs BT /F1 12 Tf 72 700 Td (Existing) Tj ET"),
            (
                "open q",
                b"q q 0 0 1 1 re W n BT /F1 12 Tf 72 700 Td (Existing) Tj ET",
            ),
            ("stray Q", b"Q Q BT /F1 12 Tf 72 700 Td (Existing) Tj ET"),
            (
                "balanced",
                b"q 2 0 0 2 0 0 cm BT /F1 12 Tf 36 350 Td (Existing) Tj ET Q",
            ),
        ];
        for (label, content) in cases {
            let doc = build_pdf(content);
            let source = doc_bytes(&doc);
            let candidate = compose_candidate(&source, &[add_hi("a")], &test_resolver())
                .unwrap_or_else(|e| panic!("{label}: {e:?}"));
            let (out, graph) = reinspect(&candidate, 1);
            assert!(
                graph.islands.iter().any(|island| island.text == "Hi"),
                "{label}"
            );
            let (depth, lowest, streams) = nesting_before_last_stream(&out, 1);
            assert_eq!(depth, 0, "{label}: the added stream starts at depth zero");
            assert_eq!(lowest, 0, "{label}: the wrapper is never popped early");
            assert_eq!(streams, 4, "{label}: q wrapper, original, Q wrapper, added");
            // The added block itself is unchanged.
            let names: Vec<String> = appended_operations(&out, 1)
                .iter()
                .map(|op| op.operator.clone())
                .collect();
            assert_eq!(
                names,
                ["q", "BT", "Tf", "Tr", "Tc", "Tw", "Tz", "Ts", "rg", "Tm", "Tj", "ET", "Q"],
                "{label}"
            );
        }
    }

    #[test]
    fn finding4_the_original_content_stream_is_not_modified() {
        let doc = build_pdf(b"0 0 1 1 re W n BT /F1 12 Tf 72 700 Td (Existing) Tj ET");
        let page_id = doc.get_pages()[&1];
        let original_ids = content_stream_ids(
            &doc,
            doc.get_object(page_id)
                .expect("page")
                .as_dict()
                .expect("dict")
                .get(b"Contents")
                .expect("contents"),
        )
        .expect("ids");
        let original = decode_stream_content(&doc, original_ids[0]).expect("content");
        let source = doc_bytes(&doc);
        let candidate =
            compose_candidate(&source, &[add_hi("a")], &test_resolver()).expect("composes");
        let (out, _) = reinspect(&candidate, 1);
        let kept = decode_stream_content(&out, original_ids[0]).expect("content");
        assert_eq!(
            kept.encode().expect("encode"),
            original.encode().expect("encode")
        );
    }

    #[test]
    fn finding4_a_replacement_in_a_new_font_is_isolated_from_the_streams_clip() {
        let doc = build_pdf(b"0 0 1 1 re W n BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "Hello");
        let command = replace_cmd(
            "new-font",
            &island,
            "Hi",
            appearance("test-font", 24.0),
            PdfRect {
                x: 72.0,
                y: 690.0,
                width: 400.0,
                height: 40.0,
            },
        );
        let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
        let (out, graph) = reinspect(&candidate, 1);
        assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));
        let (depth, lowest, _) = nesting_before_last_stream(&out, 1);
        assert_eq!((depth, lowest), (0, 0));
    }

    #[test]
    fn finding5_a_locator_missing_one_of_the_islands_spans_is_refused() {
        let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (AB) Tj (CD) Tj ET");
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "ABCD");
        assert_eq!(island.locator.spans.len(), 2);
        let bounds = PdfRect {
            x: 72.0,
            y: 690.0,
            width: 400.0,
            height: 40.0,
        };
        let changed_font = appearance("test-font", 24.0);

        // The island digest is retained; only the second span is removed.
        let mut partial = replace_cmd("partial", &island, "Hi", changed_font.clone(), bounds);
        if let PdfEditCommand::ReplaceSourceText { locator, .. } = &mut partial {
            locator.spans.truncate(1);
        }
        assert!(matches!(
            compose_candidate(&source, &[partial], &test_resolver()),
            Err(PdfEditError::SourceDigestMismatch)
        ));

        // The same holds for a reordered locator and for one with a repeated span.
        let mut reordered = replace_cmd("reordered", &island, "Hi", changed_font.clone(), bounds);
        if let PdfEditCommand::ReplaceSourceText { locator, .. } = &mut reordered {
            locator.spans.reverse();
        }
        assert!(matches!(
            compose_candidate(&source, &[reordered], &test_resolver()),
            Err(PdfEditError::SourceDigestMismatch)
        ));
        let mut repeated = replace_cmd("repeated", &island, "Hi", changed_font.clone(), bounds);
        if let PdfEditCommand::ReplaceSourceText { locator, .. } = &mut repeated {
            let first = locator.spans[0].clone();
            locator.spans = vec![first.clone(), first];
        }
        assert!(matches!(
            compose_candidate(&source, &[repeated], &test_resolver()),
            Err(PdfEditError::SourceDigestMismatch)
        ));

        // The complete locator still composes, and removes the whole island.
        let whole = replace_cmd("whole", &island, "Hi", changed_font, bounds);
        let candidate =
            compose_candidate(&source, &[whole], &test_resolver()).expect("complete locator");
        let (_, graph) = reinspect(&candidate, 1);
        assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));
        assert!(!graph
            .islands
            .iter()
            .any(|isl| isl.text.contains("AB") || isl.text.contains("CD")));
    }

    #[test]
    fn finding4_replacing_with_code_32_pays_the_word_spacing_the_page_will_draw() {
        // /Differences [32 /x 97 /a /b]: writing x writes byte 32, and byte 32 takes Tw.
        let doc = custom_page_pdf(
            |d| vec![("F1", code_32_letter_font(d))],
            &[b"BT /F1 10 Tf 10 Tw 72 700 Td (aab) Tj ET"],
            false,
        );
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "aab");
        assert!(island.editable, "{:?}", island.edit_blocker);
        let own = island_box(&island);
        assert!((own.width - 15.0).abs() < 0.01, "{}", own.width);

        // In its own 15 pt the edit would draw 5 + (5 + 10) + 5 = 25 pt: refused before writing.
        let command = replace_cmd("tw", &island, "axb", island.appearance.clone(), own);
        assert!(matches!(
            compose_candidate(&source, &[command], &FailingFontResolver),
            Err(PdfEditError::TextOverflow)
        ));

        // Given 25 pt it is written, and the page reads back exactly that wide.
        let command = replace_cmd("tw", &island, "axb", island.appearance.clone(), rect(25.0));
        let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
            .expect("fits the width it needs");
        let (written, width) = island_after(&candidate, "axb");
        assert!((width - 25.0).abs() < 0.01, "{width}");
        assert!(
            written.gaps.is_empty(),
            "the Tw jump is not read back as a gap"
        );
    }

    #[test]
    fn finding4_removing_code_32_gives_back_its_word_spacing() {
        let doc = custom_page_pdf(
            |d| vec![("F1", code_32_letter_font(d))],
            &[b"BT /F1 10 Tf 10 Tw 72 700 Td (a b) Tj ET"],
            false,
        );
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "axb");
        assert!((island_box(&island).width - 25.0).abs() < 0.01);
        let command = replace_cmd("tw", &island, "aab", island.appearance.clone(), rect(15.0));
        let candidate = compose_candidate(&source, &[command], &FailingFontResolver)
            .expect("15 pt is enough once the code-32 glyph is gone");
        let (_, width) = island_after(&candidate, "aab");
        assert!((width - 15.0).abs() < 0.01, "{width}");
    }

    #[test]
    fn finding4_a_space_through_another_code_is_not_charged_word_spacing_in_the_fit() {
        // The space is code 5, so Tw never applies to it: "a b" is 12.5 pt and "aab" is 15 pt.
        let doc = custom_page_pdf(
            |d| vec![("F1", code_5_space_font(d))],
            &[b"BT /F1 10 Tf 10 Tw 72 700 Td <610562> Tj ET"],
            false,
        );
        let source = doc_bytes(&doc);
        let sha = document_sha256(&source);
        let island = locate_island(&doc, &sha, 1, "a b");
        let own = island_box(&island);
        assert!((own.width - 12.5).abs() < 0.01, "{}", own.width);

        let command = replace_cmd("tw", &island, "aab", island.appearance.clone(), own);
        assert!(
            matches!(
                compose_candidate(&source, &[command], &FailingFontResolver),
                Err(PdfEditError::TextOverflow)
            ),
            "the letter is 2.5 pt wider than the space it replaces, with no Tw to give back"
        );
        let command = replace_cmd("tw", &island, "aab", island.appearance.clone(), rect(15.0));
        let candidate =
            compose_candidate(&source, &[command], &FailingFontResolver).expect("fits 15 pt");
        let (_, width) = island_after(&candidate, "aab");
        assert!((width - 15.0).abs() < 0.01, "{width}");
    }
    #[test]
    fn finding2_a_composed_add_text_passes_staging_against_its_inheriting_base() {
        // The save-side check agrees with the composer: Add Text keeps F1 and Im1 and adds a font.
        let source = doc_bytes(&inherited_resources_pdf(
            b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET /Im1 Do",
        ));
        let sha = document_sha256(&source);
        let command = add_hi("a");
        let candidate =
            compose_candidate(&source, std::slice::from_ref(&command), &test_resolver())
                .expect("composes");
        let store = crate::save::PdfSaveTokenStore::default();
        crate::save::stage_prepared_save_against_base(
            &store,
            crate::save::ComposedCandidate {
                source_path: "/doc.pdf",
                expected_source_sha256: &sha,
                actual_source_sha256: &sha,
                base_bytes: &source,
                candidate_bytes: candidate.bytes,
                affected_pages: candidate.affected_pages,
                expected_text: crate::save::expected_text_checks(std::slice::from_ref(&command)),
            },
        )
        .expect("an Add Text hides nothing the page resolved");
    }

    // -----------------------------------------------------------------------------------
    // Fourth Astra read, 2026-10-11: findings 9 and 12 (batches against one page)
    // -----------------------------------------------------------------------------------

    /// The islands of `bytes`' page 1, in reading order.
    fn page_islands(bytes: &[u8]) -> Vec<crate::model::PdfTextIsland> {
        let doc = Document::load_mem(bytes).expect("reopen");
        walk_page_graph(&doc, &document_sha256(bytes), 1)
            .expect("inspect")
            .islands
    }

    fn changed_font_cmd(
        id: &str,
        island: &crate::model::PdfTextIsland,
        text: &str,
        x: f64,
    ) -> PdfEditCommand {
        replace_cmd(
            id,
            island,
            text,
            appearance("test-font", 24.0),
            PdfRect {
                x,
                y: 650.0,
                width: 200.0,
                height: 40.0,
            },
        )
    }

    fn add_text_cmd(id: &str, text: &str) -> PdfEditCommand {
        PdfEditCommand::AddText {
            id: id.to_string(),
            page: 1,
            anchor: PdfPoint { x: 100.0, y: 100.0 },
            text: text.to_string(),
            appearance: appearance("test-font", 18.0),
        }
    }

    /// Three islands on one baseline, told apart by colour: `AB` black, `CD` red, `AB` blue.
    const THREE_COLOURS: &[u8] =
        b"BT /F1 12 Tf 72 700 Td (AB) Tj 1 0 0 rg (CD) Tj 0 0 1 rg (AB) Tj ET";

    #[test]
    fn finding9_a_changed_font_replacement_keeps_the_neighbouring_quads_bit_for_bit() {
        let source = doc_bytes(&build_pdf(THREE_COLOURS));
        let before = page_islands(&source);
        assert_eq!(
            before.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            ["AB", "CD", "AB"]
        );

        let command = changed_font_cmd("first", &before[0], "Hi", 72.0);
        let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
        let after = page_islands(&candidate.bytes);

        // Stream reference, contents index, operator, operand and glyph range of one span.
        type SpanPlace = ((u32, u16), u32, u32, u32, u32, u32);
        // The red island's quads and where its glyphs sit in the source.
        let red = |islands: &[crate::model::PdfTextIsland]| {
            islands
                .iter()
                .find(|i| i.text == "CD")
                .map(|i| {
                    let spans: Vec<SpanPlace> = i
                        .locator
                        .spans
                        .iter()
                        .map(|s| {
                            (
                                s.stream_ref,
                                s.contents_index,
                                s.operator_index,
                                s.operand_index,
                                s.glyph_start,
                                s.glyph_end,
                            )
                        })
                        .collect();
                    (i.quads.clone(), spans)
                })
                .expect("the red island survives")
        };
        let ((quads_before, spans_before), (quads_after, spans_after)) =
            (red(&before), red(&after));
        // What the replacement guarantees about the text after the edited run: its quads are the
        // same, bit for bit, not close. The old glyphs' advance was deleted with them, which slid
        // CD left by the width of AB.
        assert_eq!(quads_after, quads_before);
        // What it does not keep is the island digest. The digest binds every span's
        // `contents_index`, and the isolation wrapper puts one stream in front of the original, so
        // every island of the page is addressed one stream later (the same stream object, operator
        // and operand). A locator taken before the edit is stale by design; inspect the page again.
        let moved_one_stream: Vec<_> = spans_before
            .iter()
            .map(|&(stream, index, operator, operand, start, end)| {
                (stream, index + 1, operator, operand, start, end)
            })
            .collect();
        assert_eq!(spans_after, moved_one_stream);
        let blue = after
            .iter()
            .filter(|i| i.text == "AB")
            .map(|i| i.quads.clone())
            .collect::<Vec<_>>();
        assert_eq!(blue, [before[2].quads.clone()]);
        assert!(after.iter().any(|i| i.text == "Hi"));
        assert!(!after
            .iter()
            .any(|i| i.text == "AB" && i.quads == before[0].quads));
    }

    #[test]
    fn finding9_a_removed_string_inside_a_tj_keeps_the_pen_through_kerns_and_following_runs() {
        // CD's own island begins after a -300 kern; EF follows in another colour.
        let source = doc_bytes(&build_pdf(
            b"BT /F1 12 Tf 72 700 Td [(AB) -300 (CD)] TJ 1 0 0 rg (EF) Tj ET",
        ));
        let before = page_islands(&source);
        let first = before
            .iter()
            .find(|i| i.text.contains("AB"))
            .expect("first island");
        let command = changed_font_cmd("tj", first, "Hi", 72.0);
        let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
        let after = page_islands(&candidate.bytes);
        let ef = |islands: &[crate::model::PdfTextIsland]| {
            islands
                .iter()
                .find(|i| i.text == "EF")
                .map(|i| i.quads.clone())
                .expect("EF survives")
        };
        assert_eq!(ef(&before), ef(&after));
    }

    // A replacement is drawn on the source run's own baseline, so a replacement beside a neighbour
    // of the same colour is grouped with it by the walker ("Hi" and "CA" 3 pt apart read as
    // "HiCA"), as a reader of the page sees them. The finding12 tests are about the batch: every
    // command resolves and is applied, in whatever order, and the page reads right. They therefore
    // look at the glyphs' origins and at the page's text, not at how many islands the walker forms.

    /// Device-space origin of every shown glyph reading `glyph`, across all islands, in order.
    fn glyph_origins(islands: &[crate::model::PdfTextIsland], glyph: &str) -> Vec<(f64, f64)> {
        islands
            .iter()
            .flat_map(|island| island.run.iter())
            .filter(|item| item.glyph.is_some() && item.text == glyph)
            .filter_map(|item| item.placement)
            .map(|(matrix, _)| (matrix.e, matrix.f))
            .collect()
    }

    /// Whether some origin in `origins` is within 0.5 pt of the first two numbers of `at`.
    fn has_origin(origins: &[(f64, f64)], at: [f64; 4]) -> bool {
        origins
            .iter()
            .any(|origin| (origin.0 - at[0]).hypot(origin.1 - at[1]) <= 0.5)
    }

    /// The text of every island of the page, one string, with the walker's synthesised spaces and
    /// island boundaries left out.
    fn page_text(islands: &[crate::model::PdfTextIsland]) -> String {
        islands
            .iter()
            .flat_map(|island| island.text.chars())
            .filter(|c| *c != ' ')
            .collect()
    }

    #[test]
    fn finding12_add_text_and_two_replacements_on_one_page_all_resolve_in_one_batch() {
        let source = doc_bytes(&build_pdf(THREE_COLOURS));
        let before = page_islands(&source);
        // The add goes first: its isolation wrapper used to be installed on the spot, shifting every
        // original `contents_index` and with it every later island digest.
        let commands = [
            add_text_cmd("add", "HH"),
            changed_font_cmd("one", &before[0], "Hi", 72.0),
            changed_font_cmd("two", &before[2], "CA", 300.0),
        ];
        let candidate = compose_candidate(&source, &commands, &test_resolver())
            .expect("every command resolves");
        assert_eq!(candidate.affected_pages, [1]);
        let after = page_islands(&candidate.bytes);
        let texts: Vec<&str> = after.iter().map(|i| i.text.as_str()).collect();
        // The untouched and the added islands are islands of their own; the two replacements sit
        // on the page's baseline 3 pt apart in one colour and read as one island, "HiCA".
        for wanted in ["CD", "HH"] {
            assert!(texts.contains(&wanted), "{wanted}: {texts:?}");
        }
        let text = page_text(&after);
        assert!(
            text.contains("Hi") && text.contains("CA") && !text.contains("AB"),
            "{texts:?}"
        );
        // Each replacement is at the origin of the run it replaced (the H of "Hi", the C of "CA").
        assert!(has_origin(&glyph_origins(&after, "H"), before[0].baseline));
        assert!(has_origin(&glyph_origins(&after, "C"), before[2].baseline));
        assert!(has_origin(
            &glyph_origins(&after, "H"),
            [100.0, 100.0, 0.0, 0.0]
        ));

        // The untouched middle island did not move.
        let red = after.iter().find(|i| i.text == "CD").expect("CD");
        assert_eq!(red.quads, before[1].quads);

        // One wrapper pair around the original, then the three new streams in command order.
        let (out, _) = reinspect(&candidate, 1);
        let page_id = out.get_pages()[&1];
        let contents = out
            .get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Contents")
            .expect("contents");
        assert_eq!(content_stream_ids(&out, contents).expect("ids").len(), 6);
    }

    #[test]
    fn finding12_replacements_apply_back_to_front_whatever_order_they_are_given_in() {
        let source = doc_bytes(&build_pdf(THREE_COLOURS));
        let before = page_islands(&source);
        for order in [[0_usize, 2], [2, 0]] {
            let commands: Vec<PdfEditCommand> = order
                .iter()
                .map(|&i| changed_font_cmd(&format!("c{i}"), &before[i], "Hi", 72.0 + i as f64))
                .collect();
            let candidate = compose_candidate(&source, &commands, &test_resolver())
                .unwrap_or_else(|e| panic!("{order:?}: {e:?}"));
            let after = page_islands(&candidate.bytes);
            // Both commands were applied: two "Hi", no "AB" left, each at its run's own origin.
            // Whether they read as one island ("HiHi", applied 0 then 2) or two (2 then 0: the
            // second starts left of where the first ends) depends on the order of the appended
            // streams, which is the order of the commands, so the island count is not asserted.
            let text = page_text(&after);
            assert_eq!(text.matches("Hi").count(), 2, "{order:?}: {text}");
            assert!(!text.contains("AB"), "{order:?}: {text}");
            let origins = glyph_origins(&after, "H");
            assert_eq!(origins.len(), 2, "{order:?}");
            assert!(has_origin(&origins, before[0].baseline), "{order:?}");
            assert!(has_origin(&origins, before[2].baseline), "{order:?}");
            let red = after.iter().find(|i| i.text == "CD").expect("CD");
            assert_eq!(red.quads, before[1].quads, "{order:?}");
        }
    }

    #[test]
    fn finding12_two_islands_in_one_tj_array_both_resolve_when_the_first_is_split() {
        // A 24 pt gap is wider than 1.5 em: AB (item 0) and CD (item 2) are two islands of one TJ.
        // Splitting item 0 first would move CD to item 4 and break its locator.
        let source = doc_bytes(&build_pdf(
            b"BT /F1 12 Tf 72 700 Td [(AB) -2000 (CD)] TJ 1 0 0 rg (AB) Tj ET",
        ));
        let before = page_islands(&source);
        assert_eq!(
            before.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            ["AB", "CD", "AB"]
        );
        let commands = [
            changed_font_cmd("ab", &before[0], "Hi", 72.0),
            changed_font_cmd("cd", &before[1], "CA", 300.0),
        ];
        let candidate = compose_candidate(&source, &commands, &test_resolver())
            .expect("both islands of the array resolve");
        let after = page_islands(&candidate.bytes);
        let texts: Vec<&str> = after.iter().map(|i| i.text.as_str()).collect();
        // The replacements are on the baseline 11 pt apart in one colour: "Hi CA" is one island.
        // What matters is that both resolved and sit where their runs were.
        let text = page_text(&after);
        assert!(text.contains("Hi") && text.contains("CA"), "{texts:?}");
        assert!(has_origin(&glyph_origins(&after, "H"), before[0].baseline));
        assert!(has_origin(&glyph_origins(&after, "C"), before[1].baseline));
        // The run after the array kept its place through both removals.
        let tail = after
            .iter()
            .find(|i| i.text == "AB")
            .map(|i| i.quads.clone())
            .expect("the trailing AB");
        assert_eq!(tail, before[2].quads);
    }

    #[test]
    fn finding9_glyphs_shown_by_a_line_moving_operator_are_refused_not_left_with_the_pen_short() {
        let source = doc_bytes(&build_pdf(
            b"BT /F1 12 Tf 72 700 Td 14 TL (AB) ' 1 0 0 rg (CD) Tj ET",
        ));
        let before = page_islands(&source);
        let first = before.iter().find(|i| i.text == "AB").expect("AB");
        let command = changed_font_cmd("quote", first, "Hi", 72.0);
        assert!(matches!(
            compose_candidate(&source, &[command], &test_resolver()),
            Err(PdfEditError::UnsupportedEncoding)
        ));
    }

    #[test]
    fn finding16_inspection_advertises_a_substitution_exactly_when_composition_admits_it() {
        // The same two letters shown by each of the four show operators. The island may say
        // `substitution_editable` only where the composer will remove its glyphs, and the composer
        // must succeed exactly there: one predicate, read by both.
        let cases: [(&[u8], bool); 4] = [
            (b"BT /F1 12 Tf 72 700 Td (AB) Tj ET", true),
            (b"BT /F1 12 Tf 72 700 Td [(AB)] TJ ET", true),
            (b"BT /F1 12 Tf 72 700 Td 14 TL (AB) ' ET", false),
            (b"BT /F1 12 Tf 72 700 Td 14 TL 0 0 (AB) \" ET", false),
        ];
        for (content, advertised) in cases {
            let label = String::from_utf8_lossy(content).into_owned();
            let source = doc_bytes(&build_pdf(content));
            let before = page_islands(&source);
            let island = before
                .iter()
                .find(|i| i.text == "AB")
                .unwrap_or_else(|| panic!("{label}: no AB island"));
            assert_eq!(island.substitution_editable, advertised, "{label}");

            let command = changed_font_cmd("substitute", island, "Hi", 72.0);
            let composed = compose_candidate(&source, &[command], &test_resolver());
            assert_eq!(
                composed.is_ok(),
                advertised,
                "{label}: composition said {:?}",
                composed.as_ref().err()
            );
            if !advertised {
                assert!(
                    matches!(composed, Err(PdfEditError::UnsupportedEncoding)),
                    "{label}"
                );
            }
        }
    }

    #[test]
    fn finding12_an_island_listed_twice_in_a_batch_is_still_refused_the_second_time() {
        let source = doc_bytes(&build_pdf(THREE_COLOURS));
        let before = page_islands(&source);
        let commands = [
            changed_font_cmd("a", &before[0], "Hi", 72.0),
            changed_font_cmd("b", &before[0], "CA", 300.0),
        ];
        assert!(matches!(
            compose_candidate(&source, &commands, &test_resolver()),
            Err(PdfEditError::SourceDigestMismatch)
        ));
    }

    #[test]
    fn finding10_a_page_sharing_a_stream_with_many_pages_costs_one_copy() {
        // Four pages share one content stream; editing page 1 copies it once for the other three.
        let mut doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (AB) Tj ET");
        let page_id = doc.get_pages()[&1];
        let (contents, parent, resources) = {
            let page = doc
                .get_object(page_id)
                .expect("page")
                .as_dict()
                .expect("dict");
            (
                page.get(b"Contents").expect("contents").clone(),
                page.get(b"Parent").expect("parent").clone(),
                page.get(b"Resources").expect("resources").clone(),
            )
        };
        let Object::Reference(pages_id) = parent.clone() else {
            panic!("parent reference");
        };
        let mut kids = vec![Object::Reference(page_id)];
        for _ in 0..3 {
            let extra = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => parent.clone(),
                "Contents" => contents.clone(),
                "Resources" => resources.clone(),
                "MediaBox" => Object::Array(vec![
                    Object::Integer(0),
                    Object::Integer(0),
                    Object::Integer(612),
                    Object::Integer(792),
                ]),
            });
            kids.push(Object::Reference(extra));
        }
        if let Ok(Object::Dictionary(pages)) = doc.get_object_mut(pages_id) {
            pages.set("Kids", Object::Array(kids));
            pages.set("Count", 4);
        }
        let source = doc_bytes(&doc);
        let before = page_islands(&source);
        let before_objects = Document::load_mem(&source).expect("reopen").objects.len();
        let command = changed_font_cmd("shared", &before[0], "Hi", 72.0);
        let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
        let out = Document::load_mem(&candidate.bytes).expect("reopen candidate");
        let mut streams: std::collections::BTreeSet<ObjectId> = Default::default();
        for page in 2..=4 {
            let id = out.get_pages()[&page];
            let contents = out
                .get_object(id)
                .expect("page")
                .as_dict()
                .expect("dict")
                .get(b"Contents")
                .expect("contents");
            streams.extend(content_stream_ids(&out, contents).expect("ids"));
        }
        assert_eq!(streams.len(), 1, "the three other pages share one copy");
        assert!(out.objects.len() > before_objects);
    }

    #[test]
    fn finding10_unclosed_q_operators_are_refused_not_expanded_into_a_wrapper() {
        // The wrapper closes every `q` the original leaves open, one `Q` operation each; the count
        // comes from the document, so it is bounded before the wrapper is built.
        let content = format!(
            "{}BT /F1 12 Tf 72 700 Td (Existing) Tj ET",
            "q ".repeat(70_000)
        );
        let source = doc_bytes(&build_pdf(content.as_bytes()));
        assert!(matches!(
            compose_candidate(&source, &[add_hi("a")], &test_resolver()),
            Err(PdfEditError::MalformedContent)
        ));
    }

    // -----------------------------------------------------------------------------------
    // Corpus probe of 0.2.1, 2026-10-12: Add Text and changed-font replacement returned
    // `malformed_content` on irs-1040.pdf, irs-p17.pdf and irs-w9.pdf (0.2.0 composed them)
    // -----------------------------------------------------------------------------------

    /// The first page of those forms: `/Contents` is cut inside the operation `/Artifact
    /// <</MCID 0>> BDC`, between its operands. ISO 32000-1 7.8.2 lets a producer cut at any
    /// boundary between tokens, so the page is well formed, yet the middle stream alone ends in an
    /// operand with no operator.
    const CUT_INSIDE_AN_OPERATION: [&[u8]; 3] = [
        b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET ",
        b"q 1 0 0 1 0 0 cm Q /Artifact ",
        b"<< /MCID 0 >> BDC EMC ",
    ];

    fn page_cut_inside_an_operation() -> Document {
        // The fixture is what it claims: refused alone, well formed as the one stream it is.
        assert!(Content::decode_strict(CUT_INSIDE_AN_OPERATION[1]).is_err());
        assert!(Content::decode_strict(&CUT_INSIDE_AN_OPERATION.concat()).is_ok());
        custom_page_pdf(
            |d| vec![("F1", helvetica_font(d))],
            &CUT_INSIDE_AN_OPERATION,
            false,
        )
    }

    /// Page 1's `/Contents` streams, in order.
    fn page_one_streams(doc: &Document) -> Vec<ObjectId> {
        let page_id = doc.get_pages()[&1];
        let contents = doc
            .get_object(page_id)
            .expect("page")
            .as_dict()
            .expect("dict")
            .get(b"Contents")
            .expect("contents");
        content_stream_ids(doc, contents).expect("ids")
    }

    fn stream_bytes(doc: &Document, id: ObjectId) -> Vec<u8> {
        doc.get_object(id)
            .expect("object")
            .as_stream()
            .expect("a stream")
            .decompressed_content()
            .expect("decodes")
    }

    /// The nesting depth reached just before the last stream and the lowest depth seen, counted
    /// with the lenient parser (a stream here may end in operands, which the strict one refuses).
    fn nesting_before_the_last_stream_leniently(doc: &Document) -> (i64, i64) {
        let ids = page_one_streams(doc);
        let (mut depth, mut lowest) = (0_i64, 0_i64);
        for id in &ids[..ids.len() - 1] {
            let content = Content::decode(&stream_bytes(doc, *id)).expect("parses leniently");
            for op in content.operations {
                match op.operator.as_str() {
                    "q" => depth += 1,
                    "Q" => {
                        depth -= 1;
                        lowest = lowest.min(depth);
                    }
                    _ => {}
                }
            }
        }
        (depth, lowest)
    }

    #[test]
    fn add_text_on_a_page_cut_inside_an_operation_composes_and_leaves_every_stream_alone() {
        let doc = page_cut_inside_an_operation();
        let original = page_one_streams(&doc);
        let source = doc_bytes(&doc);
        let candidate = compose_candidate(&source, &[add_hi("a")], &test_resolver())
            .expect("a page is not malformed because its streams are cut inside an operation");
        let (out, graph) = reinspect(&candidate, 1);
        assert!(graph.islands.iter().any(|isl| isl.text == "Existing"));
        assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));

        // q wrapper, the three originals, Q wrapper, the added stream.
        let ids = page_one_streams(&out);
        assert_eq!(ids.len(), 6);
        assert_eq!(&ids[1..4], &original[..]);
        for (id, bytes) in ids[1..4].iter().zip(CUT_INSIDE_AN_OPERATION) {
            assert_eq!(stream_bytes(&out, *id), bytes);
        }
        assert_eq!(nesting_before_the_last_stream_leniently(&out), (0, 0));
    }

    #[test]
    fn a_changed_font_replacement_on_a_page_cut_inside_an_operation_composes() {
        let doc = page_cut_inside_an_operation();
        let source = doc_bytes(&doc);
        let before = page_islands(&source);
        assert_eq!(
            before.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            ["Existing"]
        );
        let command = changed_font_cmd("redraw", &before[0], "Hi", 72.0);
        let candidate = compose_candidate(&source, &[command], &test_resolver())
            .expect("a page is not malformed because its streams are cut inside an operation");
        let (out, graph) = reinspect(&candidate, 1);
        assert!(graph.islands.iter().any(|isl| isl.text == "Hi"));
        assert!(!graph.islands.iter().any(|isl| isl.text == "Existing"));

        // The edit rewrote the first stream. The cut ones were not edited and are as they were.
        let ids = page_one_streams(&out);
        assert_eq!(ids.len(), 6);
        assert_eq!(stream_bytes(&out, ids[2]), CUT_INSIDE_AN_OPERATION[1]);
        assert_eq!(stream_bytes(&out, ids[3]), CUT_INSIDE_AN_OPERATION[2]);
        assert_eq!(nesting_before_the_last_stream_leniently(&out), (0, 0));
    }

    #[test]
    fn add_text_still_refuses_a_stream_that_ends_in_anything_but_operands() {
        // The allowance for a cut between operands and operator is not a way past the strict parse:
        // a string left open, or a byte no tokenizer reads, is still malformed content.
        for (label, tail) in [
            ("open string", &b"q (open"[..]),
            ("stray byte", &b"q \x01 Q"[..]),
        ] {
            let streams: [&[u8]; 2] = [b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET ", tail];
            let doc = custom_page_pdf(|d| vec![("F1", helvetica_font(d))], &streams, false);
            let source = doc_bytes(&doc);
            assert!(
                matches!(
                    compose_candidate(&source, &[add_hi("a")], &test_resolver()),
                    Err(PdfEditError::MalformedContent)
                ),
                "{label}"
            );
        }
    }

    // -----------------------------------------------------------------------------------
    // A block in the default graphics state carries the source run's whole placement
    // -----------------------------------------------------------------------------------

    /// Page content like a producer that places every run with `cm` outside the text object: a
    /// leading `0.1` scale and a `7920` shift (a 792 pt page in tenths), then one
    /// `q <cm> cm BT /F1 100 Tf <colour> rg 0 0 Td (<text>) Tj ET Q` per `(cm, rg, text)`. The run
    /// colours differ, so neighbouring runs stay separate islands.
    fn cm_positioned_page(runs: &[(&str, &str, &str)]) -> Vec<u8> {
        let mut content = String::from("0.1 0 0 0.1 0 0 cm\n1 0 0 1 0 7920 cm\n");
        for (cm, rg, text) in runs {
            content.push_str(&format!(
                "q {cm} cm BT /F1 100 Tf {rg} rg 0 0 Td ({text}) Tj ET Q\n"
            ));
        }
        content.into_bytes()
    }

    /// The three-run page with the middle run (`middle_text`) placed by `middle_cm`.
    fn three_cm_runs(middle_cm: &str, middle_text: &str) -> Vec<u8> {
        cm_positioned_page(&[
            ("1 0 0 1 1000 -1000", "0 0 0", "AB"),
            (middle_cm, "1 0 0", middle_text),
            ("1 0 0 1 3000 -1000", "0 0 1", "CA"),
        ])
    }

    struct ReplacedMiddle {
        target: String,
        replacement: String,
        before: Vec<crate::model::PdfTextIsland>,
        after: Vec<crate::model::PdfTextIsland>,
        appended: Vec<Operation>,
        bytes: Vec<u8>,
    }

    /// Replaces `BC` of `content` with `Hi` in the catalog font (`Tf` 100, the source run's own
    /// text-space size) and reads the saved bytes back.
    fn replace_middle_run_in_a_new_font(content: &[u8]) -> ReplacedMiddle {
        replace_run_in_a_new_font(content, "BC", "Hi")
    }

    /// The same for any island of `content` reading `target`, replaced by `replacement`. Text
    /// turned a quarter is grouped by page axes (see the README's limits): it falls apart into one
    /// island per glyph, so the rotated fixtures use single-glyph runs.
    fn replace_run_in_a_new_font(
        content: &[u8],
        target: &str,
        replacement: &str,
    ) -> ReplacedMiddle {
        let source = doc_bytes(&build_pdf(content));
        let before = page_islands(&source);
        let found = before
            .iter()
            .find(|island| island.text == target)
            .expect("the middle run is an island of its own");
        let command = replace_cmd(
            "middle",
            found,
            replacement,
            appearance("test-font", 100.0),
            PdfRect {
                x: 190.0,
                y: 680.0,
                width: 200.0,
                height: 40.0,
            },
        );
        let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
        let (out, graph) = reinspect(&candidate, 1);
        ReplacedMiddle {
            target: target.to_string(),
            replacement: replacement.to_string(),
            before,
            after: graph.islands,
            appended: appended_operations(&out, 1),
            bytes: candidate.bytes,
        }
    }

    fn operands_of(ops: &[Operation], operator: &str) -> Vec<f64> {
        ops.iter()
            .find(|op| op.operator == operator)
            .unwrap_or_else(|| panic!("no {operator} in {ops:?}"))
            .operands
            .iter()
            .filter_map(object_number)
            .collect()
    }

    fn assert_numbers(label: &str, got: &[f64], want: &[f64]) {
        assert_eq!(got.len(), want.len(), "{label}: {got:?} vs {want:?}");
        for (got_value, want_value) in got.iter().zip(want) {
            // PDF reals are f32.
            assert!(
                (got_value - want_value).abs() <= 1e-4,
                "{label}: {got:?} vs {want:?}"
            );
        }
    }

    /// The font size of an island's first glyph on the page, in device space: the `Tf` size times
    /// the length of one text-space unit up the page.
    fn device_size(island: &crate::model::PdfTextIsland) -> f64 {
        let layout = island.layout.expect("layout");
        layout.font_size * layout.placement.c.hypot(layout.placement.d)
    }

    fn island_named<'a>(
        islands: &'a [crate::model::PdfTextIsland],
        text: &str,
    ) -> &'a crate::model::PdfTextIsland {
        islands
            .iter()
            .find(|island| island.text == text)
            .unwrap_or_else(|| panic!("no island {text:?}"))
    }

    /// What both placement tests assert once the appended `Tm` and `Tf` are checked.
    fn assert_replacement_sits_on_the_source_run(run: &ReplacedMiddle) {
        let source = island_named(&run.before, &run.target);
        let written = island_named(&run.after, &run.replacement);
        // (c) The saved page, read back with the crate's own walker: same glyph origin, same
        // size in device space.
        let origin_error = (written.baseline[0] - source.baseline[0])
            .hypot(written.baseline[1] - source.baseline[1]);
        assert!(
            origin_error <= 0.5,
            "origin {:?} vs source {:?}",
            &written.baseline[..2],
            &source.baseline[..2]
        );
        let (have, want) = (device_size(written), device_size(source));
        assert!(
            (have - want).abs() <= 0.02 * want,
            "device size {have} vs source {want}"
        );
        assert!(
            (want - 10.0).abs() < 1e-6,
            "the fixture's run is 10 pt: {want}"
        );
        // (d) The neighbours are exactly where they were.
        for neighbour in ["AB", "CA"] {
            assert_eq!(
                island_named(&run.after, neighbour).quads,
                island_named(&run.before, neighbour).quads,
                "{neighbour}"
            );
        }
        assert!(!run.after.iter().any(|island| island.text == run.target));
    }

    #[test]
    fn a_changed_font_replacement_on_a_cm_positioned_page_carries_the_runs_placement() {
        let run = replace_middle_run_in_a_new_font(&three_cm_runs("1 0 0 1 2000 -1000", "BC"));
        // (a) Tm_source (the identity: `0 0 Td`) x CTM_source, row vectors. The CTM of the middle
        // run is `[1 0 0 1 2000 -1000] x [1 0 0 1 0 7920] x [0.1 0 0 0.1 0 0]`: a text-space point
        // (x, y) lands at (0.1 x + 0.1 * 2000, 0.1 y + 0.1 * (7920 - 1000)) = (0.1 x + 200,
        // 0.1 y + 692).
        assert_numbers(
            "Tm",
            &operands_of(&run.appended, "Tm"),
            &[0.1, 0.0, 0.0, 0.1, 200.0, 692.0],
        );
        // (b) Tf stays the source's text-space size, not the 10 pt it is drawn at.
        assert_numbers("Tf", &operands_of(&run.appended, "Tf"), &[100.0]);
        assert_replacement_sits_on_the_source_run(&run);
    }

    #[test]
    fn a_changed_font_replacement_keeps_the_rotation_of_a_cm_positioned_run() {
        // `0 1 -1 0 2000 -1000 cm` turns the run a quarter turn. Its CTM is
        // `[0 1 -1 0 2000 -1000] x [0.1 0 0 0.1 0 792]` = [0 0.1 -0.1 0 200 692].
        // One glyph in, one glyph out: a quarter-turned run of two or more glyphs is not one island.
        let run = replace_run_in_a_new_font(&three_cm_runs("0 1 -1 0 2000 -1000", "B"), "B", "H");
        assert_numbers(
            "Tm",
            &operands_of(&run.appended, "Tm"),
            &[0.0, 0.1, -0.1, 0.0, 200.0, 692.0],
        );
        assert_numbers("Tf", &operands_of(&run.appended, "Tf"), &[100.0]);
        assert_replacement_sits_on_the_source_run(&run);
        // The walker reads the new glyph's whole matrix back, rotation included.
        let placement = island_named(&run.after, "H")
            .layout
            .expect("layout")
            .placement;
        assert_numbers(
            "read back",
            &[placement.a, placement.b, placement.c, placement.d],
            &[0.0, 0.1, -0.1, 0.0],
        );
    }

    #[test]
    fn a_changed_font_replacement_keeps_the_text_matrix_and_the_cm_together() {
        // Both carry placement: `Tm` turns and moves the run, the `cm` scales it.
        let content = b"0.1 0 0 0.1 0 0 cm\n1 0 0 1 0 7920 cm\n\
            q 1 0 0 1 1000 -1000 cm BT /F1 100 Tf 0 0 0 rg 0 0 Td (AB) Tj ET Q\n\
            q 1 0 0 1 2000 -1000 cm BT /F1 100 Tf 1 0 0 rg 0 1 -1 0 30 40 Tm (B) Tj ET Q\n\
            q 1 0 0 1 3000 -1000 cm BT /F1 100 Tf 0 0 1 rg 0 0 Td (CA) Tj ET Q\n";
    let run = replace_run_in_a_new_font(content, "B", "H");
    // Tm [0 1 -1 0 30 40] x CTM [0.1 0 0 0.1 200 692]: a = 0, b = 0.1, c = -0.1, d = 0,
    // e = 30 * 0.1 + 40 * 0 + 200 = 203, f = 30 * 0 + 40 * 0.1 + 692 = 696.
    assert_numbers(
        "Tm",
        &operands_of(&run.appended, "Tm"),
        &[0.0, 0.1, -0.1, 0.0, 203.0, 696.0],
    );
    assert_numbers("Tf", &operands_of(&run.appended, "Tf"), &[100.0]);
    assert_replacement_sits_on_the_source_run(&run);
}

#[test]
fn add_text_on_a_page_with_a_leading_scale_stays_an_upright_point_in_page_space() {
    let source = doc_bytes(&build_pdf(&three_cm_runs("1 0 0 1 2000 -1000", "BC")));
    let command = PdfEditCommand::AddText {
        id: "add".to_string(),
        page: 1,
        anchor: PdfPoint { x: 100.0, y: 100.0 },
        text: "Hi".to_string(),
        appearance: appearance("test-font", 18.0),
    };
    let candidate = compose_candidate(&source, &[command], &test_resolver()).expect("composes");
    let (out, graph) = reinspect(&candidate, 1);
    let ops = appended_operations(&out, 1);
    assert_numbers(
        "Tm",
        &operands_of(&ops, "Tm"),
        &[1.0, 0.0, 0.0, 1.0, 100.0, 100.0],
    );
    assert_numbers("Tf", &operands_of(&ops, "Tf"), &[18.0]);
    // Read back: the text is at the requested page point, 18 pt, whatever the page's own CTM.
    let added = island_named(&graph.islands, "Hi");
    assert!(
        (added.baseline[0] - 100.0).abs() < 1e-3 && (added.baseline[1] - 100.0).abs() < 1e-3
    );
    assert!((device_size(added) - 18.0).abs() < 1e-6);
}

#[test]
fn the_composer_read_back_refuses_a_replacement_drawn_away_from_the_source_run() {
    let run = replace_middle_run_in_a_new_font(&three_cm_runs("1 0 0 1 2000 -1000", "BC"));
    let placement = island_named(&run.before, "BC")
        .layout
        .expect("layout")
        .placement;
    let mut doc = Document::load_mem(&run.bytes).expect("reopen");
    let stream = last_content_stream(&doc, 1);
    let expected = |placement: Matrix, size: f64| AppendedRun {
        page: 1,
        stream: Some(stream),
        placement,
        size,
    };
    let shifted = |dx: f64, dy: f64| Matrix {
        e: placement.e + dx,
        f: placement.f + dy,
        ..placement
    };

    verify_appended_runs(&doc, &[expected(placement, 100.0)])
        .expect("where the source run was");
    // Origin: within 0.5 pt passes, 1 pt does not.
    verify_appended_runs(&doc, &[expected(shifted(0.3, -0.3), 100.0)]).expect("0.42 pt");
    for (dx, dy) in [(1.0, 0.0), (0.0, -1.0), (-200.0, -692.0)] {
        assert!(
            matches!(
                verify_appended_runs(&doc, &[expected(shifted(dx, dy), 100.0)]),
                Err(PdfEditError::VerificationFailed)
            ),
            "({dx}, {dy})"
        );
    }
    // Size: 1 % passes, 3 % and ten times do not.
    verify_appended_runs(&doc, &[expected(placement, 101.0)]).expect("1 %");
    for size in [103.0, 1000.0] {
        assert!(matches!(
            verify_appended_runs(&doc, &[expected(placement, size)]),
            Err(PdfEditError::VerificationFailed)
        ));
    }
    // Rotation counts as placement.
    let turned = Matrix {
        a: 0.0,
        b: 0.1,
        c: -0.1,
        d: 0.0,
        ..placement
    };
    assert!(matches!(
        verify_appended_runs(&doc, &[expected(turned, 100.0)]),
        Err(PdfEditError::VerificationFailed)
    ));

    // The output of 0.2.0 and 0.2.1: the same block with `1 0 0 1 0 0 Tm`. Its text reads back
    // as "Hi"; only the geometry says it is wrong.
    let last = last_content_stream(&doc, 1);
    let mut content = decode_stream_content(&doc, last).expect("content");
    for op in content
        .operations
        .iter_mut()
        .filter(|op| op.operator == "Tm")
    {
        op.operands = [1_i64, 0, 0, 1, 0, 0].map(Object::Integer).to_vec();
    }
    write_stream_content(&mut doc, last, &content).expect("write");
    let graph = walk_page_graph(&doc, "", 1).expect("inspect");
    assert!(graph.islands.iter().any(|island| island.text == "Hi"));
    assert!(matches!(
        verify_appended_runs(&doc, &[expected(placement, 100.0)]),
        Err(PdfEditError::VerificationFailed)
    ));
}

fn last_content_stream(doc: &Document, page: u32) -> ObjectId {
    let page_id = doc.get_pages()[&page];
    let contents = doc
        .get_object(page_id)
        .expect("page")
        .as_dict()
        .expect("dict")
        .get(b"Contents")
        .expect("contents");
    *content_stream_ids(doc, contents)
        .expect("ids")
        .last()
        .expect("a stream")
}

// -----------------------------------------------------------------------------------
// The appended run is found by its own stream, not by the island it was grouped into
// -----------------------------------------------------------------------------------

#[test]
fn a_replacement_that_joins_a_preceding_same_colour_run_is_still_read_back() {
    // "42.00" is shown first, then "Total:" ends about 10 pt before where the replacement
    // starts. The join rule does not compare fonts, so the appended "Hi" (same colour, same
    // baseline, inside the join window) is grouped into "Total:"'s island and is not its
    // first glyph.
    let source = doc_bytes(&build_pdf(
        b"BT /F1 12 Tf 0 g 120 700 Td (42.00) Tj 1 0 0 1 80 700 Tm (Total:) Tj ET",
    ));
    let before = page_islands(&source);
    let target = island_named(&before, "42.00");
    let command = replace_cmd(
        "price",
        target,
        "Hi",
        appearance("test-font", 12.0),
        PdfRect {
            x: 120.0,
            y: 690.0,
            width: 100.0,
            height: 30.0,
        },
    );
    let candidate = compose_candidate(&source, &[command], &test_resolver())
        .expect("a correct edit is not refused because it was grouped with its neighbour");
    let after = page_islands(&candidate.bytes);
    assert!(
        after
            .iter()
            .any(|island| island.text.contains("Total:") && island.text.contains("Hi")),
        "the fixture must put the replacement in the neighbour's island: {:?}",
        after.iter().map(|i| i.text.as_str()).collect::<Vec<_>>()
    );
    let hi = after
        .iter()
        .flat_map(|island| island.run.iter())
        .filter_map(|item| item.glyph.zip(item.placement))
        .find(|(glyph, _)| glyph.stream_ref == last_stream_ref(&candidate.bytes))
        .map(|(_, placement)| placement)
        .expect("the appended run's first glyph");
    assert_numbers(
        "origin of the replacement",
        &[hi.0.e, hi.0.f],
        &[120.0, 700.0],
    );
}

#[test]
fn two_adjacent_replacements_in_one_batch_are_both_read_back() {
    // "AB" and "CA" are separate islands at 12 pt (34 pt apart, join window 18). Replaced at
    // 24 pt, "Hi" is 28.8 pt wide, so the second appended run starts about 21 pt after the
    // first ends, inside the 36 pt window: both land in one island, the second mid-island.
    let source = doc_bytes(&build_pdf(
        b"BT /F1 12 Tf 0 g 100 700 Td (AB) Tj 1 0 0 1 150 700 Tm (CA) Tj ET",
    ));
    let before = page_islands(&source);
    assert_eq!(
        before.len(),
        2,
        "{:?}",
        before.iter().map(|i| &i.text).collect::<Vec<_>>()
    );
    let bounds = PdfRect {
        x: 100.0,
        y: 690.0,
        width: 100.0,
        height: 40.0,
    };
    let commands = [
        replace_cmd(
            "first",
            island_named(&before, "AB"),
            "Hi",
            appearance("test-font", 24.0),
            bounds,
        ),
        replace_cmd(
            "second",
            island_named(&before, "CA"),
            "Hi",
            appearance("test-font", 24.0),
            bounds,
        ),
    ];
    let candidate = compose_candidate(&source, &commands, &test_resolver())
        .expect("both replacements read back");
    let after = page_islands(&candidate.bytes);
    assert!(
        after
            .iter()
            .any(|island| island.text.matches("Hi").count() == 2),
        "the fixture must group the two replacements: {:?}",
        after.iter().map(|i| i.text.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn replacements_located_in_the_pristine_file_compose_in_one_call_in_either_order() {
    // The consumer's invariant: every locator of a page comes from one inspection of the
    // file on disk and all of them go to one call. "AB" and "CA" are separate islands (34 pt
    // apart at 12 pt, join window 18); replaced at 24 pt, the results sit in one island
    // (about 21 pt apart, window 36) - in the output only. Resolution happens before anything
    // is appended, so a merge in the output cannot touch a later command's locator, and the
    // order of the list changes only the order of the appended streams.
    let source = doc_bytes(&build_pdf(
        b"BT /F1 12 Tf 0 g 100 700 Td (AB) Tj 1 0 0 1 150 700 Tm (CA) Tj \
          1 0 0 rg 1 0 0 1 400 700 Tm (CD) Tj ET",
        ));
        let before = page_islands(&source);
        assert_eq!(
            before.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(),
            ["AB", "CA", "CD"]
        );
        let bounds = PdfRect {
            x: 100.0,
            y: 690.0,
            width: 100.0,
            height: 40.0,
        };
        let command = |id: &str, text: &str| {
            replace_cmd(
                id,
                island_named(&before, text),
                "Hi",
                appearance("test-font", 24.0),
                bounds,
            )
        };
        for order in [["AB", "CA"], ["CA", "AB"]] {
            let commands = [command("one", order[0]), command("two", order[1])];
            let candidate = compose_candidate(&source, &commands, &test_resolver())
                .unwrap_or_else(|e| panic!("{order:?}: {e:?}"));
            let after = page_islands(&candidate.bytes);
            let texts: Vec<&str> = after.iter().map(|i| i.text.as_str()).collect();

            // Both applied, each at the origin of its own source run, and the old text is gone.
            let text = page_text(&after);
            assert_eq!(text.matches("Hi").count(), 2, "{order:?}: {texts:?}");
            assert!(
                !text.contains("AB") && !text.contains("CA"),
                "{order:?}: {texts:?}"
            );
            let origins = glyph_origins(&after, "H");
            assert_eq!(origins.len(), 2, "{order:?}");
            assert!(has_origin(&origins, island_named(&before, "AB").baseline));
            assert!(has_origin(&origins, island_named(&before, "CA").baseline));

            // The untouched run is intact, bit for bit.
            assert_eq!(
                island_named(&after, "CD").quads,
                island_named(&before, "CD").quads,
                "{order:?}"
            );
            // In the order of the page the two results are neighbours of one colour and read as
            // one island; given the other way round the second starts left of the first's end.
            if order[0] == "AB" {
                assert!(
                    after.iter().any(|i| i.text.matches("Hi").count() == 2),
                    "{texts:?}"
                );
            }
        }
    }

    /// The object of the last `/Contents` stream of page 1 of `bytes`, as the walker names it.
    fn last_stream_ref(bytes: &[u8]) -> (u32, u16) {
        let doc = Document::load_mem(bytes).expect("reopen");
        let id = last_content_stream(&doc, 1);
        (id.0, id.1)
    }
