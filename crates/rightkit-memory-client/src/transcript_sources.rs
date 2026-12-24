//! The transcript source manifest the engine's ledger reads: which folders on this computer hold
//! transcripts, written into the engine's state folder while the host keeps it switched on.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub const MANIFEST_SCHEMA: &str = "ledger.transcript-sources.v1";
pub const MANIFEST_FILE: &str = "ledger-transcript-sources.json";

/// Where this computer's transcripts are.
pub struct TranscriptFolders {
    pub codex_sessions: PathBuf,
    /// The `sessions` folder of every Claude profile; `projects` sits beside each.
    pub claude_sessions: Vec<PathBuf>,
    pub chatgpt_export: PathBuf,
    /// One folder per peer whose history is mirrored here.
    pub peer_mirrors: Option<PathBuf>,
}

/// What [`sync`] did.
pub enum ManifestChange {
    None,
    Written,
    Removed,
    Failed(String),
}

pub fn manifest(folders: &TranscriptFolders) -> Value {
    let device = if cfg!(windows) { "windows" } else { "mac" };
    let mut sources = Vec::new();
    if let Some(root) = folders.codex_sessions.to_str() {
        sources.push(json!({
            "id": format!("codex-{device}"), "device": device, "provider": "codex",
            "root": root, "scope": format!("codex-{device}"),
        }));
    }
    for sessions in &folders.claude_sessions {
        let Some(projects) = sessions.parent().map(|config| config.join("projects")) else {
            continue;
        };
        if let Some(root) = projects.to_str().filter(|_| projects.is_dir()) {
            let id = format!(
                "claude-{device}-{}",
                &rightkit_fs::digest::sha256_bytes(root.as_bytes())[..12]
            );
            sources.push(json!({
                "id": id, "device": device, "provider": "claude",
                "root": root, "scope": id,
            }));
        }
    }
    let export = &folders.chatgpt_export;
    if let Some(root) = export.to_str().filter(|_| export.is_dir()) {
        sources.push(json!({
            "id": "chatgpt-export", "device": "account", "provider": "chatgpt",
            "root": root, "scope": "chatgpt",
        }));
    }
    if let Some((mirrors, entries)) = folders.peer_mirrors.as_ref().and_then(|mirrors| {
        std::fs::read_dir(mirrors)
            .ok()
            .map(|entries| (mirrors, entries))
    }) {
        let mut labels: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        labels.sort();
        for label in labels {
            if let Some(root) = mirrors.join(&label).to_str() {
                sources.push(json!({
                    "id": format!("peer-{label}"), "device": label, "provider": "codex",
                    "root": root, "scope": format!("peer-{label}"),
                }));
            }
        }
    }
    json!({ "schema": MANIFEST_SCHEMA, "enabled": true, "sources": sources })
}

/// Writes the manifest under `state` when it changed, or removes it while switched off. `gone`
/// hears how creating the folder went.
pub fn sync(
    state: &Path,
    on: bool,
    folders: impl FnOnce() -> TranscriptFolders,
    gone: impl FnOnce(std::io::Result<()>),
) -> ManifestChange {
    let path = state.join(MANIFEST_FILE);
    if on {
        let Ok(body) = serde_json::to_vec_pretty(&manifest(&folders())) else {
            return ManifestChange::None;
        };
        if std::fs::read(&path).is_ok_and(|current| current == body) {
            return ManifestChange::None;
        }
        gone(std::fs::create_dir_all(state));
        match rightkit_fs::atomic_write(&path, &body) {
            Ok(_) => ManifestChange::Written,
            Err(error) => ManifestChange::Failed(error.to_string()),
        }
    } else if path.exists() {
        match std::fs::remove_file(&path) {
            Ok(()) => ManifestChange::Removed,
            Err(error) => ManifestChange::Failed(error.to_string()),
        }
    } else {
        ManifestChange::None
    }
}
