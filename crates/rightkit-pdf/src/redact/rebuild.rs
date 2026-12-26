//! What `sanitize` leaves of a document: what showing its pages needs.
//!
//! The catalog, the page tree and the form dictionary keep a fixed list of entries, so what hangs
//! from any other entry (bookmarks, named destinations, article threads, page labels, the structure
//! tree, attachments) is no longer reached and is pruned. Entries that carry the same things on
//! other objects are taken off each of them, and so are all actions but going somewhere.

use std::collections::{BTreeSet, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};

use super::{deref_obj, drop_annotations, forget};

/// The language and the viewer settings stay: they say how to read and show the pages.
const CATALOG: [&[u8]; 8] = [
    b"Type",
    b"Lang",
    b"ViewerPreferences",
    b"Version",
    b"Pages",
    b"AcroForm",
    b"OCProperties",
    b"OutputIntents",
];
const PAGE_TREE: [&[u8]; 8] = [
    b"Type",
    b"Parent",
    b"Kids",
    b"Count",
    b"Resources",
    b"MediaBox",
    b"CropBox",
    b"Rotate",
];
const PAGE: [&[u8]; 14] = [
    b"Type",
    b"Parent",
    b"Resources",
    b"MediaBox",
    b"CropBox",
    b"BleedBox",
    b"TrimBox",
    b"ArtBox",
    b"Contents",
    b"Rotate",
    b"Group",
    b"Annots",
    b"UserUnit",
    b"Tabs",
];
const FORM: [&[u8]; 6] = [
    b"Fields",
    b"NeedAppearances",
    b"SigFlags",
    b"DR",
    b"DA",
    b"Q",
];
/// Entries no page needs, wherever they are.
const HIDDEN: [&[u8]; 17] = [
    b"Metadata",
    b"PieceInfo",
    b"AF",
    b"AA",
    b"SE",
    b"SD",
    b"StructParent",
    b"StructParents",
    b"Thumb",
    b"LastModified",
    b"OPI",
    b"Alternates",
    b"JS",
    b"EF",
    b"RF",
    b"Ref",
    b"PtData",
];
/// Dictionaries whose keys are names the document chose, not entries.
const NAME_MAPS: [&[u8]; 6] = [
    b"Font",
    b"XObject",
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
];
/// The actions that only go somewhere.
const ACTIONS: [&[u8]; 4] = [b"GoTo", b"GoToR", b"URI", b"Named"];
/// Annotations that carry a file or media.
const CARRIERS: [&[u8]; 6] = [
    b"FileAttachment",
    b"Sound",
    b"Movie",
    b"Screen",
    b"RichMedia",
    b"3D",
];

/// What the keys and values of a dictionary are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Entries,
    Names,
    /// `/AP`: each value is an appearance or a map of them by state name.
    Appearances,
    PropertyNames,
    /// A marked-content property list.
    Property,
}

fn child(role: Role, key: &[u8]) -> Role {
    match role {
        Role::Entries if key == b"AP" => Role::Appearances,
        Role::Entries if key == b"Properties" => Role::PropertyNames,
        Role::Entries if key == b"CharProcs" || NAME_MAPS.contains(&key) => Role::Names,
        Role::Appearances => Role::Names,
        Role::PropertyNames => Role::Property,
        _ => Role::Entries,
    }
}

/// The objects that are referred to in a role other than [`Role::Entries`].
fn roles(doc: &Document) -> HashMap<ObjectId, Role> {
    fn visit(object: &Object, role: Role, found: &mut Vec<(ObjectId, Role)>) {
        match object {
            Object::Array(items) => items.iter().for_each(|item| visit(item, role, found)),
            Object::Dictionary(dict) => {
                for (key, value) in dict.iter() {
                    let role = child(role, key);
                    match value {
                        Object::Reference(id) if role != Role::Entries => found.push((*id, role)),
                        _ => visit(value, role, found),
                    }
                }
            }
            // A stream is never a map of names.
            Object::Stream(stream) => {
                let dict = Object::Dictionary(stream.dict.clone());
                visit(&dict, Role::Entries, found);
            }
            _ => {}
        }
    }
    let mut roles = HashMap::new();
    let mut found = Vec::new();
    for object in doc.objects.values() {
        visit(object, Role::Entries, &mut found);
    }
    while let Some((id, role)) = found.pop() {
        if roles.insert(id, role).is_none() {
            if let Ok(object) = doc.get_object(id) {
                visit(object, role, &mut found);
            }
        }
    }
    roles
}

