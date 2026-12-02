//! Names the gateway shares with the host app's engine, chosen once at start.
//!
//! The gateway is product-neutral. The few names it must agree on with the app's resident engine
//! (the discovery service, the engine program, the label a command-line process says hello as) and
//! the apps it must never control (the host app's own) come from one [`GatewayConfig`], installed
//! with [`configure`]. Until then [`config`] answers the neutral defaults.

use std::sync::OnceLock;

/// What the gateway needs to know about the host app.
#[derive(Clone, Debug)]
pub struct GatewayConfig {
    /// The resident engine's discovery name (default `rightkit`).
    pub engine_service: String,
    /// The resident engine's program name without a platform suffix; it must sit beside the
    /// running executable (default `rightkit-engine`).
    pub engine_executable: String,
    /// The label a process that is not the gateway says hello as when it asks the engine
    /// (default `rightkit-cli`).
    pub default_label: String,
    /// Application ids (bundle ids, AppUserModelIDs) that start with one of these are the host
    /// app's own and are never launched or controlled for an agent. Empty by default.
    pub protected_app_prefixes: Vec<String>,
    /// A program file name starting with this and ending `.exe` is the host app's own on Windows
    /// and is never launched or controlled for an agent.
    pub protected_exe_prefix: Option<String>,
    /// Names of environment variables that, when set, point at a folder that is the host's or one
    /// of its companions' private data (for example a relocated state folder). Remote tools never
    /// read such a folder. The host supplies the names, so none is written into this crate.
    /// Empty by default.
    pub protected_folder_env_vars: Vec<String>,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        GatewayConfig {
            engine_service: "rightkit".to_string(),
            engine_executable: "rightkit-engine".to_string(),
            default_label: "rightkit-cli".to_string(),
            protected_app_prefixes: Vec::new(),
            protected_exe_prefix: None,
            protected_folder_env_vars: Vec::new(),
        }
    }
}

static CONFIG: OnceLock<GatewayConfig> = OnceLock::new();

/// Installs the configuration. Only the first call takes effect; returns `false` otherwise (also
/// when the gateway already read it, which fixes the default).
pub fn configure(config: GatewayConfig) -> bool {
    CONFIG.set(config).is_ok()
}

/// The installed configuration, or the neutral default.
pub fn config() -> &'static GatewayConfig {
    CONFIG.get_or_init(GatewayConfig::default)
}

/// Whether the host has installed its configuration. Unlike [`config`] this never fixes the
/// default, so a caller can tell a process the host has not set up from one it has.
pub fn is_configured() -> bool {
    CONFIG.get().is_some()
}

/// The installed configuration, or `None` before the host installed one. Never fixes the default.
pub(crate) fn installed() -> Option<&'static GatewayConfig> {
    CONFIG.get()
}

/// The host's product name for messages an owner or an agent reads (`RightKit` until the host is
/// installed).
pub(crate) fn product() -> &'static str {
    rightkit_app_host::host().product_name()
}
