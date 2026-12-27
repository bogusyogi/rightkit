//! The state the parts of the host share. The methods are in the module of the part they belong to.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Instant;

use rightkit_mesh::SyncMesh;
use rightkit_mesh::devicelink::host::{CircleLock, ServiceHostStatus};
use rightkit_mesh::devicelink::pair_session::{self, PairingSlot};
use rightkit_mesh::devicelink::relay_repair::RelayRepair;
use rightkit_mesh::devicelink::{DeviceIdentity, DeviceLink};
use rightkit_mesh::pair_stream::PairSlot;

use crate::error::HostError;
use crate::ports::Ports;
use crate::relay_access::AccessPace;

/// Who is at the other end of a request.
pub(crate) enum Peer<'a> {
    /// The endpoint key the mesh proved, in hex.
    Mesh(&'a str),
}

/// What answers the requests of paired computers.
pub(crate) struct Inbound {
    pub(crate) link: Arc<DeviceLink>,
    pub(crate) p: Arc<Ports>,
}

/// The mesh that runs and the settings it was started with.
pub(crate) struct MeshRun {
    pub(crate) mesh: Arc<SyncMesh>,
    pub(crate) relay: Option<String>,
    pub(crate) accept: bool,
    pub(crate) local: bool,
    pub(crate) mailbox: Option<String>,
}

/// The opened identity and what stands on it.
pub(crate) struct Core {
    pub(crate) link: Arc<DeviceLink>,
    pub(crate) identity: Arc<DeviceIdentity>,
    pub(crate) inbound: Arc<Inbound>,
}

#[derive(Default)]
pub(crate) struct HostState {
    pub(crate) pairing: Option<PairingSlot>,
}

pub(crate) type JoinSlot = pair_session::JoinSlot<HostError>;

pub(crate) struct Shared {
    pub(crate) this: Weak<Shared>,
    pub(crate) p: Arc<Ports>,
    pub(crate) core: Mutex<Option<Arc<Core>>>,
    pub(crate) core_failed_at: Mutex<Option<Instant>>,
    pub(crate) host: Mutex<HostState>,
    pub(crate) join: Mutex<Option<Arc<JoinSlot>>>,
    /// Set while this computer joins with a token; the inner value is the token's relay.
    pub(crate) token_join: Mutex<Option<Option<String>>>,
    pub(crate) relay_repair: Mutex<Option<RelayRepair>>,
    pub(crate) relay_enrolling: AtomicBool,
    pub(crate) mesh_failed_at: Mutex<Option<Instant>>,
    pub(crate) up: Mutex<BTreeSet<String>>,
    pub(crate) mesh_up: Mutex<BTreeSet<String>>,
    pub(crate) mesh: Mutex<Option<MeshRun>>,
    /// Held while a mesh starts or stops, so two never run together.
    pub(crate) mesh_start: Mutex<()>,
    pub(crate) mesh_pair: PairSlot,
    pub(crate) wake: (Mutex<bool>, Condvar),
    pub(crate) stop: AtomicBool,
    pub(crate) outbox_io: Mutex<()>,
    pub(crate) check_key_announced: Mutex<Option<String>>,
    pub(crate) pump_due: Mutex<Instant>,
    pub(crate) pump_running: AtomicBool,
    /// Held around every read-change-write of the relay access list.
    pub(crate) access_io: Mutex<()>,
    pub(crate) access_pace: Mutex<AccessPace>,
    pub(crate) access_running: AtomicBool,
    /// The relay that answered it keeps no access list.
    pub(crate) access_absent: Mutex<Option<String>>,
    pub(crate) mail_due: Mutex<Instant>,
    pub(crate) mail_running: AtomicBool,
    pub(crate) mail_woke: AtomicBool,
    pub(crate) mailed: Mutex<BTreeSet<String>>,
    pub(crate) parting: AtomicUsize,
    pub(crate) circle_lock: Mutex<Option<CircleLock>>,
    pub(crate) hosted_elsewhere: Option<ServiceHostStatus>,
}
