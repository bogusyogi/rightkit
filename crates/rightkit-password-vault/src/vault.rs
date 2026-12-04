//! The vault: one encrypted file, locked until the password and the Secret Key open it.
//!
//! On disk everything about an item is sealed: its kind, title, user name, origins and secrets. The file
//! shows only ids, revision counters, timestamps and which collection an item is in. Nothing decrypted is
//! written anywhere; `lock` drops every key.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::keys::{
    account_unlock_key, new_salt, open, seal, unwrap_key, wrap_key, Aad, Envelope, KdfParams,
    SecretKey, FORMAT,
};
use crate::origin::{fills_on, Origin};
use crate::secret::{random_id, Key, SecretString};

/// What kind of credential an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Login,
    Passkey,
    ApiCredential,
    SshKey,
    Card,
    Note,
    Identity,
}

/// The sealed body of an item. `extra` keeps fields a newer version wrote, so an older one does not drop them.
#[derive(Serialize, Deserialize)]
struct Body {
    kind: ItemKind,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    origins: Vec<String>,
    /// Non-secret labelled fields.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fields: BTreeMap<String, String>,
    /// Secret fields by name: `password`, `totp_seed`, `token`, `private_key`, `number`, `note` and so on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<String, String>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

impl Drop for Body {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        for value in self.secrets.values_mut() {
            value.zeroize();
        }
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCollection {
    id: String,
    epoch: u64,
    key: Envelope,
    name: Envelope,
}

#[derive(Serialize, Deserialize)]
struct StoredItem {
    id: String,
    collection: String,
    revision: u64,
    updated_at: u64,
    key: Envelope,
    body: Envelope,
}

#[derive(Serialize, Deserialize)]
struct VaultFile {
    format: String,
    account: String,
    kdf: KdfParams,
    salt: String,
    root_key: Envelope,
    collections: Vec<StoredCollection>,
    items: Vec<StoredItem>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

/// What the owner keeps offline: the account id and the Secret Key in its printable form.
pub struct EmergencyKit {
    pub account: String,
    pub secret_key: SecretKey,
}

/// A group of items with its own key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub items: usize,
}

/// The non-secret view of an item. Secret values are never in it, only their field names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSummary {
    pub id: String,
    pub collection: String,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secret_fields: Vec<String>,
    pub revision: u64,
    pub updated_at: u64,
}

/// A new item, or new content for an existing one (`id` set). Saving always makes a new revision
/// under a fresh item key. A secret field left out of an update is removed.
pub struct ItemDraft {
    pub id: Option<String>,
    pub collection: String,
    pub kind: ItemKind,
    pub title: String,
    pub username: Option<String>,
    pub origins: Vec<String>,
    pub fields: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretString>,
}

struct Unlocked {
    root: Key,
    collections: BTreeMap<String, Key>,
}

pub struct Vault {
    path: PathBuf,
    file: VaultFile,
    unlocked: Option<Unlocked>,
}

fn root_aad(account: &str) -> Aad<'_> {
    Aad {
        account,
        purpose: "root-key",
        collection: "",
        item: "",
        revision: 0,
    }
}

impl Vault {
    /// Create a vault file with one collection and return it unlocked, with the Emergency Kit.
    /// Refuses to overwrite an existing file.
    pub fn create(
        path: &Path,
        password: &str,
        first_collection: &str,
        kdf: KdfParams,
    ) -> Result<(Vault, EmergencyKit)> {
        if password.chars().count() < 8 {
            return Err(Error::Invalid {
                what: "password",
                reason: "must be at least 8 characters",
            });
        }
        if path.exists() {
            return Err(Error::AlreadyExists);
        }
        kdf.validate()?;
        let account = random_id("acct_")?;
        let secret_key = SecretKey::generate()?;
        let salt = new_salt()?;
        let unlock_key = account_unlock_key(password, &secret_key, &salt, kdf, &account)?;
        let root = Key::random()?;
        let file = VaultFile {
            format: FORMAT.to_string(),
            root_key: wrap_key(&unlock_key, &root_aad(&account), &root)?,
            account: account.clone(),
            kdf,
            salt,
            collections: Vec::new(),
            items: Vec::new(),
            extra: BTreeMap::new(),
        };
        let mut vault = Vault {
            path: path.to_path_buf(),
            file,
            unlocked: Some(Unlocked {
                root,
                collections: BTreeMap::new(),
            }),
        };
        vault.add_collection(first_collection)?;
        Ok((
            vault,
            EmergencyKit {
                account,
                secret_key,
            },
        ))
    }

