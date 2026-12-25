//! What a page holds but does not show counts as page content. Layers that are off are removed from
//! page content and annotations; of each annotation only the appearance it shows stays; a form,
//! pattern or appearance that holds content of an off layer refuses the redaction.

use std::collections::HashSet;

use lopdf::content::Operation;
use lopdf::{Dictionary, Document, Object, ObjectId};

use super::{deref_obj, dict_of, fonts, RedactError};
use crate::inspect::{page_content_stream_ids, resolve_inherited};

/// The hidden flag of an annotation (`/F` bit 2).
const HIDDEN_FLAG: i64 = 2;

fn refused(id: ObjectId) -> RedactError {
    RedactError::HiddenContent {
        id: id.0,
        generation: id.1,
    }
}

fn references(doc: &Document, dict: &Dictionary, key: &[u8]) -> HashSet<ObjectId> {
    dict.get(key)
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok())
        .into_iter()
        .flatten()
        .filter_map(|o| o.as_reference().ok())
        .collect()
}

/// The layers that are off in the default configuration.
pub(super) fn off_layers(doc: &Document) -> HashSet<ObjectId> {
    let dict_in = |dict: &Dictionary, key: &[u8]| {
        deref_obj(doc, dict.get(key).ok()?)?.as_dict().ok().cloned()
    };
    let Some(properties) = doc
        .catalog()
        .ok()
        .and_then(|catalog| dict_in(catalog, b"OCProperties"))
    else {
        return HashSet::new();
    };
    let Some(default) = dict_in(&properties, b"D") else {
        return HashSet::new();
    };
    let mut off = references(doc, &default, b"OFF");
    if default
        .get(b"BaseState")
        .and_then(Object::as_name)
        .is_ok_and(|state| state == b"OFF")
    {
        let on = references(doc, &default, b"ON");
        let all = references(doc, &properties, b"OCGs");
        off.extend(all.difference(&on).copied());
    }
    off
}

/// Whether the layer or membership `oc` is hidden; `None` when that cannot be told (a visibility
/// expression).
pub(super) fn is_hidden(doc: &Document, oc: &Object, off: &HashSet<ObjectId>) -> Option<bool> {
    if oc.as_reference().is_ok_and(|id| off.contains(&id)) {
        return Some(true);
    }
    let Some(dict) = deref_obj(doc, oc).and_then(|o| o.as_dict().ok()) else {
        return Some(false);
    };
    if !dict
        .get(b"Type")
        .and_then(Object::as_name)
        .is_ok_and(|kind| kind == b"OCMD")
    {
        return Some(false);
    }
    if dict.has(b"VE") {
        return None;
    }
    let members: Vec<ObjectId> = match dict.get(b"OCGs") {
        Ok(Object::Array(all)) => all.iter().filter_map(|o| o.as_reference().ok()).collect(),
        Ok(Object::Reference(id)) => match doc.get_object(*id) {
            Ok(Object::Array(all)) => all.iter().filter_map(|o| o.as_reference().ok()).collect(),
            _ => vec![*id],
        },
        _ => Vec::new(),
    };
    if members.is_empty() {
        return Some(false);
    }
    let on = |id: &ObjectId| !off.contains(id);
    let visible = match dict.get(b"P").and_then(Object::as_name) {
        Ok(b"AllOn") => members.iter().all(on),
        Ok(b"AnyOff") => members.iter().any(|id| !on(id)),
        Ok(b"AllOff") => !members.iter().any(on),
        _ => members.iter().any(on),
    };
    Some(!visible)
}

/// The names in a resource set that stand for hidden content.
#[derive(Default)]
pub(super) struct Hidden {
    properties: HashSet<Vec<u8>>,
    xobjects: HashSet<Vec<u8>>,
}

impl Hidden {
    fn is_empty(&self) -> bool {
        self.properties.is_empty() && self.xobjects.is_empty()
    }
}

pub(super) fn hidden_names(
    doc: &Document,
    resources: Option<&Object>,
    off: &HashSet<ObjectId>,
) -> Result<Hidden, RedactError> {
    let mut hidden = Hidden::default();
    let Some(resources) = resources
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
    else {
        return Ok(hidden);
    };
    let list = |key: &[u8]| {
        resources
            .get(key)
            .ok()
            .and_then(|o| deref_obj(doc, o))
            .and_then(|o| o.as_dict().ok())
            .into_iter()
            .flat_map(|list| list.iter())
    };
    let of = |value: &Object| value.as_reference().unwrap_or((0, 0));
    for (name, value) in list(b"Properties") {
        if is_hidden(doc, value, off).ok_or_else(|| refused(of(value)))? {
            hidden.properties.insert(name.clone());
        }
    }
    for (name, value) in list(b"XObject") {
        let oc = deref_obj(doc, value)
            .and_then(dict_of)
            .and_then(|dict| dict.get(b"OC").ok());
        if let Some(oc) = oc {
            if is_hidden(doc, oc, off).ok_or_else(|| refused(of(value)))? {
                hidden.xobjects.insert(name.clone());
            }
        }
    }
    Ok(hidden)
}