fn action_kind(dict: &Dictionary) -> Option<&[u8]> {
    dict.get(b"S").ok()?.as_name().ok()
}

/// True for an action dictionary that does something other than go somewhere.
fn is_blocked(value: &Object, blocked: &HashSet<ObjectId>) -> bool {
    match value {
        Object::Reference(id) => blocked.contains(id),
        Object::Dictionary(dict) => action_kind(dict).is_some_and(|kind| !ACTIONS.contains(&kind)),
        Object::Array(items) => items.iter().any(|item| is_blocked(item, blocked)),
        _ => false,
    }
}

fn name_of(key: &[u8]) -> String {
    String::from_utf8_lossy(key).into_owned()
}

fn strip(
    object: &mut Object,
    role: Role,
    blocked: &HashSet<ObjectId>,
    gone: &mut BTreeSet<String>,
) {
    let (dict, role) = match object {
        Object::Array(items) => {
            items
                .iter_mut()
                .for_each(|item| strip(item, role, blocked, gone));
            return;
        }
        Object::Dictionary(dict) => (dict, role),
        Object::Stream(stream) => (&mut stream.dict, Role::Entries),
        _ => return,
    };
    let mut drop: Vec<&[u8]> = Vec::new();
    if matches!(role, Role::Entries | Role::Property) {
        drop.extend(HIDDEN.iter().filter(|key| dict.has(key)));
        for key in [&b"A"[..], b"PA"] {
            if dict.get(key).is_ok_and(|value| is_blocked(value, blocked)) {
                drop.push(key);
            }
        }
        // What an action goes on to do after going there.
        if action_kind(dict).is_some_and(|kind| ACTIONS.contains(&kind)) && dict.has(b"Next") {
            drop.push(b"Next");
        }
    }
    if role == Role::Property {
        let text = [&b"ActualText"[..], b"Alt", b"E"];
        drop.extend(text.into_iter().filter(|key| dict.has(key)));
    }
    for key in drop {
        dict.remove(key);
        gone.insert(name_of(key));
    }
    for (key, value) in dict.iter_mut() {
        strip(value, child(role, key), blocked, gone);
    }
}

/// Removes every entry of `dict` not in `keep`.
fn keep_only(dict: &mut Dictionary, keep: &[&[u8]], of: &str, gone: &mut BTreeSet<String>) {
    let extra: Vec<Vec<u8>> = dict
        .iter()
        .map(|(key, _)| key.clone())
        .filter(|key| !keep.contains(&key.as_slice()))
        .collect();
    for key in extra {
        dict.remove(&key);
        gone.insert(format!("{of}{}", name_of(&key)));
    }
}

/// The named destinations of the document, by name.
fn named_destinations(doc: &Document) -> HashMap<Vec<u8>, Object> {
    let mut out = HashMap::new();
    let Ok(catalog) = doc.catalog() else {
        return out;
    };
    let dict = |object: &Object| deref_obj(doc, object).and_then(|o| o.as_dict().ok().cloned());
    let target = |value: &Object| -> Option<Object> {
        let value = match deref_obj(doc, value)? {
            Object::Dictionary(entry) => deref_obj(doc, entry.get(b"D").ok()?)?,
            other => other,
        };
        matches!(value, Object::Array(_)).then(|| value.clone())
    };
    if let Some(dests) = catalog.get(b"Dests").ok().and_then(dict) {
        for (name, value) in dests.iter() {
            if let Some(found) = target(value) {
                out.insert(name.clone(), found);
            }
        }
    }
    let tree = catalog.get(b"Names").ok().and_then(dict);
    let mut queue: Vec<Object> = tree
        .and_then(|names| names.get(b"Dests").ok().cloned())
        .into_iter()
        .collect();
    let mut seen: HashSet<ObjectId> = HashSet::new();
    while let Some(node) = queue.pop() {
        if let Ok(id) = node.as_reference() {
            if !seen.insert(id) {
                continue;
            }
        }
        let Some(node) = dict(&node) else {
            continue;
        };
        let array = |key: &[u8]| {
            let value = node.get(key).ok().and_then(|o| deref_obj(doc, o));
            value.and_then(|o| o.as_array().ok())
        };
        for pair in array(b"Names")
            .into_iter()
            .flat_map(|n| n.as_chunks::<2>().0)
        {
            if let (Object::String(name, _), Some(found)) = (&pair[0], target(&pair[1])) {
                out.insert(name.clone(), found);
            }
        }
        queue.extend(array(b"Kids").into_iter().flatten().cloned());
    }
    out
}

