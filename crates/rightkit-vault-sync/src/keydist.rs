//! Key distribution: collection keys wrapped to each active device's X25519 key, and the rotation a revocation
//! demands.
//!
//! A [`KeyWrap`] is a sealed box (ephemeral X25519 to the recipient's roster key, HKDF-SHA256, XChaCha20-Poly1305)
//! **signed by the issuing device**. The signature is what matters: the recipient's encryption key is public, so
//! without it the server could wrap a key it chose, the device would adopt it, and every later write would be
//! encrypted to the server. A wrap is accepted only from a device that is active in the recipient's roster now.
//!
//! # Rotation on revoke
//!
//! A revoked device still holds every collection key it was given. When a revocation is applied, the [`KeyBook`]
//! marks every collection with a [`RotationDemand`]: the key epoch it must leave behind, the device revoked and the
//! device that revoked it. Writes to a marked collection are refused (`RotationRequired`) until a new epoch exists,
//! made locally by [`crate::SyncClient::rotate_collection`] or received in a wrap issued after the revocation. The
//! vault must then re-seal what it keeps under the new key; see the README for what the vault crate has to add.
//! Rotation stops the revoked device from reading new writes. It cannot stop it reading what it already copied, so
//! the credentials inside still need rotating at their services.

use std::collections::BTreeMap;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::codec::{
    ct_eq, hex_32, hex_encode, hex_vec, random_array, sha256, valid_name, Enc, Hash,
};
use crate::error::{Error, Result};
use crate::identity::{agree_ephemeral, ephemeral, verify, DeviceId, DeviceKeys};
use crate::roster::Roster;

const WRAP_DOMAIN: &str = "rightkit-vault-sync/wrap/1";
const SIGN_DOMAIN: &str = "rightkit-vault-sync/wrap-sig/1";
const KEY_ID_DOMAIN: &str = "rightkit-vault-sync/key-id/1";
const META_DOMAIN: &str = "rightkit-vault-sync/collection-meta/1";
const WRAP_INFO: &[u8] = b"rightkit-vault-sync/wrap/1 key";
const MAX_COLLECTION_NAME_BYTES: usize = 256;

/// Encrypted collection metadata (e.g. collection name) sealed under the collection key itself
/// with domain-separated AAD bound to `(account, collection, epoch)` (RP-C83).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionMetaEnvelope {
    #[serde(with = "hex_vec")]
    pub nonce: Vec<u8>,
    #[serde(with = "hex_vec")]
    pub sealed: Vec<u8>,
}

fn meta_aad(account: &str, collection: &str, epoch: u64) -> Vec<u8> {
    let mut e = Enc::new(META_DOMAIN);
    e.str(account);
    e.str(collection);
    e.u64(epoch);
    e.finish()
}

/// Encrypt a collection name under `key` for `(account, collection, epoch)`.
pub fn seal_collection_name(
    account: &str,
    collection: &str,
    epoch: u64,
    key: &[u8; 32],
    name: &str,
) -> Result<CollectionMetaEnvelope> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_COLLECTION_NAME_BYTES {
        return Err(Error::WrapInvalid("collection name length"));
    }
    let nonce = random_array::<24>()?;
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::BadKey)?;
    let aad = meta_aad(account, collection, epoch);
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: trimmed.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|_| Error::BadKey)?;
    Ok(CollectionMetaEnvelope {
        nonce: nonce.to_vec(),
        sealed,
    })
}

/// Decrypt a collection name sealed by [`seal_collection_name`].
pub fn open_collection_name(
    account: &str,
    collection: &str,
    epoch: u64,
    key: &[u8; 32],
    meta: &CollectionMetaEnvelope,
) -> Result<String> {
    let nonce: [u8; 24] = meta
        .nonce
        .as_slice()
        .try_into()
        .map_err(|_| Error::WrapInvalid("collection meta nonce"))?;
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::BadKey)?;
    let aad = meta_aad(account, collection, epoch);
    let plain = cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &meta.sealed,
                aad: &aad,
            },
        )
        .map_err(|_| Error::WrapInvalid("collection meta authentication"))?;
    let name = String::from_utf8(plain).map_err(|_| Error::WrapInvalid("collection meta utf8"))?;
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_COLLECTION_NAME_BYTES {
        return Err(Error::WrapInvalid("collection name length"));
    }
    Ok(trimmed.to_string())
}

