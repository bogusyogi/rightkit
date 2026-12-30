//! Replacing the keys at the top of the hierarchy, records that stay on this device, and taking a collection off it.

use super::*;

/// The key in the file's own map under which this device's local records are kept.
pub(super) const LOCAL_RECORDS: &str = "local";
/// Largest local record.
pub const MAX_LOCAL_RECORD_BYTES: usize = 512 * 1024;
const DETACHED_FORMAT: &str = "rightkit-password-vault/detached-collection/1";

/// The local record that keeps root keys this vault has replaced, so a collection detached before a rotation can
/// still come back.
pub(super) const RETIRED_ROOTS: &str = "retired-roots";
/// How many replaced root keys are kept.
const MAX_RETIRED_ROOTS: usize = 16;

/// The local record that keeps SHA-256 fingerprints of vault headers this vault has replaced (password change or root
/// rotation), so a newly enrolled device can tell a newer header from an older replayed one.
pub(super) const REPLACED_HEADERS: &str = "replaced-headers";
/// How many replaced header fingerprints are kept (32 bytes each).
const MAX_REPLACED_HEADERS: usize = 64;
const HEADER_FP_DOMAIN: &[u8] = b"rightkit-password-vault/header-fp/1\0";

/// What a root rotation replaced.
pub struct RootRotation {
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

pub(super) fn local_aad<'a>(account: &'a str, name: &'a str) -> Aad<'a> {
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
    /// Replaces the Account Root Key and the current key of every collection and keeps the master password: what
    /// revoking a device needs (contract C5). All of it is one atomic file write: if it fails, nothing changed.
    ///
    /// It needs the password's keys, which a device or root key unlock does not give: call
    /// [`Vault::confirm_password`] first then. A device unlock record of the old root stops working.
    ///
    /// What it cannot undo: whoever held the old keys and a copy of the old file can still read that copy. Change the
    /// secrets themselves too.
    pub fn rotate_root(&mut self) -> Result<RootRotation> {
        let account = self.file.account.clone();
        let kdf = self.file.kdf;
        let salt = self.file.salt.clone();
        let root = Key::random()?;
        let root_key = {
            let master = self.keys()?.master.as_ref().ok_or(Error::Invalid {
                what: "password",
                reason: "is needed to rotate the root key",
            })?;
            let aad = RootAad {
                account: &account,
                kdf,
                salt: &salt,
            };
            wrap_key(master.opening(), &aad, &root)?
        };
        let retired = self.retired_with_current()?;
        let replaced_headers = self.replaced_headers_with_current()?;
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
            let record = if name == RETIRED_ROOTS {
                Some(retired.clone())
            } else if name == REPLACED_HEADERS {
                Some(Zeroizing::new(replaced_headers.clone()))
            } else {
                self.local_record(&name)?
            };
            if let Some(record) = record {
                let sealed = seal(&root, &local_aad(&account, &name), &record)?;
                let value =
                    serde_json::to_value(sealed).map_err(|_| Error::Format("local record"))?;
                local.insert(name, value);
            }
        }
        if !local.contains_key(RETIRED_ROOTS) {
            let sealed = seal(&root, &local_aad(&account, RETIRED_ROOTS), &retired)?;
            local.insert(
                RETIRED_ROOTS.to_string(),
                serde_json::to_value(sealed).map_err(|_| Error::Format("local record"))?,
            );
        }
        if !local.contains_key(REPLACED_HEADERS) {
            let sealed = seal(
                &root,
                &local_aad(&account, REPLACED_HEADERS),
                &replaced_headers,
            )?;
            local.insert(
                REPLACED_HEADERS.to_string(),
                serde_json::to_value(sealed).map_err(|_| Error::Format("local record"))?,
            );
        }

        let previous = self.file.clone();
        self.file.root_key = root_key;
        self.file.collections = collections;
        self.file
            .extra
            .insert(LOCAL_RECORDS.to_string(), local.into());
        let master = self.keys()?.master.as_ref().map(MasterKeys::copy);
        let before = self.unlocked.replace(Unlocked {
            root,
            collections: opened,
            master,
        });
        if let Err(e) = self.persist() {
            self.file = previous;
            self.unlocked = before;
            return Err(e);
        }
        let items = self
            .file
            .items
            .iter()
            .filter(|item| primary_live(item).is_some())
            .map(|item| item.id.clone())
            .collect();
        Ok(RootRotation { epochs, items })
    }

    /// The retired roots, newest first, with the current root added: 32 bytes each.
    pub(super) fn retired_with_current(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut out = Zeroizing::new(self.keys()?.root.expose().to_vec());
        if let Some(older) = self.local_record(RETIRED_ROOTS)? {
            out.extend_from_slice(&older);
        }
        out.truncate(MAX_RETIRED_ROOTS * 32);
        Ok(out)
    }

    /// SHA-256 fingerprint of this vault's current public header (account, KDF, salt, wrapped root key).
    pub fn header_fingerprint(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(HEADER_FP_DOMAIN);
        let lp = |h: &mut Sha256, b: &[u8]| {
            h.update((b.len() as u64).to_be_bytes());
            h.update(b);
        };
        lp(&mut h, self.file.account.as_bytes());
        h.update(self.file.kdf.memory_kib.to_be_bytes());
        h.update(self.file.kdf.iterations.to_be_bytes());
        h.update(self.file.kdf.lanes.to_be_bytes());
        lp(&mut h, self.file.salt.as_bytes());
        lp(&mut h, self.file.root_key.n.as_bytes());
        lp(&mut h, self.file.root_key.c.as_bytes());
        h.finalize().into()
    }

