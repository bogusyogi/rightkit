//! The usual assembly around [`ProBridge`]: a host over the licence runtime, the build-dependent
//! helper lookup, the process-wide registration and the launch run.

use std::sync::{Arc, OnceLock};

use super::license_runtime::LicenseRuntime;
use super::pro_bridge::{HelperCondition, ProBridge, ProBridgeConfig, ProBridgeHost};

impl ProBridgeConfig {
    /// A development build may run a bare helper beside its executable and does not pin the
    /// signer; any other build requires the helper signed by `helper_team_id`.
    pub fn for_build(self, development: bool, helper_team_id: &str) -> Self {
        let config = self.with_unbundled_sibling(development);
        if development {
            config
        } else {
            config.with_helper_team_id(helper_team_id)
        }
    }
}

impl HelperCondition {
    /// Wording that keeps the OS and helper detail. `not_bundled` follows the helper's name when
    /// the bundle does not hold it.
    pub fn diagnostic_text(&self, not_bundled: &str) -> String {
        match self {
            Self::NotBundled { helper_name, .. } => format!("{helper_name} {not_bundled}"),
            Self::Spawn {
                helper_name,
                detail,
                ..
            } => format!("spawn {helper_name}: {detail}"),
            Self::NoOutput {
                helper_name,
                stderr,
            } => format!(
                "{helper_name} produced no output; stderr: {}",
                stderr.as_deref().unwrap_or_default()
            ),
            Self::TimedOut {
                helper_name,
                stderr,
                ..
            } => match stderr.as_deref().filter(|text| !text.is_empty()) {
                Some(text) => format!("{helper_name} timed out; stderr: {text}"),
                None => format!("{helper_name} timed out"),
            },
            Self::Unparseable {
                helper_name,
                error,
                line,
            } => format!(
                "parse {helper_name} response: {error} (line: {})",
                line.as_deref().unwrap_or_default()
            ),
            Self::Helper { detail, reported } => reported.clone().unwrap_or_else(|| detail.clone()),
            other => other.default_text(),
        }
    }
}

/// A [`ProBridgeHost`] over the app's licence runtime and Pro verdict.
pub struct RuntimeProBridgeHost {
    pub runtime: fn() -> Option<&'static LicenseRuntime>,
    pub has_pro: fn() -> bool,
    pub log: fn(&str, &str),
    /// See [`HelperCondition::diagnostic_text`].
    pub not_bundled: &'static str,
}

impl ProBridgeHost for RuntimeProBridgeHost {
    fn license_client(&self) -> Option<rightkit_license::LicenseClient> {
        (self.runtime)().map(|runtime| runtime.client.clone())
    }

    fn has_pro(&self) -> bool {
        (self.has_pro)()
    }

    fn log(&self, event: &str, detail: &str) {
        (self.log)(event, detail);
    }

    fn describe_helper_condition(&self, condition: &HelperCondition) -> String {
        condition.diagnostic_text(self.not_bundled)
    }
}

/// The process's registered bridge.
pub struct ProBridgeSlot(OnceLock<Arc<ProBridge>>);

impl ProBridgeSlot {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    /// Build the bridge and register it; the first registration stays.
    pub fn build(&self, config: ProBridgeConfig, host: RuntimeProBridgeHost) -> Arc<ProBridge> {
        let log = host.log;
        let bridge = Arc::new(ProBridge::new(config, Arc::new(host)));
        if self.0.set(bridge.clone()).is_err() {
            log(
                "pro_bridge_already_registered",
                "build called again; the first bridge stays registered",
            );
        }
        bridge
    }

    /// Run the registered bridge's launch resolution off the caller's thread.
    pub fn start(&self, log: fn(&str, &str)) {
        let Some(bridge) = self.0.get().cloned() else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            let launch = tauri::async_runtime::spawn_blocking(move || bridge.run_launch()).await;
            if let Err(error) = launch {
                log("pro_bridge_launch_failed", &error.to_string());
            }
        });
    }
}

impl Default for ProBridgeSlot {
    fn default() -> Self {
        Self::new()
    }
}
