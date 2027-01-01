//! The shared journal knows no mesh. It asks the host who the paired devices are and hands the host a
//! record store in its own neutral types; this is Prana's mesh on both sides of that boundary.

use std::sync::Arc;

use rightkit_agent_task_journal as journal;
use rightkit_mesh as mesh;

fn peer_out(peer: mesh::PeerInfo) -> journal::PeerInfo {
    journal::PeerInfo {
        endpoint: peer.endpoint,
        device_id: peer.device_id,
        platform: peer.platform,
        display_name: peer.display_name,
        guest: peer.guest,
    }
}

fn peer_in(peer: &mesh::PeerInfo) -> journal::PeerInfo {
    peer_out(peer.clone())
}

pub(crate) fn error_out(error: mesh::MeshError) -> journal::MeshError {
    match error {
        mesh::MeshError::NotPaired => journal::MeshError::NotPaired,
        mesh::MeshError::Malformed(what) => journal::MeshError::Malformed(what),
        mesh::MeshError::Store(what) => journal::MeshError::Store(what),
        // Only a store failure is worth another try. A record that cannot be opened (no key yet, bad
        // seal) or any other refusal counts against the journal's bounded strikes, as it did before.
        other => journal::MeshError::Malformed(other.code()),
    }
}

pub(crate) fn error_in(error: journal::MeshError) -> mesh::MeshError {
    match error {
        journal::MeshError::NotPaired => mesh::MeshError::NotPaired,
        journal::MeshError::Malformed(what) => mesh::MeshError::Malformed(what),
        journal::MeshError::Store(what) => mesh::MeshError::Store(what),
    }
}

/// The mesh's paired devices, as the journal asks for them. The same registry, pairing and revocation
/// checks: every answer is the mesh trust's own.
#[derive(Debug)]
pub struct JournalTrust(pub Arc<dyn mesh::PeerTrust>);

impl journal::PeerTrust for JournalTrust {
    fn members(&self) -> Result<Vec<journal::PeerInfo>, journal::MeshError> {
        self.0
            .members()
            .map(|peers| peers.into_iter().map(peer_out).collect())
            .map_err(error_out)
    }

    fn peer_by_device(
        &self,
        device_id: &str,
    ) -> Result<Option<journal::PeerInfo>, journal::MeshError> {
        self.0
            .peer_by_device(device_id)
            .map(|peer| peer.map(peer_out))
            .map_err(error_out)
    }
}

/// The journal's record store, as the mesh syncs it.
#[derive(Debug)]
pub struct MeshRecords<S>(pub S);

impl<S: journal::RecordStore> mesh::RecordStore for MeshRecords<S> {
    fn changes_since(
        &self,
        peer: &mesh::PeerInfo,
        collection: &str,
        since: u64,
        limit: usize,
    ) -> Vec<mesh::Change> {
        self.0
            .changes_since(&peer_in(peer), collection, since, limit)
            .into_iter()
            .map(|change| mesh::Change {
                seq: change.seq,
                id: change.id,
                version: change.version,
                deleted: change.deleted,
            })
            .collect()
    }

    fn head(&self, peer: &mesh::PeerInfo, collection: &str) -> u64 {
        self.0.head(&peer_in(peer), collection)
    }

    fn version_of(&self, collection: &str, id: &str) -> Option<u64> {
        self.0.version_of(collection, id)
    }

    fn get(&self, peer: &mesh::PeerInfo, collection: &str, id: &str) -> Option<Vec<u8>> {
        self.0.get(&peer_in(peer), collection, id)
    }

    fn put(
        &self,
        peer: &mesh::PeerInfo,
        collection: &str,
        id: &str,
        version: u64,
        body: Option<Vec<u8>>,
    ) -> Result<(), mesh::MeshError> {
        self.0
            .put(&peer_in(peer), collection, id, version, body)
            .map_err(error_in)
    }
}
