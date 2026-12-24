//! A desktop host's side of the transcript source manifest: where this computer's Codex and Claude
//! transcripts are, and when a mirrored computer's pairing counts as ended.

use std::io;
use std::path::{Path, PathBuf};

use rightkit_agent_transcript::peer_mirror;
use rightkit_chat_bridge::chat::{deliver_claude, deliver_codex};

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
    /// [`TranscriptSources::sync`] at the present time, with the Codex and Claude folders of the
    /// account on this computer. `pending` and `gone` are as there.
    pub fn sync_local(
        &self,
        state: &Path,
        input: LocalSync<'_>,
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
            || TranscriptFolders {
                codex_sessions: deliver_codex::codex_home().join("sessions"),
                claude_sessions: deliver_claude::sessions_dirs()
                    .into_iter()
                    .map(|(sessions, _)| sessions)
                    .collect(),
                chatgpt_export,
                peer_mirrors: Some(peer_mirrors),
            },
            pending,
            gone,
        )
    }
}
