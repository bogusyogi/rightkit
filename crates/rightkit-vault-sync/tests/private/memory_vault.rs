//! An unlocked vault in memory for this crate's own tests: the two things the sync code relies on are real here. A header
//! opens only under the password or root key that made it, and a failed write leaves everything as it was.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::account_device::BrowserVault;
use crate::codec::{hex_decode, hex_encode, random_array, sha256};
use crate::error::{Error, Result};
use crate::header::Header;
use crate::header_sync::HeaderVault;

#[derive(Clone)]
pub(crate) struct MemoryVault {
    account: String,
    root: [u8; 32],
    /// The header as the vault file writes it.
    file: Value,
    local: BTreeMap<String, Vec<u8>>,
    replaced: Vec<[u8; 32]>,
    pub(crate) pending: bool,
    pub(crate) fail_writes_of: Option<&'static str>,
    pub(crate) keys: BTreeMap<(String, u64), [u8; 32]>,
}

fn tag(key: &[u8], what: &[u8]) -> [u8; 32] {
    sha256(&[key, what].concat())
}

/// The root key under the password: the key masked, and a tag only the right password gives.
fn wrap(password: &str, salt: &str, root: &[u8; 32]) -> String {
    let mask = tag(password.as_bytes(), salt.as_bytes());
    let mut out: Vec<u8> = root.iter().zip(mask).map(|(a, b)| a ^ b).collect();
    out.extend_from_slice(&tag(&mask, root)[..16]);
    hex_encode(&out)
}

/// The fields the integrity value covers.
fn covered(file: &Value) -> Vec<u8> {
    format!("{}{}{}", file["account"], file["salt"], file["root_key"]).into_bytes()
}

impl MemoryVault {
    pub(crate) fn new(account: &str, password: &str, root: [u8; 32]) -> Result<MemoryVault> {
        let mut vault = MemoryVault {
            account: account.to_string(),
            root,
            file: Value::Null,
            local: BTreeMap::new(),
            replaced: Vec::new(),
            pending: false,
            fail_writes_of: None,
            keys: BTreeMap::new(),
        };
        vault.file = vault.header_under(password)?;
        Ok(vault)
    }

    fn header_under(&self, password: &str) -> Result<Value> {
        let salt = hex_encode(&random_array::<16>()?);
        let mut file = json!({
            "format": "rightkit-password-vault/3", "suite": 1, "account": self.account,
            "kdf": { "memory_kib": 8, "iterations": 1, "lanes": 1 }, "salt": salt,
            "root_key": { "n": "00".repeat(24), "c": wrap(password, &salt, &self.root) },
        });
        let seal = hex_encode(&tag(&self.root, &covered(&file)));
        file["integrity"] = json!({ "n": "00".repeat(24), "c": seal });
        Ok(file)
    }

    pub(crate) fn change_password(&mut self, new: &str) -> Result<()> {
        let old = Header::from_file(&self.skeleton_bytes()?).ok_or(Error::BadKey)?;
        self.replaced.push(old.fingerprint());
        self.file = self.header_under(new)?;
        Ok(())
    }

    pub(crate) fn opens(&self, password: &str) -> bool {
        let salt = self.file["salt"].as_str().unwrap_or_default();
        self.file["root_key"]["c"] == wrap(password, salt, &self.root)
    }

    /// Everything the file holds, to tell that nothing was written.
    pub(crate) fn bytes(&self) -> String {
        format!("{}{:?}", self.file, self.local)
    }
}

impl HeaderVault for MemoryVault {
    fn account(&self) -> &str {
        &self.account
    }

    fn password_change_pending(&self) -> bool {
        self.pending
    }

    fn skeleton_bytes(&self) -> Result<Vec<u8>> {
        Ok(self.file.to_string().into_bytes())
    }

    fn local_record(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        Ok(self.local.get(name).cloned().map(Zeroizing::new))
    }

    fn set_local_record(&mut self, name: &str, record: Option<&[u8]>) -> Result<()> {
        if self.fail_writes_of == Some(name) {
            return Err(Error::BadKey);
        }
        match record {
            Some(record) => self.local.insert(name.to_string(), record.to_vec()),
            None => self.local.remove(name),
        };
        Ok(())
    }

    fn replaced_headers(&self) -> Result<Vec<[u8; 32]>> {
        Ok(self.replaced.clone())
    }

    fn export_root_key(&self) -> Result<Zeroizing<[u8; 32]>> {
        Ok(Zeroizing::new(self.root))
    }

    fn adopt_header(&mut self, skeleton: &[u8], root: &[u8; 32]) -> Result<()> {
        let file: Value = serde_json::from_slice(skeleton).map_err(|_| Error::BadKey)?;
        let seal = file["integrity"]["c"].as_str().and_then(hex_decode);
        if file["account"] != self.account || seal != Some(tag(root, &covered(&file)).to_vec()) {
            return Err(Error::BadKey);
        }
        self.root = *root;
        self.file = file;
        Ok(())
    }

    fn forget_password_keys(&mut self) -> Result<()> {
        Ok(())
    }

    fn in_one_write(
        &mut self,
        work: &mut dyn FnMut(&mut dyn HeaderVault) -> Result<()>,
    ) -> Result<()> {
        let before = self.clone();
        let done = work(self);
        if done.is_err() {
            *self = before;
        }
        done
    }
}

impl BrowserVault for MemoryVault {
    fn account(&self) -> &str {
        &self.account
    }

    fn export_root_key(&self) -> Result<Zeroizing<[u8; 32]>> {
        Ok(Zeroizing::new(self.root))
    }

    fn adopt_collection(&mut self, id: &str, _: &str, epoch: u64, key: &[u8; 32]) -> Result<()> {
        self.import_collection_key(id, epoch, key)
    }

    fn import_collection_key(&mut self, id: &str, epoch: u64, key: &[u8; 32]) -> Result<()> {
        self.keys.insert((id.to_string(), epoch), *key);
        Ok(())
    }
}