/// A short public identifier of a key: 16 hex characters of a domain-separated hash. Safe to store server-side.
pub fn key_id(key: &[u8; 32]) -> String {
    let mut e = Enc::new(KEY_ID_DOMAIN);
    e.bytes(key);
    let digest = sha256(&e.finish());
    hex_encode(digest.get(..8).unwrap_or(&digest))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyWrap {
    pub account: String,
    pub collection: String,
    pub epoch: u64,
    pub key_id: String,
    pub recipient: DeviceId,
    pub issuer: DeviceId,
    /// The issuer's roster head when it wrapped.
    pub roster_seq: u64,
    #[serde(with = "hex_32")]
    pub eph_key: [u8; 32],
    #[serde(with = "hex_vec")]
    pub nonce: Vec<u8>,
    #[serde(with = "hex_vec")]
    pub sealed: Vec<u8>,
    /// Optional encrypted collection name sealed under the collection key (RP-C83).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<CollectionMetaEnvelope>,
    #[serde(with = "hex_vec")]
    pub signature: Vec<u8>,
}

impl KeyWrap {
    fn transcript(&self) -> Vec<u8> {
        let mut e = Enc::new(WRAP_DOMAIN);
        e.str(&self.account);
        e.str(&self.collection);
        e.u64(self.epoch);
        e.str(&self.key_id);
        e.str(self.recipient.as_str());
        e.str(self.issuer.as_str());
        e.u64(self.roster_seq);
        e.bytes(&self.eph_key);
        e.finish()
    }

    fn signed_bytes(&self) -> Vec<u8> {
        let mut e = Enc::new(SIGN_DOMAIN);
        e.bytes(&self.transcript());
        e.bytes(&self.nonce);
        e.bytes(&self.sealed);
        if let Some(meta) = &self.meta {
            e.bytes(&meta.nonce);
            e.bytes(&meta.sealed);
        }
        e.finish()
    }

    fn wrap_key(salt: &Hash, shared: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
        let mut out = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(&salt[..]), shared)
            .expand(WRAP_INFO, &mut out[..])
            .map_err(|_| Error::BadKey)?;
        Ok(out)
    }

    /// Wrap `key` for `recipient`, signed by `issuer`. Both must be active in `roster`.
    pub fn issue(
        issuer: &DeviceKeys,
        roster: &Roster,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
        recipient: &DeviceId,
    ) -> Result<KeyWrap> {
        KeyWrap::issue_inner(issuer, roster, collection, epoch, key, recipient, None)
    }

    /// Wrap `key` together with an encrypted collection name so adopting devices converge on the real name (RP-C83).
    pub fn issue_with_name(
        issuer: &DeviceKeys,
        roster: &Roster,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
        recipient: &DeviceId,
        name: &str,
    ) -> Result<KeyWrap> {
        let meta = seal_collection_name(roster.account(), collection, epoch, key, name)?;
        KeyWrap::issue_inner(
            issuer,
            roster,
            collection,
            epoch,
            key,
            recipient,
            Some(meta),
        )
    }

    fn issue_inner(
        issuer: &DeviceKeys,
        roster: &Roster,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
        recipient: &DeviceId,
        meta: Option<CollectionMetaEnvelope>,
    ) -> Result<KeyWrap> {
        if !valid_name(collection) || epoch == 0 {
            return Err(Error::WrapInvalid("collection or epoch"));
        }
        if !roster.is_active(issuer.id()) {
            return Err(Error::NotEnrolled);
        }
        let record = roster
            .device(recipient)
            .filter(|d| d.revoked.is_none())
            .ok_or(Error::UnknownDevice)?;
        let (secret, eph_key) = ephemeral()?;
        let shared = agree_ephemeral(&secret, &record.enc_key)?;
        let mut wrap = KeyWrap {
            account: roster.account().to_string(),
            collection: collection.to_string(),
            epoch,
            key_id: key_id(key),
            recipient: recipient.clone(),
            issuer: issuer.id().clone(),
            roster_seq: roster.head_seq(),
            eph_key,
            nonce: Vec::new(),
            sealed: Vec::new(),
            meta,
            signature: Vec::new(),
        };
        let salt = sha256(&wrap.transcript());
        let wrap_key = KeyWrap::wrap_key(&salt, shared.as_bytes())?;
        let nonce = random_array::<24>()?;
        let cipher = XChaCha20Poly1305::new_from_slice(&wrap_key[..]).map_err(|_| Error::BadKey)?;
        wrap.sealed = cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &key[..],
                    aad: &salt,
                },
            )
            .map_err(|_| Error::BadKey)?;
        wrap.nonce = nonce.to_vec();
        wrap.signature = issuer.sign(&wrap.signed_bytes());
        Ok(wrap)
    }

    /// Did a device of `roster`, active or revoked, sign this wrap for this account?
    pub(crate) fn is_from_member(&self, roster: &Roster) -> bool {
        self.account == roster.account()
            && roster.device(&self.issuer).is_some_and(|issuer| {
                verify(&issuer.sign_key, &self.signed_bytes(), &self.signature).is_ok()
            })
    }

    /// Verify the wrap against `roster` and open it with `me`. The issuer must be active in `roster` now.
    pub fn open(&self, me: &DeviceKeys, roster: &Roster) -> Result<Zeroizing<[u8; 32]>> {
        if self.account != roster.account() {
            return Err(Error::WrapInvalid("another account"));
        }
        if self.recipient != *me.id() {
            return Err(Error::WrapInvalid("not addressed to this device"));
        }
        if self.epoch == 0 || !valid_name(&self.collection) {
            return Err(Error::WrapInvalid("collection or epoch"));
        }
        let issuer = roster
            .device(&self.issuer)
            .ok_or(Error::WrapInvalid("the issuer is not in the roster"))?;
        if issuer.revoked.is_some() {
            return Err(Error::WrapInvalid("the issuer is revoked"));
        }
        verify(&issuer.sign_key, &self.signed_bytes(), &self.signature)
            .map_err(|_| Error::WrapInvalid("signature"))?;
        let nonce: [u8; 24] = self
            .nonce
            .as_slice()
            .try_into()
            .map_err(|_| Error::WrapInvalid("nonce"))?;
        let shared = me.agree(&self.eph_key)?;
        let salt = sha256(&self.transcript());
        let wrap_key = KeyWrap::wrap_key(&salt, shared.as_bytes())?;
        let cipher = XChaCha20Poly1305::new_from_slice(&wrap_key[..]).map_err(|_| Error::BadKey)?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    &XNonce::from(nonce),
                    Payload {
                        msg: &self.sealed,
                        aad: &salt,
                    },
                )
                .map_err(|_| Error::WrapInvalid("does not open"))?,
        );
        let mut key = Zeroizing::new([0u8; 32]);
        if plain.len() != 32 {
            return Err(Error::WrapInvalid("key length"));
        }
        key.copy_from_slice(&plain);
        if key_id(&key) != self.key_id {
            return Err(Error::WrapInvalid("key id"));
        }
        Ok(key)
    }

    /// Open both the collection key and (when present) its encrypted collection name (RP-C83).
    pub fn open_with_name(
        &self,
        me: &DeviceKeys,
        roster: &Roster,
    ) -> Result<(Zeroizing<[u8; 32]>, Option<String>)> {
        let key = self.open(me, roster)?;
        let name = match &self.meta {
            Some(meta) => Some(open_collection_name(
                &self.account,
                &self.collection,
                self.epoch,
                &key,
                meta,
            )?),
            None => None,
        };
        Ok((key, name))
    }
}

