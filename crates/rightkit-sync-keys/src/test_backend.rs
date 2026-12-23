//! A process-local credential backend, so unit tests never reach the OS credential store.

use rightkit_credentials::{Backend, Interaction, Namespace, Result, Secret};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub(crate) struct MemoryBackend(Mutex<HashMap<(String, String), Vec<u8>>>);

impl MemoryBackend {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn items(&self) -> MutexGuard<'_, HashMap<(String, String), Vec<u8>>> {
        self.0.lock().unwrap()
    }
}

fn item(ns: &Namespace, account: &str) -> (String, String) {
    (ns.service().to_string(), account.to_string())
}

impl Backend for MemoryBackend {
    fn name(&self) -> &'static str {
        "memory-test"
    }
    fn durable(&self) -> bool {
        false
    }
    fn get(&self, ns: &Namespace, account: &str, _: Interaction) -> Result<Option<Secret>> {
        Ok(self
            .items()
            .get(&item(ns, account))
            .map(|b| Secret::from_bytes(b.clone())))
    }
    fn exists(&self, ns: &Namespace, account: &str, _: Interaction) -> Result<bool> {
        Ok(self.items().contains_key(&item(ns, account)))
    }
    fn set(&self, ns: &Namespace, account: &str, secret: &Secret, _: Interaction) -> Result<()> {
        self.items()
            .insert(item(ns, account), secret.expose_bytes().to_vec());
        Ok(())
    }
    fn add_if_absent(
        &self,
        ns: &Namespace,
        account: &str,
        secret: &Secret,
        _: Interaction,
    ) -> Result<bool> {
        match self.items().entry(item(ns, account)) {
            std::collections::hash_map::Entry::Occupied(_) => Ok(false),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(secret.expose_bytes().to_vec());
                Ok(true)
            }
        }
    }
    fn delete(&self, ns: &Namespace, account: &str, _: Interaction) -> Result<bool> {
        Ok(self.items().remove(&item(ns, account)).is_some())
    }
}
