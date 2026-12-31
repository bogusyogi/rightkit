//! The signed device roster (W3-01): an append-only, hash-chained log of enrollments and revocations.
//!
//! ```text
//! entry 1  Enroll  A   signed by A            (self-signed; A must be the pinned root)
//! entry 2  Enroll  B   signed by A and by B    (A approved after the short codes matched; B proved its key)
//! entry 3  Revoke  B   signed by A
//! ```
//!
//! A verifier holds the [`Roster`] it has accepted and applies each new entry with [`Roster::apply`]. An entry is
//! refused when it
//!
//! * is for another account, or the first one is not the pinned root device (`UntrustedRoot`);
//! * repeats a sequence number already applied (`RosterReplay`), contradicts one (`RosterFork`), or skips ahead
//!   (`RosterReordered`);
//! * does not carry the hash of the entry before it (`BrokenChain`);
//! * is signed by a device that is not in the roster (`UnknownSigner`) or was revoked earlier in it
//!   (`RevokedSigner`). The signer's key is the one the roster recorded, never one the entry carries;
//! * enrolls a device whose id is not derived from its keys, that is already present (even revoked: a revoked
//!   device comes back only as a new device with new keys), or that reuses another device's key;
//! * enrolls a device without a pairing transcript, or without the new device's own signature over the entry;
//! * revokes the last active device, or a device with other keys than it enrolled with.
//!
//! # Log position
//!
//! Every entry carries the signer's position in the operation log: `log_seq` and `log_link`, the chain link at
//! that sequence (see `client`). A device may author log operations only after the position of its enrollment
//! and up to the position of its revocation. The revoker signs where the log stood when it revoked, and every
//! client checks that link against its own chain, so a server cannot move a revoked device's late writes before
//! the revocation without a fork that every client that saw the revocation detects.
//!
//! # Trust root
//!
//! A [`Roster`] is created with the id of the root device. A device that created the account knows it; a new
//! device gets it from the Emergency Kit fingerprint or, when it is paired, from the pairing offer, where it is
//! bound into the short code. There is deliberately no constructor without a root: trusting the first entry the
//! server shows is how a server enrolls its own device.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::codec::{ct_eq, hex_32, hex_vec, sha256, valid_name, Enc, Hash, ZERO_HASH};
use crate::error::{Error, Result};
use crate::hybrid::SUITE_HYBRID;
use crate::identity::{verify, DeviceId, DeviceSigner};

/// Devices one account may hold, revoked ones not counted.
pub const MAX_DEVICES: usize = 32;

const SIGN_DOMAIN: &str = "rightkit-vault-sync/roster/2";
const HASH_DOMAIN: &str = "rightkit-vault-sync/roster-hash/2";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Enroll,
    Revoke,
}

/// The two nonces of the pairing that approved an enrollment (see `pairing`). They are signed with the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingProof {
    pub nonce_new: [u8; 16],
    pub nonce_approver: [u8; 16],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterEntry {
    /// The suite of the device keys named here ([`crate::hybrid::SUITE_HYBRID`]); any other value is refused.
    pub suite: u16,
    pub account: String,
    /// 1 for the first entry, then one more each.
    pub seq: u64,
    /// `hash()` of the previous entry; zeros for the first.
    #[serde(with = "hex_32")]
    pub prev_hash: Hash,
    pub action: Action,
    /// The device enrolled or revoked.
    pub device: DeviceId,
    #[serde(with = "hex_32")]
    pub sign_key: [u8; 32],
    pub enc_key: crate::hybrid::KemKey,
    /// The active device that signed this entry.
    pub signer: DeviceId,
    /// How much of the operation log the signer had verified, and the chain link there.
    pub log_seq: u64,
    #[serde(with = "hex_32")]
    pub log_link: Hash,
    /// Present on an enrollment approved by another device.
    pub pairing: Option<PairingProof>,
    #[serde(with = "hex_vec")]
    pub signature: Vec<u8>,
    /// The enrolled device's own signature over the same bytes: proof that it holds the key being enrolled.
    #[serde(default, with = "hex_vec")]
    pub subject_signature: Vec<u8>,
}

impl RosterEntry {
    /// The first entry of an account: `keys` enrolls itself.
    pub fn bootstrap(account: &str, keys: &impl AsRef<DeviceSigner>) -> RosterEntry {
        let keys = keys.as_ref();
        let mut entry = RosterEntry {
            suite: SUITE_HYBRID,
            account: account.to_string(),
            seq: 1,
            prev_hash: ZERO_HASH,
            action: Action::Enroll,
            device: keys.id().clone(),
            sign_key: keys.sign_public(),
            enc_key: keys.enc_public(),
            signer: keys.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: None,
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        entry.sign(keys);
        entry
    }

    /// Every field except the two signatures.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut e = Enc::new(SIGN_DOMAIN);
        e.u64(u64::from(self.suite));
        e.str(&self.account);
        e.u64(self.seq);
        e.bytes(&self.prev_hash);
        e.u8(match self.action {
            Action::Enroll => 1,
            Action::Revoke => 2,
        });
        e.str(self.device.as_str());
        e.bytes(&self.sign_key);
        e.bytes(self.enc_key.as_bytes());
        e.str(self.signer.as_str());
        e.u64(self.log_seq);
        e.bytes(&self.log_link);
        match &self.pairing {
            None => e.u8(0),
            Some(p) => {
                e.u8(1);
                e.bytes(&p.nonce_new);
                e.bytes(&p.nonce_approver);
            }
        }
        e.finish()
    }