/// Gives every link and action that names a destination the destination itself, or drops the name.
fn inline_destinations(object: &mut Object, named: &HashMap<Vec<u8>, Object>) {
    let dict = match object {
        Object::Array(items) => {
            items
                .iter_mut()
                .for_each(|item| inline_destinations(item, named));
            return;
        }
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &mut stream.dict,
        _ => return,
    };
    let goto = dict
        .get(b"S")
        .is_ok_and(|s| s.as_name().is_ok_and(|s| s == b"GoTo"));
    for key in [&b"Dest"[..], b"D"] {
        if key == b"D" && !goto {
            continue;
        }
        let name = match dict.get(key) {
            Ok(Object::Name(name)) | Ok(Object::String(name, _)) => name.clone(),
            _ => continue,
        };
        match named.get(&name) {
            Some(target) => dict.set(key.to_vec(), target.clone()),
            None => {
                dict.remove(key);
            }
        }
    }
    dict.iter_mut()
        .for_each(|(_, value)| inline_destinations(value, named));
}

/// Makes every annotation written inside a page's `/Annots` an object of its own, so that it can
/// be taken off the page and out of the form like any other.
pub(super) fn own_annotations(doc: &mut Document) {
    let pages: Vec<ObjectId> = doc.page_iter().collect();
    for page_id in pages {
        let Some(annots) = doc
            .get_object(page_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|page| page.get(b"Annots").ok())
        else {
            continue;
        };
        let holder = annots.as_reference().ok();
        let Some(items) = deref_obj(doc, annots).and_then(|o| o.as_array().ok()) else {
            continue;
        };
        if !items.iter().any(|item| item.as_dict().is_ok()) {
            continue;
        }
        let items: Vec<Object> = items
            .clone()
            .into_iter()
            .map(|item| match item {
                Object::Dictionary(annot) => Object::Reference(doc.add_object(annot)),
                other => other,
            })
            .collect();
        match holder {
            Some(id) => doc.set_object(id, Object::Array(items)),
            None => {
                if let Ok(Object::Dictionary(page)) = doc.get_object_mut(page_id) {
                    page.set("Annots", items);
                }
            }
        }
    }
}

/// Takes the file and media annotations off the pages.
fn drop_carriers(doc: &mut Document, gone: &mut BTreeSet<String>) {
    let mut carriers = Vec::new();
    for page_id in doc.page_iter() {
        let annots = doc
            .get_object(page_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|page| deref_obj(doc, page.get(b"Annots").ok()?)?.as_array().ok());
        for item in annots.into_iter().flatten() {
            let Ok(id) = item.as_reference() else {
                continue;
            };
            let kind = doc
                .get_object(id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .and_then(|annot| annot.get(b"Subtype").ok()?.as_name().ok());
            if let Some(kind) = kind.filter(|kind| CARRIERS.contains(kind)) {
                gone.insert(format!("Annotation/{}", name_of(kind)));
                carriers.push(id);
            }
        }
    }
    drop_annotations(doc, carriers);
}

/// Layer names and the labels in the layer panel: visibility does not depend on them.
fn blank_layers(object: &mut Object, gone: &mut BTreeSet<String>) {
    let dict = match object {
        Object::Array(items) => {
            items.iter_mut().for_each(|item| blank_layers(item, gone));
            return;
        }
        Object::Dictionary(dict) => dict,
        _ => return,
    };
    if dict
        .get(b"Name")
        .is_ok_and(|n| n.as_str().is_ok_and(|n| !n.is_empty()))
    {
        dict.set("Name", Object::String(Vec::new(), StringFormat::Literal));
        gone.insert("OptionalContent/Name".to_string());
    }
    for key in [&b"Usage"[..], b"Creator"] {
        if dict.remove(key).is_some() {
            gone.insert(format!("OptionalContent/{}", name_of(key)));
        }
    }
    if let Ok(Object::Array(order)) = dict.get_mut(b"Order") {
        drop_labels(order, gone);
    }
    dict.iter_mut()
        .for_each(|(_, value)| blank_layers(value, gone));
}

fn drop_labels(order: &mut Vec<Object>, gone: &mut BTreeSet<String>) {
    let before = order.len();
    order.retain(|item| !matches!(item, Object::String(..)));
    if order.len() != before {
        gone.insert("OptionalContent/Label".to_string());
    }
    for item in order {
        if let Object::Array(inner) = item {
            drop_labels(inner, gone);
        }
    }
}

fn blank_optional_content(doc: &mut Document, gone: &mut BTreeSet<String>) {
    let layers: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, object)| {
            let kind = object.as_dict().ok().and_then(|d| d.get(b"Type").ok());
            kind.is_some_and(|kind| kind.as_name().is_ok_and(|kind| kind == b"OCG"))
        })
        .map(|(id, _)| *id)
        .collect();
    let properties = doc
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"OCProperties").ok())
        .and_then(|o| o.as_reference().ok());
    for id in layers.into_iter().chain(properties) {
        if let Ok(object) = doc.get_object_mut(id) {
            blank_layers(object, gone);
        }
    }
    // Or written inside the catalog.
    let root = doc.trailer.get(b"Root").and_then(Object::as_reference);
    if let Ok(root) = root {
        if let Ok(Object::Dictionary(catalog)) = doc.get_object_mut(root) {
            if let Ok(properties) = catalog.get_mut(b"OCProperties") {
                blank_layers(properties, gone);
            }
        }
    }
}

