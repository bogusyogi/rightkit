//! What a page holds but does not show counts as page content. Layers that are off are removed from
//! page content and annotations; of each annotation only the appearance it shows stays; a form that
//! nothing draws leaves every resource list; a form, pattern or appearance that holds content of an
//! off layer refuses the redaction.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use lopdf::content::Operation;
use lopdf::{Dictionary, Document, Object, ObjectId};

use super::{
    bounds_of, deref_obj, dict_at, dict_at_mut, dict_of, fonts, hits_inclusive, list_slot,
    matrix_of, numbers, resources_holder, RedactError,
};
use crate::inspect::{page_content_stream_ids, resolve_inherited, ContentBudget};
use crate::model::{Matrix, PdfRect};

/// The hidden flag of an annotation (`/F` bit 2).
const HIDDEN_FLAG: i64 = 2;

fn refused(id: ObjectId) -> RedactError {
    RedactError::HiddenContent {
        page: 0,
        id: id.0,
        generation: id.1,
    }
}

fn is_form(doc: &Document, id: ObjectId) -> bool {
    let subtype = doc
        .get_object(id)
        .ok()
        .and_then(|object| object.as_stream().ok())
        .and_then(|stream| deref_obj(doc, stream.dict.get(b"Subtype").ok()?));
    subtype.is_some_and(|o| o.as_name().is_ok_and(|name| name == b"Form"))
}

/// The forms the XObject list of `holder` names.
fn listed_forms(doc: &Document, holder: Option<ObjectId>) -> Vec<(Vec<u8>, ObjectId)> {
    holder
        .and_then(|id| list_slot(doc, id, b"XObject"))
        .and_then(|slot| dict_at(doc, &slot))
        .into_iter()
        .flat_map(|list| list.iter())
        .filter_map(|(name, value)| Some((name.clone(), value.as_reference().ok()?)))
        .filter(|(_, id)| is_form(doc, *id))
        .collect()
}

/// The names `streams`, read as one, draw with `Do`; `None` when they cannot be read.
fn names_drawn(doc: &Document, streams: &[ObjectId]) -> Option<HashSet<Vec<u8>>> {
    let mut budget = ContentBudget::new();
    let mut bytes = Vec::new();
    for id in streams {
        bytes.extend(budget.decode_stream(doc, *id).ok()?);
        bytes.push(b'\n');
    }
    let content = budget.parse(&bytes, true).ok()?;
    let names = content
        .operations
        .iter()
        .filter(|op| op.operator == "Do")
        .filter_map(|op| Some(op.operands.first()?.as_name().ok()?.to_vec()));
    Some(names.collect())
}

/// The content streams something draws: those of pages, appearances, tiling patterns, Type 3
/// glyphs and soft mask groups, and the forms they draw. Content that cannot be read may draw any
/// form its resources list.
pub(super) fn drawn_streams(doc: &Document) -> HashSet<ObjectId> {
    let own = |id: ObjectId| {
        let dict = doc.get_object(id).ok().and_then(dict_of);
        dict.is_some_and(|dict| dict.has(b"Resources"))
            .then_some(id)
    };
    let mut queue: Vec<(Option<ObjectId>, Vec<ObjectId>)> = doc
        .page_iter()
        .map(|page| (resources_holder(doc, page), doc.get_page_contents(page)))
        .collect();
    queue.extend(
        fonts::appearance_streams(doc)
            .into_iter()
            .map(|id| (own(id), vec![id])),
    );
    for (id, object) in &doc.objects {
        let Some(dict) = dict_of(object) else {
            continue;
        };
        if object.as_stream().is_ok() && dict.has(b"PatternType") {
            queue.push((own(*id), vec![*id]));
        }
        let inner = |key: &[u8]| {
            dict.get(key)
                .ok()
                .and_then(|o| deref_obj(doc, o))
                .and_then(|o| o.as_dict().ok())
        };
        for (_, glyph) in inner(b"CharProcs").into_iter().flat_map(|all| all.iter()) {
            if let Ok(glyph) = glyph.as_reference() {
                queue.push((own(*id), vec![glyph]));
            }
        }
        let group = inner(b"SMask").and_then(|mask| mask.get(b"G").ok()?.as_reference().ok());
        if let Some(group) = group {
            queue.push((own(group), vec![group]));
        }
    }
    let mut drawn = HashSet::new();
    let mut seen = HashSet::new();
    while let Some((holder, streams)) = queue.pop() {
        if !seen.insert((holder, streams.clone())) {
            continue;
        }
        drawn.extend(streams.iter().copied());
        let names = names_drawn(doc, &streams);
        for (name, form) in listed_forms(doc, holder) {
            if names.as_ref().is_none_or(|names| names.contains(&name)) {
                // A form without resources of its own draws with those of what shows it.
                queue.push((own(form).or(holder), vec![form]));
            }
        }
    }
    drawn
}

