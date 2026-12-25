//! The last check of a redaction: the removed text is looked for in every string and stream of the
//! file, so a structure that repeats page text (a bookmark, a link, a form value, metadata) does
//! not have to be known by name to be found.
//!
//! The operand of a text-showing operator in content that is drawn is not searched here: page text
//! is checked by where it is, and what annotation appearances show is given to [`find`] decoded
//! through their fonts. Content that nothing draws is searched whole.
//!
//! A removed piece of fewer than three letters and digits is looked for as whole words, and only in
//! text that is shown or read out: those appearances and the entries of [`SHOWN`]. It is never
//! looked for in the bytes of a font, colour profile or other data.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use super::{content_users, deref_obj, hidden, stored, RemovedText};
use crate::inspect::ContentBudget;

/// Fewest letters and digits for which a removed run is looked for.
const MIN_PHRASE: usize = 3;
/// Fewest letters and digits for which one word of a run is looked for by itself.
const MIN_WORD: usize = 4;
/// The entries whose strings a reader shows or reads out.
const SHOWN: [&[u8]; 9] = [
    b"Contents",
    b"V",
    b"DV",
    b"RV",
    b"Opt",
    b"ActualText",
    b"Alt",
    b"Title",
    b"Subject",
];
/// Fewest for a run looked for in binary data (pixels, font programs, colour profiles, CMaps),
/// where short matches are chance and typeface makers' own words are common.
const MIN_BINARY: usize = 6;
/// Past this, a picture's data is searched as bytes: a reading of it as text is several times its
/// size.
const MAX_READ: usize = 8 << 20;
/// Words too common to say that a string repeats what was removed.
const COMMON: [&str; 16] = [
    "that", "this", "with", "from", "have", "will", "your", "been", "were", "they", "their",
    "which", "would", "there", "about", "into",
];

/// Why a file is refused, with the page of the mark.
pub(super) enum Left {
    Text(u32),
    Unreadable(u32),
}

struct Needle {
    page: u32,
    /// The run without white space, lower case; `None` when too short.
    phrase: Option<String>,
    /// The same with its own case, for binary data.
    exact: Option<String>,
    words: Vec<String>,
    /// The words of a run too short to be looked for inside other text.
    short: Vec<String>,
}

/// One spelling for what reads the same: ligatures, quotes, dashes, white space.
fn fold(text: &str, lower: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{00AD}' | '\u{200B}' | '\u{FEFF}' => {}
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            '\u{2010}'..='\u{2015}' => out.push('-'),
            c if c.is_whitespace() => out.push(' '),
            c if lower => out.extend(c.to_lowercase()),
            c => out.push(c),
        }
    }
    out
}

fn squeeze(text: &str) -> String {
    text.chars().filter(|c| *c != ' ').collect()
}

