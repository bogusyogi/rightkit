use super::*;

/// Encodes `text` through the page font resource `font_id` using the same [`ReverseTable`] that
/// decided the page graph's `editable` flag. The tests below encode through it.
#[cfg(feature = "edit")]
fn encode_for_font(
    doc: &Document,
    page_id: ObjectId,
    font_id: &str,
    text: &str,
) -> Result<EncodedRun, ReencodeFailure> {
    let fonts = resolve_page_fonts(doc, page_id);
    let font = fonts
        .get(font_id.as_bytes())
        .ok_or(ReencodeFailure::Blocked)?;
    let table = font
        .reverse
        .as_ref()
        .map_err(|_| ReencodeFailure::Blocked)?;
    table.encode(text).map_err(ReencodeFailure::MissingGlyphs)
}
use lopdf::{dictionary, Stream, StringFormat};

use crate::test_fixtures::{build_one_page_pdf as build_pdf, one_page_pdf, PageFixture};

/// Reads `/DW` and `/W` of the first descendant font. The third value is `false` when the width
/// table is not exact: the work budget ran out, so CIDs that the file gives a width may be missing
/// from the map.
fn parse_cid_widths(doc: &Document, font_dict: &Dictionary) -> (f64, HashMap<u32, f64>, bool) {
    let (dw, map, complete, _) =
        parse_cid_widths_within(doc, font_dict, MAX_CID_WIDTH_ASSIGNMENTS);
    (dw, map, complete)
}

fn inspect(doc: &Document) -> PdfPageGraph {
    walk_page_graph(doc, "test-sha", 1).expect("inspection should succeed")
}

#[test]
fn a_number_given_by_reference_inside_an_array_keeps_its_place() {
    let mut doc = Document::with_version("1.7");
    let width = Object::Reference(doc.add_object(Object::Integer(556)));
    let first = Object::Reference(doc.add_object(Object::Integer(3)));
    let edge = Object::Reference(doc.add_object(Object::Integer(400)));

    let font = dictionary! {
        "FirstChar" => 65,
        "LastChar" => 67,
        "Widths" => vec![278.into(), width.clone(), 500.into()],
    };
    let (_, first_char, _, widths) = parse_simple_widths(&doc, &font);
    assert_eq!((first_char, widths), (65, vec![278.0, 556.0, 500.0]));

    let descendant = dictionary! {
        "W" => vec![
            first,
            Object::Array(vec![width.clone(), 500.into()]),
            10.into(),
            11.into(),
            width,
        ],
    };
    let font = dictionary! { "DescendantFonts" => vec![Object::Dictionary(descendant)] };
    let (_, map, complete) = parse_cid_widths(&doc, &font);
    assert!(complete);
    for (cid, expected) in [(3, 556.0), (4, 500.0), (10, 556.0), (11, 556.0)] {
        assert_eq!(map.get(&cid), Some(&expected), "{cid}");
    }

    let page = dictionary! { "MediaBox" => vec![0.into(), 0.into(), edge.clone(), edge] };
    assert_eq!(
        resolve_rect(&doc, &page, b"MediaBox"),
        Some([0.0, 0.0, 400.0, 400.0])
    );
}

#[test]
fn single_tj_produces_one_editable_island() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET");
    let graph = inspect(&doc);
    assert_eq!(graph.islands.len(), 1);
    let island = &graph.islands[0];
    assert!(island.editable);
    assert_eq!(island.text, "Hello");
    assert_eq!(island.quads.len(), 5);
}

#[test]
fn standard14_without_widths_uses_builtin_glyph_metrics() {
    // This is the ordinary Base-14 shape emitted by many producers: Helvetica omits
    // /Encoding, /FirstChar, /LastChar, /Widths, and /FontDescriptor.
    let mut doc = build_pdf(b"BT /F1 24 Tf 72 700 Td (PA) Tj ET");
    let page_id = *doc.get_pages().get(&1).expect("fixture page");
    let resources_id = doc
        .get_object(page_id)
        .expect("fixture page object")
        .as_dict()
        .expect("page dictionary")
        .get(b"Resources")
        .expect("resources")
        .as_reference()
        .expect("resources reference");
    let font_id = doc
        .get_object(resources_id)
        .expect("resources object")
        .as_dict()
        .expect("resources dictionary")
        .get(b"Font")
        .expect("font dictionary")
        .as_dict()
        .expect("font resources")
        .get(b"F1")
        .expect("F1")
        .as_reference()
        .expect("F1 reference");
    doc.get_object_mut(font_id)
        .expect("font object")
        .as_dict_mut()
        .expect("font dictionary")
        .remove(b"Encoding");

    let graph = inspect(&doc);
    let island = &graph.islands[0];
    assert!(island.editable);
    assert_eq!(island.text, "PA");
    assert_eq!(island.quads.len(), 2);
    assert!(island.quads[0][2] > island.quads[0][0] + 10.0);
    assert!(island.quads[1][0] > island.quads[0][0]);
}

#[test]
fn standard14_fallback_rejects_ambiguous_quote_codes_without_metrics() {
    for content in [
        b"BT /F1 12 Tf 72 700 Td (') Tj ET".as_slice(),
        b"BT /F1 12 Tf 72 700 Td (`) Tj ET".as_slice(),
    ] {
        let graph = inspect(&build_pdf(content));
        let island = &graph.islands[0];
        assert!(!island.editable);
        assert!(island.quads.is_empty());
        assert!(matches!(
            island.rejection,
            Some(PdfEditError::UnsupportedEncoding)
        ));
        assert_eq!(island.edit_blocker, Some(PdfEditBlocker::MissingMetrics));
        assert!(!island.substitution_editable);
    }
}

#[test]
fn standard14_fallback_rejects_encoding_difference_without_metrics() {
    let mut doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (A) Tj ET");
    let page_id = *doc.get_pages().get(&1).expect("fixture page");
    let resources_id = doc
        .get_object(page_id)
        .expect("fixture page object")
        .as_dict()
        .expect("page dictionary")
        .get(b"Resources")
        .expect("resources")
        .as_reference()
        .expect("resources reference");
    let font_id = doc
        .get_object(resources_id)
        .expect("resources object")
        .as_dict()
        .expect("resources dictionary")
        .get(b"Font")
        .expect("font dictionary")
        .as_dict()
        .expect("font resources")
        .get(b"F1")
        .expect("F1")
        .as_reference()
        .expect("F1 reference");
    doc.get_object_mut(font_id)
        .expect("font object")
        .as_dict_mut()
        .expect("font dictionary")
        .set(
            "Encoding",
            dictionary! {
                "Type" => "Encoding",
                "BaseEncoding" => "WinAnsiEncoding",
                "Differences" => Object::Array(vec![
                    Object::Integer(65),
                    Object::Name(b"i".to_vec()),
                ]),
            },
        );

    let graph = inspect(&doc);
    let island = &graph.islands[0];
    assert!(!island.editable);
    assert!(island.quads.is_empty());
    assert!(matches!(
        island.rejection,
        Some(PdfEditError::UnsupportedEncoding)
    ));
}

#[test]
fn unknown_font_without_metrics_is_uneditable_in_page_graph() {
    let mut doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (A) Tj ET");
    let page_id = *doc.get_pages().get(&1).expect("fixture page");
    let resources_id = doc
        .get_object(page_id)
        .expect("fixture page object")
        .as_dict()
        .expect("page dictionary")
        .get(b"Resources")
        .expect("resources")
        .as_reference()
        .expect("resources reference");
    let font_id = doc
        .get_object(resources_id)
        .expect("resources object")
        .as_dict()
        .expect("resources dictionary")
        .get(b"Font")
        .expect("font dictionary")
        .as_dict()
        .expect("font resources")
        .get(b"F1")
        .expect("F1")
        .as_reference()
        .expect("F1 reference");
    doc.get_object_mut(font_id)
        .expect("font object")
        .as_dict_mut()
        .expect("font dictionary")
        .set("BaseFont", "Unknown");

    let graph = inspect(&doc);
    let island = &graph.islands[0];
    assert!(!island.editable);
    assert!(island.quads.is_empty());
    assert!(matches!(
        island.rejection,
        Some(PdfEditError::UnsupportedEncoding)
    ));
}

#[test]
fn unknown_font_without_metrics_rejects_glyphs() {
    let font = BuiltFont {
        id: "Unknown".to_string(),
        code_width: 1,
        default_width_1000: 0.0,
        widths_1000: HashMap::new(),
        reject_missing_metrics: true,
        unicode: HashMap::new(),
        reverse: Err(PdfEditBlocker::NoReversibleEncoding),
        budget: SharedDecodeBudget::new(),
    };
    let result = font.decode_show_operand(&Object::String(vec![b'A'], StringFormat::Literal));
    assert!(matches!(result, Err(PdfEditError::UnsupportedEncoding)));
}

