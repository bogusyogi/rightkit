//! The parts of the driver tests' devices and server that only this program uses: the engine's tests include
//! `driver_support` too.

use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{
    AgentHook, Caller, DeviceKeyStore, JobError, JobResult, VaultAccess, VaultHandle,
};
use serde_json::Value;
use zeroize::Zeroizing;

use super::driver_support::*;

/// A device key store of its own, for a host a test builds by hand.
#[derive(Default, Clone)]
pub struct MemKey(pub Arc<Mutex<Option<Vec<u8>>>>);

impl DeviceKeyStore for MemKey {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(held(&self.0).clone().map(Zeroizing::new))
    }
    fn save(&self, key: &[u8]) -> Result<(), String> {
        *held(&self.0) = Some(key.to_vec());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *held(&self.0) = None;
        Ok(())
    }
}

pub struct NoAgent;

impl AgentHook for NoAgent {
    fn call(
        &self,
        _: &Caller<'_>,
        method: &str,
        _: &Value,
        _: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        Err(JobError::new("unknown_method", method))
    }
    fn on_lock(&self) {}
    fn connection_closed(&self, _: u64) {}
    fn attach_vault(&self, _: VaultHandle) {}
}

impl MemServer {
    /// Empties every put a later operation names as a parent, as log compaction does.
    pub fn compact(&self) {
        let mut log = held(&self.0);
        let named: Vec<String> = log.ops.iter().flat_map(|s| s.op.parents.clone()).collect();
        for stored in &mut log.ops {
            if named.contains(&stored.op.revision) {
                stored.op.ciphertext.clear();
            }
        }
    }
}
