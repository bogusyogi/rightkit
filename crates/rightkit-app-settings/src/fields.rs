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
    /// A stored value as a setter's argument, within the document's bounds.
    pub fn command_arg(&self, value: &Value) -> CommandArg {
        self.bounds.command_arg(value)
    }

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

// ------------------------------------------------------------------ setters
//
// Each takes the value a command carries and says whether it was accepted. A refused value leaves
// the slot as it was.

/// `text`, or empty when it is the default: what a setting stores when the default is left out.
pub fn stored_unless(text: &str, default: &str) -> String {
    if text == default {
        String::new()
    } else {
        text.to_string()
    }
}

pub fn set_flag(value: &CommandArg, slot: &mut bool) -> bool {
    match value {
        CommandArg::Bool(on) => {
            *slot = *on;
            true
        }
        _ => false,
    }
}

/// Text of at most `max_bytes`, trimmed; blank text or `null` clears it.
pub fn set_optional_text(value: &CommandArg, slot: &mut Option<String>, max_bytes: usize) -> bool {
    match value {
        CommandArg::Text(text) if text.len() <= max_bytes => {
            let trimmed = text.trim();
            *slot = (!trimmed.is_empty()).then(|| trimmed.to_string());
            true
        }
        CommandArg::Null => {
            *slot = None;
            true
        }
        _ => false,
    }
}

/// One of `allowed`, after trimming.
pub fn set_word(value: &CommandArg, slot: &mut &'static str, allowed: &[&'static str]) -> bool {
    let CommandArg::Text(text) = value else {
        return false;
    };
    match allowed.iter().find(|word| **word == text.trim()) {
        Some(word) => {
            *slot = word;
            true
        }
        None => false,
    }
}

/// Exactly one of `allowed`; the default is stored as empty.
pub fn set_stored_word(
    value: &CommandArg,
    slot: &mut String,
    allowed: &[&str],
    default: &str,
) -> bool {
    match value {
        CommandArg::Text(text) if allowed.contains(&text.as_str()) => {
            *slot = stored_unless(text, default);
            true
        }
        _ => false,
    }
}

/// Exactly one of `allowed`, stored as written.
pub fn set_listed_word(value: &CommandArg, slot: &mut String, allowed: &[&str]) -> bool {
    match value {
        CommandArg::Text(text) if allowed.contains(&text.as_str()) => {
            slot.clone_from(text);
            true
        }
        _ => false,
    }
}

/// An answer that may be taken back: one of `allowed` stores it; empty text or `null` clears it.
pub fn set_answer(value: &CommandArg, slot: &mut Option<String>, allowed: &[&str]) -> bool {
    match value {
        CommandArg::Text(text) if allowed.contains(&text.as_str()) => {
            *slot = Some(text.clone());
            true
        }
        CommandArg::Text(text) if text.is_empty() => {
            *slot = None;
            true
        }
        CommandArg::Null => {
            *slot = None;
            true
        }
        _ => false,
    }
}

/// Text `parse` knows.
pub fn set_parsed<T>(
    value: &CommandArg,
    slot: &mut T,
    parse: impl FnOnce(&str) -> Option<T>,
) -> bool {
    let CommandArg::Text(text) = value else {
        return false;
    };
    match parse(text) {
        Some(parsed) => {
            *slot = parsed;
            true
        }
        None => false,
    }
}

/// The members of `known` that the list names, in the order of `known`.
pub fn set_known<'a>(
    value: &CommandArg,
    slot: &mut Vec<String>,
    known: impl IntoIterator<Item = &'a str>,
) -> bool {
    let CommandArg::List(ids) = value else {
        return false;
    };
    *slot = known
        .into_iter()
        .filter(|name| ids.iter().any(|id| id == name))
        .map(str::to_string)
        .collect();
    true
}

/// The members of `offered` that the list names, kept as a choice even when it names none.
pub fn set_chosen<'a>(
    value: &CommandArg,
    slot: &mut Option<Vec<String>>,
    offered: impl IntoIterator<Item = &'a str>,
) -> bool {
    let mut chosen = Vec::new();
    let accepted = set_known(value, &mut chosen, offered);
    if accepted {
        *slot = Some(chosen);
    }
    accepted
}

/// How a surface shows itself: always, only under the pointer, or not at all.
pub const VISIBILITY_WORDS: [&str; 3] = ["alwaysShow", "onHover", "hidden"];

