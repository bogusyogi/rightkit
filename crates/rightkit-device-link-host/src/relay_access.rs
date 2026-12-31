//! The access list an owner's computer signs for a relay that keeps its own
//! (`@rightkit/relay-worker`): which keys it admits and until when, sent as changes.
//!
//! The owner's relay setting names the relay. One that keeps no list answers 404 and is asked
//! again after [`RELAY_ACCESS_ABSENT`]. The relay takes a change only from an owner's device.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rightkit_http::{Client, ClientConfig, ProxyMode, Request, RetryPolicy, TrustRoots};
use rightkit_mesh::devicelink::identity::DeviceIdentity;
use rightkit_mesh::devicelink::relay_admit::sign_relay_access;
use rightkit_mesh::devicelink::{DeviceLink, PairedDevice};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::consts::{
    RELAY_ACCESS_ABSENT, RELAY_ACCESS_BATCH, RELAY_ACCESS_FILE, RELAY_ACCESS_RETRY_MAX,
    RELAY_ACCESS_RETRY_MIN, RELAY_ACCESS_WAIT,
};
use crate::log;
use crate::settings::{relay_chosen, relay_setting};
use crate::shared::Shared;
use crate::util::{lock, now_ms};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    id: String,
    /// When this computer made the change; the relay keeps the latest.
    at: u64,
    until: Option<u64>,
    allowed: bool,
    /// The guest link that admitted this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pairing: Option<String>,
    #[serde(default)]
    sent: bool,
}

impl Entry {
    fn ended(&self, now: u64) -> bool {
        !self.allowed || self.until.is_some_and(|until| until <= now)
    }
}

/// The changes this computer made, kept so that a restart neither repeats nor forgets one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AccessList {
    relay: String,
    entries: Vec<Entry>,
}

impl AccessList {
    fn use_relay(&mut self, relay: &str) {
        if self.relay != relay {
            self.relay = relay.to_string();
            for entry in &mut self.entries {
                entry.sent = false;
            }
        }
    }

    fn set(
        &mut self,
        id: &str,
        until: Option<u64>,
        allowed: bool,
        pairing: Option<&str>,
        now: u64,
    ) {
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            self.entries.push(Entry {
                id: id.to_string(),
                at: now,
                until,
                allowed,
                pairing: pairing.map(str::to_string),
                sent: false,
            });
            return;
        };
        if pairing.is_some() {
            entry.pairing = pairing.map(str::to_string);
        }
        if entry.until != until || entry.allowed != allowed {
            entry.at = now.max(entry.at.saturating_add(1));
            entry.until = until;
            entry.allowed = allowed;
            entry.sent = false;
        }
    }

    /// Follow the paired devices: an active one is admitted, a guest until its lease ends, and a
    /// revoked one is not. A guest that still waits for its approval keeps the entry its link gave.
    fn follow(&mut self, devices: &[PairedDevice], now: u64) {
        let active = |key: &str| devices.iter().any(|d| d.public_key == key && d.is_active());
        for device in devices {
            if device.is_active() {
                let until = device.guest.as_ref().map(|g| g.lease_expires_ms);
                self.set(&device.public_key, until, true, None, now);
            } else if !device.is_unrevoked() && !active(&device.public_key) {
                self.set(&device.public_key, None, false, None, now);
            }
        }
        self.entries.retain(|e| {
            !e.ended(now) || (!e.sent && !e.allowed) || devices.iter().any(|d| d.public_key == e.id)
        });
    }

    fn admit_link(&mut self, pairing_id: &str, key: &str, until: u64, now: u64) {
        self.set(key, Some(until), true, Some(pairing_id), now);
    }

    /// End what the guest link admitted, except a device that is paired by now.
    fn close_link(&mut self, pairing_id: &str, devices: &[PairedDevice], now: u64) {
        let keys: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.allowed && e.pairing.as_deref() == Some(pairing_id))
            .filter(|e| {
                !devices
                    .iter()
                    .any(|d| d.public_key == e.id && d.is_active())
            })
            .map(|e| e.id.clone())
            .collect();
        for key in keys {
            self.set(&key, None, false, None, now);
        }
    }

    fn unsent(&self) -> Vec<Entry> {
        self.entries
            .iter()
            .filter(|e| !e.sent)
            .take(RELAY_ACCESS_BATCH)
            .cloned()
            .collect()
    }

    /// Mark what was sent, unless it changed while it was on the way.
    fn mark_sent(&mut self, relay: &str, sent: &[Entry]) {
        if self.relay != relay {
            return;
        }
        for entry in &mut self.entries {
            if sent.iter().any(|s| s.id == entry.id && s.at == entry.at) {
                entry.sent = true;
            }
        }
    }
}

