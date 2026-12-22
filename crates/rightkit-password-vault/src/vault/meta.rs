//! What an item carries beside its name, its fields and its secrets: how it is filed, which template it follows, and the
//! layout of its custom fields. All of it lives in the sealed body.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const MAX_TAGS: usize = 64;
pub const MAX_SECTIONS: usize = 32;
pub const MAX_CUSTOM_FIELDS: usize = 128;
const MAX_LABEL: usize = 120;

/// How a field's value is written and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Secret,
    Multiline,
    Date,
    /// `YYYY-MM`.
    Month,
    Url,
    Email,
    Phone,
    Otp,
    Number,
    /// ISO 3166-1 alpha-2.
    Country,
    /// The id of another item of this vault.
    Reference,
}

/// One field the owner added. Its value is in the item's `secrets` when `sensitive`, in `fields` otherwise, under
/// [`CustomField::value_key`]; a value never appears here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomField {
    /// Unique in the item: 1 to 40 of `a-z`, `0-9`, `_`.
    pub id: String,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default)]
    pub sensitive: bool,
}

impl CustomField {
    pub fn value_key(&self) -> String {
        format!("x.{}", self.id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub fields: Vec<CustomField>,
}

/// An item's filing and layout. `other` keeps what a newer version wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemMeta {
    /// The record template (`template::template`), when the item is more specific than its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<Section>,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "item details",
        reason,
    }
}

fn label(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_LABEL || text.chars().any(char::is_control) {
        return Err(bad("a label must be 1 to 120 printable characters"));
    }
    Ok(text.to_string())
}

impl ItemMeta {
    /// Trims the labels, drops repeated tags (compared without case) and refuses what no editor may write.
    pub(crate) fn normalized(mut self) -> Result<ItemMeta> {
        let mut tags: Vec<String> = Vec::with_capacity(self.tags.len());
        for tag in &self.tags {
            let tag = label(tag)?;
            if !tags.iter().any(|t| t.to_lowercase() == tag.to_lowercase()) {
                tags.push(tag);
            }
        }
        if tags.len() > MAX_TAGS || self.sections.len() > MAX_SECTIONS {
            return Err(bad("too many tags or sections"));
        }
        self.tags = tags;
        self.folder = match self.folder.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(folder) => Some(label(folder)?),
        };
        let mut ids: Vec<&str> = Vec::new();
        for field in self.sections.iter().flat_map(|s| &s.fields) {
            let sound = (1..=40).contains(&field.id.len())
                && field
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !sound || ids.contains(&field.id.as_str()) {
                return Err(bad("a custom field needs a unique, plain id"));
            }
            label(&field.label)?;
            if matches!(field.kind, FieldKind::Secret | FieldKind::Otp) && !field.sensitive {
                return Err(bad("a secret or one-time-code field is always sensitive"));
            }
            ids.push(&field.id);
        }
        if ids.len() > MAX_CUSTOM_FIELDS {
            return Err(bad("too many custom fields"));
        }
        Ok(self)
    }

    /// Refuses a sensitive custom field whose value was put among the non-secret fields.
    pub(crate) fn check_placement(&self, fields: &BTreeMap<String, String>) -> Result<()> {
        let leaked = self
            .sections
            .iter()
            .flat_map(|s| &s.fields)
            .any(|f| f.sensitive && fields.contains_key(&f.value_key()));
        if leaked {
            return Err(bad("a sensitive field's value belongs with the secrets"));
        }
        Ok(())
    }
}
