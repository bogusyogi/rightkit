//! Daemon calls behind a host's gated commands: the device registry and device link (`devices.*`)
//! and the competing-solution results of an orchestrated task. The host keeps the command names, the
//! permission check and the method names, and supplies the transport and the failure it answers.

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::command_policy::GateRefusal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceScopeGrant {
    pub workspace_id: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRecord {
    pub id: String,
    pub name: String,
    pub paired_at_ms: u64,
    pub last_seen_at_ms: Option<u64>,
    pub scopes: Vec<DeviceScopeGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInvitation {
    pub pairing_id: String,
    pub invitation: String,
    pub short_code: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PairingState {
    Pending,
    Approved,
    Declined,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingDecision {
    pub pairing_id: String,
    pub state: PairingState,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceListReply {
    devices: Vec<DeviceRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetingSolution {
    pub worker_id: String,
    pub rank: Option<u32>,
    pub tests_passed: u32,
    pub tests_failed: u32,
    pub evidence_refs: Vec<String>,
    pub integrated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetingResults {
    pub task_id: String,
    pub base_ref: String,
    pub solutions: Vec<CompetingSolution>,
}

/// The host's daemon transport.
pub struct DaemonRpc<E> {
    /// One blocking request to the daemon.
    pub call: fn(&'static str, Value) -> Result<Value, E>,
    /// The failure for a `code` and message this module raises: `internal`, `bad-reply` or
    /// `not-allowed`.
    pub fail: fn(&'static str, String) -> E,
}

impl<E: Send + 'static> DaemonRpc<E> {
    /// The failure of a command its gate refused: `not-allowed` with the refusal's text for a
    /// caller that may not use it, and `switched_off()` for a feature the host has switched off.
    pub fn refusal<C: fmt::Display>(
        &self,
        refusal: GateRefusal<C>,
        switched_off: impl FnOnce() -> E,
    ) -> E {
        match refusal {
            GateRefusal::NotAllowed(error) => (self.fail)("not-allowed", error.to_string()),
            GateRefusal::Disabled => switched_off(),
        }
    }

    async fn run(&self, family: &str, method: &'static str, params: Value) -> Result<Value, E> {
        let call = self.call;
        tauri::async_runtime::spawn_blocking(move || call(method, params))
            .await
            .map_err(|error| (self.fail)("internal", format!("{family} call task: {error}")))?
    }

    fn decode<T: DeserializeOwned>(&self, shape: &str, value: Value) -> Result<T, E> {
        serde_json::from_value(value).map_err(|error| {
            (self.fail)(
                "bad-reply",
                format!("the daemon reply did not match the {shape} shape: {error}"),
            )
        })
    }

    pub async fn list_devices(&self, method: &'static str) -> Result<Vec<DeviceRecord>, E> {
        let value = self.run("device", method, json!({})).await?;
        let reply: DeviceListReply = self.decode("device", value)?;
        Ok(reply.devices)
    }

    pub async fn rename_device(
        &self,
        method: &'static str,
        device_id: String,
        name: String,
    ) -> Result<DeviceRecord, E> {
        let params = json!({ "deviceId": device_id, "name": name });
        let value = self.run("device", method, params).await?;
        self.decode("device", value)
    }

    pub async fn revoke_device(&self, method: &'static str, device_id: String) -> Result<(), E> {
        self.run("device", method, json!({ "deviceId": device_id }))
            .await?;
        Ok(())
    }

    pub async fn begin_pairing(&self, method: &'static str) -> Result<PairingInvitation, E> {
        let value = self.run("device", method, json!({})).await?;
        self.decode("device", value)
    }

    pub async fn decide_pairing(
        &self,
        method: &'static str,
        pairing_id: String,
        approve: bool,
    ) -> Result<PairingDecision, E> {
        let params = json!({ "pairingId": pairing_id, "approve": approve });
        let value = self.run("device", method, params).await?;
        self.decode("device", value)
    }

    pub async fn competing_results(
        &self,
        method: &'static str,
        task_id: String,
    ) -> Result<CompetingResults, E> {
        let params = json!({ "taskId": task_id });
        let value = self.run("orchestration", method, params).await?;
        self.decode("compare", value)
    }
}
