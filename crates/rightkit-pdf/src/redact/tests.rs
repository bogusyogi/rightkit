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
