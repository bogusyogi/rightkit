//! The recovery code as a device of the account.
//!
//! A person who has lost every device holds the password and the recovery code. The code signs in to
//! the server (`recovery`), and the password opens the vault's root key. What is still missing is a
//! device that may enroll the new one and to which the collection keys are wrapped. This module makes that device out
//! of the code and the root key together, so neither the code alone nor a device that once knew the root key can act
//! as it.
//!
//! ```text
//! ikm   = Enc.bytes(canonical code) || Enc.bytes(root key)
//! seed  = HKDF-SHA256(salt = none, ikm, info = str(domain) || str(account))
//!         domain = "rightkit-vault-sync/recovery-device/1 sign" for Ed25519, "... enc" for X-Wing
//! ```
//!
//! It is an ordinary entry of the roster: a member enrolls it, key wraps go to it as to every active device, and
//! replacing the code revokes it, which owes every collection a new key. Its pairing proof is a fixed value
//! ([`PairingProof::RECOVERY`]) that a real pairing, whose nonces are random, does not produce, so every device can show
//! it as what it is. One use enrolls one device; that device then revokes it and enrolls the next code's.
//!
//! No primitive is new: the same HKDF, Ed25519 and X-Wing as the rest of the crate. It has had no specialist review.
use std::collections::BTreeSet;

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::client::SyncClient;
use crate::codec::{valid_name, Enc, ZERO_HASH};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceKeys};
use crate::keydist::KeyWrap;
use crate::recovery::canonicalize;
use crate::roster::{Action, PairingProof, Roster, RosterEntry};

const SIGN_DOMAIN: &str = "rightkit-vault-sync/recovery-device/1 sign";
const ENC_DOMAIN: &str = "rightkit-vault-sync/recovery-device/1 enc";

impl PairingProof {
    /// Marks the enrollment of a recovery device.
    pub const RECOVERY: PairingProof = PairingProof {
        nonce_new: *b"recovery-device\0",
        nonce_approver: *b"recovery-device\0",
    };
}

impl Roster {
    /// Is `device` a recovery code's device? Read from its signed enrollment.
    pub fn is_recovery(&self, device: &DeviceId) -> bool {
        self.device(device)
            .and_then(|record| self.entry(record.enrolled_seq))
            .is_some_and(|entry| entry.pairing == Some(PairingProof::RECOVERY))
    }

    /// The active recovery devices: one, when a recovery code is set up.
    pub fn recovery_devices(&self) -> Vec<DeviceId> {
        self.active_ids()
            .into_iter()
            .filter(|id| self.is_recovery(id))
            .collect()
    }
}

/// The device keys of one recovery code for one account and root key.
pub fn recovery_device_keys(code: &str, root_key: &[u8; 32], account: &str) -> Result<DeviceKeys> {
    let (sign, enc) = recovery_device_seeds(code, root_key, account)?;
    DeviceKeys::from_seeds(&sign, &enc)
}

/// One 32-byte key seed, cleared when dropped.
pub type Seed = Zeroizing<[u8; 32]>;

/// The signing and encryption seeds of those keys, for a host that must keep them sealed until a recovery it began is
/// finished.
pub fn recovery_device_seeds(
    code: &str,
    root_key: &[u8; 32],
    account: &str,
) -> Result<(Seed, Seed)> {
    if !valid_name(account) {
        return Err(Error::Invalid {
            what: "account",
            reason: "is not a valid account id",
        });
    }
    let code = canonicalize(code)?;
    // Sized once: a buffer that grows would leave a copy of the key behind.
    let mut ikm = Zeroizing::new(Vec::with_capacity(16 + code.len() + root_key.len()));
    for part in [code.as_bytes(), &root_key[..]] {
        ikm.extend_from_slice(&(part.len() as u64).to_be_bytes());
        ikm.extend_from_slice(part);
    }
    let kdf = Hkdf::<Sha256>::new(None, &ikm);
    let seed = |domain: &str| -> Result<Zeroizing<[u8; 32]>> {
        let mut info = Enc::new(domain);
        info.str(account);
        let mut out = Zeroizing::new([0u8; 32]);
        kdf.expand(&info.finish(), &mut out[..])
            .map_err(|_| Error::BadKey)?;
        Ok(out)
    };
    Ok((seed(SIGN_DOMAIN)?, seed(ENC_DOMAIN)?))
}

