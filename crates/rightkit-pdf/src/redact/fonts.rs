//! Fonts of a redacted copy. A font that drew a removed glyph keeps nothing of it: no character
//! map entry, width or glyph outline for a code that is no longer shown anywhere, and no code order
//! that comes from the removed text. A font for which that cannot be done refuses the redaction.
//!
//! - **Type0, `Identity-H`, `CIDFontType2` with a TrueType program**: subset again with the codes
//!   shown, numbered in the order the redacted document first shows them.
//! - **A font with no program in the file**: character map, widths and encoding differences cut to
//!   the codes shown.
//! - **An embedded simple font with a standard named encoding that lost no code**: the same cut.
//! - **An embedded simple TrueType or CFF font** otherwise: written again as Type0 (`simple`).
//! - **Type0, `Identity-H`, `CIDFontType0` with a compact program**: subset again the same way.
//! - **Refused**: a classic Type1 (`FontFile`) font that lost a code, Type 3 and Type0 encodings
//!   other than `Identity-H`.
//! - **A font nothing shows any more** leaves every resource list, whatever its kind.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use super::{
    content_users, deref_obj, dict_at, dict_at_mut, dict_of, list_slot, simple, stored, unreadable,
    RedactError, Slot,
};
use crate::inspect::{cid_widths, font_unicode, object_number, to_unicode, ContentBudget};

/// The resource lists whose entries are made objects of their own.
const OWNED: [&[u8]; 3] = [b"Font", b"ExtGState", b"Properties"];
const PROGRAMS: [&[u8]; 3] = [b"FontFile", b"FontFile2", b"FontFile3"];
const STANDARD: [&[u8]; 3] = [b"WinAnsiEncoding", b"MacRomanEncoding", b"StandardEncoding"];

pub(super) fn unsupported(id: ObjectId, kind: &'static str) -> RedactError {
    RedactError::UnsupportedFont {
        page: 0,
        id: id.0,
        generation: id.1,
        kind,
    }
}

// ---------------------------------------------------------------------------------------------
// Content and what it shows
// ---------------------------------------------------------------------------------------------

/// One content and the object whose `/Resources` it uses.
pub(super) struct Unit {
    pub(super) holder: Option<ObjectId>,
    pub(super) streams: Vec<ObjectId>,
}

/// The appearance streams of the annotation `dict`.
pub(super) fn appearances_of(doc: &Document, dict: &Dictionary) -> Vec<ObjectId> {
    let stream = |value: &Object| {
        let id = value.as_reference().ok()?;
        doc.get_object(id).ok()?.as_stream().ok()?;
        Some(id)
    };
    let mut out = Vec::new();
    let looks = dict
        .get(b"AP")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok());
    for (_, look) in looks.into_iter().flat_map(|looks| looks.iter()) {
        match deref_obj(doc, look) {
            Some(Object::Dictionary(states)) => {
                out.extend(states.iter().filter_map(|(_, state)| stream(state)))
            }
            _ => out.extend(stream(look)),
        }
    }
    out
}

/// The appearance streams of every annotation.
pub(super) fn appearance_streams(doc: &Document) -> Vec<ObjectId> {
    doc.objects
        .values()
        .filter_map(dict_of)
        .flat_map(|dict| appearances_of(doc, dict))
        .collect()
}

fn has_resources(doc: &Document, id: ObjectId) -> bool {
    doc.get_object(id)
        .ok()
        .and_then(dict_of)
        .is_some_and(|dict| dict.has(b"Resources"))
}

/// Every content of the document, each once, pages first in page order; with what could not be
/// found.
pub(super) fn units(doc: &Document) -> (Vec<Unit>, Vec<ObjectId>) {
    let mut seen: HashSet<(Option<ObjectId>, Vec<ObjectId>)> = HashSet::new();
    let mut out = Vec::new();
    let mut lost = Vec::new();
    let users = content_users(doc)
        .into_iter()
        .map(|user| (user.holder, user.streams));
    let looks = appearance_streams(doc)
        .into_iter()
        .map(|id| (has_resources(doc, id).then_some(id), Some(vec![id])));
    for (holder, streams) in users.chain(looks) {
        match streams {
            Some(streams) => {
                if seen.insert((holder, streams.clone())) {
                    out.push(Unit { holder, streams });
                }
            }
            None => lost.extend(holder),
        }
    }
    (out, lost)
}

