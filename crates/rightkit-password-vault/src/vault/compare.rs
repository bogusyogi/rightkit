//! What differs between the versions of an item in conflict. The values are compared here, so nothing outside needs a
//! secret to say whether it changed.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::{json, Value};

use super::{heads_of, Body, ItemMeta, Vault};
use crate::error::Result;
use crate::revealable::PASSKEY_RECORD_FIELD;
use crate::template::template_of;
use crate::{hotp, recovery_codes, totp};

/// Where a compared field sits: a part of the item itself, or one of its named fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldPlace {
    Item,
    Field,
}

/// One field across the heads of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldComparison {
    pub name: String,
    pub place: FieldPlace,
    pub secret: bool,
    /// Whether the live heads disagree. A deleted head has no content and is left out.
    pub changed: bool,
    /// One value per head, in the order of [`Vault::conflicts`], null where the head has none. Absent for a secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<Value>>,
}

fn differs<T: PartialEq>(mut each: impl Iterator<Item = T>) -> bool {
    match each.next() {
        Some(first) => each.any(|next| next != first),
        None => false,
    }
}

/// Whether `name` is a secret of this content, by where it is kept or by what its record type or owner says it is.
fn is_secret(body: &Body, name: &str) -> bool {
    body.secrets.contains_key(name)
        || [
            hotp::SEED_FIELD,
            totp::SEED_FIELD,
            totp::FALLBACK_SEED_FIELD,
            recovery_codes::SECRET_FIELD,
            PASSKEY_RECORD_FIELD,
        ]
        .contains(&name)
        // The kind's own type too: the one the item names may be of a newer version.
        || [&body.meta, &ItemMeta::default()]
            .into_iter()
            .filter_map(|meta| template_of(body.kind, meta))
            .any(|t| t.fields.iter().any(|f| f.secret && f.name == name))
        || body
            .meta
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .any(|custom| custom.sensitive && custom.value_key() == name)
}

impl Vault {
    /// Every field of the heads of item `id`, and whether they disagree on it. A field that is a secret
    /// in any head is a secret here.
    pub fn compare_heads(&self, id: &str) -> Result<Vec<FieldComparison>> {
        self.keys()?;
        let item = self.stored(id)?;
        let heads = heads_of(item)
            .into_iter()
            .map(|head| {
                if head.tombstone {
                    Ok(None)
                } else {
                    self.body(item, head).map(Some)
                }
            })
            .collect::<Result<Vec<Option<Body>>>>()?;
        let live = || heads.iter().flatten();
        let shown = |name: &str, place, value: &dyn Fn(&Body) -> Value| FieldComparison {
            name: name.to_string(),
            place,
            secret: false,
            changed: differs(live().map(value)),
            values: Some(
                heads
                    .iter()
                    .map(|head| head.as_ref().map_or(Value::Null, value))
                    .collect(),
            ),
        };
        let part =
            |name: &str, value: &dyn Fn(&Body) -> Value| shown(name, FieldPlace::Item, value);
        let mut out = vec![
            part("kind", &|b| json!(b.kind)),
            part("title", &|b| json!(b.title)),
            part("username", &|b| json!(b.username)),
            part("origins", &|b| json!(b.origins)),
            part("template", &|b| json!(b.meta.template)),
            part("favorite", &|b| json!(b.meta.favorite)),
            part("tags", &|b| json!(b.meta.tags)),
            part("folder", &|b| json!(b.meta.folder)),
            part("sections", &|b| json!(b.meta.sections)),
            part("trashed", &|b| json!(b.trashed_at.is_some())),
        ];
        // What a newer version wrote: its meaning is not known here, so no value is shown.
        if live().any(|b| !b.extra.is_empty() || !b.meta.other.is_empty()) {
            out.push(FieldComparison {
                name: "other".to_string(),
                place: FieldPlace::Item,
                secret: true,
                changed: differs(live().map(|b| (&b.extra, &b.meta.other))),
                values: None,
            });
        }
        let names: BTreeSet<&String> = live()
            .flat_map(|b| b.fields.keys().chain(b.secrets.keys()))
            .collect();
        for name in names {
            out.push(if live().any(|b| is_secret(b, name)) {
                FieldComparison {
                    name: name.clone(),
                    place: FieldPlace::Field,
                    secret: true,
                    changed: differs(live().map(|b| (b.secrets.get(name), b.fields.get(name)))),
                    values: None,
                }
            } else {
                shown(name, FieldPlace::Field, &|b| json!(b.fields.get(name)))
            });
        }
        Ok(out)
    }
}
