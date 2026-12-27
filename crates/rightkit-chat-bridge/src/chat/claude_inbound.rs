//! What a Claude chat does with messages from the user's other chats: Claude Code's own
//! `crossSessionInbound` setting (`accept`, `hold`, `refuse`). Read only; the user sets it, in
//! `settings.json` or the `/config` row "Messages from your other sessions".
//!
//! Claude's order: managed settings, then user settings. A project or local value counts only when it
//! is stricter, and a value Claude does not know holds messages. A `--settings` flag cannot be seen
//! from outside the chat.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::roster::LocalSession;

const KEY: &str = "crossSessionInbound";

/// The setting that applies to a chat. Ordered from the loosest to the strictest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Inbound {
    /// Every message reaches the chat, whatever the two permission modes.
    Accept,
    /// Not set: Claude decides per message from the two permission modes.
    Unset,
    Hold,
    Refuse,
}

impl Inbound {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Unset => "unset",
            Self::Hold => "hold",
            Self::Refuse => "refuse",
        }
    }
}

/// `None` when the file does not set the key. A file that is there but cannot be read holds: what it
/// says is not known.
fn value_in(file: &Path, unknown: Inbound) -> Option<Inbound> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(Inbound::Hold),
    };
    let Ok(settings) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return Some(Inbound::Hold);
    };
    match settings.get(KEY)? {
        Value::String(v) if v == "accept" => Some(Inbound::Accept),
        Value::String(v) if v == "hold" => Some(Inbound::Hold),
        Value::String(v) if v == "refuse" => Some(Inbound::Refuse),
        _ => Some(unknown),
    }
}

fn managed_file() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json")
    } else if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\ClaudeCode\managed-settings.json")
    } else {
        PathBuf::from("/etc/claude-code/managed-settings.json")
    }
}

fn resolve(managed: &Path, config: &Path, cwd: Option<&Path>) -> Inbound {
    let user = value_in(&config.join("settings.json"), Inbound::Hold);
    let trusted = value_in(managed, Inbound::Refuse).or(user);
    // A user value Claude does not know, and any project value, can only make it stricter.
    let stricter = cwd
        .into_iter()
        .flat_map(|cwd| {
            ["settings.json", "settings.local.json"].map(|f| cwd.join(".claude").join(f))
        })
        .filter_map(|file| value_in(&file, Inbound::Hold))
        .chain(user.filter(|v| *v == Inbound::Hold))
        .filter(|v| *v >= Inbound::Hold)
        .max();
    trusted
        .unwrap_or(Inbound::Unset)
        .max(stricter.unwrap_or(Inbound::Accept))
}

/// The setting of one Claude config folder, without any project's.
pub fn of_config(config: &Path) -> Inbound {
    resolve(&managed_file(), config, None)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rk-inbound-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("project/.claude")).unwrap();
            Self(dir)
        }
        fn put(&self, file: &str, text: &str) {
            std::fs::write(self.0.join(file), text).unwrap();
        }
        fn read(&self) -> Inbound {
            resolve(
                &self.0.join("managed.json"),
                &self.0,
                Some(&self.0.join("project")),
            )
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_users_accept_applies_until_something_stricter_does() {
        let d = Dir::new("accept");
        assert_eq!(d.read(), Inbound::Unset);
        d.put("settings.json", r#"{"crossSessionInbound":"accept"}"#);
        assert_eq!(d.read(), Inbound::Accept);
        d.put(
            "project/.claude/settings.local.json",
            r#"{"crossSessionInbound":"hold"}"#,
        );
        assert_eq!(d.read(), Inbound::Hold);
        d.put(
            "project/.claude/settings.json",
            r#"{"crossSessionInbound":"refuse"}"#,
        );
        assert_eq!(d.read(), Inbound::Refuse);
    }

    #[test]
    fn a_project_cannot_accept_and_an_unknown_value_holds() {
        let d = Dir::new("project");
        d.put(
            "project/.claude/settings.json",
            r#"{"crossSessionInbound":"accept"}"#,
        );
        assert_eq!(d.read(), Inbound::Unset);
        d.put("settings.json", r#"{"crossSessionInbound":"yes"}"#);
        assert_eq!(d.read(), Inbound::Hold);
        d.put("managed.json", r#"{"crossSessionInbound":"accept"}"#);
        assert_eq!(d.read(), Inbound::Hold);
    }

    #[test]
    fn a_sender_with_no_known_mode_claims_none() {
        let wrap =
            |mode| super::super::deliver_claude::wrap_content("a", "s", "n", mode, "hi").unwrap();
        assert!(!wrap("").contains("from-mode"), "{}", wrap(""));
        assert!(wrap("bypass").contains(" from-mode=\"bypass\">"));
    }

    #[test]
    fn managed_settings_come_first() {
        let d = Dir::new("managed");
        d.put("settings.json", r#"{"crossSessionInbound":"accept"}"#);
        d.put("managed.json", r#"{"crossSessionInbound":"nonsense"}"#);
        assert_eq!(d.read(), Inbound::Refuse);
    }
}
