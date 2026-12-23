//! Reading JSON so that nothing is dropped by accident. A `Walk` is an object whose keys are marked as they are read;
//! `leftover` then names every key with data that no parser step consumed, and those names go into the report as
//! `unmapped`. A key read with the wrong type is not marked, so it is reported too.

use serde_json::{Map, Value};
use zeroize::Zeroize;

use crate::error::{Error, Result};
use crate::model::Limits;

/// A parsed JSON tree whose strings are overwritten when it drops.
pub(crate) struct Scrubbed(pub Value);

impl Drop for Scrubbed {
    fn drop(&mut self) {
        scrub(&mut self.0);
    }
}

fn scrub(value: &mut Value) {
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(scrub),
        Value::Object(map) => map.iter_mut().for_each(|(_, v)| scrub(v)),
        _ => {}
    }
}

/// Parse bounded JSON. The error names the line and column, never the content.
pub(crate) fn parse_json(bytes: &[u8], limits: &Limits) -> Result<Scrubbed> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    match serde_json::from_slice::<Value>(bytes) {
        Ok(value) => Ok(Scrubbed(value)),
        Err(e) => Err(Error::format(
            format!("line {} column {}", e.line(), e.column()),
            match e.classify() {
                serde_json::error::Category::Io => "could not read the input",
                serde_json::error::Category::Syntax => "not valid JSON",
                serde_json::error::Category::Data => "JSON data is not valid",
                serde_json::error::Category::Eof => "JSON ended early",
            },
        )),
    }
}

pub(crate) fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// A scalar as text: strings as they are, numbers and booleans in their JSON form.
pub(crate) fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub(crate) struct Walk<'a> {
    map: &'a Map<String, Value>,
    seen: Vec<String>,
}

impl<'a> Walk<'a> {
    pub fn new(value: &'a Value) -> Option<Walk<'a>> {
        value.as_object().map(|map| Walk {
            map,
            seen: Vec::new(),
        })
    }

    fn mark(&mut self, key: &str) {
        self.seen.push(key.to_string());
    }

    pub fn has_data(&self, key: &str) -> bool {
        self.map.get(key).is_some_and(|v| !is_empty_value(v))
    }

    /// The raw value; marks the key as consumed. Use it only when the caller handles every shape the value can have.
    pub fn raw(&mut self, key: &str) -> Option<&'a Value> {
        self.mark(key);
        self.map.get(key)
    }

    /// A string value. Null and absent give `None`; any other type is left unmarked so `leftover` reports it.
    pub fn text(&mut self, key: &str) -> Option<&'a str> {
        match self.map.get(key) {
            Some(Value::String(s)) => {
                self.mark(key);
                Some(s.as_str())
            }
            Some(Value::Null) => {
                self.mark(key);
                None
            }
            _ => None,
        }
    }

    /// A string, number or boolean as text.
    pub fn scalar(&mut self, key: &str) -> Option<String> {
        match self.map.get(key) {
            Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => {
                self.mark(key);
                scalar_text(v)
            }
            Some(Value::Null) => {
                self.mark(key);
                None
            }
            _ => None,
        }
    }

    pub fn obj(&mut self, key: &str) -> Option<&'a Value> {
        match self.map.get(key) {
            Some(v @ Value::Object(_)) => {
                self.mark(key);
                Some(v)
            }
            Some(Value::Null) => {
                self.mark(key);
                None
            }
            _ => None,
        }
    }

    pub fn arr(&mut self, key: &str) -> Option<&'a Vec<Value>> {
        match self.map.get(key) {
            Some(Value::Array(a)) => {
                self.mark(key);
                Some(a)
            }
            Some(Value::Null) => {
                self.mark(key);
                None
            }
            _ => None,
        }
    }

    /// Every key of the object, in order. Does not mark them.
    pub fn keys(&self) -> Vec<String> {
        self.map.keys().cloned().collect()
    }

    /// Mark keys as consumed without reading them (structural keys that carry no data of their own).
    pub fn skip(&mut self, keys: &[&str]) {
        for key in keys {
            self.mark(key);
        }
    }

    /// Names, with `prefix`, of every key that holds data and was not consumed.
    pub fn leftover(&self, prefix: &str) -> Vec<String> {
        self.map
            .iter()
            .filter(|(key, value)| !self.seen.iter().any(|s| s == *key) && !is_empty_value(value))
            .map(|(key, _)| format!("{prefix}{key}"))
            .collect()
    }
}

/// The reader keeps only the last of several entries with one name, so the others would be left
/// out of the import without a word.
pub(crate) fn refuse_same_names<R>(archive: &zip::ZipArchive<R>) -> Result<()>
where
    R: std::io::Read + std::io::Seek,
{
    if archive.has_duplicate_names() {
        return Err(Error::format(
            "archive",
            "two entries have the same name; export it again",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn zip_with_two_entries_of_one_name(name: &str) -> Vec<u8> {
    use std::io::Write;
    let other = "#".repeat(name.len());
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for entry in [name, other.as_str()] {
        writer
            .start_file(entry, zip::write::SimpleFileOptions::default())
            .unwrap_or_default();
        writer.write_all(b"{}").unwrap_or_default();
    }
    let mut bytes = writer
        .finish()
        .map(std::io::Cursor::into_inner)
        .unwrap_or_default();
    // The writer refuses a second equal name, so the name is changed in the finished file.
    for at in 0..bytes.len().saturating_sub(name.len()) {
        if bytes[at..].starts_with(other.as_bytes()) {
            bytes[at..at + name.len()].copy_from_slice(name.as_bytes());
        }
    }
    bytes
}