pub(crate) fn enrollment(
    roster: &Roster,
    signer: &DeviceKeys,
    subject: &DeviceKeys,
    log: (u64, crate::codec::Hash),
    pairing: PairingProof,
) -> RosterEntry {
    let mut entry = RosterEntry {
        suite: crate::hybrid::SUITE_HYBRID,
        account: roster.account().to_string(),
        seq: roster.head_seq() + 1,
        prev_hash: roster.head_hash(),
        action: Action::Enroll,
        device: subject.id().clone(),
        sign_key: subject.sign_public(),
        enc_key: subject.enc_public(),
        signer: signer.id().clone(),
        log_seq: log.0,
        log_link: log.1,
        pairing: Some(pairing),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    entry.countersign(subject);
    entry.sign(signer);
    entry
}

/// The entry with which a recovery code enrolls `new`. `roster` must have been replayed from the root device the
/// Emergency Kit names. It is refused here, before anything is sent, when the code is not an active recovery device.
pub fn enroll_with_recovery(
    roster: &Roster,
    recovery: &DeviceKeys,
    new: &DeviceKeys,
) -> Result<RosterEntry> {
    if !roster.is_active(recovery.id()) || !roster.is_recovery(recovery.id()) {
        return Err(Error::NotEnrolled);
    }
    // The recovering browser has verified no log of its own: it repeats the last position the roster vouches for.
    let log = roster
        .entries()
        .last()
        .map_or((0, ZERO_HASH), |last| (last.log_seq, last.log_link));
    let pairing = PairingProof {
        nonce_new: crate::codec::random_array::<16>()?,
        nonce_approver: crate::codec::random_array::<16>()?,
    };
    let entry = enrollment(roster, recovery, new, log, pairing);
    // The same checks every other device will make.
    let mut next = roster.clone();
    next.apply(&entry)?;
    Ok(entry)
}

impl SyncClient {
    /// Enroll a recovery code's device and wrap every collection key to it. Older ones are revoked first, so one code
    /// works at a time; each revocation owes the collections a rotation, as for any other device.
    pub fn enroll_recovery(&mut self, recovery: &DeviceKeys) -> Result<RosterEntry> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        for old in self.roster().recovery_devices() {
            self.revoke(&old)?;
        }
        let applied = self.applied_seq();
        let log = (applied, self.link_at(applied));
        let draft = enrollment(
            self.roster(),
            self.device_keys(),
            recovery,
            log,
            PairingProof::RECOVERY,
        );
        let countersigned = draft.subject_signature.clone();
        let entry = self.finish_enrollment(draft, countersigned)?;
        self.grant_keys(recovery.id())?;
        Ok(entry)
    }

    /// Take over the collection keys that were wrapped to `recovery` (a recovery code's device or the sign-in device). Each wrap is verified as this device's own would
    /// be; one that does not open is passed over. Returns the keys, as collection and epoch, that a device of this account
    /// wrapped and that this device still does not hold: a recovery that ignores them loses what they open.
    pub fn adopt_recovery_wraps(
        &mut self,
        recovery: &DeviceKeys,
        wraps: &[KeyWrap],
    ) -> Result<BTreeSet<(String, u64)>> {
        if !self.roster().is_recovery(recovery.id()) && !self.roster().is_sign_in(recovery.id()) {
            return Err(Error::NotEnrolled);
        }
        let mut refused = BTreeSet::new();
        for wrap in wraps {
            if self.accept_wrap_for(recovery, wrap).is_err() && wrap.is_from_member(self.roster()) {
                refused.insert((wrap.collection.clone(), wrap.epoch));
            }
        }
        refused.retain(|(collection, epoch)| self.key_book().key(collection, *epoch).is_none());
        Ok(refused)
    }
}

#[cfg(test)]
#[path = "../tests/private/recovery_device.rs"]
mod tests;
