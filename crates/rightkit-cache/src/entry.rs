//! Typed, versioned JSON entries in a private [`DiskCache`]. The host passes the folder and the
//! size cap; each entry is addressed by name and format version.

use std::path::PathBuf;

use serde::{de::DeserializeOwned, Serialize};

use crate::{Config, DiskCache, Key, PutOutcome};

pub struct Entries {
    folder: PathBuf,
    max_bytes: u64,
}

impl Entries {
    pub fn new(folder: PathBuf, max_bytes: u64) -> Self {
        Self { folder, max_bytes }
    }

    fn store(&self) -> std::io::Result<DiskCache> {
        DiskCache::open(
            self.folder.clone(),
            Config::new(self.max_bytes).owner_only(),
        )
    }

    pub fn get<T: DeserializeOwned>(&self, name: &str, version: u32) -> Option<T> {
        let body = self.store().ok()?.get(&key(name, version))?;
        serde_json::from_slice(&body).ok()
    }

    pub fn put<T: Serialize>(&self, name: &str, version: u32, data: &T) -> std::io::Result<()> {
        let body = serde_json::to_vec(data).map_err(std::io::Error::other)?;
        match self.store()?.put(&key(name, version), &body)? {
            PutOutcome::Stored => Ok(()),
            PutOutcome::TooLarge => Err(std::io::Error::other(format!(
                "{name} is larger than the cache"
            ))),
        }
    }
}

fn key(name: &str, version: u32) -> Key {
    Key::new(&[name, &version.to_string()])
}
