//! Who of the owner's devices may use a Worker.
//!
//! The list of devices is the signed roster of `rightkit-vault-sync`: an append-only, hash-chained log
//! that only a device already in it can extend. [`Circle`] checks the whole chain itself, from the first
//! device the caller names, and never moves back: a list shorter than one it accepted, or one that
//! differs at that position, is refused.
//!
//! A roster device id is not an iroh endpoint id. A device says which endpoint is its own with an
//! [`EndpointStatement`], signed by its roster signing key. The signing key is never the endpoint key.
//!
//! [`Circle::admit`] answers until when an endpoint may be believed: `max_age_ms` after the list was
//! read. A roster entry carries no time, so this is the age of the caller's read, not proof that the
//! store it was read from is current.
//!
//! The recovery code's entry and the sign-in entry are roster entries and not devices: never admitted.
//!
//! A removal wins over any other grant: [`Circle::removed_endpoints`] names what a removed device had
//! named, and a caller refuses those even where its own access list would let them in.
//!
//! The crate reads no clock and no network. With the `worker` feature, [`host::Host`] is the same list
//! inside a Cloudflare Durable Object.

#[cfg(feature = "worker")]
pub mod host;

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{Signature, VerifyingKey};
use rightkit_vault_sync::{DeviceId, DeviceKeys, KemKey, Roster, RosterEntry};
use serde::{Deserialize, Serialize};

const STATEMENT_DOMAIN: &str = "rightkit-circle-list/endpoint/1";

/// The highest entry accepted so far: keep it, and give it back after a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub seq: u64,
    pub hash: [u8; 32],
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the list does not verify: {0}")]
    Chain(#[from] rightkit_vault_sync::Error),
    #[error("the list is shorter than one already seen")]
    Shorter,
    #[error("the list differs from one already seen")]
    Different,
    #[error("no list has been read")]
    NoList,
    #[error("not an active device of this owner")]
    NotADevice,
    #[error("the statement is not signed by that device")]
    Signature,
    #[error("a device's signing key cannot be its endpoint")]
    SigningKeyAsEndpoint,
    #[error("an older statement")]
    Stale,
}

/// A device saying which iroh endpoint is its own. A higher `number` replaces a lower one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointStatement {
    pub device: DeviceId,
    /// The endpoint id, 64 lower-case hex characters.
    pub endpoint: String,
    pub number: u64,
    /// Ed25519 by the device's roster signing key, in hex.
    pub signature: String,
}

/// What the signature covers. Lengths are fixed or the fields hold no line feed, so it is unambiguous.
fn message(account: &str, device: &DeviceId, endpoint: &str, number: u64) -> Vec<u8> {
    format!("{STATEMENT_DOMAIN}\n{account}\n{device}\n{endpoint}\n{number}").into_bytes()
}

impl EndpointStatement {
    /// The statement of the device holding `keys`.
    pub fn sign(account: &str, keys: &DeviceKeys, endpoint: &[u8; 32], number: u64) -> Self {
        let endpoint = hex::encode(endpoint);
        let signature = hex::encode(keys.sign(&message(account, keys.id(), &endpoint, number)));
        EndpointStatement {
            device: keys.id().clone(),
            endpoint,
            number,
            signature,
        }
    }

    fn signed_by(&self, account: &str, key: &[u8; 32]) -> bool {
        let mut signature = [0; 64];
        if hex::decode_to_slice(&self.signature, &mut signature).is_err() {
            return false;
        }
        let message = message(account, &self.device, &self.endpoint, self.number);
        VerifyingKey::from_bytes(key).is_ok_and(|key| {
            key.verify_strict(&message, &Signature::from_bytes(&signature))
                .is_ok()
        })
    }
}

/// An active device of the owner, with the keys the list holds for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    /// Ed25519: it signs with this.
    pub sign_key: [u8; 32],
    /// X-Wing: what is sealed to it is sealed to this.
    pub enc_key: KemKey,
}

struct List {
    roster: Roster,
    read_at: i64,
}

