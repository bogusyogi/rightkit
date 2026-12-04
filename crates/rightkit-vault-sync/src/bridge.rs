//! The one place where the vault's revision ids and the sync log's ids meet.
//!
//! # Two id spaces
//!
//! `rightkit-password-vault` (wave 2) names a revision with a random id (`rev_` + 32 hex) that is sealed into the
//! ciphertext's binding before the ciphertext exists. This crate names a revision with a hash of the signed
//! operation (`SignedOp::revision`) and an operation by `op_id`. They cannot be the same string, so the host keeps a
//! [`RevisionMap`] between them, and this is the only table. [`crate::SyncClient`] owns it, fills it, checks it and
//! writes it into the [`crate::Snapshot`].
//!
//! # What binds what
//!
//! * A **put** carries the vault's `RevisionEnvelope::to_bytes` as its ciphertext. The signature over the
//!   ciphertext hash therefore signs the vault revision id, its parents and its epoch together with the sync
//!   operation. A local put binds at write time (`SyncClient::put_revision`); an operation from another device binds
//!   after the host imported its envelope (`SyncClient::bind_remote`).
//! * A sync operation's `key_epoch` must equal the envelope's epoch. Both calls above check it.
//! * The envelope's `parents` are **vault** ids and the operation's `parents` are **sync** revisions. Neither is
//!   rewritten; the map translates when the host needs the other space ([`RevisionMap::vault_parents`],
//!   [`RevisionMap::sync_parents`]).
//! * A **tombstone** has no ciphertext in this crate, so it carries no vault id. The vault makes its own tombstone
//!   revision on each device (`Vault::delete_at`); the tombstones are tied by the item and by the sync parents, not
//!   by a shared id. A tombstone is never bound.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::codec::valid_name;
use crate::error::{Error, Result};

/// One vault revision and the sync operation that carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionLink {
    /// The vault's revision id (`RevisionEnvelope::revision`).
    pub vault_revision: String,
    /// `SignedOp::revision` of the operation that carries it.
    pub sync_revision: String,
    /// `SignedOp::op_id` of that operation.
    pub op_id: String,
}

/// Vault revision id <-> sync revision and operation id. A vault revision is bound to exactly one sync revision and
/// the reverse; binding the same pair again is a no-op and anything else is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevisionMap {
    by_vault: BTreeMap<String, RevisionLink>,
    by_sync: BTreeMap<String, String>,
}

impl RevisionMap {
    pub fn new() -> RevisionMap {
        RevisionMap::default()
    }

    /// Rebuild from the links a snapshot holds. Refuses a set that binds one id twice.
    pub fn from_links(links: &[RevisionLink]) -> Result<RevisionMap> {
        let mut map = RevisionMap::default();
        for link in links {
            map.bind(&link.vault_revision, &link.sync_revision, &link.op_id)
                .map_err(|_| Error::BadSnapshot("revision links"))?;
        }
        Ok(map)
    }

    /// Every link, in vault revision order.
    pub fn links(&self) -> Vec<RevisionLink> {
        self.by_vault.values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.by_vault.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_vault.is_empty()
    }

    pub(crate) fn bind(
        &mut self,
        vault_revision: &str,
        sync_revision: &str,
        op_id: &str,
    ) -> Result<()> {
        if !valid_name(vault_revision) || !valid_name(sync_revision) || !valid_name(op_id) {
            return Err(Error::Invalid {
                what: "revision link",
                reason: "ids must be valid names",
            });
        }
        match (
            self.by_vault.get(vault_revision),
            self.by_sync.get(sync_revision),
        ) {
            (Some(link), Some(vault))
                if link.sync_revision == sync_revision
                    && link.op_id == op_id
                    && vault == vault_revision =>
            {
                Ok(())
            }
            (None, None) => {
                self.by_vault.insert(
                    vault_revision.to_string(),
                    RevisionLink {
                        vault_revision: vault_revision.to_string(),
                        sync_revision: sync_revision.to_string(),
                        op_id: op_id.to_string(),
                    },
                );
                self.by_sync
                    .insert(sync_revision.to_string(), vault_revision.to_string());
                Ok(())
            }
            _ => Err(Error::Refused(
                "a revision id is already bound to another revision",
            )),
        }
    }

    /// Forget the link of a sync revision (its operation was collected).
    pub(crate) fn forget_sync(&mut self, sync_revision: &str) {
        if let Some(vault) = self.by_sync.remove(sync_revision) {
            self.by_vault.remove(&vault);
        }
    }

    /// The sync revision that carries a vault revision.
    pub fn sync_revision(&self, vault_revision: &str) -> Option<&str> {
        self.by_vault
            .get(vault_revision)
            .map(|l| l.sync_revision.as_str())
    }

    /// The operation id that carries a vault revision.
    pub fn op_id(&self, vault_revision: &str) -> Option<&str> {
        self.by_vault.get(vault_revision).map(|l| l.op_id.as_str())
    }

    /// The vault revision a sync revision carries.
    pub fn vault_revision(&self, sync_revision: &str) -> Option<&str> {
        self.by_sync.get(sync_revision).map(String::as_str)
    }

    /// Translate sync parents into vault ids. `None` when any is unbound.
    pub fn vault_parents(&self, sync_parents: &[String]) -> Option<Vec<String>> {
        let mut out = Vec::with_capacity(sync_parents.len());
        for parent in sync_parents {
            out.push(self.vault_revision(parent)?.to_string());
        }
        out.sort();
        out.dedup();
        Some(out)
    }

    /// Translate vault parents into sync revisions. `None` when any is unbound.
    pub fn sync_parents(&self, vault_parents: &[String]) -> Option<Vec<String>> {
        let mut out = Vec::with_capacity(vault_parents.len());
        for parent in vault_parents {
            out.push(self.sync_revision(parent)?.to_string());
        }
        out.sort();
        out.dedup();
        Some(out)
    }
}
