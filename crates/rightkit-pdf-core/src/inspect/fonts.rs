//! Page fonts: decoding, re-encoding, widths and ToUnicode maps.

use super::*;

/// Fully owned per-font decode/metrics table, built once per page from its `/Resources/Font`
/// dictionary. Implements [`TextStateFont`] so the walker can decode `Tj`/`TJ` operands and
/// compute advances without holding any borrow into `Document`.
pub(super) struct BuiltFont {
    pub(super) id: String,
    /// 1 for simple (Type1/TrueType/MMType1) fonts, 2 for Identity-H CID fonts. No other
    /// codespace is supported (§7.3: LTR-only, current scope).
    pub(super) code_width: u8,
    pub(super) default_width_1000: f64,
    pub(super) widths_1000: HashMap<u32, f64>,
    /// Reject codes absent from an explicit or authoritative fallback table instead of emitting
    /// a guessed or zero-width editable quad.
    pub(super) reject_missing_metrics: bool,
    pub(super) unicode: HashMap<u32, String>,
    /// The one re-encodability decision for this font: `Ok` when replacement text can be written
    /// through it (every usable code, exactly reversible from data in the file), `Err` with the
    /// typed reason when it can never be. The page graph's `editable` flag and the composer's
    /// `ExactOperandPatch` both read this field, so they cannot disagree.
    pub(super) reverse: Result<ReverseTable, PdfEditBlocker>,
    /// The page's shared decode budget (glyph count and decoded Unicode bytes).
    pub(super) budget: SharedDecodeBudget,
}

impl std::fmt::Debug for BuiltFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuiltFont")
            .field("id", &self.id)
            .field("code_width", &self.code_width)
            .finish()
    }
}

impl TextStateFont for BuiltFont {
    fn id(&self) -> &str {
        &self.id
    }

    fn decode_show_operand(&self, operand: &Object) -> Result<Vec<DecodedGlyph>, PdfEditError> {
        let Object::String(bytes, _fmt) = operand else {
            return Err(PdfEditError::MalformedContent);
        };
        let width = self.code_width as usize;
        if width == 0 || bytes.len() % width != 0 {
            return Err(PdfEditError::MalformedContent);
        }

        // The operand's glyph count is known before any glyph exists: refuse one that alone passes
        // the page budget, then reserve fallibly. A 64 MiB string of single-byte codes must not
        // reserve gigabytes of `DecodedGlyph` records on its way to a typed refusal.
        let count = bytes.len() / width;
        self.budget.with(|b| b.ensure_glyphs(count))?;
        let mut out = Vec::new();
        out.try_reserve_exact(count)
            .map_err(|_| PdfEditError::TextOverflow)?;
        for (i, chunk) in bytes.chunks_exact(width).enumerate() {
            let code = if width == 1 {
                chunk[0] as u32
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]]) as u32
            };
            if self.reject_missing_metrics && !self.widths_1000.contains_key(&code) {
                return Err(PdfEditError::UnsupportedEncoding);
            }
            let start = (i * width) as u32;
            // Charge the budget from the borrowed string BEFORE cloning it: a CMap that maps one
            // code to a long string, shown many times, would otherwise allocate without bound.
            let unicode_ref = self.unicode.get(&code);
            self.budget
                .with(|b| b.charge(unicode_ref.map_or(0, |u| u.len())))?;
            out.push(DecodedGlyph {
                cid: code,
                unicode: unicode_ref.cloned().unwrap_or_default(),
                source_range: (start, start + width as u32),
                bbox: None,
            });
        }
        Ok(out)
    }

    fn advance(&self, cid: u32, font_size: f64) -> f64 {
        let w0 = self
            .widths_1000
            .get(&cid)
            .copied()
            .unwrap_or(self.default_width_1000);
        w0 / 1000.0 * font_size
    }
}

// -------------------------------------------------------------------------------------------
// Re-encodability: the single decision shared by the page graph and the composer
// -------------------------------------------------------------------------------------------

/// Which of a font's codes the file itself defines, so that a character-to-code mapping can be
/// inverted exactly without guessing.
pub(super) enum CodePolicy {
    /// Every code the decode table covers (a named base encoding, a `ToUnicode` CMap, or the
    /// Standard encoding of a non-embedded Standard-14 text font).
    Any,
    /// Only these codes: `/Differences` without a `/BaseEncoding` on an embedded font, where the
    /// engine's Standard-encoding base is a guess for any code the file does not list.
    Only(HashSet<u32>),
    /// The font can never be re-encoded.
    Refuse(PdfEditBlocker),
}

/// Exactly reversible character-to-code table for one font.
///
/// A code is usable only when (1) it decodes to exactly one character through the font's own
/// decode table, (2) the file defines that decode ([`CodePolicy`]), and (3) the file gives it a
/// positive explicit width. Subset producers write a zero or absent width for glyphs they left out
/// of the embedded program, so (3) is the in-file evidence that the glyph exists; it is inferred,
/// not read from the font program (see the README's limits). A character with no usable code is
/// never substituted: [`ReverseTable::encode`] reports it instead.
#[derive(Debug)]
#[doc(hidden)]
pub struct ReverseTable {
    pub(super) code_width: u8,
    pub(super) by_char: HashMap<char, (u32, f64)>,
}

/// Whether word spacing (`Tw`) applies to a glyph: only to the **single-byte character code 32**
/// (ISO 32000-1 9.3.3), whatever that code decodes to, and never to a multi-byte (CID) code, even
/// one whose value is 32. A Unicode space reached through any other code gets no `Tw`; code 32
/// mapped to another character (a `/Differences` entry, a subset font) still does.
pub(super) fn takes_word_spacing(code: u32, code_width: u32) -> bool {
    code_width == 1 && code == 32
}

/// [`takes_word_spacing`] for a glyph whose source byte range is known.
pub(super) fn glyph_takes_word_spacing(code: u32, source_range: (u32, u32)) -> bool {
    takes_word_spacing(code, source_range.1.saturating_sub(source_range.0))
}

/// Replacement text encoded through a font's [`ReverseTable`].
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct EncodedRun {
    /// The string-operand bytes to write (1 byte per code, or 2 bytes big-endian for Identity-H).
    pub bytes: Vec<u8>,
    pub(super) chars: Vec<char>,
    pub(super) widths_1000: Vec<f64>,
    /// The code written for each character, in order (`bytes` split every `code_width` bytes).
    pub(super) codes: Vec<u32>,
    pub(super) code_width: u8,
}

impl EncodedRun {
    /// Number of encoded characters (one code each).
    #[doc(hidden)]
    pub fn char_count(&self) -> usize {
        self.chars.len()
    }

    /// True when the code written at `index` is one `Tw` applies to (single-byte code 32).
    #[doc(hidden)]
    pub fn word_space_at(&self, index: usize) -> bool {
        self.codes
            .get(index)
            .is_some_and(|&code| takes_word_spacing(code, u32::from(self.code_width)))
    }