/// The operations of `streams` read as one. Content that does not parse strictly, and an inline
/// image whose data is filtered or was skipped, cannot be read.
pub(super) fn operations(
    doc: &Document,
    streams: &[ObjectId],
) -> Result<Vec<Operation>, RedactError> {
    let first = streams.first().copied().unwrap_or((0, 0));
    let mut budget = ContentBudget::new();
    let mut bytes = Vec::new();
    for id in streams {
        bytes.extend(
            budget
                .decode_stream(doc, *id)
                .map_err(|_| unreadable(*id))?,
        );
        bytes.push(b'\n');
    }
    let content = budget.parse(&bytes, true).map_err(|_| unreadable(first))?;
    let plain = content
        .operations
        .iter()
        .filter(|op| op.operator == "BI")
        .all(|op| {
            matches!(op.operands.as_slice(), [Object::Stream(image)]
                if !image.dict.has(b"F") && !image.dict.has(b"Filter"))
        });
    if !plain {
        return Err(unreadable(first));
    }
    Ok(content.operations)
}

/// The fonts a resource set names, directly and through a graphics state.
pub(super) struct Names {
    pub(super) fonts: HashMap<Vec<u8>, ObjectId>,
    /// The font and size of a graphics state.
    pub(super) states: HashMap<Vec<u8>, (ObjectId, f64)>,
}

pub(super) fn names(doc: &Document, holder: Option<ObjectId>) -> Names {
    let list = |kind: &'static [u8]| {
        holder
            .and_then(|id| list_slot(doc, id, kind))
            .and_then(|slot| dict_at(doc, &slot))
            .into_iter()
            .flat_map(|list| list.iter())
    };
    let fonts = list(b"Font")
        .filter_map(|(name, value)| Some((name.clone(), value.as_reference().ok()?)))
        .collect();
    let states = list(b"ExtGState")
        .filter_map(|(name, value)| {
            let state = deref_obj(doc, value)?.as_dict().ok()?;
            let font = deref_obj(doc, state.get(b"Font").ok()?)?.as_array().ok()?;
            let size = font.get(1).and_then(object_number).unwrap_or(0.0);
            Some((name.clone(), (font.first()?.as_reference().ok()?, size)))
        })
        .collect();
    Names { fonts, states }
}

