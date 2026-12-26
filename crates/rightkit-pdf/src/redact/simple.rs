//! An embedded simple TrueType or CFF font that lost a code cannot be cut in place: its program,
//! and the names and order of its glyphs, say what was removed. It is written again as a Type0,
//! `Identity-H` font made of the kept text alone: codes numbered in the order the redacted document
//! first shows them, a program with no character map and no glyph names, a new subset tag. Each
//! one-byte code becomes a two-byte code, and word spacing, which applies only to the single byte
//! 32, is written as `TJ` numbers.
//!
//! The glyph of a code is found as ISO 32000 says a reader finds it. A code whose glyph cannot be
//! found that way refuses the redaction: a wrong glyph would read right and look wrong.

use std::collections::{HashMap, HashSet};

use lopdf::content::Operation;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use ttf_parser::{GlyphId, PlatformId};

use super::fonts::{self, Names, Rekeyed};
use super::{deref_obj, dict_at_mut, number_object, numbers, stored, RedactError};
use crate::inspect::{differences_names, font_unicode, glyph_name_char, object_number, to_unicode};

/// Most a TrueType advance may differ from the width the PDF gives, in thousandths of the size.
const WIDTH_TOLERANCE: f64 = 15.0;

// ---------------------------------------------------------------------------------------------
// Tables of a font program
// ---------------------------------------------------------------------------------------------

/// Where table `tag` of the sfnt `font` lies.
fn table(font: &[u8], tag: &[u8; 4]) -> Option<std::ops::Range<usize>> {
    let count = usize::from(u16::from_be_bytes(font.get(4..6)?.try_into().ok()?));
    let records = font.get(12..12 + 16 * count)?;
    let record = records
        .as_chunks::<16>()
        .0
        .iter()
        .find(|record| &record[..4] == tag)?;
    let at = |from: usize| -> Option<usize> {
        usize::try_from(u32::from_be_bytes(record[from..from + 4].try_into().ok()?)).ok()
    };
    let start = at(8)?;
    let end = start.checked_add(at(12)?)?;
    font.get(start..end)?;
    Some(start..end)
}

/// An OpenType font that holds the compact font `cff` and nothing else, which is what the
/// subsetter reads.
fn wrapped(cff: &[u8]) -> Option<Vec<u8>> {
    let mut out = b"OTTO".to_vec();
    for value in [1u16, 16, 0, 0] {
        out.extend(value.to_be_bytes());
    }
    out.extend(b"CFF ");
    for value in [0u32, 28, u32::try_from(cff.len()).ok()?] {
        out.extend(value.to_be_bytes());
    }
    out.extend(cff);
    Some(out)
}

/// Takes the glyph names out of a TrueType program: its `post` table says nothing but its header.
pub(super) fn strip_glyph_names(font: &mut [u8]) {
    let Some(post) = table(font, b"post") else {
        return;
    };
    let post = &mut font[post];
    if post.len() >= 32 && post[..4] == [0, 2, 0, 0] {
        post[..4].copy_from_slice(&[0, 3, 0, 0]);
        post[32..].fill(0);
    }
}

// ---------------------------------------------------------------------------------------------
// The glyph of a code
// ---------------------------------------------------------------------------------------------

/// What the font dictionary says about its codes.
struct Codes<'a> {
    /// `/Differences`: the glyph name of a code.
    differences: HashMap<u32, &'a Vec<u8>>,
    /// The named base encoding, and what its codes stand for.
    base: Option<(Vec<u8>, HashMap<u32, String>)>,
    has_encoding: bool,
    symbolic: bool,
}

/// What the codes of the named encoding `name` stand for.
fn encoding_text(doc: &Document, name: &[u8]) -> HashMap<u32, String> {
    let font = dictionary! { "Type" => "Font", "Encoding" => Object::Name(name.to_vec()) };
    font_unicode(doc, &font).1
}