#[test]
fn split_tj_array_with_numeric_adjustment_joins_into_one_island() {
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td [(CAR YOU) -50 ( LIST.)] TJ ET");
    let graph = inspect(&doc);
    assert_eq!(graph.islands.len(), 1);
    assert_eq!(graph.islands[0].text, "CAR YOU LIST.");
}

#[test]
fn adjacent_tj_operators_on_same_baseline_join_into_one_island() {
    // Reposition by the preceding run's Standard-14 advance so runs are truly adjacent.
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (CAR YOU) Tj 55 0 Td ( LIST.) Tj ET");
    let graph = inspect(&doc);
    assert_eq!(graph.islands.len(), 1);
    assert_eq!(graph.islands[0].text, "CAR YOU LIST.");
}

#[test]
fn repeated_text_on_different_lines_yields_distinct_locator_digests() {
    let doc = build_pdf(
        b"BT /F1 12 Tf 72 700 Td (Repeat) Tj ET BT /F1 12 Tf 72 600 Td (Repeat) Tj ET",
    );
    let graph = inspect(&doc);
    assert_eq!(graph.islands.len(), 2);
    assert_eq!(graph.islands[0].text, "Repeat");
    assert_eq!(graph.islands[1].text, "Repeat");
    assert_ne!(
        graph.islands[0].locator.island_digest,
        graph.islands[1].locator.island_digest
    );
}

#[test]
fn large_gap_between_runs_does_not_join_into_one_island() {
    // A huge horizontal jump between two Td-repositioned runs must not be treated as
    // continuous, even though both are technically on the same nominal baseline.
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Left) Tj 400 0 Td (Right) Tj ET");
    let graph = inspect(&doc);
    assert_eq!(graph.islands.len(), 2);
    assert_eq!(graph.islands[0].text, "Left");
    assert_eq!(graph.islands[1].text, "Right");
}

