//! The household links and capability leases one computer holds, each open for a window on its own
//! clock. The host stores the file, locks around it, names the longest window and decides who may
//! change it.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::circle::{ExpiryWindow, HouseholdAccess, HouseholdLink, RemoteCapabilityLease};
use crate::sync::collections;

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

/// A parameter refusal or a failed write, as the code and message a host answers with.
#[derive(Debug)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    fn params(message: impl Into<String>) -> Self {
        Refusal {
            code: "invalid_params",
            message: message.into(),
        }
    }

    fn new(code: &'static str, message: impl ToString) -> Self {
        Refusal {
            code,
            message: message.to_string(),
        }
    }
}

fn text<'a>(params: &'a Value, key: &str) -> Result<&'a str, Refusal> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Refusal::params(format!("missing `{key}`")))
}

fn ttl(params: &Value, default_ms: u64) -> u64 {
    params
        .get("ttlMs")
        .and_then(Value::as_u64)
        .unwrap_or(default_ms)
}

/// How long a window lasts when none is asked for, and at most.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub default_ms: u64,
    pub max_ms: u64,
}

/// Where the host keeps the file and how it locks around it. `unreadable` is told of a file that
/// cannot be parsed, which then counts as empty.
pub struct HouseholdStore<'a> {
    pub path: &'a Path,
    pub lock: &'a Mutex<()>,
    pub unreadable: fn(&Path),
    pub now_ms: fn() -> u64,
}

impl HouseholdStore<'_> {
    fn held(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> HouseholdFile {
        match std::fs::read(self.path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|_| {
                (self.unreadable)(self.path);
                HouseholdFile::default()
            }),
            Err(_) => HouseholdFile::default(),
        }
    }

    fn write(&self, file: &HouseholdFile, code: &'static str) -> Result<(), Refusal> {
        let raw = serde_json::to_vec(file).map_err(|e| Refusal::new(code, e))?;
        rightkit_fs::atomic_write(self.path, &raw).map_err(|e| Refusal::new(code, e))?;
        Ok(())
    }

    /// Link to or revoke the peer a call names. The caller has already proven the owner.
    pub fn set(
        &self,
        local_device_id: &str,
        params: &Value,
        window: Window,
    ) -> Result<Value, Refusal> {
        let peer = text(params, "peerDeviceId")?;
        let _io = self.held();
        let mut file = self.read();
        let now = (self.now_ms)();
        if params.get("revoke").and_then(Value::as_bool) == Some(true) {
            file.revoke(peer);
        } else {
            let endpoint = text(params, "peerEndpoint")?;
            if !is_endpoint(endpoint) {
                return Err(Refusal::params("`peerEndpoint` is 64 hex characters"));
            }
            let asked = ttl(params, window.default_ms);
            file.link(local_device_id, peer, endpoint, now, asked, window.max_ms);
        }
        self.write(&file, "household_not_kept")?;
        let rows: Vec<Value> = file
            .links
            .iter()
            .map(|a| {
                json!({
                    "peerDeviceId": a.link.peer_device_id,
                    "revoked": a.link.revoked,
                    "live": a.carries_at(collections::SHARE_GRANT_VIEW, now),
                    "remainingMs": a.window.remaining_ms(now),
                })
            })
            .collect();
        Ok(json!({ "household": rows }))
    }

    /// Lease a capability to a device as a call asks. The caller has already proven the owner.
    pub fn lease(&self, params: &Value, window: Window) -> Result<Value, Refusal> {
        let capability = text(params, "capability")?;
        let device = text(params, "deviceId")?;
        let asked = ttl(params, window.default_ms);
        let _io = self.held();
        let mut file = self.read();
        let now = (self.now_ms)();
        let remaining = file.lease(capability, device, now, asked, window.max_ms);
        self.write(&file, "lease_not_kept")?;
        Ok(json!({ "capability": capability, "deviceId": device, "remainingMs": remaining }))
    }

    /// Every capability work from `origin` needs must be leased to it now.
    pub fn require_leases<'c>(
        &self,
        capabilities: impl IntoIterator<Item = &'c String>,
        origin: &str,
    ) -> Result<(), Refusal> {
        let now = (self.now_ms)();
        let file = {
            let _io = self.held();
            self.read()
        };
        for capability in capabilities {
            if !file.leased(capability, origin, now) {
                return Err(Refusal::new(
                    "lease_expired",
                    format!("{origin} holds no live lease for {capability}"),
                ));
            }
        }
        Ok(())
    }
}

fn is_endpoint(text: &str) -> bool {
    rightkit_fs::digest::unhex(text).is_some_and(|bytes| bytes.len() == 32)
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

#[cfg(test)]
mod store_tests {
    use super::*;

    const WINDOW: Window = Window {
        default_ms: 500,
        max_ms: 100,
    };

    #[test]
    fn a_leased_capability_is_required_for_its_device_only() {
        let path = std::env::temp_dir().join(format!("household-{}.json", std::process::id()));
        let lock = Mutex::new(());
        let store = HouseholdStore {
            path: &path,
            lock: &lock,
            unreadable: |_| {},
            now_ms: || 1_000,
        };
        let refused = store.lease(&json!({}), WINDOW).unwrap_err();
        assert_eq!(refused.message, "missing `capability`");
        let leased = store
            .lease(&json!({ "capability": "run", "deviceId": "a" }), WINDOW)
            .unwrap();
        assert_eq!(leased["remainingMs"], 100);
        let needed = ["run".to_string()];
        assert!(store.require_leases(&needed, "a").is_ok());
        let refused = store.require_leases(&needed, "b").unwrap_err();
        assert_eq!(refused.code, "lease_expired");
        let _ = std::fs::remove_file(&path);
    }
}