/// Calls `show` with the font in force for each string that `ops` show.
pub(super) fn each_show(
    ops: &mut [Operation],
    names: &Names,
    mut show: impl FnMut(Option<ObjectId>, &mut Vec<u8>),
) {
    let mut font: Option<ObjectId> = None;
    let mut saved = Vec::new();
    for op in ops {
        match op.operator.as_str() {
            "q" => saved.push(font),
            "Q" => font = saved.pop().unwrap_or(font),
            "Tf" => {
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                font = name.and_then(|name| names.fonts.get(name)).copied();
            }
            "gs" => {
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                if let Some((id, _)) = name.and_then(|name| names.states.get(name)) {
                    font = Some(*id);
                }
            }
            "Tj" | "'" | "\"" => {
                if let Some(Object::String(text, _)) = op.operands.last_mut() {
                    if !text.is_empty() {
                        show(font, text);
                    }
                }
            }
            "TJ" => {
                if let Some(Object::Array(items)) = op.operands.first_mut() {
                    for item in items {
                        if let Object::String(text, _) = item {
                            if !text.is_empty() {
                                show(font, text);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn font_dict(doc: &Document, id: ObjectId) -> Option<&Dictionary> {
    doc.get_object(id).ok()?.as_dict().ok()
}

fn subtype(dict: &Dictionary) -> &[u8] {
    dict.get(b"Subtype")
        .and_then(Object::as_name)
        .unwrap_or(b"")
}

/// Bytes of one code.
fn code_width(doc: &Document, id: ObjectId) -> usize {
    match font_dict(doc, id) {
        Some(dict) if subtype(dict) == b"Type0" => 2,
        _ => 1,
    }
}

fn is_font(dict: &Dictionary) -> bool {
    matches!(
        subtype(dict),
        b"Type0" | b"Type1" | b"MMType1" | b"TrueType" | b"Type3"
    )
}

fn descendant<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a Dictionary> {
    let all = deref_obj(doc, font.get(b"DescendantFonts").ok()?)?
        .as_array()
        .ok()?;
    deref_obj(doc, all.first()?)?.as_dict().ok()
}

pub(super) fn descriptor<'a>(doc: &'a Document, font: &'a Dictionary) -> Option<&'a Dictionary> {
    let of = if subtype(font) == b"Type0" {
        descendant(doc, font)?
    } else {
        font
    };
    deref_obj(doc, of.get(b"FontDescriptor").ok()?)?
        .as_dict()
        .ok()
}

/// The font program streams, with the key that says their kind.
pub(super) fn programs(doc: &Document, font: &Dictionary) -> Vec<(&'static [u8], ObjectId)> {
    let Some(descriptor) = descriptor(doc, font) else {
        return Vec::new();
    };
    PROGRAMS
        .into_iter()
        .filter_map(|key| Some((key, descriptor.get(key).ok()?.as_reference().ok()?)))
        .collect()
}

/// What a font stores that another font can also point at.
fn shares(doc: &Document, font: &Dictionary) -> Vec<ObjectId> {
    let mut out: Vec<ObjectId> = programs(doc, font).into_iter().map(|(_, id)| id).collect();
    out.extend(
        font.get(b"ToUnicode")
            .ok()
            .and_then(|o| o.as_reference().ok()),
    );
    out
}

#[derive(Default)]
struct FontUse {
    count: usize,
    /// Codes in the order first shown.
    order: Vec<u32>,
    seen: HashSet<u32>,
}

/// What the content of a document shows with each font.
#[derive(Default)]
pub(super) struct Census {
    fonts: BTreeMap<ObjectId, FontUse>,
    shares: BTreeMap<ObjectId, Vec<ObjectId>>,
    /// Content that shows text with no font of its own.
    unattributed: Option<ObjectId>,
    unreadable: BTreeSet<ObjectId>,
}

pub(super) fn census(doc: &Document) -> Census {
    let mut census = Census::default();
    for (id, object) in &doc.objects {
        if let Object::Dictionary(dict) = object {
            if is_font(dict) {
                census.shares.insert(*id, shares(doc, dict));
            }
        }
    }
    let (units, lost) = units(doc);
    census.unreadable.extend(lost);
    for unit in units {
        let first = unit.streams.first().copied().unwrap_or((0, 0));
        let Ok(mut ops) = operations(doc, &unit.streams) else {
            census.unreadable.insert(first);
            continue;
        };
        let names = names(doc, unit.holder);
        let Census {
            fonts,
            unattributed,
            ..
        } = &mut census;
        each_show(&mut ops, &names, |font, text| {
            let Some(font) = font else {
                unattributed.get_or_insert(first);
                return;
            };
            let used = fonts.entry(font).or_default();
            for code in text.chunks(code_width(doc, font)) {
                let code = code.iter().fold(0u32, |c, b| (c << 8) | u32::from(*b));
                used.count += 1;
                if used.seen.insert(code) {
                    used.order.push(code);
                }
            }
        });
    }
    census
}

// ---------------------------------------------------------------------------------------------
// Resource lists
// ---------------------------------------------------------------------------------------------

/// The list `kind` of the form's default resources.
pub(super) fn form_slot(doc: &Document, kind: &'static [u8]) -> Option<Slot> {
    let root = doc
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .ok()?;
    let mut slot: Slot = (root, Vec::new());
    for key in [&b"AcroForm"[..], b"DR", kind] {
        match dict_at(doc, &slot)?.get(key).ok()? {
            Object::Reference(id) => slot = (*id, Vec::new()),
            _ => slot.1.push(key),
        }
    }
    dict_at(doc, &slot).map(|_| slot)
}

pub(super) fn resource_slots(doc: &Document, kind: &'static [u8]) -> Vec<Slot> {
    let mut slots: Vec<Slot> = doc
        .objects
        .keys()
        .filter_map(|id| list_slot(doc, *id, kind))
        .collect();
    slots.sort();
    slots.dedup();
    slots
}

/// Makes every font, property list and graphics state written inside a resource list an object of
/// its own, so that it can be followed and taken out like any other.
pub(super) fn own_resources(doc: &mut Document) {
    for kind in OWNED {
        let mut slots = resource_slots(doc, kind);
        slots.extend(form_slot(doc, kind));
        for slot in slots {
            let direct: Vec<(Vec<u8>, Dictionary)> = dict_at(doc, &slot)
                .into_iter()
                .flat_map(|list| list.iter())
                .filter_map(|(name, value)| Some((name.clone(), value.as_dict().ok()?.clone())))
                .collect();
            for (name, dict) in direct {
                let id = doc.add_object(dict);
                if let Some(list) = dict_at_mut(doc, &slot) {
                    list.set(name, id);
                }
            }
        }
    }
}

/// Takes `font` out of every resource list and graphics state. The form's default resources keep a
/// font that stores nothing about the text it drew.
fn forget_font(doc: &mut Document, font: ObjectId) {
    let data = font_dict(doc, font)
        .is_some_and(|dict| dict.has(b"ToUnicode") || !programs(doc, dict).is_empty());
    let mut slots = resource_slots(doc, b"Font");
    let form = form_slot(doc, b"Font");
    if data {
        slots.extend(form);
    } else {
        slots.retain(|slot| Some(slot) != form.as_ref());
    }
    let is_font = |value: &Object| value.as_reference().is_ok_and(|id| id == font);
    for slot in slots {
        let Some(list) = dict_at_mut(doc, &slot) else {
            continue;
        };
        let named: Vec<Vec<u8>> = list
            .iter()
            .filter(|(_, value)| is_font(value))
            .map(|(name, _)| name.clone())
            .collect();
        for name in named {
            list.remove(&name);
        }
    }
    for object in doc.objects.values_mut() {
        if let Object::Dictionary(dict) = object {
            let set = dict.get(b"Font").ok().and_then(|o| o.as_array().ok());
            if set.and_then(|set| set.first()).is_some_and(is_font) {
                dict.remove(b"Font");
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Cutting a font to what is shown
// ---------------------------------------------------------------------------------------------

/// A `ToUnicode` CMap holding `entries` and nothing else.
pub(super) fn cmap(width: usize, entries: &[(u32, &String)]) -> Stream {
    let digits = width * 2;
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n",
    );
    out.push_str(if width == 1 {
        "<00> <FF>\n"
    } else {
        "<0000> <FFFF>\n"
    });
    out.push_str("endcodespacerange\n");
    for block in entries.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", block.len()));
        for (code, text) in block {
            let hex: String = text
                .encode_utf16()
                .map(|unit| format!("{unit:04X}"))
                .collect();
            out.push_str(&format!("<{code:0digits$X}> <{hex}>\n"));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    Stream::new(Dictionary::new(), out.into_bytes())
}

/// The character map of `font` cut to `codes` (old code, new code).
fn cut_cmap(
    doc: &Document,
    id: ObjectId,
    font: &Dictionary,
    codes: &[(u32, u32)],
    width: usize,
) -> Result<Stream, RedactError> {
    let (map, exact) = to_unicode(doc, font);
    if !exact {
        return Err(unsupported(
            id,
            "font whose character map cannot be read in full",
        ));
    }
    let mut entries: Vec<(u32, &String)> = codes
        .iter()
        .filter_map(|(old, new)| Some((*new, map.get(old)?)))
        .collect();
    entries.sort_by_key(|(code, _)| *code);
    Ok(cmap(width, &entries))
}

/// Replaces the descriptor of `dict` by one without the lists of the glyphs the font was made with.
fn cut_descriptor(doc: &mut Document, dict: &mut Dictionary) {
    let descriptor = dict
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .filter(|d| d.has(b"CharSet") || d.has(b"CIDSet"))
        .cloned();
    if let Some(mut descriptor) = descriptor {
        descriptor.remove(b"CharSet");
        descriptor.remove(b"CIDSet");
        let id = doc.add_object(descriptor);
        dict.set("FontDescriptor", id);
    }
}

/// Cuts a font whose codes stay as they are: a font without a program, or a simple font with a
/// standard encoding.
fn prune_codes(doc: &mut Document, id: ObjectId, order: &[u32]) -> Result<(), RedactError> {
    let Some(mut font) = font_dict(doc, id).cloned() else {
        return Ok(());
    };
    let used: BTreeSet<u32> = order.iter().copied().collect();
    let same: Vec<(u32, u32)> = used.iter().map(|code| (*code, *code)).collect();
    let composite = subtype(&font) == b"Type0";
    if font.has(b"ToUnicode") {
        let cut = cut_cmap(doc, id, &font, &same, if composite { 2 } else { 1 })?;
        let cut = doc.add_object(cut);
        font.set("ToUnicode", cut);
    }
    if composite {
        let Some(mut cid) = descendant(doc, &font).cloned() else {
            return Err(unsupported(id, "Type0 font without a descendant"));
        };
        let (_, widths, complete) = cid_widths(doc, &font);
        if !complete {
            return Err(unsupported(id, "font whose widths cannot be read in full"));
        }
        let cut: Vec<Object> = used
            .iter()
            .filter_map(|code| Some((code, widths.get(code)?)))
            .flat_map(|(code, width)| {
                [
                    Object::Integer(i64::from(*code)),
                    Object::Array(vec![Object::Real(*width as f32)]),
                ]
            })
            .collect();
        cid.set("W", cut);
        cut_descriptor(doc, &mut cid);
        let cid = doc.add_object(cid);
        font.set("DescendantFonts", vec![Object::Reference(cid)]);
    } else {
        cut_widths(doc, &mut font, &used);
        cut_differences(doc, &mut font, &used);
        cut_descriptor(doc, &mut font);
    }
    doc.set_object(id, font);
    Ok(())
}

fn cut_widths(doc: &Document, font: &mut Dictionary, used: &BTreeSet<u32>) {
    let (Some(&low), Some(&high)) = (used.first(), used.last()) else {
        return;
    };
    let widths: Option<Vec<Object>> = font
        .get(b"Widths")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .map(|all| {
            all.iter()
                .map(|w| deref_obj(doc, w).cloned().unwrap_or(Object::Integer(0)))
                .collect()
        });
    let Some(widths) = widths else {
        return;
    };
    let first = font.get(b"FirstChar").and_then(Object::as_i64).unwrap_or(0);
    let missing = font
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"MissingWidth").ok())
        .cloned()
        .unwrap_or(Object::Integer(0));
    let cut: Vec<Object> = (low..=high)
        .map(|code| {
            if !used.contains(&code) {
                return Object::Integer(0);
            }
            usize::try_from(i64::from(code).saturating_sub(first))
                .ok()
                .and_then(|index| widths.get(index))
                .cloned()
                .unwrap_or_else(|| missing.clone())
        })
        .collect();
    font.set("FirstChar", i64::from(low));
    font.set("LastChar", i64::from(high));
    font.set("Widths", cut);
}

fn cut_differences(doc: &Document, font: &mut Dictionary, used: &BTreeSet<u32>) {
    let encoding = font
        .get(b"Encoding")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .cloned();
    let Some(mut encoding) = encoding else {
        return;
    };
    let Some(all) = encoding
        .get(b"Differences")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
    else {
        return;
    };
    let mut code = 0i64;
    let mut cut = Vec::new();
    for item in all {
        match item {
            Object::Integer(next) => code = *next,
            Object::Name(_) => {
                if u32::try_from(code).is_ok_and(|code| used.contains(&code)) {
                    cut.push(Object::Integer(code));
                    cut.push(item.clone());
                }
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    encoding.set("Differences", cut);
    font.set("Encoding", encoding);
}

/// The six-letter subset tag of a program, from the program alone.
pub(super) fn tagged(name: &[u8], program: &[u8]) -> Vec<u8> {
    let digest = crate::model::document_sha256(program);
    let mut out: Vec<u8> = digest
        .bytes()
        .take(6)
        .map(|b| b'A' + (b as char).to_digit(16).unwrap_or(0) as u8)
        .collect();
    out.push(b'+');
    let tag = name.len() > 7 && name[6] == b'+' && name[..6].iter().all(u8::is_ascii_uppercase);
    out.extend_from_slice(if tag { &name[7..] } else { name });
    out
}

/// Subsets a TrueType CID font again for the codes in `order`, numbering them in that order.
/// Returns the new code of each old one.
fn rekey(
    doc: &mut Document,
    id: ObjectId,
    order: &[u32],
) -> Result<HashMap<u32, u32>, RedactError> {
    let unreadable_font = || unsupported(id, "Type0 font whose parts cannot be read");
    let mut font = font_dict(doc, id).cloned().ok_or_else(unreadable_font)?;
    if !font
        .get(b"Encoding")
        .and_then(Object::as_name)
        .is_ok_and(|name| name == b"Identity-H")
    {
        return Err(unsupported(
            id,
            "Type0 font with an encoding other than Identity-H",
        ));
    }
    let mut cid = descendant(doc, &font)
        .cloned()
        .ok_or_else(unreadable_font)?;
    if subtype(&cid) == b"CIDFontType0" {
        return simple::recompact(doc, id, order);
    }
    if subtype(&cid) != b"CIDFontType2" {
        return Err(unsupported(id, "CID font of an unknown kind"));
    }
    let mut descriptor = descriptor(doc, &font)
        .cloned()
        .ok_or_else(unreadable_font)?;
    let keys: Vec<&[u8]> = programs(doc, &font).iter().map(|(key, _)| *key).collect();
    if keys != [&b"FontFile2"[..]] {
        return Err(unsupported(id, "CID font whose program is not TrueType"));
    }
    let stream_of = |doc: &Document, value: &Object| {
        deref_obj(doc, value)
            .and_then(|o| o.as_stream().ok())
            .and_then(stored::decoded)
    };
    let program = descriptor
        .get(b"FontFile2")
        .ok()
        .and_then(|o| stream_of(&*doc, o))
        .ok_or_else(unreadable_font)?;
    if program.starts_with(b"OTTO") || program.starts_with(b"ttcf") {
        return Err(unsupported(id, "CID font whose program is not TrueType"));
    }
    let map: Option<Vec<u8>> = match cid.get(b"CIDToGIDMap") {
        Err(_) | Ok(Object::Name(_)) => None,
        Ok(value) => Some(stream_of(&*doc, value).ok_or_else(unreadable_font)?),
    };
    let glyph = |code: u32| -> Option<u16> {
        match &map {
            None => u16::try_from(code).ok(),
            Some(map) => {
                let at = code as usize * 2;
                Some(
                    map.get(at..at + 2)
                        .map_or(0, |pair| u16::from_be_bytes([pair[0], pair[1]])),
                )
            }
        }
    };
    let (default_width, widths, complete) = cid_widths(doc, &font);
    if !complete {
        return Err(unsupported(id, "font whose widths cannot be read in full"));
    }

    let mut codes: Vec<(u32, u32)> = Vec::with_capacity(order.len());
    let mut next = 0;
    for &old in order {
        let new = if old == 0 {
            0
        } else {
            next += 1;
            next
        };
        codes.push((old, new));
    }
    codes.sort_by_key(|(_, new)| *new);
    let mut remapper = subsetter::GlyphRemapper::new();
    let mut gids = vec![0u8; (next as usize + 1) * 2];
    for &(old, new) in &codes {
        let glyph = glyph(old).ok_or_else(unreadable_font)?;
        let at = new as usize * 2;
        gids[at..at + 2].copy_from_slice(&remapper.remap(glyph).to_be_bytes());
    }
    let mut subset = subsetter::subset(&program, 0, &remapper)
        .map_err(|_| unsupported(id, "TrueType program that cannot be subset"))?;
    simple::strip_glyph_names(&mut subset);
    let characters = cut_cmap(doc, id, &font, &codes, 2)?;

    let width = |old: u32| Object::Real(widths.get(&old).copied().unwrap_or(default_width) as f32);
    let mut cut = Vec::new();
    if let Some(&(old, 0)) = codes.first() {
        cut.push(Object::Integer(0));
        cut.push(Object::Array(vec![width(old)]));
    }
    if next > 0 {
        cut.push(Object::Integer(1));
        cut.push(Object::Array(
            codes
                .iter()
                .filter(|(_, new)| *new > 0)
                .map(|(old, _)| width(*old))
                .collect(),
        ));
    }

    let name = font
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .unwrap_or(b"Font")
        .to_vec();
    let name = Object::Name(tagged(&name, &subset));
    let length = subset.len() as i64;
    let program = doc.add_object(Stream::new(dictionary! { "Length1" => length }, subset));
    descriptor.remove(b"CIDSet");
    descriptor.remove(b"CharSet");
    descriptor.set("FontFile2", program);
    descriptor.set("FontName", name.clone());
    let descriptor = doc.add_object(descriptor);
    let gids = doc.add_object(Stream::new(Dictionary::new(), gids));
    cid.set("FontDescriptor", descriptor);
    cid.set("CIDToGIDMap", gids);
    cid.set("W", cut);
    cid.set("BaseFont", name.clone());
    let cid = doc.add_object(cid);
    let characters = doc.add_object(characters);
    font.set("DescendantFonts", vec![Object::Reference(cid)]);
    font.set("ToUnicode", characters);
    font.set("BaseFont", name);
    doc.set_object(id, font);
    Ok(codes.into_iter().collect())
}

/// The codes of a font that was written again.
pub(super) struct Rekeyed {
    /// New code of each old one.
    pub(super) codes: HashMap<u32, u32>,
    /// The old codes were one byte.
    pub(super) simple: bool,
    /// The width of the code 32 when the font has no glyph for it: the pen moves by it and
    /// nothing is drawn.
    pub(super) blank: Option<f64>,
}

/// True for an operator that sets word or character spacing to something.
fn sets_spacing(op: &Operation) -> bool {
    let set = match op.operator.as_str() {
        "Tw" | "Tc" => &op.operands[..],
        "\"" => &op.operands[..op.operands.len().min(2)],
        _ => return false,
    };
    set.iter()
        .filter_map(object_number)
        .any(|spacing| spacing != 0.0)
}

/// Writes the new codes into every content that shows a re-keyed font.
fn recode(doc: &mut Document, rekeyed: &HashMap<ObjectId, Rekeyed>) -> Result<(), RedactError> {
    const SHARED: &str = "font in text that is shared between contents or cannot be re-coded";
    let (all, _) = units(doc);
    let mut users: HashMap<ObjectId, usize> = HashMap::new();
    for id in all.iter().flat_map(|unit| &unit.streams) {
        *users.entry(*id).or_default() += 1;
    }
    let pages: HashSet<ObjectId> = doc
        .page_iter()
        .flat_map(|page| doc.get_page_contents(page))
        .collect();
    // Content that a page draws starts with the spacing in force there.
    let spaced = all
        .iter()
        .any(|unit| operations(doc, &unit.streams).is_ok_and(|ops| ops.iter().any(sets_spacing)));
    for unit in all {
        let ops = operations(doc, &unit.streams)?;
        let names = names(doc, unit.holder);
        let inherited = spaced && !unit.streams.first().is_some_and(|id| pages.contains(id));
        let written = simple::recode_ops(&ops, &names, rekeyed, inherited)
            .map_err(|font| unsupported(font, SHARED))?;
        let Some((ops, font)) = written else {
            continue;
        };
        if unit.streams.iter().any(|id| users.get(id) != Some(&1)) {
            return Err(unsupported(font, SHARED));
        }
        let mut bytes = Content { operations: ops }
            .encode()
            .map_err(|e| RedactError::Write(e.to_string()))?;
        for id in &unit.streams {
            match doc.get_object_mut(*id) {
                Ok(Object::Stream(stream)) => stream.set_plain_content(std::mem::take(&mut bytes)),
                _ => return Err(unreadable(*id)),
            }
        }
    }
    Ok(())
}

fn standard_encoding(doc: &Document, font: &Dictionary) -> bool {
    let standard = |name: &[u8]| STANDARD.contains(&name);
    match font.get(b"Encoding").ok().and_then(|o| deref_obj(doc, o)) {
        Some(Object::Name(name)) => standard(name),
        Some(Object::Dictionary(dict)) => {
            !dict.has(b"Differences")
                && dict
                    .get(b"BaseEncoding")
                    .and_then(Object::as_name)
                    .is_ok_and(standard)
        }
        _ => false,
    }
}

/// Cuts every font that lost a shown glyph since `before` was taken, and every font that stores the
/// same program or character map as one that did. `doc` is the edited, pruned document.
pub(super) fn scrub(doc: &mut Document, before: &Census) -> Result<(), RedactError> {
    let after = census(doc);
    // Content that could not be read and is gone, or appeared, cannot be accounted for.
    if let Some(id) = before
        .unreadable
        .symmetric_difference(&after.unreadable)
        .next()
    {
        return Err(unreadable(*id));
    }
    let count = |census: &Census, id: &ObjectId| census.fonts.get(id).map_or(0, |used| used.count);
    let lost: BTreeSet<ObjectId> = before
        .fonts
        .keys()
        .filter(|id| count(&after, id) < count(before, id))
        .copied()
        .collect();
    let stored_by = |id: &ObjectId| {
        before
            .shares
            .get(id)
            .into_iter()
            .chain(after.shares.get(id))
            .flatten()
            .copied()
    };
    let mut affected = lost;
    loop {
        let data: HashSet<ObjectId> = affected.iter().flat_map(stored_by).collect();
        let more: Vec<ObjectId> = after
            .shares
            .keys()
            .filter(|id| !affected.contains(*id) && stored_by(id).any(|s| data.contains(&s)))
            .copied()
            .collect();
        if more.is_empty() {
            break;
        }
        affected.extend(more);
    }
    if affected.is_empty() {
        return Ok(());
    }
    // Text without a font of its own shows with its caller's: an affected program cannot be cut
    // while its codes cannot all be found.
    let programmed = affected
        .iter()
        .filter_map(|id| font_dict(doc, *id))
        .any(|font| !programs(doc, font).is_empty());
    if let Some(id) = after.unattributed.filter(|_| programmed) {
        return Err(unsupported(
            id,
            "text shown by content without a font of its own",
        ));
    }
    if let Some(id) = after.unreadable.first() {
        return Err(unreadable(*id));
    }

    let mut rekeyed = HashMap::new();
    for id in affected {
        let Some(font) = font_dict(doc, id) else {
            continue;
        };
        let Some(used) = after.fonts.get(&id) else {
            forget_font(doc, id);
            continue;
        };
        let embedded = programs(doc, font).first().map(|(key, _)| *key);
        let composite = subtype(font) == b"Type0";
        if subtype(font) == b"Type3" {
            return Err(unsupported(id, "Type3 font"));
        }
        let Some(kind) = embedded else {
            prune_codes(doc, id, &used.order)?;
            continue;
        };
        if composite {
            let codes = rekey(doc, id, &used.order)?;
            rekeyed.insert(
                id,
                Rekeyed {
                    codes,
                    simple: false,
                    blank: None,
                },
            );
            continue;
        }
        let complete = before
            .fonts
            .get(&id)
            .is_none_or(|old| old.order.iter().all(|code| used.seen.contains(code)));
        let alone = before.shares.iter().all(|(other, data)| {
            *other == id || !data.iter().any(|d| stored_by(&id).any(|own| own == *d))
        });
        if complete && alone && standard_encoding(doc, font) {
            prune_codes(doc, id, &used.order)?;
            continue;
        }
        if kind == b"FontFile" {
            return Err(unsupported(id, "embedded Type1 font"));
        }
        let (codes, blank) = simple::reencode(doc, id, &used.order)?;
        rekeyed.insert(
            id,
            Rekeyed {
                codes,
                simple: true,
                blank,
            },
        );
    }
    if !rekeyed.is_empty() {
        recode(doc, &rekeyed)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// What appearances read
// ---------------------------------------------------------------------------------------------

/// The text that annotation appearances show, with the forms they draw, decoded through their
/// fonts: page text is checked by where it is, this has to be checked by what it says. Each content
/// is given both with a space between its strings and without.
pub(super) fn appearance_text(doc: &Document) -> Result<Vec<String>, RedactError> {
    text_of(doc, appearance_streams(doc))
}

/// The first page that shows the stream `id` through an annotation; the first page otherwise.
fn page_showing(doc: &Document, id: ObjectId) -> u32 {
    doc.get_pages()
        .into_iter()
        .find(|(_, page)| {
            doc.get_object(*page)
                .ok()
                .and_then(dict_of)
                .and_then(|page| deref_obj(doc, page.get(b"Annots").ok()?)?.as_array().ok())
                .is_some_and(|annots| {
                    annots.iter().any(|annot| {
                        deref_obj(doc, annot)
                            .and_then(|annot| annot.as_dict().ok())
                            .is_some_and(|annot| appearances_of(doc, annot).contains(&id))
                    })
                })
        })
        .map_or(1, |(number, _)| number)
}

/// [`appearance_text`] of the streams in `queue` alone.
pub(super) fn text_of(
    doc: &Document,
    mut queue: Vec<ObjectId>,
) -> Result<Vec<String>, RedactError> {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut maps: HashMap<ObjectId, (usize, HashMap<u32, String>)> = HashMap::new();
    let mut out = Vec::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let holder = has_resources(doc, id).then_some(id);
        let mut ops = operations(doc, &[id])?;
        let forms = holder
            .and_then(|holder| list_slot(doc, holder, b"XObject"))
            .and_then(|slot| dict_at(doc, &slot));
        for op in ops.iter().filter(|op| op.operator == "Do") {
            let form = op
                .operands
                .first()
                .and_then(|o| o.as_name().ok())
                .and_then(|name| forms?.get(name).ok()?.as_reference().ok())
                .filter(|form| {
                    doc.get_object(*form)
                        .ok()
                        .and_then(dict_of)
                        .is_some_and(|dict| subtype(dict) == b"Form")
                });
            queue.extend(form);
        }
        let names = names(doc, holder);
        let mut spaced = String::new();
        let mut joined = String::new();
        // A font whose codes read as nothing is not a font that writes nothing.
        let mut unread: Option<ObjectId> = None;
        each_show(&mut ops, &names, |font, text| {
            let read: String = match font {
                Some(font) => {
                    let (width, map) = maps.entry(font).or_insert_with(|| {
                        font_dict(doc, font)
                            .map_or((1, HashMap::new()), |dict| font_unicode(doc, dict))
                    });
                    if map.is_empty() {
                        unread.get_or_insert(font);
                    }
                    text.chunks(*width)
                        .filter_map(|code| {
                            map.get(&code.iter().fold(0u32, |c, b| (c << 8) | u32::from(*b)))
                        })
                        .map(String::as_str)
                        .collect()
                }
                // No font to read it through: the bytes say what they say.
                None => text.iter().map(|&b| char::from(b)).collect(),
            };
            spaced.push_str(&read);
            spaced.push(' ');
            joined.push_str(&read);
        });
        if let Some(font) = unread {
            return Err(RedactError::UnreadableFont {
                page: page_showing(doc, id),
                font: font_dict(doc, font)
                    .and_then(|dict| dict.get(b"BaseFont").ok()?.as_name().ok())
                    .map_or_else(
                        || "without a name".to_string(),
                        |name| String::from_utf8_lossy(name).into_owned(),
                    ),
            });
        }
        out.push(spaced);
        out.push(joined);
    }
    Ok(out)
}

#[cfg(test)]
mod unread_font_tests {
    use super::*;
    use crate::test_fixtures::build_one_page_pdf;

    #[test]
    fn a_font_that_cannot_be_read_refuses_the_check() {
        let mut doc = build_one_page_pdf(b"");
        let page = *doc.get_pages().get(&1).unwrap();
        // A Type0 font without a `ToUnicode` map: its codes read as nothing.
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Hidden",
            "Encoding" => "Identity-H",
        });
        let look = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F0" => font } },
            },
            b"BT /F0 12 Tf <00410042> Tj ET".to_vec(),
        ));
        let annot = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Stamp",
            "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "AP" => dictionary! { "N" => look },
        });
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![annot.into()]);
        let refused = appearance_text(&doc).unwrap_err();
        assert!(
            matches!(&refused, RedactError::UnreadableFont { page: 1, font } if font == "Hidden"),
            "{refused}"
        );
    }
}
