//! The plain text of a PDF, page by page, for a reader that shows or searches it.
//!
//! It runs the page graph's own walker, so the text comes from the operators a page really shows,
//! through the fonts they name, and never from bytes that merely look like text. Unlike the page
//! graph it also follows the form XObjects a page paints. One document has one content budget for
//! all its pages, and one page has one font and text budget for itself and all its forms.
use super::*;

// Deepest nesting of forms that is followed; shared with the scanner and the optimizer.
use crate::scan::MAX_FORM_DEPTH;
/// Most times one page may paint a form.
const MAX_FORMS_PER_PAGE: usize = 4096;

/// Why a document or page gives no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PdfTextError {
    /// Refused even when it opens without a password.
    #[error("encrypted PDF is not supported")]
    Encrypted,
    #[error("PDF is malformed, has no such page, or is over the read limits")]
    Unreadable,
}

/// One page's text, in the order the page shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageText {
    pub text: String,
    /// The page may show text that is not in `text`: its font gives no characters, it is in a form
    /// past the limits, or the page's operators are damaged.
    pub incomplete: bool,
}

/// An open document whose pages can be read as text.
pub struct PdfTextReader {
    doc: Document,
    pages: BTreeMap<u32, ObjectId>,
    budget: ContentBudget,
}

impl PdfTextReader {
    pub fn open(bytes: &[u8]) -> Result<PdfTextReader, PdfTextError> {
        let doc = load_pdf(bytes).map_err(|error| match error {
            lopdf::Error::Decryption(_)
            | lopdf::Error::InvalidPassword
            | lopdf::Error::UnsupportedSecurityHandler(_) => PdfTextError::Encrypted,
            _ => PdfTextError::Unreadable,
        })?;
        if doc.was_encrypted() || doc.trailer.has(b"Encrypt") {
            return Err(PdfTextError::Encrypted);
        }
        let pages = doc.get_pages();
        if pages.is_empty() {
            return Err(PdfTextError::Unreadable);
        }
        Ok(PdfTextReader {
            doc,
            pages,
            budget: ContentBudget::new(),
        })
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// The text of page `number` (1-based).
    pub fn page(&mut self, number: u32) -> Result<PageText, PdfTextError> {
        let page_id = *self.pages.get(&number).ok_or(PdfTextError::Unreadable)?;
        let mut walk = TextWalk {
            doc: &self.doc,
            budget: &mut self.budget,
            font_budget: PageFontBudget::for_text(),
            page: number,
            open_forms: Vec::new(),
            form_scopes: HashMap::new(),
            forms_left: MAX_FORMS_PER_PAGE,
            pen: None,
            out: PageText::default(),
        };
        walk.page(page_id).map_err(|_| PdfTextError::Unreadable)?;
        Ok(walk.out)
    }
}

/// What the names in one content stream stand for.
struct Scope<'a> {
    resources: Option<&'a Dictionary>,
    fonts: HashMap<Vec<u8>, Rc<BuiltFont>>,
    ext_gstates: HashMap<Vec<u8>, bool>,
}

impl PageFontBudget {
    fn for_text() -> PageFontBudget {
        PageFontBudget {
            guess_widths: true,
            ..PageFontBudget::new()
        }
    }
}

/// Where the last glyph left the pen, measured along and across its own baseline, so that rotated
/// text reads as any other.
struct Pen {
    axis: (f64, f64),
    along: f64,
    across: f64,
    em: f64,
}

struct TextWalk<'a, 'b> {
    doc: &'a Document,
    budget: &'b mut ContentBudget,
    font_budget: PageFontBudget,
    page: u32,
    /// The forms being read now, outermost first.
    open_forms: Vec<ObjectId>,
    form_scopes: HashMap<ObjectId, Rc<Scope<'a>>>,
    forms_left: usize,
    pen: Option<Pen>,
    out: PageText,
}

