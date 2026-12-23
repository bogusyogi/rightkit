//! The household links and capability leases one computer holds, each open for a window on its own
//! clock. The host stores the file, locks around it, names the longest window and decides who may
//! change it.

use serde::{Deserialize, Serialize};

use crate::circle::{ExpiryWindow, HouseholdAccess, HouseholdLink, RemoteCapabilityLease};

#[derive(Default, Serialize, Deserialize)]
pub struct HouseholdFile {
    pub links: Vec<HouseholdAccess>,
    pub leases: Vec<RemoteCapabilityLease>,
}

impl HouseholdFile {
    /// Replace any link to `peer_device_id` with a new one.
    pub fn link(
        &mut self,
        local_device_id: &str,
        peer_device_id: &str,
        peer_endpoint: &str,
        now_ms: u64,
        ttl_ms: u64,
        max_ttl_ms: u64,
    ) {
        self.links
            .retain(|a| a.link.peer_device_id != peer_device_id);
        self.links.push(HouseholdAccess {
            link: HouseholdLink {
                local_device_id: local_device_id.to_string(),
                peer_device_id: peer_device_id.to_string(),
                peer_endpoint: peer_endpoint.to_string(),
                created_ms: now_ms,
                revoked: false,
            },
            window: ExpiryWindow::new(now_ms, ttl_ms, max_ttl_ms),
        });
    }

    pub fn revoke(&mut self, peer_device_id: &str) {
        for held in self
            .links
            .iter_mut()
            .filter(|a| a.link.peer_device_id == peer_device_id)
        {
            held.link.revoked = true;
        }
    }

    /// Lease `capability` to `device_id`, replacing its earlier lease of it and dropping every
    /// ended one. Returns how long the new lease has left.
    pub fn lease(
        &mut self,
        capability: &str,
        device_id: &str,
        now_ms: u64,
        ttl_ms: u64,
        max_ttl_ms: u64,
    ) -> u64 {
        self.leases.retain(|l| {
            l.window.live_at(now_ms) && !(l.capability == capability && l.device_id == device_id)
        });
        let lease = RemoteCapabilityLease {
            capability: capability.to_string(),
            device_id: device_id.to_string(),
            window: ExpiryWindow::new(now_ms, ttl_ms, max_ttl_ms),
        };
        let remaining = lease.window.remaining_ms(now_ms);
        self.leases.push(lease);
        remaining
    }

    /// Whether `device_id` holds a live lease of `capability`.
    pub fn leased(&self, capability: &str, device_id: &str, now_ms: u64) -> bool {
        self.leases
            .iter()
            .any(|lease| lease.allows(capability, device_id, now_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lease_is_for_one_device_and_ends() {
        let mut file = HouseholdFile::default();
        assert_eq!(file.lease("run", "a", 1_000, 500, 100), 100);
        assert!(file.leased("run", "a", 1_050));
        assert!(!file.leased("run", "b", 1_050));
        assert!(!file.leased("run", "a", 2_000));
        file.lease("see", "a", 2_000, 50, 100);
        assert_eq!(file.leases.len(), 1);
    }

    #[test]
    fn a_new_link_replaces_the_old_one_and_revoke_keeps_the_row() {
        let mut file = HouseholdFile::default();
        file.link("me", "peer", "aa", 1, 10, 100);
        file.link("me", "peer", "bb", 2, 10, 100);
        assert_eq!(file.links.len(), 1);
        file.revoke("peer");
        assert!(file.links[0].link.revoked);
        assert_eq!(file.links[0].link.peer_endpoint, "bb");
    }
}
