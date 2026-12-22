//! Replacing the keys at the top of the hierarchy, records that stay on this device, and taking a collection off it.

use super::*;

/// The key in the file's own map under which this device's local records are kept.
const LOCAL_RECORDS: &str = "local";
/// Largest local record.
pub const MAX_LOCAL_RECORD_BYTES: usize = 512 * 1024;
const DETACHED_FORMAT: &str = "rightkit-password-vault/detached-collection/1";

/// What a root rotation replaced.
pub struct RootRotation {
    /// The new Emergency Kit: the old Secret Key no longer opens the vault.
    pub kit: EmergencyKit,
    /// Every collection and its new key epoch.
    pub epochs: Vec<(String, u64)>,
    /// Items whose content is still sealed under an earlier epoch: pass each to `reseal`.
    pub items: Vec<String>,
}

/// A collection taken out of a vault: sealed data only, readable only by the vault it came from.
#[derive(Serialize, Deserialize)]
struct Detached {
    format: String,
    account: String,
    collection: StoredCollection,
    items: Vec<StoredItem>,
}

fn local_aad<'a>(account: &'a str, name: &'a str) -> Aad<'a> {
    Aad {
        account,
        purpose: "local-record",
        collection: "",
        item: name,
        revision: 0,
    }
}

fn copy(key: &Key) -> Result<Key> {
    Key::from_slice(key.expose())
}

impl Vault {
    /// Replaces the Account Root Key, the Secret Key and the current key of every collection, for use after a suspected
    /// compromise. All of it is one atomic file write: if it fails, the old file, the old password and the old Secret Key
    /// still open the vault.
    ///
    /// What it cannot undo: whoever held the old keys and a copy of the old file can still read that copy. Change the
    /// secrets themselves too.
    pub fn rotate_root(&mut self, new_password: &str) -> Result<RootRotation> {
        check_password(new_password)?;
        let account = self.file.account.clone();
        let secret_key = SecretKey::generate()?;
        let salt = new_salt()?;
        let root = Key::random()?;
        let unlock_key =
            account_unlock_key(new_password, &secret_key, &salt, self.file.kdf, &account)?;
        let mut collections = Vec::with_capacity(self.file.collections.len());
        let mut opened = BTreeMap::new();
        let mut epochs = Vec::new();
        {
            let held = self.keys()?;
            for stored in &self.file.collections {
                let keys = held
                    .collections
                    .get(&stored.id)
                    .ok_or(Error::Authentication)?;
                let epoch = stored.epoch.checked_add(1).ok_or(Error::Invalid {
                    what: "key epoch",
                    reason: "cannot grow further",
                })?;
                let wrap = |epoch: u64, key: &Key| {
                    wrap_key(&root, &collection_key_aad(&account, &stored.id, epoch), key)
                };
                let name = open(
                    keys.key(stored.epoch)?,
                    &collection_name_aad(&account, &stored.id, stored.epoch),
                    &stored.name,
                )?;
                let fresh = Key::random()?;
                let mut old_keys = Vec::with_capacity(keys.keys.len());
                let mut kept = BTreeMap::new();
                for (old_epoch, key) in &keys.keys {
                    old_keys.push(StoredEpochKey {
                        epoch: *old_epoch,
                        key: wrap(*old_epoch, key)?,
                    });
                    kept.insert(*old_epoch, copy(key)?);
                }
                collections.push(StoredCollection {
                    id: stored.id.clone(),
                    epoch,
                    key: wrap(epoch, &fresh)?,
                    name: seal(
                        &fresh,
                        &collection_name_aad(&account, &stored.id, epoch),
                        &name,
                    )?,
                    old_keys,
                });
                kept.insert(epoch, fresh);
                opened.insert(
                    stored.id.clone(),
                    CollectionKeys {
                        current: epoch,
                        keys: kept,
                    },
                );
                epochs.push((stored.id.clone(), epoch));
            }
        }
        let mut local = serde_json::Map::new();
        for name in self.local_record_names() {
            if let Some(record) = self.local_record(&name)? {
                let sealed = seal(&root, &local_aad(&account, &name), &record)?;
                let value =
                    serde_json::to_value(sealed).map_err(|_| Error::Format("local record"))?;
                local.insert(name, value);
            }
        }
        let root_key = wrap_key(&unlock_key, &root_aad(&account), &root)?;

        let previous = self.file.clone();
        self.file.root_key = root_key;
        self.file.salt = salt;
        self.file.collections = collections;
        if !local.is_empty() {
            self.file
                .extra
                .insert(LOCAL_RECORDS.to_string(), local.into());
        }
        if let Err(e) = self.persist() {
            self.file = previous;
            return Err(e);
        }
        self.unlocked = Some(Unlocked {
            root,
            collections: opened,
        });
        let items = self
            .file
            .items
            .iter()
            .filter(|item| primary_live(item).is_some())
            .map(|item| item.id.clone())
            .collect();
        Ok(RootRotation {
            kit: EmergencyKit {
                account,
                secret_key,
            },
            epochs,
            items,
        })
    }