impl<'a> TextWalk<'a, '_> {
    fn page(&mut self, page_id: ObjectId) -> Result<(), PdfEditError> {
        let doc = self.doc;
        let page_dict = doc
            .get_object(page_id)
            .and_then(Object::as_dict)
            .map_err(|_| PdfEditError::MalformedContent)?;
        if !page_dict.has(b"Contents") {
            return Ok(());
        }
        let resources = page_resources(doc, page_dict);
        let scope = Rc::new(Scope {
            resources,
            fonts: page_fonts(doc, page_id, &mut self.font_budget),
            ext_gstates: ext_gstates(doc, resources),
        });
        self.content(&page_content_stream_ids(doc, page_id)?, &scope)
    }

    /// Reads `streams` as the one content stream they make up, and each form in its place.
    fn content(&mut self, streams: &[ObjectId], scope: &Rc<Scope<'a>>) -> Result<(), PdfEditError> {
        let mut state = WalkState::new();
        let mut segment = Vec::new();
        for op in self.operations(streams)? {
            let form = painted_form(self.doc, &op, scope.resources);
            segment.push(op);
            if let Some((id, form)) = form {
                state = self.segment(std::mem::take(&mut segment), scope, state)?;
                self.form(id, form, scope)?;
            }
        }
        self.segment(segment, scope, state)?;
        Ok(())
    }

    fn operations(
        &mut self,
        streams: &[ObjectId],
    ) -> Result<Vec<lopdf::content::Operation>, PdfEditError> {
        let mut bytes = Vec::new();
        for id in streams {
            bytes.extend(self.budget.decode_stream(self.doc, *id)?);
            bytes.push(b'\n');
        }
        let before_strict = self.budget.tokens;
        if let Ok(content) = self.budget.parse(&bytes, true) {
            return Ok(content.operations);
        }
        // The retry is the same bytes: refund the failed strict attempt so they are charged once.
        self.budget.tokens = before_strict;
        // The lenient parser stops at the damage and does not say so.
        self.out.incomplete = true;
        Ok(self.budget.parse(&bytes, false)?.operations)
    }

    fn form(
        &mut self,
        id: ObjectId,
        form: &'a Dictionary,
        painter: &Rc<Scope<'a>>,
    ) -> Result<(), PdfEditError> {
        // A form that paints itself, directly or through another, shows nothing new.
        if self.open_forms.contains(&id) {
            return Ok(());
        }
        if self.open_forms.len() >= MAX_FORM_DEPTH || self.forms_left == 0 {
            self.out.incomplete = true;
            return Ok(());
        }
        self.forms_left -= 1;
        let scope = self.form_scope(id, form, painter);
        self.open_forms.push(id);
        // A form has its own coordinates: no line runs into it or out of it.
        self.pen = None;
        self.content(&[id], &scope)?;
        self.pen = None;
        self.open_forms.pop();
        Ok(())
    }

    /// A form's own resources, built once for a page, or its painter's when it has none.
    fn form_scope(
        &mut self,
        id: ObjectId,
        form: &'a Dictionary,
        painter: &Rc<Scope<'a>>,
    ) -> Rc<Scope<'a>> {
        if let Some(scope) = self.form_scopes.get(&id) {
            return Rc::clone(scope);
        }
        let doc = self.doc;
        let resources = form
            .get(b"Resources")
            .ok()
            .and_then(|o| deref_obj(doc, o))
            .and_then(|o| o.as_dict().ok());
        if resources.is_none() {
            return Rc::clone(painter);
        }
        let scope = Rc::new(Scope {
            resources,
            fonts: build_fonts(doc, resource_fonts(doc, resources), &mut self.font_budget),
            ext_gstates: ext_gstates(doc, resources),
        });
        self.form_scopes.insert(id, Rc::clone(&scope));
        scope
    }

    fn segment(
        &mut self,
        operations: Vec<lopdf::content::Operation>,
        scope: &Scope<'a>,
        state: WalkState,
    ) -> Result<WalkState, PdfEditError> {
        let mut glyphs = Vec::new();
        let mut rejections = Vec::new();
        let mut spacing = HashMap::new();
        // Only the page graph needs to know which stream a glyph came from.
        let stream = PageStream {
            contents_index: 0,
            stream_ref: (0, 0),
        };
        let state = walk_stream(
            &stream,
            &Content { operations },
            self.page,
            "",
            &scope.fonts,
            &scope.ext_gstates,
            state,
            &mut glyphs,
            &mut Vec::new(),
            &mut rejections,
            &mut spacing,
        )?;
        self.out.incomplete |= !rejections.is_empty();
        for glyph in &glyphs {
            let scale = spacing
                .get(&glyph_spacing_key(&glyph.source))
                .map_or(1.0, |spacing| spacing.horizontal_scale);
            self.show(glyph, scale);
        }
        Ok(state)
    }

    /// Appends one glyph: after a space when the pen moved on along the same line, on a new line
    /// when it left the line.
    fn show(&mut self, glyph: &PositionedGlyph, horizontal_scale: f64) {
        self.out.incomplete |= glyph.unicode.is_empty();
        let (a, b) = glyph_axis(glyph);
        let unit = a.hypot(b);
        let axis = (a / unit, b / unit);
        let (x, y) = glyph.origin;
        let along = x * axis.0 + y * axis.1;
        let across = y * axis.0 - x * axis.1;
        let em = glyph_em(glyph);
        let text = &mut self.out.text;
        match &self.pen {
            Some(pen)
                if pen.axis.0 * axis.0 + pen.axis.1 * axis.1 > 0.99
                    && (across - pen.across).abs() <= 0.5 * em.max(pen.em) =>
            {
                let gap = along - pen.along;
                if !(-0.25 * em..GAP_SPACE_EM * em).contains(&gap)
                    && !text.ends_with(char::is_whitespace)
                    && !glyph.unicode.starts_with(char::is_whitespace)
                {
                    text.push(' ');
                }
            }
            _ if text.is_empty() || text.ends_with('\n') => {}
            _ => text.push('\n'),
        }
        text.push_str(&glyph.unicode);
        self.pen = Some(Pen {
            axis,
            along: along + glyph.pen_advance * horizontal_scale * unit,
            across,
            em,
        });
    }
}

