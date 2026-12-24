//! A desktop host's side of the transcript source manifest: where this computer's Codex and Claude
//! transcripts are, and when a mirrored computer's pairing counts as ended.

use std::io;
use std::path::{Path, PathBuf};

use rightkit_agent_transcript::peer_mirror;
use rightkit_chat_bridge::chat::{deliver_claude, deliver_codex};
use serde_json::{Map, Value};

use crate::transcript_sources::{
    ManifestChange, Pairing, SyncInput, TranscriptFolders, TranscriptSources,
};

/// The paired computers as `(id, name)` and the ids of revoked devices, from one read of the
/// device registry.
pub type Registry = (Vec<(String, String)>, Vec<String>);

/// What the host says at one [`TranscriptSources::sync_local`].
pub struct LocalSync<'a> {
    /// The host keeps the transcript lane switched on.
    pub on: bool,
    /// `None` when there is no registry to read.
    pub registry: Option<&'a Registry>,
    /// The folder a ChatGPT export is unpacked into.
    pub chatgpt_export: PathBuf,
    /// The folder holding one mirror per paired computer.
    pub peer_mirrors: PathBuf,
}

/// What the host says at one [`TranscriptSources::sync_protected`].
pub struct ProtectedSync<'a> {
    /// The protected settings, or `None` when they cannot be read.
    pub protected: Option<&'a Map<String, Value>>,
    /// The key in them that switches the transcript lane on.
    pub switch: &'a str,
    /// As in [`LocalSync`].
    pub chatgpt_export: PathBuf,
    /// As in [`LocalSync`].
    pub peer_mirrors: PathBuf,
}

/// The Codex sessions folder and every Claude `sessions` folder of one account.
type AccountFolders = (PathBuf, Vec<PathBuf>);

/// Those of the account on this computer.
fn account_folders() -> AccountFolders {
    (
        deliver_codex::codex_home().join("sessions"),
        deliver_claude::sessions_dirs()
            .into_iter()
            .map(|(sessions, _)| sessions)
            .collect(),
    )
}

/// How a mirror label stands: ended when its pairing was revoked and no paired computer goes by it.
fn pairing_of(label: &str, (peers, ended): &Registry) -> Pairing {
    let is_for = |id: &str| peer_mirror::label_is_for(label, id);
    if ended.iter().any(|id| is_for(id)) && !peers.iter().any(|(id, _)| is_for(id)) {
        Pairing::Ended
    } else {
        Pairing::Kept
    }
}

impl TranscriptSources {
    /// [`TranscriptSources::sync_local`] under the host's protected settings, failing closed. With
    /// no settings to read nothing is asked and nothing changes; with them, the lane is on only
    /// where `switch` holds `true`.
    pub fn sync_protected(
        &self,
        state: &Path,
        input: ProtectedSync<'_>,
        registry: impl FnOnce() -> Option<Registry>,
        pending: impl FnOnce() -> Option<Vec<String>>,
        gone: impl FnOnce(io::Result<()>),
    ) -> ManifestChange {
        self.protected_in(state, input, registry, account_folders, pending, gone)
    }

    fn protected_in(
        &self,
        state: &Path,
        input: ProtectedSync<'_>,
        registry: impl FnOnce() -> Option<Registry>,
        account: impl FnOnce() -> AccountFolders,
        pending: impl FnOnce() -> Option<Vec<String>>,
        gone: impl FnOnce(io::Result<()>),
    ) -> ManifestChange {
        let Some(protected) = input.protected else {
            return ManifestChange::None;
        };
        let registry = registry();
        self.local_in(
            state,
            LocalSync {
                on: protected
                    .get(input.switch)
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                registry: registry.as_ref(),
                chatgpt_export: input.chatgpt_export,
                peer_mirrors: input.peer_mirrors,
            },
            account,
            pending,
            gone,
        )
    }

    /// [`TranscriptSources::sync`] at the present time, with the Codex and Claude folders of the
    /// account on this computer. `pending` and `gone` are as there.
    pub fn sync_local(
        &self,
        state: &Path,
        input: LocalSync<'_>,
        pending: impl FnOnce() -> Option<Vec<String>>,
        gone: impl FnOnce(io::Result<()>),
    ) -> ManifestChange {
        self.local_in(state, input, account_folders, pending, gone)
    }

    fn local_in(
        &self,
        state: &Path,
        input: LocalSync<'_>,
        account: impl FnOnce() -> AccountFolders,
        pending: impl FnOnce() -> Option<Vec<String>>,
        gone: impl FnOnce(io::Result<()>),
    ) -> ManifestChange {
        let LocalSync {
            on,
            registry,
            chatgpt_export,
            peer_mirrors,
        } = input;
        let pairing = registry.map(|registry| move |label: &str| pairing_of(label, registry));
        self.sync(
            state,
            SyncInput {
                on,
                now_ms: u64::try_from(rightkit_time::unix_millis_now()).unwrap_or(0),
                pairing: pairing.as_ref().map(|of| of as &dyn Fn(&str) -> Pairing),
            },
            || {
                let (codex_sessions, claude_sessions) = account();
                TranscriptFolders {
                    codex_sessions,
                    claude_sessions,
                    chatgpt_export,
                    peer_mirrors: Some(peer_mirrors),
                }
            },
            pending,
            gone,
        )
    }
}

#[cfg(test)]
mod protected_tests {
    use super::*;

    #[test]
    fn unreadable_settings_change_nothing() {
        let change = TranscriptSources::new().sync_protected(
            Path::new("no-such-state"),
            ProtectedSync {
                protected: None,
                switch: "lane",
                chatgpt_export: PathBuf::new(),
                peer_mirrors: PathBuf::new(),
            },
            || unreachable!("the registry is not read"),
            || unreachable!("the engine is not asked"),
            |_| unreachable!("nothing is made"),
        );
        assert_eq!(change, ManifestChange::None);
    }

    #[test]
    fn the_lane_is_on_only_where_the_switch_holds_true() {
        let dir = std::env::temp_dir().join(format!("rk-protected-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let export = dir.join("export");
        std::fs::create_dir_all(&export).unwrap();
        let values = [
            (serde_json::Value::Null, false),
            (serde_json::json!("true"), false),
            (serde_json::json!(false), false),
            (serde_json::json!(true), true),
        ];
        for (index, (value, on)) in values.into_iter().enumerate() {
            let state = dir.join(format!("state-{index}"));
            std::fs::create_dir_all(&state).unwrap();
            let mut protected = Map::new();
            protected.insert("lane".to_string(), value);
            TranscriptSources::new().protected_in(
                &state,
                ProtectedSync {
                    protected: Some(&protected),
                    switch: "lane",
                    chatgpt_export: export.clone(),
                    peer_mirrors: dir.join("mirrors"),
                },
                || None,
                || (dir.join("codex"), vec![dir.join("claude")]),
                || None,
                |_| {},
            );
            let manifest =
                std::fs::read_to_string(state.join(crate::transcript_sources::MANIFEST_FILE))
                    .unwrap_or_default();
            assert_eq!(manifest.contains("chatgpt-export"), on, "case {index}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
