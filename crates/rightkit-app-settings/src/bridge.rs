//! The settings bridge: `describe`, `get`, `patch(expectedRevision)`, `reset(keys)` and
//! `subscribe` over a [`Document`] (a versioned envelope, or a flat file).
//!
//! [`SettingsBridge`] is plain Rust with no UI-framework types, so every rule below is checked
//! without a webview. A desktop shell wraps it in a thin command adapter; an engine or CLI calls it
//! directly. The key allowlist, the size caps and the revision check are applied here and nowhere
//! else, so every caller gets the same guarantees.
//!
//! # What a mutation does
//!
//! 1. The patch is checked: a JSON object, every key allowed by the app's [`SettingsSchema`], no
//!    value over [`SettingsSchema::max_value_bytes`].
//! 2. The CURRENT committed document is read and the COMPLETE candidate (current values with the
//!    patch prepared by [`SettingsSchema::prepare_patch`]) is checked: each canonical value
//!    within its limit, no larger than
//!    [`SettingsSchema::max_document_bytes`], then [`SettingsSchema::validate`].
//! 3. The candidate is committed with a compare-and-swap on the revision it was built from, so what
//!    was validated is exactly what is stored. A caller's `expectedRevision` that differs from the
//!    committed revision is a typed `revision_conflict` before anything is validated or written;
//!    without one, the bridge retries a few times when another writer got in first.
//! 4. Only after the commit are subscribers told, with the top-level keys that changed since the
//!    last state the bridge saw (so an external edit noticed on the way is reported too). A
//!    subscriber that panics neither fails the call nor stops the others: the data is stored.
//!
//! A newer-schema document is refused for reads and writes (the caller never overwrites it), a
//! read-only bridge or backend refuses every mutation with `read_only`, and a write that reached
//! the disk but failed a later step (`Error::Replaced`) is reported as committed with a `warning`,
//! never as a failure to retry.
//!
//! # Who chooses the file
//!
//! The caller supplies a patch and a revision, never a namespace, path or document: those are
//! fixed when the app builds the [`Document`].

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Document, DocumentState, Error as StoreError};

/// The default largest serialized value of one top-level key.
pub const DEFAULT_MAX_VALUE_BYTES: usize = 64 * 1024;
/// The default largest serialized document.
pub const DEFAULT_MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
/// The longest top-level key accepted from a renderer.
pub const MAX_KEY_BYTES: usize = 128;
/// How often a patch with no `expectedRevision` retries after losing a race to another writer.
const UNCONDITIONAL_ATTEMPTS: usize = 3;

/// A revision a caller expects, as it arrives from a renderer: a JSON number, or a string (the
/// decimal text of a counter, or the 16 hex digits of a flat file's content hash; a 64-bit value
/// does not survive a JavaScript number). The bridge reads the string by the kind of file it holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ExpectedRevision {
    Number(u64),
    Text(String),
}

impl From<u64> for ExpectedRevision {
    fn from(n: u64) -> Self {
        Self::Number(n)
    }
}

/// A revision as text: decimal for a counter, 16 hex digits for a flat file's content hash.
fn revision_text(opaque: bool, revision: u64) -> String {
    if opaque {
        format!("{revision:016x}")
    } else {
        revision.to_string()
    }
}

/// The numeric revision a renderer may compare as a number. A content hash is not one: it can
/// exceed 2^53, so it travels as `revisionText` only.
fn revision_number(opaque: bool, revision: u64) -> Option<u64> {
    (!opaque).then_some(revision)
}

/// The app's declaration of its settings: schema version, UI description and limits, and the
/// checks the bridge runs before it commits.
pub trait SettingsSchema: Send + Sync {
    /// The version the app writes the document under. A stored document with a higher version is
    /// refused, never overwritten.
    fn schema_version(&self) -> u32;

    /// What `describe` answers for the UI (sections, labels, defaults): opaque to the bridge.
    fn descriptor(&self) -> Value {
        Value::Null
    }

    /// Largest serialized value of one top-level key a patch may set.
    fn max_value_bytes(&self) -> usize {
        DEFAULT_MAX_VALUE_BYTES
    }

    /// Largest serialized document a commit may produce.
    fn max_document_bytes(&self) -> usize {
        DEFAULT_MAX_DOCUMENT_BYTES
    }

    /// Whether the renderer may set or reset this top-level key. Default: every key.
    fn allows_key(&self, _key: &str) -> bool {
        true
    }

    /// Prepare the complete canonical candidate from the exact committed base and renderer patch.
    /// The default replaces top-level values, removes nulls, and replaces nested objects whole.
    /// Called after the revision check and again from a fresh base after a CAS conflict.
    /// This hook must be pure: perform no storage writes or other effects.
    /// Return a renderer-safe error to refuse the mutation before storage is changed.
    fn prepare_patch(
        &self,
        current: &Map<String, Value>,
        patch: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        Ok(merged(current, patch))
    }

    /// Check the COMPLETE candidate document before it is committed. The message goes to the
    /// renderer, so it must name no secret.
    fn validate(&self, _candidate: &Map<String, Value>) -> Result<(), String> {
        Ok(())
    }
}

/// A [`SettingsSchema`] assembled from values, for apps whose checks are a key list and a closure.
#[derive(Clone)]
pub struct StaticSchema {
    version: u32,
    descriptor: Value,
    keys: Option<BTreeSet<String>>,
    max_value_bytes: usize,
    max_document_bytes: usize,
    validator: Option<SchemaValidator>,
}

