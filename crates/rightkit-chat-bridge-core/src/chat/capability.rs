//! What may really be done with one chat. A session the host app owns through a provider SDK and
//! an external chat of the same provider are different things: each lifecycle action is either
//! proven for that exact route or link-only, with the reason.

use super::antigravity;
use super::muse;
use super::roster::LocalSession;
use super::roster::WakeSwitches;
use super::roster::wake_word;
use serde::Deserialize;
use serde::Serialize;

/// Who runs the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// The host app started it through a provider SDK and keeps its adapter.
    AppSdk,
    /// Another app or terminal runs it; it is reached through its bridge, hook or CLI.
    External,
}

/// A lifecycle action on a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Send,
    ReadBack,
    Interrupt,
    Resume,
    Attach,
}

/// Whether an action is proven for a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Access {
    Proven,
    /// Not offered: the chat is only linked to, for this reason.
    LinkOnly {
        reason: String,
    },
}

impl Access {
    pub fn link_only(reason: &str) -> Access {
        Access::LinkOnly {
            reason: reason.to_string(),
        }
    }

    pub fn when(proven: bool, reason: &str) -> Access {
        if proven {
            Access::Proven
        } else {
            Access::link_only(reason)
        }
    }
}

/// The proven lifecycle access of one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub owner: Owner,
    pub send: Access,
    pub read_back: Access,
    pub interrupt: Access,
    pub resume: Access,
    pub attach: Access,
    /// Why a message sent now would wait instead of being taken; absent when nothing says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
}

impl Capability {
    /// The access for `action`.
    pub fn access(&self, action: Action) -> &Access {
        match action {
            Action::Send => &self.send,
            Action::ReadBack => &self.read_back,
            Action::Interrupt => &self.interrupt,
            Action::Resume => &self.resume,
            Action::Attach => &self.attach,
        }
    }

    /// A session the host app owns: exactly the actions its installed SDK adapter offers for
    /// `session_id`. Without a real session id nothing is proven.
    pub fn app_sdk(session_id: &str, offered: &[Action]) -> Capability {
        let of = |action: Action| {
            if session_id.trim().is_empty() {
                Access::link_only("the app has no session id of its own for this conversation")
            } else {
                Access::when(
                    offered.contains(&action),
                    "the app's SDK adapter for this provider does not offer this",
                )
            }
        };
        Capability {
            owner: Owner::AppSdk,
            send: of(Action::Send),
            read_back: of(Action::ReadBack),
            interrupt: of(Action::Interrupt),
            resume: of(Action::Resume),
            attach: of(Action::Attach),
            held: None,
        }
    }

    /// This row while its computer cannot be asked: nothing can be done with it now.
    pub fn unreachable(mut self) -> Capability {
        const WHY: &str = "its computer cannot be reached now";
        for access in [
            &mut self.send,
            &mut self.read_back,
            &mut self.interrupt,
            &mut self.resume,
            &mut self.attach,
        ] {
            *access = Access::link_only(WHY);
        }
        self.held = Some(WHY.to_string());
        self
    }
}

/// The capability of a chat found on this computer. Such a chat is always external: SDK sessions
/// are never listed from disk, and no external chat is attached to or interrupted.
pub fn of(session: &LocalSession, switches: &WakeSwitches) -> Capability {
    let kind = session.kind.as_str();
    let wake = wake_word(session, switches);
    let history = matches!(kind, "claude" | "codex" | muse::KIND)
        || session.raw["history"].as_bool() == Some(true);
    let cli_route = kind == antigravity::KIND && session.raw["cliRoute"].as_bool() == Some(true);
    Capability {
        owner: Owner::External,
        send: Access::Proven,
        read_back: Access::when(history, "no history reader is proven for this chat"),
        interrupt: Access::link_only("its own app runs the turn; no interrupt is offered"),
        resume: Access::when(
            wake == "wake" || cli_route,
            match session.liveness.as_str() {
                "live" => "it is already running",
                _ => "no resume is proven for this chat as it stands",
            },
        ),
        attach: Access::link_only("it belongs to its own app and is never attached to"),
        held: held(session, wake, cli_route),
    }
}

pub fn held(session: &LocalSession, wake: &str, cli_route: bool) -> Option<String> {
    if wake == "wake" || cli_route || session.status == "busy" {
        return None;
    }
    let why = if wake == "queue" {
        match session.kind.as_str() {
            "claude" if session.raw["desktopWakeable"].as_bool() != Some(true) => {
                "idle in a Claude profile the app cannot open; it reads at its next prompt"
            }
            muse::KIND => "idle and Muse cannot be woken; it reads at its next prompt",
            _ => "idle and waking it is off; it reads at its next prompt",
        }
    } else if matches!(session.kind.as_str(), "claude" | "codex") {
        return None;
    } else if session.liveness == "unknown" {
        "its hook has not run; nothing reads the message until it does"
    } else {
        "between turns; it reads at its next prompt or tool call"
    };
    Some(why.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(kind: &str, status: &str, liveness: &str, raw: serde_json::Value) -> LocalSession {
        LocalSession {
            id: "s1".to_string(),
            kind: kind.to_string(),
            name: "Chat".to_string(),
            cwd: String::new(),
            status: status.to_string(),
            updated_ms: None,
            liveness: liveness.to_string(),
            pid: None,
            messaging_socket: None,
            peer_protocol: None,
            entrypoint: None,
            raw,
        }
    }

    #[test]
    fn an_external_chat_is_never_attached_or_interrupted_and_an_owned_one_only_as_offered() {
        let off = WakeSwitches::default();
        let external = of(
            &session("claude", "busy", "live", serde_json::Value::Null),
            &off,
        );
        assert_eq!(external.owner, Owner::External);
        for action in [Action::Attach, Action::Interrupt, Action::Resume] {
            assert_ne!(*external.access(action), Access::Proven, "{action:?}");
        }
        let owned = Capability::app_sdk("s1", &[Action::Send, Action::Interrupt]);
        assert_eq!(owned.owner, Owner::AppSdk);
        assert_eq!(owned.interrupt, Access::Proven);
        assert_ne!(owned.attach, Access::Proven);
        assert_ne!(
            Capability::app_sdk("", &[Action::Send]).send,
            Access::Proven
        );
    }

    #[test]
    fn a_row_on_a_computer_that_cannot_be_reached_offers_nothing() {
        let gone = Capability::app_sdk("s1", &[Action::Send]).unreachable();
        assert_ne!(gone.send, Access::Proven);
        assert!(gone.held.is_some());
    }

    #[test]
    fn resume_and_the_held_reason_follow_the_wake_switch() {
        let idle = session("codex", "idle", "stale", serde_json::Value::Null);
        let off = of(&idle, &WakeSwitches::default());
        assert_ne!(off.resume, Access::Proven);
        assert!(off.held.is_some());
        let on = of(
            &idle,
            &WakeSwitches {
                codex: true,
                ..WakeSwitches::default()
            },
        );
        assert_eq!(on.resume, Access::Proven);
        assert_eq!(on.held, None);
    }
}