    /// True when the run's last code is one `Tw` applies to.
    #[doc(hidden)]
    pub fn ends_with_word_space(&self) -> bool {
        self.codes
            .len()
            .checked_sub(1)
            .is_some_and(|last| self.word_space_at(last))
    }

    /// Text-space length of the run along the baseline, mirroring `visit_text_show`'s pen
    /// advance exactly: each glyph advances `w/1000 * size + Tc (+ Tw for single-byte code 32)`,
    /// scaled by `Tz`; the last glyph contributes only its own width (the island box ends at its
    /// right edge, before any trailing `Tc`/`Tw`).
    #[doc(hidden)]
    pub fn advance(
        &self,
        font_size: f64,
        char_spacing: f64,
        word_spacing: f64,
        horizontal_scale: f64,
    ) -> f64 {
        let count = self.codes.len();
        let mut total = 0.0;
        for (index, &width) in self.widths_1000.iter().enumerate() {
            total += width / 1000.0 * font_size;
            if index + 1 < count {
                total += char_spacing;
                if self.word_space_at(index) {
                    total += word_spacing;
                }
            }
        }
        total * horizontal_scale
    }
}

impl ReverseTable {
    pub(super) fn build(
        code_width: u8,
        unicode: &HashMap<u32, String>,
        widths_1000: &HashMap<u32, f64>,
        policy: &CodePolicy,
    ) -> Result<ReverseTable, PdfEditBlocker> {
        if let CodePolicy::Refuse(blocker) = policy {
            return Err(*blocker);
        }
        let max_code: u32 = if code_width == 1 { 0xFF } else { 0xFFFF };

        let mut codes: Vec<u32> = unicode.keys().copied().collect();
        codes.sort_unstable(); // deterministic alias resolution, independent of HashMap order

        // char -> every usable (code, width) that decodes to exactly that char.
        let mut candidates: HashMap<char, Vec<(u32, f64)>> = HashMap::new();
        for code in codes {
            if code > max_code {
                continue;
            }
            if let CodePolicy::Only(allowed) = policy {
                if !allowed.contains(&code) {
                    continue;
                }
            }
            let mut chars = unicode[&code].chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                continue; // unmapped, or a multi-character value such as a ligature
            };
            if ch == '\u{FFFD}' {
                continue; // the decoder's replacement character, not a mapping
            }
            let Some(&width) = widths_1000.get(&code) else {
                continue;
            };
            if !(width.is_finite() && width > 0.0) {
                continue;
            }
            candidates.entry(ch).or_default().push((code, width));
        }

        let mut by_char: HashMap<char, (u32, f64)> = HashMap::new();
        for (ch, options) in candidates {
            if code_width == 1 {
                // Encoding aliases (notably WinAnsi space at 0x20 & 0xA0) must not depend on
                // HashMap order: prefer the identity byte, else the lowest code.
                let chosen = options
                    .iter()
                    .copied()
                    .find(|(code, _)| char::from_u32(*code) == Some(ch))
                    .unwrap_or(options[0]);
                by_char.insert(ch, chosen);
            } else if options.len() == 1 {
                // Two CIDs carrying the same character may be different glyph variants; with no
                // way to tell which one the author sees, the character is left unencodable.
                by_char.insert(ch, options[0]);
            }
        }

        if by_char.is_empty() {
            return Err(PdfEditBlocker::NoReversibleEncoding);
        }
        Ok(ReverseTable {
            code_width,
            by_char,
        })
    }

    /// Encodes `text`, or returns the distinct characters (first-appearance order) the font has no
    /// usable code for. Never substitutes.
    pub(super) fn encode(&self, text: &str) -> Result<EncodedRun, Vec<char>> {
        let mut bytes = Vec::with_capacity(text.len() * usize::from(self.code_width));
        let mut chars = Vec::new();
        let mut widths_1000 = Vec::new();
        let mut codes = Vec::new();
        let mut missing: Vec<char> = Vec::new();
        for ch in text.chars() {
            match self.by_char.get(&ch) {
                Some(&(code, width)) => {
                    if self.code_width == 1 {
                        bytes.push(code as u8);
                    } else {
                        bytes.extend_from_slice(&(code as u16).to_be_bytes());
                    }
                    chars.push(ch);
                    widths_1000.push(width);
                    codes.push(code);
                }
                None => {
                    if !missing.contains(&ch) {
                        missing.push(ch);
                    }
                }
            }
        }
        if missing.is_empty() {
            Ok(EncodedRun {
                bytes,
                chars,
                widths_1000,
                codes,
                code_width: self.code_width,
            })
        } else {
            Err(missing)
        }
    }
}

/// Why [`encode_for_font`] could not produce bytes.
#[cfg(feature = "edit")]
#[doc(hidden)]
pub enum ReencodeFailure {
    /// The font can never be re-encoded (the island is not `editable`).
    Blocked,
    /// The font is re-encodable but lacks these characters.
    MissingGlyphs(Vec<char>),
}

/// A replacement middle encoded for in-place writing. With a real space glyph in the font the
/// whole middle is one piece (spaces are glyphs); without one, the middle is split at every space
/// into words and the gaps between them are the composer's to regenerate.
#[cfg(feature = "edit")]
#[doc(hidden)]
pub struct EncodedMiddle {
    pub pieces: Vec<EncodedRun>,
    pub space_glyph: bool,
}

/// Encodes `middle` through the page font `font_id` (one table resolution for all pieces).
/// Missing characters are collected across every piece. A space is never "missing" here: if the
/// font has no space glyph, spaces become gaps.
#[cfg(feature = "edit")]
#[doc(hidden)]
pub fn encode_middle_for_font(
    doc: &Document,
    page_id: ObjectId,
    font_id: &str,
    middle: &str,
) -> Result<EncodedMiddle, ReencodeFailure> {
    let fonts = resolve_page_fonts(doc, page_id);
    let font = fonts
        .get(font_id.as_bytes())
        .ok_or(ReencodeFailure::Blocked)?;
    let table = font
        .reverse
        .as_ref()
        .map_err(|_| ReencodeFailure::Blocked)?;
    let space_glyph = table.encode(" ").is_ok();
    let texts: Vec<&str> = if space_glyph {
        vec![middle]
    } else {
        middle.split(' ').collect()
    };
    let mut pieces = Vec::with_capacity(texts.len());
    let mut missing: Vec<char> = Vec::new();
    for text in texts {
        match table.encode(text) {
            Ok(run) => pieces.push(run),
            Err(chars) => {
                for ch in chars {
                    if !missing.contains(&ch) {
                        missing.push(ch);
                    }
                }
            }
        }
    }
    if missing.is_empty() {
        Ok(EncodedMiddle {
            pieces,
            space_glyph,
        })
    } else {
        Err(ReencodeFailure::MissingGlyphs(missing))
    }
}