/// A document-level check run after the per-key checks; `Err` names the rejected field or rule.
type SchemaValidator = Arc<dyn Fn(&Map<String, Value>) -> Result<(), String> + Send + Sync>;

impl StaticSchema {
    pub fn new(version: u32) -> Self {
        Self {
            version,
            descriptor: Value::Null,
            keys: None,
            max_value_bytes: DEFAULT_MAX_VALUE_BYTES,
            max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
            validator: None,
        }
    }

    pub fn descriptor(mut self, descriptor: Value) -> Self {
        self.descriptor = descriptor;
        self
    }

    /// Only these top-level keys may be set or reset by the renderer.
    pub fn keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keys = Some(keys.into_iter().map(Into::into).collect());
        self
    }

    pub fn max_value_bytes(mut self, limit: usize) -> Self {
        self.max_value_bytes = limit;
        self
    }

    pub fn max_document_bytes(mut self, limit: usize) -> Self {
        self.max_document_bytes = limit;
        self
    }

    /// Check the complete candidate (see [`SettingsSchema::validate`]).
    pub fn validate_with(
        mut self,
        validator: impl Fn(&Map<String, Value>) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.validator = Some(Arc::new(validator));
        self
    }
}

impl SettingsSchema for StaticSchema {
    fn schema_version(&self) -> u32 {
        self.version
    }

    fn descriptor(&self) -> Value {
        self.descriptor.clone()
    }

    fn max_value_bytes(&self) -> usize {
        self.max_value_bytes
    }

    fn max_document_bytes(&self) -> usize {
        self.max_document_bytes
    }

    fn allows_key(&self, key: &str) -> bool {
        self.keys.as_ref().is_none_or(|keys| keys.contains(key))
    }

    fn validate(&self, candidate: &Map<String, Value>) -> Result<(), String> {
        match &self.validator {
            Some(check) => check(candidate),
            None => Ok(()),
        }
    }
}

/// Why a settings call failed. Each variant has a stable [`SettingsError::code`].
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsError {
    /// `expectedRevision` is not the committed revision. `opaque` is set for a flat file, whose
    /// revisions are content hashes: they are then shown as 16 hex digits and sent without a
    /// numeric field.
    Conflict {
        expected: u64,
        actual: u64,
        opaque: bool,
    },
    /// The request is malformed: not an object, a key the schema does not allow, nothing to reset.
    Invalid(String),
    /// The complete candidate failed the app's validation. The message is the app's.
    Rejected(String),
    /// One value is larger than the schema allows.
    ValueTooLarge {
        key: String,
        len: usize,
        limit: usize,
    },
    /// The document is, or would become, larger than the schema (or the backend) allows.
    DocumentTooLarge {
        len: Option<u64>,
        limit: Option<u64>,
    },
    /// The stored document was written by a newer build.
    NewerSchema { found: u32, supported: u32 },
    /// The bridge or its backend is read-only.
    ReadOnly(&'static str),
    /// The write-security profile the store asked for could not be established.
    Protection,
    /// Any other storage failure. The text is fixed: no path or OS message reaches the renderer.
    Storage(&'static str),
}

impl SettingsError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Conflict { .. } => "revision_conflict",
            Self::Invalid(_) => "invalid",
            Self::Rejected(_) => "validation_failed",
            Self::ValueTooLarge { .. } => "value_too_large",
            Self::DocumentTooLarge { .. } => "document_too_large",
            Self::NewerSchema { .. } => "newer_schema",
            Self::ReadOnly(_) => "read_only",
            Self::Protection => "protection_unavailable",
            Self::Storage(_) => "storage",
        }
    }
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict {
                expected,
                actual,
                opaque,
            } => write!(
                f,
                "settings changed since revision {}; now at revision {}",
                revision_text(*opaque, *expected),
                revision_text(*opaque, *actual)
            ),
            Self::Invalid(m) | Self::Rejected(m) => f.write_str(m),
            Self::ValueTooLarge { key, len, limit } => {
                write!(f, "the value of {key:?} is {len} bytes, over the {limit} byte limit")
            }
            Self::DocumentTooLarge { .. } => f.write_str("the settings document is too large"),
            Self::NewerSchema { found, supported } => write!(
                f,
                "settings were written by a newer version (schema {found}, this build supports {supported})"
            ),
            Self::ReadOnly(m) | Self::Storage(m) => f.write_str(m),
            Self::Protection => {
                f.write_str("the requested protection for the settings file could not be established")
            }
        }
    }
}

impl std::error::Error for SettingsError {}

impl SettingsError {
    /// The typed facts a renderer gets with the error, for the codes that have them: a conflict's
    /// revisions, a size refusal's limit, a newer schema's versions. `None` for the rest.
    pub fn details(&self) -> Option<Value> {
        match self {
            Self::Conflict {
                expected,
                actual,
                opaque,
            } => Some(serde_json::json!({
                "expected": revision_number(*opaque, *expected),
                "actual": revision_number(*opaque, *actual),
                "expectedText": revision_text(*opaque, *expected),
                "actualText": revision_text(*opaque, *actual),
            })),
            Self::ValueTooLarge { key, len, limit } => {
                Some(serde_json::json!({"key": key, "len": len, "limit": limit}))
            }
            Self::DocumentTooLarge { len, limit } => {
                Some(serde_json::json!({"len": len, "limit": limit}))
            }
            Self::NewerSchema { found, supported } => {
                Some(serde_json::json!({"found": found, "supported": supported}))
            }
            _ => None,
        }
    }
}

