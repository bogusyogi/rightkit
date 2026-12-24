//! The vault files this device knows, and each vault's defaults. Only names, file names, ids and item ids are kept
//! here: no secret and no vault content.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, ItemKind, Result, Vault};

/// The file in the accounts folder that lists the accounts.
const FILE_NAME: &str = "accounts.json";
/// The vault file an accounts folder holds before it lists any account.
const FIRST_VAULT_FILE: &str = crate::names::VAULT_FILE;
/// The name given to the account listed for `FIRST_VAULT_FILE`.
const FIRST_NAME: &str = "Personal";
const VAULT_EXTENSION: &str = ".rkpv";
const FORMAT_VERSION: u32 = 1;
/// Largest accounts file read or written.
const MAX_FILE_BYTES: usize = 256 * 1024;
/// Most accounts one device lists.
pub const MAX_ACCOUNTS: usize = 32;
/// Longest account name, in characters.
const MAX_NAME_CHARS: usize = 64;
/// The key in a vault's local records under which its defaults are kept.
const LOCAL_DEFAULTS: &str = "defaults";

/// One vault file this device knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// Stable id. Renaming an account keeps it.
    pub id: String,
    /// The name the owner sees. Unique among the accounts, ignoring case.
    pub name: String,
    /// The vault file's bare name inside the accounts folder. Never a path.
    pub file: String,
    /// When the account was added, in Unix seconds.
    pub created_at: u64,
}

/// What `accounts.json` holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Listing {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    #[serde(default)]
    accounts: Vec<Account>,
}

/// The accounts of one folder, read from and written to `accounts.json` there.
#[derive(Debug, Clone)]
pub struct Accounts {
    dir: PathBuf,
    listing: Listing,
}

/// The defaults a vault keeps for new items: which collection and which card or identity to use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Defaults {
    /// The collection new items go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// A card item to fill payment forms with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    /// An identity item to fill address forms with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

/// Opens the accounts of `dir`. With no accounts file, a folder that holds `vault.rkpv` gets one account named
/// "Personal" for it, written at once so its id stays the same; an empty folder has no accounts.
/// A listing that is malformed, has an unknown version or names a file outside the folder is refused.
pub fn open(dir: &Path) -> Result<Accounts> {
    let stored = read_file(&dir.join(FILE_NAME))?;
    let existed = stored.is_some();
    let listing = match stored {
        Some(bytes) => parse(&bytes)?,
        None => Listing {
            version: FORMAT_VERSION,
            default: None,
            accounts: Vec::new(),
        },
    };
    validate(&listing)?;
    let mut accounts = Accounts {
        dir: dir.to_path_buf(),
        listing,
    };
    if !existed && dir.join(FIRST_VAULT_FILE).is_file() {
        let account = Account {
            id: crate::secret::random_id("acct_")?,
            name: FIRST_NAME.to_string(),
            file: FIRST_VAULT_FILE.to_string(),
            created_at: now_secs(),
        };
        accounts.listing.default = Some(account.id.clone());
        accounts.listing.accounts.push(account);
        accounts.save()?;
    }
    Ok(accounts)
}

impl Accounts {
    /// The accounts in the order they were added.
    pub fn list(&self) -> &[Account] {
        self.listing.accounts.as_slice()
    }

    /// The id of the default account, if there is one.
    pub fn default_id(&self) -> Option<&str> {
        self.listing.default.as_deref()
    }

    /// Adds an account with a new vault file name in this folder. The first account added becomes the default.
    /// Refuses a name already in use (ignoring case) and a 33rd account. Writes nothing it does not return.
    pub fn add(&mut self, name: &str, now: u64) -> Result<Account> {
        let name = clean_name(name)?;
        if self.listing.accounts.len() >= MAX_ACCOUNTS {
            return Err(Error::Invalid {
                what: "account",
                reason: "a device lists at most 32 accounts",
            });
        }
        self.ensure_name_free(&name, None)?;
        let account = Account {
            id: crate::secret::random_id("acct_")?,
            name,
            file: self.new_file_name()?,
            created_at: now,
        };
        let previous = self.listing.clone();
        if self.listing.default.is_none() {
            self.listing.default = Some(account.id.clone());
        }
        self.listing.accounts.push(account.clone());
        self.commit(previous)?;
        Ok(account)
    }

