//! What the shell needs from the app beyond the names both processes share: the app supplies one
//! [`ShellConfig`] and [`install`] stores it before anything opens a file or a credential.
//!
//! Several of these values are an installed app's data. Changing one looks like a lost consent,
//! agreement, licence or log history.

use rightkit_ingest_protocol::host::{self, HostConfigError, IngestHostConfig};
use rightkit_roots::mode::AppId;
use std::sync::OnceLock;

/// One window shape the page selects with `rk_shell_set_surface`, in logical pixels.
#[derive(Debug, Clone, Copy)]
pub struct WindowSurface {
    pub id: &'static str,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct ShellConfig {
    /// The names the engine shares. The app's release version is `host.app_version`.
    pub host: IngestHostConfig,
    /// RightKit's identity for mode decisions: test roots bind to it.
    pub app_id: AppId,
    /// The name the shell claims so that a second launch exits before the engine recovers jobs.
    pub instance_id: &'static str,
    pub surfaces: &'static [WindowSurface],
    /// The surface shown when the page selects none in time.
    pub fallback_surface: &'static str,
    /// The stem of the shell's daily log files and the prefix of its stderr lines.
    pub log_family: &'static str,
    /// The only host the page's requests may reach, under `/v1/`, over HTTPS.
    pub api_host: &'static str,
    /// The user agent of those requests.
    pub api_user_agent: &'static str,
    /// The header of the update manifest request that carries the app key.
    pub update_app_header: &'static str,
    /// The app's legal manifest (JSON).
    pub legal_manifest: &'static str,
    /// The legal contract generated from that manifest (JSON).
    pub legal_contract: &'static str,
    /// The namespace of the agreement receipt document.
    pub legal_namespace: &'static str,
    /// The engine executable's name, without a suffix.
    pub engine_binary: &'static str,
    /// The bundle under `Contents/Helpers` that holds the CloudKit helper (macOS).
    pub cloudkit_helper_bundle: &'static str,
    /// The Apple credential helper login item (macOS).
    pub apple_credential_helper: &'static str,
    /// The Developer ID team that must have signed that helper (macOS).
    pub apple_team_id: &'static str,
    /// The value written to the synchronized Keychain when the user turns sync on (macOS).
    pub sync_consent_marker: &'static str,
}

static CONFIG: OnceLock<ShellConfig> = OnceLock::new();

/// Validate and store the config and its host names. The first config stays.
pub fn install(config: ShellConfig) -> Result<(), HostConfigError> {
    for (field, value) in [
        ("instance_id", config.instance_id),
        ("fallback_surface", config.fallback_surface),
        ("api_host", config.api_host),
        ("api_user_agent", config.api_user_agent),
        ("update_app_header", config.update_app_header),
        ("legal_manifest", config.legal_manifest),
        ("legal_contract", config.legal_contract),
        ("legal_namespace", config.legal_namespace),
        ("apple_team_id", config.apple_team_id),
        ("sync_consent_marker", config.sync_consent_marker),
    ] {
        if value.is_empty() {
            return Err(HostConfigError::EmptyName(field));
        }
    }
    for (field, value) in [
        ("log_family", config.log_family),
        ("engine_binary", config.engine_binary),
        ("cloudkit_helper_bundle", config.cloudkit_helper_bundle),
        ("apple_credential_helper", config.apple_credential_helper),
    ] {
        if value.is_empty() || value.contains(['/', '\\']) || value == "." || value == ".." {
            return Err(HostConfigError::NotAFileName(field));
        }
    }
    host::install(config.host)?;
    CONFIG.get_or_init(|| config);
    Ok(())
}

/// The installed config. There is no default: a guessed one would open another app's data.
pub fn config() -> &'static ShellConfig {
    match CONFIG.get() {
        Some(config) => config,
        None => {
            eprintln!("no ingest shell is installed (shell_config::install)");
            std::process::abort();
        }
    }
}