    /// The chain hash: covers the signed bytes and both signatures, so altering any of them breaks the chain.
    pub fn hash(&self) -> Hash {
        let mut e = Enc::new(HASH_DOMAIN);
        e.bytes(&self.signing_bytes());
        e.bytes(&self.signature);
        e.bytes(&self.subject_signature);
        sha256(&e.finish())
    }

    /// Set the signer's signature. `keys` must be the signer's.
    pub fn sign(&mut self, keys: &impl AsRef<DeviceSigner>) {
        let keys = keys.as_ref();
        self.signature = keys.sign(&self.signing_bytes());
    }

    /// Set the enrolled device's own signature. `keys` must be the enrolled device's.
    pub fn countersign(&mut self, keys: &impl AsRef<DeviceSigner>) {
        let keys = keys.as_ref();
        self.subject_signature = keys.sign(&self.signing_bytes());
    }

    fn check_shape(&self) -> Result<()> {
        if !valid_name(&self.account) {
            return Err(Error::BadEntry("account id"));
        }
        if self.signature.len() != 64 {
            return Err(Error::BadEntry("signature length"));
        }
        if !self.subject_signature.is_empty() && self.subject_signature.len() != 64 {
            return Err(Error::BadEntry("subject signature length"));
        }
        Ok(())
    }
}

/// When and by whom a device was revoked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revocation {
    pub roster_seq: u64,
    pub log_seq: u64,
    pub by: DeviceId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRecord {
    pub id: DeviceId,
    pub sign_key: [u8; 32],
    pub enc_key: crate::hybrid::KemKey,
    pub enrolled_seq: u64,
    pub enrolled_log_seq: u64,
    pub revoked: Option<Revocation>,
}

/// What an accepted entry did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    Enrolled {
        device: DeviceId,
        seq: u64,
    },
    Revoked {
        device: DeviceId,
        by: DeviceId,
        seq: u64,
    },
}

/// Why a log operation's author is not allowed to have written it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthorFault {
    Unknown,
    BeforeEnrollment,
    AfterRevocation,
}

#[derive(Clone, Debug)]
pub struct Roster {
    account: String,
    root: DeviceId,
    entries: Vec<RosterEntry>,
    devices: BTreeMap<DeviceId, DeviceRecord>,
    head_hash: Hash,
}