/// Two runs of 10-pt device text (`Tf 100` under `0.1 0 0 0.1 0 0 cm`) on one baseline, same
/// paint, the second starting `second_x` tenths of a point from the page's left edge. The first
/// run, "AB", ends about 13.3 device points after its origin at 100.
fn scaled_two_runs(second_x: &str) -> Vec<u8> {
    format!(
        "0.1 0 0 0.1 0 0 cm\n1 0 0 1 0 7000 cm\n\
         q 1 0 0 1 1000 0 cm BT /F1 100 Tf 0 0 Td (AB) Tj ET Q\n\
         q 1 0 0 1 {second_x} 0 cm BT /F1 100 Tf 0 0 Td (CA) Tj ET Q\n"
        )
        .into_bytes()
    }

    #[test]
    fn join_tolerance_is_measured_in_device_space_on_a_scaled_page() {
        // 30 device points of gap against a 10-point em: far outside the 1.5 em join window.
        // Measured with the text-space size (1.5 x 100 = 150) the runs used to be one island.
        let apart = inspect(&build_pdf(&scaled_two_runs("1434")));
        assert_eq!(
            apart
                .islands
                .iter()
                .map(|island| island.text.as_str())
                .collect::<Vec<_>>(),
            ["AB", "CA"]
        );
        // 8 device points of gap are inside it: still one island.
        let near = inspect(&build_pdf(&scaled_two_runs("1213")));
        assert_eq!(near.islands.len(), 1, "{:?}", near.islands[0].text);
        assert!(near.islands[0].text.starts_with("AB") && near.islands[0].text.ends_with("CA"));
    }

    #[test]
    fn scaling_the_page_does_not_change_how_runs_group() {
        // The fixtures of the two grouping tests above, unscaled and under a 0.1 scale with the
        // sizes and moves multiplied by ten: same geometry in device space, same islands.
        let cases: [(&[u8], &[u8], usize); 2] = [
            (
                b"BT /F1 12 Tf 72 700 Td (CAR YOU) Tj 55 0 Td ( LIST.) Tj ET",
                b"0.1 0 0 0.1 0 0 cm BT /F1 120 Tf 720 7000 Td (CAR YOU) Tj 550 0 Td ( LIST.) Tj ET",
                1,
            ),
            (
                b"BT /F1 12 Tf 72 700 Td (Left) Tj 400 0 Td (Right) Tj ET",
                b"0.1 0 0 0.1 0 0 cm BT /F1 120 Tf 720 7000 Td (Left) Tj 4000 0 Td (Right) Tj ET",
                2,
            ),
        ];
        for (unscaled, scaled, islands) in cases {
            assert_eq!(inspect(&build_pdf(unscaled)).islands.len(), islands);
            assert_eq!(inspect(&build_pdf(scaled)).islands.len(), islands);
        }
    }

    #[test]
    fn cm_rotation_changes_device_space_glyph_origin() {
        let unrotated = build_pdf(b"BT /F1 12 Tf 72 700 Td (A) Tj ET");
        let rotated = build_pdf(b"q 0 1 -1 0 0 0 cm BT /F1 12 Tf 72 700 Td (A) Tj ET Q");

        let a = inspect(&unrotated);
        let b = inspect(&rotated);
        assert_ne!(a.islands[0].baseline, b.islands[0].baseline);
    }

    #[test]
    fn singular_text_matrix_produces_uneditable_island_with_typed_rejection() {
        let doc = build_pdf(b"BT /F1 12 Tf 0 0 0 0 0 0 Tm (Broken) Tj ET");
        let graph = inspect(&doc);
        assert_eq!(graph.islands.len(), 1);
        assert!(!graph.islands[0].editable);
        assert!(matches!(
            &graph.islands[0].rejection,
            Some(PdfEditError::UnsupportedTransform)
        ));
    }

    #[test]
    fn missing_font_resource_produces_uneditable_island_with_typed_rejection() {
        let doc = build_pdf(b"BT /F9 12 Tf 72 700 Td (Nope) Tj ET");
        let graph = inspect(&doc);
        assert_eq!(graph.islands.len(), 1);
        assert!(!graph.islands[0].editable);
        assert!(matches!(
            &graph.islands[0].rejection,
            Some(PdfEditError::UnsupportedEncoding)
        ));
    }

    #[test]
    fn malformed_content_stream_is_rejected() {
        // lopdf's content-stream tokenizer is lenient about unbalanced/unterminated string
        // operands (it does not error on `b"BT (unterminated"`), so that no longer reaches this
        // rejection path. `decompress_zlib` is also lenient by design (source-verified: on a bad
        // zlib/deflate header it just `warn!`s and falls through with whatever partial/empty
        // output it has, never returning `Err`) — so a bogus `FlateDecode` payload doesn't error
        // either. lopdf's `decode_filters` DOES return a real `Err` for a filter name it has no
        // decoder for at all (`_ => Err(Error::Unimplemented("decompression algorithms"))`), so an
        // unimplemented filter is what deterministically fails here. lopdf 0.45 gained a
        // RunLengthDecode decoder, so the fixture uses JBIG2Decode (image-only; lopdf has no
        // decoder for it).
        let doc = one_page_pdf(PageFixture {
            content: Stream::new(
                dictionary! { "Filter" => "JBIG2Decode" },
                b"irrelevant: JBIG2Decode has no decoder in lopdf".to_vec(),
            ),
            helvetica_f1: false,
            ..PageFixture::for_content(b"")
        });

        let result = walk_page_graph(&doc, "test-sha", 1);
        assert!(matches!(result, Err(PdfEditError::MalformedContent)));
    }

    #[test]
    fn unknown_page_number_is_malformed_content() {
        let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hi) Tj ET");
        let result = walk_page_graph(&doc, "test-sha", 99);
        assert!(matches!(result, Err(PdfEditError::MalformedContent)));
    }

    #[test]
    fn inherited_media_box_from_parent_pages_node_is_used() {
        // No MediaBox on the page itself: must inherit from Parent.
        let doc = one_page_pdf(PageFixture {
            media_box: None,
            pages_media_box: Some([0, 0, 300, 400]),
            ..PageFixture::for_content(b"BT /F1 12 Tf 10 10 Td (Hi) Tj ET")
        });

        let graph = inspect(&doc);
        assert_eq!(graph.media_box, [0.0, 0.0, 300.0, 400.0]);
    }

    #[test]
    fn page_rotation_is_read_and_normalized() {
        let doc = one_page_pdf(PageFixture {
            helvetica_f1: false,
            page_extras: vec![("Rotate", 450.into())], // normalizes to 90
            ..PageFixture::for_content(b"")
        });

        let graph = inspect(&doc);
        assert_eq!(graph.rotation, 90);
    }

    #[test]
    fn empty_page_has_no_islands() {
        let doc = build_pdf(b"");
        let graph = inspect(&doc);
        assert!(graph.islands.is_empty());
    }

    // -----------------------------------------------------------------------------------
    // Re-encodability: ReverseTable
    // -----------------------------------------------------------------------------------

    fn unicode_map(entries: &[(u32, &str)]) -> HashMap<u32, String> {
        entries.iter().map(|(c, s)| (*c, s.to_string())).collect()
    }

    fn width_map(entries: &[(u32, f64)]) -> HashMap<u32, f64> {
        entries.iter().copied().collect()
    }

    #[test]
    fn reverse_table_encodes_exactly_and_names_every_missing_character() {
        // 160 aliases the space; "fi" is a ligature value; code 68 has a zero width.
        let table = ReverseTable::build(
            1,
            &unicode_map(&[
                (65, "A"),
                (66, "B"),
                (32, " "),
                (160, " "),
                (67, "fi"),
                (68, "D"),
            ]),
            &width_map(&[
                (65, 500.0),
                (66, 600.0),
                (32, 250.0),
                (160, 250.0),
                (67, 700.0),
                (68, 0.0),
            ]),
            &CodePolicy::Any,
        )
        .expect("table");
        // The identity byte wins the alias.
        assert_eq!(
            table.encode("AB A").expect("encodes").bytes,
            vec![65, 66, 32, 65]
        );
        // Ligature value, zero-width glyph and an unknown character are all unencodable, named
        // once each in first-appearance order. Nothing is substituted.
        assert_eq!(table.encode("ACDA!C").err(), Some(vec!['C', 'D', '!']));
    }

    #[test]
    fn encoded_run_advance_mirrors_the_walker_pen_rules() {
        let table = ReverseTable::build(
            1,
            &unicode_map(&[(65, "A"), (66, "B"), (32, " ")]),
            &width_map(&[(65, 500.0), (66, 600.0), (32, 250.0)]),
            &CodePolicy::Any,
        )
        .expect("table");
        let run = table.encode("A B").expect("encodes");
        // widths 5 + 2.5 + 6 = 13.5; Tc after A and after the space = 2; Tw after the space = 2;
        // nothing after the last glyph; Tz 0.5 scales the lot.
        let advance = run.advance(10.0, 1.0, 2.0, 0.5);
        assert!((advance - 8.75).abs() < 1e-9, "{advance}");
    }

    #[test]
    fn reverse_table_cid_leaves_ambiguous_characters_unencodable() {
        let table = ReverseTable::build(
            2,
            &unicode_map(&[(1, "H"), (2, "i"), (3, "i")]),
            &width_map(&[(1, 600.0), (2, 300.0), (3, 300.0)]),
            &CodePolicy::Any,
        )
        .expect("table");
        assert_eq!(table.encode("H").expect("encodes").bytes, vec![0, 1]);
        assert_eq!(table.encode("Hi").err(), Some(vec!['i']));
    }

    #[test]
    fn reverse_table_honours_policy_and_reports_the_blocker() {
        let unicode = unicode_map(&[(65, "A"), (66, "B")]);
        let widths = width_map(&[(65, 500.0), (66, 500.0)]);
        let only = ReverseTable::build(1, &unicode, &widths, &CodePolicy::Only([65].into()))
            .expect("table");
        assert_eq!(only.encode("B").err(), Some(vec!['B']));
        assert_eq!(
            ReverseTable::build(
                1,
                &unicode,
                &widths,
                &CodePolicy::Refuse(PdfEditBlocker::UnsupportedFontType)
            )
            .err(),
            Some(PdfEditBlocker::UnsupportedFontType)
        );
        // Codes with no explicit width are not evidence the glyph exists.
        assert_eq!(
            ReverseTable::build(1, &unicode, &HashMap::new(), &CodePolicy::Any).err(),
            Some(PdfEditBlocker::NoReversibleEncoding)
        );
    }

    // -----------------------------------------------------------------------------------
    // Re-encodability: page graph
    // -----------------------------------------------------------------------------------

    use crate::test_fixtures::{
        custom_page_pdf, differences_encoding, helvetica_font, identity_h_font,
        strict_to_unicode_cmap, subset_type1_font,
    };

    fn saved(doc: &Document) -> Vec<u8> {
        let mut out = Vec::new();
        doc.clone().save_to(&mut out).expect("fixture saves");
        out
    }

    #[test]
    fn editable_island_serializes_additive_fields_without_changing_existing_names() {
        let graph = inspect(&build_pdf(b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET"));
        let island = &graph.islands[0];
        assert!(island.editable);
        assert_eq!(island.edit_blocker, None);
        assert!(island.substitution_editable);
        let layout = island.layout.expect("layout captured");
        assert_eq!(layout.axis, (1.0, 0.0));
        assert_eq!(layout.font_size, 12.0);

        let json = serde_json::to_value(island).expect("serializes");
        assert_eq!(json["editable"], true);
        assert_eq!(json["rejection"], serde_json::Value::Null);
        assert_eq!(json["editBlocker"], serde_json::Value::Null);
        assert_eq!(json["substitutionEditable"], true);
        assert!(json.get("layout").is_none(), "layout is not on the wire");
    }

    #[test]
    fn embedded_symbolic_font_without_encoding_is_not_editable() {
        // A subset font with a built-in encoding and no /Encoding, no ToUnicode (TeX math fonts):
        // the engine would decode its codes as StandardEncoding, which the file does not say.
        let doc = custom_page_pdf(
            |d| vec![("F1", subset_type1_font(d, 65, &[500, 600], None, None))],
            &[b"BT /F1 12 Tf 72 700 Td (AB) Tj ET"],
            false,
        );
        let graph = inspect(&doc);
        let island = &graph.islands[0];
        assert_eq!(island.text, "AB");
        assert!(!island.quads.is_empty(), "still a real, selectable island");
        assert!(!island.editable);
        assert_eq!(
            island.edit_blocker,
            Some(PdfEditBlocker::NoReversibleEncoding)
        );
        assert!(matches!(
            island.rejection,
            Some(PdfEditError::UnsupportedEncoding)
        ));
        assert!(island.substitution_editable);

        let json = serde_json::to_value(island).expect("serializes");
        assert_eq!(json["editBlocker"], "no_reversible_encoding");
        assert_eq!(json["rejection"]["code"], "unsupported_encoding");
    }

    #[test]
    fn encoding_dictionary_the_library_cannot_read_is_refused() {
        // No /Type: the PDF library silently falls back to StandardEncoding for this dictionary.
        let encoding = differences_encoding(
            None,
            false,
            vec![Object::Integer(65), Object::Name(b"A".to_vec())],
        );
        let doc = custom_page_pdf(
            |d| vec![("F1", subset_type1_font(d, 65, &[500], Some(encoding), None))],
            &[b"BT /F1 12 Tf 72 700 Td (A) Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert!(!island.editable);
        assert_eq!(
            island.edit_blocker,
            Some(PdfEditBlocker::NoReversibleEncoding)
        );
    }

    #[test]
    fn differences_without_base_encoding_define_only_the_listed_codes() {
        let encoding = differences_encoding(
            None,
            true,
            vec![
                Object::Integer(65),
                Object::Name(b"A".to_vec()),
                Object::Name(b"B".to_vec()),
            ],
        );
        // Widths exist for 65..=67, but only 65 and 66 are in /Differences.
        let doc = custom_page_pdf(
            |d| {
                vec![(
                    "F1",
                    subset_type1_font(d, 65, &[500, 600, 700], Some(encoding), None),
                )]
            },
            &[b"BT /F1 12 Tf 72 700 Td (AB) Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert!(island.editable, "{:?}", island.edit_blocker);
        assert_eq!(island.edit_blocker, None);

        #[cfg(feature = "edit")]
        {
            let page_id = *doc.get_pages().get(&1).expect("page");
            assert_eq!(
                encode_for_font(&doc, page_id, "F1", "BA")
                    .ok()
                    .map(|r| r.bytes),
                Some(vec![66, 65])
            );
            // 'C' decodes (Standard base) at 67 and has a width, but the file does not define it.
            assert!(matches!(
                encode_for_font(&doc, page_id, "F1", "ABC"),
                Err(ReencodeFailure::MissingGlyphs(chars)) if chars == vec!['C']
            ));
        }
    }

    #[test]
    fn simple_font_with_only_a_to_unicode_cmap_is_editable() {
        let cmap = strict_to_unicode_cmap(&[(1, 'H'), (2, 'i')]);
        let doc = custom_page_pdf(
            |d| {
                vec![(
                    "F1",
                    subset_type1_font(d, 1, &[600, 300], None, Some(&cmap)),
                )]
            },
            &[b"BT /F1 12 Tf 72 700 Td <0102> Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "Hi");
        assert!(island.editable, "{:?}", island.edit_blocker);
    }

    #[test]
    fn kerned_tj_island_spans_several_operands_and_is_editable() {
        let graph = inspect(&build_pdf(b"BT /F1 12 Tf 72 700 Td [(Hel) -20 (lo)] TJ ET"));
        let island = &graph.islands[0];
        assert_eq!(island.text, "Hello");
        assert_eq!(island.locator.spans.len(), 2);
        assert!(island.editable, "{:?}", island.edit_blocker);
    }

    #[test]
    fn mixed_fonts_or_sizes_in_one_island_are_not_editable() {
        let two_fonts = custom_page_pdf(
            |d| vec![("F1", helvetica_font(d)), ("F2", helvetica_font(d))],
            &[b"BT /F1 12 Tf 72 700 Td (Hi) Tj /F2 12 Tf (Yo) Tj ET"],
            false,
        );
        let island = &inspect(&two_fonts).islands[0];
        assert_eq!(island.text, "HiYo");
        assert!(!island.editable);
        assert_eq!(island.edit_blocker, Some(PdfEditBlocker::MixedTextState));

        let two_sizes = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hi) Tj /F1 14 Tf (Yo) Tj ET");
        let island = &inspect(&two_sizes).islands[0];
        assert_eq!(island.text, "HiYo");
        assert_eq!(island.edit_blocker, Some(PdfEditBlocker::MixedTextState));
    }

    #[test]
    fn unmapped_glyph_blocks_editing_instead_of_being_dropped_silently() {
        // CID 2 has a width but no ToUnicode entry: the island text would omit it.
        let doc = custom_page_pdf(
            |d| vec![("F1", identity_h_font(d, &[(1, 600), (2, 300)], &[(1, 'H')]))],
            &[b"BT /F1 12 Tf 72 700 Td <00010002> Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "H");
        assert!(!island.editable);
        assert_eq!(island.edit_blocker, Some(PdfEditBlocker::UnmappedGlyphs));
    }

    #[test]
    fn identity_h_font_with_to_unicode_and_widths_is_editable_with_two_byte_codes() {
        let doc = custom_page_pdf(
            |d| {
                vec![(
                    "F1",
                    identity_h_font(d, &[(1, 600), (2, 300)], &[(1, 'H'), (2, 'i')]),
                )]
            },
            &[b"BT /F1 12 Tf 72 700 Td <00010002> Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "Hi");
        assert!(island.editable, "{:?}", island.edit_blocker);

        #[cfg(feature = "edit")]
        {
            let page_id = *doc.get_pages().get(&1).expect("page");
            assert_eq!(
                encode_for_font(&doc, page_id, "F1", "iH")
                    .ok()
                    .map(|r| r.bytes),
                Some(vec![0, 2, 0, 1])
            );
        }
    }

    #[test]
    fn type3_font_island_is_rejected_with_a_typed_blocker() {
        let doc = custom_page_pdf(
            |d| {
                vec![(
                    "F1",
                    d.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type3" }),
                )]
            },
            &[b"BT /F1 12 Tf 72 700 Td (Hi) Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert!(!island.editable);
        assert_eq!(
            island.edit_blocker,
            Some(PdfEditBlocker::UnsupportedFontType)
        );
        assert!(!island.substitution_editable);
    }

    #[test]
    fn contents_as_indirect_array_is_walked_with_text_state_carried_across_streams() {
        // `uscis-i9.pdf`: `/Contents 1636 0 R` is an array of eight streams, and `Tf` lives in an
        // earlier stream than the string it selects.
        let doc = custom_page_pdf(
            |d| vec![("F1", helvetica_font(d))],
            &[b"BT /F1 12 Tf 72 700 Td ", b"(Hello) Tj ET"],
            true,
        );
        let page_dict = doc
            .get_object(*doc.get_pages().get(&1).expect("page"))
            .expect("page object")
            .as_dict()
            .expect("page dict")
            .clone();
        assert!(matches!(
            page_dict.get(b"Contents"),
            Ok(Object::Reference(_))
        ));

        let graph = page_graph_from_bytes(&saved(&doc), 1).expect("indirect /Contents array");
        let island = &graph.islands[0];
        assert_eq!(island.text, "Hello");
        assert_eq!(island.locator.spans[0].contents_index, 1);
        assert!(island.editable, "{:?}", island.edit_blocker);
    }

    #[test]
    fn build_spans_merges_contiguous_glyphs_and_splits_on_gap() {
        let addr_a = super::SourceAddress {
            stream_ref: (1, 0),
            contents_index: 0,
            operator_index: 0,
            operand_index: 0,
        };
        let make_glyph = |unicode: &str, glyph_start: u32, glyph_end: u32| PositionedGlyph {
            page: 1,
            unicode: unicode.to_string(),
            cid: unicode.as_bytes().first().copied().unwrap_or(0) as u32,
            origin: (0.0, 0.0),
            quad: [0.0; 8],
            source: addr_a.with_glyph((glyph_start, glyph_end)),
            font_id: "F1".to_string(),
            font_size: 12.0,
            pen_advance: 6.0,
            text_matrix: Matrix::IDENTITY,
            ctm: Matrix::IDENTITY,
            writing_direction: WritingDirection::LeftToRight,
            paint: PaintState {
                render_mode: TextRenderMode::Fill,
                fill_color: None,
                stroke_color: None,
            },
        };
        let run = vec![
            make_glyph("A", 0, 1),
            make_glyph("B", 1, 2),
            make_glyph("C", 5, 6),
        ];
        let spans = build_spans(&run);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].expected_text, "AB");
        assert_eq!(spans[1].expected_text, "C");
    }

    // -------------------------------------------------------------------------------------
    // Astra read of 0.2.1, 2026-10-11: findings 2, 3, 10, 11, 12 (inspection side)
    // -------------------------------------------------------------------------------------

    /// One Identity-H page: `/W` entries `(cid, width)` and the given CMap body, showing `hex`.
    fn cid_page(cmap_body: &str, cids: &[u32], hex: &str) -> Document {
        let widths: Vec<(u32, i64)> = cids.iter().map(|cid| (*cid, 500)).collect();
        let body = cmap_body.to_string();
        let content = format!("BT /F1 12 Tf 72 700 Td <{hex}> Tj ET");
        crate::test_fixtures::custom_page_pdf(
            |d| {
                vec![(
                    "F1",
                    crate::test_fixtures::identity_h_font_with_cmap(
                        d,
                        &widths,
                        crate::test_fixtures::raw_to_unicode_cmap(&body),
                    ),
                )]
            },
            &[content.as_bytes()],
            false,
        )
    }

    #[test]
    fn finding2_array_form_bfrange_maps_each_code_to_its_own_destination() {
        // `<0001> <0003> [<0041> <005A> <0042>]` is A, Z, B. The old reader took the first
        // destination as a scalar start and invented A, B, C.
        let doc = cid_page(
            "1 beginbfrange\n<0001> <0003> [<0041> <005A> <0042>]\nendbfrange",
            &[1, 2, 3],
            "000100020003",
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "AZB");
        assert!(island.editable, "{:?}", island.edit_blocker);
    }

    #[test]
    fn finding2_array_shorter_than_its_range_maps_only_what_is_listed() {
        let doc = cid_page(
            "1 beginbfrange\n<0001> <0003> [<0041>]\nendbfrange",
            &[1, 2, 3],
            "000100020003",
        );
        let island = &inspect(&doc).islands[0];
        // Codes 2 and 3 are unmapped (never B and C), so the island cannot be edited at all.
        assert_eq!(island.text, "A");
        assert!(!island.editable);
        assert_eq!(island.edit_blocker, Some(PdfEditBlocker::UnmappedGlyphs));
    }

    #[test]
    fn finding2_scalar_bfrange_still_increments_and_a_bad_form_makes_the_font_non_editable() {
        let doc = cid_page(
            "1 beginbfrange\n<0001> <0003> <0041>\nendbfrange",
            &[1, 2, 3],
            "000100020003",
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "ABC");
        assert!(island.editable, "{:?}", island.edit_blocker);

        // Unbalanced array: the table is not exact, so the font is not reversibly encoded even
        // though a bfchar before it maps every code on the page.
        let doc = cid_page(
            "3 beginbfchar\n<0001> <0041>\n<0002> <0042>\n<0003> <0043>\nendbfchar\n\
             1 beginbfrange\n<0004> <0005> [<0044>\nendbfrange",
        &[1, 2, 3],
        "000100020003",
    );
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "ABC");
    assert!(!island.editable);
    assert_eq!(
        island.edit_blocker,
        Some(PdfEditBlocker::NoReversibleEncoding)
    );
}

/// Two simple fonts that agree on `A`/`B` but not on code 67 (`F1`: C, `F2`: Z), an
/// ExtGState `/G` that switches the font to `F2`, and a plain `/H` that only sets alpha.
fn gs_font_doc(content: &[u8]) -> Document {
    use crate::test_fixtures::{custom_page_pdf, differences_encoding, subset_type1_font};
    let mut f2_id = None;
    let mut doc = custom_page_pdf(
        |d| {
            let diff = |third: &str| {
                differences_encoding(
                    None,
                    true,
                    vec![
                        Object::Integer(65),
                        Object::Name(b"A".to_vec()),
                        Object::Name(b"B".to_vec()),
                        Object::Name(third.as_bytes().to_vec()),
                    ],
                )
            };
            let f1 = subset_type1_font(d, 65, &[500, 500, 500], Some(diff("C")), None);
            let f2 = subset_type1_font(d, 65, &[500, 500, 500], Some(diff("Z")), None);
            f2_id = Some(f2);
            vec![("F1", f1), ("F2", f2)]
        },
        &[content],
        false,
    );
    let f2 = f2_id.expect("F2 built");
    let page_id = *doc.get_pages().get(&1).expect("page");
    let resources_id = doc
        .get_object(page_id)
        .expect("page")
        .as_dict()
        .expect("dict")
        .get(b"Resources")
        .expect("resources")
        .as_reference()
        .expect("indirect resources");
    let g = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "Font" => vec![f2.into(), 10.into()],
    });
    let h = doc.add_object(dictionary! { "Type" => "ExtGState", "CA" => 0.5 });
    if let Ok(Object::Dictionary(resources)) = doc.get_object_mut(resources_id) {
        resources.set("ExtGState", dictionary! { "G" => g, "H" => h });
    }
    doc
}

#[test]
fn finding3_gs_that_sets_a_font_is_not_decoded_through_the_previous_font() {
    let doc = gs_font_doc(b"BT /F1 10 Tf 72 700 Td (A) Tj /G gs (B) Tj ET");
    let graph = inspect(&doc);
    // Never one island "AB" read through F1: the B after the gs is drawn in F2.
    assert!(
        graph
            .islands
            .iter()
            .all(|island| !(island.editable && island.text.contains('B'))),
        "{:?}",
        graph
            .islands
            .iter()
            .map(|i| (&i.text, i.editable))
            .collect::<Vec<_>>()
    );
    assert!(graph.islands.iter().any(|i| i.text == "A" && i.editable));
    let unresolved = graph
        .islands
        .iter()
        .find(|island| island.text.is_empty())
        .expect("the text after the gs is an unresolved-font island");
    assert_eq!(
        unresolved.edit_blocker,
        Some(PdfEditBlocker::UnsupportedFontType)
    );

    // A later Tf selects a font again and text decodes again - through F2, which differs
    // from F1, so the joined island is a mixed-state (non-editable) "AB".
    let doc = gs_font_doc(b"BT /F1 10 Tf 72 700 Td (A) Tj /G gs /F2 10 Tf (B) Tj ET");
    let graph = inspect(&doc);
    let island = graph
        .islands
        .iter()
        .find(|i| i.text == "AB")
        .expect("decoding resumes after the Tf");
    assert!(!island.editable);
    assert_eq!(island.edit_blocker, Some(PdfEditBlocker::MixedTextState));
}

#[test]
fn finding3_gs_without_a_font_entry_does_not_split_the_run() {
    let doc = gs_font_doc(b"BT /F1 10 Tf 72 700 Td (A) Tj /H gs (B) Tj ET");
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "AB");
    assert!(island.editable, "{:?}", island.edit_blocker);
}

#[test]
fn finding10_tj_gap_survives_an_empty_string_and_a_show_operator_boundary() {
    for (label, content) in [
        (
            "empty string",
            &b"BT /F1 10 Tf 72 700 Td [(hello) -333 () (big)] TJ ET"[..],
        ),
        (
            "across Tj",
            &b"BT /F1 10 Tf 72 700 Td [(hello) -333] TJ (big) Tj ET"[..],
        ),
        (
            "across two empty strings",
            &b"BT /F1 10 Tf 72 700 Td [(hello) -200 () -133 () (big)] TJ ET"[..],
        ),
    ] {
        let doc = crate::test_fixtures::tex_style_pdf(false, content);
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "hello big", "{label}");
        assert_eq!(island.edit_blocker, None, "{label}: no positioning seam");
        assert!(island.editable, "{label}");
        assert_eq!(island.gaps.len(), 1, "{label}");
    }
}

#[test]
fn finding10_a_real_positioning_move_still_makes_the_gap_a_positioned_run() {
    // `Td` is relative to the start of the *line*, not to the pen: the move lands "big" where
    // the TJ adjustment would have (25 pt of "hello" + 3.33 pt = 28.33 pt from the line
    // start), so the 3.33 pt gap exists - but a positioning operator ran between the show
    // operators, so the -333 is no longer its provenance.
    let doc = crate::test_fixtures::tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(hello) -333] TJ 28.33 0 Td (big) Tj ET",
    );
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "hello big");
    assert_eq!(island.gaps.len(), 1);
    assert!(!island.editable);
    assert_eq!(island.edit_blocker, Some(PdfEditBlocker::PositionedTextRun));
    assert!(
        island.run.iter().all(|item| item.gap_numbers.is_none()),
        "the gap came from a move, not from the TJ number before it"
    );
}

#[test]
fn td_moves_from_the_line_start_not_from_the_pen() {
    // The old form of the test above, `0 0 Td`, returns to the line start: "big" is drawn on
    // top of "hello", which is two islands, not one run with a gap.
    let doc = crate::test_fixtures::tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(hello) -333] TJ 0 0 Td (big) Tj ET",
    );
    let graph = inspect(&doc);
    let texts: Vec<&str> = graph.islands.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(texts, vec!["hello", "big"]);
}

#[test]
fn finding11_substitution_is_not_promised_across_streams() {
    let doc = custom_page_pdf(
        |d| vec![("F1", helvetica_font(d))],
        &[b"BT /F1 12 Tf 72 700 Td (Hel) Tj", b"(lo) Tj ET"],
        false,
    );
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "Hello");
    assert_eq!(
        island.edit_blocker,
        Some(PdfEditBlocker::SpansAcrossStreams)
    );
    assert!(!island.substitution_editable);

    // One stream: promised (a Td-positioned run is not editable in place, but it can be
    // redrawn in a catalog font).
    let doc = build_pdf(b"BT /F1 12 Tf 72 700 Td (Hel) Tj 18 0 Td (lo) Tj ET");
    let island = &inspect(&doc).islands[0];
    assert!(!island.editable);
    assert!(island.substitution_editable);
}

