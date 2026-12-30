//! Per-device trust for nearby sharing: every device seen on the network or in
//! a request has one record, and the owner sets it to Allow, Ask or Deny.
//!
//! * Allow: a request is accepted without a card, files and text alike, but
//!   only from a sender that proves a key (`receive::prepare_upload`): by the
//!   client certificate it presents (`proof = "certificate"`, identity), or, for
//!   senders that present none, by answering a connect-back handshake at the
//!   address it calls from (`proof = "callback"`). A callback is relayable by
//!   anyone on the network while the real device is online, so it is a
//!   convenience tier only: it skips the card, but the sender stays unproven
//!   (files kept apart, no clipboard, size caps). Without proof the request is
//!   asked about.
//! * Ask: every request raises a card, text included.
//! * Deny: a request is answered 403 at once and counted in `refused`.
//!
//! The records live in the trust store file the host names (`Config::trust_path`).
//! The legacy `known-devices.json` next to it is read once, when that file is absent.
//! Fingerprints (always lowercase, see `normalize`) are the policy key; the
//! alias, model and kind are only what the device claimed, and the owner's own
//! name for it is `label`.
//!
//! The key is a [`TrustSubject`]: the TLS fingerprint of a LocalSend peer, or any other stable
//! identifier a [`crate::transport::Transport`] proves (a paired device's id over a device
//! mesh). Both live in the one store file under the record's `fingerprint` field, so a store
//! written before subjects existed reads unchanged and the Swift SendKit trust layout is the same.

