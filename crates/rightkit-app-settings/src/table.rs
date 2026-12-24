//! A host's settings as tables: each key with its limits and where it lives in the host's type.
//! The rules of reading a document, writing it without its defaults and accepting a command's
//! value are here; the keys, limits, defaults and types are the host's.
//!
//! [`Table`] is a whole document and reads strictly: a member of the wrong type or outside its
//! limits refuses the document. [`Entry`] is one setting a command or a group of the document
//! sets; a value it cannot take is ignored. Unknown members are ignored by both. A missing
//! default is never written unless the field is `always`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::fields::{
    bounded_list, clamped_number, custom_list, integer, per_mille, set_flag, set_stored_word,
    set_switch, set_word, stored_unless, Bounds, Fields, OrderedPair,
};
use crate::{CommandArg, ParseError};

/// Where a value lives in the host's type.
pub type Slot<S, T> = fn(&mut S) -> &mut T;

/// How one command value is taken and stored.
pub enum Rule<S> {
    Flag(Slot<S, bool>),
    /// A number rounded into `low..=high`.
    Count32 {
        slot: Slot<S, u32>,
        low: u32,
        high: u32,
    },
    Count64 {
        slot: Slot<S, u64>,
        low: u32,
        high: u32,
    },
    /// One of `allowed`, after trimming.
    Word {
        slot: Slot<S, &'static str>,
        allowed: &'static [&'static str],
    },
    /// Exactly one of `allowed`; `default` is stored as empty.
    StoredWord {
        slot: Slot<S, String>,
        allowed: &'static [&'static str],
        default: &'static str,
    },
    /// A list, cleaned as [`bounded_list`] does.
    List {
        slot: Slot<S, Vec<String>>,
        max_items: usize,
        max_item_bytes: usize,
    },
    /// The same where "none chosen" differs from "not set".
    ListIfSet {
        slot: Slot<S, Option<Vec<String>>>,
        max_items: usize,
        max_item_bytes: usize,
    },
    /// A list that is not stored when it is the default one ([`custom_list`]).
    CustomList {
        slot: Slot<S, Option<Vec<String>>>,
        default: &'static [&'static str],
    },
    /// Text whose rule is the host's own.
    Text {
        slot: Slot<S, String>,
        set: fn(&mut S, &str) -> bool,
    },
}

/// One setting a command sets by its key.
pub struct Entry<S> {
    pub key: &'static str,
    pub rule: Rule<S>,
}

impl<S> Entry<S> {
    pub const fn new(key: &'static str, rule: Rule<S>) -> Self {
        Self { key, rule }
    }

    fn set(&self, settings: &mut S, value: &CommandArg) -> bool {
        match &self.rule {
            Rule::Flag(slot) => set_flag(value, slot(settings)),
            Rule::Count32 { slot, low, high } => {
                clamped_number(value, f64::from(*low), f64::from(*high))
                    .map(|n| *slot(settings) = n as u32)
                    .is_some()
            }
            Rule::Count64 { slot, low, high } => {
                clamped_number(value, f64::from(*low), f64::from(*high))
                    .map(|n| *slot(settings) = n as u64)
                    .is_some()
            }
            Rule::Word { slot, allowed } => set_word(value, slot(settings), allowed),
            Rule::StoredWord {
                slot,
                allowed,
                default,
            } => set_stored_word(value, slot(settings), allowed, default),
            Rule::List {
                slot,
                max_items,
                max_item_bytes,
            } => match value {
                CommandArg::List(ids) => {
                    *slot(settings) = bounded_list(ids, *max_items, *max_item_bytes);
                    true
                }
                _ => false,
            },
            Rule::ListIfSet {
                slot,
                max_items,
                max_item_bytes,
            } => match value {
                CommandArg::List(ids) => {
                    *slot(settings) = Some(bounded_list(ids, *max_items, *max_item_bytes));
                    true
                }
                _ => false,
            },
            Rule::CustomList { slot, default } => match value {
                CommandArg::List(ids) => {
                    *slot(settings) = custom_list(ids, default);
                    true
                }
                _ => false,
            },
            Rule::Text { set, .. } => match value {
                CommandArg::Text(text) => set(settings, text),
                _ => false,
            },
        }
    }