#[test]
fn finding12_gap_width_is_the_distance_beyond_tc() {
    // 10 pt, Tc 3: "hello" glyphs are 5 pt wide + 3 Tc each; the -333 adjustment adds 3.33 pt
    // beyond the 3 pt of Tc every glyph already advances.
    let doc = crate::test_fixtures::tex_style_pdf(
        false,
        b"BT /F1 10 Tf 3 Tc 72 700 Td [(hello) -333 (big)] TJ ET",
    );
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "hello big");
    assert_eq!(island.gaps.len(), 1);
    assert!(
        (island.gaps[0].width_pt - 3.33).abs() < 0.01,
        "{}",
        island.gaps[0].width_pt
    );
    // No Tc: unchanged.
    let doc = crate::test_fixtures::tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(hello) -333 (big)] TJ ET",
    );
    let island = &inspect(&doc).islands[0];
    assert!((island.gaps[0].width_pt - 3.33).abs() < 0.01);
}

#[test]
fn hostile_cid_widths_and_cmap_ranges_are_bounded() {
    // Unit-level companion of tests/hostile_input.rs: the parsers themselves.
    let doc = Document::with_version("1.7");
    let mut font = Dictionary::new();
    let descendant = dictionary! {
        "W" => vec![
            Object::Integer(4294967295), Object::Integer(4294967295), Object::Integer(500),
            Object::Integer(0), Object::Integer(4294967294), Object::Integer(400),
        ],
    };
    font.set("DescendantFonts", vec![Object::Dictionary(descendant)]);
    let (_, widths, complete) = parse_cid_widths(&doc, &font);
    assert!(widths.len() <= 65_536);
    assert_eq!(widths.get(&1), Some(&400.0));
    assert_eq!(widths.get(&0xFFFF), Some(&400.0));
    assert!(complete, "two ranges are far inside the work budget");
}