    /// Gives an account a new name, keeping its id and file. The name is checked like `add` checks it.
    pub fn rename(&mut self, id: &str, name: &str) -> Result<()> {
        let name = clean_name(name)?;
        self.ensure_name_free(&name, Some(id))?;
        let previous = self.listing.clone();
        self.account_mut(id)?.name = name;
        self.commit(previous)
    }

    /// Makes an account the default, which `forget` will not remove while others exist.
    pub fn set_default(&mut self, id: &str) -> Result<()> {
        self.account(id)?;
        let previous = self.listing.clone();
        self.listing.default = Some(id.to_string());
        self.commit(previous)
    }

    /// Removes an account from the listing. Its vault file is never deleted. The default account is refused while
    /// other accounts exist; set another default first.
    pub fn forget(&mut self, id: &str) -> Result<()> {
        self.account(id)?;
        let is_default = self.listing.default.as_deref() == Some(id);
        if is_default && self.listing.accounts.len() > 1 {
            return Err(Error::Invalid {
                what: "account",
                reason: "is the default; set another default before forgetting it",
            });
        }
        let previous = self.listing.clone();
        self.listing.accounts.retain(|a| a.id != id);
        if is_default {
            self.listing.default = None;
        }
        self.commit(previous)
    }

    /// The full path of an account's vault file.
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.dir.join(&self.account(id)?.file))
    }

    fn account(&self, id: &str) -> Result<&Account> {
        self.listing
            .accounts
            .iter()
            .find(|a| a.id == id)
            .ok_or(Error::Unknown("account"))
    }

    fn account_mut(&mut self, id: &str) -> Result<&mut Account> {
        self.listing
            .accounts
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or(Error::Unknown("account"))
    }

    fn ensure_name_free(&self, name: &str, except: Option<&str>) -> Result<()> {
        let key = name.to_lowercase();
        let taken = self
            .listing
            .accounts
            .iter()
            .any(|a| Some(a.id.as_str()) != except && a.name.to_lowercase() == key);
        if taken {
            return Err(Error::Invalid {
                what: "account name",
                reason: "is already used by another account",
            });
        }
        Ok(())
    }

    fn new_file_name(&self) -> Result<String> {
        for _ in 0..8 {
            let candidate = format!("{}{VAULT_EXTENSION}", crate::secret::random_id("vault_")?);
            let taken = self.listing.accounts.iter().any(|a| a.file == candidate)
                || self.dir.join(&candidate).exists();
            if !taken {
                return Ok(candidate);
            }
        }
        Err(Error::Io(
            "no free vault file name in the accounts folder".into(),
        ))
    }

    /// Writes the listing; on failure the previous listing is back in place and nothing changed on disk.
    fn commit(&mut self, previous: Listing) -> Result<()> {
        match self.save() {
            Ok(()) => Ok(()),
            Err(e) => {
                self.listing = previous;
                Err(e)
            }
        }
    }

    fn save(&self) -> Result<()> {
        let bytes =
            serde_json::to_vec_pretty(&self.listing).map_err(|_| Error::Format("accounts file"))?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(Error::Invalid {
                what: "accounts",
                reason: "is too large to store",
            });
        }
        rightkit_fs::ensure_private_dir(&self.dir).map_err(|e| Error::Io(e.to_string()))?;
        rightkit_fs::atomic_write_private(&self.dir.join(FILE_NAME), &bytes)
            .map_err(|e| Error::Io(e.to_string()))
    }
}

/// The defaults of a vault. Empty if none were set. Ids are not checked again here: an item or collection removed
/// since it was set is still listed.
pub fn defaults(vault: &Vault) -> Result<Defaults> {
    match vault.local_record(LOCAL_DEFAULTS)? {
        None => Ok(Defaults::default()),
        Some(bytes) => {
            serde_json::from_slice(bytes.as_slice()).map_err(|_| Error::Format("defaults"))
        }
    }
}

/// Sets the defaults of an unlocked vault. Each id must exist: the collection must be listed, the card and the
/// identity must be items of that kind.
pub fn set_defaults(vault: &mut Vault, defaults: &Defaults) -> Result<()> {
    if let Some(id) = defaults.collection.as_deref() {
        let listed = vault.collections()?.iter().any(|c| c.id == id);
        if !listed {
            return Err(Error::Unknown("collection"));
        }
    }
    if let Some(id) = defaults.card.as_deref() {
        check_kind(vault, id, ItemKind::Card, "default card")?;
    }
    if let Some(id) = defaults.identity.as_deref() {
        check_kind(vault, id, ItemKind::Identity, "default identity")?;
    }
    let bytes = serde_json::to_vec(defaults).map_err(|_| Error::Format("defaults"))?;
    vault.set_local_record(LOCAL_DEFAULTS, Some(bytes.as_slice()))
}