fn codes<'a>(doc: &'a Document, font: &'a Dictionary, flags: i64) -> Codes<'a> {
    let encoding = font.get(b"Encoding").ok().and_then(|o| deref_obj(doc, o));
    let (differences, base) = match encoding {
        Some(Object::Name(name)) => (HashMap::new(), Some(name.clone())),
        Some(Object::Dictionary(dict)) => (
            dict.get(b"Differences")
                .ok()
                .and_then(|o| deref_obj(doc, o))
                .and_then(|o| o.as_array().ok())
                .map(|items| differences_names(items))
                .unwrap_or_default(),
            dict.get(b"BaseEncoding")
                .and_then(Object::as_name)
                .ok()
                .map(<[u8]>::to_vec),
        ),
        _ => (HashMap::new(), None),
    };
    Codes {
        differences,
        base: base.map(|name| {
            let text = encoding_text(doc, &name);
            (name, text)
        }),
        has_encoding: encoding.is_some(),
        symbolic: flags & 4 != 0,
    }
}

fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// The glyph of `code` in a TrueType program.
fn truetype_glyph(
    doc: &Document,
    face: &ttf_parser::Face<'_>,
    codes: &Codes<'_>,
    mac: &HashMap<u32, String>,
    code: u32,
) -> Option<u16> {
    let in_table = |platform: PlatformId, encoding: u16, point: u32| {
        let subtables = face.tables().cmap?.subtables;
        let subtable = subtables
            .into_iter()
            .find(|t| t.platform_id == platform && t.encoding_id == encoding)?;
        subtable
            .glyph_index(point)
            .map(|glyph| glyph.0)
            .filter(|glyph| *glyph != 0)
    };
    let name = codes.differences.get(&code);
    let by_name = || {
        let character = match name {
            Some(name) => glyph_name_char(doc, name),
            None => match &codes.base {
                Some((_, text)) => text.get(&code).and_then(|t| single(t)),
                None => encoding_text(doc, b"StandardEncoding")
                    .get(&code)
                    .and_then(|t| single(t)),
            },
        };
        character
            .and_then(|c| in_table(PlatformId::Windows, 1, u32::from(c)))
            .or_else(|| {
                let in_mac = match (&codes.base, name) {
                    (Some((base, _)), None) if base.as_slice() == b"MacRomanEncoding" => Some(code),
                    _ => character.and_then(|c| {
                        mac.iter()
                            .find(|(_, text)| single(text) == Some(c))
                            .map(|(at, _)| *at)
                    }),
                };
                in_table(PlatformId::Macintosh, 0, in_mac?)
            })
            .or_else(|| {
                let name = std::str::from_utf8(name?).ok()?;
                face.glyph_index_by_name(name)
                    .map(|glyph| glyph.0)
                    .filter(|glyph| *glyph != 0)
            })
    };
    if codes.has_encoding && !codes.symbolic {
        return by_name();
    }
    [0u32, 0xF000, 0xF100, 0xF200]
        .into_iter()
        .find_map(|high| in_table(PlatformId::Windows, 0, high + code))
        .or_else(|| in_table(PlatformId::Macintosh, 0, code))
        .or_else(|| codes.has_encoding.then(by_name).flatten())
}

/// The glyph of `code` in a compact font, whose glyphs have names.
fn compact_glyph(
    cff: &ttf_parser::cff::Table<'_>,
    codes: &Codes<'_>,
    named: &HashMap<char, Vec<u16>>,
    code: u32,
    width: f64,
) -> Option<u16> {
    let found = |glyph: GlyphId| (glyph.0 != 0).then_some(glyph.0);
    if let Some(name) = codes.differences.get(&code) {
        let name = std::str::from_utf8(name).ok()?;
        return cff.glyph_index_by_name(name).and_then(found);
    }
    let Some((_, text)) = &codes.base else {
        return cff.glyph_index(u8::try_from(code).ok()?).and_then(found);
    };
    let glyphs = named.get(&single(text.get(&code)?)?)?;
    let scale = f64::from(cff.matrix().sx) * 1000.0;
    let fits = |glyph: &&u16| {
        cff.glyph_width(GlyphId(**glyph))
            .is_some_and(|w| (f64::from(w) * scale - width).abs() <= WIDTH_TOLERANCE)
    };
    glyphs.iter().find(fits).or_else(|| glyphs.first()).copied()
}

// ---------------------------------------------------------------------------------------------
// The new font
// ---------------------------------------------------------------------------------------------

/// The new code of each old one, and the width of the code 32 when the font has no glyph for it.
type Reencoded = (HashMap<u32, u32>, Option<f64>);

