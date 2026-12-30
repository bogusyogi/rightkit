//! What a Claude chat does with messages from the user's other chats: Claude Code's own
//! `crossSessionInbound` setting (`accept`, `hold`, `refuse`). Read only; the user sets it, in
//! `settings.json` or the `/config` row "Messages from your other sessions".
//!
//! Claude's order: managed settings, then user settings. A project or local value counts only when it
//! is stricter, and a value Claude does not know holds messages. A `--settings` flag cannot be seen
//! from outside the chat.

use super::roster::LocalSession;
pub use rightkit_chat_bridge_core::chat::claude_inbound::*;
use std::path::Path;
use std::path::PathBuf;

/// The setting that applies to a chat on this computer. A chat whose config folder is not known
/// (an idle desktop chat) gets the strictest of all folders.
pub fn of_session(session: &LocalSession) -> Inbound {
    let folders: Vec<PathBuf> = super::deliver_claude::sessions_dirs()
        .into_iter()
        .map(|(sessions, _)| sessions)
        .collect();
    let own = session.pid.and_then(|pid| {
        let file = format!("{pid}.json");
        folders.iter().find(|dir| dir.join(&file).is_file())
    });
    let cwd = (!session.cwd.is_empty()).then(|| Path::new(&session.cwd));
    let read = |sessions: &PathBuf| {
        sessions.parent().map_or(Inbound::Unset, |config| {
            resolve(&managed_file(), config, cwd)
        })
    };
    match own {
        Some(sessions) => read(sessions),
        None => folders.iter().map(read).max().unwrap_or(Inbound::Unset),
    }
}
