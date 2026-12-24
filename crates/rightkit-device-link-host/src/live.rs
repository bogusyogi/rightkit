//! The mesh that runs now, held by the app in one `static` so its other modules can reach it.

use std::sync::{Arc, Mutex};

use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::{RegistryTrust, SyncMesh};

use crate::ports::Ports;
use crate::util::lock;

/// The running mesh, its trust and this computer's id. Empty while the device link is off.
pub struct LiveMesh {
    mesh: Mutex<Option<Arc<SyncMesh>>>,
    trust: Mutex<Option<Arc<RegistryTrust>>>,
    own_id: Mutex<Option<String>>,
    ports: Mutex<Option<Arc<Ports>>>,
}

impl LiveMesh {
    pub const fn new() -> LiveMesh {
        LiveMesh {
            mesh: Mutex::new(None),
            trust: Mutex::new(None),
            own_id: Mutex::new(None),
            ports: Mutex::new(None),
        }
    }

    pub fn mesh(&self) -> Option<Arc<SyncMesh>> {
        lock(&self.mesh).clone()
    }

    /// This computer's device id, once its identity was opened.
    pub fn own_id(&self) -> Option<String> {
        lock(&self.own_id).clone()
    }

    pub(crate) fn trust(&self) -> Option<Arc<RegistryTrust>> {
        lock(&self.trust).clone()
    }

    pub(crate) fn ports(&self) -> Option<Arc<Ports>> {
        lock(&self.ports).clone()
    }

    pub(crate) fn set_mesh(&self, mesh: Option<Arc<SyncMesh>>) {
        *lock(&self.mesh) = mesh;
    }

    pub(crate) fn set_trust(&self, trust: Option<Arc<RegistryTrust>>) {
        *lock(&self.trust) = trust;
    }

    pub(crate) fn set_own_id(&self, id: String) {
        *lock(&self.own_id) = Some(id);
    }

    pub(crate) fn set_ports(&self, ports: Arc<Ports>) {
        *lock(&self.ports) = Some(ports);
    }
}

impl Default for LiveMesh {
    fn default() -> Self {
        Self::new()
    }
}

/// End every live path to a device that is no longer paired.
pub(crate) fn cut_off_device(p: &Ports, device_id: &str, public_key: &str) {
    p.share.device_removed(device_id);
    let Ok(key) = unhex::<32>(public_key) else {
        return;
    };
    if let Some(mesh) = p.live.mesh() {
        mesh.close_peer(&key);
    }
    p.mail.forget(&key);
}