/// Reduces `doc` to what showing its pages needs; returns what went, sorted. Running it again
/// finds nothing, which is how a sanitized file is checked. Unreached objects are left for the
/// caller's prune.
pub(super) fn keep_what_pages_need(doc: &mut Document) -> Vec<String> {
    let mut gone = BTreeSet::new();
    own_annotations(doc);
    let named = named_destinations(doc);
    for object in doc.objects.values_mut() {
        inline_destinations(object, &named);
    }
    if doc.trailer.remove(b"Info").is_some() {
        gone.insert("Info".to_string());
    }
    drop_carriers(doc, &mut gone);

    let root = doc.trailer.get(b"Root").and_then(Object::as_reference).ok();
    let mut form = None;
    if let Some(root) = root {
        if let Ok(Object::Dictionary(catalog)) = doc.get_object_mut(root) {
            let names = catalog.get(b"Names").ok().cloned();
            keep_only(catalog, &CATALOG, "", &mut gone);
            form = catalog.get(b"AcroForm").and_then(Object::as_reference).ok();
            if let Ok(Object::Dictionary(inline)) = catalog.get_mut(b"AcroForm") {
                keep_only(inline, &FORM, "AcroForm/", &mut gone);
            }
            // Say which name trees went.
            let names = names.and_then(|names| deref_obj(doc, &names)?.as_dict().ok().cloned());
            for (key, _) in names.iter().flat_map(|names| names.iter()) {
                gone.insert(format!("Names/{}", name_of(key)));
            }
        }
    }
    if let Some(id) = form {
        if let Ok(Object::Dictionary(form)) = doc.get_object_mut(id) {
            keep_only(form, &FORM, "AcroForm/", &mut gone);
        }
    }

    let pages: HashSet<ObjectId> = doc.page_iter().collect();
    for (id, object) in doc.objects.iter_mut() {
        let Object::Dictionary(dict) = object else {
            continue;
        };
        if pages.contains(id) {
            keep_only(dict, &PAGE, "Page/", &mut gone);
        } else if dict
            .get(b"Type")
            .is_ok_and(|kind| kind.as_name().is_ok_and(|kind| kind == b"Pages"))
        {
            keep_only(dict, &PAGE_TREE, "Pages/", &mut gone);
        }
    }
    blank_optional_content(doc, &mut gone);

    // Structure elements go by what they are too, whatever still points at one.
    let elements: HashSet<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, object)| {
            let kind = object.as_dict().ok().and_then(|d| d.get(b"Type").ok());
            kind.and_then(|kind| kind.as_name().ok())
                .is_some_and(|kind| kind == b"StructElem" || kind == b"StructTreeRoot")
        })
        .map(|(id, _)| *id)
        .collect();
    if !elements.is_empty() {
        doc.objects.retain(|id, _| !elements.contains(id));
        for object in doc.objects.values_mut() {
            forget(object, &elements);
        }
        gone.insert("StructTreeRoot".to_string());
    }

    let blocked: HashSet<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, object)| {
            let kind = object.as_dict().ok().and_then(action_kind);
            kind.is_some_and(|kind| !ACTIONS.contains(&kind))
        })
        .map(|(id, _)| *id)
        .collect();
    let roles = roles(doc);
    for (id, object) in doc.objects.iter_mut() {
        let role = roles.get(id).copied().unwrap_or(Role::Entries);
        strip(object, role, &blocked, &mut gone);
    }
    gone.into_iter().collect()
}