/// A font dictionary whose descendant `/W` is `entries` (flattened operands).
fn cid_font_with_w(entries: Vec<Object>) -> Dictionary {
    let mut font = Dictionary::new();
    font.set(
        "DescendantFonts",
        vec![Object::Dictionary(dictionary! { "W" => entries })],
    );
    font
}

#[test]
fn finding8_repeated_full_width_w_ranges_hit_the_work_budget_not_billions_of_insertions() {
    // 40 000 x `0 65535 500` is 2.6 billion insertions if each range is only clamped.
    let doc = Document::with_version("1.7");
    let mut entries = Vec::with_capacity(120_000);
    for _ in 0..40_000 {
        entries.push(Object::Integer(0));
        entries.push(Object::Integer(65535));
        entries.push(Object::Integer(500));
    }
    let (dw, widths, complete) = parse_cid_widths(&doc, &cid_font_with_w(entries));
    assert_eq!(dw, 1000.0);
    assert!(!complete, "the budget ran out, so the table is not exact");
    assert_eq!(widths.len(), 65_536, "what was read is still a valid table");
    assert!(widths.values().all(|w| *w == 500.0));
}

#[test]
fn finding8_array_form_w_repetitions_are_charged_too() {
    // `0 [500 x 60000]` repeated: each entry is under the clamp, the total is not.
    let doc = Document::with_version("1.7");
    let mut entries = Vec::new();
    for _ in 0..40 {
        entries.push(Object::Integer(0));
        entries.push(Object::Array(vec![Object::Integer(500); 60_000]));
    }
    let (_, widths, complete) = parse_cid_widths(&doc, &cid_font_with_w(entries));
    assert!(!complete);
    assert_eq!(widths.len(), 60_000);
}