fn check_kind(vault: &Vault, id: &str, kind: ItemKind, what: &'static str) -> Result<()> {
    let item = vault.get(id)?;
    if item.kind != kind {
        return Err(Error::Invalid {
            what,
            reason: "is an item of another kind",
        });
    }
    Ok(())
}

fn clean_name(name: &str) -> Result<String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err(Error::Invalid {
            what: "account name",
            reason: "is empty",
        });
    }
    if clean.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Invalid {
            what: "account name",
            reason: "is longer than 64 characters",
        });
    }
    if clean.chars().any(char::is_control) {
        return Err(Error::Invalid {
            what: "account name",
            reason: "has a control character",
        });
    }
    Ok(clean.to_string())
}

/// A vault file name that is one component inside the folder: no separator, no leading dot, the vault extension.
fn is_vault_file_name(name: &str) -> bool {
    name.len() > VAULT_EXTENSION.len()
        && name.len() <= 128
        && !name.starts_with('.')
        && name.ends_with(VAULT_EXTENSION)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_token(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn validate(listing: &Listing) -> Result<()> {
    if listing.version != FORMAT_VERSION {
        return Err(Error::Format("accounts file version"));
    }
    if listing.accounts.len() > MAX_ACCOUNTS {
        return Err(Error::Format("too many accounts"));
    }
    let mut ids = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut names = BTreeSet::new();
    for account in &listing.accounts {
        let name_ok = matches!(clean_name(&account.name), Ok(clean) if clean == account.name);
        if !is_token(&account.id) || !is_vault_file_name(&account.file) || !name_ok {
            return Err(Error::Format("account"));
        }
        let fresh = ids.insert(account.id.as_str())
            && files.insert(account.file.as_str())
            && names.insert(account.name.to_lowercase());
        if !fresh {
            return Err(Error::Format("duplicate account"));
        }
    }
    match listing.default.as_deref() {
        Some(id) if !listing.accounts.iter().any(|a| a.id == id) => {
            Err(Error::Format("default account"))
        }
        None if !listing.accounts.is_empty() => Err(Error::Format("default account")),
        _ => Ok(()),
    }
}

fn parse(bytes: &[u8]) -> Result<Listing> {
    serde_json::from_slice(bytes).map_err(|_| Error::Format("accounts file"))
}

/// Reads a file that must not be a link, at most `MAX_FILE_BYTES`. `None` if there is no such file.
fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match rightkit_fs::open_read_nofollow(path, &rightkit_fs::ReadOptions::default()) {
        Ok(file) => file,
        Err(e) if e.is_not_found() => return Ok(None),
        Err(e) => return Err(Error::Io(e.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Io(e.to_string()))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Error::Format("accounts file too large"));
    }
    Ok(Some(bytes))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ItemDraft, KdfParams, SecretString};
    use std::collections::BTreeMap;

    const PASSWORD: &str = "correct horse";

    fn scratch(name: &str) -> Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!(
            "rk-accounts-{name}-{}",
            crate::secret::random_id("")?
        ));
        std::fs::create_dir_all(&dir).map_err(|e| Error::Io(e.to_string()))?;
        Ok(dir)
    }

    fn clear(dir: &Path) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                std::fs::remove_file(entry.path()).ok();
            }
        }
        std::fs::remove_dir(dir).ok();
    }

    fn item(collection: &str, kind: ItemKind) -> ItemDraft {
        ItemDraft {
            id: None,
            collection: collection.to_string(),
            kind,
            title: "Item".into(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: BTreeMap::from([("note".to_string(), SecretString::new("synthetic".into()))]),
            meta: None,
            keep_history: true,
        }
    }

    #[test]
    fn an_empty_folder_has_no_accounts() -> Result<()> {
        let dir = scratch("empty")?;
        let accounts = open(&dir)?;
        assert!(accounts.list().is_empty());
        assert!(accounts.default_id().is_none());
        clear(&dir);
        Ok(())
    }

    #[test]
    fn a_vault_file_is_listed_once_as_personal_and_keeps_its_id() -> Result<()> {
        let dir = scratch("first")?;
        Vault::create(
            &dir.join(FIRST_VAULT_FILE),
            PASSWORD,
            "Personal",
            KdfParams::minimum(),
        )?;
        let first = open(&dir)?;
        assert_eq!(first.list().len(), 1);
        let account = &first.list()[0];
        assert_eq!(account.name, "Personal");
        assert_eq!(account.file, FIRST_VAULT_FILE);
        assert_eq!(first.default_id(), Some(account.id.as_str()));
        let again = open(&dir)?;
        assert_eq!(again.list(), first.list());
        clear(&dir);
        Ok(())
    }

    #[test]
    fn add_rename_default_and_forget_persist_and_refuse_what_they_should() -> Result<()> {
        let dir = scratch("edit")?;
        let mut accounts = open(&dir)?;
        let work = accounts.add("Work", 5)?;
        assert_eq!(accounts.default_id(), Some(work.id.as_str()));
        assert!(accounts.add("  work ", 6).is_err());
        let home = accounts.add("Home", 7)?;
        assert_ne!(work.file, home.file);
        assert!(work.file.ends_with(VAULT_EXTENSION));
        assert!(accounts.forget(&work.id).is_err());
        accounts.set_default(&home.id)?;
        accounts.forget(&work.id)?;
        accounts.rename(&home.id, "Main")?;
        let reopened = open(&dir)?;
        assert_eq!(reopened.list().len(), 1);
        assert_eq!(reopened.list()[0].name, "Main");
        assert_eq!(reopened.default_id(), Some(home.id.as_str()));
        assert_eq!(reopened.path(&home.id)?, dir.join(&home.file));
        assert!(reopened.path("acct_missing").is_err());
        clear(&dir);
        Ok(())
    }

    #[test]
    fn forgetting_an_account_never_deletes_its_vault_file() -> Result<()> {
        let dir = scratch("forget")?;
        Vault::create(
            &dir.join(FIRST_VAULT_FILE),
            PASSWORD,
            "Personal",
            KdfParams::minimum(),
        )?;
        let mut accounts = open(&dir)?;
        let personal = accounts.list()[0].id.clone();
        let other = accounts.add("Other", 1)?;
        accounts.set_default(&other.id)?;
        accounts.forget(&personal)?;
        assert!(dir.join(FIRST_VAULT_FILE).is_file());
        assert_eq!(open(&dir)?.list().len(), 1);
        clear(&dir);
        Ok(())
    }

    #[test]
    fn a_listing_with_a_path_or_another_version_is_refused() -> Result<()> {
        let dir = scratch("bad")?;
        let path = dir.join(FILE_NAME);
        let escape = r#"{"version":1,"default":"acct_1","accounts":[{"id":"acct_1","name":"x","file":"../evil.rkpv","created_at":1}]}"#;
        std::fs::write(&path, escape).map_err(|e| Error::Io(e.to_string()))?;
        assert!(open(&dir).is_err());
        let newer = r#"{"version":2,"accounts":[]}"#;
        std::fs::write(&path, newer).map_err(|e| Error::Io(e.to_string()))?;
        assert!(open(&dir).is_err());
        clear(&dir);
        Ok(())
    }

    #[test]
    fn the_thirty_third_account_is_refused() -> Result<()> {
        let dir = scratch("limit")?;
        let mut accounts = open(&dir)?;
        for n in 0..MAX_ACCOUNTS {
            accounts.add(&format!("Account {n}"), 1)?;
        }
        assert!(accounts.add("One more", 1).is_err());
        assert_eq!(accounts.list().len(), MAX_ACCOUNTS);
        clear(&dir);
        Ok(())
    }

    #[test]
    fn defaults_must_name_existing_items_of_the_right_kind() -> Result<()> {
        let (mut vault, _) = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let collection = vault.collections()?.remove(0).id;
        let note = vault.save(item(&collection, ItemKind::Note), 1)?.id;
        let card = vault.save(item(&collection, ItemKind::Card), 2)?.id;
        assert_eq!(defaults(&vault)?, Defaults::default());
        let wrong_kind = Defaults {
            card: Some(note.clone()),
            ..Defaults::default()
        };
        assert!(set_defaults(&mut vault, &wrong_kind).is_err());
        let missing = Defaults {
            collection: Some("col_missing".into()),
            ..Defaults::default()
        };
        assert!(set_defaults(&mut vault, &missing).is_err());
        let chosen = Defaults {
            collection: Some(collection.clone()),
            card: Some(card.clone()),
            identity: None,
        };
        set_defaults(&mut vault, &chosen)?;
        assert_eq!(defaults(&vault)?, chosen);
        Ok(())
    }
}
