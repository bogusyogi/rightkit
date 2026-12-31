//! The parts of the driver tests' devices and server that only this program uses: the engine's tests include
//! `driver_support` too.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// Nobody asks for a sync here: a save on either device is on the other in far less than the minute between two passes.
#[test]
fn a_save_reaches_the_other_device_by_itself_in_both_directions() -> R {
    let server = MemServer::default();
    held(&server.0).live = true;
    let (first, second) = two_devices(&server)?;
    let arrives = |on: &Device, title: &str| -> R<Duration> {
        let started = Instant::now();
        while !on.titles()?.iter().any(|t| t == title) {
            if started.elapsed() > Duration::from_secs(10) {
                return Err(format!("{title} did not arrive"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(started.elapsed())
    };
    for (from, to, title) in [
        (&first, &second, "Saved on the first"),
        (&second, &first, "Saved on the second"),
        (&first, &second, "And once more"),
    ] {
        from.save(None, &from.first_collection()?, title)?;
        let took = arrives(to, title)?;
        println!("{title}: {} ms", took.as_millis());
        assert!(took < Duration::from_secs(2), "{title}: {took:?}");
    }
    Ok(())
}