/// Classify a store error. Messages are fixed strings: an `io::Error` text or a path would reach the
/// renderer otherwise.
fn map_store_error(e: StoreError) -> SettingsError {
    match e {
        StoreError::Conflict { expected, actual } => SettingsError::Conflict {
            expected,
            actual,
            opaque: false,
        },
        StoreError::NewerSchema { found, supported } => {
            SettingsError::NewerSchema { found, supported }
        }
        StoreError::Protection { .. } => SettingsError::Protection,
        // The file backend's documented size refusal always reads "... byte limit".
        StoreError::Invalid(m) if m.contains("byte limit") => SettingsError::DocumentTooLarge {
            len: None,
            limit: None,
        },
        StoreError::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
            SettingsError::ReadOnly("the settings storage is read-only")
        }
        StoreError::Io(_) => SettingsError::Storage("the settings storage failed"),
        StoreError::LockTimeout(_) => {
            SettingsError::Storage("the settings are locked by another writer")
        }
        StoreError::Corrupt(_) => SettingsError::Storage("the settings file is damaged"),
        StoreError::PreserveFailed { .. } => {
            SettingsError::Storage("the settings backup step failed; nothing was written")
        }
        _ => SettingsError::Storage("the settings storage failed"),
    }
}

/// The committed document as the renderer sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    /// The document's top-level values: always a JSON object.
    pub values: Value,
    /// Monotonic committed revision, `0` when nothing is stored yet. `None` for a flat file (its
    /// revision is a content hash, see `revision_text`) and when the revision could not be read
    /// back after a write that is stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// The revision as text: the decimal of `revision`, or for a flat file 16 hex digits (a hash
    /// above 2^53 loses bits as a JavaScript number). Send it back as `expectedRevision`. `None`
    /// only when the revision is unknown (re-read failed after a stored write).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_text: Option<String>,
    pub schema_version: u32,
    /// Set when the write is stored but a later step failed (for example the directory sync). The
    /// write must not be repeated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// What `describe` answers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDescription {
    pub schema_version: u32,
    /// As [`SettingsSnapshot::revision`]; `0` when nothing is stored or readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// As [`SettingsSnapshot::revision_text`].
    pub revision_text: String,
    /// The app's UI description, opaque here.
    pub descriptor: Value,
    /// False when the bridge is read-only or the stored document is refused.
    pub writable: bool,
    /// The error code that makes the document unreadable (`newer_schema`, `storage`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<&'static str>,
    pub limits: SettingsLimits,
}

/// The size limits a renderer can show before it submits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsLimits {
    pub max_value_bytes: usize,
    pub max_document_bytes: usize,
}

/// Top-level keys whose value changed, at the revision that produced the change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChange {
    pub keys: Vec<String>,
    /// As [`SettingsSnapshot::revision`]: absent for a flat file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// As [`SettingsSnapshot::revision_text`].
    pub revision_text: String,
}

type Listener = Arc<dyn Fn(&SettingsChange) + Send + Sync>;
type Listeners = Arc<Mutex<Vec<(u64, Listener)>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Unsubscribes on drop.
pub struct SettingsSubscription {
    id: u64,
    listeners: Listeners,
}

impl Drop for SettingsSubscription {
    fn drop(&mut self) {
        lock(&self.listeners).retain(|(id, _)| *id != self.id);
    }
}

/// The last state the bridge saw, the baseline the next change is measured against.
struct Observed {
    revision: u64,
    values: Map<String, Value>,
}

/// The committed document read for one operation.
struct Current {
    values: Map<String, Value>,
    revision: u64,
}

/// Reverts an applied candidate when its commit fails (see [`SettingsBridge::with_apply`]).
pub type Undo = Box<dyn FnOnce() + Send>;

type ApplyHook = Arc<dyn Fn(&Map<String, Value>) -> Result<Undo, String> + Send + Sync>;

/// The settings bridge. See the module documentation.
pub struct SettingsBridge {
    document: Document,
    /// The document is flat: its revisions are content hashes (see [`Document::is_flat`]).
    opaque: bool,
    schema: Arc<dyn SettingsSchema>,
    read_only: bool,
    apply: Option<ApplyHook>,
    /// Held from the read a save starts from until it is stored or undone, so that one save's
    /// [`Undo`] cannot take away what another has applied since.
    saving: Mutex<()>,
    observed: Mutex<Option<Observed>>,
    listeners: Listeners,
    next_id: AtomicU64,
    notify_failures: AtomicU64,
}

impl SettingsBridge {
    /// Bridge `document` under `schema`. Nothing is read or written until the first call. A flat
    /// document ([`Document::open_flat_path`]) is bridged the same way: its revisions travel as
    /// `revisionText` (16 hex digits) and the numeric `revision` is left out.
    pub fn new(document: Document, schema: impl SettingsSchema + 'static) -> Self {
        Self {
            opaque: document.is_flat(),
            document,
            schema: Arc::new(schema),
            read_only: false,
            apply: None,
            saving: Mutex::new(()),
            observed: Mutex::new(None),
            listeners: Arc::new(Mutex::new(Vec::new())),
            next_id: AtomicU64::new(0),
            notify_failures: AtomicU64::new(0),
        }
    }

