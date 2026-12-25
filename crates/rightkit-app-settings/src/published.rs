//! Readers for a state document a UI process publishes (`notch-state.json`-style: a flat JSON
//! object only that process writes) and for the frontend-owned envelope documents beside it
//! (`hub-<name>.json`). The app names the file and the document namespace; nothing here knows a
//! product.
//!
//! Published state is read as a flat file with no `.bak`, a byte order mark tolerated and at most
//! [`PUBLISHED_MAX_BYTES`] bytes. A missing, damaged, oversized or non-object file reads as `None`
//! (callers use their default); the strict readers tell a missing file from a damaged one and never
//! replace or move a damaged file.

use crate::{
    read_with_options, Document, DocumentState, FileFormat, OnCorrupt, ReadOptions, Schema, Store,
    StoreOptions,
};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The largest published state file read: 16 MiB.
pub const PUBLISHED_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The whole object in the published state file at `path`, or `None` when the file is missing,
/// damaged, oversized or not an object.
pub fn read_published_state(path: &Path) -> Option<Value> {
    let options = ReadOptions::new(FileFormat::Flat)
        .sidecars(false)
        .max_bytes(PUBLISHED_MAX_BYTES)
        .utf8_bom(true);
    read_with_options::<Value>(path, &json!({}), options)
        .ok()
        .filter(Value::is_object)
}

/// [`read_published_state`] when the object's `product` field equals `product`.
pub fn read_published_state_of(path: &Path, product: &str) -> Option<Value> {
    read_published_state(path).filter(|state| state["product"] == product)
}

/// The published state file for readers that must tell a missing file from a damaged one:
/// `Ok(None)` when it does not exist, `Err` when it exists but is damaged, oversized or
/// unreadable, otherwise the whole object. Opened read-only: it creates and writes nothing.
pub fn read_published_state_strict(path: &Path, namespace: &str) -> Result<Option<Value>, String> {
    Ok(open_published_state(path, namespace)?.map(|store| store.get()))
}

/// The read-only view [`read_published_state_strict`] reads through, for a caller that looks at the
/// file more than once: `get()` re-reads only when the file's stamp changed. `Ok(None)` when the
/// file does not exist. `namespace` is the store's schema namespace (version 1).
pub fn open_published_state(path: &Path, namespace: &str) -> Result<Option<Store<Value>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    Store::<Value>::open_read_only(path, published_options(namespace))
        .map(Some)
        .map_err(|error| error.to_string())
}

fn published_options(namespace: &str) -> StoreOptions {
    StoreOptions::new(Schema::new(namespace, 1))
        .format(FileFormat::Flat)
        .defaults_provider(|| json!({}))
        .on_corrupt(OnCorrupt::Refuse)
        .sidecars(false)
        .max_bytes(PUBLISHED_MAX_BYTES)
        .utf8_bom(true)
}

/// A loop's poll of a published state file: did anything change since the last call? Call it on a
/// timer from one `static`.
pub struct FileChanges {
    view: Mutex<Option<Store<Value>>>,
    present: AtomicBool,
}

impl FileChanges {
    pub const fn new() -> Self {
        FileChanges {
            view: Mutex::new(None),
            present: AtomicBool::new(false),
        }
    }

    /// True when the file appeared, went away or changed keys; `report` is told the keys. The
    /// first call only opens the view, also of a file that does not exist yet, and answers whether
    /// it could.
    pub fn changed(&self, path: &Path, namespace: &str, report: impl FnOnce(&[String])) -> bool {
        let present = path.exists();
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if view.is_none() {
            *view = Store::open_read_only(path, published_options(namespace)).ok();
            self.present.store(present, Ordering::Relaxed);
            return view.is_some();
        }
        let toggled = self.present.swap(present, Ordering::Relaxed) != present;
        view.as_ref().is_some_and(|store| {
            let polled = store.poll_external().ok();
            if let Some(change) = polled.as_ref().filter(|change| !change.keys.is_empty()) {
                report(&change.keys);
            }
            toggled || polled.is_some_and(|change| !change.keys.is_empty())
        })
    }
}

impl Default for FileChanges {
    fn default() -> Self {
        FileChanges::new()
    }
}