    /// Read a vault file. The vault is locked until `unlock`.
    pub fn open(path: &Path) -> Result<Vault> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::NotFound),
            Err(e) => return Err(Error::Io(e.kind().to_string())),
        };
        let file: VaultFile =
            serde_json::from_slice(&bytes).map_err(|_| Error::Format("malformed"))?;
        if file.format != FORMAT {
            return Err(Error::Format("unknown format version"));
        }
        file.kdf.validate()?;
        Ok(Vault {
            path: path.to_path_buf(),
            file,
            unlocked: None,
        })
    }

    pub fn account(&self) -> &str {
        &self.file.account
    }

    pub fn is_unlocked(&self) -> bool {
        self.unlocked.is_some()
    }

    /// Open the key hierarchy. A wrong password, a wrong Secret Key and an altered file all answer `UnlockFailed`.
    pub fn unlock(&mut self, password: &str, secret_key: &SecretKey) -> Result<()> {
        let account = self.file.account.clone();
        let unlock_key = account_unlock_key(
            password,
            secret_key,
            &self.file.salt,
            self.file.kdf,
            &account,
        )?;
        let root = unwrap_key(&unlock_key, &root_aad(&account), &self.file.root_key)
            .map_err(|_| Error::UnlockFailed)?;
        self.unlock_with_root(root)
    }

    /// Open the key hierarchy from an Account Root Key that something other than the password and the Secret Key
    /// released (a device record, `device.rs`). Every collection key must open under it, so a root that is not this
    /// vault's root (a stale or foreign device record) answers `UnlockFailed` and leaves the vault locked. A vault
    /// always has at least one collection (`create` adds it and none can be removed), so that check always runs.
    pub(crate) fn unlock_with_root(&mut self, root: Key) -> Result<()> {
        let account = self.file.account.clone();
        let mut collections = BTreeMap::new();
        for c in &self.file.collections {
            let aad = Aad {
                account: &account,
                purpose: "collection-key",
                collection: &c.id,
                item: "",
                revision: c.epoch,
            };
            collections.insert(
                c.id.clone(),
                unwrap_key(&root, &aad, &c.key).map_err(|_| Error::UnlockFailed)?,
            );
        }
        self.unlocked = Some(Unlocked { root, collections });
        Ok(())
    }

    /// A copy of the Account Root Key, for a device record to wrap. The copy is zeroed on drop like the original.
    #[cfg(feature = "protected-unlock")]
    pub(crate) fn export_root(&self) -> Result<Key> {
        Key::from_slice(self.keys()?.root.expose())
    }

    /// Drop every key. Reading or changing items needs `unlock` again.
    pub fn lock(&mut self) {
        self.unlocked = None;
    }

    /// Re-wrap the root key under a new password. The Secret Key, the collections and the items are unchanged.
    pub fn change_password(&mut self, new_password: &str, secret_key: &SecretKey) -> Result<()> {
        if new_password.chars().count() < 8 {
            return Err(Error::Invalid {
                what: "password",
                reason: "must be at least 8 characters",
            });
        }
        let account = self.file.account.clone();
        let salt = new_salt()?;
        let unlock_key =
            account_unlock_key(new_password, secret_key, &salt, self.file.kdf, &account)?;
        let wrapped = wrap_key(&unlock_key, &root_aad(&account), &self.keys()?.root)?;
        self.file.root_key = wrapped;
        self.file.salt = salt;
        self.persist()
    }

    pub fn add_collection(&mut self, name: &str) -> Result<Collection> {
        let name = name.trim();
        if name.is_empty() || name.len() > 120 {
            return Err(Error::Invalid {
                what: "collection name",
                reason: "must be 1 to 120 characters",
            });
        }
        let account = self.file.account.clone();
        let id = random_id("col_")?;
        let key = Key::random()?;
        let key_aad = Aad {
            account: &account,
            purpose: "collection-key",
            collection: &id,
            item: "",
            revision: 1,
        };
        let name_aad = Aad {
            account: &account,
            purpose: "collection-name",
            collection: &id,
            item: "",
            revision: 1,
        };
        let stored = StoredCollection {
            id: id.clone(),
            epoch: 1,
            key: wrap_key(&self.keys()?.root, &key_aad, &key)?,
            name: seal(&key, &name_aad, name.as_bytes())?,
        };
        self.file.collections.push(stored);
        self.keys_mut()?.collections.insert(id.clone(), key);
        self.persist()?;
        Ok(Collection {
            id,
            name: name.to_string(),
            items: 0,
        })
    }

    pub fn collections(&self) -> Result<Vec<Collection>> {
        let keys = self.keys()?;
        let account = &self.file.account;
        self.file
            .collections
            .iter()
            .map(|c| {
                let key = keys.collections.get(&c.id).ok_or(Error::Authentication)?;
                let aad = Aad {
                    account,
                    purpose: "collection-name",
                    collection: &c.id,
                    item: "",
                    revision: c.epoch,
                };
                let name = String::from_utf8(open(key, &aad, &c.name)?.to_vec())
                    .map_err(|_| Error::Authentication)?;
                let items = self
                    .file
                    .items
                    .iter()
                    .filter(|i| i.collection == c.id)
                    .count();
                Ok(Collection {
                    id: c.id.clone(),
                    name,
                    items,
                })
            })
            .collect()
    }

    /// Every item's non-secret view, in file order.
    pub fn list(&self) -> Result<Vec<ItemSummary>> {
        self.file
            .items
            .iter()
            .map(|item| self.summary(item))
            .collect()
    }

    pub fn get(&self, id: &str) -> Result<ItemSummary> {
        self.summary(self.stored(id)?)
    }

    /// One secret field of one item. This is the only way a secret leaves the vault.
    pub fn reveal(&self, id: &str, field: &str) -> Result<SecretString> {
        let mut body = self.body(self.stored(id)?)?;
        body.secrets
            .remove(field)
            .map(SecretString::new)
            .ok_or(Error::Unknown("secret field"))
    }

    /// Items saved for exactly this page origin.
    pub fn matches_for(&self, page_url: &str) -> Result<Vec<ItemSummary>> {
        let page = Origin::parse(page_url)?;
        Ok(self
            .list()?
            .into_iter()
            .filter(|item| {
                let saved: Vec<Origin> = item
                    .origins
                    .iter()
                    .filter_map(|o| Origin::parse(o).ok())
                    .collect();
                fills_on(&saved, &page)
            })
            .collect())
    }

    /// Create an item, or write a new revision of one. `now` is the caller's clock in Unix seconds.
    pub fn save(&mut self, draft: ItemDraft, now: u64) -> Result<ItemSummary> {
        let title = draft.title.trim().to_string();
        if title.is_empty() || title.len() > 300 {
            return Err(Error::Invalid {
                what: "title",
                reason: "must be 1 to 300 characters",
            });
        }
        let mut origins = Vec::with_capacity(draft.origins.len());
        for origin in &draft.origins {
            origins.push(Origin::parse(origin)?.to_string());
        }
        let (id, revision, position) = match &draft.id {
            Some(id) => {
                let at = self
                    .file
                    .items
                    .iter()
                    .position(|i| &i.id == id)
                    .ok_or(Error::Unknown("item"))?;
                (id.clone(), self.file.items[at].revision + 1, Some(at))
            }
            None => (random_id("item_")?, 1, None),
        };
        let account = self.file.account.clone();
        let collection_key = self
            .keys()?
            .collections
            .get(&draft.collection)
            .ok_or(Error::Unknown("collection"))?;
        let body = Body {
            kind: draft.kind,
            title,
            username: draft
                .username
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty()),
            origins,
            fields: draft.fields,
            secrets: draft
                .secrets
                .iter()
                .map(|(name, value)| (name.clone(), value.expose().to_string()))
                .collect(),
            extra: match position {
                // Fields a newer version wrote survive an edit made by this one.
                Some(at) => self.body(&self.file.items[at])?.extra.clone(),
                None => BTreeMap::new(),
            },
        };
        let item_key = Key::random()?;
        let key_aad = Aad {
            account: &account,
            purpose: "item-key",
            collection: &draft.collection,
            item: &id,
            revision,
        };
        let body_aad = Aad {
            account: &account,
            purpose: "item-body",
            collection: &draft.collection,
            item: &id,
            revision,
        };
        let plaintext =
            Zeroizing::new(serde_json::to_vec(&body).map_err(|_| Error::Format("item body"))?);
        let stored = StoredItem {
            id: id.clone(),
            collection: draft.collection.clone(),
            revision,
            updated_at: now,
            key: wrap_key(collection_key, &key_aad, &item_key)?,
            body: seal(&item_key, &body_aad, &plaintext)?,
        };
        match position {
            Some(at) => self.file.items[at] = stored,
            None => self.file.items.push(stored),
        }
        self.persist()?;
        self.get(&id)
    }

    pub fn delete(&mut self, id: &str) -> Result<()> {
        let at = self
            .file
            .items
            .iter()
            .position(|i| i.id == id)
            .ok_or(Error::Unknown("item"))?;
        self.keys()?;
        self.file.items.remove(at);
        self.persist()
    }

    fn keys(&self) -> Result<&Unlocked> {
        self.unlocked.as_ref().ok_or(Error::Locked)
    }

    fn keys_mut(&mut self) -> Result<&mut Unlocked> {
        self.unlocked.as_mut().ok_or(Error::Locked)
    }

    fn stored(&self, id: &str) -> Result<&StoredItem> {
        self.file
            .items
            .iter()
            .find(|i| i.id == id)
            .ok_or(Error::Unknown("item"))
    }

    fn body(&self, item: &StoredItem) -> Result<Body> {
        let account = &self.file.account;
        let collection_key = self
            .keys()?
            .collections
            .get(&item.collection)
            .ok_or(Error::Authentication)?;
        let key_aad = Aad {
            account,
            purpose: "item-key",
            collection: &item.collection,
            item: &item.id,
            revision: item.revision,
        };
        let body_aad = Aad {
            account,
            purpose: "item-body",
            collection: &item.collection,
            item: &item.id,
            revision: item.revision,
        };
        let item_key = unwrap_key(collection_key, &key_aad, &item.key)?;
        let plaintext = open(&item_key, &body_aad, &item.body)?;
        serde_json::from_slice(&plaintext).map_err(|_| Error::Authentication)
    }

    fn summary(&self, item: &StoredItem) -> Result<ItemSummary> {
        let body = self.body(item)?;
        Ok(ItemSummary {
            id: item.id.clone(),
            collection: item.collection.clone(),
            kind: body.kind,
            title: body.title.clone(),
            username: body.username.clone(),
            origins: body.origins.clone(),
            fields: body.fields.clone(),
            secret_fields: body.secrets.keys().cloned().collect(),
            revision: item.revision,
            updated_at: item.updated_at,
        })
    }

    /// Write the file atomically with owner-only permissions. Only sealed data is written.
    fn persist(&self) -> Result<()> {
        let bytes =
            serde_json::to_vec_pretty(&self.file).map_err(|_| Error::Format("vault file"))?;
        if let Some(parent) = self.path.parent() {
            rightkit_fs::ensure_private_dir(parent).map_err(|e| Error::Io(e.to_string()))?;
        }
        rightkit_fs::atomic_write_private(&self.path, &bytes).map_err(|e| Error::Io(e.to_string()))
    }
}
