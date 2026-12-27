//! Portable plugin path & manifest projections.

use crate::plugin_signature::{read_record, SignatureStatus};
use std::path::{Path, PathBuf};

pub fn default_plugin_dir() -> PathBuf {
    try_default_plugin_dir().unwrap_or_else(|error| {
        eprintln!("rightkit: {error}");
        std::process::exit(2)
    })
}

/// The plugin directory, or why there is none. Library callers decide what a failure means.
pub fn try_default_plugin_dir() -> Result<PathBuf, String> {
    plugin_dir_from(
        std::env::var_os(rightkit_agent_config::env_name("PLUGIN_DIR")),
        rightkit_agent_config::state_root(),
    )
}

/// An explicit directory is already the catalog root; only home-derived defaults get the
/// plugins suffix. A relative or empty value would resolve against the working directory, so
/// it is ignored, and no state root means no fallback location.
fn plugin_dir_from(
    explicit: Option<std::ffi::OsString>,
    state_root: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(dir) = explicit.map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        return Ok(dir);
    }
    state_root
        .map(|root| root.join("plugins"))
        .ok_or_else(|| "cannot continue without a state directory; refusing to fall back".into())
}

pub fn plugin_manifest_json(
    manifest: &rightkit_agent_plugins::PluginManifest,
) -> serde_json::Value {
    serde_json::json!({
        "id": manifest.id,
        "name": manifest.name,
        "version": manifest.version,
        "description": manifest.description,
        "entry": manifest.entry,
        "providesTools": manifest.provides_tools,
        "providesCommands": manifest.provides_commands,
        "tools": manifest.tools,
        "commands": manifest.commands,
        "prompts": manifest.prompts,
        "middleware": manifest.middleware,
        "sandbox": manifest.sandbox,
        "enabled": manifest.enabled,
        // Slots the host may show: empty for a disabled plugin or invalid declarations.
        "uiSlots": manifest.active_ui_contributions(),
    })
}

/// Where the plugin marketplace file lives; rightkit-agent-server's marketplace routes read it.
/// With no configured location the path is empty: it names no file, so nothing is read or written.
pub fn default_plugin_marketplace_path() -> PathBuf {
    configured_plugin_marketplace_path().unwrap_or_default()
}

/// The configured marketplace file (`RIGHTKIT_PLUGIN_MARKETPLACE`, else under the state root), or
/// `None`. It is never taken from the current directory: a checked-out repository must not be able
/// to supply the catalog or the key in it.
pub fn configured_plugin_marketplace_path() -> Option<PathBuf> {
    marketplace_path_from(
        std::env::var_os("RIGHTKIT_PLUGIN_MARKETPLACE"),
        rightkit_agent_config::state_root(),
    )
}

/// A relative value would resolve against the current directory, so it configures nothing.
fn marketplace_path_from(
    explicit: Option<std::ffi::OsString>,
    state_root: Option<PathBuf>,
) -> Option<PathBuf> {
    match explicit {
        Some(path) => Some(PathBuf::from(path)),
        None => state_root.map(|root| root.join("marketplace.json")),
    }
    .filter(|path| path.is_absolute())
}

/// A plugin manifest as JSON with its recorded signature status and signer (rightkit-agent-server plugin routes).
pub fn plugin_manifest_json_with_provenance(
    manifest: &rightkit_agent_plugins::PluginManifest,
    install_dir: &Path,
) -> serde_json::Value {
    let mut value = plugin_manifest_json(manifest);
    let record = read_record(install_dir);
    let status = match record.status {
        SignatureStatus::Signed => "signed",
        SignatureStatus::Unsigned => "unsigned",
        SignatureStatus::Unknown => "unknown",
    };
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "signatureStatus".into(),
            serde_json::Value::String(status.into()),
        );
        object.insert(
            "signatureSignedBy".into(),
            serde_json::Value::String(record.signed_by),
        );
    }
    value
}

#[cfg(test)]
mod tests {
    use super::{marketplace_path_from, plugin_dir_from};

    #[test]
    fn a_marketplace_is_never_taken_from_the_current_directory() {
        let root = std::env::temp_dir();
        assert_eq!(marketplace_path_from(None, None), None);
        assert_eq!(marketplace_path_from(None, Some(".rightkit".into())), None);
        for relative in ["", "marketplace.json", ".rightkit/marketplace.json"] {
            assert_eq!(
                marketplace_path_from(Some(relative.into()), Some(root.clone())),
                None,
                "{relative}"
            );
        }
        assert_eq!(
            marketplace_path_from(None, Some(root.clone())),
            Some(root.join("marketplace.json"))
        );
    }

    #[test]
    fn an_empty_or_relative_plugin_dir_is_never_the_working_directory() {
        let root = std::env::temp_dir().join("rk-api-integrations-state");
        for relative in ["", "plugins", "./plugins"] {
            assert_eq!(
                plugin_dir_from(Some(relative.into()), Some(root.clone())),
                Ok(root.join("plugins")),
                "{relative:?}"
            );
        }
        let absolute = std::env::temp_dir().join("rk-api-integrations-plugins");
        assert_eq!(
            plugin_dir_from(Some(absolute.clone().into_os_string()), Some(root.clone())),
            Ok(absolute)
        );
        assert!(plugin_dir_from(None, None).is_err());
    }
}
