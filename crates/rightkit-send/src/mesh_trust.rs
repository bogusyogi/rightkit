//! Trust for paired devices reached over the host's own link, and the proven binding between such a
//! device and its local-network twin: the certificate fingerprint the device sent over that link,
//! at the same canonical IP, one to one. A decision made on one side
//! is mirrored to the other with one retry; a side that could not be written is kept in the diverged
//! list. The host names the folder and files and carries out the local-network side.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::hub_client::write_plain;
use crate::mesh_host::HostBase;
use crate::{Standing, TrustState, lock, now_ms};

/// The file names under the state folder, and how long a seen twin counts as present.
#[derive(Clone, Copy, Debug)]
pub struct TrustNames {
    pub trust: &'static str,
    pub diverged: &'static str,
    pub twins: &'static str,
    pub fresh_ms: u64,
}

/// What the trust store needs from its host.
pub trait TrustHost: HostBase {
    fn wrote(&self, step: &str, result: io::Result<()>);
}

/// Why a decision was not saved.
#[derive(Debug)]
pub enum SaveFailure {
    Encode(serde_json::Error),
    Write(io::Error),
}

impl From<SaveFailure> for io::Error {
    fn from(failure: SaveFailure) -> Self {
        match failure {
            SaveFailure::Encode(error) => io::Error::other(error),
            SaveFailure::Write(error) => error,
        }
    }
}

/// The value in the JSON file at `path`, the default when there is no file. A file that cannot be
/// read or understood is an error: whatever changes a file reads it this way, so it is never
/// written over.
fn read_held<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

/// For a lookup only: nothing is known from a file that cannot be read.
fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    read_held(path).unwrap_or_default()
}

/// The decision `trust` holds for a device.
pub(crate) fn record_in(trust: &HashMap<String, String>, device_id: &str) -> Option<TrustState> {
    trust.get(device_id).and_then(|s| TrustState::parse(s))
}

/// What the last state build saw of a device's local-network twin.
#[derive(Clone, Debug, Default)]
pub struct TwinState {
    pub fp: Option<String>,
    pub bound: bool,
    pub seen_ms: Option<u64>,
}

pub struct MeshTrust<H> {
    pub(crate) host: H,
    names: TrustNames,
    write: Mutex<()>,
    pair: Mutex<()>,
    diverged: Mutex<Option<HashSet<String>>>,
    pub(crate) bindings: Mutex<()>,
    /// The sharing fingerprint each paired device sent over the device link.
    sent: Mutex<Option<HashMap<String, String>>>,
    refused: Mutex<Option<HashSet<String>>>,
    pub(crate) twins: Mutex<Option<HashMap<String, TwinState>>>,
}

impl<H: TrustHost> MeshTrust<H> {
    pub const fn new(host: H, names: TrustNames) -> Self {
        Self {
            host,
            names,
            write: Mutex::new(()),
            pair: Mutex::new(()),
            diverged: Mutex::new(None),
            bindings: Mutex::new(()),
            sent: Mutex::new(None),
            refused: Mutex::new(None),
            twins: Mutex::new(None),
        }
    }

    pub fn twin(&self, device_id: &str) -> TwinState {
        lock(&self.twins)
            .as_ref()
            .and_then(|m| m.get(device_id).cloned())
            .unwrap_or_default()
    }