/// Writes font `id`, whose codes in `order` are still shown, as a Type0 font of them alone. A space
/// the font has no glyph for gets no code: the pen is moved over it, so that no missing-glyph box
/// is drawn.
pub(super) fn reencode(
    doc: &mut Document,
    id: ObjectId,
    order: &[u32],
) -> Result<Reencoded, RedactError> {
    let refuse = |kind: &'static str| fonts::unsupported(id, kind);
    let unreadable = "simple font whose parts cannot be read";
    let font = fonts::font_dict(doc, id)
        .cloned()
        .ok_or_else(|| refuse(unreadable))?;
    let mut descriptor = fonts::descriptor(doc, &font)
        .cloned()
        .ok_or_else(|| refuse(unreadable))?;
    let programs = fonts::programs(doc, &font);
    let &[(_, program)] = programs.as_slice() else {
        return Err(refuse(unreadable));
    };
    let program = doc
        .get_object(program)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(stored::decoded)
        .ok_or_else(|| refuse(unreadable))?;

    // A compact font, bare or inside OpenType; otherwise TrueType outlines.
    let sfnt = [&[0, 1, 0, 0][..], b"true", b"OTTO"]
        .iter()
        .any(|magic| program.starts_with(magic));
    let compact: Option<Vec<u8>> = match (sfnt, program.first()) {
        (true, _) => table(&program, b"CFF ").map(|range| program[range].to_vec()),
        (false, Some(1)) => Some(program.clone()),
        _ => return Err(refuse("font program of an unknown kind")),
    };

    let read: &Document = doc;
    let number = |o: &Object| deref_obj(read, o).and_then(object_number);
    let widths: Vec<f64> = font
        .get(b"Widths")
        .ok()
        .and_then(|o| deref_obj(read, o))
        .and_then(|o| o.as_array().ok())
        .ok_or_else(|| refuse("simple font without widths"))?
        .iter()
        .map(|w| number(w).unwrap_or(0.0))
        .collect();
    let first = font.get(b"FirstChar").and_then(Object::as_i64).unwrap_or(0);
    let missing = descriptor
        .get(b"MissingWidth")
        .ok()
        .and_then(number)
        .unwrap_or(0.0);
    let width_of = |code: u32| {
        usize::try_from(i64::from(code).saturating_sub(first))
            .ok()
            .and_then(|at| widths.get(at))
            .copied()
            .unwrap_or(missing)
    };

    let flags = descriptor
        .get(b"Flags")
        .and_then(Object::as_i64)
        .unwrap_or(0);
    let codes = codes(doc, &font, flags);
    let text = if font.has(b"ToUnicode") {
        let (map, exact) = to_unicode(doc, &font);
        if !exact {
            return Err(refuse("font whose character map cannot be read in full"));
        }
        map
    } else {
        font_unicode(doc, &font).1
    };

    let no_glyph = "font with a letter whose glyph cannot be found";
    let space = text.get(&32).is_none_or(|text| text.trim().is_empty());
    let mut blank = None;
    // The codes that have a glyph, and their glyphs.
    let mut drawn = Vec::with_capacity(order.len());
    let mut glyphs = Vec::with_capacity(order.len());
    if let Some(compact) = &compact {
        let cff = ttf_parser::cff::Table::parse(compact).ok_or_else(|| refuse(unreadable))?;
        if cff.glyph_cid(GlyphId(0)).is_some() {
            return Err(refuse("simple font with a CID-keyed program"));
        }
        let mut named: HashMap<char, Vec<u16>> = HashMap::new();
        for glyph in 1..cff.number_of_glyphs() {
            let character = cff
                .glyph_name(GlyphId(glyph))
                .and_then(|name| glyph_name_char(doc, name.as_bytes()));
            if let Some(character) = character {
                named.entry(character).or_default().push(glyph);
            }
        }
        for &code in order {
            match compact_glyph(&cff, &codes, &named, code, width_of(code)) {
                Some(glyph) => {
                    drawn.push(code);
                    glyphs.push(glyph);
                }
                None if code == 32 && space => blank = Some(width_of(code)),
                None => return Err(refuse(no_glyph)),
            }
        }
    } else {
        let face = ttf_parser::Face::parse(&program, 0).map_err(|_| refuse(unreadable))?;
        let mac = encoding_text(doc, b"MacRomanEncoding");
        let units = f64::from(face.units_per_em());
        for &code in order {
            match truetype_glyph(doc, &face, &codes, &mac, code) {
                Some(glyph) => {
                    let advance = face.glyph_hor_advance(GlyphId(glyph));
                    let fits = advance.is_some_and(|advance| {
                        (f64::from(advance) * 1000.0 / units - width_of(code)).abs()
                            <= WIDTH_TOLERANCE
                    });
                    if !fits {
                        return Err(refuse("font whose widths do not match its glyphs"));
                    }
                    drawn.push(code);
                    glyphs.push(glyph);
                }
                None if code == 32 && space => blank = Some(width_of(code)),
                None => return Err(refuse(no_glyph)),
            }
        }
    }

    // The subsetter numbers glyphs as they are asked for: in the order of the kept text.
    let mut remapper = subsetter::GlyphRemapper::new();
    let renumbered: Vec<u16> = glyphs.iter().map(|g| remapper.remap(*g)).collect();
    let input = match &compact {
        Some(compact) => wrapped(compact).ok_or_else(|| refuse(unreadable))?,
        None => program,
    };
    let mut subset = subsetter::subset(&input, 0, &remapper)
        .map_err(|_| refuse("font program that cannot be subset"))?;
    if compact.is_some() {
        let range = table(&subset, b"CFF ").ok_or_else(|| refuse(unreadable))?;
        subset = subset[range].to_vec();
    } else {
        strip_glyph_names(&mut subset);
    }

    // A compact CID font names a glyph by its own number; a TrueType one has a map.
    let mut map = HashMap::new();
    let mut shown: Vec<(u32, u32)> = Vec::new();
    let mut by_cid: HashMap<u32, f64> = HashMap::new();
    for (index, (&code, &glyph)) in drawn.iter().zip(&renumbered).enumerate() {
        let cid = if compact.is_some() {
            u32::from(glyph)
        } else {
            u32::try_from(index + 1).map_err(|_| refuse(unreadable))?
        };
        let width = width_of(code);
        if by_cid
            .insert(cid, width)
            .is_some_and(|other| other != width)
        {
            return Err(refuse("font that gives one glyph two widths"));
        }
        map.insert(code, cid);
        shown.push((cid, code));
    }
    let mut seen = HashSet::new();
    let mut entries: Vec<(u32, &String)> = shown
        .iter()
        .filter(|(cid, _)| seen.insert(*cid))
        .filter_map(|(cid, code)| Some((*cid, text.get(code)?)))
        .collect();
    entries.sort_by_key(|(cid, _)| *cid);
    let characters = doc.add_object(fonts::cmap(2, &entries));

    let mut cids: Vec<(u32, f64)> = by_cid.into_iter().collect();
    cids.sort_by_key(|(cid, _)| *cid);
    let w: Vec<Object> = cids
        .iter()
        .flat_map(|(cid, width)| {
            [
                Object::Integer(i64::from(*cid)),
                Object::Array(vec![Object::Real(*width as f32)]),
            ]
        })
        .collect();

    let base = font
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .unwrap_or(b"Font")
        .to_vec();
    let name = Object::Name(fonts::tagged(&base, &subset));
    for key in [
        &b"FontFile"[..],
        b"FontFile2",
        b"FontFile3",
        b"CharSet",
        b"CIDSet",
    ] {
        descriptor.remove(key);
    }
    descriptor.set("FontName", name.clone());
    descriptor.set("Flags", (flags & !32) | 4);

    let mut cid = dictionary! {
        "Type" => "Font",
        "BaseFont" => name.clone(),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
        "DW" => 1000,
        "W" => w,
    };
    if compact.is_some() {
        let program = doc.add_object(Stream::new(
            dictionary! { "Subtype" => "CIDFontType0C" },
            subset,
        ));
        descriptor.set("FontFile3", program);
        cid.set("Subtype", "CIDFontType0");
    } else {
        let length = subset.len() as i64;
        let program = doc.add_object(Stream::new(dictionary! { "Length1" => length }, subset));
        descriptor.set("FontFile2", program);
        cid.set("Subtype", "CIDFontType2");
        let mut gids = vec![0u8; (drawn.len() + 1) * 2];
        for (chunk, glyph) in gids[2..].as_chunks_mut::<2>().0.iter_mut().zip(&renumbered) {
            chunk.copy_from_slice(&glyph.to_be_bytes());
        }
        let gids = doc.add_object(Stream::new(Dictionary::new(), gids));
        cid.set("CIDToGIDMap", gids);
    }
    let descriptor = doc.add_object(descriptor);
    cid.set("FontDescriptor", descriptor);
    let cid = doc.add_object(cid);
    let written = dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => name,
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(cid)],
        "ToUnicode" => characters,
    };
    doc.set_object(id, written);
    forget_in_form(doc, id);
    Ok((map, blank))
}