    /// [`SettingsBridge::new`] after the one-time [`import_legacy_settings`] of an older store.
    ///
    /// `legacy` is what reading that store gave: `Ok(None)` when it holds nothing, `Err` when it
    /// could not be read. In the second case, while `document` holds nothing, the bridge is
    /// read-only: a first write would create a document that hides the older settings for good,
    /// because the import runs only while there is none. The next launch tries again. A failed
    /// import is an error and the app must not go on without the bridge it asked for.
    pub fn with_legacy_import(
        document: Document,
        schema: impl SettingsSchema + 'static,
        legacy: Result<Option<Map<String, Value>>, String>,
    ) -> Result<Self, String> {
        let hold_back = legacy.is_err() && document.get().map_or(true, |stored| stored.is_none());
        import_legacy_settings(&document, schema.schema_version(), legacy.ok().flatten())?;
        Ok(Self::new(document, schema).read_only(hold_back))
    }

    /// Refuse every mutation (`patch`, `reset`) with `read_only`, leaving reads and subscriptions
    /// working. For a build or mode that must not change the settings file.
    pub fn read_only(mut self, yes: bool) -> Self {
        self.read_only = yes;
        self
    }

    /// Run the app's effect for each candidate between validation and the commit (#1101): `apply`
    /// receives the complete candidate and applies it to the running app (an engine, a settings
    /// consumer). It returns an [`Undo`] that runs when the commit then fails (a revision conflict or
    /// a storage error), so a rejected save leaves the file and the live app in agreement. A refusal
    /// from `apply` is a `validation_failed` error and changes nothing. A commit that reached the
    /// file keeps its effects. Saves run one at a time, so `apply` must not save through this bridge.
    pub fn with_apply(
        mut self,
        apply: impl Fn(&Map<String, Value>) -> Result<Undo, String> + Send + Sync + 'static,
    ) -> Self {
        self.apply = Some(Arc::new(apply));
        self
    }

    /// Subscribers that panicked since the bridge was built. A panic is contained: the commit it
    /// followed stands and later subscribers still run.
    pub fn notify_failures(&self) -> u64 {
        self.notify_failures.load(Ordering::Relaxed)
    }