    /// The value to write; `None` when it is the default.
    fn written(&self, settings: &mut S, defaults: &mut S) -> Option<Value> {
        match &self.rule {
            Rule::Flag(slot) => changed(*slot, settings, defaults, false).map(Value::from),
            Rule::Count32 { slot, .. } => {
                changed(*slot, settings, defaults, false).map(Value::from)
            }
            Rule::Count64 { slot, .. } => {
                changed(*slot, settings, defaults, false).map(Value::from)
            }
            Rule::Word { slot, .. } => changed(*slot, settings, defaults, false).map(Value::from),
            Rule::StoredWord { slot, .. } | Rule::Text { slot, .. } => {
                changed(*slot, settings, defaults, false).map(Value::from)
            }
            Rule::List { slot, .. } => changed(*slot, settings, defaults, false).map(Value::from),
            Rule::ListIfSet { slot, .. } | Rule::CustomList { slot, .. } => {
                changed(*slot, settings, defaults, false)
                    .flatten()
                    .map(Value::from)
            }
        }
    }
}

fn changed<S, T: Clone + PartialEq>(
    slot: Slot<S, T>,
    settings: &mut S,
    defaults: &mut S,
    always: bool,
) -> Option<T> {
    let value = slot(settings).clone();
    (always || value != *slot(defaults)).then_some(value)
}

/// Sets the entry named `key`; false for a key the table does not have or a value it refuses.
pub fn apply_entry<S>(table: &[Entry<S>], settings: &mut S, key: &str, value: &CommandArg) -> bool {
    table
        .iter()
        .find(|entry| entry.key == key)
        .is_some_and(|entry| entry.set(settings, value))
}

/// The entries that differ from `defaults`, as one object.
pub fn write_entries<S: Clone>(
    table: &[Entry<S>],
    settings: &S,
    defaults: &S,
) -> Map<String, Value> {
    let (mut settings, mut defaults) = (settings.clone(), defaults.clone());
    table
        .iter()
        .filter_map(|entry| {
            let value = entry.written(&mut settings, &mut defaults)?;
            Some((entry.key.to_string(), value))
        })
        .collect()
}

/// The host's members of a [`Shape::Keyed`] object, to be written.
type KeyedWrite<S> = fn(&mut S) -> Result<Vec<(String, Value)>, ParseError>;

/// The shape of one member of a settings document.
pub enum Shape<S> {
    Flag(Slot<S, bool>),
    /// A whole number in `low..=high`; a value set out of range is written clamped.
    Whole {
        slot: Slot<S, u32>,
        low: u32,
        high: u32,
    },
    /// Any text, written whenever there is one.
    Text(Slot<S, Option<String>>),
    /// The same, but empty text is not written.
    FilledText(Slot<S, Option<String>>),
    /// Any text where empty means none.
    FreeText(Slot<S, String>),
    /// A list without repeats within the document's bounds.
    List(Slot<S, Vec<String>>),
    ListIfSet(Slot<S, Option<Vec<String>>>),
    /// One of `allowed`; `default` is stored as empty.
    StoredWord {
        slot: Slot<S, String>,
        allowed: &'static [&'static str],
        default: &'static str,
    },
    /// One of `allowed`, stored as written; neither empty nor `omitted` is written.
    ListedWord {
        slot: Slot<S, String>,
        allowed: &'static [&'static str],
        omitted: &'static str,
    },
    /// One of `allowed`, or no answer yet.
    Answer {
        slot: Slot<S, Option<String>>,
        allowed: &'static [&'static str],
    },
    /// Text the host reads and writes itself; see [`crate::enum_shape`].
    Choice {
        read: fn(&mut S, &str) -> bool,
        write: fn(&mut S) -> Option<String>,
    },
    /// A number kept in thousandths within `low..=high`; one outside is clamped.
    Scaled {
        slot: Slot<S, u16>,
        low: u16,
        high: u16,
    },
    /// Two thresholds in thousandths that constrain each other. The field's key names the lower
    /// one, `other` the higher one.
    Pair {
        other: &'static str,
        rules: OrderedPair,
        low: Slot<S, u16>,
        high: Slot<S, u16>,
    },
    /// An object of at most `max_entries` host-read values under keys of the user's.
    Keyed {
        max_entries: usize,
        max_key_bytes: usize,
        read: fn(&mut S, &str, &Value, Fields<'_>) -> Result<(), ParseError>,
        write: KeyedWrite<S>,
    },
    /// An object of switches; only booleans of the table are taken.
    Switches {
        slot: Slot<S, BTreeMap<String, bool>>,
        table: &'static [(&'static str, bool)],
    },
    /// An object of [`Entry`] settings.
    Group {
        read: fn(&mut S, &str, &CommandArg),
        write: fn(&mut S) -> Map<String, Value>,
    },
}

/// A choice between the values of a `Copy` type with `parse(&str) -> Option<Self>` and `as_str`.
#[macro_export]
macro_rules! enum_shape {
    ($($slot:ident).+, $type:ty) => {
        $crate::table::Shape::Choice {
            read: |settings, text| {
                <$type>::parse(text)
                    .map(|value| settings.$($slot).+ = value)
                    .is_some()
            },
            write: |settings| Some(settings.$($slot).+.as_str().to_string()),
        }
    };
}

