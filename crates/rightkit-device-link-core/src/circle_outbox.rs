//! The messages a device owes the rest of its circle: the file they wait in, who is owed what
//! when the circle changes, and the loop that delivers them. The host supplies the registry, the
//! signing, the transport and the clock.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::Value;

use crate::circle::CIRCLE_REVOKE_TTL_MS;
use crate::host_support::OutboxEntry;
use crate::link::DeviceLink;
use crate::policy::is_phone;
use crate::{LinkError, PairedDevice, Registry};

/// A fresh message is retried soon until it is this old.
const QUICK_AGE_MS: u64 = 10 * 60 * 1000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The outbox file, owner-only, in the owner-only folder `dir`.
pub struct Outbox<'a> {
    pub dir: &'a Path,
    pub path: PathBuf,
    /// Held around every read-change-write.
    pub io: &'a Mutex<()>,
    /// Told why a save failed.
    pub failed: &'a dyn Fn(String),
}

impl Outbox<'_> {
    /// A missing file is empty; one that cannot be read or parsed is an error, never a reset.
    fn read(&self) -> Result<Vec<OutboxEntry>, String> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("outbox: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("outbox: {e}")),
        }
    }

    fn save(&self, entries: &[OutboxEntry]) {
        let saved = serde_json::to_vec(entries)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                rightkit_fs::ensure_private_dir(self.dir).map_err(|e| e.to_string())?;
                rightkit_fs::atomic_write_private(&self.path, &bytes).map_err(|e| e.to_string())
            });
        if let Err(error) = saved {
            (self.failed)(error);
        }
    }

    pub fn load(&self) -> Vec<OutboxEntry> {
        let _io = lock(self.io);
        self.read().unwrap_or_default()
    }

    /// Queue `entry`, replacing one with its id. An outbox that cannot be read is left as it is.
    pub fn push(&self, entry: OutboxEntry) {
        let _io = lock(self.io);
        let mut entries = match self.read() {
            Ok(entries) => entries,
            Err(error) => {
                (self.failed)(error);
                return;
            }
        };
        entries.retain(|e| e.id != entry.id);
        entries.push(entry);
        self.save(&entries);
    }

    pub fn remove(&self, id: &str) {
        let _io = lock(self.io);
        let mut entries = match self.read() {
            Ok(entries) => entries,
            Err(error) => {
                (self.failed)(error);
                return;
            }
        };
        let before = entries.len();
        entries.retain(|e| e.id != id);
        if entries.len() != before {
            self.save(&entries);
        }
    }
}

/// Why a delivery did not happen.
pub struct Undelivered {
    pub code: String,
    pub retryable: bool,
}

/// What the delivery loop needs of its host.
pub trait PumpHost {
    fn stopped(&self) -> bool;
    fn now_ms(&self) -> u64;
    /// The registry's record of `device_id`: `Ok(None)` when it holds none, `Err` when it cannot be
    /// read, which keeps the message.
    fn record(&self, device_id: &str) -> Result<Option<PairedDevice>, LinkError>;
    /// The message of `entry`, signed for this attempt; `None` drops the entry.
    fn build(&self, entry: &OutboxEntry, now_ms: u64) -> Result<Option<Value>, LinkError>;
    fn deliver(
        &self,
        record: &PairedDevice,
        entry: &OutboxEntry,
        params: &Value,
    ) -> Result<(), Undelivered>;
    /// The recipient could not be reached: leave the message somewhere it will look.
    fn mail(&self, entry: &OutboxEntry, record: &PairedDevice, params: Value);
    /// `entry` was given up on.
    fn expired(&self, entry: &OutboxEntry);
    /// The recipient refused `entry` for good.
    fn refused(&self, entry: &OutboxEntry, code: &str);
}