/// Writes the compact CID font `id` (`CIDFontType0`, `Identity-H`), whose codes in `order` are
/// still shown, again with their glyphs alone, numbered in that order. Returns the new code of each
/// old one.
pub(super) fn recompact(
    doc: &mut Document,
    id: ObjectId,
    order: &[u32],
) -> Result<HashMap<u32, u32>, RedactError> {
    let refuse = |kind: &'static str| fonts::unsupported(id, kind);
    let unreadable = "Type0 font whose parts cannot be read";
    let mut font = fonts::font_dict(doc, id)
        .cloned()
        .ok_or_else(|| refuse(unreadable))?;
    let mut descriptor = fonts::descriptor(doc, &font)
        .cloned()
        .ok_or_else(|| refuse(unreadable))?;
    let programs = fonts::programs(doc, &font);
    let &[(_, program)] = programs.as_slice() else {
        return Err(refuse(unreadable));
    };
    let program = doc
        .get_object(program)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(stored::decoded)
        .ok_or_else(|| refuse(unreadable))?;
    let compact = match program.first() {
        Some(1) => program,
        _ => table(&program, b"CFF ")
            .map(|range| program[range].to_vec())
            .ok_or_else(|| refuse("font program of an unknown kind"))?,
    };
    let cff = ttf_parser::cff::Table::parse(&compact).ok_or_else(|| refuse(unreadable))?;
    // In a CID-keyed program the character set says which glyph a CID is; otherwise it is its own.
    let keyed: Option<HashMap<u16, u16>> = cff.glyph_cid(GlyphId(0)).is_some().then(|| {
        (0..cff.number_of_glyphs())
            .filter_map(|glyph| Some((cff.glyph_cid(GlyphId(glyph))?, glyph)))
            .collect()
    });
    let mut remapper = subsetter::GlyphRemapper::new();
    let mut codes = Vec::with_capacity(order.len());
    for &old in order {
        let glyph = u16::try_from(old).ok().and_then(|cid| match &keyed {
            Some(map) => map.get(&cid).copied(),
            None => (cid < cff.number_of_glyphs()).then_some(cid),
        });
        let glyph =
            glyph.ok_or_else(|| refuse("font with a letter whose glyph cannot be found"))?;
        codes.push((old, u32::from(remapper.remap(glyph))));
    }
    let (default_width, widths, complete) = crate::inspect::cid_widths(doc, &font);
    if !complete {
        return Err(refuse("font whose widths cannot be read in full"));
    }
    let (map, exact) = to_unicode(doc, &font);
    if !exact {
        return Err(refuse("font whose character map cannot be read in full"));
    }
    let input = wrapped(&compact).ok_or_else(|| refuse(unreadable))?;
    let subset = subsetter::subset(&input, 0, &remapper)
        .map_err(|_| refuse("font program that cannot be subset"))?;
    let range = table(&subset, b"CFF ").ok_or_else(|| refuse(unreadable))?;
    let subset = subset[range].to_vec();

    codes.sort_by_key(|(_, new)| *new);
    let entries: Vec<(u32, &String)> = codes
        .iter()
        .filter_map(|(old, new)| Some((*new, map.get(old)?)))
        .collect();
    let characters = doc.add_object(fonts::cmap(2, &entries));
    let w: Vec<Object> = codes
        .iter()
        .flat_map(|(old, new)| {
            let width = widths.get(old).copied().unwrap_or(default_width);
            [
                Object::Integer(i64::from(*new)),
                Object::Array(vec![Object::Real(width as f32)]),
            ]
        })
        .collect();

    let base = font
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .unwrap_or(b"Font")
        .to_vec();
    let name = Object::Name(fonts::tagged(&base, &subset));
    let program = doc.add_object(Stream::new(
        dictionary! { "Subtype" => "CIDFontType0C" },
        subset,
    ));
    for key in [&b"FontFile"[..], b"FontFile2", b"CharSet", b"CIDSet"] {
        descriptor.remove(key);
    }
    descriptor.set("FontFile3", program);
    descriptor.set("FontName", name.clone());
    let descriptor = doc.add_object(descriptor);
    let cid = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType0",
        "BaseFont" => name.clone(),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
        "DW" => Object::Real(default_width as f32),
        "W" => w,
        "FontDescriptor" => descriptor,
    });
    font.set("DescendantFonts", vec![Object::Reference(cid)]);
    font.set("ToUnicode", characters);
    font.set("BaseFont", name);
    doc.set_object(id, font);
    Ok(codes.into_iter().collect())
}