#[test]
fn finding8_over_budget_w_array_form_stops_at_the_budget_by_construction() {
    // 40 x `0 [500 x 60000]` is 2.4 million assignments. Every assignment is charged before
    // it is made, so the parser performs exactly the budget and stops at the first entry
    // beyond it, without walking the rest of the array.
    let doc = Document::with_version("1.7");
    let mut entries = Vec::new();
    for _ in 0..40 {
        entries.push(Object::Integer(0));
        entries.push(Object::Array(vec![Object::Integer(500); 60_000]));
    }
    let font = cid_font_with_w(entries);
    let (dw, widths, complete, performed) =
        parse_cid_widths_within(&doc, &font, MAX_CID_WIDTH_ASSIGNMENTS);
    assert_eq!(dw, 1000.0);
    assert!(!complete, "the budget ran out, so the table is not exact");
    assert!(performed <= MAX_CID_WIDTH_ASSIGNMENTS);
    assert_eq!(performed, MAX_CID_WIDTH_ASSIGNMENTS);
    assert_eq!(
        widths.len(),
        60_000,
        "the CIDs 0..60000 are the only ones in the array"
    );
}

#[test]
fn a_malformed_w_entry_makes_the_widths_incomplete() {
    // `2 /Bad` is not a range: the widths after it are dropped, so the table is not complete.
    let doc = Document::with_version("1.7");
    let font = cid_font_with_w(vec![
        Object::Integer(1),
        Object::Array(vec![Object::Integer(500)]),
        Object::Integer(2),
        Object::Name(b"Bad".to_vec()),
        Object::Integer(3),
        Object::Integer(4),
        Object::Integer(600),
    ]);
    let (_, widths, complete, _) =
        parse_cid_widths_within(&doc, &font, MAX_CID_WIDTH_ASSIGNMENTS);
    assert!(!complete);
    assert_eq!(widths.get(&1), Some(&500.0));
    assert!(!widths.contains_key(&3));
}

#[test]
fn finding8_a_font_whose_w_array_ran_out_of_budget_is_not_editable() {
    let body: Vec<(u32, i64)> = vec![(1, 600)];
    let mut w: Vec<Object> = Vec::with_capacity(120_000);
    for _ in 0..40_000 {
        w.push(Object::Integer(0));
        w.push(Object::Integer(65535));
        w.push(Object::Integer(500));
    }
    let doc = custom_page_pdf(
        |d| {
            let font = identity_h_font(d, &body, &[(1, 'H')]);
            // Replace the descendant's `/W` with the hostile one.
            let descendant = d
                .get_object(font)
                .expect("type0")
                .as_dict()
                .expect("dict")
                .get(b"DescendantFonts")
                .expect("descendants")
                .as_array()
                .expect("array")[0]
                .as_reference()
                .expect("reference");
            if let Ok(Object::Dictionary(descendant)) = d.get_object_mut(descendant) {
                descendant.set("W", Object::Array(w));
            }
            vec![("F1", font)]
        },
        &[b"BT /F1 12 Tf 72 700 Td <0001> Tj ET"],
        false,
    );
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "H");
    assert!(!island.editable);
    assert_eq!(island.edit_blocker, Some(PdfEditBlocker::MissingMetrics));
}
// -------------------------------------------------------------------------------------
// Second Astra read, 2026-10-11: findings 1, 3, 4 and 2 (inspection side)
// -------------------------------------------------------------------------------------

/// Left-to-right extent of an island's glyph quads in device points.
fn extent(island: &PdfTextIsland) -> f64 {
    let xs = island
        .quads
        .iter()
        .flat_map(|quad| [quad[0], quad[2], quad[4], quad[6]]);
    let (lo, hi) = xs.fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
    hi - lo
}

#[test]
fn finding1_trailing_gaps_move_numbers_out_once_and_respect_the_page_budget() {
    let number = |item: u32| GapNumber {
        operator_index: 0,
        item_index: item,
        value: -100.0,
    };
    let mut gaps = TrailingGaps::with_budget(3);
    gaps.push(number(1));
    gaps.push(number(3));
    assert_eq!(gaps.take().len(), 2);
    assert!(gaps.take().is_empty(), "taking moves the numbers out");

    // The budget is per page, not per gap: one slot was left, the next push is dropped.
    gaps.push(number(5));
    gaps.push(number(7));
    assert!(
        gaps.take().is_empty(),
        "a gap that lost items is reported empty, never partial"
    );
    gaps.push(number(9));
    assert!(gaps.take().is_empty(), "the page budget is spent");

    // A positioning operator clears a pending truncation as well.
    let mut gaps = TrailingGaps::with_budget(1);
    gaps.push(number(1));
    gaps.push(number(2));
    gaps.clear();
    assert!(gaps.numbers.is_empty() && !gaps.truncated);
}

#[test]
fn finding1_empty_strings_leave_every_gap_number_for_the_next_real_string() {
    let doc = crate::test_fixtures::tex_style_pdf(
        false,
        b"BT /F1 10 Tf 72 700 Td [(hello) -100 () -100 () -133 () (big)] TJ ET",
    );
    let island = &inspect(&doc).islands[0];
    assert_eq!(island.text, "hello big");
    assert!(island.editable, "{:?}", island.edit_blocker);
    let numbers = island
        .run
        .iter()
        .find_map(|item| item.gap_numbers.as_ref())
        .expect("the gap keeps its provenance");
    let values: Vec<f64> = numbers.iter().map(|n| n.value).collect();
    assert_eq!(values, vec![-100.0, -100.0, -133.0]);
}