fn weight(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

/// The words of `text`, without the marks around them.
fn tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

fn needles(removed: &[RemovedText]) -> Vec<Needle> {
    removed
        .iter()
        .filter_map(|removed| {
            let lower = fold(&removed.text, true);
            let phrase = squeeze(&lower);
            let exact = squeeze(&fold(&removed.text, false));
            let words: Vec<String> = lower
                .split(' ')
                .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
                .filter(|word| weight(word) >= MIN_WORD && !COMMON.contains(word))
                .map(str::to_string)
                .collect();
            let short = if weight(&phrase) < MIN_PHRASE {
                tokens(&lower)
            } else {
                Vec::new()
            };
            let needle = Needle {
                page: removed.page,
                phrase: (weight(&phrase) >= MIN_PHRASE).then_some(phrase),
                exact: (weight(&exact) >= MIN_BINARY).then_some(exact),
                words,
                short,
            };
            let looked_for =
                needle.phrase.is_some() || !needle.words.is_empty() || !needle.short.is_empty();
            looked_for.then_some(needle)
        })
        .collect()
}

/// `bytes` as a PDF text string.
fn pdf_text(bytes: &[u8]) -> String {
    let string = Object::String(bytes.to_vec(), StringFormat::Literal);
    lopdf::decode_text_string(&string)
        .unwrap_or_else(|_| bytes.iter().map(|&b| char::from(b)).collect())
}

/// Every way `bytes` may spell text: one byte each, UTF-8, and UTF-16 at either alignment.
fn readings(bytes: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = vec![bytes.iter().map(|&b| char::from(b)).collect()];
    if !bytes.is_ascii() {
        out.extend(std::str::from_utf8(bytes).ok().map(str::to_string));
    }
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| unit([p[0], p[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    out.push(utf16(bytes, u16::from_be_bytes));
    out.push(utf16(
        bytes.get(1..).unwrap_or_default(),
        u16::from_be_bytes,
    ));
    if bytes.starts_with(&[0xFF, 0xFE]) {
        out.push(utf16(bytes, u16::from_le_bytes));
    }
    out
}

/// The text of every `(...)` and `<...>` string written in `bytes`, joined: a stream in PDF syntax
/// can spell text in escapes or hex that its bytes do not show.
fn written_strings(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'<' if bytes.get(at + 1) == Some(&b'<') => at += 2,
            b'<' => {
                at += 1;
                let mut digits = Vec::new();
                while let Some(&b) = bytes.get(at) {
                    if let Some(digit) = char::from(b).to_digit(16) {
                        digits.push(digit as u8);
                    } else if !b.is_ascii_whitespace() {
                        break;
                    }
                    at += 1;
                }
                if bytes.get(at) == Some(&b'>') {
                    let value: Vec<u8> = digits
                        .chunks(2)
                        .map(|p| p[0] * 16 + p.get(1).copied().unwrap_or(0))
                        .collect();
                    out.push_str(&pdf_text(&value));
                }
            }
            b'(' => {
                let (value, next) = literal_string(bytes, at + 1);
                out.push_str(&pdf_text(&value));
                at = next;
            }
            _ => at += 1,
        }
    }
    out
}

/// The bytes of the literal string that starts at `at`, and where it ends.
fn literal_string(bytes: &[u8], mut at: usize) -> (Vec<u8>, usize) {
    let mut depth = 1usize;
    let mut value = Vec::new();
    while let Some(&b) = bytes.get(at) {
        at += 1;
        match b {
            b'\\' => {
                let Some(&next) = bytes.get(at) else { break };
                at += 1;
                match next {
                    b'n' => value.push(b'\n'),
                    b'r' => value.push(b'\r'),
                    b't' => value.push(b'\t'),
                    b'b' => value.push(8),
                    b'f' => value.push(12),
                    b'0'..=b'7' => {
                        let mut code = u32::from(next - b'0');
                        for _ in 0..2 {
                            match bytes.get(at) {
                                Some(&digit @ b'0'..=b'7') => {
                                    code = code * 8 + u32::from(digit - b'0');
                                    at += 1;
                                }
                                _ => break,
                            }
                        }
                        value.push(code as u8);
                    }
                    b'\r' | b'\n' => {}
                    other => value.push(other),
                }
            }
            b'(' => {
                depth += 1;
                value.push(b);
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                value.push(b);
            }
            other => value.push(other),
        }
    }
    (value, at)
}

/// XML character references undone.
pub(super) fn unescape_xml(text: &str) -> String {
    let mut parts = text.split('&');
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let decoded = part.split_once(';').and_then(|(name, rest)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix('x') {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, rest))
        });
        match decoded {
            Some((c, rest)) => {
                out.push(c);
                out.push_str(rest);
            }
            None => {
                out.push('&');
                out.push_str(part);
            }
        }
    }
    out
}

/// A PDF date: digits that are not text of the document.
fn is_date(bytes: &[u8]) -> bool {
    bytes.strip_prefix(b"D:").is_some_and(|rest| {
        (4..=21).contains(&rest.len())
            && rest
                .iter()
                .all(|b| b.is_ascii_digit() || b"+-Z'".contains(b))
    })
}

struct Search<'a>(Vec<Needle>, &'a Document);