/// The form XObject `op` paints, when it is a `Do` of one.
fn painted_form<'a>(
    doc: &'a Document,
    op: &lopdf::content::Operation,
    resources: Option<&'a Dictionary>,
) -> Option<(ObjectId, &'a Dictionary)> {
    if op.operator != "Do" {
        return None;
    }
    let name = op.operands.first()?.as_name().ok()?;
    let xobjects = deref_obj(doc, resources?.get(b"XObject").ok()?)?
        .as_dict()
        .ok()?;
    let id = xobjects.get(name).ok()?.as_reference().ok()?;
    let dict = &doc.get_object(id).ok()?.as_stream().ok()?.dict;
    let subtype = dict.get(b"Subtype").ok()?.as_name().ok()?;
    (subtype == b"Form").then_some((id, dict))
}

/// The font dictionaries `resources` names.
fn resource_fonts<'a>(
    doc: &'a Document,
    resources: Option<&'a Dictionary>,
) -> BTreeMap<Vec<u8>, &'a Dictionary> {
    let fonts = resources
        .and_then(|r| r.get(b"Font").ok())
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok());
    let mut out = BTreeMap::new();
    for (name, font) in fonts.into_iter().flat_map(|fonts| fonts.iter()) {
        if let Some(font) = deref_obj(doc, font).and_then(|o| o.as_dict().ok()) {
            out.insert(name.clone(), font);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{custom_page_pdf, helvetica_font};
    use lopdf::{dictionary, EncryptionState, EncryptionVersion, Permissions, Stream};

    /// Shows a line, paints the form, and shows another line.
    fn page_with_a_form() -> Document {
        page(
            &[b"BT /F1 12 Tf 72 700 Td (Before) Tj ET /Fm0 Do BT /F1 12 Tf 72 600 Td [(Af) -20 (ter)] TJ ET"],
        )
    }

    /// A page of `streams` with Helvetica as `F1` and, as `Fm0`, a form with a font and text of its
    /// own. The form paints itself, and holds a string no operator shows.
    fn page(streams: &[&[u8]]) -> Document {
        let mut doc = custom_page_pdf(|doc| vec![("F1", helvetica_font(doc))], streams, false);
        let font = helvetica_font(&mut doc);
        let form = doc.new_object_id();
        let content = b"BT /G1 12 Tf 10 10 Td (In a form) Tj ET /Self Do /X (not shown) pop";
        let resources = dictionary! {
            "Font" => dictionary! { "G1" => font },
            "XObject" => dictionary! { "Self" => form },
        };
        let dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Resources" => resources,
        };
        doc.objects
            .insert(form, Object::Stream(Stream::new(dict, content.to_vec())));
        let page = doc.get_pages()[&1];
        let resources = doc
            .get_dictionary(page)
            .and_then(|page| page.get(b"Resources"))
            .and_then(Object::as_reference)
            .unwrap();
        doc.get_object_mut(resources)
            .and_then(Object::as_dict_mut)
            .unwrap()
            .set("XObject", dictionary! { "Fm0" => form });
        doc
    }

    fn saved(doc: &mut Document) -> Vec<u8> {
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn text_is_what_the_page_and_its_forms_show_in_order() {
        let mut reader = PdfTextReader::open(&saved(&mut page_with_a_form())).unwrap();
        assert_eq!(reader.page_count(), 1);
        let page = reader.page(1).unwrap();
        assert_eq!(page.text, "Before\nIn a form\nAfter");
        assert!(!page.incomplete);
        assert_eq!(reader.page(2), Err(PdfTextError::Unreadable));
    }

    #[test]
    fn every_shown_string_is_read_or_the_page_says_so() {
        let cases: [(&[&[u8]], &str, bool); 8] = [
            // Turned a quarter: one line, not one letter a line.
            (
                &[b"BT /F1 12 Tf 0 1 -1 0 500 100 Tm (Hello) Tj ET"],
                "Hello",
                false,
            ),
            // Helvetica names no widths here, and the built-in table has none for a quote.
            (&[b"BT /F1 12 Tf 72 700 Td (don't) Tj ET"], "don't", false),
            // Letters set apart by `Tc` are one word; a jump along the line is not.
            (
                &[b"BT /F1 12 Tf 5 Tc 72 700 Td (Wide) Tj ET"],
                "Wide",
                false,
            ),
            (
                &[b"BT /F1 12 Tf 72 700 Td (A) Tj 100 0 Td (B) Tj ET"],
                "A B",
                false,
            ),
            // An operator may stand in the stream after its operand's.
            (&[b"BT /F1 12 Tf 72 700 Td (Hi)", b"Tj ET"], "Hi", false),
            (&[b"/Fm0 Do /Fm0 Do"], "In a form\nIn a form", false),
            (
                &[b"BT /F1 12 Tf 72 700 Td (Seen) Tj ] (lost) Tj ET"],
                "Seen",
                true,
            ),
            (&[b"BT /None 12 Tf (lost) Tj ET"], "", true),
        ];
        for (streams, text, incomplete) in cases {
            let mut reader = PdfTextReader::open(&saved(&mut page(streams))).unwrap();
            let expected = PageText {
                text: text.to_string(),
                incomplete,
            };
            assert_eq!(reader.page(1), Ok(expected), "{text}");
        }
    }

    #[test]
    fn an_encrypted_document_is_refused_as_encrypted() {
        for user_password in ["", "secret"] {
            let mut doc = page_with_a_form();
            let id = Object::string_literal("0123456789abcdef");
            doc.trailer.set("ID", vec![id.clone(), id]);
            let state = EncryptionState::try_from(EncryptionVersion::V2 {
                document: &doc,
                owner_password: "owner",
                user_password,
                key_length: 128,
                permissions: Permissions::all(),
            })
            .unwrap();
            doc.encrypt(&state).unwrap();
            let refused = PdfTextReader::open(&saved(&mut doc)).err();
            assert_eq!(refused, Some(PdfTextError::Encrypted), "{user_password:?}");
        }
    }

    #[test]
    fn all_pages_draw_on_one_content_budget() {
        let mut reader = PdfTextReader::open(&saved(&mut page_with_a_form())).unwrap();
        let reads = (0..).take_while(|_| {
            reader.budget.tokens = reader.budget.tokens.min(400);
            reader.page(1).is_ok()
        });
        assert_eq!(reads.count(), 2);
    }

    #[test]
    fn a_page_and_its_forms_draw_on_one_text_budget() {
        let doc = page_with_a_form();
        // "Before" and "After" are 11 characters, "In a form" is 9.
        for (glyphs, fits) in [(20, true), (19, false)] {
            let mut budget = ContentBudget::new();
            let mut walk = TextWalk {
                doc: &doc,
                budget: &mut budget,
                font_budget: PageFontBudget::for_text(),
                page: 1,
                open_forms: Vec::new(),
                form_scopes: HashMap::new(),
                forms_left: MAX_FORMS_PER_PAGE,
                pen: None,
                out: PageText::default(),
            };
            let limit = DecodeBudget { glyphs, bytes: 64 };
            walk.font_budget.decode.0.set(limit);
            assert_eq!(walk.page(doc.get_pages()[&1]).is_ok(), fits, "{glyphs}");
        }
    }
}
