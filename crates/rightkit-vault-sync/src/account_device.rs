//! Signing in on a new browser with the account and the master password alone (P1.5).
//!
//! The password opens the vault's root key, but collection keys travel only as wraps to enrolled devices, and only a
//! device can enroll another. So the account has one more roster entry, the **sign-in device**, made from the root
//! key: a member enrolls it, every key wrap goes to it, and a new browser that has unlocked the vault derives it and
//! enrolls itself with it.
//!
//! ```text
//! seed = HKDF-SHA256(salt = none, ikm = root key, info = str(domain) || str(account))
//!        domain = "rightkit-vault-sync/sign-in-device/1 sign" for Ed25519, "... enc" for X-Wing
//! ```
//!
//! It comes from the root key and not from the password: its public keys are in the roster, and keys made from the
//! password would let whoever holds a roster test password guesses. A password change leaves it alone. A root key
//! rotation (a revocation) makes another one, so the host replaces it in the same step, or a browser cannot sign in
//! until it does.
//!
//! # Routes (this module is the reference for their bodies; contracts 1.1)
//!
//! | Route | Behind | Body or answer |
//! | --- | --- | --- |
//! | `POST /v2/auth/header` | an enrolled device's session | `{header, recovery_wraps, record}` to keep |
//! | `GET /v2/auth/header` | a proved session or a device session | [`SignInState`]: `{header, roster, wraps, recovery_wraps, record}` |
//! | `GET /v2/auth/header` | a recovery ticket alone | `{recovery_wraps, nonce, expires_at}` |
//! | `POST /v2/auth/recover` | the recovery ticket, and a signature by a held key | `{nonce, signature}` answered with [`SignInState`] and a second `{nonce, expires_at}` for the rotate |
//! | `POST /v2/auth/enroll` | a proved session | `{entry}`: the new browser's roster entry ([`enroll_body`]) |
//!
//! `header` is [`crate::header::Header`]'s JSON form and `wraps` are the key wraps addressed to active sign-in devices.
//! The Worker appends `entry` to the roster exactly as `POST /v2/sync/roster` does.

use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::client::SyncClient;
use crate::codec::{valid_name, Enc, ZERO_HASH};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceKeys};
use crate::keydist::KeyWrap;
use crate::recovery_device::enrollment;
use crate::roster::{PairingProof, Roster, RosterEntry};

const SIGN_DOMAIN: &str = "rightkit-vault-sync/sign-in-device/1 sign";
const ENC_DOMAIN: &str = "rightkit-vault-sync/sign-in-device/1 enc";

impl PairingProof {
    /// Marks the enrollment of the sign-in device.
    pub const SIGN_IN: PairingProof = PairingProof {
        nonce_new: *b"sign-in-device\0\0",
        nonce_approver: *b"sign-in-device\0\0",
    };
}

impl Roster {
    /// Is `device` a sign-in device? Read from its signed enrollment.
    pub fn is_sign_in(&self, device: &DeviceId) -> bool {
        self.device(device)
            .and_then(|record| self.entry(record.enrolled_seq))
            .is_some_and(|entry| entry.pairing == Some(PairingProof::SIGN_IN))
    }

    /// The active sign-in devices: one, when it is set up.
    pub fn sign_in_devices(&self) -> Vec<DeviceId> {
        self.active_ids()
            .into_iter()
            .filter(|id| self.is_sign_in(id))
            .collect()
    }
}

/// The sign-in device keys of one account and root key.
pub fn sign_in_device_keys(root_key: &[u8; 32], account: &str) -> Result<DeviceKeys> {
    if !valid_name(account) {
        return Err(Error::Invalid {
            what: "account",
            reason: "is not a valid account id",
        });
    }
    let kdf = Hkdf::<Sha256>::new(None, root_key);
    let seed = |domain: &str| -> Result<Zeroizing<[u8; 32]>> {
        let mut info = Enc::new(domain);
        info.str(account);
        let mut out = Zeroizing::new([0u8; 32]);
        kdf.expand(&info.finish(), &mut out[..])
            .map_err(|_| Error::BadKey)?;
        Ok(out)
    };
    DeviceKeys::from_seeds(&*seed(SIGN_DOMAIN)?, &*seed(ENC_DOMAIN)?)
}