/// Standard-14 *text* faces: their built-in encoding is StandardEncoding by definition (Symbol and
/// ZapfDingbats have their own and are excluded).
pub(super) fn is_standard_text_font(base_font: &[u8]) -> bool {
    std::str::from_utf8(base_font)
        .map(|name| STANDARD14_NAMES[..12].contains(&name))
        .unwrap_or(false)
}

pub(super) fn font_program_is_embedded(doc: &Document, font_dict: &Dictionary) -> bool {
    font_dict
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|d| d.has(b"FontFile") || d.has(b"FontFile2") || d.has(b"FontFile3"))
}

/// Most decoded bytes of one embedded font program, and most glyph names read from it.
pub(super) const MAX_FONT_PROGRAM_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_FONT_GLYPH_NAMES: usize = 4096;

/// The codes of a simple font whose glyphs its embedded program really holds. `None` when no
/// program is embedded, so there is nothing to check. A subset holds only the glyphs its document
/// used; writing any other code shows an empty box. A program that cannot be read holds nothing.
pub(super) fn drawn_codes(
    doc: &Document,
    font_dict: &Dictionary,
    unicode: &HashMap<u32, String>,
) -> Option<HashSet<u32>> {
    let descriptor = font_dict
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())?;
    let program = |key: &[u8]| {
        descriptor
            .get(key)
            .ok()
            .and_then(|o| deref_obj(doc, o))
            .and_then(|o| o.as_stream().ok())
    };
    let single = |text: &str| {
        let mut chars = text.chars();
        chars.next().filter(|_| chars.next().is_none())
    };
    if let Some(stream) = program(b"FontFile2") {
        let bytes = font_program_bytes(stream);
        let codes: Vec<(u32, char)> = unicode
            .iter()
            .filter_map(|(code, text)| Some((*code, single(text)?)))
            .collect();
        return Some(true_type_codes(&bytes, &codes));
    }
    let names = if let Some(stream) = program(b"FontFile3") {
        compact_font_names(&font_program_bytes(stream))
    } else {
        program(b"FontFile")?;
        HashSet::new()
    };
    let names = if names.is_empty() {
        charset_names(descriptor)
    } else {
        names
    };
    let chars: HashSet<char> = names
        .iter()
        .filter_map(|name| glyph_name_char(doc, name))
        .collect();
    let differences = font_dict
        .get(b"Encoding")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Differences").ok())
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .map(|items| differences_names(items))
        .unwrap_or_default();
    Some(
        unicode
            .iter()
            .filter(|(code, text)| match differences.get(code) {
                Some(name) => names.contains(*name),
                None => single(text).is_some_and(|ch| chars.contains(&ch)),
            })
            .map(|(code, _)| *code)
            .collect(),
    )
}

pub(super) fn font_program_bytes(stream: &lopdf::Stream) -> Vec<u8> {
    stream
        .decompressed_content_with_limit(MAX_FONT_PROGRAM_BYTES)
        .unwrap_or_default()
}

/// Codes whose glyph a TrueType program draws. Looks a code up in every character map a viewer may
/// use for a simple font (ISO 32000-1, 9.6.6.4).
#[cfg(feature = "fonts")]
pub(super) fn true_type_codes(program: &[u8], codes: &[(u32, char)]) -> HashSet<u32> {
    use ttf_parser::PlatformId;
    let Ok(face) = ttf_parser::Face::parse(program, 0) else {
        return HashSet::new();
    };
    let Some(cmap) = face.tables().cmap else {
        return HashSet::new();
    };
    codes
        .iter()
        .filter(|(code, ch)| {
            cmap.subtables.into_iter().any(|table| {
                let glyph = match (table.platform_id, table.encoding_id) {
                    (PlatformId::Windows, 0) => table
                        .glyph_index(0xF000 + code)
                        .or_else(|| table.glyph_index(*code)),
                    (PlatformId::Macintosh, _) => table.glyph_index(*code),
                    _ => table.glyph_index(*ch as u32),
                };
                glyph.is_some_and(|glyph| {
                    glyph.0 != 0 && (ch.is_whitespace() || face.glyph_bounding_box(glyph).is_some())
                })
            })
        })
        .map(|(code, _)| *code)
        .collect()
}

/// Glyph names of a compact font program: bare CFF (`/Type1C`) or CFF inside OpenType.
#[cfg(feature = "fonts")]
pub(super) fn compact_font_names(program: &[u8]) -> HashSet<Vec<u8>> {
    let read = |cff: &ttf_parser::cff::Table| {
        (1..cff.number_of_glyphs())
            .take(MAX_FONT_GLYPH_NAMES)
            .filter_map(|glyph| cff.glyph_name(ttf_parser::GlyphId(glyph)))
            .map(|name| name.as_bytes().to_vec())
            .collect()
    };
    if let Some(cff) = ttf_parser::cff::Table::parse(program) {
        return read(&cff);
    }
    ttf_parser::Face::parse(program, 0)
        .ok()
        .and_then(|face| face.tables().cff.as_ref().map(read))
        .unwrap_or_default()
}

#[cfg(not(feature = "fonts"))]
pub(super) fn true_type_codes(_program: &[u8], _codes: &[(u32, char)]) -> HashSet<u32> {
    HashSet::new()
}

#[cfg(not(feature = "fonts"))]
pub(super) fn compact_font_names(_program: &[u8]) -> HashSet<Vec<u8>> {
    HashSet::new()
}

/// Glyph names a font descriptor's `/CharSet` lists: `(/space/A/B)`.
pub(super) fn charset_names(descriptor: &Dictionary) -> HashSet<Vec<u8>> {
    descriptor
        .get(b"CharSet")
        .ok()
        .and_then(|o| o.as_str().ok())
        .unwrap_or_default()
        .split(|byte| *byte == b'/')
        .map(<[u8]>::trim_ascii)
        .filter(|name| !name.is_empty())
        .take(MAX_FONT_GLYPH_NAMES)
        .map(<[u8]>::to_vec)
        .collect()
}

/// The character a glyph name stands for, by the PDF library's own name table.
#[doc(hidden)]
pub fn glyph_name_char(doc: &Document, name: &[u8]) -> Option<char> {
    let mut encoding = Dictionary::new();
    encoding.set("Type", Object::Name(b"Encoding".to_vec()));
    encoding.set(
        "Differences",
        Object::Array(vec![Object::Integer(1), Object::Name(name.to_vec())]),
    );
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Encoding", Object::Dictionary(encoding));
    let decoded = font
        .get_font_encoding_with_limit(doc, MAX_FONT_ENCODING_BYTES)
        .ok()?;
    let text = Document::decode_text(&decoded, &[1]).ok()?;
    let mut chars = text.chars();
    chars
        .next()
        .filter(|ch| *ch != '\u{FFFD}' && chars.next().is_none())
}

/// Code to glyph name of a `/Differences` array (mirrors the engine's own cursor rule: an integer
/// sets the next code, every name takes one code and advances).
#[doc(hidden)]
pub fn differences_names(items: &[Object]) -> HashMap<u32, &Vec<u8>> {
    let mut names = HashMap::new();
    let mut current: i64 = 0;
    for item in items {
        match item {
            Object::Integer(code) => current = *code,
            Object::Name(name) => {
                if (0..=255).contains(&current) {
                    names.insert(current as u32, name);
                }
                current += 1;
            }
            _ => {}
        }
    }
    names
}

