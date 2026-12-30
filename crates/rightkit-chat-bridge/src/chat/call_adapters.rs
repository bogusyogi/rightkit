//! The adapters behind [`super::calls::CallAdapter`] and what the `@` picker can call.
//!
//! * **An existing session** gets the ordinary exact-session send, from a return address made for
//!   the call, so its reply lands in that call's own inbox ([`reply_of`]). It runs under its own
//!   permissions, which the call does not change.
//! * **A new model chat** and a **registered agent** are a fresh `claude -p` session in an empty
//!   folder, on the chosen profile, with no MCP servers, hooks, settings or instructions files.
//!   Only the brief and the shared context go in. A provider with no enforceable no-tools mode is
//!   refused as unsupported.

use super::Identity;
use super::Store;
#[cfg(test)]
use super::calls::Authority;
use super::calls::CallAdapter;
use super::calls::CallRecord;
use super::calls::CallReport;
use super::calls::Execution;
use super::calls::Outcome;
use super::calls::Target as CallTo;
use super::capability::Access;
use super::return_address;
use super::return_address::Registration;
use super::return_address::Scope;
use super::roster::LocalSession;
use super::roster::Peer;
pub use rightkit_chat_bridge_adapters::chat::call_adapters::*;
#[cfg(test)]
use std::path::PathBuf;

/// Carries calls from this computer.
pub struct Adapter<'a> {
    pub store: &'a Store,
    pub me: &'a Identity,
    /// This computer's chats.
    pub sessions: &'a [LocalSession],
    /// Every chat that can be messaged, here and on linked computers.
    pub peers: &'a [Peer],
    pub setup: &'a CallSetup,
}

impl Adapter<'_> {
    fn send(&self, record: &CallRecord) -> CallReport {
        let refused = |why: &str| CallReport {
            execution: None,
            outcome: Outcome::Refused(why.to_string()),
        };
        let CallTo::ExistingSession {
            device,
            session_id,
            generation,
        } = &record.intent.target.target
        else {
            return refused("that call names no session");
        };
        let Some(peer) = self
            .peers
            .iter()
            .find(|p| &p.device == device && &p.session == session_id)
        else {
            return refused("that chat is gone");
        };
        if &generation_of(peer) != generation {
            return refused("that chat has changed since it was chosen");
        }
        if let Some(Access::LinkOnly { reason }) = peer.capability.as_ref().map(|c| &c.send) {
            return refused(reason);
        }
        let asked = Registration {
            app: APP,
            session_id: &record.intent.call_id,
            name: "Chat call",
            scope: Scope::Hidden,
            ttl: Some(REPLY_TTL),
        };
        let from = match return_address::register(self.store, &asked) {
            Ok(thread) => thread.caller(),
            Err(e) => return refused(&e.to_string()),
        };
        let execution = Some(Execution {
            device: device.clone(),
            session_id: session_id.clone(),
        });
        let sent = super::send_text_from_roster(
            self.store,
            self.me,
            &from,
            &peer.id,
            &payload(record),
            self.sessions,
        );
        let outcome = match sent {
            Ok(sent) => match sent.status.as_str() {
                "refused" | "unsupported" => Outcome::Refused(sent.detail),
                "unknown" => Outcome::Unknown(sent.detail),
                "queued" | "held" => Outcome::Unknown(WAITING_QUEUED.into()),
                _ => Outcome::Unknown(WAITING_DELIVERED.into()),
            },
            Err(e) => Outcome::Unknown(e.to_string()),
        };
        CallReport { execution, outcome }
    }
}

