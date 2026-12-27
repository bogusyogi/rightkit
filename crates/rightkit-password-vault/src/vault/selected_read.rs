//! Native read-only projection of one on-disk credential from the existing vault snapshot.
//!
//! Portable snapshots are scanned item by item, retaining only the selected sealed item and
//! the ids for duplicate detection. With record-store, the native database instead supplies
//! just the selected indexed row and its sealed header. Authentication and visibility still go
//! through the existing vault. This reader never writes or exposes an arbitrary vault command.

use std::fmt;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::{
    migrate, validate_item, Envelope, ItemRecord, ItemSummary, KdfParams, RawVaultFile, SecretKey,
    StoredCollection, Vault, FILE_FORMAT_V2, FORMAT, MAX_VAULT_BYTES,
};
use crate::{Error, Result};

/// Read-only view of a selected item in the canonical on-disk vault. This cannot save, export,
/// switch vaults, expose an arbitrary secret, or be converted into a writable vault. The native
/// provider's narrow login operation still requires the caller to enforce destination and approval.
pub struct VaultItemReader {
    vault: Vault,
    id: String,
}

impl VaultItemReader {
    /// Open and validate the sealed snapshot. Unlocking is separate. This holds no writable file
    /// path, and the descriptor is closed before this function returns. A malformed/truncated
    /// file, a duplicate anywhere in the snapshot, or a mixed legacy/current record layout is
    /// refused. Supported legacy records follow the ordinary read-only in-memory migration.
    pub fn open(path: &Path, id: &str) -> Result<Self> {
        #[cfg(feature = "record-store")]
        if super::record_store::is_record_store(path)? {
            let (file, _) = super::record_store::read(path, Some(id))?;
            return Ok(Self::from_file(file, id));
        }
        let file = std::fs::File::open(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                Error::NotFound
            } else {
                Error::Io(err.kind().to_string())
            }
        })?;
        Self::read(file, id)
    }

    pub(super) fn read(source: impl Read, id: &str) -> Result<Self> {
        let mut bounded = source.take(MAX_VAULT_BYTES as u64 + 1);
        let raw = {
            let mut parser = serde_json::Deserializer::from_reader(BufReader::new(&mut bounded));
            let raw = Snapshot { id }
                .deserialize(&mut parser)
                .map_err(parse_failure)?;
            parser.end().map_err(parse_failure)?;
            raw
        };
        if bounded.limit() == 0 {
            return Err(Error::Format("too large"));
        }
        let file = migrate(raw)?;
        file.kdf.validate()?;
        if file.items.is_empty() {
            return Err(Error::Unknown("item"));
        }
        Ok(Self::from_file(file, id))
    }

    fn from_file(file: super::VaultFile, id: &str) -> Self {
        Self {
            vault: Vault {
                path: None,
                #[cfg(feature = "record-store")]
                record_stamp: None,
                #[cfg(all(feature = "record-store", feature = "root-key"))]
                chooser_index: None,
                file,
                unlocked: None,
                write_held: false,
            },
            id: id.to_owned(),
        }
    }

    pub fn account(&self) -> &str {
        self.vault.account()
    }

    pub fn unlock(&mut self, password: &str, secret_key: &SecretKey) -> Result<()> {
        self.vault.unlock(password, secret_key)
    }

    #[cfg(feature = "root-key")]
    pub fn unlock_with_root_key(&mut self, root_key: crate::RootKey) -> Result<()> {
        self.vault.unlock_with_root_key(root_key)
    }

    pub fn lock(&mut self) {
        self.vault.lock();
    }

    pub fn summary(&self) -> Result<ItemSummary> {
        self.vault.get(&self.id)
    }

    /// Used by trusted, already root-key-authorized native providers to apply their collection policy.
    #[cfg(feature = "root-key")]
    pub fn selected_collection_name(&self) -> Result<String> {
        let collection = self.vault.collection_of(&self.id)?;
        self.vault
            .collection_names()?
            .into_iter()
            .find(|(id, _)| id == &collection)
            .map(|(_, name)| name)
            .ok_or(Error::Unknown("collection"))
    }

    /// Narrow native login operation; do not expose over CLI or broker. The provider must have
    /// already matched the exact destination/account and rechecked live authority for this snapshot.
    /// `field` comes only from the installed provider's trusted configuration, not the browser page.
    #[cfg(feature = "root-key")]
    pub fn login_password(&self, field: &str) -> Result<crate::SecretString> {
        if self.summary()?.kind != crate::ItemKind::Login
            || self.selected_collection_name()? == super::AGENT_COLLECTION
            || !crate::revealable::is_revealable(field)
        {
            return Err(Error::Unknown("item"));
        }
        self.vault.reveal(&self.id, field)
    }
}

/// Metadata from explicitly nominated opaque ids, never discovery by origin. The same native
/// snapshot is used for all ids. Only the record store can guarantee this bound; JSON refuses.
#[cfg(all(feature = "record-store", feature = "root-key"))]
pub fn read_login_candidates(
    path: &Path,
    ids: &[&str],
    key: crate::RootKey,
) -> Result<Vec<ItemSummary>> {
    read_bound_login_candidates(path, ids, key, None)
}