/// Whether the published state at `path` says the switch `key` is off. A state that cannot be read
/// switches nothing off.
pub fn switched_off(path: &Path, key: &str) -> bool {
    read_published_state(path).is_some_and(|state| state["settings"][key] == false)
}

/// A rule that is on unless `object[key]` is published as false.
pub fn on_unless_off(object: &Value, key: &str) -> bool {
    object[key].as_bool() != Some(false)
}

/// The documents a frontend may keep beside the published state: only the named ones, each in
/// `<kind>-<name>.json` under the namespace `<namespace>-<name>`.
#[derive(Clone, Copy, Debug)]
pub struct FrontendDocuments<'a> {
    pub kind: &'a str,
    pub namespace: &'a str,
    pub names: &'a [&'a str],
}

impl FrontendDocuments<'_> {
    fn path(&self, directory: &Path, name: &str) -> Result<std::path::PathBuf, String> {
        if !self.names.contains(&name) {
            return Err(format!("unknown {} document {name}", self.kind));
        }
        Ok(directory.join(format!("{}-{name}.json", self.kind)))
    }

    /// [`load_frontend_document`] of a named document.
    pub fn load(&self, directory: &Path, name: &str) -> Result<Value, String> {
        load_frontend_document(
            &self.path(directory, name)?,
            &format!("{}-{name}", self.namespace),
        )
    }

    /// [`patch_frontend_document`] of a named document.
    pub fn patch(&self, directory: &Path, name: &str, patch: &Value) -> Result<Value, String> {
        patch_frontend_document(
            &self.path(directory, name)?,
            &format!("{}-{name}", self.namespace),
            patch,
        )
    }

    /// What a named document holds under `keys`, or `None` when it cannot be read or holds nothing
    /// there.
    pub fn value(&self, directory: &Path, name: &str, keys: &[&str]) -> Option<Value> {
        let snapshot = self.load(directory, name).ok()?;
        let found = keys
            .iter()
            .fold(&snapshot["values"], |value, key| &value[*key]);
        (!found.is_null()).then(|| found.clone())
    }
}

/// A frontend-owned envelope document at `path` under `namespace`.
pub fn open_frontend_document(path: &Path, namespace: &str) -> Result<Document, String> {
    Document::open_path(path, namespace).map_err(|error| error.to_string())
}

/// A document's state as `{"values": <object>, "revision": <n>}`; a document not yet written is
/// `{"values": {}, "revision": 0}`.
pub fn document_snapshot(state: Option<DocumentState>) -> Value {
    match state {
        Some(state) => json!({"values": state.value, "revision": state.revision}),
        None => json!({"values": {}, "revision": 0}),
    }
}

/// The document at `path` as `{values, revision}`.
pub fn load_frontend_document(path: &Path, namespace: &str) -> Result<Value, String> {
    let document = open_frontend_document(path, namespace)?;
    let state = document.get().map_err(|error| error.to_string())?;
    Ok(document_snapshot(state))
}

/// Merge `patch` (top-level keys; `null` removes one) into the document at `path`, stored under
/// version 1, and return the result as `{values, revision}`.
pub fn patch_frontend_document(
    path: &Path,
    namespace: &str,
    patch: &Value,
) -> Result<Value, String> {
    let document = open_frontend_document(path, namespace)?;
    document
        .patch(1, patch, None)
        .map(|state| document_snapshot(Some(state)))
        .map_err(|error| error.to_string())
}

/// Whether changing a setting from `current` to `wanted` needs its owner's yes. `order` lists the
/// setting's values from the strictest: moving to the first, or to one no later than the current
/// one, is safe. A list is safe only when it keeps everything it held. No change is safe.
pub fn needs_confirmation(wanted: &Value, current: &Value, order: &[Value]) -> bool {
    if wanted == current {
        return false;
    }
    let place = |value: &Value| order.iter().position(|step| step == value);
    let safe = match (wanted.as_array(), current.as_array()) {
        (Some(next), Some(held)) => held.iter().all(|item| next.contains(item)),
        _ => place(wanted)
            .is_some_and(|next| next == 0 || place(current).is_some_and(|held| next <= held)),
    };
    !safe
}