/// One member of a settings document.
pub struct Field<S> {
    pub key: &'static str,
    /// Written even when it holds the default.
    pub always: bool,
    pub shape: Shape<S>,
}

impl<S> Field<S> {
    pub const fn new(key: &'static str, shape: Shape<S>) -> Self {
        Self {
            key,
            always: false,
            shape,
        }
    }

    pub const fn always(key: &'static str, shape: Shape<S>) -> Self {
        Self {
            key,
            always: true,
            shape,
        }
    }

    fn read(&self, members: Fields<'_>, settings: &mut S) -> Result<(), ParseError> {
        let key = self.key;
        match &self.shape {
            Shape::Flag(slot) => members.flag(key, slot(settings))?,
            Shape::Whole { slot, low, high } => {
                if let Some(value) = members.value(key) {
                    *slot(settings) = whole_in(value, i64::from(*low), i64::from(*high))? as u32;
                }
            }
            Shape::Text(slot) | Shape::FilledText(slot) => {
                if let Some(text) = members.text(key)? {
                    *slot(settings) = Some(text.to_string());
                }
            }
            Shape::FreeText(slot) => {
                if let Some(text) = members.text(key)? {
                    *slot(settings) = text.to_string();
                }
            }
            Shape::List(slot) => {
                if let Some(items) = members.list(key)? {
                    *slot(settings) = items;
                }
            }
            Shape::ListIfSet(slot) => {
                if let Some(items) = members.list(key)? {
                    *slot(settings) = Some(items);
                }
            }
            Shape::StoredWord {
                slot,
                allowed,
                default,
            } => members.choice(key, slot(settings), |text| {
                allowed
                    .contains(&text)
                    .then(|| stored_unless(text, default))
            })?,
            Shape::ListedWord { slot, allowed, .. } => {
                members.choice(key, slot(settings), |text| {
                    allowed.contains(&text).then(|| text.to_string())
                })?
            }
            Shape::Answer { slot, allowed } => members.choice(key, slot(settings), |text| {
                allowed.contains(&text).then(|| Some(text.to_string()))
            })?,
            Shape::Choice { read, .. } => {
                if let Some(text) = members.text(key)? {
                    if !read(settings, text) {
                        return Err(ParseError::Malformed);
                    }
                }
            }
            Shape::Scaled { slot, low, high } => {
                if let Some(number) = members.number(key)? {
                    *slot(settings) = per_mille(number, *low, *high);
                }
            }
            Shape::Pair {
                other,
                rules,
                low,
                high,
            } => {
                let first = members
                    .number(key)?
                    .map_or(*low(settings), |n| per_mille(n, 0, rules.max));
                let second = members
                    .number(other)?
                    .map_or(*high(settings), |n| per_mille(n, 0, rules.max));
                let (first, second) = rules.normalized(first, second);
                *low(settings) = first;
                *high(settings) = second;
            }
            Shape::Keyed {
                max_entries,
                max_key_bytes,
                read,
                ..
            } => {
                if let Some(entries) = members.object(key)? {
                    if entries.len() > *max_entries {
                        return Err(ParseError::Malformed);
                    }
                    for (name, value) in entries {
                        if name.is_empty() || name.len() > *max_key_bytes {
                            return Err(ParseError::Malformed);
                        }
                        read(settings, name, value, members)?;
                    }
                }
            }
            Shape::Switches { slot, table } => {
                if let Some(entries) = members.object(key)? {
                    for (name, value) in entries {
                        if let Value::Bool(on) = value {
                            set_switch(slot(settings), table, name, *on);
                        }
                    }
                }
            }
            Shape::Group { read, .. } => {
                if let Some(entries) = members.object(key)? {
                    for (name, value) in entries {
                        read(settings, name, &members.command_arg(value));
                    }
                }
            }
        }
        Ok(())
    }