#[cfg(all(feature = "record-store", feature = "root-key"))]
pub(super) fn read_bound_login_candidates(
    path: &Path,
    ids: &[&str],
    key: crate::RootKey,
    expected: Option<(&str, i64)>,
) -> Result<Vec<ItemSummary>> {
    const MAX_IDS: usize = 32;
    if ids.len() > MAX_IDS || ids.iter().any(|id| id.is_empty() || id.len() > 128) {
        return Err(Error::Invalid {
            what: "candidate ids",
            reason: "outside read budget",
        });
    }
    let mut seen = std::collections::BTreeSet::new();
    let ids: Vec<_> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
    if ids.is_empty() && expected.is_none() {
        return Ok(Vec::new());
    }
    if !super::record_store::is_record_store(path)? {
        return Err(Error::Format("record store required for bounded lookup"));
    }
    let file = super::record_store::read_candidates(path, &ids, expected)?;
    let mut reader = VaultItemReader::from_file(file, "");
    reader.unlock_with_root_key(key)?;
    let hidden: std::collections::BTreeSet<_> = reader
        .vault
        .collection_names()?
        .into_iter()
        .filter_map(|(id, name)| (name == super::AGENT_COLLECTION).then_some(id))
        .collect();
    let mut found = Vec::new();
    for id in ids {
        match reader.vault.collection_of(id) {
            Ok(collection) if hidden.contains(&collection) => continue,
            Err(Error::Unknown(_)) => continue,
            Err(error) => return Err(error),
            Ok(_) => {}
        }
        match reader.vault.get(id) {
            Ok(item) if item.kind == crate::ItemKind::Login => found.push(item),
            Ok(_) | Err(Error::Unknown(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

fn parse_failure(err: serde_json::Error) -> Error {
    if let Some(kind) = err.io_error_kind() {
        return Error::Io(kind.to_string());
    }
    Error::Format("malformed")
}

struct Snapshot<'a> {
    id: &'a str,
}

impl<'de> DeserializeSeed<'de> for Snapshot<'_> {
    type Value = RawVaultFile;

    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Snapshot<'_> {
    type Value = RawVaultFile;

    fn expecting(&self, dst: &mut fmt::Formatter<'_>) -> fmt::Result {
        dst.write_str("a vault snapshot object")
    }

    fn visit_map<M: MapAccess<'de>>(
        self,
        mut map: M,
    ) -> std::result::Result<Self::Value, M::Error> {
        let mut format = None;
        let mut account = None;
        let mut kdf = None;
        let mut salt = None;
        let mut root_key = None;
        let mut collections = None;
        let mut selection = None;
        while let Some(field) = map.next_key::<String>()? {
            match field.as_str() {
                "format" => fill(&mut format, "format", map.next_value::<String>()?)?,
                "account" => fill(&mut account, "account", map.next_value::<String>()?)?,
                "kdf" => fill(&mut kdf, "kdf", map.next_value::<KdfParams>()?)?,
                "salt" => fill(&mut salt, "salt", map.next_value::<String>()?)?,
                "root_key" => fill(&mut root_key, "root_key", map.next_value::<Envelope>()?)?,
                "collections" => fill(
                    &mut collections,
                    "collections",
                    map.next_value::<Vec<StoredCollection>>()?,
                )?,
                "items" => fill(
                    &mut selection,
                    "items",
                    map.next_value_seed(Select { id: self.id })?,
                )?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        let format = format.ok_or_else(|| <M::Error as de::Error>::missing_field("format"))?;
        let selection = selection.ok_or_else(|| <M::Error as de::Error>::missing_field("items"))?;
        // This check cannot happen inside the item visitor: a valid JSON map may name its format
        // after its items. Check all record kinds even if none of them is the selected item.
        if (selection.legacy && format != FORMAT) || (selection.current && format != FILE_FORMAT_V2)
        {
            return Err(de::Error::custom("record does not match the vault format"));
        }
        Ok(RawVaultFile {
            format,
            account: account.ok_or_else(|| <M::Error as de::Error>::missing_field("account"))?,
            kdf: kdf.ok_or_else(|| <M::Error as de::Error>::missing_field("kdf"))?,
            salt: salt.ok_or_else(|| <M::Error as de::Error>::missing_field("salt"))?,
            root_key: root_key.ok_or_else(|| <M::Error as de::Error>::missing_field("root_key"))?,
            collections: collections
                .ok_or_else(|| <M::Error as de::Error>::missing_field("collections"))?,
            items: selection.item.into_iter().collect(),
            extra: Default::default(),
        })
    }
}

fn fill<T, E: de::Error>(
    slot: &mut Option<T>,
    field: &'static str,
    value: T,
) -> std::result::Result<(), E> {
    if slot.is_some() {
        return Err(E::duplicate_field(field));
    }
    *slot = Some(value);
    Ok(())
}

#[derive(Default)]
struct Selection {
    item: Option<ItemRecord>,
    legacy: bool,
    current: bool,
}

struct Select<'a> {
    id: &'a str,
}

impl<'de> DeserializeSeed<'de> for Select<'_> {
    type Value = Selection;

    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Select<'_> {
    type Value = Selection;

    fn expecting(&self, dst: &mut fmt::Formatter<'_>) -> fmt::Result {
        dst.write_str("the vault's sealed item sequence")
    }

    fn visit_seq<S: SeqAccess<'de>>(
        self,
        mut seq: S,
    ) -> std::result::Result<Self::Value, S::Error> {
        let mut ids = std::collections::BTreeSet::new();
        let mut result = Selection::default();
        while let Some(record) = seq.next_element::<ItemRecord>()? {
            let id = match &record {
                ItemRecord::Current(item) => {
                    result.current = true;
                    validate_item(item).map_err(<S::Error as de::Error>::custom)?;
                    &item.id
                }
                ItemRecord::Legacy(item) => {
                    result.legacy = true;
                    &item.id
                }
            };
            if !ids.insert(id.clone()) {
                return Err(de::Error::custom("duplicate vault item"));
            }
            if id == self.id {
                result.item = Some(record);
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ItemDraft, ItemKind, SecretString};
    use std::collections::BTreeMap;

    fn draft(collection: &str, id: Option<String>) -> ItemDraft {
        ItemDraft {
            id,
            collection: collection.to_string(),
            kind: ItemKind::Login,
            title: "Synthetic login".into(),
            username: None,
            origins: vec!["https://selected.test".into()],
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([(
                "password".to_string(),
                SecretString::new("synthetic-test-password".into()),
            )]),
            meta: None,
            keep_history: true,
        }
    }

    // rk-test: contract
    #[test]
    fn selected_snapshot_reads_the_same_revision_without_changing_the_source() -> Result<()> {
        let (mut source, kit) =
            Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = source.collections()?.remove(0).id;
        let _ = source.save(draft(&collection, None), 1)?;
        let item = source.save(draft(&collection, None), 2)?;
        let _ = source.save(draft(&collection, None), 3)?;
        let bytes = source.to_bytes()?;
        let mut selected = super::VaultItemReader::read(bytes.as_slice(), &item.id)?;
        assert_eq!(selected.account(), source.account());
        assert!(matches!(selected.summary(), Err(Error::Locked)));
        selected.unlock("correct horse", &kit.secret_key)?;
        assert_eq!(selected.summary()?.title, source.get(&item.id)?.title);
        assert_eq!(selected.summary()?.revision, source.get(&item.id)?.revision);
        assert!(
            selected.vault.reveal(&item.id, "password")?.expose()
                == source.reveal(&item.id, "password")?.expose()
        );
        selected.lock();
        assert!(matches!(
            selected.vault.reveal(&item.id, "password"),
            Err(Error::Locked)
        ));
        assert_eq!(source.to_bytes()?, bytes);
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn selected_snapshot_refuses_a_duplicate_or_malformed_unselected_record() -> Result<()> {
        let (mut source, _) =
            Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = source.collections()?.remove(0).id;
        let selected = source.save(draft(&collection, None), 1)?;
        let _ = source.save(draft(&collection, None), 2)?;
        let bytes = source.to_bytes()?;
        let original: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| Error::Format("test file"))?;
        let other = original["items"][1].clone();
        let mut duplicate = original.clone();
        duplicate["items"]
            .as_array_mut()
            .ok_or(Error::Format("test items"))?
            .push(other);
        let mut malformed = original;
        malformed["items"][1]["revisions"] = serde_json::json!([]);
        for damaged in [duplicate, malformed] {
            let serialized =
                serde_json::to_vec(&damaged).map_err(|_| Error::Format("test file"))?;
            assert!(Vault::open_from_bytes(&serialized).is_err());
            assert!(matches!(
                super::VaultItemReader::read(serialized.as_slice(), &selected.id),
                Err(Error::Format(_))
            ));
        }
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn selected_snapshot_never_selects_a_tombstone_or_trailing_object() -> Result<()> {
        let (mut source, kit) =
            Vault::create_in_memory("correct horse", "Personal", KdfParams::minimum())?;
        let collection = source.collections()?.remove(0).id;
        let item = source.save(draft(&collection, None), 1)?;
        let _ = source.delete_at(&item.id, 2)?;
        let mut bytes = source.to_bytes()?;
        let mut selected = super::VaultItemReader::read(bytes.as_slice(), &item.id)?;
        selected.unlock("correct horse", &kit.secret_key)?;
        assert!(matches!(
            selected.vault.reveal(&item.id, "password"),
            Err(Error::Unknown("item"))
        ));
        assert!(matches!(
            super::VaultItemReader::read(bytes.as_slice(), "not-in-this-vault"),
            Err(Error::Unknown("item"))
        ));
        bytes.extend_from_slice(b"{}");
        assert!(matches!(
            super::VaultItemReader::read(bytes.as_slice(), &item.id),
            Err(Error::Format(_))
        ));
        Ok(())
    }
}