/// One pass over the outbox. Messages of `removal_method` never expire and are dropped when the
/// removed device is active again. Returns whether a fresh message is still waiting, so another
/// pass is wanted soon; `false` when the host stopped.
pub fn pump(outbox: &Outbox<'_>, removal_method: &str, host: &dyn PumpHost) -> bool {
    let entries = outbox.load();
    let mut unreachable: BTreeSet<String> = BTreeSet::new();
    let mut quick = false;
    for entry in entries {
        if host.stopped() {
            return false;
        }
        let now = host.now_ms();
        let removal = entry.method == removal_method;
        if !removal && now >= entry.expires_ms {
            outbox.remove(&entry.id);
            host.expired(&entry);
            continue;
        }
        // A registry or message that cannot be read now says nothing about the entry: it waits.
        let fresh = now.saturating_sub(entry.created_ms) < QUICK_AGE_MS;
        let record = match host.record(&entry.recipient) {
            Ok(Some(record)) => record,
            Ok(None) => {
                outbox.remove(&entry.id);
                continue;
            }
            Err(_) => {
                quick |= fresh;
                continue;
            }
        };
        if !record.is_active() {
            outbox.remove(&entry.id);
            continue;
        }
        if removal {
            match host.record(&entry.subject) {
                Ok(subject) if subject.as_ref().is_some_and(PairedDevice::is_active) => {
                    outbox.remove(&entry.id);
                    continue;
                }
                Ok(_) => {}
                Err(_) => {
                    quick |= fresh;
                    continue;
                }
            }
        }
        let params = match host.build(&entry, now) {
            Ok(Some(params)) => params,
            Ok(None) => {
                outbox.remove(&entry.id);
                continue;
            }
            Err(_) => {
                quick |= fresh;
                continue;
            }
        };
        if unreachable.contains(&entry.recipient) {
            host.mail(&entry, &record, params);
            continue;
        }
        match host.deliver(&record, &entry, &params) {
            Ok(()) => outbox.remove(&entry.id),
            Err(e) if e.code == "replay" => outbox.remove(&entry.id),
            Err(e) if !e.retryable => {
                // A removal signed with a longer life than is accepted now is signed again.
                let old_removal = removal
                    && e.code == "malformed"
                    && params["expires_at_ms"]
                        .as_u64()
                        .zip(params["issued_at_ms"].as_u64())
                        .is_some_and(|(to, from)| to.saturating_sub(from) > CIRCLE_REVOKE_TTL_MS);
                if !old_removal {
                    outbox.remove(&entry.id);
                }
                host.refused(&entry, &e.code);
            }
            Err(e) => {
                if e.code == "host_unreachable" {
                    host.mail(&entry, &record, params);
                }
                unreachable.insert(entry.recipient.clone());
                quick |= now.saturating_sub(entry.created_ms) < QUICK_AGE_MS;
            }
        }
    }
    quick
}

/// Whether circle messages are sent to this device: active and not a phone.
pub fn pushable(record: &PairedDevice) -> bool {
    record.is_active() && !is_phone(record)
}

/// Who hears of the newly paired `new_id`.
#[derive(Default, PartialEq, Eq, Debug)]
pub struct Announcement {
    /// Send the new device the member list.
    pub list_to_new: bool,
    /// The members to introduce it to.
    pub introduce_to: Vec<String>,
}

pub fn announcement(registry: &Registry, own_id: &str, new_id: &str) -> Announcement {
    if registry.get(new_id).is_some_and(|d| !d.is_active()) {
        return Announcement::default();
    }
    let others: Vec<&PairedDevice> = registry
        .devices
        .iter()
        .filter(|d| d.is_active() && d.device.device_id != new_id && d.device.device_id != own_id)
        .collect();
    Announcement {
        list_to_new: registry.get(new_id).is_some_and(pushable) && !others.is_empty(),
        introduce_to: others
            .iter()
            .filter(|d| pushable(d))
            .map(|d| d.device.device_id.clone())
            .collect(),
    }
}

/// The members a change is told to: every pushable one but `except`.
pub fn told_of(registry: &Registry, except: &str) -> Vec<String> {
    registry
        .devices
        .iter()
        .filter(|d| pushable(d) && d.device.device_id != except)
        .map(|d| d.device.device_id.clone())
        .collect()
}
/// The host's protocol names of the four circle messages built when they are delivered.
pub struct CircleMethods<'a> {
    pub members: &'a str,
    pub introduce: &'a str,
    pub check_key: &'a str,
    pub revoke: &'a str,
}

