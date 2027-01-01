//! Neutral host seams for replication and device-link replay.
//! The product supplies concrete transport and trust implementations.
use std::fmt::Debug;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerInfo {
    pub endpoint: [u8; 32],
    pub device_id: String,
    pub platform: String,
    pub display_name: Option<String>,
    pub guest: bool,
}

#[derive(Debug)]
pub enum MeshError {
    NotPaired,
    Malformed(&'static str),
    Store(String),
}
impl std::fmt::Display for MeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPaired => f.write_str("not an active paired device"),
            Self::Malformed(m) => write!(f, "malformed message: {m}"),
            Self::Store(m) => write!(f, "store: {m}"),
        }
    }
}
impl std::error::Error for MeshError {}

pub trait PeerTrust: Debug + Send + Sync + 'static {
    fn members(&self) -> Result<Vec<PeerInfo>, MeshError>;
    fn peer_by_device(&self, device_id: &str) -> Result<Option<PeerInfo>, MeshError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub seq: u64,
    pub id: String,
    pub version: u64,
    pub deleted: bool,
}

pub trait RecordStore: Debug + Send + Sync + 'static {
    fn changes_since(
        &self,
        peer: &PeerInfo,
        collection: &str,
        since: u64,
        limit: usize,
    ) -> Vec<Change>;
    fn head(&self, peer: &PeerInfo, collection: &str) -> u64;
    /// Current version of this record, including a retained deletion marker.
    fn version_of(&self, collection: &str, id: &str) -> Option<u64>;
    fn get(&self, peer: &PeerInfo, collection: &str, id: &str) -> Option<Vec<u8>>;
    fn put(
        &self,
        peer: &PeerInfo,
        collection: &str,
        id: &str,
        version: u64,
        body: Option<Vec<u8>>,
    ) -> Result<(), MeshError>;
}
