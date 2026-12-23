//! Portable plugin path & manifest projections.

use crate::plugin_signature::{read_record, SignatureStatus};
use std::path::{Path, PathBuf};

pub fn default_plugin_dir() -> PathBuf {
    // An explicit directory is already the catalog root; only home-derived
    // defaults need the plugins suffix.
    if let Some(dir) = std::env::var_os(rightkit_agent_config::env_name("PLUGIN_DIR")) {
        return PathBuf::from(dir);
    }
    // No fallback location: a missing state root fails, it never redirects plugins into the
    // working directory.
    rightkit_agent_config::state_root()
        .unwrap_or_else(|| {
            eprintln!("rightkit: cannot continue without a state directory; refusing to fall back");
            std::process::exit(2)
        })
        .join("plugins")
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
    use super::marketplace_path_from;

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
}