/// A collection that must move to a new key epoch because a device that held its keys was revoked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotationDemand {
    pub collection: String,
    /// The epoch to leave behind: the revoked device holds it.
    pub from_epoch: u64,
    pub revoked: DeviceId,
    /// The device that revoked it, which is the natural one to rotate.
    pub revoked_by: DeviceId,
    /// The roster entry of the revocation.
    pub roster_seq: u64,
}

#[derive(Clone)]
struct CollectionKeys {
    keys: BTreeMap<u64, Zeroizing<[u8; 32]>>,
    current: u64,
    demand: Option<RotationDemand>,
}

/// The part of a [`KeyBook`] that is not key material, for the host to persist next to the snapshot. The keys
/// themselves belong in the vault, sealed; the host hands them back with `SyncClient::load_collection_key`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBookMeta {
    /// Every revocation seen: (revoked, revoked_by, roster_seq).
    pub revocations: Vec<(DeviceId, DeviceId, u64)>,
    pub demands: Vec<RotationDemand>,
}

/// The collection keys this device holds, by epoch, and the rotations still owed.
#[derive(Clone, Default)]
pub struct KeyBook {
    collections: BTreeMap<String, CollectionKeys>,
    /// Decrypted or locally known collection names (RP-C83), never persisted in plaintext outside the vault.
    names: BTreeMap<String, String>,
    /// Every revocation seen: (revoked, revoked_by, roster_seq).
    revocations: Vec<(DeviceId, DeviceId, u64)>,
    /// Demands restored from a snapshot, waiting for their collection's key to be loaded.
    restored: BTreeMap<String, RotationDemand>,
}