/// Codes listed in a `/Differences` array.
pub(super) fn differences_codes(items: &[Object]) -> HashSet<u32> {
    differences_names(items).into_keys().collect()
}

/// Decides which codes of a *simple* font the file defines exactly. `decoded` is what the PDF
/// library actually built from `/Encoding`: it silently falls back to StandardEncoding when it
/// cannot read an encoding dictionary (no `/Type`, no `/Differences`, an unknown glyph name),
/// which would decode and re-encode codes the font does not mean. Each branch therefore also
/// requires the expected decode variant, and refuses otherwise.
pub(super) fn simple_code_policy(
    doc: &Document,
    font_dict: &Dictionary,
    decoded: Option<&lopdf::Encoding<'_>>,
) -> CodePolicy {
    let refuse = CodePolicy::Refuse(PdfEditBlocker::NoReversibleEncoding);
    let to_unicode_stream = font_dict
        .get(b"ToUnicode")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .is_some_and(|o| o.as_stream().is_ok());

    let Ok(encoding_entry) = font_dict.get(b"Encoding") else {
        // No /Encoding.
        if to_unicode_stream {
            return if matches!(decoded, Some(lopdf::Encoding::UnicodeMapEncoding(_))) {
                CodePolicy::Any
            } else {
                refuse
            };
        }
        let base_font = font_dict
            .get(b"BaseFont")
            .ok()
            .and_then(|o| o.as_name().ok())
            .unwrap_or(b"");
        return if is_standard_text_font(base_font)
            && !font_program_is_embedded(doc, font_dict)
            && matches!(decoded, Some(lopdf::Encoding::OneByteEncoding(_)))
        {
            CodePolicy::Any
        } else {
            refuse
        };
    };

    match deref_obj(doc, encoding_entry) {
        Some(Object::Name(name)) => {
            if matches!(
                name.as_slice(),
                b"WinAnsiEncoding" | b"MacRomanEncoding" | b"StandardEncoding"
            ) && matches!(decoded, Some(lopdf::Encoding::OneByteEncoding(_)))
            {
                CodePolicy::Any
            } else {
                refuse
            }
        }
        Some(Object::Dictionary(dict)) => {
            let typed = matches!(
                dict.get(b"Type").ok().and_then(|o| o.as_name().ok()),
                Some(b"Encoding")
            );
            let differences = dict
                .get(b"Differences")
                .ok()
                .and_then(|o| deref_obj(doc, o))
                .and_then(|o| o.as_array().ok());
            let (true, Some(differences)) = (typed, differences) else {
                return refuse;
            };
            if !matches!(decoded, Some(lopdf::Encoding::Differences(_))) {
                return refuse;
            }
            match dict.get(b"BaseEncoding") {
                Ok(base) => match base.as_name() {
                    Ok(b"WinAnsiEncoding" | b"MacRomanEncoding" | b"StandardEncoding") => {
                        CodePolicy::Any
                    }
                    _ => refuse,
                },
                Err(_) => CodePolicy::Only(differences_codes(differences)),
            }
        }
        _ => refuse,
    }
}

/// True when the page's `/Parent` chain ends within [`MAX_INHERIT_DEPTH`] hops without revisiting a
/// node. The PDF library's font lookup recurses once per ancestor; a hostile chain thousands of
/// nodes deep must not reach it.
pub(super) fn parent_chain_is_bounded(doc: &Document, page_id: ObjectId) -> bool {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut id = page_id;
    for _ in 0..=MAX_INHERIT_DEPTH {
        let Ok(dict) = doc.get_object(id).and_then(|o| o.as_dict()) else {
            return true;
        };
        match dict.get(b"Parent") {
            Ok(Object::Reference(parent)) => {
                if !seen.insert(*parent) {
                    return false;
                }
                id = *parent;
            }
            _ => return true,
        }
    }
    false
}

pub(super) fn resolve_page_fonts(doc: &Document, page_id: ObjectId) -> HashMap<Vec<u8>, Rc<BuiltFont>> {
    page_fonts(doc, page_id, &mut PageFontBudget::new())
}

/// The fonts of a page, as far as `budget` goes.
pub(super) fn page_fonts(
    doc: &Document,
    page_id: ObjectId,
    budget: &mut PageFontBudget,
) -> HashMap<Vec<u8>, Rc<BuiltFont>> {
    if !parent_chain_is_bounded(doc, page_id) {
        // no fonts: every show operator becomes a typed unresolved-font island
        return HashMap::new();
    }
    match doc.get_page_fonts(page_id) {
        Ok(fonts) => build_fonts(doc, fonts, budget),
        Err(_) => HashMap::new(),
    }
}

