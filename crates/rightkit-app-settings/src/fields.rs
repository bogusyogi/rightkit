//! Strict reading of a host's settings document into its own types, and the small rules its
//! setters share. The keys, types and defaults are the host's.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::CommandArg;

/// Why a settings document is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    Oversized,
    Malformed,
    UnknownVersion,
}

impl ParseError {
    pub fn as_str(self) -> &'static str {
        match self {
            ParseError::Oversized => "oversized",
            ParseError::Malformed => "malformed",
            ParseError::UnknownVersion => "unknown_version",
        }
    }
}

/// Why a settings file that is checked before use was not loaded or written.
#[derive(Debug)]
pub enum FileStoreError {
    NoBaseDirectory,
    ReparsePoint(&'static str),
    NotRegular(&'static str),
    Untrusted(String),
    Encode(ParseError),
    Io(&'static str, std::io::Error),
}

impl FileStoreError {
    pub fn describe(&self) -> String {
        match self {
            FileStoreError::NoBaseDirectory => "no_base_directory".into(),
            FileStoreError::ReparsePoint(what) => format!("reparse_point:{what}"),
            FileStoreError::NotRegular(what) => format!("not_regular:{what}"),
            FileStoreError::Untrusted(detail) => format!("untrusted:{detail}"),
            FileStoreError::Encode(e) => format!("encode:{}", e.as_str()),
            FileStoreError::Io(op, e) => format!("io:{op}:{e}"),
        }
    }
}

/// Whether Windows file attributes mark a reparse point.
pub fn is_reparse_attributes(attributes: u32) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Bounds on a document's shape and on its string lists.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub max_depth: usize,
    /// Most items of one array and members of one object.
    pub max_members: usize,
    pub max_list_items: usize,
    pub max_item_bytes: usize,
}

impl Bounds {
    fn holds(&self, value: &Value, depth: usize) -> bool {
        depth <= self.max_depth
            && match value {
                Value::Array(items) => {
                    items.len() <= self.max_members
                        && items.iter().all(|item| self.holds(item, depth + 1))
                }
                Value::Object(members) => {
                    members.len() <= self.max_members
                        && members.values().all(|member| self.holds(member, depth + 1))
                }
                _ => true,
            }
    }

    /// The members of a document within these bounds whose `version_key` holds `version`.
    pub fn open<'a>(
        self,
        document: &'a Value,
        version_key: &str,
        version: i64,
    ) -> Result<Fields<'a>, ParseError> {
        if !self.holds(document, 0) {
            return Err(ParseError::Malformed);
        }
        let Value::Object(members) = document else {
            return Err(ParseError::Malformed);
        };
        let found = integer(members.get(version_key).ok_or(ParseError::Malformed)?)?;
        if found != version {
            return Err(ParseError::UnknownVersion);
        }
        Ok(Fields {
            members,
            bounds: self,
        })
    }

    /// The strings of `items` without repeats; `None` when one is not a string or is too long,
    /// or there are too many.
    pub fn text_list(&self, items: &[Value]) -> Option<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for item in items {
            let Value::String(text) = item else {
                return None;
            };
            if text.len() > self.max_item_bytes || out.len() >= self.max_list_items {
                return None;
            }
            if !out.contains(text) {
                out.push(text.clone());
            }
        }
        Some(out)
    }

    /// A stored value as a setter's argument; a value a setter cannot take is `Null`.
    pub fn command_arg(&self, value: &Value) -> CommandArg {
        match value {
            Value::String(text) => CommandArg::Text(text.clone()),
            Value::Number(number) => number
                .to_string()
                .parse::<f64>()
                .map_or(CommandArg::Null, CommandArg::Number),
            Value::Array(items) => self
                .text_list(items)
                .map_or(CommandArg::Null, CommandArg::List),
            Value::Bool(flag) => CommandArg::Bool(*flag),
            _ => CommandArg::Null,
        }
    }
}

/// A change sent from elsewhere as a setter's argument, without document bounds: a list keeps
/// its text items and drops the rest.
pub fn change_arg(value: &Value) -> CommandArg {
    match value {
        Value::String(text) => CommandArg::Text(text.clone()),
        Value::Number(number) => number.as_f64().map_or(CommandArg::Null, CommandArg::Number),
        Value::Array(items) => CommandArg::List(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
        ),
        Value::Bool(flag) => CommandArg::Bool(*flag),
        _ => CommandArg::Null,
    }
}

pub fn integer(value: &Value) -> Result<i64, ParseError> {
    match value {
        Value::Number(number) => number
            .to_string()
            .parse::<i64>()
            .map_err(|_| ParseError::Malformed),
        _ => Err(ParseError::Malformed),
    }
}

