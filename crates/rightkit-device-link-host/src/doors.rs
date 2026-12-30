//! Every way another device can reach this computer, and whether one that is only on the account's list passes it.
//! Such a computer chats, and nothing more.
//!
//! A new service or a new thing the mesh serves for this host is a new [`Door`]: it does not compile until it has its
//! decision in [`Door::listed_passes`].

use std::sync::Arc;

use rightkit_mesh::devicelink::{PairedDevice, RegistryStore, policy};
use rightkit_mesh::{
    BlockingStream, Change, IntroOutcome, Introduction, MeshError, PeerInfo, PeerTrust,
    RecordStore, StreamService,
};
use serde_json::json;

use crate::log;
use crate::util::audit;
use rightkit_fs::digest::hex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Door {
    /// Pairing: open to any device, and the owner confirms it.
    Pair,
    /// Device management, the circle's messages and browser calls.
    Link,
    /// Send's small items.
    Small,
    /// The door chat comes through, with the phone's and the other peer methods.
    Phone,
    /// The terminal tunnel.
    Ssh,
    /// Running a command for the owner.
    OwnerRun,
    /// Enrolling with a relay.
    RelayEnrol,
    /// Send's files.
    Files,
    /// The circle's synced records.
    Records,
    /// The sealed mailbox of a sleeping device.
    Mail,
}

impl Door {
    #[cfg(test)]
    pub(crate) const ALL: [Door; 10] = [
        Door::Pair,
        Door::Link,
        Door::Small,
        Door::Phone,
        Door::Ssh,
        Door::OwnerRun,
        Door::RelayEnrol,
        Door::Files,
        Door::Records,
        Door::Mail,
    ];

    pub(crate) fn listed_passes(self) -> bool {
        match self {
            Door::Pair | Door::Phone => true,
            Door::Link
            | Door::Small
            | Door::Ssh
            | Door::OwnerRun
            | Door::RelayEnrol
            | Door::Files
            | Door::Records
            | Door::Mail => false,
        }
    }

    /// Whether `record` is turned away at this door.
    pub(crate) fn refuses(self, record: &PairedDevice) -> bool {
        policy::is_listed(record) && !self.listed_passes()
    }
}

/// Whether `method`, at the door chat comes through, is refused for `record`: a listed computer gets the chat
/// methods and no other, whatever it says it is.
pub(crate) fn refuses_method(record: &PairedDevice, method: &str) -> bool {
    policy::is_listed(record) && !rightkit_chat_bridge::chat::mesh::METHODS.contains(&method)
}

/// Whether the device whose key is `key` (hex) is turned away at `door`. An unreadable registry turns it away.
pub(crate) fn turned_away(store: &RegistryStore, key: &str, door: Door) -> bool {
    match store.load() {
        Ok(registry) => registry
            .devices
            .iter()
            .any(|record| record.public_key == key && door.refuses(record)),
        Err(error) => {
            log::step_failed("device.link.peer_lookup", error);
            !door.listed_passes()
        }
    }
}

/// The circle's records, with nothing for a computer that may only chat.
#[derive(Debug)]
pub(crate) struct ListedOut {
    pub(crate) store: RegistryStore,
    pub(crate) records: Arc<dyn RecordStore>,
}

impl ListedOut {
    fn out(&self, peer: &PeerInfo) -> bool {
        turned_away(&self.store, &hex(&peer.endpoint), Door::Records)
    }
}

impl RecordStore for ListedOut {
    fn changes_since(
        &self,
        peer: &PeerInfo,
        collection: &str,
        since: u64,
        limit: usize,
    ) -> Vec<Change> {
        if self.out(peer) {
            return Vec::new();
        }
        self.records.changes_since(peer, collection, since, limit)
    }

    fn head(&self, peer: &PeerInfo, collection: &str) -> u64 {
        if self.out(peer) {
            return 0;
        }
        self.records.head(peer, collection)
    }

    fn version_of(&self, collection: &str, id: &str) -> Option<u64> {
        self.records.version_of(collection, id)
    }

    fn get(&self, peer: &PeerInfo, collection: &str, id: &str) -> Option<Vec<u8>> {
        if self.out(peer) {
            return None;
        }
        self.records.get(peer, collection, id)
    }