/// The transparency groups of soft masks: content that a graphics state draws.
pub(super) fn soft_mask_groups(doc: &Document) -> Vec<ObjectId> {
    doc.objects
        .values()
        .filter_map(dict_of)
        .filter_map(|state| deref_obj(doc, state.get(b"SMask").ok()?)?.as_dict().ok())
        .filter_map(|mask| mask.get(b"G").ok()?.as_reference().ok())
        .collect()
}

/// Deepest form nesting followed for soft masks, and most operators in all.
const MAX_MASK_DEPTH: usize = 16;
const MAX_MASK_OPERATORS: usize = 1 << 22;

/// Where the box of the form `stream` lands when it is drawn at `ctm`, with the matrix its content
/// is drawn with.
fn placed(doc: &Document, stream: &Dictionary, ctm: Matrix) -> (Option<PdfRect>, Matrix) {
    let array = |key: &[u8]| {
        let found = deref_obj(doc, stream.get(key).ok()?)?.as_array().ok()?;
        Some(numbers(found))
    };
    let matrix = array(b"Matrix")
        .and_then(|n| matrix_of(&n))
        .unwrap_or(Matrix::IDENTITY)
        .then(ctm);
    let bounds = array(b"BBox").and_then(|n| {
        let &[left, bottom, right, top] = n.as_slice() else {
            return None;
        };
        let corners = [(left, bottom), (right, bottom), (right, top), (left, top)];
        bounds_of(&corners.map(|corner| matrix.transform(corner)))
    });
    (bounds, matrix)
}

/// A box that cannot be told counts as under a mark.
fn reaches(rects: &[PdfRect], bounds: Option<PdfRect>) -> bool {
    !rects.is_empty() && bounds.is_none_or(|bounds| hits_inclusive(rects, &bounds))
}

/// The walk that looks for soft masks set under a mark, through the forms that are drawn.
struct MaskWalk<'a> {
    doc: &'a Document,
    rects: &'a [PdfRect],
    budget: ContentBudget,
    forms: HashMap<ObjectId, Rc<Vec<Operation>>>,
    operators: usize,
}