/// A field writes its value with one-byte codes: the font leaves the form's default resources.
fn forget_in_form(doc: &mut Document, font: ObjectId) {
    let Some(slot) = fonts::form_slot(doc, b"Font") else {
        return;
    };
    if let Some(list) = dict_at_mut(doc, &slot) {
        let named: Vec<Vec<u8>> = list
            .iter()
            .filter(|(_, value)| value.as_reference().is_ok_and(|id| id == font))
            .map(|(name, _)| name.clone())
            .collect();
        for name in named {
            list.remove(&name);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Writing the new codes
// ---------------------------------------------------------------------------------------------

/// The text state that says what a new code and a `TJ` number are worth.
#[derive(Clone, Copy)]
struct State {
    font: Option<ObjectId>,
    size: f64,
    scale: f64,
    /// Word spacing; `None` when it is inherited from content that is not known.
    word: Option<f64>,
    /// Character spacing, likewise.
    letter: Option<f64>,
}

/// A string being written again.
struct Writer {
    items: Vec<Object>,
    /// The `TJ` numbers read since the last string.
    number: f64,
    /// Movement not written yet, in text space: word spacing, and spaces that are not drawn.
    owed: f64,
}

impl Writer {
    /// Writes the string `text`, after the movement that is due before it.
    fn string(&mut self, text: Vec<u8>, format: StringFormat, state: State) -> Option<()> {
        let mut number = self.number;
        if self.owed != 0.0 {
            let unit = state.size * state.scale;
            if unit == 0.0 {
                return None;
            }
            number -= self.owed * 1000.0 / unit;
            number = (number * 1e4).round() / 1e4;
        }
        if number != 0.0 {
            self.items.push(number_object(number));
        }
        self.number = 0.0;
        self.owed = 0.0;
        self.items.push(Object::String(text, format));
        Some(())
    }
}

/// Writes the new codes of the fonts in `rekeyed` into `ops`. `None` when nothing changes; the
/// error names the font of text that cannot be written again. `inherited` says that word spacing
/// at the start is not known.
pub(super) fn recode_ops(
    ops: &[Operation],
    names: &Names,
    rekeyed: &HashMap<ObjectId, Rekeyed>,
    inherited: bool,
) -> Result<Option<(Vec<Operation>, ObjectId)>, ObjectId> {
    let mut state = State {
        font: None,
        size: 0.0,
        scale: 1.0,
        word: (!inherited).then_some(0.0),
        letter: (!inherited).then_some(0.0),
    };
    let mut saved = Vec::new();
    let mut writer = Writer {
        items: Vec::new(),
        number: 0.0,
        owed: 0.0,
    };
    let mut changed = None;
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        let value = numbers(&op.operands).last().copied();
        let name = || op.operands.first().and_then(|o| o.as_name().ok());
        match op.operator.as_str() {
            "q" => saved.push(state),
            "Q" => state = saved.pop().unwrap_or(state),
            "Tf" => {
                state.font = name().and_then(|name| names.fonts.get(name)).copied();
                state.size = value.unwrap_or(state.size);
            }
            "gs" => {
                if let Some(&(font, size)) = name().and_then(|name| names.states.get(name)) {
                    state.font = Some(font);
                    state.size = size;
                }
            }
            "Tz" => state.scale = value.map_or(state.scale, |v| v / 100.0),
            "Tw" => state.word = value.or(state.word),
            "Tc" => state.letter = value.or(state.letter),
            // The next text starts from the line matrix: what is owed no longer matters.
            "BT" | "ET" | "Td" | "TD" | "Tm" | "T*" => writer.owed = 0.0,
            "Tj" | "TJ" | "'" | "\"" => {
                if matches!(op.operator.as_str(), "'" | "\"") {
                    writer.owed = 0.0;
                }
                if op.operator == "\"" {
                    state.word = op.operands.first().and_then(object_number).or(state.word);
                    state.letter = op.operands.get(1).and_then(object_number).or(state.letter);
                }
                let shown: &[Object] = match (op.operator.as_str(), op.operands.last()) {
                    ("TJ", Some(Object::Array(items))) => items,
                    ("TJ", _) | (_, None) => &[],
                    _ => &op.operands[op.operands.len() - 1..],
                };
                let font = state.font.and_then(|id| Some((id, rekeyed.get(&id)?)));
                let owing = writer.owed != 0.0;
                for item in shown {
                    let Object::String(text, format) = item else {
                        writer.number += object_number(item).unwrap_or(0.0);
                        continue;
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let Some((id, font)) = font else {
                        writer
                            .string(text.clone(), *format, state)
                            .ok_or(state.font.unwrap_or_default())?;
                        continue;
                    };
                    if !font.simple {
                        if text.len() % 2 != 0 {
                            return Err(id);
                        }
                        let mut new = Vec::with_capacity(text.len());
                        for pair in text.as_chunks::<2>().0 {
                            let old = u32::from(u16::from_be_bytes([pair[0], pair[1]]));
                            let code = font.codes.get(&old).copied();
                            let code = code.and_then(|c| u16::try_from(c).ok()).ok_or(id)?;
                            new.extend(code.to_be_bytes());
                        }
                        writer.string(new, *format, state).ok_or(id)?;
                        continue;
                    }
                    let mut new = Vec::with_capacity(text.len() * 2);
                    for &byte in text {
                        // The movement the new code does not make by itself.
                        let mut moves = 0.0;
                        if let Some(width) = font.blank.filter(|_| byte == 32) {
                            let spacing = state.word.ok_or(id)? + state.letter.ok_or(id)?;
                            moves = width / 1000.0 * state.size + spacing;
                        } else {
                            let code = font.codes.get(&u32::from(byte)).copied();
                            let code = code.and_then(|c| u16::try_from(c).ok()).ok_or(id)?;
                            new.extend(code.to_be_bytes());
                            if byte == 32 {
                                moves = state.word.ok_or(id)?;
                            }
                        }
                        if moves != 0.0 {
                            if !new.is_empty() {
                                let part = std::mem::take(&mut new);
                                writer.string(part, *format, state).ok_or(id)?;
                            }
                            writer.owed += moves * state.scale;
                        }
                    }
                    if !new.is_empty() {
                        writer.string(new, *format, state).ok_or(id)?;
                    }
                }
                if font.is_none() && !owing {
                    writer.number = 0.0;
                    writer.items.clear();
                    out.push(op.clone());
                    continue;
                }
                if writer.items.is_empty() {
                    // Nothing is drawn: the movement waits for the next string.
                    writer.owed -= writer.number / 1000.0 * state.size * state.scale;
                } else if writer.number != 0.0 {
                    // A number the content ended its show with.
                    writer.items.push(number_object(writer.number));
                }
                writer.number = 0.0;
                let items = std::mem::take(&mut writer.items);
                changed = changed.or_else(|| Some(state.font.unwrap_or_default()));
                if op.operator == "\"" {
                    if let [word, letter, _] = &op.operands[..] {
                        out.push(Operation::new("Tw", vec![word.clone()]));
                        out.push(Operation::new("Tc", vec![letter.clone()]));
                    }
                }
                if matches!(op.operator.as_str(), "'" | "\"") {
                    out.push(Operation::new("T*", vec![]));
                }
                match items.as_slice() {
                    [] => {}
                    [text @ Object::String(..)] => {
                        out.push(Operation::new("Tj", vec![text.clone()]));
                    }
                    _ => out.push(Operation::new("TJ", vec![Object::Array(items)])),
                }
                continue;
            }
            _ => {}
        }
        out.push(op.clone());
    }
    Ok(changed.map(|font| (out, font)))
}