pub fn visibility_word(visible: bool, folds: bool) -> &'static str {
    let [always, on_hover, hidden] = VISIBILITY_WORDS;
    if !visible {
        hidden
    } else if folds {
        on_hover
    } else {
        always
    }
}

/// One of [`VISIBILITY_WORDS`]. Hiding keeps whether the surface folded.
pub fn set_visibility(value: &CommandArg, visible: &mut bool, folds: &mut bool) -> bool {
    let CommandArg::Text(text) = value else {
        return false;
    };
    let [always, on_hover, hidden] = VISIBILITY_WORDS;
    match text.as_str() {
        word if word == always => (*visible, *folds) = (true, false),
        word if word == on_hover => (*visible, *folds) = (true, true),
        word if word == hidden => *visible = false,
        _ => return false,
    }
    true
}

/// A choice for all, which drops every per-key choice.
pub fn set_for_all<K, T>(
    value: &CommandArg,
    parse: impl FnOnce(&str) -> Option<T>,
    all: &mut T,
    per_key: &mut BTreeMap<K, T>,
) -> bool {
    let accepted = set_parsed(value, all, parse);
    if accepted {
        per_key.clear();
    }
    accepted
}

/// Text `valid` accepts, kept as empty when it is the default.
pub fn set_valid_unless_default(
    value: &CommandArg,
    slot: &mut String,
    valid: impl FnOnce(&str) -> bool,
    default: &str,
) -> bool {
    match value {
        CommandArg::Text(text) if valid(text) => {
            *slot = stored_unless(text, default);
            true
        }
        _ => false,
    }
}

/// `unset_word` clears the choice; other text is taken when `valid` accepts it.
pub fn set_unless_word(
    value: &CommandArg,
    slot: &mut Option<String>,
    unset_word: &str,
    valid: impl FnOnce(&str) -> bool,
) -> bool {
    match value {
        CommandArg::Text(text) if text == unset_word => {
            *slot = None;
            true
        }
        CommandArg::Text(text) if valid(text) => {
            *slot = Some(text.clone());
            true
        }
        _ => false,
    }
}

/// Any finite number, handed to `store` as it is.
pub fn set_finite(value: &CommandArg, store: impl FnOnce(f64)) -> bool {
    match value {
        CommandArg::Number(n) if n.is_finite() => {
            store(*n);
            true
        }
        _ => false,
    }
}

// ------------------------------------------------------------------ switches

/// A switch table holds each switch's name and default; only a difference is stored. A name that
/// is not in the table reads as on.
pub fn switch_value(stored: &BTreeMap<String, bool>, table: &[(&str, bool)], key: &str) -> bool {
    stored.get(key).copied().unwrap_or_else(|| {
        table
            .iter()
            .find(|(name, _)| *name == key)
            .is_none_or(|(_, default)| *default)
    })
}

/// False when `key` is not a switch of the table.
pub fn set_switch(
    stored: &mut BTreeMap<String, bool>,
    table: &[(&str, bool)],
    key: &str,
    on: bool,
) -> bool {
    let Some((name, default)) = table.iter().find(|(name, _)| *name == key) else {
        return false;
    };
    if on == *default {
        stored.remove(*name);
    } else {
        stored.insert((*name).to_string(), on);
    }
    true
}

// ------------------------------------------------------------------ scaled values

/// `value` in thousandths, rounded into `low..=high`.
pub fn per_mille(value: f64, low: u16, high: u16) -> u16 {
    (value * 1000.0)
        .round()
        .clamp(f64::from(low), f64::from(high)) as u16
}

/// Two thresholds on one scale that must stay `gap` apart, the lower one at least `gap`.
#[derive(Clone, Copy, Debug)]
pub struct OrderedPair {
    pub gap: u16,
    pub max: u16,
}

impl OrderedPair {
    /// Both values made valid; the higher one wins.
    pub fn normalized(self, low: u16, high: u16) -> (u16, u16) {
        let high = high.clamp(2 * self.gap, self.max);
        (low.clamp(self.gap, high - self.gap), high)
    }

    /// The lower value set to `wanted`, kept below `high`.
    pub fn low_below(self, wanted: u16, high: u16) -> u16 {
        let highest = high.saturating_sub(self.gap);
        wanted.clamp(self.gap, highest.max(self.gap))
    }

    /// The higher value set to `wanted`, kept above `low`.
    pub fn high_above(self, wanted: u16, low: u16) -> u16 {
        wanted.clamp((low + self.gap).min(self.max), self.max)
    }
}