    /// The twin's fingerprint, when it was seen lately.
    pub fn fresh_fp<'a>(&self, twin: &'a TwinState) -> Option<&'a str> {
        let seen = twin.seen_ms?;
        (now_ms().saturating_sub(seen) <= self.names.fresh_ms)
            .then_some(twin.fp.as_deref())
            .flatten()
    }

    pub fn twins_held(&self) -> usize {
        lock(&self.twins).as_ref().map_or(0, HashMap::len)
    }

    /// Held by a host while it writes both sides of one decision itself.
    pub fn pair(&self) -> MutexGuard<'_, ()> {
        lock(&self.pair)
    }

    fn save<T: Serialize>(&self, file: &Path, value: &T) -> Result<(), SaveFailure> {
        let bytes = serde_json::to_vec_pretty(value).map_err(SaveFailure::Encode)?;
        if let Some(dir) = file.parent() {
            self.host
                .removed("create_dir_all", std::fs::create_dir_all(dir));
        }
        write_plain(file, &bytes).map_err(SaveFailure::Write)
    }

    fn trust_file(&self) -> PathBuf {
        self.host.state_dir().join(self.names.trust)
    }

    pub(crate) fn load_trust(&self) -> HashMap<String, String> {
        read(&self.trust_file())
    }

    pub fn trust_of(&self, device_id: &str) -> TrustState {
        self.trust_of_record(device_id).unwrap_or(TrustState::Ask)
    }

    fn write_trust(&self, device_id: &str, state: TrustState) -> Result<(), SaveFailure> {
        let _guard = lock(&self.write);
        let mut map: HashMap<String, String> =
            read_held(&self.trust_file()).map_err(SaveFailure::Write)?;
        map.insert(device_id.to_string(), state.as_str().to_string());
        self.save(&self.trust_file(), &map)
    }

    fn diverged_file(&self) -> PathBuf {
        self.trust_file().with_file_name(self.names.diverged)
    }

    /// The diverged list, once its file has been read.
    fn diverged_set<'a>(
        &self,
        cache: &'a mut Option<HashSet<String>>,
    ) -> Option<&'a mut HashSet<String>> {
        if cache.is_none() {
            *cache = read_held(&self.diverged_file()).ok();
        }
        cache.as_mut()
    }

    fn set_diverged(&self, device_id: &str, diverged: bool) {
        let mut guard = lock(&self.diverged);
        let Some(set) = self.diverged_set(&mut guard) else {
            self.host.log(
                true,
                "share.trust.diverged_unsaved",
                json!({ "peer": device_id }),
            );
            return;
        };
        let changed = if diverged {
            set.insert(device_id.to_string())
        } else {
            set.remove(device_id)
        };
        if !changed {
            return;
        }
        let file = self.diverged_file();
        if set.is_empty() {
            self.host
                .removed("remove_file", std::fs::remove_file(&file));
            return;
        }
        let mut ids: Vec<&String> = set.iter().collect();
        ids.sort();
        if self.save(&file, &ids).is_err() {
            self.host.log(
                true,
                "share.trust.diverged_unsaved",
                json!({ "peer": device_id }),
            );
        }
    }

    pub(crate) fn is_diverged(&self, device_id: &str) -> bool {
        let mut guard = lock(&self.diverged);
        self.diverged_set(&mut guard)
            .is_some_and(|set| set.contains(device_id))
    }

    fn pair_side(&self, device_id: &str, side: &str, mut write: impl FnMut() -> bool) -> bool {
        if write() {
            return true;
        }
        self.host.log(
            true,
            "share.trust.pair_failed",
            json!({ "peer": device_id, "side": side, "retry": true }),
        );
        if write() {
            return true;
        }
        self.host.log(
            true,
            "share.trust.pair_failed",
            json!({ "peer": device_id, "side": side, "retry": false }),
        );
        false
    }

    pub fn pair_failed(&self, peer: &str, side: &str) {
        self.host.log(
            true,
            "share.trust.pair_failed",
            json!({ "peer": peer, "side": side, "retry": false }),
        );
    }

    /// What the owner's records say now about the local-network device with `fingerprint`: the
    /// answer a host gives for [`crate::supervisor::ShareHost::lan_standing`]. `paired` says
    /// whether a device is paired now, `None` when the list cannot be read. A device that is
    /// nobody's twin is left to its local-network record. Refused: the twin of a paired device
    /// that is denied or no longer paired, the twin of a removed one included.
    pub fn lan_standing(
        &self,
        fingerprint: &str,
        paired: impl FnOnce(&str) -> Option<bool>,
    ) -> Standing {
        let device_id = {
            let _guard = lock(&self.bindings);
            let (Ok(bound), Ok(removed)) = (
                read_held::<HashMap<String, String>>(&self.lan_bindings_file()),
                read_held::<HashMap<String, String>>(&self.removed_file()),
            ) else {
                return Standing::Unknown;
            };
            bound
                .into_iter()
                .find(|(_, fp)| fp.eq_ignore_ascii_case(fingerprint))
                .map(|(device, _)| device)
                .or_else(|| {
                    removed
                        .into_iter()
                        .find(|(fp, _)| fp.eq_ignore_ascii_case(fingerprint))
                        .map(|(_, device)| device)
                })
        };
        let Some(device_id) = device_id else {
            return Standing::Clear;
        };
        match paired(&device_id) {
            Some(true) => {}
            Some(false) => return Standing::Refused,
            None => return Standing::Unknown,
        }
        let _guard = lock(&self.write);
        match read_held::<HashMap<String, String>>(&self.trust_file()) {
            Ok(trust) if record_in(&trust, &device_id) == Some(TrustState::Deny) => {
                Standing::Refused
            }
            Ok(_) => Standing::Clear,
            Err(_) => Standing::Unknown,
        }
    }

    /// The fingerprint each removed device was bound to, with the device it was.
    fn removed_file(&self) -> PathBuf {
        self.unconfirmed_bindings_file()
            .with_extension("removed.json")
    }

    /// The owner decided about `fingerprint` themselves: a removal before it no longer counts.
    fn end_removed(&self, fingerprint: &str) {
        let _guard = lock(&self.bindings);
        let file = self.removed_file();
        let Ok(mut map) = read_held::<HashMap<String, String>>(&file) else {
            return;
        };
        let before = map.len();
        map.retain(|fp, _| !fp.eq_ignore_ascii_case(fingerprint));
        if map.len() != before {
            let saved = self.save(&file, &map);
            self.host.wrote("removed_twin", saved.map_err(Into::into));
        }
    }

    pub fn set_trust(&self, device_id: &str, state: TrustState) -> Result<(), SaveFailure> {
        let _pair = lock(&self.pair);
        self.write_trust(device_id, state)?;
        match self.bound_fp_of(device_id) {
            Some(fp) => {
                let ok = self.pair_side(device_id, "lan", || {
                    self.host.lan().lan_set_trust(&fp, state)
                });
                self.set_diverged(device_id, !ok);
            }
            None => self.set_diverged(device_id, false),
        }
        Ok(())
    }

    pub fn lan_trust_written(&self, fingerprint: &str, state: TrustState) {
        self.end_pause(fingerprint);
        self.end_removed(fingerprint);
        if let Some(device_id) = self.bound_device_of(fingerprint) {
            let ok = self.pair_side(&device_id, "mesh", || {
                self.write_trust(&device_id, state).is_ok()
            });
            self.set_diverged(&device_id, !ok);
            if ok {
                self.host.log(
                    false,
                    "share.trust.shared",
                    json!({ "peer": device_id, "state": state.as_str(), "from": "lan" }),
                );
            }
        }
    }

    pub fn forget_trust(&self, device_id: &str) {
        let _pair = lock(&self.pair);
        {
            let _guard = lock(&self.write);
            match read_held::<HashMap<String, String>>(&self.trust_file()) {
                Ok(mut map) => {
                    if map.remove(device_id).is_some() {
                        let saved = self.save(&self.trust_file(), &map);
                        self.host.wrote("write_trust", saved.map_err(Into::into));
                    }
                }
                Err(error) => self.host.wrote("write_trust", Err(error)),
            }
        }
        if let Some(fp) = self.bound_fp_of(device_id) {
            let ok = self.pair_side(device_id, "lan", || self.host.lan().lan_forget_trust(&fp));
            self.set_diverged(device_id, !ok);
        } else {
            self.set_diverged(device_id, false);
        }
    }

    pub fn lan_trust_forgotten(&self, fingerprint: &str) -> std::io::Result<()> {
        self.end_pause(fingerprint);
        self.end_removed(fingerprint);
        let Some(device_id) = self.bound_device_of(fingerprint) else {
            return Ok(());
        };
        let _guard = lock(&self.write);
        let mut map: HashMap<String, String> = read_held(&self.trust_file())?;
        let saved = if map.remove(&device_id).is_some() {
            self.save(&self.trust_file(), &map).map_err(Into::into)
        } else {
            Ok(())
        };
        self.set_diverged(&device_id, false);
        saved
    }

    pub(crate) fn mirror_trust(
        &self,
        device_id: &str,
        fingerprint: &str,
        mesh: Option<TrustState>,
    ) {
        let _pair = lock(&self.pair);
        let current = self.trust_of_record(device_id);
        if current != mesh {
            return;
        }
        let lan_record = self.host.lan().lan_trust_record(fingerprint);
        match (mesh, lan_record) {
            (Some(state), None) => {
                if self.host.lan().lan_set_trust(fingerprint, state) {
                    self.host.log(
                        false,
                        "share.trust.mirror",
                        json!({ "peer": device_id, "state": state.as_str(), "to": "lan" }),
                    );
                }
            }
            (None, Some(lan)) => {
                if let Some(state) = Some(lan).filter(|s| *s != TrustState::Ask)
                    && self.write_trust(device_id, state).is_ok()
                {
                    self.host.log(
                        false,
                        "share.trust.mirror",
                        json!({ "peer": device_id, "state": state.as_str(), "to": "mesh" }),
                    );
                }
            }
            (Some(TrustState::Allow), Some(TrustState::Ask))
                if self.is_paused(device_id, fingerprint)
                    && self
                        .host
                        .lan()
                        .lan_set_trust(fingerprint, TrustState::Allow) =>
            {
                self.end_pause(fingerprint);
                self.host.log(
                    false,
                    "share.trust.restored",
                    json!({ "peer": device_id, "to": "lan" }),
                );
            }
            _ => {}
        }
    }

    /// Each device whose Allow `retire_unconfirmed_twins` turned into Ask, with the fingerprint
    /// it was held for. The Allow returns only when that device proves that fingerprint; a choice
    /// the owner makes for the fingerprint first ends the entry.
    fn paused_file(&self) -> PathBuf {
        self.unconfirmed_bindings_file()
            .with_extension("paused.json")
    }

    fn is_paused(&self, device_id: &str, fingerprint: &str) -> bool {
        read::<HashMap<String, String>>(&self.paused_file())
            .get(device_id)
            .is_some_and(|fp| fp.eq_ignore_ascii_case(fingerprint))
    }

    fn pause(&self, device_id: &str, fingerprint: &str) {
        let _guard = lock(&self.write);
        let saved = read_held::<HashMap<String, String>>(&self.paused_file())
            .map_err(SaveFailure::Write)
            .and_then(|mut map| {
                map.insert(device_id.to_string(), fingerprint.to_string());
                self.save(&self.paused_file(), &map)
            });
        self.host.wrote("pause_trust", saved.map_err(Into::into));
    }

    fn end_pause(&self, fingerprint: &str) {
        let _guard = lock(&self.write);
        let file = self.paused_file();
        let Ok(mut map) = read_held::<HashMap<String, String>>(&file) else {
            return;
        };
        let before = map.len();
        map.retain(|_, fp| !fp.eq_ignore_ascii_case(fingerprint));
        if map.len() == before {
            return;
        }
        if map.is_empty() {
            self.host
                .removed("remove_file", std::fs::remove_file(&file));
        } else {
            let saved = self.save(&file, &map);
            self.host.wrote("pause_trust", saved.map_err(Into::into));
        }
    }

    fn trust_of_record(&self, device_id: &str) -> Option<TrustState> {
        record_in(&self.load_trust(), device_id)
    }

    fn bound_device_of(&self, fingerprint: &str) -> Option<String> {
        let _guard = lock(&self.bindings);
        self.load_lan_bindings()
            .into_iter()
            .find(|(_, fp)| fp.eq_ignore_ascii_case(fingerprint))
            .map(|(device, _)| device)
    }

    fn bound_fp_of(&self, device_id: &str) -> Option<String> {
        let _guard = lock(&self.bindings);
        self.load_lan_bindings().get(device_id).cloned()
    }

    /// Holds only bindings to a fingerprint the paired device sent.
    fn lan_bindings_file(&self) -> PathBuf {
        self.unconfirmed_bindings_file()
            .with_extension("linked.json")
    }

    /// Bindings stored without a fingerprint from the paired device.
    fn unconfirmed_bindings_file(&self) -> PathBuf {
        self.trust_file().with_file_name(self.names.twins)
    }

    pub(crate) fn load_lan_bindings(&self) -> HashMap<String, String> {
        read(&self.lan_bindings_file())
    }

    fn save_lan_bindings(&self, map: &HashMap<String, String>) {
        if let Err(failure) = self.save(&self.lan_bindings_file(), map) {
            self.host.failed(
                "share.lan_bindings_write_failed",
                io::Error::from(failure).to_string(),
            );
        }
    }

    pub(crate) fn bind_lan_twin(
        &self,
        peer_ip: impl FnOnce() -> Option<std::net::IpAddr>,
        device_id: &str,
        fingerprint: &str,
        lan_ip: std::net::IpAddr,
    ) -> bool {
        let _guard = lock(&self.bindings);
        let proven = peer_ip().is_some_and(|mesh| mesh.to_canonical() == lan_ip.to_canonical());
        if !proven {
            self.lan_twin_refused(device_id, "ip_unverified");
            return false;
        }
        let sent = lock(&self.sent)
            .as_ref()
            .and_then(|m| m.get(device_id).cloned());
        if sent.as_deref() != Some(fingerprint) {
            self.lan_twin_refused(device_id, "fingerprint_unconfirmed");
            return false;
        }
        let Ok(mut map) = read_held::<HashMap<String, String>>(&self.lan_bindings_file()) else {
            self.lan_twin_refused(device_id, "bindings_unreadable");
            return false;
        };
        if map.contains_key(device_id) || map.values().any(|f| f == fingerprint) {
            return false;
        }
        map.insert(device_id.to_string(), fingerprint.to_string());
        self.save_lan_bindings(&map);
        self.host
            .log(false, "share.lan_twin.bound", json!({ "peer": device_id }));
        true
    }

    /// Takes the sharing fingerprint `device_id` sent over the device link. The caller vouches
    /// that the link authenticated the sender. A binding to any other fingerprint ends.
    pub fn note_share_fingerprint(&self, device_id: &str, fingerprint: &str) {
        let fingerprint = fingerprint.to_ascii_lowercase();
        let _guard = lock(&self.bindings);
        if let Ok(mut map) = read_held::<HashMap<String, String>>(&self.lan_bindings_file())
            && map
                .get(device_id)
                .is_some_and(|bound| *bound != fingerprint)
        {
            map.remove(device_id);
            self.save_lan_bindings(&map);
        }
        lock(&self.sent)
            .get_or_insert_with(HashMap::new)
            .insert(device_id.to_string(), fingerprint);
    }

    /// Bindings stored without a fingerprint from the paired device are not used, and an Allow
    /// held for such a fingerprint becomes Ask. Kept until the local-network service has taken
    /// every change.
    pub fn retire_unconfirmed_twins(&self) {
        let file = self.unconfirmed_bindings_file();
        // Trust can be read and written only while the service runs.
        if !file.exists() || self.host.lan().lan_failure_phase("").is_none() {
            return;
        }
        let Ok(mut left) = read_held::<HashMap<String, String>>(&file) else {
            return;
        };
        let linked = {
            let _guard = lock(&self.bindings);
            self.load_lan_bindings()
        };
        left.retain(|device_id, fp| {
            if linked.values().any(|l| l == &*fp)
                || self.host.lan().lan_trust_record(fp) != Some(TrustState::Allow)
            {
                return false;
            }
            self.pause(device_id, fp);
            !self.host.lan().lan_set_trust(fp, TrustState::Ask)
        });
        if left.is_empty() {
            self.host
                .removed("remove_file", std::fs::remove_file(&file));
        } else {
            let saved = self.save(&file, &left);
            self.host.wrote("retire_twins", saved.map_err(Into::into));
        }
    }

    pub fn unbind_lan_twin(&self, device_id: &str) {
        let _guard = lock(&self.bindings);
        if let Some(sent) = lock(&self.sent).as_mut() {
            sent.remove(device_id);
        }
        if let Ok(mut map) = read_held::<HashMap<String, String>>(&self.lan_bindings_file())
            && let Some(fingerprint) = map.remove(device_id)
        {
            // Remembered before the binding goes; a binding that cannot be remembered stays,
            // and the paired list refuses it.
            let file = self.removed_file();
            let remembered = read_held::<HashMap<String, String>>(&file)
                .map_err(SaveFailure::Write)
                .and_then(|mut removed| {
                    removed.insert(fingerprint, device_id.to_string());
                    self.save(&file, &removed)
                });
            match remembered {
                Ok(()) => self.save_lan_bindings(&map),
                Err(failure) => self.host.wrote("removed_twin", Err(failure.into())),
            }
        }
    }

    pub(crate) fn lan_twin_refused(&self, device_id: &str, reason: &'static str) {
        let fresh = lock(&self.refused)
            .get_or_insert_with(HashSet::new)
            .insert(format!("{device_id}|{reason}"));
        if fresh {
            self.host.log(
                true,
                "share.lan_twin.refused",
                json!({ "peer": device_id, "reason": reason }),
            );
        }
    }
}