impl Roster {
    /// An empty roster that accepts only `root` as its first device.
    pub fn new(account: &str, root: DeviceId) -> Roster {
        Roster {
            account: account.to_string(),
            root,
            entries: Vec::new(),
            devices: BTreeMap::new(),
            head_hash: ZERO_HASH,
        }
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub fn root(&self) -> &DeviceId {
        &self.root
    }

    pub fn head_seq(&self) -> u64 {
        self.entries.len() as u64
    }

    pub fn head_hash(&self) -> Hash {
        self.head_hash
    }

    pub fn entries(&self) -> &[RosterEntry] {
        &self.entries
    }

    pub fn entry(&self, seq: u64) -> Option<&RosterEntry> {
        let index = usize::try_from(seq.checked_sub(1)?).ok()?;
        self.entries.get(index)
    }

    pub fn device(&self, id: &DeviceId) -> Option<&DeviceRecord> {
        self.devices.get(id)
    }

    pub fn is_active(&self, id: &DeviceId) -> bool {
        self.devices.get(id).is_some_and(|d| d.revoked.is_none())
    }

    pub fn active(&self) -> impl Iterator<Item = &DeviceRecord> {
        self.devices.values().filter(|d| d.revoked.is_none())
    }

    pub fn active_ids(&self) -> Vec<DeviceId> {
        self.active().map(|d| d.id.clone()).collect()
    }

    /// May `device` have authored the log operation at `server_seq`? The window is after its enrollment position
    /// and up to its revocation position.
    pub fn author_fault(&self, device: &DeviceId, server_seq: u64) -> Option<AuthorFault> {
        let Some(record) = self.devices.get(device) else {
            return Some(AuthorFault::Unknown);
        };
        if server_seq <= record.enrolled_log_seq {
            return Some(AuthorFault::BeforeEnrollment);
        }
        match &record.revoked {
            Some(r) if server_seq > r.log_seq => Some(AuthorFault::AfterRevocation),
            _ => None,
        }
    }

    /// Verify `entry` against the roster and append it. On any error the roster is unchanged.
    pub fn apply(&mut self, entry: &RosterEntry) -> Result<Applied> {
        let applied = self.check(entry)?;
        self.commit(entry);
        Ok(applied)
    }

    /// The roster as it stood after entry `seq`, rebuilt (and so re-verified) from the entries.
    pub fn at(&self, seq: u64) -> Result<Roster> {
        let mut earlier = Roster::new(&self.account, self.root.clone());
        let take = usize::try_from(seq).unwrap_or(usize::MAX);
        for entry in self.entries.iter().take(take) {
            earlier.apply(entry)?;
        }
        Ok(earlier)
    }

    fn check(&self, e: &RosterEntry) -> Result<Applied> {
        if e.account != self.account {
            return Err(Error::WrongAccount);
        }
        let head = self.head_seq();
        if e.seq == 0 {
            return Err(Error::RosterReordered);
        }
        if e.seq <= head {
            return match self.entry(e.seq) {
                Some(stored) if stored.hash() == e.hash() => Err(Error::RosterReplay),
                Some(_) => Err(Error::RosterFork),
                None => Err(Error::RosterReordered),
            };
        }
        if e.seq != head + 1 {
            return Err(Error::RosterReordered);
        }
        if !ct_eq(&e.prev_hash, &self.head_hash) {
            return Err(Error::BrokenChain);
        }
        e.check_shape()?;
        if e.suite != SUITE_HYBRID {
            return Err(Error::BadEntry("unknown suite"));
        }
        if e.device != DeviceId::derive(&e.sign_key, &e.enc_key) {
            return Err(Error::DeviceIdMismatch);
        }
        let bytes = e.signing_bytes();

        if self.entries.is_empty() {
            if e.action != Action::Enroll || e.signer != e.device {
                return Err(Error::BadEntry("the first entry must be a self-enrollment"));
            }
            if e.device != self.root {
                return Err(Error::UntrustedRoot);
            }
            if e.pairing.is_some()
                || !e.subject_signature.is_empty()
                || e.log_seq != 0
                || e.log_link != ZERO_HASH
            {
                return Err(Error::BadEntry("the first entry carries extra fields"));
            }
            verify(&e.sign_key, &bytes, &e.signature)?;
            return Ok(Applied::Enrolled {
                device: e.device.clone(),
                seq: e.seq,
            });
        }

        let signer = self.devices.get(&e.signer).ok_or(Error::UnknownSigner)?;
        if signer.revoked.is_some() {
            return Err(Error::RevokedSigner);
        }
        verify(&signer.sign_key, &bytes, &e.signature)?;
        let last_log = self.entries.last().map_or(0, |x| x.log_seq);
        if e.log_seq < last_log {
            return Err(Error::LogPositionRegressed);
        }
        if e.log_seq == 0 && e.log_link != ZERO_HASH {
            return Err(Error::BadEntry("log link without a log position"));
        }

        match e.action {
            Action::Enroll => {
                if e.signer == e.device {
                    return Err(Error::BadEntry("a device cannot approve itself"));
                }
                if self.devices.contains_key(&e.device) {
                    return Err(Error::DuplicateDevice);
                }
                let reused = self
                    .devices
                    .values()
                    .any(|d| d.sign_key == e.sign_key || d.enc_key == e.enc_key);
                if reused {
                    return Err(Error::KeyReuse);
                }
                if self.active().count() >= MAX_DEVICES {
                    return Err(Error::TooManyDevices);
                }
                if e.pairing.is_none() {
                    return Err(Error::BadEntry("an enrollment needs a pairing transcript"));
                }
                verify(&e.sign_key, &bytes, &e.subject_signature)?;
                Ok(Applied::Enrolled {
                    device: e.device.clone(),
                    seq: e.seq,
                })
            }
            Action::Revoke => {
                let subject = self.devices.get(&e.device).ok_or(Error::UnknownDevice)?;
                if subject.revoked.is_some() {
                    return Err(Error::AlreadyRevoked);
                }
                if subject.sign_key != e.sign_key || subject.enc_key != e.enc_key {
                    return Err(Error::BadEntry("a revocation names other keys"));
                }
                if e.pairing.is_some() || !e.subject_signature.is_empty() {
                    return Err(Error::BadEntry("a revocation carries enrollment fields"));
                }
                if self.active().count() <= 1 {
                    return Err(Error::LastDevice);
                }
                Ok(Applied::Revoked {
                    device: e.device.clone(),
                    by: e.signer.clone(),
                    seq: e.seq,
                })
            }
        }
    }

    fn commit(&mut self, e: &RosterEntry) {
        match e.action {
            Action::Enroll => {
                self.devices.insert(
                    e.device.clone(),
                    DeviceRecord {
                        id: e.device.clone(),
                        sign_key: e.sign_key,
                        enc_key: e.enc_key.clone(),
                        enrolled_seq: e.seq,
                        enrolled_log_seq: e.log_seq,
                        revoked: None,
                    },
                );
            }
            Action::Revoke => {
                if let Some(record) = self.devices.get_mut(&e.device) {
                    record.revoked = Some(Revocation {
                        roster_seq: e.seq,
                        log_seq: e.log_seq,
                        by: e.signer.clone(),
                    });
                }
            }
        }
        self.head_hash = e.hash();
        self.entries.push(e.clone());
    }
}