/// The members of one settings document. A missing member and `null` both leave the default;
/// a member of the wrong type refuses the document.
#[derive(Clone, Copy)]
pub struct Fields<'a> {
    members: &'a Map<String, Value>,
    bounds: Bounds,
}

impl<'a> Fields<'a> {
    pub fn value(&self, name: &str) -> Option<&'a Value> {
        self.members.get(name).filter(|value| !value.is_null())
    }

    /// The members of an object nested in this document, read the same way.
    pub fn within<'b>(&self, members: &'b Map<String, Value>) -> Fields<'b> {
        Fields {
            members,
            bounds: self.bounds,
        }
    }

    pub fn flag(&self, name: &str, slot: &mut bool) -> Result<(), ParseError> {
        match self.value(name) {
            None => {}
            Some(Value::Bool(value)) => *slot = *value,
            Some(_) => return Err(ParseError::Malformed),
        }
        Ok(())
    }

    pub fn text(&self, name: &str) -> Result<Option<&'a str>, ParseError> {
        match self.value(name) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(ParseError::Malformed),
        }
    }

    /// The member's text read by `parse`; text it does not know refuses the document.
    pub fn choice<T>(
        &self,
        name: &str,
        slot: &mut T,
        parse: impl FnOnce(&str) -> Option<T>,
    ) -> Result<(), ParseError> {
        if let Some(text) = self.text(name)? {
            *slot = parse(text).ok_or(ParseError::Malformed)?;
        }
        Ok(())
    }

    pub fn number(&self, name: &str) -> Result<Option<f64>, ParseError> {
        match self.value(name) {
            None => Ok(None),
            Some(Value::Number(number)) => number
                .to_string()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(Some)
                .ok_or(ParseError::Malformed),
            Some(_) => Err(ParseError::Malformed),
        }
    }

    pub fn list(&self, name: &str) -> Result<Option<Vec<String>>, ParseError> {
        match self.value(name) {
            None => Ok(None),
            Some(Value::Array(items)) => self
                .bounds
                .text_list(items)
                .map(Some)
                .ok_or(ParseError::Malformed),
            Some(_) => Err(ParseError::Malformed),
        }
    }

    pub fn object(&self, name: &str) -> Result<Option<&'a Map<String, Value>>, ParseError> {
        match self.value(name) {
            None => Ok(None),
            Some(Value::Object(members)) => Ok(Some(members)),
            Some(_) => Err(ParseError::Malformed),
        }
    }
}

/// `ids` trimmed, without blanks, repeats or overlong items, up to `max_items`.
pub fn bounded_list(ids: &[String], max_items: usize, max_item_bytes: usize) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if !id.is_empty()
            && id.len() <= max_item_bytes
            && !kept.iter().any(|seen| seen == id)
            && kept.len() < max_items
        {
            kept.push(id.to_string());
        }
    }
    kept
}

/// A finite number argument, rounded into `low..=high`.
pub fn clamped_number(value: &CommandArg, low: f64, high: f64) -> Option<f64> {
    match value {
        CommandArg::Number(n) if n.is_finite() => Some(n.round().clamp(low, high)),
        _ => None,
    }
}

/// The stored list in lower case, or the default one when none is stored.
pub fn listed_or_default(stored: &Option<Vec<String>>, default: &[&str]) -> Vec<String> {
    match stored {
        Some(list) => list.iter().map(|id| id.to_ascii_lowercase()).collect(),
        None => default.iter().map(|id| (*id).to_string()).collect(),
    }
}

/// The list to store: trimmed, lower case, and `None` when it is the default one.
pub fn custom_list(ids: &[String], default: &[&str]) -> Option<Vec<String>> {
    let list: Vec<String> = ids
        .iter()
        .map(|id| id.trim().to_ascii_lowercase())
        .filter(|id| !id.is_empty())
        .collect();
    (list != default).then_some(list)
}

/// Sets one key of a bounded per-key setting and says whether it changed. A new key is not
/// added past `max_entries`, nor for the default value.
pub fn set_keyed<T: Copy + PartialEq>(
    map: &mut BTreeMap<String, T>,
    key: &str,
    value: T,
    default: T,
    max_entries: usize,
    max_key_bytes: usize,
) -> bool {
    if key.is_empty() || key.len() > max_key_bytes {
        return false;
    }
    if !map.contains_key(key) && (map.len() >= max_entries || value == default) {
        return false;
    }
    map.insert(key.to_string(), value) != Some(value)
}
