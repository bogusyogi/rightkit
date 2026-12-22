//! The owner's signed revocation list.
//!
//! ```text
//! SignedList = Signed { format: "rightpass-workload-revocations/1", body: <List as JSON text>, ... }
//! List       = { issuer (device id), seq, issued_at, revoked: [ { id, at, until } ] }
//! ```
//!
//! `seq` only goes up: a broker refuses a list whose `seq` is below the one it holds, so a host that serves an old list
//! cannot un-revoke a workload. `until` is the revoked credential's own expiry (plus a day), so the owner can drop an
//! entry once the credential it names could no longer be used anyway.
//!
//! A host can still withhold a newer list. The bound on that is the credential's expiry, and, when the operator
//! configured an online source, the credential's offline grace (`gate`).
use serde::{Deserialize, Serialize};

use crate::signed::Signed;
use crate::text::is_ident;
use rightkit_vault_sync::DeviceKeys;

/// The `format` of a signed list.
pub const REVOCATION_FORMAT: &str = "rightpass-workload-revocations/1";

/// The most entries a list carries.
pub const MAX_ENTRIES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The revoked credential's id.
    pub id: String,
    /// When the owner revoked it.
    pub at: u64,
    /// After this time the entry may be dropped.
    pub until: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    pub issuer: String,
    pub seq: u64,
    pub issued_at: u64,
    pub revoked: Vec<Entry>,
}

impl List {
    /// The list nothing is on.
    pub fn empty(issuer: &str) -> List {
        List {
            issuer: issuer.to_string(),
            seq: 0,
            issued_at: 0,
            revoked: Vec::new(),
        }
    }

    pub fn is_revoked(&self, id: &str) -> bool {
        self.revoked.iter().any(|entry| entry.id == id)
    }

    /// Signs this list with the owner's issuer key.
    pub fn to_signed(&self, issuer: &DeviceKeys) -> Result<Signed, &'static str> {
        if self.revoked.len() > MAX_ENTRIES {
            return Err("the revocation list is too long");
        }
        let body =
            serde_json::to_string(self).map_err(|_| "the revocation list could not be encoded")?;
        Ok(Signed::sign(REVOCATION_FORMAT, body, issuer))
    }

    /// Reads a signed list: the pinned signer, the signature, the issuer id and the structure are all checked.
    pub fn open(signed: &Signed, pinned: &[u8; 32], issuer_id: &str) -> Result<List, &'static str> {
        let text = signed.verify(REVOCATION_FORMAT, pinned)?;
        let list: List =
            serde_json::from_str(text).map_err(|_| "the revocation list is not readable")?;
        if list.issuer != issuer_id {
            return Err("the revocation list is for another owner");
        }
        if list.revoked.len() > MAX_ENTRIES || !list.revoked.iter().all(|e| is_ident(&e.id, 64)) {
            return Err("the revocation list is not valid");
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_round_trips_and_answers_for_its_entries() {
        let owner = DeviceKeys::generate().unwrap();
        let issuer = owner.id().as_str().to_string();
        let mut list = List::empty(&issuer);
        list.seq = 3;
        list.revoked.push(Entry {
            id: "wl_one".to_string(),
            at: 10,
            until: 20,
        });
        let signed = list.to_signed(&owner).unwrap();
        let read = List::open(&signed, &owner.sign_public(), &issuer).unwrap();
        assert_eq!(read, list);
        assert!(read.is_revoked("wl_one"));
        assert!(!read.is_revoked("wl_two"));
    }

    #[test]
    fn a_list_for_another_owner_or_signed_by_another_key_is_refused() {
        let owner = DeviceKeys::generate().unwrap();
        let other = DeviceKeys::generate().unwrap();
        let list = List::empty(owner.id().as_str());
        let signed = list.to_signed(&owner).unwrap();
        assert!(List::open(&signed, &other.sign_public(), owner.id().as_str()).is_err());
        assert!(List::open(&signed, &owner.sign_public(), other.id().as_str()).is_err());
    }
}