impl CallAdapter for Adapter<'_> {
    fn call(&self, record: &CallRecord) -> CallReport {
        if matches!(record.intent.target.target, CallTo::ExistingSession { .. }) {
            return self.send(record);
        }
        let refused = |why: String| CallReport {
            execution: None,
            outcome: Outcome::Refused(why),
        };
        let launch = match plan(self.setup, record, &uuid()) {
            Ok(launch) => launch,
            Err(why) => return refused(why),
        };
        let Some(claude) = self.setup.claude.as_deref() else {
            return refused("no Claude command-line program was found".into());
        };
        match run(claude, &launch) {
            Ok(outcome) => CallReport {
                execution: Some(Execution {
                    device: self.me.alias.clone(),
                    session_id: launch.session_id,
                }),
                outcome,
            },
            Err(why) => refused(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::calls::{CallIntent, CallState, CallTarget, Origin, Requester};
    use super::*;

    fn setup() -> CallSetup {
        let profile = |name: &str, unavailable: Option<&str>| CallProfile {
            provider: "claude".into(),
            name: name.into(),
            config_dir: PathBuf::from("/made-up").join(name),
            unavailable: unavailable.map(String::from),
        };
        CallSetup {
            profiles: vec![profile("work", None), profile("old", Some("revoked"))],
            models: ["work", "old"]
                .map(|p| CallModel {
                    provider: "claude".into(),
                    profile: p.into(),
                    model: "some-model".into(),
                    label: "Some".into(),
                })
                .to_vec(),
            agents: vec![CallAgent {
                agent_id: "helper".into(),
                revision: "2".into(),
                name: "Helper".into(),
                provider: "claude".into(),
                profile: "work".into(),
                model: "some-model".into(),
                instructions: "Help.".into(),
                tools: vec!["Read".into(), "Grep".into(), "Bash".into()],
                excluded_tools: vec!["Grep".into()],
            }],
            claude: None,
        }
    }

    fn record(target: CallTo, authority: Authority) -> CallRecord {
        CallRecord {
            intent: CallIntent {
                call_id: "c".into(),
                origin: Origin {
                    device: "here".into(),
                    session_id: "parent".into(),
                    requester: Requester::Owner,
                },
                parent_thread: "t".into(),
                parent_message: "m".into(),
                target: CallTarget::new(target),
                brief: "the brief".into(),
                context: vec!["shared note".into()],
                expires_ms: 1_000,
                authority,
            },
            created_ms: 0,
            state: CallState::Running,
            execution: None,
            answer: None,
            reason: None,
            landed: false,
        }
    }

    fn model(profile: &str) -> CallTo {
        CallTo::NewModelChat {
            provider: "claude".into(),
            profile: profile.into(),
            model: "some-model".into(),
        }
    }

    fn agent(revision: &str) -> CallTo {
        CallTo::RegisteredAgent {
            agent_id: "helper".into(),
            revision: revision.into(),
        }
    }

    #[test]
    fn a_model_chat_gets_only_what_was_shared_and_no_tools() {
        let mut call = record(model("work"), Authority::NoTools);
        call.intent.parent_thread = "UNSHARED-MARKER".into();
        let launch = plan(&setup(), &call, "id").unwrap();
        assert_eq!(
            launch.stdin,
            "the brief\n\n--- Shared context ---\nshared note"
        );
        assert!(!format!("{launch:?}").contains("UNSHARED-MARKER"));
        let tools = launch.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(launch.args[tools + 1], "");
    }

    #[test]
    fn a_wrong_or_revoked_profile_and_a_changed_agent_launch_nothing() {
        let setup = setup();
        for target in [model("other"), model("old"), agent("1")] {
            assert!(plan(&setup, &record(target, Authority::ReadOnly), "id").is_err());
        }
    }

    #[test]
    fn an_excluded_or_writing_tool_is_not_in_the_launch() {
        let launch = plan(&setup(), &record(agent("2"), Authority::ReadOnly), "id").unwrap();
        let tools = launch.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(launch.args[tools + 1], "Read");
        assert!(
            !launch
                .args
                .iter()
                .any(|a| a.contains("Grep") || a.contains("Bash"))
        );
    }

    #[test]
    fn a_replaced_profile_or_an_unreachable_chat_is_refused_and_not_sent() {
        let chosen = Peer {
            id: "there:s".into(),
            session: "s".into(),
            name: "Chat".into(),
            display: "Chat on there".into(),
            device: "there".into(),
            device_alias: "there".into(),
            local: false,
            kind: "claude".into(),
            cwd: String::new(),
            status: "idle".into(),
            updated_ms: None,
            liveness: "live".into(),
            last_seen_ms: None,
            wake: String::new(),
            account: "Claude A".into(),
            capability: None,
            former: Vec::new(),
        };
        let call = record(
            CallTo::ExistingSession {
                device: "there".into(),
                session_id: "s".into(),
                generation: generation_of(&chosen),
            },
            Authority::ReadOnly,
        );
        let mut replaced = chosen.clone();
        replaced.account = "Claude B".into();
        let mut offline = chosen;
        offline.capability =
            Some(super::super::capability::Capability::app_sdk("s", &[]).unreachable());
        let store = Store::new(&std::env::temp_dir().join(format!("chat-adapter-{}", uuid())));
        let me = Identity {
            alias: "here".into(),
        };
        let setup = setup();
        for (peer, why) in [(replaced, "has changed"), (offline, "cannot be reached")] {
            let adapter = Adapter {
                store: &store,
                me: &me,
                sessions: &[],
                peers: &[peer],
                setup: &setup,
            };
            let report = adapter.call(&call);
            assert!(
                matches!(&report.outcome, Outcome::Refused(said) if said.contains(why)),
                "{report:?}"
            );
        }
        let _ = std::fs::remove_dir_all(store.root());
    }
}