impl KeyBook {
    pub fn meta(&self) -> KeyBookMeta {
        let mut demands = self.demands();
        demands.extend(self.restored.values().cloned());
        KeyBookMeta {
            revocations: self.revocations.clone(),
            demands,
        }
    }

    pub(crate) fn from_meta(meta: &KeyBookMeta) -> KeyBook {
        KeyBook {
            collections: BTreeMap::new(),
            names: BTreeMap::new(),
            revocations: meta.revocations.clone(),
            restored: meta
                .demands
                .iter()
                .map(|d| (d.collection.clone(), d.clone()))
                .collect(),
        }
    }

    /// Record the human-readable name for a collection so wraps issued for it include sealed metadata (RP-C83).
    pub fn set_collection_name(&mut self, collection: &str, name: &str) {
        if !name.is_empty() {
            self.names.insert(collection.to_string(), name.to_string());
        }
    }

    /// The decrypted or locally recorded name for `collection`, if known (RP-C83).
    pub fn collection_name(&self, collection: &str) -> Option<&str> {
        self.names.get(collection).map(String::as_str)
    }

    /// Load a key the host kept (after a restart). A rotation that was owed when the snapshot was taken stays owed
    /// until a newer epoch is loaded or made.
    pub(crate) fn load(&mut self, collection: &str, epoch: u64, key: &[u8; 32]) -> Result<()> {
        self.register(collection, epoch, key, true)?;
        if let Some(demand) = self.restored.get(collection).cloned() {
            if epoch > demand.from_epoch {
                self.restored.remove(collection);
            } else if let Some(entry) = self.collections.get_mut(collection) {
                if entry.current <= demand.from_epoch {
                    entry.demand = Some(demand);
                    self.restored.remove(collection);
                }
            }
        }
        Ok(())
    }

    /// The newest epoch of `collection`, if this device holds a key for it.
    pub fn current_epoch(&self, collection: &str) -> Option<u64> {
        self.collections.get(collection).map(|c| c.current)
    }

    /// The key of one epoch, for the vault to open older revisions.
    pub fn key(&self, collection: &str, epoch: u64) -> Option<&[u8; 32]> {
        self.collections
            .get(collection)
            .and_then(|c| c.keys.get(&epoch))
            .map(|k| &**k)
    }

    pub fn epochs(&self, collection: &str) -> Vec<u64> {
        self.collections
            .get(collection)
            .map(|c| c.keys.keys().copied().collect())
            .unwrap_or_default()
    }