impl Search<'_> {
    /// Whole words of the short runs, in text that is shown.
    fn short(&self, text: &str) -> Option<Left> {
        let words = tokens(&fold(text, true));
        let found = self.0.iter().find(|needle| {
            !needle.short.is_empty()
                && words
                    .windows(needle.short.len())
                    .any(|window| window == needle.short)
        });
        found.map(|needle| Left::Text(needle.page))
    }

    fn short_value(&self, object: &Object) -> Option<Left> {
        match deref_obj(self.1, object)? {
            Object::String(bytes, _) => self.short(&pdf_text(bytes)),
            Object::Array(items) => items.iter().find_map(|item| match item {
                Object::String(bytes, _) => self.short(&pdf_text(bytes)),
                _ => None,
            }),
            _ => None,
        }
    }

    fn shown(&self, text: &str) -> Option<Left> {
        self.text(text).or_else(|| self.short(text))
    }

    fn text(&self, text: &str) -> Option<Left> {
        let spaced = fold(text, true);
        let tight = squeeze(&spaced);
        let found = self.0.iter().find(|needle| {
            needle.phrase.as_ref().is_some_and(|p| tight.contains(p))
                || needle.words.iter().any(|w| spaced.contains(w))
        });
        found.map(|needle| Left::Text(needle.page))
    }

    fn string(&self, bytes: &[u8]) -> Option<Left> {
        if is_date(bytes) {
            return None;
        }
        self.text(&pdf_text(bytes))
            .or_else(|| readings(bytes).iter().find_map(|t| self.text(t)))
    }

    /// The strings written directly in `object`. References are not followed: every object is
    /// visited by itself.
    fn value(&self, object: &Object) -> Option<Left> {
        match object {
            Object::String(bytes, _) => self.string(bytes),
            Object::Array(items) => items.iter().find_map(|item| self.value(item)),
            Object::Dictionary(dict) => self.dict(dict),
            // Only an inline image inside content arrives here.
            Object::Stream(stream) => self
                .dict(&stream.dict)
                .or_else(|| self.body(stream, false, true)),
            _ => None,
        }
    }

    fn dict(&self, dict: &Dictionary) -> Option<Left> {
        // `(Adobe) (Identity)` of a CID font names a character collection, not text.
        let collection = dict.has(b"Registry") && dict.has(b"Ordering");
        // The `/Contents` of a signature is binary.
        let shown = SHOWN
            .iter()
            .filter(|_| !dict.has(b"ByteRange"))
            .filter_map(|key| dict.get(key).ok())
            .find_map(|value| self.short_value(value));
        if shown.is_some() {
            return shown;
        }
        dict.iter().find_map(|(key, value)| match value {
            _ if collection && matches!(key.as_slice(), b"Registry" | b"Ordering") => None,
            // A named destination can be a name.
            Object::Name(name) if matches!(key.as_slice(), b"Dest" | b"D") => self.string(name),
            other => self.value(other),
        })
    }

    /// The runs looked for in binary data, as their bytes in UTF-8 and UTF-16BE.
    fn in_bytes(&self, data: &[u8]) -> Option<Left> {
        let has = |run: &[u8]| data.windows(run.len()).any(|window| window == run);
        let found = self.0.iter().find(|needle| {
            needle.exact.as_ref().is_some_and(|run| {
                let wide: Vec<u8> = run.encode_utf16().flat_map(u16::to_be_bytes).collect();
                has(run.as_bytes()) || has(&wide)
            })
        });
        found.map(|needle| Left::Text(needle.page))
    }

    /// `numbers` marks data that is not text: a font program, or the file's own cross-reference
    /// stream, whose offsets spell short runs by chance.
    fn body(&self, stream: &Stream, numbers: bool, inline_image: bool) -> Option<Left> {
        let dict = &stream.dict;
        let image = inline_image
            || (dict.has(b"Width") && dict.has(b"Height"))
            || dict
                .get(b"Subtype")
                .is_ok_and(|o| o.as_name().is_ok_and(|n| n == b"Image"));
        // Codec data is binary, searched as it is stored.
        let coded = stored::coded(stream).map(|coded| coded.data);
        let binary = coded.is_some();
        let Some(decoded) = coded.or_else(|| stored::decoded(stream)) else {
            return self.0.first().map(|needle| Left::Unreadable(needle.page));
        };
        let profile = dict.has(b"N") && !dict.has(b"Type");
        let cmap = decoded.windows(9).any(|w| w == b"begincmap");
        if image && decoded.len() > MAX_READ {
            return self.in_bytes(&decoded);
        }
        if binary || image || numbers || profile || cmap {
            return readings(&decoded).iter().find_map(|text| {
                let tight = squeeze(&fold(text, false));
                let found = self
                    .0
                    .iter()
                    .find(|needle| needle.exact.as_ref().is_some_and(|p| tight.contains(p)));
                found.map(|needle| Left::Text(needle.page))
            });
        }
        readings(&decoded)
            .iter()
            .find_map(|text| {
                self.text(text).or_else(|| {
                    let xml = text.contains('&') && text.contains('<');
                    xml.then(|| unescape_xml(text))
                        .and_then(|text| self.text(&text))
                })
            })
            .or_else(|| self.text(&written_strings(&decoded)))
    }
}

