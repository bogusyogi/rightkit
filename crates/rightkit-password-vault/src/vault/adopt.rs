//! Taking the header another device of this vault wrote: a new master password, or a new root key after a revocation.
//! The host delivers both the header (as a skeleton file, [`Vault::skeleton_bytes`]) and the root key it is sealed
//! under, after checking who sent them and that they are newer than what this device has.

use std::collections::BTreeMap;

use super::{
    check_file, collection_key_aad, integrity, keys_equal, rotation, seal, wrap_key,
    CollectionKeys, MasterKeys, StoredEpochKey, Unlocked, Vault, VaultFile,
};
use crate::error::{Error, Result};
use crate::secret::Key;

impl Vault {
    /// Adopt `skeleton`'s password wrap, salt and cost, and `root` as the root key. The vault must be unlocked, the
    /// skeleton must be of this account and its integrity value must open under `root`. The items are unchanged; the
    /// collection keys and this device's local records move under `root`. When the password changed, the old one stops
    /// opening this vault. All of it is one write: if it fails nothing changed.
    pub fn adopt_header(&mut self, skeleton: &[u8], root: &[u8; 32]) -> Result<()> {
        self.keys()?;
        let header: VaultFile =
            serde_json::from_slice(skeleton).map_err(|_| Error::Format("malformed"))?;
        let header = check_file(header)?;
        header.kdf.validate()?;
        if header.account != self.file.account
            || !header.items.is_empty()
            || !header.collections.is_empty()
        {
            return Err(Error::Format("not a header of this vault"));
        }
        let root = Key::from_slice(root)?;
        integrity::verify(&header, &root, true)?;

        let previous = self.file.clone();
        let before = self.unlocked.as_ref().map(Unlocked::copy);
        let adopted = self.move_to(&root, header);
        if adopted.is_err() {
            self.file = previous;
            self.unlocked = before;
        }
        adopted
    }

    fn move_to(&mut self, root: &Key, header: VaultFile) -> Result<()> {
        let new_password = header.root_key != self.file.root_key;
        let replaced_headers = self.replaced_headers_with_current()?;
        if !keys_equal(root, &self.keys()?.root) {
            let account = self.file.account.clone();
            let mut records = serde_json::Map::new();
            let retired = self.retired_with_current()?;
            let mut names = self.local_record_names();
            if !names.iter().any(|n| n == rotation::RETIRED_ROOTS) {
                names.push(rotation::RETIRED_ROOTS.to_string());
            }
            if !names.iter().any(|n| n == rotation::REPLACED_HEADERS) {
                names.push(rotation::REPLACED_HEADERS.to_string());
            }
            for name in names {
                let record = if name == rotation::RETIRED_ROOTS {
                    Some(retired.clone())
                } else if name == rotation::REPLACED_HEADERS {
                    Some(zeroize::Zeroizing::new(replaced_headers.clone()))
                } else {
                    self.local_record(&name)?
                };
                if let Some(record) = record {
                    let sealed = seal(root, &rotation::local_aad(&account, &name), &record)?;
                    records.insert(
                        name,
                        serde_json::to_value(sealed).map_err(|_| Error::Format("local record"))?,
                    );
                }
            }
            let mut collections = self.file.collections.clone();
            let mut held = BTreeMap::new();
            {
                let keys = self.keys()?;
                for stored in &mut collections {
                    let collection = keys
                        .collections
                        .get(&stored.id)
                        .ok_or(Error::Authentication)?;
                    let wrap = |epoch: u64| {
                        wrap_key(
                            root,
                            &collection_key_aad(&account, &stored.id, epoch),
                            collection.key(epoch)?,
                        )
                    };
                    let current = wrap(stored.epoch)?;
                    let mut older = Vec::with_capacity(stored.old_keys.len());
                    for old in &stored.old_keys {
                        older.push(StoredEpochKey {
                            epoch: old.epoch,
                            key: wrap(old.epoch)?,
                        });
                    }
                    stored.key = current;
                    stored.old_keys = older;
                    held.insert(
                        stored.id.clone(),
                        CollectionKeys {
                            current: collection.current,
                            keys: collection
                                .keys
                                .iter()
                                .map(|(epoch, key)| (*epoch, key.copy()))
                                .collect(),
                        },
                    );
                }
            }
            self.file.collections = collections;
            self.file
                .extra
                .insert(rotation::LOCAL_RECORDS.to_string(), records.into());
            self.unlocked = Some(Unlocked {
                root: root.copy(),
                collections: held,
                master: None,
            });
        } else if new_password {
            self.set_local_record_in_memory(rotation::REPLACED_HEADERS, Some(&replaced_headers))?;
            self.keys_mut()?.master = None::<MasterKeys>;
        }
        self.file.root_key = header.root_key;
        self.file.salt = header.salt;
        self.file.kdf = header.kdf;
        self.persist()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ItemDraft, ItemKind, KdfParams, SecretString};

    const PASSWORD: &str = "correct horse battery staple";
    const NEW: &str = "violet anchor pudding 41";

    fn note(vault: &mut Vault, title: &str) -> Result<String> {
        let collection = vault.collections()?.remove(0).id;
        let draft = ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Note,
            title: title.into(),
            username: None,
            origins: Vec::new(),
            fields: Default::default(),
            secrets: [("note".to_string(), SecretString::new("synthetic".into()))].into(),
            meta: None,
            keep_history: true,
        };
        Ok(vault.save(draft, 1)?.id)
    }

    fn root_of(vault: &Vault) -> Result<[u8; 32]> {
        Ok(*vault.keys()?.root.expose())
    }

    #[test]
    fn a_second_copy_takes_a_new_password_and_a_new_root() -> Result<()> {
        let mut first = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let id = note(&mut first, "Kept")?;
        let mut second = Vault::open_from_bytes(&first.to_bytes()?)?;
        second.unlock(PASSWORD)?;
        second.set_local_record("settings", Some(b"mine"))?;

        first.change_password(PASSWORD, NEW)?;
        second.adopt_header(&first.skeleton_bytes()?, &root_of(&first)?)?;
        first.rotate_root()?;
        second.adopt_header(&first.skeleton_bytes()?, &root_of(&first)?)?;

        let mut reopened = Vault::open_from_bytes(&second.to_bytes()?)?;
        assert!(reopened.unlock(PASSWORD).is_err());
        reopened.unlock(NEW)?;
        assert_eq!(root_of(&reopened)?, root_of(&first)?);
        assert_eq!(reopened.reveal(&id, "note")?.expose(), "synthetic");
        assert_eq!(
            reopened
                .local_record("settings")?
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"mine"[..])
        );
        Ok(())
    }

    #[test]
    fn a_header_that_does_not_match_its_root_or_account_changes_nothing() -> Result<()> {
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let other = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let before = vault.to_bytes()?;
        assert!(vault
            .adopt_header(&other.skeleton_bytes()?, &root_of(&other)?)
            .is_err());
        assert!(vault
            .adopt_header(&vault.skeleton_bytes()?, &[1; 32])
            .is_err());
        assert_eq!(vault.to_bytes()?, before);
        Ok(())
    }
}
