//! Typed read and replace of a rebuildable snapshot: one owner-private flat file holding
//! `{"version": N, "data": ...}`.
//!
//! This is not a [`crate::Store`]. A store decodes the whole file into a `serde_json::Value` tree,
//! copies it several times per transaction and diffs it, which for a large snapshot costs far more
//! memory and CPU than the data is worth. Here the file is read into one byte buffer, the top level
//! is scanned for `version` and `data` (keeping `data` as a slice of that buffer), and `data` is
//! deserialised straight into the caller's type. A replace serialises the caller's value once, to
//! compact bytes, before it takes the writer lock.
//!
//! It keeps the flat-file rules of a store opened with `sidecars(false)`, `OnCorrupt::Quarantine`
//! and `WriteSecurity::OwnerPrivate`: the bytes on disk are `{"version", "data"}` in either key
//! order, a damaged file is moved aside before it is replaced, and a file from a newer version, a
//! settings envelope or a document whose version is ambiguous is never overwritten.

use super::{quarantine, read_bytes_capped, PROCESS_WRITERS};
use crate::atomic::{atomic_write_mode, WriteMode};
use crate::options::{QuarantineName, WriteSecurity};
use crate::store::Error;
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::fmt;
use std::io::Write;
use std::path::Path;

const VERSION: &str = "version";
const DATA: &str = "data";
// The keys of a settings envelope (`FileFormat::Envelope`), which this file must never be.
const ENVELOPE_VERSION: &str = "schemaVersion";
const ENVELOPE_VALUES: &str = "values";

/// The top level of a snapshot file. `version` and `data` stay as slices of the file's own text.
#[derive(Default)]
struct Scan<'a> {
    version: Option<&'a RawValue>,
    repeated_version: bool,
    data: Option<&'a RawValue>,
    repeated_data: bool,
    has_envelope_version: bool,
    envelope_values_is_object: bool,
}

impl<'de> Deserialize<'de> for Scan<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TopLevel;
        impl<'de> Visitor<'de> for TopLevel {
            type Value = Scan<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Scan<'de>, A::Error> {
                let mut scan = Scan::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        VERSION => {
                            let raw: &'de RawValue = map.next_value()?;
                            scan.repeated_version |= scan.version.replace(raw).is_some();
                        }
                        DATA => {
                            let raw: &'de RawValue = map.next_value()?;
                            scan.repeated_data |= scan.data.replace(raw).is_some();
                        }
                        ENVELOPE_VERSION => {
                            map.next_value::<IgnoredAny>()?;
                            scan.has_envelope_version = true;
                        }
                        ENVELOPE_VALUES => {
                            let raw: &'de RawValue = map.next_value()?;
                            scan.envelope_values_is_object |= raw.get().starts_with('{');
                        }
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(scan)
            }
        }
        deserializer.deserialize_map(TopLevel)
    }
}

/// How a stored document's version reads.
enum Declared {
    /// No `version` key.
    Absent,
    /// An unsigned integer, exactly as written.
    Exact(u64),
    /// Present more than once, or not an unsigned integer: it cannot be compared.
    Ambiguous,
}

impl Scan<'_> {
    fn declared(&self) -> Declared {
        match (self.version, self.repeated_version) {
            (_, true) => Declared::Ambiguous,
            (None, false) => Declared::Absent,
            (Some(raw), false) => raw
                .get()
                .parse::<u64>()
                .map_or(Declared::Ambiguous, Declared::Exact),
        }
    }

    fn refuse_envelope(&self, path: &Path) -> Result<(), Error> {
        if self.has_envelope_version && self.envelope_values_is_object {
            return Err(Error::Invalid(format!(
                "{} is a settings envelope, not a snapshot",
                path.display()
            )));
        }
        Ok(())
    }
}

/// The top level of `bytes`, or `None` when they are not a JSON object (damaged).
fn scan(bytes: &[u8]) -> Option<Scan<'_>> {
    serde_json::from_str(std::str::from_utf8(bytes).ok()?).ok()
}

/// The data of the snapshot in `path`, saved at exactly `version`.
///
/// `Ok(None)` when the file is missing, damaged, at another version (older or newer), has no
/// single `data`, or its data is not a `T`. A settings envelope or a read failure is an error.
/// Nothing is written, moved or locked, and the file is never parsed into a generic value tree.
pub fn read_rebuildable_snapshot<T: DeserializeOwned>(
    path: &Path,
    version: u32,
) -> Result<Option<T>, Error> {
    let Some(bytes) = read_bytes_capped(path, None)? else {
        return Ok(None);
    };
    let Some(scan) = scan(&bytes) else {
        return Ok(None);
    };
    scan.refuse_envelope(path)?;
    match scan.declared() {
        Declared::Exact(found) if found == u64::from(version) => {}
        _ => return Ok(None),
    }
    let Some(data) = scan.data.filter(|_| !scan.repeated_data) else {
        return Ok(None);
    };
    Ok(serde_json::from_str(data.get()).ok())
}

/// Replaces the snapshot in `path` with `data` at `version`, as compact `{"version","data"}`
/// bytes. Atomic and owner-only: a reader never sees a partial file, and a failed write leaves the
/// old file in place. Unlike a store, it keeps no other top-level key of the old file.
///
/// Under the process writer lock the current file is checked first: it is refused, and left as it
/// is, when it is from a newer version (including one beyond `u32`), declares a version that is
/// duplicated or not an unsigned integer, or is a settings envelope. A file that is not a JSON
/// object is moved aside as a quarantined copy before it is replaced. A read failure stops the
/// replace. `data` is serialised before the lock is taken.
pub fn replace_rebuildable_snapshot<T: Serialize>(
    path: &Path,
    version: u32,
    data: &T,
) -> Result<(), Error> {
    let mut bytes = Vec::new();
    write!(bytes, "{{\"{VERSION}\":{version},\"{DATA}\":")?;
    serde_json::to_writer(&mut bytes, data)?;
    bytes.push(b'}');

    let _writers = PROCESS_WRITERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(current) = read_bytes_capped(path, None)? {
        match scan(&current) {
            None => quarantine(path, &QuarantineName::Timestamped)?,
            Some(found) => {
                found.refuse_envelope(path)?;
                match found.declared() {
                    Declared::Absent => {}
                    Declared::Exact(v) if v <= u64::from(version) => {}
                    Declared::Exact(v) => {
                        return Err(Error::NewerSchema {
                            found: u32::try_from(v).unwrap_or(u32::MAX),
                            supported: version,
                        })
                    }
                    Declared::Ambiguous => {
                        return Err(Error::Invalid(format!(
                            "{} declares a snapshot version that cannot be compared",
                            path.display()
                        )))
                    }
                }
            }
        }
    }
    let mode = WriteMode {
        security: WriteSecurity::OwnerPrivate,
        ..WriteMode::default()
    };
    atomic_write_mode(path, &bytes, &mode)
}