/// The font program streams.
fn font_programs(doc: &Document) -> HashSet<ObjectId> {
    doc.objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .flat_map(|dict| {
            [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
                .into_iter()
                .filter_map(|key| dict.get(key).ok()?.as_reference().ok())
        })
        .collect()
}

/// Says whether a shown string repeats removed text.
pub(super) fn matcher<'a>(
    doc: &'a Document,
    removed: &[RemovedText],
) -> impl Fn(&str) -> bool + 'a {
    let search = Search(needles(removed), doc);
    move |text| search.shown(text).is_some()
}

/// The first place in `doc` that still holds removed text, or that cannot be read to tell.
pub(super) fn find(
    doc: &Document,
    removed: &[RemovedText],
    appearances: &[String],
) -> Option<Left> {
    let search = Search(needles(removed), doc);
    if search.0.is_empty() {
        return None;
    }
    if let Some(left) = appearances.iter().find_map(|text| search.shown(text)) {
        return Some(left);
    }

    // Content is read as operators, so that what a page shows elsewhere is told from the rest.
    let mut groups: Vec<Vec<ObjectId>> = content_users(doc)
        .into_iter()
        .filter_map(|user| user.streams)
        .collect();
    groups.extend(doc.page_iter().map(|page| doc.get_page_contents(page)));
    let drawn = hidden::drawn_streams(doc);
    for group in &mut groups {
        group.retain(|id| {
            drawn.contains(id) && doc.get_object(*id).is_ok_and(|o| o.as_stream().is_ok())
        });
    }
    groups.retain(|group| !group.is_empty());
    groups.sort();
    groups.dedup();
    let content: HashSet<ObjectId> = groups.iter().flatten().copied().collect();

    let fonts = font_programs(doc);
    let index = stored::own_index(doc);
    if let Some(left) = search.dict(&doc.trailer) {
        return Some(left);
    }
    for (id, object) in &doc.objects {
        let left = match object {
            Object::Stream(stream) => search.dict(&stream.dict).or_else(|| {
                if content.contains(id) {
                    None
                } else {
                    let numbers = fonts.contains(id) || index == Some(*id);
                    search.body(stream, numbers, false)
                }
            }),
            other => search.value(other),
        };
        if left.is_some() {
            return left;
        }
    }

    // The keys of the old-style destination dictionary are names.
    let dests = doc
        .catalog()
        .ok()
        .and_then(|catalog| deref_obj(doc, catalog.get(b"Dests").ok()?)?.as_dict().ok());
    let named = dests
        .into_iter()
        .flat_map(|dests| dests.iter())
        .find_map(|(name, _)| search.string(name));
    if named.is_some() {
        return named;
    }

    for group in groups {
        let mut budget = ContentBudget::new();
        let mut bytes = Vec::new();
        let mut readable = true;
        for id in &group {
            match budget.decode_stream(doc, *id) {
                Ok(stream) => {
                    bytes.extend(stream);
                    bytes.push(b'\n');
                }
                Err(_) => readable = false,
            }
        }
        let parsed = readable.then(|| budget.parse(&bytes, true).ok()).flatten();
        let left = match parsed {
            Some(parsed) => parsed
                .operations
                .iter()
                .filter(|op| !matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\""))
                .flat_map(|op| op.operands.iter())
                .find_map(|operand| search.value(operand)),
            // Content that cannot be read is searched whole.
            None => group.iter().find_map(|id| {
                let stream = doc.get_object(*id).ok()?.as_stream().ok()?;
                search.body(stream, false, false)
            }),
        };
        if left.is_some() {
            return left;
        }
    }
    None
}