#[test]
fn finding3_q_restores_the_text_state_parameters_but_not_the_text_matrix() {
    // Before the q: F1 at 10 pt, Tc 2, Tw 3, Tz 50, TL 14, Ts 5. Inside it F2 at 20 pt and
    // other values. The reviewer's case: F1 maps 67 -> C, F2 maps 67 -> Z.
    let doc = gs_font_doc(
        b"BT /F1 10 Tf 2 Tc 3 Tw 50 Tz 14 TL 5 Ts 1 Tr ET \
          q BT /F2 20 Tf 9 Tc 8 Tw 100 Tz 7 TL 1 Ts 0 Tr ET Q \
          BT 72 700 Td T* (C) Tj ET",
        );
        let graph = inspect(&doc);
        let island = graph
            .islands
            .iter()
            .find(|island| !island.text.is_empty())
            .expect("a decoded island");
        assert_eq!(island.appearance.font_id, "F1", "Q restores Tf's font");
        assert_eq!(island.text, "C", "decoded through F1, not F2 (67 -> Z)");
        let layout = island.layout.expect("layout");
        assert_eq!(layout.font_size, 10.0);
        assert_eq!(layout.char_spacing, 2.0);
        assert_eq!(layout.word_spacing, 3.0);
        assert_eq!(layout.horizontal_scale, 0.5);
        // T* moves down by the restored TL (14), not the inner one (7).
        assert_eq!(island.baseline[1], 686.0);
        // Ts 5 lifts the glyph box: bottom edge = 686 - 0.25 * 10 + 5.
        assert!((island.quads[0][1] - (686.0 - 2.5 + 5.0)).abs() < 1e-9);

        // The text matrix is not part of the graphics state: the pen carries on past the Q.
        let doc = gs_font_doc(b"BT /F1 10 Tf 72 700 Td (A) Tj q (B) Tj Q (C) Tj ET");
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "ABC");
        let lefts: Vec<f64> = island.quads.iter().map(|quad| quad[0]).collect();
        assert_eq!(lefts, vec![72.0, 77.0, 82.0]);
    }

    #[test]
    fn finding3_an_unmatched_q_is_ignored_and_a_font_set_inside_q_does_not_leak() {
        // Code 67 is C in F1 and Z in F2. The Q at the very start has nothing to restore.
        let doc = gs_font_doc(
            b"Q BT /F1 10 Tf 72 700 Td (A) Tj ET q BT /F2 10 Tf ET Q BT 82 700 Td (C) Tj ET",
        );
        let graph = inspect(&doc);
        assert!(graph.islands.iter().any(|island| island.text.contains('C')));
        assert!(graph
            .islands
            .iter()
            .all(|island| !island.text.contains('Z')));
    }

    #[test]
    fn graphics_state_nesting_beyond_the_cap_is_malformed_content_not_an_unbounded_stack() {
        let deep = "q ".repeat(MAX_GRAPHICS_STATE_DEPTH + 1);
        let doc = build_pdf(deep.as_bytes());
        assert!(matches!(
            walk_page_graph(&doc, "test-sha", 1),
            Err(PdfEditError::MalformedContent)
        ));

        // Balanced, and well past anything a producer writes, still walks.
        let mut content = "q ".repeat(1_000).into_bytes();
        content.extend_from_slice(b"BT /F1 12 Tf 72 700 Td (Hi) Tj ET ");
        content.extend_from_slice("Q ".repeat(1_000).as_bytes());
        let graph = inspect(&build_pdf(&content));
        assert_eq!(graph.islands[0].text, "Hi");
    }

    #[test]
    fn finding4_word_spacing_applies_to_code_32_whatever_it_decodes_to() {
        // Code 32 is the letter x here. Tw 10 moves the pen 10 pt past it, so the island is
        // 5 + (5 + 10) + 5 = 25 pt wide (the old reader said 15), and the jump is not a gap.
        let doc = custom_page_pdf(
            |d| vec![("F1", crate::test_fixtures::code_32_letter_font(d))],
            &[b"BT /F1 10 Tf 10 Tw 72 700 Td (a b) Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "axb");
        assert!((extent(island) - 25.0).abs() < 1e-9, "{}", extent(island));
        assert!(island.gaps.is_empty(), "the Tw jump is not a word gap");
        assert!(island.editable, "{:?}", island.edit_blocker);
        let flags: Vec<bool> = island.run.iter().map(|item| item.word_space).collect();
        assert_eq!(flags, vec![false, true, false]);
    }

    #[test]
    fn finding4_a_space_reached_through_another_code_takes_no_word_spacing() {
        // The space is code 5. Tw applies to code 32 only, so the island is 5 + 2.5 + 5 = 12.5 pt
        // (the old reader added Tw because the character was a space).
        let doc = custom_page_pdf(
            |d| vec![("F1", crate::test_fixtures::code_5_space_font(d))],
            &[b"BT /F1 10 Tf 10 Tw 72 700 Td <610562> Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "a b");
        assert!((extent(island) - 12.5).abs() < 1e-9, "{}", extent(island));
        assert!(island.run.iter().all(|item| !item.word_space));
    }

    #[test]
    fn finding4_multi_byte_codes_never_take_word_spacing() {
        // CID 32 maps to a space in an Identity-H font; Tw is for single-byte code 32 only.
        let doc = custom_page_pdf(
            |d| {
                vec![(
                    "F1",
                    identity_h_font(
                        d,
                        &[(1, 500), (32, 250), (2, 500)],
                        &[(1, 'A'), (32, ' '), (2, 'B')],
                    ),
                )]
            },
            &[b"BT /F1 10 Tf 10 Tw 72 700 Td <000100200002> Tj ET"],
            false,
        );
        let island = &inspect(&doc).islands[0];
        assert_eq!(island.text, "A B");
        assert!((extent(island) - 12.5).abs() < 1e-9, "{}", extent(island));
    }

    #[test]
    fn finding4_single_byte_code_32_still_takes_word_spacing_when_it_is_a_space() {
        let graph = inspect(&build_pdf(b"BT /F1 10 Tf 10 Tw 72 700 Td (a b) Tj ET"));
        let island = &graph.islands[0];
        assert_eq!(island.text, "a b");
        // a 5.56 + space 2.78 + Tw 10 + b 5.56 (Helvetica: 556, 278, 556).
        assert!((extent(island) - (5.56 + 2.78 + 10.0 + 5.56)).abs() < 1e-9);
        assert!(island.run[1].word_space);
    }

    #[cfg(feature = "edit")]
    #[test]
    fn finding4_encoded_runs_charge_word_spacing_by_code() {
        let doc = custom_page_pdf(
            |d| vec![("F1", crate::test_fixtures::code_32_letter_font(d))],
            &[b"BT /F1 10 Tf 72 700 Td (aab) Tj ET"],
            false,
        );
        let page_id = *doc.get_pages().get(&1).expect("page");
        let run = encode_for_font(&doc, page_id, "F1", "axb")
            .ok()
            .expect("encodes");
        assert_eq!(run.bytes, vec![97, 32, 98]);
        assert!(!run.word_space_at(0) && run.word_space_at(1) && !run.word_space_at(2));
        assert!(!run.ends_with_word_space());
        // widths 15 + Tc 0 + Tw 10 after the middle code; nothing after the last glyph.
        assert!((run.advance(10.0, 0.0, 10.0, 1.0) - 25.0).abs() < 1e-9);
        let lone = encode_for_font(&doc, page_id, "F1", "x")
            .ok()
            .expect("encodes");
        assert!(lone.ends_with_word_space());
    }

    #[test]
    fn finding2_the_resource_fingerprint_reads_inherited_resources_and_notices_a_hidden_font() {
        let doc = crate::test_fixtures::inherited_resources_pdf(
            b"BT /F1 12 Tf 72 700 Td (Existing) Tj ET",
        );
        let before = resource_fingerprint(&doc).expect("fingerprint");
        let names: Vec<(&[u8], &[u8])> = before[&1]
            .keys()
            .map(|(category, name)| (category.as_slice(), name.as_slice()))
            .collect();
        assert_eq!(
            names,
            vec![(&b"Font"[..], &b"F1"[..]), (&b"XObject"[..], &b"Im1"[..])]
        );
        assert!(resources_preserved(&before, &before));

        // What the old composer wrote: page-local resources holding only the new font.
        let mut hidden = doc.clone();
        let page_id = *hidden.get_pages().get(&1).expect("page");
        let font = *hidden
            .objects
            .keys()
            .next()
            .expect("an object to point the new font at");
        if let Ok(Object::Dictionary(page)) = hidden.get_object_mut(page_id) {
            page.set(
                "Resources",
                dictionary! { "Font" => dictionary! { "VREdit1" => font } },
            );
        }
        assert!(!resources_preserved(
            &before,
            &resource_fingerprint(&hidden).expect("fingerprint")
        ));

        // Adding a font next to the inherited ones is fine.
        let mut added = doc.clone();
        let page_id = *added.get_pages().get(&1).expect("page");
        let pages_resources = {
            let parent = added
                .get_object(page_id)
                .expect("page")
                .as_dict()
                .expect("dict")
                .get(b"Parent")
                .expect("parent")
                .as_reference()
                .expect("reference");
            added
                .get_object(parent)
                .expect("pages")
                .as_dict()
                .expect("dict")
                .get(b"Resources")
                .expect("resources")
                .as_dict()
                .expect("dict")
                .clone()
        };
        let mut resources = pages_resources;
        let mut fonts = resources
            .get(b"Font")
            .expect("fonts")
            .as_dict()
            .expect("dict")
            .clone();
        fonts.set("VREdit1", font);
        resources.set("Font", Object::Dictionary(fonts));
        if let Ok(Object::Dictionary(page)) = added.get_object_mut(page_id) {
            page.set("Resources", Object::Dictionary(resources));
        }
        assert!(resources_preserved(
            &before,
            &resource_fingerprint(&added).expect("fingerprint")
        ));
    }

    // -----------------------------------------------------------------------------------
    // Fourth Astra read, 2026-10-11: findings 9, 10 and 11
    // -----------------------------------------------------------------------------------

    #[test]
    fn finding9_a_removed_glyphs_pen_number_reproduces_its_step_bit_for_bit() {
        // Whole-number widths with Tc and Tw at zero (the usual case) come back as integers whose
        // walker step equals the glyph's own advance exactly.
        for (width, size) in [(667.0, 12.0), (722.0, 11.0), (278.0, 9.5), (556.0, 10.0)] {
            let advance = width / 1000.0 * size;
            let number = pen_adjustment(advance, size).expect("expressible");
            assert_eq!(number, -width);
            assert_eq!(-(number / 1000.0) * size, advance);
        }
        // A Tc folded into the advance is not a whole number but is still reproduced closely.
        let advance = 556.0 / 1000.0 * 12.0 + 0.3;
        let number = pen_adjustment(advance, 12.0).expect("expressible");
        assert!((-(number / 1000.0) * 12.0 - advance).abs() < 1e-5);
        // No font size, no way to say it.
        assert_eq!(pen_adjustment(5.0, 0.0), None);
        assert_eq!(pen_adjustment(f64::NAN, 12.0), None);
    }

    /// The objects `Content::decode` built: each operation, each operand, and the items of every
    /// array and dictionary operand.
    fn objects_built(content: &Content) -> usize {
        fn count(object: &Object) -> usize {
            match object {
                Object::Array(items) => 1 + items.iter().map(count).sum::<usize>(),
                Object::Dictionary(dict) => 1 + dict.iter().map(|(_, v)| count(v)).sum::<usize>(),
                _ => 1,
            }
        }
        content
            .operations
            .iter()
            .map(|op| 1 + op.operands.iter().map(count).sum::<usize>())
            .sum()
    }

    #[test]
    fn finding14_the_parser_never_builds_more_objects_than_it_has_bytes() {
        // The charge is one token per byte, so it is only sound if no input makes the parser build
        // more objects than bytes. These parse, and the count is checked.
        let parses: [&[u8]; 6] = [
            b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET",
            b"[(a)(b)(c)]TJ",
            b"q q q Q Q Q",
            b"/A/B/C gs",
            b"<< /MCID 0 >> BDC EMC",
            b"(x)'(y)'",
        ];
        for sample in parses {
            let parsed = Content::decode(sample).expect("parses");
            let objects = objects_built(&parsed);
            assert!(
                objects <= sample.len(),
                "{:?}: {objects} objects from {} bytes",
                String::from_utf8_lossy(sample),
                sample.len()
            );
        }
        // Operands and operators with no whitespace between them (the shape the old run-counting
        // bound saw as one token), signs, nested containers and bare names. Whether the parser
        // accepts each is the parser's business; what it builds, if anything, is counted.
        let hostile: [&[u8]; 7] = [
            b"0q0q0q0q0q0q0q0q",
            b"-1q+2Q.5q-.5Q",
            b"[0][0]Q[0][0]q",
            b"[[0]]Q[[1]]q",
            b"()()()()Tj",
            b"/A/B/C/D/E/F",
            b"<</A 0/B[1 2]>>BDC",
        ];
        for sample in hostile {
            if let Ok(parsed) = Content::decode(sample) {
                assert!(
                    objects_built(&parsed) <= sample.len(),
                    "{:?}",
                    String::from_utf8_lossy(sample)
                );
            }
        }
    }

    #[test]
    fn finding14_adjacent_operands_and_operators_are_charged_by_the_byte_before_parsing() {
        // `0q` repeated is an operand and an operator per two bytes with no whitespace: a count of
        // runs of regular characters saw one run for the whole stream and let it through.
        let units: [&[u8]; 5] = [b"0q", b"-1q", b"[0]Q", b"()Tj", b"/A/B"];
        for unit in units {
            let flood = unit.repeat(MAX_CONTENT_TOKENS_PER_PAGE / unit.len() + 1);
            assert!(flood.len() > MAX_CONTENT_TOKENS_PER_PAGE);
            for strict in [false, true] {
                assert!(
                    matches!(
                        ContentBudget::new().parse(&flood, strict),
                        Err(PdfEditError::MalformedContent)
                    ),
                    "{:?} strict={strict}",
                    String::from_utf8_lossy(unit)
                );
            }
        }
        // Within the page, what is parsed is charged byte for byte, whatever the parser made of it.
        let mut budget = ContentBudget::new();
        let _ = budget.parse(&b"0q".repeat(10), false);
        assert_eq!(budget.tokens, MAX_CONTENT_TOKENS_PER_PAGE - 20);
    }

    #[test]
    fn finding10_the_content_budget_charges_every_listing_and_refuses_before_parsing() {
        let mut budget = ContentBudget::new();
        let flood = "1 ".repeat(MAX_CONTENT_TOKENS_PER_PAGE + 1);
        assert!(matches!(
            budget.parse(flood.as_bytes(), false),
            Err(PdfEditError::MalformedContent)
        ));

        // The same stream, listed repeatedly, is charged each time.
        let mut doc = Document::with_version("1.7");
        let id = doc.add_object(Stream::new(
            dictionary! {},
            vec![b' '; MAX_PAGE_CONTENT_BYTES / 4 + 1],
        ));
        let mut budget = ContentBudget::new();
        let mut decoded = 0;
        while budget.decode_stream(&doc, id).is_ok() {
            decoded += 1;
            assert!(
                decoded <= 4,
                "the page budget never lets a fifth listing through"
            );
        }
        assert_eq!(decoded, 3);
    }

    #[test]
    fn a_stream_ending_in_operands_is_read_and_one_ending_in_anything_else_is_refused() {
        // `/Artifact <</MCID 0>>` are the operands of a `BDC` the next stream holds (the IRS forms
        // cut their pages' `/Contents` there); the strict parser alone refuses such a stream.
        let cut: &[u8] = b"q /Artifact <</MCID 0>> ";
        assert!(Content::decode_strict(cut).is_err());
        let mut doc = Document::with_version("1.7");
        let mut add = |bytes: &[u8]| doc.add_object(Stream::new(dictionary! {}, bytes.to_vec()));
        let cut_id = add(cut);
        let clean_id = add(b"q Q");
        let open_string = add(b"q (open");
        let open_array = add(b"q [ (a) 20 ");
        let stray_byte = add(b"q \x01 Q");

        // Read: the stream's own operations, without the operator appended to close it, charged
        // for both parses (the refused one and the closed one).
        let mut budget = ContentBudget::new();
        let operators: Vec<String> = budget
            .content_to_read(&doc, cut_id)
            .expect("operands at the end are read")
            .operations
            .into_iter()
            .map(|op| op.operator)
            .collect();
        assert_eq!(operators, ["q"]);
        assert_eq!(
            budget.tokens,
            MAX_CONTENT_TOKENS_PER_PAGE - (cut.len() + (cut.len() + OPERANDS_CLOSER.len()))
        );

        // A stream that parses as it stands is charged once and is read as before.
        let mut budget = ContentBudget::new();
        let operators: Vec<String> = budget
            .content_to_read(&doc, clean_id)
            .expect("a clean stream is read")
            .operations
            .into_iter()
            .map(|op| op.operator)
            .collect();
        assert_eq!(operators, ["q", "Q"]);
        assert_eq!(budget.tokens, MAX_CONTENT_TOKENS_PER_PAGE - 3);

        // Nothing but operands is allowed after the last operation: a string or array left open,
        // or a byte that is no token, still fails.
        for refused in [open_string, open_array, stray_byte] {
            assert!(matches!(
                ContentBudget::new().content_to_read(&doc, refused),
                Err(PdfEditError::MalformedContent)
            ));
        }

        // The second parse is charged before it allocates: a page with less left than it needs is
        // refused, not read for free.
        let mut budget = ContentBudget::new();
        budget.tokens = cut.len() + 1;
        assert!(matches!(
            budget.content_to_read(&doc, cut_id),
            Err(PdfEditError::MalformedContent)
        ));
    }

    #[test]
    fn finding11_an_operand_past_the_glyph_budget_is_refused_before_anything_is_reserved() {
        let budget = DecodeBudget {
            glyphs: 10,
            bytes: 1 << 20,
        };
        assert!(budget.ensure_glyphs(10).is_ok());
        assert!(matches!(
            budget.ensure_glyphs(11),
            Err(PdfEditError::TextOverflow)
        ));
    }

    #[test]
    fn finding10_the_fingerprint_is_refused_not_truncated_past_its_bound() {
        // One shared /Resources of 70 000 names inherited by 40 pages is 2.8 million entries.
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let mut fonts = Dictionary::new();
        for n in 0..70_000 {
            fonts.set(format!("F{n}"), Object::Dictionary(Dictionary::new()));
        }
        let mut kids = Vec::new();
        for _ in 0..40 {
            let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id });
            kids.push(Object::Reference(page));
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => kids,
                "Count" => 40,
                "Resources" => dictionary! { "Font" => Object::Dictionary(fonts) },
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        assert!(matches!(
            resource_fingerprint(&doc),
            Err(PdfEditError::MalformedContent)
        ));
    }