    /// Fingerprints of headers this vault has replaced (newest first, 32 bytes each).
    pub fn replaced_headers(&self) -> Result<Vec<[u8; 32]>> {
        let Some(bytes) = self.local_record(REPLACED_HEADERS)? else {
            return Ok(Vec::new());
        };
        Ok(bytes.as_chunks::<32>().0.to_vec())
    }

    pub(super) fn replaced_headers_with_current(&self) -> Result<Vec<u8>> {
        let current = self.header_fingerprint();
        let mut seen = Vec::with_capacity(MAX_REPLACED_HEADERS);
        seen.push(current);
        if let Some(older) = self.local_record(REPLACED_HEADERS)? {
            for fp in older.as_chunks::<32>().0 {
                if !seen.contains(fp) && seen.len() < MAX_REPLACED_HEADERS {
                    seen.push(*fp);
                }
            }
        }
        let mut out = Vec::with_capacity(seen.len() * 32);
        for fp in seen {
            out.extend_from_slice(&fp);
        }
        Ok(out)
    }

    pub(super) fn set_local_record_in_memory(
        &mut self,
        name: &str,
        record: Option<&[u8]>,
    ) -> Result<()> {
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
        let mut records = self
            .file
            .extra
            .get(LOCAL_RECORDS)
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
        Ok(())
    }

    /// The keys of a detached collection, and the collection wrapped under the current root if it was wrapped under
    /// a retired one.
    fn readopt(
        &self,
        mut collection: StoredCollection,
    ) -> Result<(StoredCollection, CollectionKeys)> {
        let account = &self.file.account;
        let root = &self.keys()?.root;
        if let Ok(keys) = open_collection(root, account, &collection) {
            return Ok((collection, keys));
        }
        let retired = self
            .local_record(RETIRED_ROOTS)?
            .ok_or(Error::Authentication)?;
        for old in retired.as_chunks::<32>().0 {
            let Ok(keys) = open_collection(&Key::from_slice(old)?, account, &collection) else {
                continue;
            };
            let wrap = |epoch: u64| {
                wrap_key(
                    root,
                    &collection_key_aad(account, &collection.id, epoch),
                    keys.key(epoch)?,
                )
            };
            let current = wrap(collection.epoch)?;
            let mut older = Vec::with_capacity(collection.old_keys.len());
            for held in &collection.old_keys {
                older.push(StoredEpochKey {
                    epoch: held.epoch,
                    key: wrap(held.epoch)?,
                });
            }
            collection.key = current;
            collection.old_keys = older;
            return Ok((collection, keys));
        }
        Err(Error::Authentication)
    }

    /// Writes an item's content again under its collection's current key. Works in the trash too; an item in conflict
    /// refuses.
    pub fn reseal(&mut self, id: &str, now: u64) -> Result<()> {
        self.rewrite(id, now, |_| ())
    }

    // ---- records of this device ---------------------------------------------------------------------------

    pub(super) fn local_record_names(&self) -> Vec<String> {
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

    /// Puts a detached collection back. Its keys must open under this vault's root key or one `rotate_root` retired.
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
        let (collection, keys) = self.readopt(collection)?;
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

    const PASSWORD: &str = "correct horse battery";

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
    fn a_rotated_root_leaves_the_old_root_nothing_and_keeps_the_password() -> Result<()> {
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let collection = vault.collections()?.remove(0).id;
        let work = vault.add_collection("Work")?.id;
        let away = vault.save(note(&work, "away"), 1)?;
        let item = vault.save(note(&collection, "kept"), 1)?;
        vault.set_local_record("settings", Some(b"local"))?;
        let detached = vault.detached_copy(&work)?;
        vault.remove_collection(&work, &detached)?;
        let old_root = copy(&vault.keys()?.root)?;

        let rotation = vault.rotate_root()?;
        assert_eq!(rotation.items, vec![item.id.clone()]);
        assert_eq!(rotation.epochs, vec![(collection.clone(), 2)]);
        for id in &rotation.items {
            vault.reseal(id, 2)?;
        }

        let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
        assert!(reopened.unlock_with_root(old_root).is_err());
        reopened.unlock(PASSWORD)?;
        assert_eq!(reopened.reveal(&item.id, "note")?.expose(), "kept");
        assert_eq!(reopened.primary_live_epoch(&item.id)?, 2);
        assert_eq!(
            reopened
                .local_record("settings")?
                .as_deref()
                .map(Vec::as_slice),
            Some(&b"local"[..])
        );
        // A collection taken off before the rotation still comes back.
        reopened.attach_collection(&detached)?;
        assert_eq!(reopened.reveal(&away.id, "note")?.expose(), "away");
        Ok(())
    }

    #[test]
    fn rotating_after_a_root_key_unlock_needs_the_password() -> Result<()> {
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let root = copy(&vault.keys()?.root)?;
        vault.lock();
        vault.unlock_with_root(root)?;
        assert!(vault.rotate_root().is_err());
        assert!(vault.confirm_password("not the password").is_err());
        vault.confirm_password(PASSWORD)?;
        vault.rotate_root()?;
        Ok(())
    }

    #[test]
    fn a_local_record_is_bound_to_its_name() -> Result<()> {
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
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
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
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
        let mut other = Vault::create_in_memory(PASSWORD, "Other", KdfParams::minimum())?;
        assert!(other.attach_collection(&copy).is_err());
        Ok(())
    }
}
