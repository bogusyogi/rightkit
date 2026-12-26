//! Form fields. A mark on any widget of a field clears the field on every widget it has, so that no
//! twin elsewhere keeps the value: values, rich values, the chosen options, captions and every
//! appearance, on the field's parent too when the value sits there. What was cleared, and what the
//! removed annotations said, is removed text like any other and is searched for.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::{deref_obj, fonts, leftover, stored, RedactError, RemovedText};

/// Most ancestors of a field that are followed.
const MAX_CHAIN: usize = 64;
/// What a field holds.
const VALUES: [&[u8]; 3] = [b"V", b"DV", b"RV"];
/// What a widget shows of a field, or keeps of its choice.
const SHOWS: [&[u8]; 7] = [b"V", b"DV", b"RV", b"AP", b"AS", b"I", b"TI"];
/// The captions and icons of a widget's appearance characteristics.
const CAPTIONS: [&[u8]; 6] = [b"CA", b"RC", b"AC", b"I", b"RI", b"IX"];
/// Names and descriptions, cleared only when they repeat what was removed.
const NAMES: [&[u8]; 4] = [b"T", b"TU", b"TM", b"Contents"];

fn dict(doc: &Document, id: ObjectId) -> Option<&Dictionary> {
    doc.get_object(id).ok()?.as_dict().ok()
}

fn name_of<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    deref_obj(doc, dict.get(key).ok()?)?.as_name().ok()
}

/// Whether `text` is XML, as rich text is: it starts with a tag or a declaration and closes one.
fn is_rich(text: &str) -> bool {
    let text = text.trim_start_matches('\u{feff}').trim();
    text.starts_with('<') && text.ends_with('>') && (text.contains("</") || text.ends_with("/>"))
}

/// Rich text without its markup; anything else as it is. A plain value may hold `<` and `>`
/// (`Jane <jane@example.com>`), and cutting those out would lose the very text to remove.
fn plain(text: &str) -> String {
    if !is_rich(text) {
        return text.to_string();
    }
    let mut out = String::new();
    let mut inside = false;
    for c in text.chars() {
        match c {
            '<' => inside = true,
            '>' => {
                inside = false;
                out.push(' ');
            }
            c if !inside => out.push(c),
            _ => {}
        }
    }
    let collapsed: Vec<&str> = out.split_whitespace().collect();
    leftover::unescape_xml(&collapsed.join(" "))
}

/// The texts `value` holds: a string, a name, a text stream or a list of those.
fn texts(doc: &Document, value: &Object, depth: u8) -> Vec<String> {
    let found = match deref_obj(doc, value) {
        Some(object @ Object::String(..)) => lopdf::decode_text_string(object).ok(),
        Some(Object::Name(name)) => Some(String::from_utf8_lossy(name).into_owned()),
        Some(Object::Stream(stream)) => {
            stored::decoded(stream).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        }
        Some(Object::Array(items)) if depth < 2 => {
            return items
                .iter()
                .flat_map(|item| texts(doc, item, depth + 1))
                .collect()
        }
        _ => None,
    };
    found.filter(|text| !text.is_empty()).into_iter().collect()
}

fn entry_texts(doc: &Document, dict: &Dictionary, key: &[u8]) -> Vec<String> {
    dict.get(key)
        .ok()
        .map(|value| texts(doc, value, 0))
        .unwrap_or_default()
}

/// The field tree as both ends name it: a widget can name a parent that does not name it back, and
/// a field a kid that does not name its parent.
struct Tree {
    above: HashMap<ObjectId, ObjectId>,
    below: HashMap<ObjectId, Vec<ObjectId>>,
}

fn kids(doc: &Document, id: ObjectId) -> impl Iterator<Item = ObjectId> + '_ {
    dict(doc, id)
        .and_then(|dict| deref_obj(doc, dict.get(b"Kids").ok()?)?.as_array().ok())
        .into_iter()
        .flatten()
        .filter_map(|kid| kid.as_reference().ok())
}

fn tree(doc: &Document) -> Tree {
    let mut tree = Tree {
        above: HashMap::new(),
        below: HashMap::new(),
    };
    for (id, object) in &doc.objects {
        let Ok(node) = object.as_dict() else {
            continue;
        };
        if let Ok(parent) = node.get(b"Parent").and_then(Object::as_reference) {
            tree.below.entry(parent).or_default().push(*id);
        }
        // Only a field's kids: the page tree has `/Kids` too.
        if node.has(b"Type") {
            continue;
        }
        for kid in kids(doc, *id) {
            tree.above.insert(kid, *id);
        }
    }
    tree
}

