//! A [`KeyStore`] that keeps pair keys across restarts, in one sealed private file.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use rightkit_fs::digest::{hex, unhex};
use serde::{Deserialize, Serialize};

use crate::seal::{KeyStore, PairKeys, open, seal};
use crate::MeshError;

const NOBODY: [u8; 32] = [0; 32];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn key32(text: &str) -> Option<[u8; 32]> {
    unhex(text)?.try_into().ok()
}

type Held = HashMap<[u8; 32], Vec<PairKeys>>;

#[derive(Serialize, Deserialize)]
struct KeyRow {
    peer: String,
    epoch: u32,
    send: String,
    recv: String,
}

/// Pair keys kept in one file, sealed under a key derived from the device's seed. Holds the two
/// newest epochs for each peer.
#[derive(Debug)]
pub struct SealedKeyStore {
    record: [u8; 16],
    path: PathBuf,
    wrap: PairKeys,
    held: Mutex<Held>,
}

/// Why the file that was there could not be used. The store then starts empty.
#[derive(Debug)]
pub enum KeysUnreadable {
    Sealed(MeshError),
    Read(std::io::ErrorKind),
}

impl SealedKeyStore {
    /// `domain` separates this key from every other use of `seed`; `record` names the file's
    /// sealed record. Changing either makes an existing file unreadable.
    pub fn open(
        path: PathBuf,
        domain: &[u8],
        record: [u8; 16],
        seed: &[u8; 32],
    ) -> (SealedKeyStore, Option<KeysUnreadable>) {
        let mut material = [domain, seed.as_slice()].concat();
        let mut key = [0u8; 32];
        key.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, &material).as_ref());
        material.fill(0);
        let wrap = PairKeys {
            peer: NOBODY,
            epoch: 1,
            send: key,
            recv: key,
        };
        let held = match std::fs::read(&path) {
            Ok(sealed) => Self::unseal(&wrap, &record, &sealed).map_err(KeysUnreadable::Sealed),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Held::new()),
            Err(error) => Err(KeysUnreadable::Read(error.kind())),
        };
        let (held, unreadable) = match held {
            Ok(held) => (held, None),
            Err(reason) => (Held::new(), Some(reason)),
        };
        (
            SealedKeyStore {
                record,
                path,
                wrap,
                held: Mutex::new(held),
            },
            unreadable,
        )
    }

    fn unseal(wrap: &PairKeys, record: &[u8; 16], sealed: &[u8]) -> Result<Held, MeshError> {
        let (_, mut plain) = open(
            std::slice::from_ref(wrap),
            &NOBODY,
            &NOBODY,
            record,
            sealed,
        )?;
        let rows = serde_json::from_slice::<Vec<KeyRow>>(&plain);
        plain.fill(0);
        let mut held = Held::new();
        for row in rows.map_err(|_| MeshError::Malformed("mailbox key file"))? {
            let (Some(peer), Some(send), Some(recv)) =
                (key32(&row.peer), key32(&row.send), key32(&row.recv))
            else {
                return Err(MeshError::Malformed("mailbox key file"));
            };
            held.entry(peer).or_default().push(PairKeys {
                peer,
                epoch: row.epoch,
                send,
                recv,
            });
        }
        Ok(held)
    }

    fn write(&self, held: &Held) -> Result<(), MeshError> {
        let rows: Vec<KeyRow> = held
            .values()
            .flatten()
            .map(|keys| KeyRow {
                peer: hex(&keys.peer),
                epoch: keys.epoch,
                send: hex(&keys.send),
                recv: hex(&keys.recv),
            })
            .collect();
        let mut plain = serde_json::to_vec(&rows).map_err(|e| MeshError::Store(e.to_string()))?;
        let sealed = seal(&self.wrap, &NOBODY, &self.record, 1, &plain);
        plain.fill(0);
        rightkit_fs::atomic_write_private(&self.path, &sealed?)
            .map_err(|e| MeshError::Store(e.to_string()))
    }

    fn replace(&self, peer: &[u8; 32], keys: Vec<PairKeys>) -> Result<(), MeshError> {
        let mut held = lock(&self.held);
        let before = if keys.is_empty() {
            held.remove(peer)
        } else {
            held.insert(*peer, keys)
        };
        let written = self.write(&held);
        if written.is_err() {
            match before {
                Some(keys) => held.insert(*peer, keys),
                None => held.remove(peer),
            };
        }
        written
    }
}

impl KeyStore for SealedKeyStore {
    fn keys(&self, peer: &[u8; 32]) -> Vec<PairKeys> {
        lock(&self.held).get(peer).cloned().unwrap_or_default()
    }

    fn save(&self, keys: PairKeys) -> Result<(), MeshError> {
        let peer = keys.peer;
        let mut all = self.keys(&peer);
        all.retain(|k| k.epoch != keys.epoch);
        all.push(keys);
        all.sort_by_key(|k| std::cmp::Reverse(k.epoch));
        all.truncate(2);
        self.replace(&peer, all)
    }

    fn forget(&self, peer: &[u8; 32]) -> Result<(), MeshError> {
        if self.keys(peer).is_empty() {
            return Ok(());
        }
        self.replace(peer, Vec::new())
    }
}