    pub fn collections(&self) -> Vec<String> {
        self.collections.keys().cloned().collect()
    }

    /// Rotations still owed.
    pub fn demands(&self) -> Vec<RotationDemand> {
        self.collections
            .values()
            .filter_map(|c| c.demand.clone())
            .collect()
    }

    /// The epoch a write must use, or why it may not write.
    pub(crate) fn writable_epoch(&self, collection: &str) -> Result<u64> {
        let entry = self
            .collections
            .get(collection)
            .ok_or(Error::UnknownCollection)?;
        if entry.demand.is_some() {
            return Err(Error::RotationRequired(collection.to_string()));
        }
        Ok(entry.current)
    }

    /// Add a key this device holds itself (it made the collection or rotated it).
    pub(crate) fn register(
        &mut self,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
        clears_demand: bool,
    ) -> Result<()> {
        if !valid_name(collection) || epoch == 0 {
            return Err(Error::WrapInvalid("collection or epoch"));
        }
        let entry = self
            .collections
            .entry(collection.to_string())
            .or_insert_with(|| CollectionKeys {
                keys: BTreeMap::new(),
                current: 0,
                demand: None,
            });
        if let Some(existing) = entry.keys.get(&epoch) {
            if !ct_eq(&existing[..], key) {
                return Err(Error::WrapInvalid(
                    "a different key already holds this epoch",
                ));
            }
        } else {
            entry.keys.insert(epoch, Zeroizing::new(*key));
        }
        if epoch > entry.current {
            entry.current = epoch;
        }
        if clears_demand {
            if let Some(d) = &entry.demand {
                if epoch > d.from_epoch {
                    entry.demand = None;
                }
            }
        }
        Ok(())
    }

    /// A revocation was applied: every collection this device holds now owes a rotation.
    pub(crate) fn note_revocation(&mut self, revoked: &DeviceId, by: &DeviceId, roster_seq: u64) {
        if self.revocations.iter().any(|(d, _, _)| d == revoked) {
            return;
        }
        self.revocations
            .push((revoked.clone(), by.clone(), roster_seq));
        for (collection, entry) in &mut self.collections {
            entry.demand = Some(RotationDemand {
                collection: collection.clone(),
                from_epoch: entry.current,
                revoked: revoked.clone(),
                revoked_by: by.clone(),
                roster_seq,
            });
        }
    }