/// Builds the fonts of one set of resources, as far as `budget` goes.
pub(super) fn build_fonts(
    doc: &Document,
    fonts: BTreeMap<Vec<u8>, &Dictionary>,
    budget: &mut PageFontBudget,
) -> HashMap<Vec<u8>, Rc<BuiltFont>> {
    let mut out = HashMap::new();

    for (name, font_dict) in fonts.into_iter() {
        if budget.fonts == 0 {
            break;
        }
        let subtype = font_dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            .unwrap_or(b"");

        let code_width: Option<u8> = if subtype == b"Type0" {
            match font_dict
                .get(b"Encoding")
                .ok()
                .and_then(|o| o.as_name().ok())
            {
                Some(b"Identity-H") => Some(2),
                _ => None, // Identity-V / named CMaps / non-CID Type0: unsupported (§7.3).
            }
        } else if matches!(subtype, b"Type1" | b"TrueType" | b"MMType1") {
            Some(1)
        } else {
            None // Type3 and unrecognized subtypes: unsupported.
        };

        let Some(width) = code_width else { continue };
        let font_id = String::from_utf8_lossy(&name).into_owned();

        let mut built = if width == 1 {
            let encoding = font_dict
                .get_font_encoding_with_limit(doc, MAX_FONT_ENCODING_BYTES)
                .ok();
            let unicode: HashMap<u32, String> = encoding
                .as_ref()
                .map(|encoding| {
                    (0u32..=255)
                        .filter_map(|code| {
                            Document::decode_text(encoding, &[code as u8])
                                .ok()
                                .filter(|s| !s.is_empty())
                                .map(|s| (code, s))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let code_policy = simple_code_policy(doc, font_dict, encoding.as_ref());
            let (default_width_1000, first_char, last_char, widths) =
                parse_simple_widths(doc, font_dict);
            // Driven by the `/Widths` array the file actually contains, never by the numbers
            // `/FirstChar` and `/LastChar` claim: `/LastChar 9223372036854775807` with one width
            // is one iteration. A simple font has 256 codes; anything outside is ignored.
            let mut widths_1000 = HashMap::new();
            for (idx, w) in widths.iter().enumerate() {
                let Some(code) = first_char.checked_add(idx as i64) else {
                    break;
                };
                if code > last_char || code > 255 {
                    break;
                }
                if (0..=255).contains(&code) {
                    widths_1000.insert(code as u32, *w);
                }
            }
            let mut reject_missing_metrics = default_width_1000 <= 0.0;
            if widths_1000.is_empty() {
                if let Some(base_font) = font_dict
                    .get(b"BaseFont")
                    .ok()
                    .and_then(|o| o.as_name().ok())
                {
                    for code in 0..=255 {
                        // AFM entries are keyed by canonical StandardEncoding codes. If
                        // `/Differences` remaps a code to another glyph, raw-code lookup would
                        // place its quad at the wrong width; leave that code uneditable instead.
                        let Some(decoded) = unicode.get(&code) else {
                            continue;
                        };
                        let mut chars = decoded.chars();
                        if chars.next() != char::from_u32(code) || chars.next().is_some() {
                            continue;
                        }
                        // StandardEncoding uses quoteright/quoteleft at these raw codes,
                        // while WinAnsi uses quotesingle/grave. Unicode identity cannot
                        // distinguish those glyph names, so avoid a wrong quad width.
                        if matches!(code, 39 | 96) {
                            continue;
                        }
                        if let Some(width) = standard14_width(base_font, code) {
                            widths_1000.insert(code, width);
                        }
                    }
                    // A named Standard-14 font has authoritative AFM metrics even if a
                    // producer also supplied an arbitrary /MissingWidth fallback.
                    if !widths_1000.is_empty() {
                        reject_missing_metrics = true;
                    }
                }
                reject_missing_metrics |= widths_1000.is_empty() && default_width_1000 <= 0.0;
            }
            // A width is no proof of a glyph: producers list widths for all 256 codes of a subset.
            let drawn = drawn_codes(doc, font_dict, &unicode);
            let drawn_widths = widths_1000
                .iter()
                .filter(|(code, _)| drawn.as_ref().is_none_or(|drawn| drawn.contains(code)))
                .map(|(code, width)| (*code, *width))
                .collect();
            let reverse = ReverseTable::build(1, &unicode, &drawn_widths, &code_policy);
            BuiltFont {
                id: font_id,
                code_width: 1,
                default_width_1000,
                widths_1000,
                reject_missing_metrics,
                unicode,
                reverse,
                budget: budget.decode.clone(),
            }
        } else {
            let (unicode, cmap_complete) = parse_to_unicode(doc, font_dict, &mut budget.work);
            let (default_width_1000, widths_1000, widths_complete) =
                parse_cid_widths_charged(doc, font_dict, &mut budget.work);
            // Identity-H: the 2-byte code is the CID, `ToUnicode` is the only character table.
            // A CMap with any entry or form this reader does not understand is not an exact
            // table: the font is not reversibly encoded, whatever the entries it did read say.
            // The same holds for a `/W` array that exhausted its work budget: the widths the
            // reader kept are not the widths the file gives, so no fit check can be trusted, and
            // a code with no kept width is rejected rather than measured with a guessed one.
            let reverse = if !cmap_complete {
                Err(PdfEditBlocker::NoReversibleEncoding)
            } else if !widths_complete {
                Err(PdfEditBlocker::MissingMetrics)
            } else {
                ReverseTable::build(2, &unicode, &widths_1000, &CodePolicy::Any)
            };
            BuiltFont {
                id: font_id,
                code_width: 2,
                default_width_1000,
                widths_1000,
                reject_missing_metrics: default_width_1000 <= 0.0 || !widths_complete,
                unicode,
                reverse,
                budget: budget.decode.clone(),
            }
        };

        budget.fonts -= 1;
        if budget.guess_widths {
            built.reject_missing_metrics = false;
            if built.default_width_1000 <= 0.0 {
                built.default_width_1000 = GUESSED_WIDTH_1000;
            }
        }
        out.insert(name, Rc::new(built));
    }

    out
}

/// Adobe Standard 14 widths for the printable ASCII subset. PDF simple-font files may omit
/// `/Widths` for these built-in fonts; zero-width quads would make visible text impossible to
/// select. Unknown fonts remain fail-closed instead of receiving guessed metrics.
pub(super) const STANDARD14_NAMES: [&str; 14] = [
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
    "Symbol",
    "ZapfDingbats",
];

pub(super) const STANDARD14_WIDTHS: [[u16; 95]; 14] = [
    [
        278, 278, 355, 556, 556, 889, 667, 222, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ], // Helvetica
    [
        278, 333, 474, 556, 556, 889, 722, 278, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722,
        722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 278, 556, 611, 556, 611, 556, 333, 611,
        611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556,
        500, 389, 280, 389, 584,
    ], // Helvetica-Bold
    [
        278, 278, 355, 556, 556, 889, 667, 222, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ], // Helvetica-Oblique
    [
        278, 333, 474, 556, 556, 889, 722, 278, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722,
        722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 278, 556, 611, 556, 611, 556, 333, 611,
        611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556,
        500, 389, 280, 389, 584,
    ], // Helvetica-BoldOblique
    [
        250, 333, 408, 500, 500, 833, 778, 333, 333, 333, 500, 564, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444, 921, 722, 667, 667,
        722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722, 556, 722, 667, 556, 611, 722,
        722, 944, 722, 722, 611, 333, 278, 333, 469, 500, 333, 444, 500, 444, 500, 444, 333, 500,
        500, 278, 278, 500, 278, 778, 500, 500, 500, 500, 333, 389, 278, 500, 500, 722, 500, 500,
        444, 480, 200, 480, 541,
    ], // Times-Roman
    [
        250, 333, 555, 500, 500, 1000, 833, 333, 333, 333, 500, 570, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500, 930, 722, 667, 722,
        722, 667, 611, 778, 778, 389, 500, 778, 667, 944, 722, 778, 611, 778, 722, 556, 667, 722,
        722, 1000, 722, 722, 667, 333, 278, 333, 581, 500, 333, 500, 556, 444, 556, 444, 333, 500,
        556, 278, 333, 556, 278, 833, 556, 500, 556, 556, 444, 389, 333, 556, 500, 722, 500, 500,
        444, 394, 220, 394, 520,
    ], // Times-Bold
    [
        250, 333, 420, 500, 500, 833, 778, 333, 333, 333, 500, 675, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 675, 675, 675, 500, 920, 611, 611, 667,
        722, 611, 611, 722, 722, 333, 444, 667, 556, 833, 667, 722, 611, 722, 611, 500, 556, 722,
        611, 833, 611, 556, 556, 389, 278, 389, 422, 500, 333, 500, 500, 444, 500, 444, 278, 500,
        500, 278, 278, 444, 278, 722, 500, 500, 500, 500, 389, 389, 278, 500, 444, 667, 444, 444,
        389, 400, 275, 400, 541,
    ], // Times-Italic
    [
        250, 389, 555, 500, 500, 833, 778, 333, 333, 333, 500, 570, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500, 832, 667, 667, 667,
        722, 667, 667, 722, 778, 389, 500, 667, 611, 889, 722, 722, 611, 722, 667, 556, 611, 722,
        667, 889, 667, 611, 611, 333, 278, 333, 570, 500, 333, 500, 500, 444, 500, 444, 333, 500,
        556, 278, 278, 500, 278, 778, 556, 500, 500, 500, 389, 389, 278, 556, 444, 667, 500, 444,
        389, 348, 220, 348, 570,
    ], // Times-BoldItalic
    [
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600,
    ], // Courier
    [
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600,
    ], // Courier-Bold
    [
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600,
    ], // Courier-Oblique
    [
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600, 600,
        600, 600, 600, 600, 600,
    ], // Courier-BoldOblique
    [
        250, 333, 713, 500, 549, 833, 778, 439, 333, 333, 500, 549, 250, 549, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 549, 549, 549, 444, 549, 722, 667, 722,
        612, 611, 763, 603, 722, 333, 631, 722, 686, 889, 722, 722, 768, 741, 556, 592, 611, 690,
        439, 768, 645, 795, 611, 333, 863, 333, 658, 500, 500, 631, 549, 549, 494, 439, 521, 411,
        603, 329, 603, 549, 549, 576, 521, 549, 549, 521, 549, 603, 439, 576, 713, 686, 493, 686,
        494, 480, 200, 480, 549,
    ], // Symbol
    [
        278, 974, 961, 974, 980, 719, 789, 790, 791, 690, 960, 939, 549, 855, 911, 933, 911, 945,
        974, 755, 846, 762, 761, 571, 677, 763, 760, 759, 754, 494, 552, 537, 577, 692, 786, 788,
        788, 790, 793, 794, 816, 823, 789, 841, 823, 833, 816, 831, 923, 744, 723, 749, 790, 792,
        695, 776, 768, 792, 759, 707, 708, 682, 701, 826, 815, 789, 789, 707, 687, 696, 689, 786,
        787, 713, 791, 785, 791, 873, 761, 762, 762, 759, 759, 892, 892, 788, 784, 438, 138, 277,
        415, 392, 392, 668, 668,
    ], // ZapfDingbats
];

#[doc(hidden)]
pub fn standard14_width(base_font: &[u8], code: u32) -> Option<f64> {
    let name = std::str::from_utf8(base_font).ok()?;
    let row = STANDARD14_NAMES.iter().position(|known| *known == name)?;
    let index = code.checked_sub(32)? as usize;
    STANDARD14_WIDTHS[row]
        .get(index)
        .map(|width| f64::from(*width))
}

pub(super) fn parse_simple_widths(doc: &Document, font_dict: &Dictionary) -> (f64, i64, i64, Vec<f64>) {
    let first_char = font_dict
        .get(b"FirstChar")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    let last_char = font_dict
        .get(b"LastChar")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(-1);
    let widths: Vec<f64> = font_dict
        .get(b"Widths")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .map(|arr| {
            arr.iter()
                .map(|item| deref_obj(doc, item).and_then(object_number).unwrap_or(0.0))
                .collect()
        })
        .unwrap_or_default();
    let missing_width = font_dict
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"MissingWidth").ok())
        .and_then(object_number)
        .unwrap_or(0.0);
    (missing_width, first_char, last_char, widths)
}

/// Largest CID an `Identity-H` font can show: codes are two bytes. `/W` entries beyond it can
/// never be looked up, so they are neither stored nor iterated.
pub(super) const MAX_CID: u32 = 0xFFFF;

/// A `/W` CID operand as an in-range CID, or `None` (negative, fractional-garbage, NaN, or past
/// [`MAX_CID`]). File numbers are never cast blindly: `f64 as u32` saturates silently.
pub(super) fn cid_operand(obj: &Object) -> Option<u32> {
    let n = object_number(obj)?;
    (n.is_finite() && (0.0..=f64::from(MAX_CID)).contains(&n)).then_some(n as u32)
}

/// Total work a single font's `/W` array may cost: each CID width assigned counts one. A real
/// `/W` assigns at most 65 536 CIDs; this allows several full passes and stops an array of
/// thousands of overlapping full-width ranges (`0 65535 500` repeated), which clamping each
/// range alone does not: 40 000 repetitions are still 2.6 billion insertions.
pub(super) const MAX_CID_WIDTH_ASSIGNMENTS: usize = 1 << 20;

/// [`parse_cid_widths`] charged to the page's [`FontWork`]: the font's budget is the smaller of
/// its own and what the page has left, and what it performed is taken off the page.
pub(super) fn parse_cid_widths_charged(
    doc: &Document,
    font_dict: &Dictionary,
    work: &mut FontWork,
) -> (f64, HashMap<u32, f64>, bool) {
    let allowed = MAX_CID_WIDTH_ASSIGNMENTS.min(work.width_assignments);
    let (dw, map, complete, performed) = parse_cid_widths_within(doc, font_dict, allowed);
    work.width_assignments = work.width_assignments.saturating_sub(performed);
    (dw, map, complete)
}

/// [`parse_cid_widths`] with an explicit total budget. The fourth value counts the assignments
/// actually performed; each is charged against `budget_total` before it is made, so it never
/// exceeds the budget.
pub(super) fn parse_cid_widths_within(
    doc: &Document,
    font_dict: &Dictionary,
    budget_total: usize,
) -> (f64, HashMap<u32, f64>, bool, usize) {
    let mut dw = 1000.0;
    let mut map = HashMap::new();
    let mut complete = true;

    let Ok(desc_obj) = font_dict.get(b"DescendantFonts") else {
        return (dw, map, complete, 0);
    };
    let Some(Object::Array(desc_arr)) = deref_obj(doc, desc_obj) else {
        return (dw, map, complete, 0);
    };
    let Some(first) = desc_arr.first() else {
        return (dw, map, complete, 0);
    };
    let Some(cid_obj) = deref_obj(doc, first) else {
        return (dw, map, complete, 0);
    };
    let Ok(cid_dict) = cid_obj.as_dict() else {
        return (dw, map, complete, 0);
    };

    if let Some(v) = cid_dict.get(b"DW").ok().and_then(object_number) {
        dw = v;
    }

    let mut budget = budget_total;
    if let Ok(w_obj) = cid_dict.get(b"W") {
        if let Some(Object::Array(entries)) = deref_obj(doc, w_obj) {
            // Numbers may be given by reference.
            let items: Vec<&Object> = entries
                .iter()
                .map(|item| deref_obj(doc, item).unwrap_or(item))
                .collect();
            let mut i = 0usize;
            'entries: while i < items.len() {
                if object_number(items[i]).is_none() {
                    // A malformed entry drops every later width, so the table is not complete.
                    complete = false;
                    break;
                }
                if i + 1 >= items.len() {
                    break;
                }
                match items[i + 1] {
                    Object::Array(widths) => {
                        // `c_first [w0 w1 ...]`: bounded by the array, by the CID space and by the
                        // work budget.
                        if let Some(start) = cid_operand(items[i]) {
                            for (offset, w) in widths.iter().enumerate() {
                                let Some(cid) = start.checked_add(offset as u32) else {
                                    break;
                                };
                                if cid > MAX_CID {
                                    break;
                                }
                                if budget == 0 {
                                    complete = false;
                                    break 'entries;
                                }
                                budget -= 1;
                                if let Some(wv) = deref_obj(doc, w).and_then(object_number) {
                                    map.insert(cid, wv);
                                }
                            }
                        }
                        i += 2;
                    }
                    _ => {
                        if i + 2 >= items.len() {
                            break;
                        }
                        let Some(c_last) = object_number(items[i + 1]) else {
                            complete = false;
                            break;
                        };
                        let Some(wv) = object_number(items[i + 2]) else {
                            complete = false;
                            break;
                        };
                        // `c_first c_last w`: clamp the range to the CID space (at most 65 536
                        // entries however the file words it), skip a range that starts outside
                        // it, and charge the whole range to the work budget.
                        if let Some(start) = cid_operand(items[i]) {
                            if c_last.is_finite() && c_last >= f64::from(start) {
                                let end = c_last.min(f64::from(MAX_CID)) as u32;
                                let count = (end - start) as usize + 1;
                                if count > budget {
                                    complete = false;
                                    break 'entries;
                                }
                                budget -= count;
                                for cid in start..=end {
                                    map.insert(cid, wv);
                                }
                            }
                        }
                        i += 3;
                    }
                }
            }
        }
    }

    (dw, map, complete, budget_total - budget)
}

/// Total work a single `ToUnicode` CMap may cost: each (range) code assigned counts one. A real
/// CMap assigns at most 65 536 codes; this allows several full passes and stops a stream of
/// millions of overlapping full-width ranges.
pub(super) const MAX_CMAP_ASSIGNMENTS: usize = 1 << 20;

#[derive(Debug, PartialEq)]
pub(super) enum CmapToken {
    Hex(String),
    Open,
    Close,
}

/// Tokenizes a `bfchar`/`bfrange` block body: `<hex>` strings and `[` `]`. Anything else is
/// reported through `clean` (false) and skipped, so the caller knows the table is not exact.
pub(super) fn cmap_tokens(block: &str, clean: &mut bool) -> Vec<CmapToken> {
    let mut out = Vec::new();
    let mut chars = block.chars();
    while let Some(c) = chars.next() {
        // Bounded before the next token is allocated; a block past the cap is cut off and inexact.
        if out.len() >= MAX_CMAP_TOKENS_PER_BLOCK {
            *clean = false;
            break;
        }
        match c {
            '<' => {
                let mut tok = String::new();
                let mut closed = false;
                for c2 in chars.by_ref() {
                    if c2 == '>' {
                        closed = true;
                        break;
                    }
                    if c2.is_ascii_hexdigit() {
                        tok.push(c2);
                    } else if !c2.is_whitespace() {
                        *clean = false;
                    }
                }
                if !closed {
                    *clean = false;
                }
                out.push(CmapToken::Hex(tok));
            }
            '[' => out.push(CmapToken::Open),
            ']' => out.push(CmapToken::Close),
            c if c.is_whitespace() => {}
            _ => *clean = false,
        }
    }
    out
}

/// UTF-16 code units of a `bfrange` destination. A destination must be whole UTF-16 units (4 hex
/// digits each); a short one is read as one unit, the way a bare number always was.
pub(super) fn range_destination_units(tok: &str) -> Option<Vec<u16>> {
    if tok.is_empty() || tok.len() > 8 {
        return None;
    }
    let padded = if tok.len() <= 4 {
        format!("{tok:0>4}")
    } else if tok.len().is_multiple_of(4) {
        tok.to_string()
    } else {
        return None;
    };
    let units: Option<Vec<u16>> = (0..padded.len())
        .step_by(4)
        .map(|i| u16::from_str_radix(&padded[i..i + 4], 16).ok())
        .collect();
    units
}

pub(super) fn units_to_string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Minimal owned `ToUnicode` CMap parser: `beginbfchar`/`endbfchar` and `beginbfrange`/
/// `endbfrange` blocks, including the array-of-destinations form of `bfrange`
/// (`<lo> <hi> [<d0> <d1> ...]`, where code `lo + i` maps to `d_i`).
///
/// Returns the map and whether it is *exact*: `false` when any entry was malformed, truncated,
/// of an unsupported form, or cut off by the work budget (and for `usecmap`, which pulls in a
/// table this reader does not load). An inexact CMap may still decode text for display, but the
/// font is not reversibly encoded, so the caller must not write through it. Source codes are
/// limited to the two-byte space (`<= 0xFFFF`) of an `Identity-H` font; destinations are never
/// invented, and all arithmetic on file numbers is checked.
pub(super) fn parse_to_unicode(
    doc: &Document,
    font_dict: &Dictionary,
    work: &mut FontWork,
) -> (HashMap<u32, String>, bool) {
    let mut map = HashMap::new();
    let mut exact = true;

    let Ok(tu_obj) = font_dict.get(b"ToUnicode") else {
        return (map, exact);
    };
    let Some(obj) = deref_obj(doc, tu_obj) else {
        return (map, exact);
    };
    let Ok(stream) = obj.as_stream() else {
        return (map, exact);
    };
    // The decode limit is the smaller of the per-font bound and what the page's fonts have left,
    // so a hundred fonts naming one big CMap cannot each take a full-size buffer. A stream whose
    // stored size alone is past it is not decoded.
    let limit = MAX_FONT_ENCODING_BYTES.min(work.cmap_bytes);
    if stream.content.len() > limit {
        return (map, false);
    }
    let bytes = stream
        .decompressed_content_with_limit(limit)
        .unwrap_or_else(|_| stream.content.clone());
    // A stream that decodes past the limit falls back to its raw bytes, which are not a CMap:
    // the table comes out empty (or inexact) and the font is not editable.
    if bytes.len() > limit {
        return (map, false);
    }
    work.cmap_bytes -= bytes.len();
    let text = String::from_utf8_lossy(&bytes);
    if text.contains("usecmap") {
        exact = false;
    }
    let allowed = MAX_CMAP_ASSIGNMENTS.min(work.cmap_assignments);
    let mut budget = allowed;

    for block in extract_blocks(&text, "beginbfchar", "endbfchar") {
        let tokens = cmap_tokens(block, &mut exact);
        for pair in tokens.chunks(2) {
            let [CmapToken::Hex(src), CmapToken::Hex(dst)] = pair else {
                exact = false;
                continue;
            };
            let Some(code) = hex_to_u32(src) else {
                exact = false;
                continue;
            };
            if budget == 0 {
                exact = false;
                break;
            }
            budget -= 1;
            if code <= MAX_CID {
                match bounded_destination(dst) {
                    Some(text) => {
                        map.insert(code, text);
                    }
                    None => exact = false,
                }
            }
        }
    }

    for block in extract_blocks(&text, "beginbfrange", "endbfrange") {
        let tokens = cmap_tokens(block, &mut exact);
        let mut at = 0usize;
        while at < tokens.len() {
            let (Some(CmapToken::Hex(lo)), Some(CmapToken::Hex(hi))) =
                (tokens.get(at), tokens.get(at + 1))
            else {
                exact = false;
                break;
            };
            let (Some(lo_code), Some(hi_code)) = (hex_to_u32(lo), hex_to_u32(hi)) else {
                exact = false;
                break;
            };
            // Destination: one scalar, or a bracketed array.
            let (destinations, next): (Vec<String>, usize) = match tokens.get(at + 2) {
                Some(CmapToken::Hex(dst)) => {
                    // Scalar form: `lo + i` maps to dst with its last UTF-16 unit advanced by i.
                    let Some(units) = range_destination_units(dst) else {
                        exact = false;
                        at += 3;
                        continue;
                    };
                    if lo_code > hi_code || lo_code > MAX_CID {
                        exact = false;
                        at += 3;
                        continue;
                    }
                    let hi_code = hi_code.min(MAX_CID);
                    let count = (hi_code - lo_code) as usize + 1;
                    if count > budget {
                        exact = false;
                        break;
                    }
                    budget -= count;
                    let (last, head) = units.split_last().expect("non-empty by construction");
                    for offset in 0..=(hi_code - lo_code) {
                        let Some(unit) =
                            u16::try_from(offset).ok().and_then(|o| last.checked_add(o))
                        else {
                            exact = false; // destination would run past U+FFFF
                            break;
                        };
                        let mut full = head.to_vec();
                        full.push(unit);
                        map.insert(lo_code + offset, units_to_string(&full));
                    }
                    at += 3;
                    continue;
                }
                Some(CmapToken::Open) => {
                    // Array form.
                    let mut dests = Vec::new();
                    let mut idx = at + 3;
                    let mut closed = false;
                    while let Some(tok) = tokens.get(idx) {
                        match tok {
                            CmapToken::Hex(h) => match bounded_destination(h) {
                                Some(text) => dests.push(text),
                                None => {
                                    exact = false;
                                    dests.push(String::new());
                                }
                            },
                            CmapToken::Close => {
                                closed = true;
                                idx += 1;
                                break;
                            }
                            CmapToken::Open => {
                                exact = false;
                            }
                        }
                        idx += 1;
                    }
                    if !closed {
                        exact = false;
                        break; // unbalanced: the rest of the block cannot be trusted
                    }
                    (dests, idx)
                }
                _ => {
                    exact = false;
                    break;
                }
            };
            // Array form: code `lo + i` maps to the i-th listed destination, and only those.
            if lo_code > hi_code || lo_code > MAX_CID {
                exact = false;
                at = next;
                continue;
            }
            let wanted = (hi_code.min(MAX_CID) - lo_code) as usize + 1;
            if destinations.len() as u64 != u64::from(hi_code - lo_code) + 1 {
                exact = false; // a short or long array: map what is listed, invent nothing
            }
            for (offset, dst) in destinations.into_iter().take(wanted).enumerate() {
                if budget == 0 {
                    exact = false;
                    break;
                }
                budget -= 1;
                map.insert(lo_code + offset as u32, dst);
            }
            at = next;
        }
    }

    work.cmap_assignments = work.cmap_assignments.saturating_sub(allowed - budget);
    (map, exact)
}

/// The character map `font` carries, by code, and whether all of it was read.
#[cfg(feature = "redact")]
#[doc(hidden)]
pub fn to_unicode(doc: &Document, font: &Dictionary) -> (HashMap<u32, String>, bool) {
    parse_to_unicode(doc, font, &mut FontWork::new())
}

/// The default width, the widths by CID of a Type0 font, and whether all of them were read.
#[cfg(feature = "redact")]
#[doc(hidden)]
pub fn cid_widths(doc: &Document, font: &Dictionary) -> (f64, HashMap<u32, f64>, bool) {
    parse_cid_widths_charged(doc, font, &mut FontWork::new())
}

/// What the codes of `font` read as, with the bytes of one code, for text the page graph does not
/// walk.
#[cfg(feature = "redact")]
#[doc(hidden)]
pub fn font_unicode(doc: &Document, font: &Dictionary) -> (usize, HashMap<u32, String>) {
    if font
        .get(b"Subtype")
        .and_then(Object::as_name)
        .is_ok_and(|subtype| subtype == b"Type0")
    {
        return (2, to_unicode(doc, font).0);
    }
    // lopdf reads the encoding only of a dictionary that names itself a font; a viewer does not ask.
    let typed = (!font.has_type(b"Font")).then(|| {
        let mut typed = font.clone();
        typed.set("Type", Object::Name(b"Font".to_vec()));
        typed
    });
    let font = typed.as_ref().unwrap_or(font);
    let Ok(encoding) = font.get_font_encoding_with_limit(doc, MAX_FONT_ENCODING_BYTES) else {
        return (1, HashMap::new());
    };
    let map = (0u32..=255)
        .filter_map(|code| {
            Document::decode_text(&encoding, &[code as u8])
                .ok()
                .filter(|s| !s.is_empty())
                .map(|s| (code, s))
        })
        .collect();
    (1, map)
}

pub(super) fn extract_blocks<'a>(text: &'a str, begin: &str, end: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(begin) {
        let after_begin = &rest[start + begin.len()..];
        let Some(end_idx) = after_begin.find(end) else {
            break;
        };
        out.push(&after_begin[..end_idx]);
        rest = &after_begin[end_idx + end.len()..];
    }
    out
}

pub(super) fn hex_to_u32(tok: &str) -> Option<u32> {
    u32::from_str_radix(tok, 16).ok()
}

/// [`hex_to_unicode_string`] for a `ToUnicode` destination, or `None` when it is longer than
/// [`MAX_CMAP_DESTINATION_UNITS`] UTF-16 units (the entry is then not read).
pub(super) fn bounded_destination(tok: &str) -> Option<String> {
    (tok.len() <= MAX_CMAP_DESTINATION_UNITS * 4).then(|| hex_to_unicode_string(tok))
}

/// Decodes a hex token as big-endian UTF-16 code units (the `ToUnicode` CMap convention).
pub(super) fn hex_to_unicode_string(tok: &str) -> String {
    let bytes: Vec<u8> = (0..tok.len())
        .step_by(2)
        .filter_map(|i| {
            tok.get(i..i + 2)
                .and_then(|b| u8::from_str_radix(b, 16).ok())
        })
        .collect();
    #[allow(clippy::chunks_exact_to_as_chunks)] // `as_chunks` availability not pinned here.
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

// -------------------------------------------------------------------------------------------
// §5.2/§5.3 — Stream walker: graphics/text state, glyph geometry, painted-bounds inventory
// -------------------------------------------------------------------------------------------