fn load(root: &Path) -> Result<AccessList, String> {
    match std::fs::read(root.join(RELAY_ACCESS_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AccessList::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn save(root: &Path, list: &AccessList) -> Result<(), String> {
    let bytes = serde_json::to_vec(list).map_err(|e| e.to_string())?;
    rightkit_fs::ensure_private_dir(root).map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write_private(&root.join(RELAY_ACCESS_FILE), &bytes)
        .map_err(|e| e.to_string())
}

/// The host a relay URL names, as the relay sees it in the request: lowercase, no `:443`.
fn relay_host(relay: &str) -> Option<String> {
    let rest = relay
        .get(..8)
        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))
        .and_then(|_| relay.get(8..))?;
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let host = host.strip_suffix(":443").unwrap_or(&host).to_string();
    (!host.is_empty() && !host.contains('@')).then_some(host)
}

fn body_of(entries: &[Entry]) -> Vec<u8> {
    let list: Vec<Value> = entries
        .iter()
        // Alphabetical, so a build with serde_json's `preserve_order` signs the same bytes.
        .map(|e| json!({ "allowed": e.allowed, "at": e.at, "id": e.id, "until": e.until }))
        .collect();
    Value::Array(list).to_string().into_bytes()
}

fn send(identity: &DeviceIdentity, host: &str, entries: &[Entry]) -> Result<u16, String> {
    let name = host.split(':').next().unwrap_or(host).to_string();
    let config = ClientConfig {
        proxy: ProxyMode::Environment,
        trust: TrustRoots::Platform,
        https_only: true,
        retry: RetryPolicy::none(),
        max_response_bytes: 4096,
        ..ClientConfig::first_party(vec![name])
    }
    .single_deadline(RELAY_ACCESS_WAIT);
    let body = body_of(entries);
    let request = Request::post(format!("https://{host}/access"))
        .header("content-type", "application/json")
        .header("x-relay-key", identity.public_key_hex())
        .header(
            "x-relay-signature",
            sign_relay_access(identity, host, &body),
        )
        .body(body);
    Client::new(config)
        .send_any(&request)
        .map(|response| response.status)
        .map_err(|e| e.to_string())
}

/// When the relay is next asked, and how long the wait after a failure has grown.
pub(crate) struct AccessPace {
    due: Instant,
    wait: Duration,
}

impl Default for AccessPace {
    fn default() -> Self {
        Self {
            due: Instant::now(),
            wait: RELAY_ACCESS_RETRY_MIN,
        }
    }
}

impl Shared {
    /// The relay this computer's owner set, when it may keep an access list.
    fn access_relay(&self) -> Option<String> {
        relay_chosen(&self.p)
            .then(|| relay_setting(&self.p))
            .flatten()
    }

    fn access_edit(&self, relay: &str, edit: impl FnOnce(&mut AccessList)) -> Option<AccessList> {
        let _io = lock(&self.access_io);
        let before = match load(&self.p.root) {
            Ok(list) => list,
            Err(error) => {
                log::warn("device.relay.access_unreadable", json!({ "error": error }));
                return None;
            }
        };
        let mut list = before.clone();
        list.use_relay(relay);
        edit(&mut list);
        if list != before
            && let Err(error) = save(&self.p.root, &list)
        {
            log::warn("device.relay.access_unsaved", json!({ "error": error }));
            return None;
        }
        Some(list)
    }

    /// Admit `key` for an open guest link; false when no relay with a list is set.
    pub(crate) fn relay_access_admit(
        self: &Arc<Self>,
        pairing_id: &str,
        key: &str,
        until: u64,
    ) -> bool {
        let Some(relay) = self.access_relay() else {
            return false;
        };
        let kept = self
            .access_edit(&relay, |list| {
                list.admit_link(pairing_id, key, until, now_ms());
            })
            .is_some();
        let absent = self.relay_access_hurry(&relay);
        kept && !absent
    }

    pub(crate) fn relay_access_close(self: &Arc<Self>, link: &DeviceLink, pairing_id: &str) {
        let (Some(relay), Ok(registry)) = (self.access_relay(), link.registry()) else {
            return;
        };
        self.access_edit(&relay, |list| {
            list.close_link(pairing_id, &registry.devices, now_ms());
        });
        self.relay_access_hurry(&relay);
    }

    /// Send now, whatever an earlier failure said, unless the relay keeps no list (then true).
    fn relay_access_hurry(self: &Arc<Self>, relay: &str) -> bool {
        let absent = lock(&self.access_absent).as_deref() == Some(relay);
        if !absent {
            *lock(&self.access_pace) = AccessPace::default();
        }
        self.relay_access_if_due();
        absent
    }

    /// Whether the relay has taken `key`.
    pub(crate) fn relay_access_taken(&self, key: &str) -> bool {
        let _io = lock(&self.access_io);
        load(&self.p.root).is_ok_and(|list| list.entries.iter().any(|e| e.id == key && e.sent))
    }

    /// Follow the paired devices and send what the relay has not taken, on a thread of its own.
    pub(crate) fn relay_access_if_due(self: &Arc<Self>) {
        let Some(relay) = self.access_relay() else {
            return;
        };
        let Ok(core) = self.core() else {
            return;
        };
        let Ok(registry) = core.link.registry() else {
            return;
        };
        let Some(list) = self.access_edit(&relay, |l| l.follow(&registry.devices, now_ms())) else {
            return;
        };
        if list.unsent().is_empty()
            || Instant::now() < lock(&self.access_pace).due
            || self.stop.load(Ordering::SeqCst)
            || self.access_running.swap(true, Ordering::SeqCst)
        {
            return;
        }
        let shared = self.clone();
        let spawned = std::thread::Builder::new()
            .name(self.p.names.thread("relay-access"))
            .spawn(move || {
                log::thread_ended(
                    "relay_access",
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        shared.relay_access_send(&core.identity, &relay);
                    })),
                );
                shared.access_running.store(false, Ordering::SeqCst);
            });
        if let Err(error) = spawned {
            self.access_running.store(false, Ordering::SeqCst);
            log::error(
                "device.relay.access_thread_failed",
                json!({ "error": error.to_string() }),
            );
        }
    }

    fn relay_access_send(&self, identity: &DeviceIdentity, relay: &str) {
        let Some(host) = relay_host(relay) else {
            return;
        };
        while !self.stop.load(Ordering::SeqCst) {
            let Some(list) = self.access_edit(relay, |_| {}) else {
                return;
            };
            let batch = list.unsent();
            if batch.is_empty() {
                return;
            }
            let outcome = send(identity, &host, &batch);
            let status = outcome.as_ref().ok().copied();
            *lock(&self.access_absent) = (status == Some(404)).then(|| relay.to_string());
            if status.is_some_and(|s| (200..300).contains(&s)) {
                *lock(&self.access_pace) = AccessPace::default();
                self.access_edit(relay, |list| list.mark_sent(relay, &batch));
                log::info(
                    "device.relay.access_sent",
                    json!({ "changes": batch.len() }),
                );
                continue;
            }
            let mut pace = lock(&self.access_pace);
            let wait = if status == Some(404) {
                RELAY_ACCESS_ABSENT
            } else {
                pace.wait
            };
            pace.due = Instant::now() + wait;
            pace.wait = (pace.wait * 2).min(RELAY_ACCESS_RETRY_MAX);
            drop(pace);
            match outcome {
                Ok(status) => log::warn("device.relay.access_refused", json!({ "status": status })),
                Err(error) => log::warn("device.relay.access_failed", json!({ "error": error })),
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests;