    fn put(
        &self,
        peer: &PeerInfo,
        collection: &str,
        id: &str,
        version: u64,
        body: Option<Vec<u8>>,
    ) -> Result<(), MeshError> {
        if self.out(peer) {
            return Err(MeshError::NotPaired);
        }
        self.records.put(peer, collection, id, version, body)
    }
}

/// The peers the mailbox of sleeping devices knows: none of those that may only chat.
#[derive(Debug)]
pub(crate) struct ListedHidden {
    pub(crate) store: RegistryStore,
    pub(crate) trust: Arc<dyn PeerTrust>,
}

impl ListedHidden {
    fn shown(&self, peer: Option<PeerInfo>) -> Option<PeerInfo> {
        peer.filter(|p| !turned_away(&self.store, &hex(&p.endpoint), Door::Mail))
    }
}

impl PeerTrust for ListedHidden {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        Ok(self.shown(self.trust.peer(endpoint)?))
    }

    fn peer_by_device(&self, device_id: &str) -> Result<Option<PeerInfo>, MeshError> {
        Ok(self.shown(self.trust.peer_by_device(device_id)?))
    }

    fn members(&self) -> Result<Vec<PeerInfo>, MeshError> {
        let all = self.trust.members()?;
        Ok(all
            .into_iter()
            .filter_map(|p| self.shown(Some(p)))
            .collect())
    }

    fn is_revoked(&self, endpoint: &[u8; 32]) -> Result<bool, MeshError> {
        self.trust.is_revoked(endpoint)
    }

    fn apply_introduction(
        &self,
        from: &PeerInfo,
        introduction: &Introduction,
    ) -> Result<IntroOutcome, MeshError> {
        self.trust.apply_introduction(from, introduction)
    }

    fn apply_revoke(
        &self,
        from: &PeerInfo,
        target_device_id: &str,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        self.trust.apply_revoke(from, target_device_id, now_ms)
    }
}

/// A service behind its door.
pub(crate) struct Gated {
    pub(crate) door: Door,
    pub(crate) store: RegistryStore,
    pub(crate) service: Arc<dyn StreamService>,
}

impl std::fmt::Debug for Gated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gated({:?})", self.door)
    }
}

impl StreamService for Gated {
    fn serve(&self, peer: [u8; 32], stream: BlockingStream) {
        if turned_away(&self.store, &hex(&peer), self.door) {
            audit(
                "link.peer_refused",
                json!({ "door": format!("{:?}", self.door), "reason": "listed_only" }),
            );
            return;
        }
        self.service.serve(peer, stream);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(introduced_by: &str) -> PairedDevice {
        serde_json::from_value(json!({
            "schema_version": 1, "pairing_id": "p", "public_key": "00", "paired_at_ms": 1,
            "device": {"schema_version": 1, "device_id": "d1", "platform": "ios"},
            "revision": 1, "state": {"state": "active"}, "grants": [], "grants_expire_at_ms": null,
            "manage_peers": false, "introduced_by": introduced_by,
        }))
        .expect("a registry record")
    }

    /// Every door, with a computer that is only on the list: chat's door and pairing, and no other.
    #[test]
    fn a_listed_computer_passes_no_door_but_chats() {
        let (listed, paired) = (record(policy::LISTED_BY), record("a-device"));
        for door in Door::ALL {
            let chat_or_pairing = matches!(door, Door::Phone | Door::Pair);
            assert_eq!(door.refuses(&listed), !chat_or_pairing, "{door:?}");
            assert!(!door.refuses(&paired), "{door:?}");
        }
    }

    #[test]
    fn at_the_chat_door_a_listed_computer_gets_chat_methods_only() {
        let listed = record(policy::LISTED_BY);
        for method in rightkit_chat_bridge::chat::mesh::METHODS {
            assert!(!refuses_method(&listed, method), "{method}");
        }
        for method in [
            "phone.hello",
            "usage.read",
            "activity.lease",
            "ledger.history",
            "sync.pull",
            "google.install",
            "presence.report",
            "relay.forward",
            "browser.open",
            "admin.settings",
            "approvals.list",
            "task.send",
            "a.method.added.later",
        ] {
            assert!(refuses_method(&listed, method), "{method}");
            assert!(!refuses_method(&record("a-device"), method), "{method}");
        }
    }
}
