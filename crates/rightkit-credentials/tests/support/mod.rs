//! A process-local credential backend: no test reaches the OS credential store.

use rightkit_credentials::{Backend, ConditionalDelete, Interaction, Namespace, Result, Secret};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub struct MemoryBackend {
    map: Mutex<HashMap<(String, String), Secret>>,
    durable: bool,
}

impl MemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// For migration tests: a destination that claims to keep what it is given.
    #[allow(dead_code)]
    pub fn simulating_durable() -> Self {
        Self {
            durable: true,
            ..Self::default()
        }
    }

    fn items(&self) -> MutexGuard<'_, HashMap<(String, String), Secret>> {
        self.map.lock().unwrap()
    }
}

fn item(ns: &Namespace, account: &str) -> (String, String) {
    (ns.service().to_string(), account.to_string())
}

impl Backend for MemoryBackend {
    fn name(&self) -> &'static str {
        "memory-test"
    }
    fn credential_identity(&self, ns: &Namespace, account: &str) -> Result<String> {
        let (service, account) = item(ns, account);
        Ok(format!("memory:{service}\u{1f}{account}"))
    }
    fn durable(&self) -> bool {
        self.durable
    }
    fn get(&self, ns: &Namespace, account: &str, _: Interaction) -> Result<Option<Secret>> {
        Ok(self.items().get(&item(ns, account)).cloned())
    }
    fn exists(&self, ns: &Namespace, account: &str, _: Interaction) -> Result<bool> {
        Ok(self.items().contains_key(&item(ns, account)))
    }
    fn set(&self, ns: &Namespace, account: &str, secret: &Secret, _: Interaction) -> Result<()> {
        self.items().insert(item(ns, account), secret.clone());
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
                slot.insert(secret.clone());
                Ok(true)
            }
        }
    }
    fn delete(&self, ns: &Namespace, account: &str, _: Interaction) -> Result<bool> {
        Ok(self.items().remove(&item(ns, account)).is_some())
    }
    fn delete_if_equals(
        &self,
        ns: &Namespace,
        account: &str,
        expected: &Secret,
        _: Interaction,
    ) -> Result<ConditionalDelete> {
        let mut items = self.items();
        let key = item(ns, account);
        match items.get(&key) {
            None => Ok(ConditionalDelete::Absent),
            Some(found) if found.ct_eq(expected) => {
                items.remove(&key);
                Ok(ConditionalDelete::Deleted)
            }
            Some(_) => Ok(ConditionalDelete::Changed),
        }
    }
}