impl<'a> MaskWalk<'a> {
    /// The entry `name` of the list `kind` of `resources`.
    fn entry(
        &self,
        resources: Option<&'a Dictionary>,
        kind: &[u8],
        name: Option<&[u8]>,
    ) -> Option<&'a Object> {
        let list = deref_obj(self.doc, resources?.get(kind).ok()?)?
            .as_dict()
            .ok()?;
        list.get(name?).ok()
    }

    /// The group of the soft mask that the graphics state `state` sets.
    fn group(&self, state: &'a Object) -> Option<&'a Dictionary> {
        let state = deref_obj(self.doc, state)?.as_dict().ok()?;
        let mask = deref_obj(self.doc, state.get(b"SMask").ok()?)?
            .as_dict()
            .ok()?;
        let group = deref_obj(self.doc, mask.get(b"G").ok()?)?;
        group.as_stream().ok().map(|stream| &stream.dict)
    }

    /// Whether `ops`, drawn at `ctm`, set a soft mask whose group reaches a mark. `None` when that
    /// cannot be followed.
    fn walk<'o>(
        &mut self,
        ops: impl Iterator<Item = &'o Operation>,
        resources: Option<&'a Dictionary>,
        mut ctm: Matrix,
        depth: usize,
    ) -> Option<bool> {
        let mut stack = Vec::new();
        for op in ops {
            self.operators += 1;
            if self.operators > MAX_MASK_OPERATORS {
                return None;
            }
            let name = op.operands.first().and_then(|o| o.as_name().ok());
            match op.operator.as_str() {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap_or(ctm),
                "cm" => ctm = matrix_of(&numbers(&op.operands))?.then(ctm),
                "gs" => {
                    let state = self.entry(resources, b"ExtGState", name);
                    if let Some(group) = state.and_then(|state| self.group(state)) {
                        if reaches(self.rects, placed(self.doc, group, ctm).0) {
                            return Some(true);
                        }
                    }
                }
                "Do" => {
                    let listed = self.entry(resources, b"XObject", name);
                    let Some(id) = listed.and_then(|o| o.as_reference().ok()) else {
                        continue;
                    };
                    if !is_form(self.doc, id) {
                        continue;
                    }
                    let doc = self.doc;
                    let form = &doc.get_object(id).ok()?.as_stream().ok()?.dict;
                    let (bounds, inside) = placed(doc, form, ctm);
                    // A form under a mark is refused or removed whole.
                    if reaches(self.rects, bounds) {
                        continue;
                    }
                    if depth >= MAX_MASK_DEPTH {
                        return None;
                    }
                    let drawn = match self.forms.get(&id) {
                        Some(drawn) => Rc::clone(drawn),
                        None => {
                            let content = self.budget.content(doc, id, true).ok()?;
                            let drawn = Rc::new(content.operations);
                            self.forms.insert(id, Rc::clone(&drawn));
                            drawn
                        }
                    };
                    let own = form
                        .get(b"Resources")
                        .ok()
                        .and_then(|o| deref_obj(doc, o))
                        .and_then(|o| o.as_dict().ok());
                    if self.walk(drawn.iter(), own.or(resources), inside, depth + 1)? {
                        return Some(true);
                    }
                }
                _ => {}
            }
        }
        Some(false)
    }
}

/// Whether the page's content `streams` set a soft mask whose group, where it is set, reaches one of
/// `rects`; so does a form clear of every mark that sets one. The group is not edited, so such a
/// page is refused. `None` when that cannot be followed.
pub(super) fn soft_mask_reaches(
    doc: &Document,
    resources: Option<&Object>,
    streams: &[Vec<Operation>],
    rects: &[PdfRect],
) -> Option<bool> {
    if rects.is_empty() || soft_mask_groups(doc).is_empty() {
        return Some(false);
    }
    let resources = resources
        .and_then(|o| deref_obj(doc, o))
        .and_then(|o| o.as_dict().ok());
    let mut walk = MaskWalk {
        doc,
        rects,
        budget: ContentBudget::new(),
        forms: HashMap::new(),
        operators: 0,
    };
    walk.walk(streams.iter().flatten(), resources, Matrix::IDENTITY, 0)
}

/// Takes every form that nothing draws out of every resource list.
pub(super) fn drop_undrawn_forms(doc: &mut Document) {
    let drawn = drawn_streams(doc);
    let mut slots = fonts::resource_slots(doc, b"XObject");
    slots.extend(fonts::form_slot(doc, b"XObject"));
    for slot in slots {
        let undrawn: Vec<Vec<u8>> = dict_at(doc, &slot)
            .into_iter()
            .flat_map(|list| list.iter())
            .filter(|(_, value)| {
                value
                    .as_reference()
                    .is_ok_and(|id| is_form(doc, id) && !drawn.contains(&id))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if let Some(list) = dict_at_mut(doc, &slot) {
            for name in undrawn {
                list.remove(&name);
            }
        }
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
