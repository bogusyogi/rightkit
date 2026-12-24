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

/// The daemon methods the command macros below call.
pub mod methods {
    pub const DEVICES_LIST: &str = "devices.list";
    pub const DEVICES_RENAME: &str = "devices.rename";
    pub const DEVICES_REVOKE: &str = "devices.revoke";
    pub const DEVICES_PAIRING_BEGIN: &str = "devices.pairing.begin";
    pub const DEVICES_PAIRING_DECIDE: &str = "devices.pairing.decide";
    pub const COMPETING_RESULTS: &str = "orchestration.competing.results";
}

impl<E: Send + 'static> DaemonRpc<E> {
    /// Let the window `label` run `command`, whose feature the host switches with `enabled`.
    ///
    /// # Errors
    ///
    /// What [`Self::refusal`] makes of the table's refusal.
    pub fn gate<C: Copy + fmt::Display>(
        &self,
        table: &crate::command_policy::CommandTable<C>,
        label: &str,
        command: &str,
        enabled: bool,
        switched_off: fn() -> E,
    ) -> Result<(), E> {
        table
            .gate(label, command, enabled)
            .map_err(|refusal| self.refusal(refusal, switched_off))
    }
}

/// Define, in the calling module, the five paired-device commands. Each passes [`DaemonRpc::gate`]
/// before it calls the daemon. `error` is the failure type, `rpc` the host's [`DaemonRpc`], `table`
/// its [`CommandTable`](crate::command_policy::CommandTable), `switched_off` the failure of a
/// feature that is off and `enabled` whether this one is on.
#[macro_export]
macro_rules! device_link_commands {
    (
        error: $error:ty,
        rpc: $rpc:expr,
        table: $table:expr,
        switched_off: $switched_off:expr,
        enabled: $enabled:expr $(,)?
    ) => {
        fn device_gate(
            webview: &::tauri::Webview<::tauri::Wry>,
            command: &str,
        ) -> ::std::result::Result<(), $error> {
            $rpc.gate(
                &$table,
                webview.label(),
                command,
                $enabled,
                $switched_off,
            )
        }

        #[::tauri::command]
        pub async fn devices_list(
            webview: ::tauri::Webview<::tauri::Wry>,
        ) -> ::std::result::Result<
            ::std::vec::Vec<$crate::daemon_rpc::DeviceRecord>,
            $error,
        > {
            device_gate(&webview, "devices_list")?;
            $rpc.list_devices($crate::daemon_rpc::methods::DEVICES_LIST)
                .await
        }

        #[::tauri::command]
        pub async fn devices_rename(
            webview: ::tauri::Webview<::tauri::Wry>,
            device_id: ::std::string::String,
            name: ::std::string::String,
        ) -> ::std::result::Result<$crate::daemon_rpc::DeviceRecord, $error> {
            device_gate(&webview, "devices_rename")?;
            $rpc.rename_device($crate::daemon_rpc::methods::DEVICES_RENAME, device_id, name)
                .await
        }

        #[::tauri::command]
        pub async fn devices_revoke(
            webview: ::tauri::Webview<::tauri::Wry>,
            device_id: ::std::string::String,
        ) -> ::std::result::Result<(), $error> {
            device_gate(&webview, "devices_revoke")?;
            $rpc.revoke_device($crate::daemon_rpc::methods::DEVICES_REVOKE, device_id)
                .await
        }

        #[::tauri::command]
        pub async fn devices_pairing_begin(
            webview: ::tauri::Webview<::tauri::Wry>,
        ) -> ::std::result::Result<$crate::daemon_rpc::PairingInvitation, $error> {
            device_gate(&webview, "devices_pairing_begin")?;
            $rpc.begin_pairing($crate::daemon_rpc::methods::DEVICES_PAIRING_BEGIN)
                .await
        }

        #[::tauri::command]
        pub async fn devices_pairing_decide(
            webview: ::tauri::Webview<::tauri::Wry>,
            pairing_id: ::std::string::String,
            approve: bool,
        ) -> ::std::result::Result<$crate::daemon_rpc::PairingDecision, $error> {
            device_gate(&webview, "devices_pairing_decide")?;
            $rpc.decide_pairing(
                $crate::daemon_rpc::methods::DEVICES_PAIRING_DECIDE,
                pairing_id,
                approve,
            )
            .await
        }
    };
}

/// Define, in the calling module, the command that reads the results of a competing task. The
/// arguments are those of [`device_link_commands!`](crate::device_link_commands).
#[macro_export]
macro_rules! competing_results_command {
    (
        error: $error:ty,
        rpc: $rpc:expr,
        table: $table:expr,
        switched_off: $switched_off:expr,
        enabled: $enabled:expr $(,)?
    ) => {
        #[::tauri::command]
        pub async fn orchestration_competing_results(
            webview: ::tauri::Webview<::tauri::Wry>,
            task_id: ::std::string::String,
        ) -> ::std::result::Result<$crate::daemon_rpc::CompetingResults, $error> {
            $rpc.gate(
                &$table,
                webview.label(),
                "orchestration_competing_results",
                $enabled,
                $switched_off,
            )?;
            $rpc.competing_results($crate::daemon_rpc::methods::COMPETING_RESULTS, task_id)
                .await
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_policy::{CommandRule, CommandTable, WindowScope};

    const TABLE: CommandTable<&str> = CommandTable {
        rules: &[CommandRule {
            command: "devices_list",
            capability: "devices",
            scope: WindowScope::Main,
        }],
        main_window: "main",
        onboarding_window: "setup",
    };

    const RPC: DaemonRpc<String> = DaemonRpc {
        call: |_, _| Ok(Value::Null),
        fail: |code, message| format!("{code}: {message}"),
    };

    fn switched_off() -> String {
        "off".to_string()
    }

    #[test]
    fn a_gated_command_says_whether_the_caller_or_the_switch_stopped_it() {
        let gate = |window, enabled| {
            RPC.gate(&TABLE, window, "devices_list", enabled, switched_off)
        };
        assert_eq!(gate("main", true), Ok(()));
        assert_eq!(gate("main", false), Err("off".to_string()));
        for enabled in [true, false] {
            assert!(matches!(
                gate("setup", enabled),
                Err(refused) if refused.starts_with("not-allowed: ")
            ));
        }
    }
}
