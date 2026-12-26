//! The deciding computer's side of guest relay admission: one minter's `close`, `bootstrap` or
//! `guest` call applied to the state file, and the admit list the relay reads. Who may call, the
//! file names, the lock and the bounds are the host's.

use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde_json::Value;

use crate::host_support::{
    AdmitPairing, StateError, admit_state_read, admit_state_save, write_group_readable,
};
use crate::link::DeviceLink;
use crate::registry::PairedDevice;
use crate::relay_admit::{
    AdmitBounds, AdmitClaim, AdmitRefusal, GuestClaim, admit_entries, is_id_hex, prune_admitted,
    register, render_admit_file,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug)]
pub enum ApplyError {
    BadPairingId,
    BadOp,
    Refused(AdmitRefusal),
    State(StateError),
}

/// Where the registrations are kept.
pub struct AdmitFile<'a> {
    pub root: &'a Path,
    pub state_file: &'a str,
    /// Held around every read-change-write of the state file and the admit list.
    pub io: &'a Mutex<()>,
}

/// What [`AdmitFile::publish`] did.
#[derive(Debug)]
pub struct Published {
    /// Set when the pruned state could not be saved.
    pub state_error: Option<StateError>,
    /// `Ok(None)`: the list was already current. `Ok(Some((entries, enrolments)))`: written.
    pub list: io::Result<Option<(usize, usize)>>,
}

impl AdmitFile<'_> {
    /// Apply `params` (`op`, `pairingId` and the claim's fields) for `caller`, whom the host has
    /// already checked may admit devices. Returns the op.
    pub fn apply<'p>(
        &self,
        link: &DeviceLink,
        caller: &PairedDevice,
        params: &'p Value,
        bounds: &AdmitBounds,
        now: u64,
    ) -> Result<&'p str, ApplyError> {
        let text = |name: &str| params.get(name).and_then(Value::as_str).unwrap_or("");
        let number = |name: &str| params.get(name).and_then(Value::as_u64).unwrap_or(0);
        let op = params.get("op").and_then(Value::as_str).unwrap_or("");
        let pairing_id = text("pairingId");
        if !is_id_hex(pairing_id) {
            return Err(ApplyError::BadPairingId);
        }
        let minted_by = caller.device.device_id.as_str();
        let _io = lock(self.io);
        let mut state: Vec<AdmitPairing> =
            admit_state_read(self.root, self.state_file).map_err(ApplyError::State)?;
        state.retain(|p| p.live(now));
        match op {
            "close" => {
                let at = state
                    .iter()
                    .position(|p| p.minted_by == minted_by && p.pairing_id == pairing_id);
                if let Some(at) = at {
                    state.remove(at);
                }
            }
            "bootstrap" | "guest" => {
                let claim = AdmitClaim {
                    minted_by,
                    minter_key: &caller.public_key,
                    pairing_id,
                    bootstrap_key: text("bootstrapKey"),
                    bootstrap_until_ms: number("expiresAtMs"),
                    lease_expires_at_ms: number("leaseExpiresAtMs"),
                    guest: (op == "guest").then(|| GuestClaim {
                        key: text("guestKey"),
                        until_ms: number("guestUntilMs"),
                        nonce: text("nonce"),
                        signature: text("signature"),
                    }),
                };
                // A registry that cannot be read counts every key as revoked (fail closed).
                let revoked = |key: &str| match link.registry() {
                    Ok(r) => r
                        .devices
                        .iter()
                        .any(|d| d.public_key == key && !d.is_unrevoked()),
                    Err(_) => true,
                };
                register(&mut state, &claim, now, bounds, revoked).map_err(ApplyError::Refused)?;
            }
            _ => return Err(ApplyError::BadOp),
        }
        admit_state_save(self.root, self.state_file, &state).map_err(ApplyError::State)?;
        Ok(op)
    }

    /// Prune the registrations and rewrite the admit list at `path` if it changed. When the paired
    /// devices cannot be read, both files stay as they are.
    pub fn publish(&self, link: &DeviceLink, path: &Path, now: u64) -> Published {
        let _io = lock(self.io);
        let devices = match link.registry() {
            Ok(registry) => registry.devices,
            Err(error) => {
                return Published {
                    state_error: None,
                    list: Err(io::Error::other(error)),
                };
            }
        };
        let mut state = match admit_state_read(self.root, self.state_file) {
            Ok(state) => state,
            Err(error) => {
                return Published {
                    state_error: Some(error),
                    list: Err(io::Error::other("the admit state could not be read")),
                };
            }
        };
        let mut state_error = None;
        if prune_admitted(&mut state, &devices, now) {
            state_error = admit_state_save(self.root, self.state_file, &state).err();
        }
        let entries = admit_entries(link.identity().public_key_hex(), &devices, &state, now);
        let text = render_admit_file(&entries);
        let list = if std::fs::read_to_string(path).is_ok_and(|current| current == text) {
            Ok(None)
        } else {
            write_group_readable(path, &text).map(|()| Some((entries.len(), state.len())))
        };
        Published { state_error, list }
    }
}

#[cfg(test)]
mod tests;