/// The owner's devices as last read, and the endpoints they named.
pub struct Circle {
    account: String,
    root: DeviceId,
    max_age_ms: i64,
    pin: Option<Pin>,
    list: Option<List>,
    endpoints: BTreeMap<DeviceId, EndpointStatement>,
    /// Every endpoint each device has named, kept after it is removed.
    named: BTreeMap<DeviceId, BTreeSet<String>>,
}

impl Circle {
    /// `root` is the first device of the account: the only one a list may start with. `pin` is the one
    /// [`Circle::update`] returned before a restart.
    pub fn new(account: &str, root: DeviceId, max_age_ms: i64, pin: Option<Pin>) -> Circle {
        Circle {
            account: account.to_owned(),
            root,
            max_age_ms,
            pin,
            list: None,
            endpoints: BTreeMap::new(),
            named: BTreeMap::new(),
        }
    }

    pub fn pin(&self) -> Option<Pin> {
        self.pin
    }

    /// Takes the whole list, read at `read_at` ms. On any error the list held before stays, and ages.
    pub fn update(&mut self, entries: &[RosterEntry], read_at: i64) -> Result<Pin, Error> {
        if let Some(list) = &mut self.list {
            let unchanged = entries.len() as u64 == list.roster.head_seq()
                && entries
                    .last()
                    .is_some_and(|e| e.hash() == list.roster.head_hash());
            if unchanged {
                list.read_at = list.read_at.max(read_at);
                return Ok(self.pin.expect("a list is held only with its pin"));
            }
        }
        if self.pin.is_some_and(|pin| (entries.len() as u64) < pin.seq) {
            return Err(Error::Shorter);
        }
        let mut roster = Roster::new(&self.account, self.root.clone());
        for entry in entries {
            roster.apply(entry)?;
        }
        if let Some(pin) = self.pin {
            if roster.entry(pin.seq).map(RosterEntry::hash) != Some(pin.hash) {
                return Err(Error::Different);
            }
        }
        if roster.head_seq() == 0 {
            return Err(Error::NoList);
        }
        let pin = Pin {
            seq: roster.head_seq(),
            hash: roster.head_hash(),
        };
        self.pin = Some(pin);
        self.list = Some(List { roster, read_at });
        Ok(pin)
    }

    /// The signing key of `device`, when it is a device that may be admitted.
    fn device_key(roster: &Roster, device: &DeviceId) -> Option<[u8; 32]> {
        if !roster.is_active(device) || roster.is_recovery(device) || roster.is_sign_in(device) {
            return None;
        }
        Some(roster.device(device)?.sign_key)
    }

    /// The active devices, in the order of their ids; the recovery and sign-in entries are not devices.
    /// `None` when no list has been read or the one held is too old.
    pub fn devices(&self, now: i64) -> Option<Vec<Device>> {
        let list = self.list.as_ref()?;
        if now > list.read_at.saturating_add(self.max_age_ms) {
            return None;
        }
        let roster = &list.roster;
        Some(
            roster
                .active()
                .filter(|record| Self::device_key(roster, &record.id).is_some())
                .map(|record| Device {
                    id: record.id.clone(),
                    sign_key: record.sign_key,
                    enc_key: record.enc_key.clone(),
                })
                .collect(),
        )
    }

    /// The active device whose endpoint `endpoint` is, by the statements taken. Never a removed one.
    pub fn device_of(&self, endpoint: &str) -> Option<DeviceId> {
        let roster = &self.list.as_ref()?.roster;
        self.endpoints
            .values()
            .find(|s| s.endpoint == endpoint && Self::device_key(roster, &s.device).is_some())
            .map(|s| s.device.clone())
    }

    /// Has `device` been removed from the list held?
    pub fn is_removed_device(&self, device: &DeviceId) -> bool {
        self.list.as_ref().is_some_and(|list| {
            list.roster
                .device(device)
                .is_some_and(|record| record.revoked.is_some())
        })
    }