    /// Verify and adopt a wrap addressed to this device. `Ok(true)` when it added a key.
    pub(crate) fn accept(
        &mut self,
        me: &DeviceKeys,
        roster: &Roster,
        wrap: &KeyWrap,
    ) -> Result<bool> {
        let (key, name) = wrap.open_with_name(me, roster)?;
        if let Some(name) = name {
            if !name.is_empty() {
                self.names.insert(wrap.collection.clone(), name);
            }
        }
        let known = self
            .collections
            .get(&wrap.collection)
            .and_then(|c| c.keys.get(&wrap.epoch));
        if let Some(existing) = known {
            return if ct_eq(&existing[..], &key[..]) {
                Ok(false)
            } else {
                Err(Error::WrapInvalid(
                    "a different key already holds this epoch",
                ))
            };
        }
        self.register(&wrap.collection, wrap.epoch, &key, false)?;
        let revocations = self.revocations.clone();
        if let Some(entry) = self.collections.get_mut(&wrap.collection) {
            // A wrap issued after a revocation settles that revocation's demand.
            if let Some(d) = &entry.demand {
                if wrap.epoch > d.from_epoch && wrap.roster_seq >= d.roster_seq {
                    entry.demand = None;
                }
            }
            // A wrap issued before a revocation was issued while the revoked device could still read it.
            if entry.demand.is_none() && wrap.epoch == entry.current {
                if let Some((revoked, by, seq)) = revocations
                    .iter()
                    .find(|(_, _, seq)| wrap.roster_seq < *seq)
                {
                    entry.demand = Some(RotationDemand {
                        collection: wrap.collection.clone(),
                        from_epoch: entry.current,
                        revoked: revoked.clone(),
                        revoked_by: by.clone(),
                        roster_seq: *seq,
                    });
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use crate::codec::ZERO_HASH;
    use crate::roster::{Action, PairingProof, RosterEntry};

    fn two_device_roster() -> Option<(DeviceKeys, DeviceKeys, Roster)> {
        let root = DeviceKeys::generate().ok()?;
        let peer = DeviceKeys::generate().ok()?;
        let e1 = RosterEntry::bootstrap("acct_meta", &root);
        let mut roster = Roster::new("acct_meta", root.id().clone());
        roster.apply(&e1).ok()?;
        let mut e2 = RosterEntry {
            account: "acct_meta".to_string(),
            seq: 2,
            prev_hash: roster.head_hash(),
            action: Action::Enroll,
            device: peer.id().clone(),
            sign_key: peer.sign_public(),
            enc_key: peer.enc_public(),
            signer: root.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [1u8; 16],
                nonce_approver: [2u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        e2.sign(&root);
        e2.countersign(&peer);
        roster.apply(&e2).ok()?;
        Some((root, peer, roster))
    }

    #[test]
    fn collection_metadata_round_trips_and_rejects_tamper_or_strip() {
        let setup = two_device_roster();
        assert!(setup.is_some());
        let Some((issuer, recipient, roster)) = setup else {
            return;
        };
        let key = [0x42u8; 32];
        let wrap = KeyWrap::issue_with_name(
            &issuer,
            &roster,
            "col_work",
            1,
            &key,
            recipient.id(),
            "Work Credentials",
        );
        assert!(wrap.is_ok());
        let wrap = match wrap {
            Ok(w) => w,
            Err(_) => return,
        };

        // Authentic open recovers both key and exact encrypted name.
        let opened = wrap.open_with_name(&recipient, &roster);
        assert!(opened.is_ok());
        if let Ok((k, name)) = opened {
            assert_eq!(*k, key);
            assert_eq!(name.as_deref(), Some("Work Credentials"));
        }

        // Adversarial 1: tampering with meta ciphertext fails signature verification.
        let mut tampered = wrap.clone();
        if let Some(m) = tampered.meta.as_mut() {
            if let Some(first) = m.sealed.first_mut() {
                *first ^= 0xff;
            }
        }
        assert!(tampered.open_with_name(&recipient, &roster).is_err());

        // Adversarial 2: stripping meta (downgrade to nameless wrap) fails signature verification.
        let mut stripped = wrap.clone();
        stripped.meta = None;
        assert!(stripped.open_with_name(&recipient, &roster).is_err());

        // Adversarial 3: cross-collection/cross-epoch AAD binding rejects replaying meta under another collection or epoch.
        if let Some(meta) = &wrap.meta {
            assert!(open_collection_name("acct_meta", "col_other", 1, &key, meta).is_err());
            assert!(open_collection_name("acct_meta", "col_work", 2, &key, meta).is_err());
            assert!(open_collection_name("acct_other", "col_work", 1, &key, meta).is_err());
        }

        // Adversarial 4: empty or oversized collection names are refused at seal time.
        assert!(seal_collection_name("acct_meta", "col_work", 1, &key, "").is_err());
        assert!(seal_collection_name("acct_meta", "col_work", 1, &key, &"x".repeat(257)).is_err());

        // Backward compatibility: legacy wrap without meta opens cleanly with name = None.
        let legacy = KeyWrap::issue(&issuer, &roster, "col_legacy", 1, &key, recipient.id());
        assert!(legacy.is_ok());
        if let Ok(legacy) = legacy {
            let opened_legacy = legacy.open_with_name(&recipient, &roster);
            assert!(opened_legacy.is_ok());
            if let Ok((_, name)) = opened_legacy {
                assert_eq!(name, None);
            }
        }

        // KeyBook::accept stores the authenticated decrypted name for adopting devices.
        let mut book = KeyBook::default();
        assert_eq!(book.accept(&recipient, &roster, &wrap), Ok(true));
        assert_eq!(book.collection_name("col_work"), Some("Work Credentials"));
    }
}
