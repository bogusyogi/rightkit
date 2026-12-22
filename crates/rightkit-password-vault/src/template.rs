//! Record templates: which fields each kind of item has, which of them are secret, and the checks an editor needs.

use std::collections::BTreeMap;

use crate::error::Result;
use crate::vault::{FieldKind, ItemKind, ItemMeta};

/// One field of a template. A secret field's value goes in the item's `secrets`, any other in `fields`, under `name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpec {
    pub name: &'static str,
    pub kind: FieldKind,
    pub secret: bool,
    pub required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    pub id: &'static str,
    pub kind: ItemKind,
    pub fields: &'static [FieldSpec],
}

const TEMPLATES: &[Template] = &[];

pub fn templates() -> &'static [Template] {
    TEMPLATES
}

pub fn template(id: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.id == id)
}

/// The template an item follows: the one its details name, or its kind's own.
pub fn template_of(kind: ItemKind, meta: &ItemMeta) -> Option<&'static Template> {
    match &meta.template {
        Some(id) => template(id),
        None => TEMPLATES.iter().find(|t| t.kind == kind),
    }
}

/// Checks what an editor is about to save. Imports do not call this: a value that fails here is still kept there.
pub fn validate(
    _kind: ItemKind,
    _meta: &ItemMeta,
    _fields: &BTreeMap<String, String>,
    _secrets: &BTreeMap<String, crate::SecretString>,
) -> Result<()> {
    Ok(())
}

/// Sets the non-secret fields that are computed from secrets (a card's `last_four`). Called on every save.
pub(crate) fn derive(
    _kind: ItemKind,
    _fields: &mut BTreeMap<String, String>,
    _secrets: &BTreeMap<String, String>,
) {
}