/// `id` and the fields above it.
fn chain(doc: &Document, id: ObjectId, tree: &Tree) -> Vec<ObjectId> {
    let mut out = vec![id];
    while out.len() < MAX_CHAIN {
        let parent = out.last().and_then(|id| {
            let named =
                dict(doc, *id).and_then(|dict| dict.get(b"Parent").ok()?.as_reference().ok());
            named.or_else(|| tree.above.get(id).copied())
        });
        match parent {
            Some(parent) if !out.contains(&parent) => out.push(parent),
            _ => break,
        }
    }
    out
}

/// A state of a button says nothing by itself.
fn is_state(value: &str) -> bool {
    matches!(value, "Yes" | "Off" | "On") || value.chars().count() < 4
}

fn holds_value(doc: &Document, id: ObjectId) -> bool {
    dict(doc, id).is_some_and(|dict| {
        VALUES
            .iter()
            .any(|key| entry_texts(doc, dict, key).iter().any(|v| v != "Off"))
    })
}

/// Every field and widget that shows the same thing as widget `id`, and what that is.
fn family(doc: &Document, id: ObjectId, tree: &Tree) -> (HashSet<ObjectId>, Vec<String>) {
    let chain = chain(doc, id, tree);
    let named = chain
        .iter()
        .position(|id| dict(doc, *id).is_some_and(|dict| dict.has(b"T")))
        .unwrap_or(0);
    let held = chain.iter().rposition(|id| holds_value(doc, *id));
    let top = held.map_or(named, |held| held.max(named));
    let mut family: HashSet<ObjectId> = chain[..=top].iter().copied().collect();
    let mut queue = vec![chain[top]];
    let mut seen = HashSet::new();
    while let Some(node) = queue.pop() {
        if !seen.insert(node) {
            continue;
        }
        family.insert(node);
        queue.extend(kids(doc, node));
        queue.extend(tree.below.get(&node).into_iter().flatten().copied());
    }

    let button = chain
        .iter()
        .find_map(|id| name_of(doc, dict(doc, *id)?, b"FT"))
        == Some(b"Btn".as_slice());
    let mut values = Vec::new();
    for node in family.iter().chain(&chain) {
        let Some(dict) = dict(doc, *node) else {
            continue;
        };
        for key in VALUES {
            let found = entry_texts(doc, dict, key);
            values.extend(found.iter().map(|text| plain(text)));
        }
    }
    values.retain(|value| !button || !is_state(value));
    values.sort();
    values.dedup();
    (family, values)
}

/// True when the choice `option` of a list, or a part of it, is one of `values`.
fn is_chosen(doc: &Document, option: &Object, values: &[String]) -> bool {
    texts(doc, option, 0)
        .iter()
        .any(|text| values.contains(text))
}

/// Takes what `id` shows of its field off it.
fn empty(doc: &mut Document, id: ObjectId, values: &[String]) {
    let Some(node) = dict(doc, id) else { return };
    let options = node
        .get(b"Opt")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .map(|all| {
            all.iter()
                .filter(|option| !is_chosen(doc, option, values))
                .cloned()
                .collect::<Vec<_>>()
        });
    let captions = node
        .get(b"MK")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .cloned();
    let Ok(Object::Dictionary(node)) = doc.get_object_mut(id) else {
        return;
    };
    for key in SHOWS {
        node.remove(key);
    }
    if let Some(options) = options {
        node.set("Opt", options);
    }
    if let Some(mut captions) = captions {
        for key in CAPTIONS {
            captions.remove(key);
        }
        node.set("MK", captions);
    }
}