/// The message `entry` owes, built from the registry as it stands now; any other method sends what
/// was signed when it was queued. `relay` is asked only for a member list.
pub fn build(
    link: &DeviceLink,
    methods: &CircleMethods<'_>,
    entry: &OutboxEntry,
    relay: impl FnOnce() -> Option<String>,
    now: u64,
) -> Result<Option<Value>, LinkError> {
    let method = entry.method.as_str();
    Ok(if method == methods.members {
        to_value(&link.make_member_list(&entry.recipient, relay().as_deref(), now)?)
    } else if method == methods.introduce {
        to_value(&link.make_introduction(&entry.subject, &entry.recipient, now)?)
    } else if method == methods.check_key {
        link.make_check_key_update(&entry.recipient, now)?
            .and_then(|message| to_value(&message))
    } else if method == methods.revoke {
        to_value(&link.make_circle_revoke(&entry.subject, &entry.recipient, now))
    } else {
        entry.signed.clone()
    })
}

fn to_value(message: &impl serde::Serialize) -> Option<Value> {
    serde_json::to_value(message).ok()
}

/// The signed removal of `target` for every member told of it: who, the message, when it lapses.
pub fn revocations(
    link: &DeviceLink,
    registry: &Registry,
    target: &str,
    now: u64,
) -> Vec<(String, Value, u64)> {
    told_of(registry, target)
        .into_iter()
        .filter_map(|to| {
            let message = link.make_circle_revoke(target, &to, now);
            let expires = message.expires_at_ms;
            let value = serde_json::to_value(&message).ok()?;
            Some((to, value, expires))
        })
        .collect()
}

#[cfg(test)]
mod unreadable_registry_tests {
    use super::*;

    struct Unreadable;

    impl PumpHost for Unreadable {
        fn stopped(&self) -> bool {
            false
        }
        fn now_ms(&self) -> u64 {
            1
        }
        fn record(&self, _device_id: &str) -> Result<Option<PairedDevice>, LinkError> {
            Err(LinkError::Vault(
                "the registry could not be read".to_string(),
            ))
        }
        fn build(&self, _entry: &OutboxEntry, _now_ms: u64) -> Result<Option<Value>, LinkError> {
            Ok(None)
        }
        fn deliver(
            &self,
            _record: &PairedDevice,
            _entry: &OutboxEntry,
            _params: &Value,
        ) -> Result<(), Undelivered> {
            Ok(())
        }
        fn mail(&self, _entry: &OutboxEntry, _record: &PairedDevice, _params: Value) {}
        fn expired(&self, _entry: &OutboxEntry) {}
        fn refused(&self, _entry: &OutboxEntry, _code: &str) {}
    }

    #[test]
    fn a_message_waits_while_the_registry_cannot_be_read() {
        let dir = crate::test_support::temp_dir();
        let io = Mutex::new(());
        let outbox = Outbox {
            dir: &dir,
            path: dir.join("outbox.json"),
            io: &io,
            failed: &|_| {},
        };
        outbox.push(OutboxEntry {
            id: "one".into(),
            recipient: "device".into(),
            method: "removal".into(),
            subject: "other".into(),
            created_ms: 0,
            expires_ms: 10,
            signed: None,
        });
        pump(&outbox, "removal", &Unreadable);
        assert_eq!(outbox.load().len(), 1);
    }
}

#[cfg(test)]
mod damaged_file_tests {
    use super::*;

    #[test]
    fn push_keeps_a_damaged_outbox_and_reports_it() {
        let dir = std::env::temp_dir().join(format!("outbox-damaged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("outbox.json");
        std::fs::write(&path, b"{").unwrap();
        let io = Mutex::new(());
        let reported = std::cell::Cell::new(false);
        let failed = |_: String| reported.set(true);
        let outbox = Outbox {
            dir: &dir,
            path: path.clone(),
            io: &io,
            failed: &failed,
        };
        outbox.push(OutboxEntry {
            id: "m1".into(),
            recipient: "r".into(),
            method: "introduce".into(),
            subject: "s".into(),
            created_ms: 1,
            expires_ms: 2,
            signed: None,
        });
        assert!(reported.get());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