    /// Writes an item's content again under its collection's current key. Works in the trash too; an item in conflict
    /// refuses.
    pub fn reseal(&mut self, id: &str, now: u64) -> Result<()> {
        self.rewrite(id, now, |_| ())
    }

    // ---- records of this device ---------------------------------------------------------------------------

    fn local_record_names(&self) -> Vec<String> {
        self.file
            .extra
            .get(LOCAL_RECORDS)
            .and_then(serde_json::Value::as_object)
            .map(|records| records.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// A sealed record that belongs to this device's copy of the vault: settings, generator history, owner events. No
    /// revision carries it, so it never syncs; a backup of the whole file does hold it. `None` if there is none.
    pub fn local_record(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let root = &self.keys()?.root;
        let Some(value) = self
            .file
            .extra
            .get(LOCAL_RECORDS)
            .and_then(|records| records.get(name))
        else {
            return Ok(None);
        };
        let sealed: Envelope =
            serde_json::from_value(value.clone()).map_err(|_| Error::Format("local record"))?;
        open(root, &local_aad(&self.file.account, name), &sealed).map(Some)
    }

    /// Writes a local record, or removes it with `None`.
    pub fn set_local_record(&mut self, name: &str, record: Option<&[u8]>) -> Result<()> {
        if !valid_id(name) || record.is_some_and(|r| r.len() > MAX_LOCAL_RECORD_BYTES) {
            return Err(Error::Invalid {
                what: "local record",
                reason: "has a bad name or is too large",
            });
        }
        let sealed = match record {
            None => {
                self.keys()?;
                None
            }
            Some(bytes) => {
                let sealed = seal(
                    &self.keys()?.root,
                    &local_aad(&self.file.account, name),
                    bytes,
                )?;
                Some(serde_json::to_value(sealed).map_err(|_| Error::Format("local record"))?)
            }
        };
        let previous = self.file.extra.get(LOCAL_RECORDS).cloned();
        let mut records = previous
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        match sealed {
            Some(value) => records.insert(name.to_string(), value),
            None => records.remove(name),
        };
        self.file
            .extra
            .insert(LOCAL_RECORDS.to_string(), records.into());
        if let Err(e) = self.persist() {
            match previous {
                Some(value) => self.file.extra.insert(LOCAL_RECORDS.to_string(), value),
                None => self.file.extra.remove(LOCAL_RECORDS),
            };
            return Err(e);
        }
        Ok(())
    }

    // ---- taking a collection off this device --------------------------------------------------------------

    /// The sealed bytes of a collection, its keys and its items, for `attach_collection`. Nothing is removed: write the
    /// bytes somewhere safe, read them back, then call `remove_collection`.
    pub fn detached_copy(&self, collection: &str) -> Result<Vec<u8>> {
        self.keys()?;
        let stored = self
            .file
            .collections
            .iter()
            .find(|c| c.id == collection)
            .ok_or(Error::Unknown("collection"))?;
        let detached = Detached {
            format: DETACHED_FORMAT.to_string(),
            account: self.file.account.clone(),
            collection: stored.clone(),
            items: self
                .file
                .items
                .iter()
                .filter(|i| i.collection == collection)
                .cloned()
                .collect(),
        };
        serde_json::to_vec(&detached).map_err(|_| Error::Format("detached collection"))
    }

    /// Removes a collection's keys and items from this file. This is not a delete: no tombstone is written, so other
    /// devices keep theirs. Refuses the last collection, and `copy` that is not exactly what `detached_copy` gives now,
    /// so an edit made since the copy cannot be lost.
    pub fn remove_collection(&mut self, collection: &str, copy: &[u8]) -> Result<()> {
        if self.file.collections.len() < 2 {
            return Err(Error::Invalid {
                what: "collection",
                reason: "the last one cannot be removed",
            });
        }
        if self.detached_copy(collection)? != copy {
            return Err(Error::Conflict);
        }
        let previous = self.file.clone();
        self.file.collections.retain(|c| c.id != collection);
        self.file.items.retain(|i| i.collection != collection);
        if let Err(e) = self.persist() {
            self.file = previous;
            return Err(e);
        }
        self.keys_mut()?.collections.remove(collection);
        Ok(())
    }

    /// Puts a detached collection back. Its keys must open under this vault's root key: after `rotate_root` an older
    /// copy no longer does, so bring collections back before rotating.
    pub fn attach_collection(&mut self, copy: &[u8]) -> Result<Collection> {
        if copy.len() > MAX_VAULT_BYTES {
            return Err(Error::Format("detached collection too large"));
        }
        let detached: Detached =
            serde_json::from_slice(copy).map_err(|_| Error::Format("detached collection"))?;
        if detached.format != DETACHED_FORMAT || detached.account != self.file.account {
            return Err(Error::Format("detached collection of another vault"));
        }
        let Detached {
            collection, items, ..
        } = detached;
        let id = collection.id.clone();
        if self.file.collections.iter().any(|c| c.id == id) {
            return Err(Error::AlreadyExists);
        }
        if items.iter().any(|i| i.collection != id) {
            return Err(Error::Format("detached collection"));
        }
        let keys = open_collection(&self.keys()?.root, &self.file.account, &collection)
            .map_err(|_| Error::Authentication)?;
        let previous = self.file.clone();
        self.file.collections.push(collection);
        self.file.items.extend(items);
        let written = validate(&self.file).and_then(|()| self.persist());
        if let Err(e) = written {
            self.file = previous;
            return Err(e);
        }
        self.keys_mut()?.collections.insert(id.clone(), keys);
        self.collections()?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or(Error::Unknown("collection"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "correct horse";

    fn note(collection: &str, text: &str) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind: ItemKind::Note,
            title: "Note".into(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([("note".to_string(), SecretString::new(text.into()))]),
            meta: None,
            keep_history: true,
        }
    }

    #[test]
    fn a_rotated_vault_opens_only_with_the_new_keys_and_keeps_everything() -> Result<()> {
        let (mut vault, old) = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let collection = vault.collections()?.remove(0).id;
        let item = vault.save(note(&collection, "kept"), 1)?;
        vault.set_local_record("settings", Some(b"local"))?;
        let old_root = copy(&vault.keys()?.root)?;

        let rotation = vault.rotate_root("a new password")?;
        assert_eq!(rotation.items, vec![item.id.clone()]);
        assert_eq!(rotation.epochs, vec![(collection.clone(), 2)]);
        for id in &rotation.items {
            vault.reseal(id, 2)?;
        }

        let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
        assert!(reopened.unlock(PASSWORD, &old.secret_key).is_err());
        assert!(reopened.unlock("a new password", &old.secret_key).is_err());
        assert!(reopened.unlock_with_root(old_root).is_err());
        reopened.unlock("a new password", &rotation.kit.secret_key)?;
        assert_eq!(reopened.reveal(&item.id, "note")?.expose(), "kept");
        assert_eq!(reopened.primary_live_epoch(&item.id)?, 2);
        assert_eq!(
            reopened
                .local_record("settings")?
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"local"[..])
        );
        Ok(())
    }

    #[test]
    fn a_local_record_is_bound_to_its_name() -> Result<()> {
        let (mut vault, _) = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        vault.set_local_record("a", Some(b"one"))?;
        let records = vault.file.extra.get_mut(LOCAL_RECORDS);
        if let Some(records) = records.and_then(serde_json::Value::as_object_mut) {
            if let Some(value) = records.get("a").cloned() {
                records.insert("b".into(), value);
            }
        }
        assert!(vault.local_record("a")?.is_some());
        assert!(matches!(
            vault.local_record("b"),
            Err(Error::Authentication)
        ));
        vault.set_local_record("a", None)?;
        assert!(vault.local_record("a")?.is_none());
        Ok(())
    }

    #[test]
    fn a_collection_leaves_the_file_and_comes_back() -> Result<()> {
        let (mut vault, _) = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let work = vault.add_collection("Work")?.id;
        let item = vault.save(note(&work, "away"), 1)?;
        let stale = vault.detached_copy(&work)?;
        vault.save(note(&work, "later"), 2)?;
        assert!(matches!(
            vault.remove_collection(&work, &stale),
            Err(Error::Conflict)
        ));
        let copy = vault.detached_copy(&work)?;
        vault.remove_collection(&work, &copy)?;
        let bytes = vault.to_bytes()?;
        assert!(!String::from_utf8_lossy(&bytes).contains(&work));
        assert!(vault.get(&item.id).is_err());
        assert_eq!(vault.attach_collection(&copy)?.items, 2);
        assert_eq!(vault.reveal(&item.id, "note")?.expose(), "away");
        let personal = vault.collections()?.remove(0).id;
        let copy = vault.detached_copy(&personal)?;
        let (mut other, _) = Vault::create_in_memory(PASSWORD, "Other", KdfParams::minimum())?;
        assert!(other.attach_collection(&copy).is_err());
        Ok(())
    }
}
