use super::*;

/// Learn where the chats' messaging sockets live from the registry, before any message has been
/// posted. A long-running host with no desktop app (a Linux server's chat service) registers and
/// opens reply sockets at start; without this its first reply sockets would go to the host app's
/// private folder, where Claude sends no hold/refuse notice (see `reply_socket_path`), until the
/// first post taught `note_chat_socket`. Reads the first registry entry (not the hub's own) that
/// names a socket in an existing folder; changes nothing on disk. True once a folder is known
/// (this call or an earlier one), so a caller can stop looking.
#[cfg(target_os = "linux")]
pub fn learn_chat_socket_dir() -> bool {
    if CHAT_SOCKET_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
    {
        return true;
    }
    for (dir, _) in sessions_dirs() {
        let Ok(listing) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in listing.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(info) = read_json(&path) else {
                continue;
            };
            if info["entrypoint"] == super::super::hub::entrypoint() {
                continue;
            }
            if let Some(socket) = info["messagingSocketPath"].as_str()
                && Path::new(socket).parent().is_some_and(Path::is_dir)
            {
                note_chat_socket(socket);
                return true;
            }
        }
    }
    false
}