    /// Be told, after a commit or an observed external edit, which top-level keys changed. The
    /// callback runs on the thread that made the change, outside every lock of the bridge; keep it
    /// short. Dropping the returned value unsubscribes.
    pub fn subscribe(
        &self,
        f: impl Fn(&SettingsChange) + Send + Sync + 'static,
    ) -> SettingsSubscription {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.listeners).push((id, Arc::new(f)));
        SettingsSubscription {
            id,
            listeners: Arc::clone(&self.listeners),
        }
    }

    /// The schema's description plus the live state: revision, writability and why a document is
    /// refused. Always answers, even when the stored document is unreadable.
    pub fn describe(&self) -> SettingsDescription {
        let (revision, refusal) = match self.read() {
            Ok(current) => (current.revision, None),
            Err(e) => (0, Some(e.code())),
        };
        SettingsDescription {
            schema_version: self.schema.schema_version(),
            revision: revision_number(self.opaque, revision),
            revision_text: revision_text(self.opaque, revision),
            descriptor: self.schema.descriptor(),
            writable: !self.read_only && refusal.is_none(),
            refusal,
            limits: SettingsLimits {
                max_value_bytes: self.schema.max_value_bytes(),
                max_document_bytes: self.schema.max_document_bytes(),
            },
        }
    }

    /// The committed document. Subscribers hear about an external edit this read notices.
    pub fn get(&self) -> Result<SettingsSnapshot, SettingsError> {
        let current = self.read()?;
        let _ = self.observe(&current);
        Ok(self.snapshot(current, None))
    }

    /// Merge `patch` (top-level keys; `null` removes a key). See the module documentation for the
    /// order of checks. `expected_revision` makes the write a compare-and-swap.
    pub fn patch(
        &self,
        patch: &Value,
        expected_revision: Option<u64>,
    ) -> Result<SettingsSnapshot, SettingsError> {
        self.patch_expecting(patch, expected_revision.map(ExpectedRevision::from))
    }

    /// [`SettingsBridge::patch`] with the revision as a renderer sent it (number or text).
    pub fn patch_expecting(
        &self,
        patch: &Value,
        expected_revision: Option<ExpectedRevision>,
    ) -> Result<SettingsSnapshot, SettingsError> {
        self.require_writable()?;
        let patch = self.check_patch(patch)?;
        let expected = self.resolve(expected_revision)?;
        self.commit(&patch, expected)
    }

    /// Remove `keys` from the stored document so the frontend's defaults apply again. The
    /// complete candidate is validated like any other write, so a key the app requires cannot be
    /// reset away.
    pub fn reset(
        &self,
        keys: &[String],
        expected_revision: Option<u64>,
    ) -> Result<SettingsSnapshot, SettingsError> {
        self.reset_expecting(keys, expected_revision.map(ExpectedRevision::from))
    }

    /// [`SettingsBridge::reset`] with the revision as a renderer sent it (number or text).
    pub fn reset_expecting(
        &self,
        keys: &[String],
        expected_revision: Option<ExpectedRevision>,
    ) -> Result<SettingsSnapshot, SettingsError> {
        self.require_writable()?;
        if keys.is_empty() {
            return Err(SettingsError::Invalid(
                "name at least one key to reset".into(),
            ));
        }
        let mut patch = Map::new();
        for key in keys {
            self.check_key(key)?;
            patch.insert(key.clone(), Value::Null);
        }
        let expected = self.resolve(expected_revision)?;
        self.commit(&patch, expected)
    }

    /// The revision a caller sent, as the number compared against the committed one.
    fn resolve(&self, sent: Option<ExpectedRevision>) -> Result<Option<u64>, SettingsError> {
        match sent {
            None => Ok(None),
            Some(ExpectedRevision::Number(n)) => Ok(Some(n)),
            Some(ExpectedRevision::Text(t)) => {
                let radix = if self.opaque { 16 } else { 10 };
                u64::from_str_radix(t.trim(), radix).map(Some).map_err(|_| {
                    SettingsError::Invalid("expectedRevision is not a revision".into())
                })
            }
        }
    }

    /// [`map_store_error`], with a conflict marked for this document's revision kind.
    fn store_error(&self, e: StoreError) -> SettingsError {
        match map_store_error(e) {
            SettingsError::Conflict {
                expected, actual, ..
            } => SettingsError::Conflict {
                expected,
                actual,
                opaque: self.opaque,
            },
            other => other,
        }
    }

    /// Look for a change another writer committed (another window's store, another process) and
    /// tell the subscribers. Returns it. The bridge starts no thread: the app calls this on its own
    /// timer or file watcher. The first observation only records the baseline.
    pub fn poll_external(&self) -> Result<Option<SettingsChange>, SettingsError> {
        let current = self.read()?;
        Ok(self.observe(&current))
    }

    fn require_writable(&self) -> Result<(), SettingsError> {
        if self.read_only {
            Err(SettingsError::ReadOnly("the settings are read-only"))
        } else {
            Ok(())
        }
    }

    fn check_key(&self, key: &str) -> Result<(), SettingsError> {
        let well_formed =
            !key.is_empty() && key.len() <= MAX_KEY_BYTES && !key.chars().any(char::is_control);
        if !well_formed || !self.schema.allows_key(key) {
            return Err(SettingsError::Invalid(format!(
                "the setting {key:?} is not allowed"
            )));
        }
        Ok(())
    }

    fn check_patch(&self, patch: &Value) -> Result<Map<String, Value>, SettingsError> {
        let Value::Object(map) = patch else {
            return Err(SettingsError::Invalid(
                "a settings patch must be a JSON object".into(),
            ));
        };
        let limit = self.schema.max_value_bytes();
        for (key, value) in map {
            self.check_key(key)?;
            if value.is_null() {
                continue;
            }
            let len = serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
            if len > limit {
                return Err(SettingsError::ValueTooLarge {
                    key: key.clone(),
                    len,
                    limit,
                });
            }
        }
        Ok(map.clone())
    }

    fn check_candidate(&self, candidate: &Map<String, Value>) -> Result<(), SettingsError> {
        let value_limit = self.schema.max_value_bytes();
        for (key, value) in candidate {
            let len = serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
            if len > value_limit {
                return Err(SettingsError::ValueTooLarge {
                    key: key.clone(),
                    len,
                    limit: value_limit,
                });
            }
        }
        let limit = self.schema.max_document_bytes();
        let len = serde_json::to_vec(candidate).map_or(usize::MAX, |bytes| bytes.len());
        if len > limit {
            return Err(SettingsError::DocumentTooLarge {
                len: u64::try_from(len).ok(),
                limit: u64::try_from(limit).ok(),
            });
        }
        self.schema
            .validate(candidate)
            .map_err(SettingsError::Rejected)
    }

    /// Read the committed document and refuse one a newer build wrote.
    fn read(&self) -> Result<Current, SettingsError> {
        let stored = self.document.get().map_err(|e| self.store_error(e))?;
        let supported = self.schema.schema_version();
        match stored {
            None => Ok(Current {
                values: Map::new(),
                revision: 0,
            }),
            Some(state) if state.version > supported => Err(SettingsError::NewerSchema {
                found: state.version,
                supported,
            }),
            Some(state) => Ok(current_of(state)),
        }
    }

    fn snapshot(&self, current: Current, warning: Option<String>) -> SettingsSnapshot {
        SettingsSnapshot {
            values: Value::Object(current.values),
            revision: revision_number(self.opaque, current.revision),
            revision_text: Some(revision_text(self.opaque, current.revision)),
            schema_version: self.schema.schema_version(),
            warning,
        }
    }

    fn commit(
        &self,
        patch: &Map<String, Value>,
        expected_revision: Option<u64>,
    ) -> Result<SettingsSnapshot, SettingsError> {
        let attempts = if expected_revision.is_some() {
            1
        } else {
            UNCONDITIONAL_ATTEMPTS
        };
        let mut lost_race = None;
        for _ in 0..attempts {
            // A baseline for the diff, and a notice of anything another writer changed meanwhile.
            // Subscribers may save, so they are told before the lock is taken and after it is let go.
            let _ = self.observe(&self.read()?);
            let saving = lock(&self.saving);
            let before = self.read()?;
            if let Some(expected) = expected_revision {
                if expected != before.revision {
                    return Err(SettingsError::Conflict {
                        expected,
                        actual: before.revision,
                        opaque: self.opaque,
                    });
                }
            }
            let candidate = self
                .schema
                .prepare_patch(&before.values, patch)
                .map_err(SettingsError::Rejected)?;
            self.check_candidate(&candidate)?;
            let mut undo = match &self.apply {
                Some(apply) => Some(apply(&candidate).map_err(SettingsError::Rejected)?),
                None => None,
            };
            let stored = self.document.put(
                self.schema.schema_version(),
                Value::Object(candidate.clone()),
                Some(before.revision),
            );
            if !matches!(stored, Ok(_) | Err(StoreError::Replaced { .. })) {
                if let Some(undo) = undo.take() {
                    undo();
                }
            }
            drop(saving);
            match stored {
                Ok(state) => {
                    let after = current_of(state);
                    let _ = self.observe(&after);
                    return Ok(self.snapshot(after, None));
                }
                Err(StoreError::Replaced { .. }) => {
                    // The new file is in place; only a later step failed. Never report a failure
                    // the caller would retry.
                    // A flat file's new revision is a hash of the bytes: it cannot be predicted, and
                    // a guessed one would break the caller's next compare-and-swap. Read it back;
                    // when that fails too, say the revision is unknown.
                    let warning = Some("saved, but a step after the save failed".into());
                    return Ok(match self.read() {
                        Ok(after) => {
                            let _ = self.observe(&after);
                            self.snapshot(after, warning)
                        }
                        Err(_) => SettingsSnapshot {
                            values: Value::Object(candidate),
                            revision: None,
                            revision_text: None,
                            schema_version: self.schema.schema_version(),
                            warning,
                        },
                    });
                }
                Err(StoreError::Conflict { expected, actual }) => {
                    lost_race = Some(SettingsError::Conflict {
                        expected,
                        actual,
                        opaque: self.opaque,
                    });
                }
                Err(other) => return Err(self.store_error(other)),
            }
        }
        Err(lost_race.unwrap_or(SettingsError::Storage("the settings storage failed")))
    }

    /// Measure `current` against the last state seen, remember it, and tell subscribers about a
    /// difference. The first observation records the baseline and tells nobody.
    fn observe(&self, current: &Current) -> Option<SettingsChange> {
        let change = {
            let mut seen = lock(&self.observed);
            match seen.as_ref() {
                None => {
                    *seen = Some(Observed {
                        revision: current.revision,
                        values: current.values.clone(),
                    });
                    None
                }
                Some(prev)
                    if prev.revision == current.revision && prev.values == current.values =>
                {
                    None
                }
                Some(prev) => {
                    let keys = changed_keys(&prev.values, &current.values);
                    *seen = Some(Observed {
                        revision: current.revision,
                        values: current.values.clone(),
                    });
                    (!keys.is_empty()).then_some(SettingsChange {
                        keys,
                        revision: revision_number(self.opaque, current.revision),
                        revision_text: revision_text(self.opaque, current.revision),
                    })
                }
            }
        };
        if let Some(change) = &change {
            self.notify(change);
        }
        change
    }

    /// Tell every subscriber, outside the bridge's locks. A panicking subscriber is counted and
    /// skipped: the change is already committed, and the others still run.
    fn notify(&self, change: &SettingsChange) {
        let listeners: Vec<Listener> = lock(&self.listeners)
            .iter()
            .map(|(_, listener)| Arc::clone(listener))
            .collect();
        for listener in listeners {
            if catch_unwind(AssertUnwindSafe(|| listener(change))).is_err() {
                self.notify_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn current_of(state: DocumentState) -> Current {
    Current {
        values: match state.value {
            Value::Object(map) => map,
            _ => Map::new(),
        },
        revision: state.revision,
    }
}

/// `values` with `patch` applied the way `Document::patch` applies it: each key replaces the
/// stored one, `null` removes it, nested objects are replaced whole.
fn merged(values: &Map<String, Value>, patch: &Map<String, Value>) -> Map<String, Value> {
    let mut next = values.clone();
    for (key, value) in patch {
        if value.is_null() {
            next.remove(key);
        } else {
            next.insert(key.clone(), value.clone());
        }
    }
    next
}

/// The top-level keys whose value differs, in key order.
fn changed_keys(before: &Map<String, Value>, after: &Map<String, Value>) -> Vec<String> {
    let mut keys: BTreeSet<&String> = BTreeSet::new();
    for (key, value) in before {
        if after.get(key) != Some(value) {
            keys.insert(key);
        }
    }
    for key in after.keys() {
        if !before.contains_key(key) {
            keys.insert(key);
        }
    }
    keys.into_iter().cloned().collect()
}

/// The one-time import of an older settings object: its fields become the top-level keys of
/// `document`, stored under `version`, only when the document holds nothing yet. The check and the
/// write are one step inside the store's write lock ([`Document::import_if_missing`]), so it happens
/// once and a document that exists is never overwritten. What was written is read back and must
/// equal `legacy`. `None` or an empty object writes nothing. The older store is the app's to read;
/// nothing here changes it. Returns whether a document was written.
pub fn import_legacy_settings(
    document: &Document,
    version: u32,
    legacy: Option<Map<String, Value>>,
) -> Result<bool, String> {
    let Some(legacy) = legacy.filter(|settings| !settings.is_empty()) else {
        return Ok(false);
    };
    let expected = Value::Object(legacy.clone());
    let wrote = document
        .import_if_missing(version, || Ok(Some(Value::Object(legacy))))
        .map_err(|e| format!("importing the older settings failed: {e}"))?;
    if wrote {
        let stored = document
            .get()
            .map_err(|e| format!("reading the imported settings back failed: {e}"))?;
        if stored.map(|state| state.value) != Some(expected) {
            return Err("the imported settings did not read back equal".into());
        }
    }
    Ok(wrote)
}

/// A boolean setting that is on unless the stored value is `false`, such as a diagnostics opt-out,
/// read where no bridge exists yet. `fallback` answers from the older store while the new document
/// holds nothing.
#[derive(Clone, Copy, Debug)]
pub struct DefaultOnSetting {
    key: &'static str,
}

impl DefaultOnSetting {
    pub const fn new(key: &'static str) -> Self {
        Self { key }
    }

    /// The choice stored in `document`, or `None` when nothing is stored yet.
    pub fn stored(&self, document: &Document) -> Result<Option<bool>, String> {
        let stored = document.get().map_err(|e| e.to_string())?;
        if stored.is_none() && document.damaged() {
            return Err("the settings file is damaged".into());
        }
        Ok(stored.map(|state| {
            state
                .value
                .get(self.key)
                .and_then(Value::as_bool)
                .unwrap_or(true)
        }))
    }

    /// The choice for a reader that runs before the app opens its settings: off when the document
    /// cannot be opened (`None`) or read, for the person may have turned it off. A damaged document is
    /// replaced by one that holds that off.
    pub fn persisted(&self, document: Option<&Document>, fallback: impl FnOnce() -> bool) -> bool {
        self.startup(document, fallback)
    }

    /// The choice applied at startup: off when the document cannot be opened (`None`) or read.
    pub fn startup(&self, document: Option<&Document>, fallback: impl FnOnce() -> bool) -> bool {
        document.is_some_and(|document| self.choice(document, fallback))
    }

    /// Hand the stored choice to `apply`, for a settings subscriber. A document that cannot be
    /// opened or read, or that holds nothing, leaves things as they are.
    pub fn apply(&self, document: Option<&Document>, apply: impl FnOnce(bool)) {
        if let Some(Ok(Some(enabled))) = document.map(|document| self.stored(document)) {
            apply(enabled);
        }
    }

    fn choice(&self, document: &Document, fallback: impl FnOnce() -> bool) -> bool {
        match self.stored(document) {
            Ok(Some(enabled)) => enabled,
            Ok(None) => fallback(),
            Err(_) => {
                // The next write sets a damaged file aside, and a new one without this key reads as on.
                if document.damaged() {
                    let mut off = Map::new();
                    off.insert(self.key.to_string(), Value::Bool(false));
                    // A failed write leaves the file damaged, which reads as off again.
                    document.patch(0, &Value::Object(off), None).ok();
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    const VERSION: u32 = 1;

    fn open(folder: &Path) -> Document {
        Document::open_path(folder.join("settings.json"), "example").expect("open")
    }

    fn legacy(value: Value) -> Option<Map<String, Value>> {
        value.as_object().cloned()
    }

    fn launch(folder: &Path, old: Result<Option<Map<String, Value>>, String>) -> SettingsBridge {
        SettingsBridge::with_legacy_import(open(folder), StaticSchema::new(VERSION), old)
            .expect("bridge")
    }

    #[test]
    fn an_unreadable_older_store_holds_writes_back_until_it_is_imported() {
        let folder = tempfile::tempdir().expect("folder");
        let held = launch(folder.path(), Err("locked".into()));
        let refused = held.patch(&json!({"theme": "light"}), None);
        assert_eq!(refused.expect_err("read only").code(), "read_only");
        assert!(open(folder.path()).get().expect("get").is_none());

        let next = launch(folder.path(), Ok(legacy(json!({"theme": "dark"}))));
        assert_eq!(next.get().expect("get").values["theme"], "dark");
        // Once the new document exists, an unreadable older store no longer matters.
        let later = launch(folder.path(), Err("locked".into()));
        later
            .patch(&json!({"theme": "light"}), None)
            .expect("writable");
    }
}

#[cfg(test)]
mod legacy_settings_tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    const VERSION: u32 = 1;

    fn open(folder: &Path) -> Document {
        Document::open_path(folder.join("settings.json"), "example").expect("open")
    }

    fn legacy(value: Value) -> Option<Map<String, Value>> {
        value.as_object().cloned()
    }

    fn launch(folder: &Path, old: Option<Map<String, Value>>) -> SettingsBridge {
        SettingsBridge::with_legacy_import(open(folder), StaticSchema::new(VERSION), Ok(old))
            .expect("bridge")
    }

    #[test]
    fn the_older_settings_are_imported_once_and_never_again() {
        let folder = tempfile::tempdir().expect("folder");
        let old = json!({"theme": "dark", "nested": {"a": 1}, "unknown": 5});
        let bridge = launch(folder.path(), legacy(old.clone()));
        assert_eq!(bridge.get().expect("get").values, old);

        bridge
            .patch(&json!({"theme": "light"}), None)
            .expect("patch");
        let again = launch(folder.path(), legacy(old));
        assert_eq!(again.get().expect("get").values["theme"], "light");
        assert!(!import_legacy_settings(
            &open(folder.path()),
            VERSION,
            legacy(json!({"theme": "x"}))
        )
        .expect("import"));
        assert_eq!(again.get().expect("get").values["theme"], "light");
    }

    #[test]
    fn a_reset_to_an_empty_document_does_not_bring_old_values_back() {
        let folder = tempfile::tempdir().expect("folder");
        let old = json!({"theme": "dark"});
        launch(folder.path(), legacy(old.clone()))
            .reset(&["theme".to_string()], None)
            .expect("reset");
        let again = launch(folder.path(), legacy(old));
        assert_eq!(again.get().expect("get").values, json!({}));
    }

    #[test]
    fn nothing_to_import_writes_nothing() {
        let folder = tempfile::tempdir().expect("folder");
        for old in [None, legacy(json!({}))] {
            assert!(!import_legacy_settings(&open(folder.path()), VERSION, old).expect("import"));
        }
        assert!(open(folder.path()).get().expect("get").is_none());
    }

    #[test]
    fn a_default_on_setting_reads_the_document_then_the_fallback() {
        let folder = tempfile::tempdir().expect("folder");
        let flag = DefaultOnSetting::new("diagnostics");
        let document = open(folder.path());
        assert_eq!(flag.stored(&document), Ok(None));
        assert!(!flag.persisted(Some(&document), || false));
        assert!(!flag.startup(Some(&document), || false));
        flag.apply(Some(&document), |_| panic!("nothing stored"));

        document
            .put(VERSION, json!({"diagnostics": false}), None)
            .expect("put");
        assert!(!flag.persisted(Some(&document), || true));
        assert!(!flag.startup(Some(&document), || true));
        let mut applied = None;
        flag.apply(Some(&document), |enabled| applied = Some(enabled));
        assert_eq!(applied, Some(false));

        document.put(VERSION, json!({}), None).expect("put");
        assert!(flag.startup(Some(&document), || false));
    }

    #[test]
    fn a_document_that_cannot_be_read_is_off() {
        let folder = tempfile::tempdir().expect("folder");
        let flag = DefaultOnSetting::new("diagnostics");
        let document = open(folder.path());
        // A folder where the file should be: there, and not readable as one.
        std::fs::create_dir(folder.path().join("settings.json")).expect("damage");
        assert!(!flag.persisted(Some(&document), || true));
        assert!(!flag.startup(Some(&document), || true));
    }

    #[test]
    fn a_document_that_cannot_be_opened_is_off() {
        let flag = DefaultOnSetting::new("diagnostics");
        assert!(!flag.persisted(None, || true));
        assert!(!flag.startup(None, || true));

        // Damaged with no backup: off, and the off is what the next reader and writer find.
        let folder = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            folder.path().join("settings.json"),
            b"{ \"diagnostics\": fal",
        )
        .expect("write");
        let document = open(folder.path());
        assert!(flag.stored(&document).is_err());
        assert!(!flag.startup(Some(&document), || true));
        assert_eq!(flag.stored(&document), Ok(Some(false)));
        flag.apply(None, |_| panic!("no document"));
    }
}

/// The three rules every caller gets from the bridge, whichever app or engine calls it: the key
/// allowlist, the size caps and the revision check. Each refusal leaves the stored document as it was.
#[cfg(test)]
mod guarantee_tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn open(folder: &Path) -> Document {
        Document::open_path(folder.join("settings.json"), "example").expect("open")
    }

    #[test]
    fn the_key_allowlist_refuses_a_key_the_schema_does_not_name() {
        let folder = tempfile::tempdir().expect("folder");
        let bridge = SettingsBridge::new(open(folder.path()), StaticSchema::new(1).keys(["theme"]));
        let patched = bridge.patch(&json!({"other": 1}), None);
        assert_eq!(patched.expect_err("refused").code(), "invalid");
        let reset = bridge.reset(&["other".to_string()], None);
        assert_eq!(reset.expect_err("refused").code(), "invalid");
        assert_eq!(bridge.get().expect("get").values, json!({}));
    }

    #[test]
    fn the_size_caps_refuse_before_anything_is_written() {
        let folder = tempfile::tempdir().expect("folder");
        let value_capped =
            SettingsBridge::new(open(folder.path()), StaticSchema::new(1).max_value_bytes(8));
        let big_value = value_capped.patch(&json!({"theme": "0123456789"}), None);
        assert_eq!(big_value.expect_err("refused").code(), "value_too_large");
        let document_capped = SettingsBridge::new(
            open(folder.path()),
            StaticSchema::new(1).max_document_bytes(16),
        );
        let big_document = document_capped.patch(&json!({"a": "0123456789"}), None);
        assert_eq!(
            big_document.expect_err("refused").code(),
            "document_too_large"
        );
        assert_eq!(value_capped.get().expect("get").values, json!({}));
    }

    #[test]
    fn a_stale_revision_is_a_conflict_as_a_number_and_as_text() {
        let folder = tempfile::tempdir().expect("folder");
        let bridge = SettingsBridge::new(open(folder.path()), StaticSchema::new(1).keys(["theme"]));
        bridge
            .patch(&json!({"theme": "dark"}), None)
            .expect("first write");
        let current = bridge.get().expect("get").revision.expect("a counter");
        bridge
            .patch(&json!({"theme": "light"}), Some(current))
            .expect("the current revision");
        let stale = bridge.patch(&json!({"theme": "blue"}), Some(current));
        assert_eq!(stale.expect_err("stale").code(), "revision_conflict");
        let as_text = bridge.patch_expecting(
            &json!({"theme": "blue"}),
            Some(ExpectedRevision::Text(current.to_string())),
        );
        assert_eq!(as_text.expect_err("stale").code(), "revision_conflict");
        assert_eq!(bridge.get().expect("get").values["theme"], "light");
    }
}