/// The entry with which the sign-in device enrolls `new`, a browser that has just unlocked the vault. Refused before
/// anything is sent when the keys are not an active sign-in device.
pub fn enroll_with_sign_in(
    roster: &Roster,
    sign_in: &DeviceKeys,
    new: &DeviceKeys,
) -> Result<RosterEntry> {
    if !roster.is_active(sign_in.id()) || !roster.is_sign_in(sign_in.id()) {
        return Err(Error::NotEnrolled);
    }
    // The new browser has verified no log of its own: it repeats the last position the roster vouches for.
    let log = roster
        .entries()
        .last()
        .map_or((0, ZERO_HASH), |last| (last.log_seq, last.log_link));
    let pairing = PairingProof {
        nonce_new: crate::codec::random_array::<16>()?,
        nonce_approver: crate::codec::random_array::<16>()?,
    };
    let entry = enrollment(roster, sign_in, new, log, pairing);
    let mut next = roster.clone();
    next.apply(&entry)?;
    Ok(entry)
}

impl SyncClient {
    /// Enroll the sign-in device and wrap every collection key to it. An older one is revoked first; that revocation
    /// owes the collections a rotation, as for any other device.
    pub fn enroll_sign_in_device(&mut self, sign_in: &DeviceKeys) -> Result<RosterEntry> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        if self.roster().is_active(sign_in.id()) {
            return Err(Error::DuplicateDevice);
        }
        for old in self.roster().sign_in_devices() {
            self.revoke(&old)?;
        }
        let applied = self.applied_seq();
        let log = (applied, self.link_at(applied));
        let draft = enrollment(
            self.roster(),
            self.device_keys(),
            sign_in,
            log,
            PairingProof::SIGN_IN,
        );
        let countersigned = draft.subject_signature.clone();
        let entry = self.finish_enrollment(draft, countersigned)?;
        self.grant_keys(sign_in.id())?;
        Ok(entry)
    }
}

/// The answer of `GET /v2/auth/header`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignInState {
    pub header: Value,
    pub roster: Vec<RosterEntry>,
    #[serde(default)]
    pub wraps: Vec<KeyWrap>,
    #[serde(default)]
    pub recovery_wraps: Vec<Value>,
    #[serde(default)]
    pub record: Value,
}

/// The body of `POST /v2/auth/header`. `record` is the signed header the other devices take (`header_sync`).
pub fn header_body(header: &Value, recovery_wraps: &[Value], record: &Value) -> Value {
    json!({ "header": header, "recovery_wraps": recovery_wraps, "record": record })
}

/// The body of `POST /v2/auth/enroll`.
pub fn enroll_body(entry: &RosterEntry) -> Value {
    json!({ "entry": entry })
}

/// An unlocked vault as [`sign_in_browser`] fills it. Implement it by handing each call to the vault's own method.
pub trait BrowserVault {
    fn account(&self) -> &str;
    fn export_root_key(&self) -> Result<Zeroizing<[u8; 32]>>;
    /// Adds the collection with its newest key. One the vault already has is not an error.
    fn adopt_collection(&mut self, id: &str, name: &str, epoch: u64, key: &[u8; 32]) -> Result<()>;
    fn import_collection_key(&mut self, id: &str, epoch: u64, key: &[u8; 32]) -> Result<()>;
}