/// The operators of `streams` (by stream and position) that belong to hidden content; `None` when
/// a layer is written inside the content, where it cannot be told.
pub(super) fn hidden_ops(
    streams: &[Vec<Operation>],
    hidden: &Hidden,
) -> Option<HashSet<(usize, usize)>> {
    let mut out = HashSet::new();
    let mut open: Vec<bool> = Vec::new();
    for (stream, ops) in streams.iter().enumerate() {
        for (index, op) in ops.iter().enumerate() {
            let name = |at: usize| op.operands.get(at).and_then(|o| o.as_name().ok());
            let mut drawn = false;
            match op.operator.as_str() {
                "BMC" => open.push(false),
                "BDC" => {
                    let layer = name(0) == Some(b"OC".as_slice());
                    if layer && matches!(op.operands.get(1), Some(Object::Dictionary(_))) {
                        return None;
                    }
                    open.push(layer && name(1).is_some_and(|n| hidden.properties.contains(n)));
                }
                "Do" => drawn = name(0).is_some_and(|n| hidden.xobjects.contains(n)),
                _ => {}
            }
            if drawn || open.contains(&true) {
                out.insert((stream, index));
            }
            if op.operator == "EMC" {
                open.pop();
            }
        }
    }
    Some(out)
}

/// The `/OC` of an annotation or XObject dictionary says it is hidden.
pub(super) fn annotation_hidden(
    doc: &Document,
    annot: &Object,
    off: &HashSet<ObjectId>,
) -> Result<bool, RedactError> {
    let oc = deref_obj(doc, annot)
        .and_then(|o| o.as_dict().ok())
        .and_then(|dict| dict.get(b"OC").ok());
    match oc {
        Some(oc) => {
            is_hidden(doc, oc, off).ok_or_else(|| refused(annot.as_reference().unwrap_or((0, 0))))
        }
        None => Ok(false),
    }
}

/// True when the page lists something that belongs to a hidden layer.
pub(super) fn page_uses_hidden(
    doc: &Document,
    page_id: ObjectId,
    off: &HashSet<ObjectId>,
) -> Result<bool, RedactError> {
    let Ok(page) = doc.get_object(page_id).and_then(Object::as_dict) else {
        return Ok(false);
    };
    let resources = resolve_inherited(doc, page, b"Resources");
    if !hidden_names(doc, resources, off)?.is_empty() {
        return Ok(true);
    }
    let annots = page
        .get(b"Annots")
        .ok()
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_array().ok());
    for annot in annots.into_iter().flatten() {
        if annotation_hidden(doc, annot, off)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Refuses a form, pattern or appearance that holds content of a hidden layer: it is not edited.
pub(super) fn check_other_content(
    doc: &Document,
    off: &HashSet<ObjectId>,
) -> Result<(), RedactError> {
    let pages: HashSet<ObjectId> = doc
        .page_iter()
        .filter_map(|page| page_content_stream_ids(doc, page).ok())
        .flatten()
        .collect();
    let (units, _) = fonts::units(doc);
    for unit in units {
        let Some(&first) = unit.streams.first() else {
            continue;
        };
        if pages.contains(&first) {
            continue;
        }
        let resources = unit
            .holder
            .and_then(|id| doc.get_object(id).ok())
            .and_then(dict_of)
            .and_then(|dict| dict.get(b"Resources").ok());
        let hidden = hidden_names(doc, resources, off)?;
        if hidden.is_empty() {
            continue;
        }
        let ops = [fonts::operations(doc, &unit.streams)?];
        if hidden_ops(&ops, &hidden).is_none_or(|found| !found.is_empty()) {
            return Err(refused(first));
        }
    }
    Ok(())
}

/// The appearance dictionary of `annot` with only what it shows, when that is less than it has.
fn shown_appearance(doc: &Document, annot: &Dictionary) -> Option<Option<Dictionary>> {
    let looks = deref_obj(doc, annot.get(b"AP").ok()?)?.as_dict().ok()?;
    let flags = annot.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    if flags & HIDDEN_FLAG != 0 {
        return Some(None);
    }
    let Ok(normal) = looks.get(b"N") else {
        return Some(None);
    };
    let mut less = looks.len() > 1;
    let mut kept = Dictionary::new();
    match deref_obj(doc, normal) {
        Some(Object::Dictionary(states)) => {
            let state = annot.get(b"AS").and_then(Object::as_name).ok();
            let Some((state, look)) =
                state.and_then(|state| Some((state, states.get(state).ok()?)))
            else {
                return Some(None);
            };
            less |= states.len() > 1;
            let mut only = Dictionary::new();
            only.set(state.to_vec(), look.clone());
            kept.set("N", only);
        }
        _ => kept.set("N", normal.clone()),
    }
    less.then_some(Some(kept))
}

/// Keeps of each annotation only the appearance it shows. Returns how many annotations lost one.
pub(super) fn keep_shown_appearances(doc: &mut Document) -> usize {
    let changes: Vec<(ObjectId, Option<Dictionary>)> = doc
        .objects
        .iter()
        .filter_map(|(id, object)| {
            let annot = object.as_dict().ok()?;
            Some((*id, shown_appearance(doc, annot)?))
        })
        .collect();
    let count = changes.len();
    for (id, looks) in changes {
        if let Ok(Object::Dictionary(annot)) = doc.get_object_mut(id) {
            match looks {
                Some(looks) => annot.set("AP", looks),
                None => {
                    annot.remove(b"AP");
                }
            }
        }
    }
    count
}