    fn write(
        &self,
        settings: &mut S,
        defaults: &mut S,
        document: &mut Map<String, Value>,
    ) -> Result<(), ParseError> {
        let always = self.always;
        let value = match &self.shape {
            Shape::Flag(slot) => changed(*slot, settings, defaults, always).map(Value::from),
            Shape::Whole { slot, low, high } => changed(*slot, settings, defaults, always)
                .map(|n| Value::from(n.clamp(*low, *high))),
            Shape::Text(slot) => changed(*slot, settings, defaults, always)
                .flatten()
                .map(Value::from),
            Shape::FilledText(slot) => changed(*slot, settings, defaults, always)
                .flatten()
                .filter(|text| !text.is_empty())
                .map(Value::from),
            Shape::FreeText(slot) | Shape::StoredWord { slot, .. } => {
                changed(*slot, settings, defaults, always).map(Value::from)
            }
            Shape::ListedWord { slot, omitted, .. } => changed(*slot, settings, defaults, always)
                .filter(|text| !text.is_empty() && text != omitted)
                .map(Value::from),
            Shape::Answer { slot, .. } => changed(*slot, settings, defaults, always)
                .flatten()
                .map(Value::from),
            Shape::List(slot) => changed(*slot, settings, defaults, always).map(Value::from),
            Shape::ListIfSet(slot) => changed(*slot, settings, defaults, always)
                .flatten()
                .map(Value::from),
            Shape::Choice { write, .. } => {
                let value = write(settings);
                if always || value != write(defaults) {
                    value.map(Value::from)
                } else {
                    None
                }
            }
            Shape::Scaled { slot, low, high } => changed(*slot, settings, defaults, always)
                .map(|n| Value::from(f64::from(n.clamp(*low, *high)) / 1000.0)),
            Shape::Pair {
                other,
                rules,
                low,
                high,
            } => {
                let (first, second) = rules.normalized(*low(settings), *high(settings));
                for (key, value, default) in [
                    (self.key, first, *low(defaults)),
                    (*other, second, *high(defaults)),
                ] {
                    if always || value != default {
                        document.insert(key.into(), Value::from(f64::from(value) / 1000.0));
                    }
                }
                None
            }
            Shape::Keyed {
                max_entries, write, ..
            } => {
                let entries = write(settings)?;
                if entries.len() > *max_entries {
                    return Err(ParseError::Oversized);
                }
                (always || !entries.is_empty())
                    .then(|| Value::Object(entries.into_iter().collect()))
            }
            Shape::Switches { slot, .. } => {
                let stored = slot(settings);
                (always || !stored.is_empty()).then(|| {
                    Value::Object(
                        stored
                            .iter()
                            .map(|(name, on)| (name.clone(), Value::from(*on)))
                            .collect(),
                    )
                })
            }
            Shape::Group { write, .. } => {
                let members = write(settings);
                (always || !members.is_empty()).then_some(Value::Object(members))
            }
        };
        if let Some(value) = value {
            document.insert(self.key.into(), value);
        }
        Ok(())
    }
}

/// A whole number in `low..=high`, else the document is refused.
pub fn whole_in(value: &Value, low: i64, high: i64) -> Result<i64, ParseError> {
    let number = integer(value)?;
    if (low..=high).contains(&number) {
        Ok(number)
    } else {
        Err(ParseError::Malformed)
    }
}

/// Reads an object nested in a document with its own fields. `around` is the enclosing level.
pub fn read_object<S>(
    fields: &[Field<S>],
    around: Fields<'_>,
    value: &Value,
    settings: &mut S,
) -> Result<(), ParseError> {
    let Value::Object(members) = value else {
        return Err(ParseError::Malformed);
    };
    let members = around.within(members);
    fields
        .iter()
        .try_for_each(|field| field.read(members, settings))
}

/// The members of one object, by its fields.
pub fn write_object<S: Clone>(
    fields: &[Field<S>],
    settings: &S,
    defaults: &S,
) -> Result<Map<String, Value>, ParseError> {
    let (mut settings, mut defaults) = (settings.clone(), defaults.clone());
    let mut members = Map::new();
    for field in fields {
        field.write(&mut settings, &mut defaults, &mut members)?;
    }
    Ok(members)
}

/// One host's settings document. The written document has a byte order mark, sorted keys, two
/// space indents and a final newline; `max_bytes` counts all of it.
pub struct Table<S: 'static> {
    pub version_key: &'static str,
    pub version: i64,
    pub bounds: Bounds,
    pub max_bytes: usize,
    /// What a member that is absent holds, and what is left out when written.
    pub defaults: fn() -> S,
    pub fields: &'static [Field<S>],
}

impl<S: Clone> Table<S> {
    pub fn decode(&self, document: &Value) -> Result<S, ParseError> {
        let members = self.bounds.open(document, self.version_key, self.version)?;
        let mut settings = (self.defaults)();
        for field in self.fields {
            field.read(members, &mut settings)?;
        }
        Ok(settings)
    }

    pub fn encode(&self, settings: &S) -> Result<Value, ParseError> {
        const BOM_AND_NEWLINE: usize = 3 + 1;
        let mut members = write_object(self.fields, settings, &(self.defaults)())?;
        members.insert(self.version_key.into(), Value::from(self.version));
        let document = Value::Object(members);
        let length = serde_json::to_vec_pretty(&document).map_or(usize::MAX / 2, |b| b.len());
        if BOM_AND_NEWLINE + length > self.max_bytes {
            return Err(ParseError::Oversized);
        }
        Ok(document)
    }
}