/// A browser that has just opened the vault's header with the password: check the device list, take the collection
/// keys into `vault` from the wraps to the sign-in device, and make the entry that enrolls `new`.
///
/// The device list comes from the Worker and is not trusted by itself. It must replay from its first entry and hold an
/// active sign-in device with the keys this vault's root gives, whose own signature covers the chain up to there, which
/// the Worker cannot make.
pub fn sign_in_browser(
    state: &SignInState,
    vault: &mut dyn BrowserVault,
    new: &DeviceKeys,
) -> Result<RosterEntry> {
    let account = vault.account().to_string();
    let root_key = vault.export_root_key()?;
    let sign_in = sign_in_device_keys(&root_key, &account)?;
    let first = state.roster.first().ok_or(Error::NotEnrolled)?;
    let mut roster = Roster::new(&account, first.device.clone());
    for entry in &state.roster {
        roster.apply(entry)?;
    }
    let entry = enroll_with_sign_in(&roster, &sign_in, new)?;

    let mut keys: std::collections::BTreeMap<&str, std::collections::BTreeMap<u64, _>> =
        std::collections::BTreeMap::new();
    for wrap in state.wraps.iter().filter(|w| w.recipient == *sign_in.id()) {
        if let Ok((key, name)) = wrap.open_with_name(&sign_in, &roster) {
            keys.entry(&wrap.collection)
                .or_default()
                .insert(wrap.epoch, (key, name));
        }
    }
    for (collection, epochs) in keys {
        let Some((epoch, (key, name))) = epochs.iter().next_back() else {
            continue;
        };
        let name = name.as_deref().unwrap_or(collection);
        vault.adopt_collection(collection, name, *epoch, key)?;
        for (older, (key, _)) in &epochs {
            vault.import_collection_key(collection, *older, key)?;
        }
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keydist::KeyWrap;
    use crate::Config;

    const ACCOUNT: &str = "acct_kat_1";

    #[test]
    fn a_browser_with_only_the_root_key_enrolls_itself_and_gets_the_keys() -> Result<()> {
        let mut member = SyncClient::create(ACCOUNT, DeviceKeys::generate()?, Config::default())?;
        member.register_collection("c1", &[5; 32])?;
        let sign_in = sign_in_device_keys(&[9; 32], ACCOUNT)?;
        member.enroll_sign_in_device(&sign_in)?;
        assert_eq!(member.roster().sign_in_devices(), [sign_in.id().clone()]);
        assert!(member.roster().recovery_devices().is_empty());
        let wraps: Vec<KeyWrap> = member.pending_wraps_for_test().to_vec();

        // The browser derives the same device from the root key its password opened.
        let derived = sign_in_device_keys(&[9; 32], ACCOUNT)?;
        let new = DeviceKeys::generate()?;
        let mut roster = member.roster().clone();
        roster.apply(&enroll_with_sign_in(&roster, &derived, &new)?)?;
        assert!(roster.is_active(new.id()));
        let mut browser = SyncClient::join(ACCOUNT, new, roster.root().clone(), Config::default())?;
        browser.replay_for_test(&roster)?;
        assert!(browser.adopt_recovery_wraps(&derived, &wraps)?.is_empty());
        assert_eq!(browser.key_book().key("c1", 1), Some(&[5; 32]));

        // Another root key, or an ordinary device, enrolls nothing.
        let other = sign_in_device_keys(&[8; 32], ACCOUNT)?;
        let third = DeviceKeys::generate()?;
        assert!(enroll_with_sign_in(&roster, &other, &third).is_err());
        assert!(enroll_with_sign_in(&roster, member.device_keys(), &third).is_err());
        Ok(())
    }

    #[test]
    fn a_new_root_key_replaces_the_sign_in_device() -> Result<()> {
        let mut member = SyncClient::create(ACCOUNT, DeviceKeys::generate()?, Config::default())?;
        member.register_collection("c1", &[5; 32])?;
        let old = sign_in_device_keys(&[9; 32], ACCOUNT)?;
        member.enroll_sign_in_device(&old)?;
        let new = sign_in_device_keys(&[7; 32], ACCOUNT)?;
        member.enroll_sign_in_device(&new)?;
        assert_eq!(member.roster().sign_in_devices(), [new.id().clone()]);
        assert!(enroll_with_sign_in(member.roster(), &old, &DeviceKeys::generate()?).is_err());
        assert_eq!(member.rotation_demands().len(), 1);
        Ok(())
    }

    #[test]
    fn a_new_browser_gets_every_key_and_trusts_no_other_device_list() -> Result<()> {
        let mut member = SyncClient::create(ACCOUNT, DeviceKeys::generate()?, Config::default())?;
        member.register_collection("c1", &[5; 32])?;
        member.enroll_sign_in_device(&sign_in_device_keys(&[9; 32], ACCOUNT)?)?;
        let state = SignInState {
            header: Value::Null,
            roster: member.roster().entries().to_vec(),
            wraps: member.pending_wraps_for_test().to_vec(),
            recovery_wraps: Vec::new(),
            record: Value::Null,
        };
        let new = DeviceKeys::generate()?;
        let mut vault = crate::memory_vault::MemoryVault::new(ACCOUNT, "made up", [9; 32])?;
        let entry = sign_in_browser(&state, &mut vault, &new)?;
        let mut roster = member.roster().clone();
        roster.apply(&entry)?;
        assert!(roster.is_active(new.id()));
        assert_eq!(vault.keys.get(&("c1".to_string(), 1)), Some(&[5; 32]));

        // The list of an account whose sign-in device comes from another root key enrolls nothing and gives no key.
        let mut other = crate::memory_vault::MemoryVault::new(ACCOUNT, "made up", [8; 32])?;
        assert!(sign_in_browser(&state, &mut other, &new).is_err());
        assert!(other.keys.is_empty());
        Ok(())
    }
}
