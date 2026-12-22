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
mod tests {
    use super::*;
    use crate::KdfParams;

    const PASSWORD: &str = "correct horse";

    fn vault() -> Result<(Vault, crate::EmergencyKit)> {
        Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())
    }

    #[test]
    fn remembers_newest_first_and_reveals_by_id() -> Result<()> {
        let (mut vault, _) = vault()?;
        let first = remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new("first-Value-1".into()),
            1_000,
        )?;
        let second = remember(
            &mut vault,
            GeneratedKind::Passphrase,
            SecretString::new("two-words".into()),
            1_001,
        )?;
        let listed = list(&mut vault, 1_002)?;
        let ids: Vec<&str> = listed.iter().map(|info| info.id.as_str()).collect();
        assert_eq!(ids, vec![second.as_str(), first.as_str()]);
        assert_eq!(listed.first().map(|info| info.length), Some(9));
        assert_eq!(
            listed.first().map(|info| info.kind),
            Some(GeneratedKind::Passphrase)
        );
        assert_eq!(reveal(&mut vault, &first, 1_002)?.expose(), "first-Value-1");
        Ok(())
    }

    #[test]
    fn the_list_survives_a_lock_and_an_unlock() -> Result<()> {
        let (mut vault, kit) = vault()?;
        let id = remember(
            &mut vault,
            GeneratedKind::Username,
            SecretString::new("kept.name".into()),
            1_000,
        )?;
        let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
        reopened.unlock(PASSWORD, &kit.secret_key)?;
        assert_eq!(list(&mut reopened, 1_001)?.len(), 1);
        assert_eq!(reveal(&mut reopened, &id, 1_001)?.expose(), "kept.name");
        Ok(())
    }

    #[test]
    fn keeps_at_most_fifty_and_drops_the_oldest() -> Result<()> {
        let (mut vault, _) = vault()?;
        for n in 0..=MAX_KEPT {
            remember(
                &mut vault,
                GeneratedKind::Password,
                SecretString::new(format!("value-{n}")),
                1_000 + n as u64,
            )?;
        }
        let listed = list(&mut vault, 2_000)?;
        assert_eq!(listed.len(), MAX_KEPT);
        let newest = listed
            .first()
            .map(|info| info.id.clone())
            .unwrap_or_default();
        assert_eq!(reveal(&mut vault, &newest, 2_000)?.expose(), "value-50");
        let oldest = listed
            .last()
            .map(|info| info.id.clone())
            .unwrap_or_default();
        assert_eq!(reveal(&mut vault, &oldest, 2_000)?.expose(), "value-1");
        Ok(())
    }

    #[test]
    fn drops_values_after_thirty_days_from_the_record_itself() -> Result<()> {
        let (mut vault, _) = vault()?;
        let id = remember(
            &mut vault,
            GeneratedKind::Username,
            SecretString::new("user.name".into()),
            1_000,
        )?;
        let just_inside = 1_000 + RETENTION_SECS - 1;
        assert_eq!(list(&mut vault, just_inside)?.len(), 1);
        let expired = 1_000 + RETENTION_SECS;
        assert!(list(&mut vault, expired)?.is_empty());
        assert!(load(&vault)?.is_empty());
        assert!(matches!(
            reveal(&mut vault, &id, expired),
            Err(Error::Unknown(_))
        ));
        Ok(())
    }

    #[test]
    fn refuses_empty_and_oversized_values() -> Result<()> {
        let (mut vault, _) = vault()?;
        assert!(remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new(String::new()),
            1,
        )
        .is_err());
        let oversized = "x".repeat(MAX_VALUE_BYTES + 1);
        assert!(remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new(oversized),
            1,
        )
        .is_err());
        assert!(list(&mut vault, 1)?.is_empty());
        Ok(())
    }

    #[test]
    fn an_unreadable_record_is_an_error_not_an_empty_list() -> Result<()> {
        let (mut vault, _) = vault()?;
        let garbage: &[u8] = b"not a list";
        vault.set_local_record(RECORD, Some(garbage))?;
        assert!(list(&mut vault, 1).is_err());
        assert!(reveal(&mut vault, "gen_missing", 1).is_err());
        assert!(remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new("value".into()),
            1,
        )
        .is_err());

        let other_format: &[u8] = br#"{"format":"other/9","entries":[]}"#;
        vault.set_local_record(RECORD, Some(other_format))?;
        assert!(list(&mut vault, 1).is_err());
        Ok(())
    }

    #[test]
    fn forget_removes_one_and_clear_removes_all() -> Result<()> {
        let (mut vault, _) = vault()?;
        let first = remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new("aaaa-value".into()),
            1,
        )?;
        remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new("bbbb-value".into()),
            2,
        )?;
        forget(&mut vault, &first, 3)?;
        assert!(matches!(
            forget(&mut vault, &first, 3),
            Err(Error::Unknown(_))
        ));
        assert_eq!(list(&mut vault, 3)?.len(), 1);
        clear(&mut vault)?;
        assert!(list(&mut vault, 3)?.is_empty());
        Ok(())
    }

    #[test]
    fn a_value_does_not_print() -> Result<()> {
        let (mut vault, _) = vault()?;
        let id = remember(
            &mut vault,
            GeneratedKind::Password,
            SecretString::new("Hunter-Two-Secret".into()),
            5,
        )?;
        let info = list(&mut vault, 5)?;
        let entries = load(&vault)?;
        let revealed = reveal(&mut vault, &id, 5)?;
        let text = format!("{info:?} {revealed:?} {entries:?}");
        assert!(!text.contains("Hunter-Two-Secret"));
        Ok(())
    }
}
