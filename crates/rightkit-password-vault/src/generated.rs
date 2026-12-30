//! Generated values that were not saved yet, sealed in this device's local records of the vault. `at` is the time now in
//! Unix seconds, given by the host: the browser build has no system clock.

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, Result};
use crate::secret::{random_id, SecretString};
use crate::Vault;

const RECORD: &str = "generated";
const FORMAT: &str = "rightkit-password-vault/generated/1";
/// Most generated values kept at once. The oldest go first.
pub const MAX_KEPT: usize = 50;
/// How long a generated value is kept, in seconds.
pub const RETENTION_SECS: u64 = 30 * 24 * 60 * 60;
/// Longest value that can be kept, in bytes.
pub const MAX_VALUE_BYTES: usize = 1024;

/// What was generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GeneratedKind {
    Password,
    Passphrase,
    Username,
}

/// A kept value without its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedInfo {
    pub id: String,
    pub kind: GeneratedKind,
    /// Unix seconds when it was generated.
    pub at: u64,
    /// Characters in the value.
    pub length: usize,
}

/// One kept value. Its text is zeroed on drop and never printed.
#[derive(Serialize, Deserialize)]
struct Entry {
    id: String,
    kind: GeneratedKind,
    at: u64,
    value: String,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("at", &self.at)
            .finish()
    }
}

/// The versioned record as read: the format name and the entries, newest first.
#[derive(Deserialize)]
struct Record {
    format: String,
    entries: Vec<Entry>,
}

/// The versioned record as written, borrowing the entries.
#[derive(Serialize)]
struct RecordRef<'a> {
    format: &'static str,
    entries: &'a [Entry],
}

fn unknown() -> Error {
    Error::Unknown("generated value")
}

/// Reads the record. No record is an empty list; a record that cannot be read is an error.
fn load(vault: &Vault) -> Result<Vec<Entry>> {
    let Some(bytes) = vault.local_record(RECORD)? else {
        return Ok(Vec::new());
    };
    let record: Record =
        serde_json::from_slice(bytes.as_slice()).map_err(|_| Error::Format("generated list"))?;
    if record.format != FORMAT {
        return Err(Error::Format("generated list"));
    }
    Ok(record.entries)
}

fn save(vault: &mut Vault, entries: &[Entry]) -> Result<()> {
    let record = RecordRef {
        format: FORMAT,
        entries,
    };
    let bytes =
        Zeroizing::new(serde_json::to_vec(&record).map_err(|_| Error::Format("generated list"))?);
    vault.set_local_record(RECORD, Some(bytes.as_slice()))
}

/// Reads the entries that are still within the retention period. Entries past it are dropped from
/// the record, which is saved again only when something was dropped.
fn settle(vault: &mut Vault, at: u64) -> Result<Vec<Entry>> {
    let mut entries = load(vault)?;
    let before = entries.len();
    entries.retain(|entry| at.saturating_sub(entry.at) < RETENTION_SECS);
    if entries.len() != before {
        save(vault, &entries)?;
    }
    Ok(entries)
}

/// Keeps a generated value as the newest entry and returns its id. Entries past `MAX_KEPT` go.
/// Refuses an empty value, one longer than `MAX_VALUE_BYTES`, and an unreadable record.
pub fn remember(
    vault: &mut Vault,
    kind: GeneratedKind,
    value: SecretString,
    at: u64,
) -> Result<String> {
    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
        return Err(Error::Invalid {
            what: "generated value",
            reason: "is empty or too long",
        });
    }
    let mut entries = settle(vault, at)?;
    let id = random_id("gen_")?;
    entries.insert(
        0,
        Entry {
            id: id.clone(),
            kind,
            at,
            value: value.expose().to_string(),
        },
    );
    entries.truncate(MAX_KEPT);
    save(vault, &entries)?;
    Ok(id)
}

/// The kept values, newest first, without their content. Expired values are removed from the record.
pub fn list(vault: &mut Vault, at: u64) -> Result<Vec<GeneratedInfo>> {
    let entries = settle(vault, at)?;
    Ok(entries
        .iter()
        .map(|entry| GeneratedInfo {
            id: entry.id.clone(),
            kind: entry.kind,
            at: entry.at,
            length: entry.value.chars().count(),
        })
        .collect())
}

/// The content of one kept value. Fails for an unknown id or one already dropped.
pub fn reveal(vault: &mut Vault, id: &str, at: u64) -> Result<SecretString> {
    let entries = settle(vault, at)?;
    let entry = entries
        .iter()
        .find(|entry| entry.id == id)
        .ok_or_else(unknown)?;
    Ok(SecretString::new(entry.value.clone()))
}

/// Drops one kept value. Fails for an unknown id or one already dropped.
pub fn forget(vault: &mut Vault, id: &str, at: u64) -> Result<()> {
    let mut entries = settle(vault, at)?;
    let before = entries.len();
    entries.retain(|entry| entry.id != id);
    if entries.len() == before {
        return Err(unknown());
    }
    save(vault, &entries)
}

/// Drops every kept value and the record itself.
pub fn clear(vault: &mut Vault) -> Result<()> {
    vault.set_local_record(RECORD, None)
}

#[cfg(test)]
#[path = "../tests/private/generated.rs"]
mod tests;