/// Clears the fields that have a widget among the annotations `under` a mark (with the mark's page),
/// and adds to `removed` the values and what the annotations said.
pub(super) fn clear(doc: &mut Document, under: &[(ObjectId, u32)], removed: &mut Vec<RemovedText>) {
    // The tree as it was: clearing leaves it as it is.
    let tree = tree(doc);
    let mut said = Vec::new();
    let mut cleared: Vec<(ObjectId, u32)> = Vec::new();
    for &(id, page) in under {
        let Some(annot) = dict(doc, id) else { continue };
        for key in [&b"Contents"[..], b"RC"] {
            said.extend(entry_texts(doc, annot, key).iter().map(|text| RemovedText {
                page,
                text: plain(text),
            }));
        }
        if name_of(doc, annot, b"Subtype") != Some(b"Widget".as_slice()) && !annot.has(b"FT") {
            continue;
        }
        let (family, values) = family(doc, id, &tree);
        for node in family {
            empty(doc, node, &values);
            cleared.push((node, page));
        }
        said.extend(values.into_iter().map(|text| RemovedText { page, text }));
    }

    let all: Vec<RemovedText> = removed.iter().chain(&said).cloned().collect();
    let says = leftover::matcher(doc, &all);
    let mut names: Vec<(ObjectId, &[u8])> = Vec::new();
    for &(id, _) in &cleared {
        let Some(node) = dict(doc, id) else { continue };
        for key in NAMES {
            if entry_texts(doc, node, key).iter().any(|text| says(text)) {
                names.push((id, key));
            }
        }
    }
    drop(says);
    for (id, key) in names {
        if let Ok(Object::Dictionary(node)) = doc.get_object_mut(id) {
            node.remove(key);
        }
    }
    removed.extend(said);
}

/// The full name of the field whose chain this is.
fn full_name(doc: &Document, chain: &[ObjectId]) -> String {
    let parts: Vec<String> = chain
        .iter()
        .rev()
        .filter_map(|id| entry_texts(doc, dict(doc, *id)?, b"T").pop())
        .collect();
    parts.join(".")
}

/// The first field on a page that still shows removed text, with its page: a calculated field, or
/// one that repeats another.
pub(super) fn repeating(
    doc: &Document,
    removed: &[RemovedText],
) -> Result<Option<(u32, String)>, RedactError> {
    let says = leftover::matcher(doc, removed);
    let tree = tree(doc);
    for (page, page_id) in doc.get_pages() {
        let annots = dict(doc, page_id)
            .and_then(|page| deref_obj(doc, page.get(b"Annots").ok()?)?.as_array().ok());
        for annot in annots.into_iter().flatten() {
            let Ok(id) = annot.as_reference() else {
                continue;
            };
            let Some(widget) = dict(doc, id) else {
                continue;
            };
            if name_of(doc, widget, b"Subtype") != Some(b"Widget".as_slice()) {
                continue;
            }
            let chain = chain(doc, id, &tree);
            let held = chain
                .iter()
                .filter_map(|id| dict(doc, *id))
                .flat_map(|dict| {
                    [&b"V"[..], b"DV", b"RV", b"Opt", b"TU"]
                        .into_iter()
                        .flat_map(|key| entry_texts(doc, dict, key))
                })
                .any(|text| says(&plain(&text)));
            let captions = widget
                .get(b"MK")
                .ok()
                .and_then(|o| deref_obj(doc, o))
                .and_then(|o| o.as_dict().ok())
                .is_some_and(|mk| {
                    CAPTIONS[..3]
                        .iter()
                        .any(|key| entry_texts(doc, mk, key).iter().any(|text| says(text)))
                });
            let looks = fonts::appearances_of(doc, widget);
            let drawn = fonts::text_of(doc, looks)?.iter().any(|text| says(text));
            if held || captions || drawn {
                return Ok(Some((page, full_name(doc, &chain))));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::build_one_page_pdf;
    use lopdf::dictionary;

    const MARKED: &str = "Jane Doe <jane@example.com>";

    #[test]
    fn a_plain_value_keeps_what_it_holds_between_angle_brackets() {
        assert_eq!(plain(MARKED), MARKED);
        assert_eq!(plain("<jane@example.com>"), "<jane@example.com>");
        let rich = "<?xml version=\"1.0\"?><body><p>Jane &amp; Co</p></body>";
        assert_eq!(plain(rich), "Jane & Co");
    }

    #[test]
    fn a_field_repeating_the_address_of_a_removed_value_is_reported() {
        let mut doc = build_one_page_pdf(b"");
        let page = *doc.get_pages().get(&1).unwrap();
        let widget = |name: &str, value: &str| {
            dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
                "T" => Object::string_literal(name), "V" => Object::string_literal(value),
                "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            }
        };
        let a = doc.add_object(widget("A", MARKED));
        let b = doc.add_object(widget("B", "jane@example.com"));
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![a.into(), b.into()]);
        let mut removed = Vec::new();
        clear(&mut doc, &[(a, 1)], &mut removed);
        assert_eq!(
            repeating(&doc, &removed).unwrap(),
            Some((1, "B".to_string()))
        );
    }
}