    /// The signing keys of every device that was ever on the list, those removed since included. For what only takes
    /// access away, which stays good after its signer has left. Empty before a list has been read.
    pub fn ever_sign_keys(&self) -> Vec<[u8; 32]> {
        let Some(list) = &self.list else {
            return Vec::new();
        };
        let roster = &list.roster;
        roster
            .entries()
            .iter()
            .filter(|e| !roster.is_recovery(&e.device) && !roster.is_sign_in(&e.device))
            .map(|e| e.sign_key)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Checks that `statement` is `device`'s, signed with `key` and naming an endpoint.
    fn check(
        &self,
        roster: &Roster,
        statement: &EndpointStatement,
        key: &[u8; 32],
    ) -> Result<(), Error> {
        if !statement.signed_by(&self.account, key) {
            return Err(Error::Signature);
        }
        let mut endpoint = [0; 32];
        if hex::decode_to_slice(&statement.endpoint, &mut endpoint).is_err()
            || statement.endpoint != hex::encode(endpoint)
        {
            return Err(Error::Signature);
        }
        if roster
            .entries()
            .iter()
            .any(|entry| entry.sign_key == endpoint)
        {
            return Err(Error::SigningKeyAsEndpoint);
        }
        Ok(())
    }

    fn take(&mut self, statement: &EndpointStatement) {
        self.named
            .entry(statement.device.clone())
            .or_default()
            .insert(statement.endpoint.clone());
        let newer = self
            .endpoints
            .get(&statement.device)
            .is_none_or(|held| held.number < statement.number);
        if newer {
            self.endpoints
                .insert(statement.device.clone(), statement.clone());
        }
    }

    /// Takes a device's statement. The same statement again changes nothing.
    pub fn bind(&mut self, statement: &EndpointStatement) -> Result<(), Error> {
        let roster = &self.list.as_ref().ok_or(Error::NoList)?.roster;
        let key = Self::device_key(roster, &statement.device).ok_or(Error::NotADevice)?;
        self.check(roster, statement, &key)?;
        match self.endpoints.get(&statement.device) {
            Some(held) if held != statement && held.number >= statement.number => Err(Error::Stale),
            _ => {
                self.take(statement);
                Ok(())
            }
        }
    }

    /// Takes back a statement that [`Circle::bind`] took before, from the caller's own storage. Unlike
    /// `bind`, a removed device's statement is taken: it names what [`Circle::removed`] must keep out.
    pub fn restore(&mut self, statement: &EndpointStatement) -> Result<(), Error> {
        let roster = &self.list.as_ref().ok_or(Error::NoList)?.roster;
        if roster.is_recovery(&statement.device) || roster.is_sign_in(&statement.device) {
            return Err(Error::NotADevice);
        }
        let key = roster.device(&statement.device).ok_or(Error::NotADevice)?;
        self.check(roster, statement, &key.sign_key)?;
        self.take(statement);
        Ok(())
    }

    /// Has a list been read since this value was made?
    pub fn has_list(&self) -> bool {
        self.list.is_some()
    }

    /// The endpoints a removed device had named that no active device names now.
    pub fn removed_endpoints(&self) -> BTreeSet<String> {
        let Some(list) = &self.list else {
            return BTreeSet::new();
        };
        let held: BTreeSet<&String> = self
            .endpoints
            .values()
            .filter(|s| Self::device_key(&list.roster, &s.device).is_some())
            .map(|s| &s.endpoint)
            .collect();
        self.named
            .iter()
            .filter(|(device, _)| {
                list.roster
                    .device(device)
                    .is_some_and(|record| record.revoked.is_some())
            })
            .flat_map(|(_, endpoints)| endpoints)
            .filter(|endpoint| !held.contains(endpoint))
            .cloned()
            .collect()
    }

    /// Until when (ms) `endpoint` may be believed to be an active device of this owner; `None` when it
    /// is not, or when the list is too old.
    pub fn admit(&self, endpoint: &[u8; 32], now: i64) -> Option<i64> {
        let list = self.list.as_ref()?;
        let until = list.read_at.saturating_add(self.max_age_ms);
        if now > until {
            return None;
        }
        let endpoint = hex::encode(endpoint);
        self.endpoints
            .values()
            .any(|s| s.endpoint == endpoint && Self::device_key(&list.roster, &s.device).is_some())
            .then_some(until)
    }
}