/// The writing side of a published state file: it writes only what changed, and holds back a
/// change to the live section alone while nobody is looking.
#[derive(Debug)]
pub struct StatePublisher {
    live_marker: &'static str,
    hidden_pace: Duration,
    last: Option<Published>,
}

#[derive(Debug)]
struct Published {
    json: String,
    settled: String,
    at: Instant,
}

impl StatePublisher {
    /// `live_marker` starts the last part of the state, which changes on its own; while unseen,
    /// a change to that part alone is written at most every `hidden_pace`.
    pub const fn new(live_marker: &'static str, hidden_pace: Duration) -> Self {
        Self {
            live_marker,
            hidden_pace,
            last: None,
        }
    }

    fn settled<'a>(&self, json: &'a str) -> &'a str {
        json.rfind(self.live_marker).map_or(json, |at| &json[..at])
    }

    fn due(&self, json: &str, visible: impl FnOnce() -> bool) -> bool {
        let Some(was) = &self.last else {
            return true;
        };
        if json == was.json {
            return false;
        }
        !(self.settled(json) == was.settled && was.at.elapsed() < self.hidden_pace && !visible())
    }

    /// Writes `json` to `path` when it is due, or always with `force`. Returns whether it was
    /// written.
    pub fn publish(
        &mut self,
        path: &Path,
        json: String,
        force: bool,
        visible: impl FnOnce() -> bool,
    ) -> rightkit_fs::Result<bool> {
        if !force && !self.due(&json, visible) {
            return Ok(false);
        }
        let options = rightkit_fs::AtomicOptions {
            private: false,
            create_parents: false,
            durable: false,
        };
        rightkit_fs::atomic_write_with(path, options, |file| {
            std::io::Write::write_all(file, json.as_bytes())
        })?;
        self.last = Some(Published {
            settled: self.settled(&json).to_string(),
            json,
            at: Instant::now(),
        });
        Ok(true)
    }
}

/// Appends `text` as a JSON string. A control character other than newline, return and tab is
/// written as `\u00xx`.
pub fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Appends a JSON string, or `null`.
pub fn push_json_optional(out: &mut String, value: Option<&str>) {
    match value {
        Some(text) => push_json_string(out, text),
        None => out.push_str("null"),
    }
}

/// Appends a JSON array of strings.
pub fn push_json_strings<S: AsRef<str>>(out: &mut String, items: impl IntoIterator<Item = S>) {
    out.push('[');
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_json_string(out, item.as_ref());
    }
    out.push(']');
}

/// Appends `[{"id":..,"name":..},..]`.
pub fn push_json_named<S: AsRef<str>>(out: &mut String, items: &[(S, S)]) {
    out.push('[');
    for (index, (id, name)) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        push_json_string(out, id.as_ref());
        out.push_str(",\"name\":");
        push_json_string(out, name.as_ref());
        out.push('}');
    }
    out.push(']');
}

/// The published state at `path` under other names: each `(name, keys)` takes the value found by
/// following `keys` into the object, `null` when the file or the value is missing.
pub fn read_published_as(path: &Path, names: &[(&str, &[&str])]) -> Value {
    let file = read_published_state(path).unwrap_or(Value::Null);
    let mapped = names.iter().map(|(name, keys)| {
        let value = keys.iter().fold(&file, |value, key| &value[*key]);
        ((*name).to_string(), value.clone())
    });
    Value::Object(mapped.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn only_a_stricter_or_equal_value_goes_without_a_yes() {
        let order = [json!("off"), json!("ask"), json!("on")];
        assert!(!needs_confirmation(&json!("on"), &json!("on"), &order));
        assert!(!needs_confirmation(&json!("off"), &json!("on"), &order));
        assert!(needs_confirmation(&json!("on"), &json!("ask"), &order));
        assert!(needs_confirmation(&json!("other"), &json!("ask"), &order));
        assert!(needs_confirmation(&json!("ask"), &Value::Null, &order));
    }

    #[test]
    fn a_list_goes_without_a_yes_only_when_it_keeps_what_it_held() {
        let held = json!(["a"]);
        assert!(!needs_confirmation(&json!(["a", "b"]), &held, &[]));
        assert!(needs_confirmation(&json!(["b"]), &held, &[]));
    }
}
