//! First-use trust gate for workspace-configured MCP servers (audit A-6).
//!
//! A workspace `.mcp.json` can declare a stdio server whose `command` is spawned as a normal
//! child process, so each `(workspace, server)` is gated on an approval bound to a fingerprint
//! of exactly what would run. The store, fingerprint and decision rules are RightKit's
//! (`rightkit_mcp_core::TrustStore`); this module only maps the host app's `StdioConfig` onto
//! `ServerSpec` and names the on-disk location.
//!
//! User-level and built-in servers are exempt; only workspace `.mcp.json` servers are gated.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rightkit_mcp_core::ServerSpec;
pub use rightkit_mcp_core::{PendingApproval, TrustDecision, TrustStore};

use crate::types::StdioConfig;

/// The `ServerSpec` RightKit fingerprints for a workspace stdio server (no working directory:
/// the daemon spawns it in the workspace).
pub fn stdio_server_spec(config: &StdioConfig) -> ServerSpec {
    ServerSpec::Stdio {
        command: config.command.clone(),
        args: config.args.clone(),
        env: config
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<BTreeMap<_, _>>(),
        cwd: None,
    }
}

/// Decide whether a workspace stdio server may spawn right now.
pub fn decide_workspace_stdio(
    store: &TrustStore,
    workspace: &str,
    server_name: &str,
    config: &StdioConfig,
) -> TrustDecision {
    store.gate_stdio(workspace, server_name, &stdio_server_spec(config))
}

/// Load the trust store. A missing file is an empty store; an unreadable or corrupt file also
/// yields an empty store here, so every workspace server stays gated (`Pending`). The caller
/// must not `save` such a store over the file.
pub fn load_trust_store(path: &Path) -> TrustStore {
    match TrustStore::try_load(path) {
        Ok(store) => store,
        Err(error) => {
            eprintln!(
                "[mcp] trust store {} unreadable ({error}); workspace servers stay gated",
                path.display()
            );
            TrustStore::new()
        }
    }
}

/// Folder under `~/.config` that holds `mcp.json` and `mcp_trust.json` until the host calls
/// [`set_config_dir_segment`].
pub const DEFAULT_CONFIG_DIR_SEGMENT: &str = "rightkit-agent";

static CONFIG_DIR_SEGMENT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Sets the folder name under `~/.config` that holds the user's `mcp.json` and the persisted
/// trust decisions `mcp_trust.json` (for example `myapp`). Decisions are stored under it, so a
/// host that changes it later loses the decisions recorded under the old name. Call once at
/// start-up; returns `false` when one was already set.
pub fn set_config_dir_segment(segment: &str) -> bool {
    CONFIG_DIR_SEGMENT.set(segment.to_string()).is_ok()
}

/// The folder name under `~/.config` in force.
pub fn config_dir_segment() -> &'static str {
    CONFIG_DIR_SEGMENT
        .get()
        .map(String::as_str)
        .unwrap_or(DEFAULT_CONFIG_DIR_SEGMENT)
}

/// Default on-disk location for trust decisions, next to `mcp.json`.
pub fn default_trust_store_path(home: Option<&Path>) -> PathBuf {
    let home = home.map(Path::to_path_buf).unwrap_or_default();
    home.join(".config")
        .join(config_dir_segment())
        .join("mcp_trust.json")
}

/// Record the user's approval of exactly what a workspace stdio server would run (command,
/// args, environment). The approval is bound to that fingerprint, so an edited command asks
/// again (contract R3, D4). Refuses to write over a trust file it cannot read.
pub fn approve_workspace_stdio(
    store_path: &Path,
    workspace: &str,
    server_name: &str,
    config: &StdioConfig,
) -> Result<(), String> {
    let mut store = TrustStore::try_load(store_path).map_err(|error| {
        format!(
            "trust store {} is unreadable: {error}",
            store_path.display()
        )
    })?;
    store.approve(workspace, server_name, &stdio_server_spec(config));
    if let Some(parent) = store_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    store
        .save(store_path)
        .map_err(|error| format!("could not save the trust store: {error}"))
}

/// The workspace stdio servers still waiting for an approval, from the same trust store the
/// loader reads.
pub fn pending_workspace_stdio(
    store_path: &Path,
    workspace: &str,
    workspace_stdio_servers: &std::collections::HashMap<String, StdioConfig>,
) -> Vec<PendingApproval> {
    let store = load_trust_store(store_path);
    gate_workspace_stdio_servers(&store, workspace, workspace_stdio_servers).1
}

/// Decide every workspace stdio server against `store`, returning the names that may spawn and
/// the pending approvals. `workspace_stdio_servers` must hold ONLY servers sourced from the
/// workspace `.mcp.json`.
pub fn gate_workspace_stdio_servers(
    store: &TrustStore,
    workspace: &str,
    workspace_stdio_servers: &std::collections::HashMap<String, StdioConfig>,
) -> (Vec<String>, Vec<PendingApproval>) {
    let mut approved_names = Vec::new();
    let mut pending = Vec::new();
    let mut names: Vec<&String> = workspace_stdio_servers.keys().collect();
    names.sort();
    for name in names {
        let spec = stdio_server_spec(&workspace_stdio_servers[name]);
        match store.gate_stdio(workspace, name, &spec) {
            TrustDecision::Approved => approved_names.push(name.clone()),
            TrustDecision::Denied => {}
            TrustDecision::Pending => pending.push(store.pending_approval(workspace, name, &spec)),
        }
    }
    (approved_names, pending)
}

#[cfg(test)]
mod trust_gate_tests;