use super::error::Error;
use super::{now_ms, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Unlabelled records the owner never decided on, kept at most; past this the
/// oldest makes room. Allow, Deny and labelled records are never dropped.
pub const MAX_UNDECIDED: usize = 200;
/// How often an unchanged device's `last_seen_ms` is written to disk.
const SAVE_EVERY_MS: u64 = 5 * 60 * 1000;
/// How often a refusal count is written to disk.
const SAVE_REFUSED_MS: u64 = 2000;

pub const PROOF_CERTIFICATE: &str = "certificate";
pub const PROOF_CALLBACK: &str = "callback";

/// The one spelling of a fingerprint used as a key everywhere.
pub fn normalize(fingerprint: &str) -> String {
    fingerprint.trim().to_ascii_lowercase()
}

/// Whom a trust record is about. A subject is a normalized key (lowercase, 1 to 128
/// characters, no whitespace or control characters) that a transport has proven for the
/// peer: the SHA-256 of a TLS certificate on the LocalSend route, a device-link id such as
/// `dev_<32 hex>` on a device mesh. The two spaces cannot collide (a fingerprint is 64 hex
/// characters, a device id has a prefix), and the store treats both alike.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TrustSubject(String);

impl TrustSubject {
    /// Any subject key. `Error::InvalidSubject` when it is empty, over 128 characters, or has
    /// whitespace or control characters.
    pub fn new(key: &str) -> Result<TrustSubject, Error> {
        let key = normalize(key);
        if valid_fingerprint(&key) && !key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            Ok(TrustSubject(key))
        } else {
            Err(Error::InvalidSubject)
        }
    }

    /// The subject of a TLS peer: its certificate fingerprint, which must be 64 hex characters.
    pub fn tls_fingerprint(fingerprint: &str) -> Result<TrustSubject, Error> {
        let key = normalize(fingerprint);
        if super::net::valid_pin(&key) {
            Ok(TrustSubject(key))
        } else {
            Err(Error::InvalidFingerprint)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for TrustSubject {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for TrustSubject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for TrustSubject {
    type Error = Error;

    fn try_from(key: String) -> Result<TrustSubject, Error> {
        TrustSubject::new(&key)
    }
}

impl From<TrustSubject> for String {
    fn from(subject: TrustSubject) -> String {
        subject.0
    }
}

/// What the owner of a device's trust says about it at this moment. A host that keeps trust of its
/// own beside this store (paired devices, say) answers through [`StandingCheck`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// No objection: the trust store's own decision applies.
    Clear,
    /// The owner denied or removed the device.
    Refused,
    /// The owner's records could not be read. Asked again for a short time, then treated as
    /// refused.
    Unknown,
}

/// The host's answer for a device's certificate fingerprint (lowercase). Asked when an offer comes
/// in, before each file is accepted, and while a file arrives, so it must answer from what is
/// true now and be cheap enough to ask a few times a second.
pub type StandingCheck = std::sync::Arc<dyn Fn(&str) -> Standing + Send + Sync>;

/// What a request from a proven peer is subject to, from its trust state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    /// Allow, and the peer proved its key: accept without a card.
    Accept,
    /// Ask the owner.
    Ask,
    /// Deny: refuse at once and count it.
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustState {
    Allow,
    Ask,
    Deny,
}

impl TrustState {
    pub fn parse(text: &str) -> Option<TrustState> {
        match text {
            "allow" => Some(TrustState::Allow),
            "ask" => Some(TrustState::Ask),
            "deny" => Some(TrustState::Deny),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TrustState::Allow => "allow",
            TrustState::Ask => "ask",
            TrustState::Deny => "deny",
        }
    }
}

/// What the owner decided about one device, and what it last claimed to be.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrustEntry {
    pub fingerprint: String,
    /// The owner's name for the device; empty until they give one.
    #[serde(default)]
    pub label: String,
    /// The alias the device announced itself with (a claim, not an identity).
    #[serde(default)]
    pub alias_seen: String,
    /// What an unproven request claimed on a record that has proof; shown on
    /// the card, never copied into `alias_seen`/`model`/`kind`.
    #[serde(default)]
    pub alias_claimed: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub first_seen_ms: u64,
    #[serde(default)]
    pub last_seen_ms: u64,
    pub state: TrustState,
    /// How the device last proved the key behind its fingerprint:
    /// "certificate" or "callback"; None when it never has.
    #[serde(default)]
    pub proof: Option<String>,
    /// The owner set the state on purpose (so the record is never dropped).
    #[serde(default)]
    pub decided: bool,
    /// Requests answered 403 because of Deny.
    #[serde(default)]
    pub refused: u64,
}

impl TrustEntry {
    /// The subject this record is about.
    pub fn subject(&self) -> TrustSubject {
        TrustSubject(normalize(&self.fingerprint))
    }

    fn blank(fingerprint: String, state: TrustState, now: u64) -> TrustEntry {
        TrustEntry {
            fingerprint,
            label: String::new(),
            alias_seen: String::new(),
            alias_claimed: String::new(),
            model: None,
            kind: None,
            first_seen_ms: now,
            last_seen_ms: now,
            state,
            proof: None,
            decided: false,
            refused: 0,
        }
    }

    /// Whether the record may be dropped to make room.
    fn evictable(&self) -> bool {
        // A proven key counts for nothing here: a stranger can make a new one for every request.
        !self.owner_knows()
    }

    /// Whether the owner has allowed, denied or named the device.
    fn owner_knows(&self) -> bool {
        self.decided || !self.label.is_empty() || self.state == TrustState::Allow
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default = "one")]
    version: u32,
    #[serde(default = "ask")]
    default_state: TrustState,
    #[serde(default)]
    devices: Vec<TrustEntry>,
}

fn one() -> u32 {
    1
}

fn ask() -> TrustState {
    TrustState::Ask
}

/// A claimed text cut to `max` characters with control characters removed.
fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn valid_fingerprint(fingerprint: &str) -> bool {
    !fingerprint.is_empty() && fingerprint.len() <= 128
}

/// The records of one trust store file. The service keeps one; a host that moves files over
/// another transport (a device mesh) opens its own with [`TrustStore::load`] and applies the same
/// Allow, Ask and Deny rules through [`TrustStore::admission`].
pub struct TrustStore {
    path: PathBuf,
    default_state: TrustState,
    devices: Vec<TrustEntry>,
    saved_ms: u64,
    /// The file on disk could not be read. Nothing is written while this is set:
    /// the records in memory are not the owner's records, so writing them would
    /// replace the file with a partial list. An explicit change reads the file
    /// again first ([`TrustStore::lift_hold`]) and fails if it still cannot.
    hold: bool,
}

/// Where an unparsable file is set aside: `.bad`, then `.bad.1`, `.bad.2`, ..., so an older
/// copy, which may hold owner decisions, is never replaced.
fn set_aside_path(path: &Path) -> PathBuf {
    let bad = path.with_extension("json.bad");
    if !bad.exists() {
        return bad;
    }
    (1..)
        .map(|n| path.with_extension(format!("json.bad.{n}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(bad)
}

impl TrustStore {
    /// The records in `directory`.
    ///
    /// * A readable file is used (a stored default of Allow becomes Ask).
    /// * No file, and no `.bad` set-aside next to it: the fingerprints of the old
    ///   `known-devices.json` become **Ask** records, keeping any label (the old
    ///   switch was off by default and a device was remembered after one accept,
    ///   so that is no grant to skip the card).
    /// * An unparsable file is set aside as `.bad` and an empty store is written
    ///   at once, so a restart cannot migrate again and bring back old entries.
    /// * Any other read error: an empty in-memory store, the file untouched and
    ///   nothing written until the file has been read (see `hold`). While that
    ///   lasts every device is treated as Ask: a stored Deny is not known.
    pub fn load(trust_path: &Path) -> TrustStore {
        let path = trust_path.to_path_buf();
        let directory: PathBuf = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let bad = path.with_extension("json.bad");
        let mut store = TrustStore {
            path: path.clone(),
            default_state: TrustState::Ask,
            devices: Vec::new(),
            saved_ms: now_ms(),
            hold: false,
        };
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Stored>(&bytes) {
                Ok(stored) => store.adopt(stored),
                Err(_) => {
                    let _ = std::fs::rename(&path, set_aside_path(&path));
                    let _ = store.save();
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !bad.exists() => {
                let now = now_ms();
                let mut seen = HashSet::new();
                for (fingerprint, label) in super::load_known(&directory.join("known-devices.json"))
                {
                    let fingerprint = normalize(&fingerprint);
                    if !valid_fingerprint(&fingerprint) || !seen.insert(fingerprint.clone()) {
                        continue;
                    }
                    let mut entry = TrustEntry::blank(fingerprint, TrustState::Ask, now);
                    entry.label = clean(&label, 80).trim().to_string();
                    store.devices.push(entry);
                }
                if !store.devices.is_empty() {
                    let _ = store.save();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => store.hold = true,
        }
        store
    }

    /// Take the records of a parsed file (a stored default of Allow becomes Ask).
    fn adopt(&mut self, stored: Stored) {
        self.default_state = match stored.default_state {
            TrustState::Deny => TrustState::Deny,
            _ => TrustState::Ask,
        };
        let mut seen = HashSet::new();
        self.devices = stored
            .devices
            .into_iter()
            .map(|mut d| {
                d.fingerprint = normalize(&d.fingerprint);
                d
            })
            .filter(|d| valid_fingerprint(&d.fingerprint))
            .filter(|d| seen.insert(d.fingerprint.clone()))
            .collect();
    }

    /// Called before every explicit change. With the hold on, reads the file again:
    ///
    /// * readable: its records become the store, and devices only sighted while
    ///   the hold was on are added to them (an undecided one takes the stored
    ///   default), so the change is made to the owner's full list;
    /// * gone: there is nothing to lose, the hold ends;
    /// * unparsable: set aside as `.bad`, as [`TrustStore::load`] does;
    /// * still unreadable: an error, and nothing is changed or written.
    fn lift_hold(&mut self) -> Result<(), Error> {
        if !self.hold {
            return Ok(());
        }
        match std::fs::read(&self.path) {
            Ok(bytes) => match serde_json::from_slice::<Stored>(&bytes) {
                Ok(stored) => {
                    let sighted = std::mem::take(&mut self.devices);
                    self.adopt(stored);
                    for mut entry in sighted {
                        if self
                            .devices
                            .iter()
                            .any(|d| d.fingerprint == entry.fingerprint)
                        {
                            continue;
                        }
                        if !entry.decided {
                            entry.state = self.default_state;
                        }
                        self.devices.push(entry);
                    }
                }
                Err(_) => {
                    let _ = std::fs::rename(&self.path, set_aside_path(&self.path));
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(Error::TrustStore {
                    detail: format!(
                        "the stored list could not be read, so nothing was changed: {e}"
                    ),
                });
            }
        }
        self.hold = false;
        Ok(())
    }

    /// Write everything out. Refused while the hold is on.
    fn save(&mut self) -> std::io::Result<()> {
        if self.hold {
            return Err(std::io::Error::other(
                "the stored list could not be read; it is not overwritten",
            ));
        }
        let stored = Stored {
            version: 1,
            default_state: self.default_state,
            devices: self.devices.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&stored).map_err(std::io::Error::other)?;
        write_atomic(&self.path, &bytes)?;
        self.saved_ms = now_ms();
        Ok(())
    }

    /// A save the owner did not ask for (a sighting, a refusal count).
    fn autosave(&mut self) {
        if !self.hold {
            let _ = self.save();
        }
    }

    fn explicit_save(&mut self) -> Result<(), Error> {
        self.save().map_err(|e| Error::TrustStore {
            detail: e.to_string(),
        })
    }

    pub fn default_state(&self) -> TrustState {
        self.default_state
    }

    /// What a request or send from `fingerprint` is subject to. A device with
    /// no usable fingerprint can never be allowed.
    pub fn state_of(&self, subject: impl AsRef<str>) -> TrustState {
        let fingerprint = normalize(subject.as_ref());
        if !valid_fingerprint(&fingerprint) {
            return match self.default_state {
                TrustState::Deny => TrustState::Deny,
                _ => TrustState::Ask,
            };
        }
        self.devices
            .iter()
            .find(|d| d.fingerprint == fingerprint)
            .map(|d| d.state)
            .unwrap_or(self.default_state)
    }

    /// What a request from `subject` is subject to. `proven` says the transport proved the peer's
    /// key for this request (a client certificate, a paired-device session): only then does Allow
    /// skip the card. An unproven peer set to Allow is asked, as on the LocalSend route.
    pub fn admission(&self, subject: impl AsRef<str>, proven: bool) -> Admission {
        match self.state_of(subject) {
            TrustState::Deny => Admission::Deny,
            TrustState::Allow if proven => Admission::Accept,
            _ => Admission::Ask,
        }
    }

    /// Record a sighting. A first sighting takes the default state. `proof`
    /// ("certificate" or "callback") is set only by a check that just passed;
    /// without it, a record that already has proof keeps its alias, model and
    /// kind and the claimed alias goes to `alias_claimed`.
    pub fn observe(
        &mut self,
        subject: impl AsRef<str>,
        alias: &str,
        model: Option<&str>,
        kind: Option<&str>,
        proof: Option<&str>,
    ) {
        let fingerprint = normalize(subject.as_ref());
        if !valid_fingerprint(&fingerprint) {
            return;
        }
        let now = now_ms();
        let alias = clean(alias, 80);
        let model = model.map(|m| clean(m, 60)).filter(|m| !m.is_empty());
        let kind = kind.map(|k| clean(k, 20)).filter(|k| !k.is_empty());
        let stale = now.saturating_sub(self.saved_ms) >= SAVE_EVERY_MS;
        let save = match self
            .devices
            .iter_mut()
            .find(|d| d.fingerprint == fingerprint)
        {
            Some(entry) => {
                entry.last_seen_ms = now;
                let mut changed = false;
                if entry.proof.is_some() && proof.is_none() {
                    changed |= entry.alias_claimed != alias;
                    entry.alias_claimed = alias;
                } else {
                    changed |=
                        entry.alias_seen != alias || entry.model != model || entry.kind != kind;
                    entry.alias_seen = alias;
                    entry.model = model;
                    entry.kind = kind;
                }
                if let Some(proof) = proof {
                    // A certificate outranks a callback.
                    let keep = entry.proof.as_deref() == Some(PROOF_CERTIFICATE);
                    if !keep && entry.proof.as_deref() != Some(proof) {
                        entry.proof = Some(proof.to_string());
                        changed = true;
                    }
                }
                changed || stale
            }
            None => {
                self.make_room();
                let mut entry = TrustEntry::blank(fingerprint, self.default_state, now);
                entry.alias_seen = alias;
                entry.model = model;
                entry.kind = kind;
                entry.proof = proof.map(str::to_string);
                self.devices.push(entry);
                true
            }
        };
        if save {
            self.autosave();
        }
    }

    /// Whether this device has ever proved its key by certificate. Such a record
    /// never accepts the weaker callback proof.
    pub fn certificate_proven(&self, subject: impl AsRef<str>) -> bool {
        let fingerprint = normalize(subject.as_ref());
        self.devices
            .iter()
            .any(|d| d.fingerprint == fingerprint && d.proof.as_deref() == Some(PROOF_CERTIFICATE))
    }

    /// The device just answered a connect-back handshake for its fingerprint.
    pub fn mark_callback(&mut self, subject: impl AsRef<str>) {
        let fingerprint = normalize(subject.as_ref());
        if let Some(entry) = self
            .devices
            .iter_mut()
            .find(|d| d.fingerprint == fingerprint)
            && entry.proof.is_none()
        {
            entry.proof = Some(PROOF_CALLBACK.to_string());
            self.autosave();
        }
    }

    /// Keep at most `MAX_UNDECIDED` droppable records, oldest sighting first out,
    /// leaving room for one more.
    fn make_room(&mut self) {
        while self.devices.iter().filter(|d| d.evictable()).count() >= MAX_UNDECIDED {
            let oldest = self
                .devices
                .iter()
                .enumerate()
                .filter(|(_, d)| d.evictable())
                .min_by_key(|(_, d)| d.last_seen_ms)
                .map(|(index, _)| index);
            match oldest {
                Some(index) => {
                    self.devices.remove(index);
                }
                None => break,
            }
        }
    }

    /// Whether the owner has allowed, denied or named the device `subject`.
    pub fn owner_knows(&self, subject: impl AsRef<str>) -> bool {
        let fingerprint = normalize(subject.as_ref());
        self.devices
            .iter()
            .any(|d| d.fingerprint == fingerprint && d.owner_knows())
    }

    /// Count a request answered 403.
    pub fn refuse(&mut self, subject: impl AsRef<str>) {
        let fingerprint = normalize(subject.as_ref());
        let due = now_ms().saturating_sub(self.saved_ms) >= SAVE_REFUSED_MS;
        if let Some(entry) = self
            .devices
            .iter_mut()
            .find(|d| d.fingerprint == fingerprint)
        {
            entry.refused = entry.refused.saturating_add(1);
            if due {
                self.autosave();
            }
        }
    }

    pub fn set_state(&mut self, subject: impl AsRef<str>, state: TrustState) -> Result<(), Error> {
        let fingerprint = normalize(subject.as_ref());
        if !valid_fingerprint(&fingerprint) {
            return Err(Error::InvalidFingerprint);
        }
        self.lift_hold()?;
        let index = match self
            .devices
            .iter()
            .position(|d| d.fingerprint == fingerprint)
        {
            Some(index) => index,
            None => {
                self.devices
                    .push(TrustEntry::blank(fingerprint, state, now_ms()));
                self.devices.len() - 1
            }
        };
        self.devices[index].state = state;
        self.devices[index].decided = true;
        self.explicit_save()
    }

    pub fn set_label(&mut self, subject: impl AsRef<str>, label: &str) -> Result<(), Error> {
        self.lift_hold()?;
        let fingerprint = normalize(subject.as_ref());
        let entry = self
            .devices
            .iter_mut()
            .find(|d| d.fingerprint == fingerprint)
            .ok_or(Error::NotListed)?;
        entry.label = clean(label, 80).trim().to_string();
        self.explicit_save()
    }

    pub fn forget(&mut self, subject: impl AsRef<str>) -> Result<(), Error> {
        self.lift_hold()?;
        let fingerprint = normalize(subject.as_ref());
        let before = self.devices.len();
        self.devices.retain(|d| d.fingerprint != fingerprint);
        if self.devices.len() == before {
            return Ok(());
        }
        self.explicit_save()
    }

    /// New devices start as Ask or Deny; Allow is only ever set per device.
    pub fn set_default(&mut self, state: TrustState) -> Result<(), Error> {
        if state == TrustState::Allow {
            return Err(Error::AllowNotDefault);
        }
        self.lift_hold()?;
        self.default_state = state;
        self.explicit_save()
    }

    /// Newest sighting first.
    pub fn list(&self) -> Vec<TrustEntry> {
        let mut list = self.devices.clone();
        list.sort_by_key(|a| std::cmp::Reverse(a.last_seen_ms));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (TrustStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-send-trust-{}",
            crate::proto::random_hex(4)
        ));
        let path = dir.join("nearby_devices.json");
        (TrustStore::load(&path), dir)
    }

    #[test]
    fn a_second_unparsable_file_does_not_replace_the_first_set_aside() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-send-trust-{}",
            crate::proto::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("nearby_devices.json");
        std::fs::write(path.with_extension("json.bad"), b"older owner decisions").unwrap();
        std::fs::write(&path, b"not json").unwrap();
        let _ = TrustStore::load(&path);
        let kept: Vec<Vec<u8>> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| std::fs::read(entry.unwrap().path()).unwrap())
            .collect();
        assert!(kept.iter().any(|bytes| bytes == b"older owner decisions"));
    }

    /// A list that cannot be read is never overwritten: an explicit change fails while it
    /// stays unreadable, and once it can be read the change is made to the full list.
    #[test]
    fn a_change_after_an_unreadable_list_never_writes_a_partial_one() {
        let (mut first, dir) = store();
        let path = dir.join("nearby_devices.json");
        let denied = "d".repeat(64);
        let sighted = "5".repeat(64);
        let allowed = "a".repeat(64);
        first.set_default(TrustState::Deny).unwrap();
        first.set_state(&denied, TrustState::Deny).unwrap();
        let on_disk = std::fs::read(&path).unwrap();

        // Unreadable: a directory stands where the file was.
        let aside = dir.join("aside.json");
        std::fs::rename(&path, &aside).unwrap();
        std::fs::create_dir(&path).unwrap();
        let mut held = TrustStore::load(&path);
        held.observe(&sighted, "Tablet", None, None, None);
        let error = held.set_state(&allowed, TrustState::Allow).unwrap_err();
        assert!(matches!(error, Error::TrustStore { .. }), "{error}");
        assert!(held.set_default(TrustState::Ask).is_err());
        assert!(held.forget(&denied).is_err());
        assert!(
            path.is_dir(),
            "nothing was written over the unreadable list"
        );
        assert_eq!(
            held.state_of(&allowed),
            TrustState::Ask,
            "the refused change was not kept"
        );

        // Readable again: the same change now lands on the owner's full list.
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&aside, &path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), on_disk);
        held.set_state(&allowed, TrustState::Allow).unwrap();

        let reloaded = TrustStore::load(&path);
        assert_eq!(reloaded.default_state(), TrustState::Deny);
        assert_eq!(reloaded.state_of(&denied), TrustState::Deny);
        assert_eq!(reloaded.state_of(&allowed), TrustState::Allow);
        assert_eq!(reloaded.list().len(), 3);
        // The device only sighted while the list was unreadable took the stored default.
        assert_eq!(reloaded.state_of(&sighted), TrustState::Deny);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strangers_with_a_new_certificate_each_never_push_out_a_known_device() {
        let (mut trust, dir) = store();
        let known = "f".repeat(64);
        trust.set_state(&known, TrustState::Allow).unwrap();
        for stranger in 0..=MAX_UNDECIDED {
            let fingerprint = format!("{stranger:064x}");
            trust.observe(&fingerprint, "", None, None, Some(PROOF_CERTIFICATE));
        }
        assert_eq!(trust.list().len(), MAX_UNDECIDED + 1);
        assert!(trust.owner_knows(&known));
        assert!(!trust.owner_knows(format!("{MAX_UNDECIDED:064x}")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_certificate_proof_is_never_downgraded_to_a_callback() {
        let (mut trust, dir) = store();
        let fingerprint = "a".repeat(64);
        trust.observe(&fingerprint, "Phone", None, None, Some(PROOF_CERTIFICATE));
        trust.mark_callback(&fingerprint);
        trust.observe(&fingerprint, "Phone", None, None, Some(PROOF_CALLBACK));
        assert!(trust.certificate_proven(&fingerprint));
        assert_eq!(trust.list()[0].proof.as_deref(), Some(PROOF_CERTIFICATE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_callback_proof_is_recorded_only_on_an_unproven_record() {
        let (mut trust, dir) = store();
        let fingerprint = "e".repeat(64);
        trust.observe(&fingerprint, "Phone", None, None, None);
        trust.mark_callback(&fingerprint);
        assert!(!trust.certificate_proven(&fingerprint));
        assert_eq!(trust.list()[0].proof.as_deref(), Some(PROOF_CALLBACK));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deny_is_the_state_of_a_device_and_new_devices_take_the_default() {
        let (mut trust, dir) = store();
        let fingerprint = "b".repeat(64);
        trust.observe(&fingerprint, "Phone", None, None, None);
        assert_eq!(trust.state_of(&fingerprint), TrustState::Ask);
        trust.set_state(&fingerprint, TrustState::Deny).unwrap();
        assert_eq!(trust.state_of(&fingerprint), TrustState::Deny);
        assert_eq!(trust.state_of("c".repeat(64)), TrustState::Ask);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_keys_and_allow_defaults_are_typed_refusals() {
        let (mut trust, dir) = store();
        assert_eq!(
            trust.set_state("", TrustState::Allow),
            Err(Error::InvalidFingerprint)
        );
        assert_eq!(
            trust.set_default(TrustState::Allow),
            Err(Error::AllowNotDefault)
        );
        assert_eq!(
            trust.set_label("d".repeat(64), "Name"),
            Err(Error::NotListed)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
