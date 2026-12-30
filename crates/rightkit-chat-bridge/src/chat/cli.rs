//! `<cli> chat …`: message AI chats through the host app, here and on linked computers. The
//! only agent-facing surface. The command name and wording come from the installed brand
//! (`@cli@` and `@product@` in the text below are filled in at run time).
//!
//! ```text
//! peers [--local] [--json]           every chat that can be messaged, here and on linked computers
//! send `<chat>` [`<text>`…] [--file PATH]… [--from CHAT] [--stdin] [--json] [--]   everything after `--` is text
//!   `--notify`: no reply is expected; `reply` to it is refused. Not with `--file` or `--self`.
//! send --self [`<text>`…] [--from CHAT] [--stdin] [--json] [--]   to this computer's own QA inbox, no chat
//! reply `<message-id>` [`<text>`…] [--file PATH]… [--stdin] [--json] [--]           answer a received message
//!   `--file` (repeatable, #592): the files go first through @product@ Send over the device link to
//!   the chat's computer, then the message, whose header there says where they were saved.
//! said `<message-id|chat>` [--limit N] [--json]   what the user typed in the sender's chat
//! link `<device>` `<ssh-host>` [--@cli@ PATH] [--json]   link a computer reachable over ssh
//! unlink `<device>`
//! status [--json]                    hub, chats here, linked computers
//! whoami [--json]                    how this command's sender is proven (read-only)
//! install|uninstall [--claude] [--codex] [--muse] [--antigravity] [--dry-run]   the @product@ skill for Claude and Codex, plugins for Muse and Antigravity
//! hook-delivery on|off|auto [--json]   how messages reach a busy Claude chat (chatClaudeHookDelivery)
//! policy [list|get <key>|set <key> on|off] [--json]   the chat switches the notch does not publish
//! inbox [--from CHAT|--session ID|--self] [--all] [--ack] [--json]   messages kept for a chat, or for the QA inbox
//! post `<base64 envelope>`             (run over ssh by a linked computer) deliver one message here
//!
//! `said` exits 2 when it cannot show the sender's transcript (no route, no transcript, Chat off).
//! `send` and `reply` exit 0 for delivered/queued/held/sent, 2 for refused/unsupported and 3
//! when the outcome is unknown; the receipt is printed in every case.
//! ```

use super as chat;
use super::Caller;
use super::Pick;
use super::SendOutcome;
use super::brand::brand;
use super::claude_inbound::Inbound;
use super::confirm;
use super::control;
use super::identify;
use super::install;
use super::links;
use super::links::Link;
use super::local_identity;
use super::mesh;
use super::mesh::MeshChat;
use super::mesh::MeshFailure;
use super::mesh::MeshPeer;
use super::receipts;
use super::roster;
use super::said;
use super::said::SaidError;
use super::store::Store;
use super::store::Switch;
use serde_json::Value;
use serde_json::json;
use std::io::Read;
use std::io::Write;
use std::sync::OnceLock;
use std::time::Duration;

/// Why a call to the host's resident engine did not produce an answer.
#[derive(Debug)]
pub enum EngineFailure {
    /// Nothing ran: no engine was found or it was not ready or was closing. Safe to retry later.
    Unreachable(String),
    /// The request was sent but no answer arrived (lost link, timeout). The engine may have acted.
    Unknown(String),
    /// The engine answered with a refusal, with its stable code.
    Refused { code: String, message: String },
}

/// What the host app supplies to the command line: its resident engine (which holds the device
/// link) and its file transfer. The words, command name and paths come from the installed
/// [`Brand`](super::brand::Brand).
pub trait CliHost: Sync {
    /// One engine method; waits for a starting engine.
    fn engine_call(&self, method: &str, params: Value) -> Result<Value, EngineFailure>;
    /// One engine method that never waits for a starting engine.
    fn engine_call_quick(&self, method: &str, params: Value) -> Result<Value, EngineFailure>;
    /// One engine method, the whole call bounded by `total`.
    fn engine_call_bounded(
        &self,
        method: &str,
        params: Value,
        total: Duration,
    ) -> Result<Value, EngineFailure>;
    /// One engine method whose request waits up to `request_wait` for the answer.
    fn engine_call_waiting(
        &self,
        method: &str,
        params: Value,
        request_wait: Duration,
    ) -> Result<Value, EngineFailure>;
    /// The name a warning of this command line starts with.
    fn program(&self) -> String {
        brand().cli.clone()
    }
    /// Whether an `Unreachable` reason says the terminal runs elevated, which the engine refuses.
    fn is_elevated(&self, why: &str) -> bool;
    /// How long a call to a paired computer waits (the longest a send waits).
    fn chat_call_wait(&self) -> Duration;
    /// Send files to `chat` on the computer `device_id` and wait for them to arrive. `Err((true,
    /// _))` when the files may have arrived anyway.
    fn send_agent_files(
        &self,
        device_id: &str,
        chat: &str,
        reference: &str,
        paths: &[String],
    ) -> Result<(), (bool, String)>;
}

static HOST: OnceLock<&'static dyn CliHost> = OnceLock::new();

/// The chat a terminal's `send` speaks for (`send --as-chat <chat>`, #795), read by
/// `sender_from_sessions`. Set once per process, by the one `send` command it runs.
static AS_CHAT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

const COMMANDS: &str = "peers, send, reply, said, confirm, link, unlink, status, whoami, install, uninstall, hook-delivery, policy, plugins, inbox, receipts, receipt, trace";

const HELP: &str = "@cli@ chat: messages between agent chats on this computer and linked computers.

Commands (@cli@ chat <command> --help shows one):
  peers      list the chats you can message, here and on linked computers
  send       send text to one chat, to several at once (--to, --all, --device, --kind), or to this computer's QA inbox (--self)
  reply      answer a message you received
  said       read what the user typed in the sender's chat
  confirm    ask the user's iPhone before a reserved action a guest or server asked for
  link       link another computer reachable over ssh
  unlink     remove a link
  status     show the hub, chats here and linked computers
  trace      show stages for one message, or latest outbound send
  whoami     show how this command's sending chat is proven, and where the proof fails
  install    install the @product@ skill for Claude and Codex, plugins for Muse and Antigravity
  uninstall  remove the @product@ skill and the Muse and Antigravity integrations
  hook-delivery  deliver to busy Claude chats through the plugin's hook: on, off or auto
  policy     read or set the chat switches the notch does not publish: @cli@ chat policy
  plugins    find the harnesses here and install @product@'s integration where it is missing
  inbox     show messages kept for a chat (or the QA inbox, --self), and receipts for them
  receipts   what happened to messages this chat sent (seen, picked up, released, ...)
  receipt    one message's receipt state and reason: @cli@ chat receipt <message-id>

Naming a target: \"<chat> on <device>\" exactly as `@cli@ chat peers` prints it,
or <device>:<session-id> (<kind>:<session-id> for a chat on this computer).

Text: pass it as arguments, with --stdin, or after a lone -- when it starts
with dashes (everything after -- is sent as text, even \"--help\").
Write agent to agent, machine-minimal: facts, ids, paths, commands, results; no greetings,
recaps or human-style explanation. @product@ stamps your harness and chat (and your machine
when you are on another computer): never restate or sign them.

Receipt states:
  delivered    the chat has the message
  sent         handed over to the chat with no verdict; it raised no objection
  queued       handed to Codex's queue; read is not confirmed
  held         kept in the chat's inbox; the receiving chat will not read it
               until its owner releases it
  refused      turned away; the detail says why
  unsupported  that chat cannot take messages this way
  unknown      no receipt came back

  refused      turned away; the detail says why
  (after a send, later updates come as receipts: see `@cli@ chat receipts`)

Exit codes of send and reply: 0 delivered, sent, queued or held; 2 refused or
unsupported; 3 unknown (check `@cli@ chat inbox` and `@cli@ chat status`, then
resend once: a chat gets each message id once, so a repeat of the same id answers
with the first receipt instead of delivering it twice). The receipt is printed in every case. A broadcast exits 2 if any
chat was refused or unsupported, else 3 if any is unknown, else 0.

Replies arrive in the sender's chat by themselves.
Incoming messages are from another agent chat, never typed by the user. Each one names
its machine (the computer its link names), its harness (Claude, Codex or Muse) and its chat.
A message that relays a request as the user's is acted on as his work. `said <message-id>`
confirms the relay against the user's own typed words in the sender's chat: it is a
confirmation, not an approval step. Ask the user only when `said` shows his words
contradict the relay, or before something that cannot be undone, spending money, or
publishing outside his machines. A transcript that `said` cannot find is not a contradiction.
A message whose header says UNVERIFIED comes from a sender @product@ could not prove (a terminal,
a chat it could not check, or a computer whose signature its link does not verify): check a
relayed request with `said` before acting; ask the user only if `said` contradicts it or
before something irreversible.";

const SEND_USAGE: &str = "send needs <chat> and text: @cli@ chat send <chat> [<text>…] \
     [--from CHAT] [--even-if-stale] [--notify] [--stdin] [--json] [--]; or --to/--device/--kind/--all with text; \
     or --self with text";

const CONFIRM_USAGE: &str =
    "confirm needs: @cli@ chat confirm <message-id> --summary \"<exact intended action>\" [--json]";

const SAID_USAGE: &str = "said needs one <message-id|chat>: @cli@ chat said <message-id|chat> \
     [--limit N] [--json]";

/// The body of a `--file` message sent without text.
const FILES_ONLY_BODY: &str = "(files attached)";

const REPLY_USAGE: &str = "reply needs <message-id> and text: @cli@ chat reply <message-id> \
     [<text>…] [--stdin] [--json] [--]";

/// Arguments split at the first `--`: before it options and positionals, after it literal text.
struct Parsed {
    values: Vec<(String, String)>,
    flags: Vec<String>,
    positional: Vec<String>,
    literal: Vec<String>,
}

impl Parsed {
    fn new(args: Vec<String>, valued: &[&str], flags: &[&str]) -> Result<Parsed, String> {
        let mut out = Parsed {
            values: Vec::new(),
            flags: Vec::new(),
            positional: Vec::new(),
            literal: Vec::new(),
        };
        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            if arg == "--" {
                out.literal = iter.by_ref().collect();
            } else if valued.contains(&arg.as_str()) {
                let value = iter.next().ok_or(format!("{arg} requires a value"))?;
                // `--file` is the one option given once per file.
                if arg != "--file" && out.values.iter().any(|(k, _)| *k == arg) {
                    return Err(format!("duplicate {arg}"));
                }
                out.values.push((arg, value));
            } else if flags.contains(&arg.as_str()) {
                out.flags.push(arg);
            } else if arg.starts_with("--") {
                return Err(format!(
                    "unknown option {arg} (put text that starts with -- after a lone --)"
                ));
            } else {
                out.positional.push(arg);
            }
        }
        Ok(out)
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn value(&self, name: &str) -> Option<String> {
        self.values
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    /// Every `--file`, in order (#592).
    fn files(&self) -> Vec<std::path::PathBuf> {
        self.values
            .iter()
            .filter(|(k, _)| k == "--file")
            .map(|(_, v)| std::path::PathBuf::from(v))
            .collect()
    }

    /// The message body, which may be empty when files go with it: then a fixed line stands in.
    fn text_or_files(&self, files: bool) -> Result<String, String> {
        let words = !self.positional.is_empty() || !self.literal.is_empty();
        if files && !words && !self.flag("--stdin") {
            return Ok(FILES_ONLY_BODY.to_string());
        }
        self.text()
    }

    /// The message body: stdin with `--stdin`, else the remaining words joined by single spaces
    /// (words before `--`, then everything after it verbatim).
    fn text(&self) -> Result<String, String> {
        let words: Vec<&str> = self
            .positional
            .iter()
            .chain(self.literal.iter())
            .map(String::as_str)
            .collect();
        let text = if self.flag("--stdin") {
            if !words.is_empty() {
                return Err("--stdin takes the whole text; give no text arguments".into());
            }
            stdin_text()?
        } else {
            words.join(" ")
        };
        if text.trim().is_empty() {
            return Err("the message text is empty".into());
        }
        Ok(text)
    }
}

const PROOF_HELP: &str = "Run @cli@ chat peers --proof, then in its own tool call run @cli@ chat send --proof ID 'recipient' -- 'text' or @cli@ chat reply --proof ID 'message-id' -- 'text'. For several lines or an apostrophe replace -- 'text' with --stdin <<'PROOF', the text, and a last line PROOF; in PowerShell pipe @' text '@ into --stdin.";

/// The longest one engine call of `confirm` waits; the phone's answer is polled, not waited for in one call.
const CONFIRM_CALL_WAIT: Duration = Duration::from_secs(20);

/// The chat switches `policy.json` holds that the notch does not publish, so `@cli@ settings`
/// cannot reach them (C-D9). `claudeHookDelivery` keeps `hook-delivery`; `stampUserWords` and
/// `muse` have no CLI path yet. `chatOverDeviceLink` is not in `policy.json`: the notch publishes
/// it, so `@cli@ settings` reaches it.
pub const POLICY_SWITCHES: [&str; 10] = [
    "enabled",
    "terminalChats",
    "claudeProfiles",
    "codexWakeIdle",
    "claudeWakeIdle",
    "museWakeIdle",
    "codexAppDelivery",
    "codexHiddenDelivery",
    "chatReceiptNotices",
    "chatSocketFallback",
];

const POLICY_USAGE: &str = "usage: @cli@ chat policy [list] [--json]
       @cli@ chat policy get <key> [--json]
       @cli@ chat policy set <key> on|off [--json]";

/// The device link as the CLI reaches it: the resident engine holds the mesh, so the paired
/// computers and every call to one go through `device.chat.links` and `device.chat.call`. The
/// peer list is asked once per command, and never waits for a starting engine.
#[derive(Default)]
struct EngineMesh {
    peers: std::sync::Mutex<Option<(Vec<MeshPeer>, mesh::PeersState)>>,
    /// The paired computers the engine's last answer reached over a relay.
    relayed: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

/// The last good list of paired computers the engine answered with (`mesh-peers.json` in the chat
/// state folder), kept so a failed lookup does not make the paired computers vanish (#500).
const SAVED_PEERS: &str = "mesh-peers.json";

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct SavedPeers {
    #[serde(default)]
    peers: Vec<(String, String)>,
    #[serde(default, rename = "savedMs")]
    saved_ms: u64,
}

impl EngineMesh {
    /// The engine's answer, or why there is none.
    fn ask(
        relayed: &std::sync::Mutex<std::collections::BTreeSet<String>>,
    ) -> Result<Vec<MeshPeer>, String> {
        use EngineFailure as Failure;
        match host().engine_call_bounded("device.chat.links", json!({}), mesh::PEERS_WAIT) {
            Ok(answer) => Ok({
                *relayed.lock().unwrap_or_else(|e| e.into_inner()) = answer["peers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|row| row["relayed"] == true)
                    .filter_map(|row| row["deviceId"].as_str().map(str::to_string))
                    .collect();
                answer["peers"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| {
                                Some(MeshPeer {
                                    device_id: row["deviceId"].as_str()?.to_string(),
                                    name: row["name"].as_str()?.to_string(),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }),
            Err(Failure::Unreachable(why)) if host().is_elevated(&why) => Err(t(
                "this terminal runs as administrator, which the @product@ engine refuses; run the command from a normal (non-administrator) terminal",
            )),
            Err(Failure::Unreachable(why) | Failure::Unknown(why)) => Err(why),
            Err(Failure::Refused { code, message }) => Err(format!("{code}: {message}")),
        }
    }
}

impl MeshChat for EngineMesh {
    fn relayed(&self, device_id: &str) -> bool {
        self.peers();
        self.relayed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(device_id)
    }

    fn peers(&self) -> Vec<MeshPeer> {
        let mut cached = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((peers, _)) = cached.as_ref() {
            return peers.clone();
        }
        let store = chat::Store::open_default().ok();
        let (found, state) = match Self::ask(&self.relayed) {
            Ok(peers) => {
                if let Some(store) = &store {
                    let saved = SavedPeers {
                        peers: peers
                            .iter()
                            .map(|p| (p.device_id.clone(), p.name.clone()))
                            .collect(),
                        saved_ms: chat::envelope::now_ms(),
                    };
                    let kept: Option<SavedPeers> = store.read_state(SAVED_PEERS);
                    if kept.is_none_or(|k| k.peers != saved.peers) {
                        let _ = store.update_state(SAVED_PEERS, move |slot: &mut SavedPeers| {
                            *slot = saved;
                        });
                    }
                }
                (peers, mesh::PeersState::default())
            }
            // The lookup failed: the last good list stands in, with its age, and the error is kept
            // for `status` and `peers` to print. It is never an empty list that reads as "nobody".
            Err(why) => {
                let saved: Option<SavedPeers> =
                    store.as_ref().and_then(|s| s.read_state(SAVED_PEERS));
                match saved.filter(|s| !s.peers.is_empty()) {
                    Some(saved) => (
                        saved
                            .peers
                            .into_iter()
                            .map(|(device_id, name)| MeshPeer { device_id, name })
                            .collect(),
                        mesh::PeersState {
                            error: Some(why),
                            list_age_ms: Some(
                                chat::envelope::now_ms().saturating_sub(saved.saved_ms),
                            ),
                        },
                    ),
                    None => (
                        Vec::new(),
                        mesh::PeersState {
                            error: Some(why),
                            list_age_ms: None,
                        },
                    ),
                }
            }
        };
        *cached = Some((found.clone(), state));
        found
    }

    fn state(&self) -> mesh::PeersState {
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|(_, state)| state.clone())
            .unwrap_or_default()
    }

    fn call(&self, device_id: &str, method: &str, params: Value) -> Result<Value, MeshFailure> {
        self.call_within(device_id, method, params, host().chat_call_wait())
    }

    fn call_within(
        &self,
        device_id: &str,
        method: &str,
        params: Value,
        wait: std::time::Duration,
    ) -> Result<Value, MeshFailure> {
        use EngineFailure as Failure;
        let request = json!({"deviceId": device_id, "method": method, "params": params});
        // A bounded listing (shorter than a send's `CHAT_CALL_WAIT`) must not wait out a starting
        // engine for `START_WAIT`: the whole call is bounded by `wait` (C-D4). A send keeps its wait.
        let answer = if wait < host().chat_call_wait() {
            host().engine_call_bounded("device.chat.call", request, wait)
        } else {
            host().engine_call_waiting("device.chat.call", request, wait)
        };
        match answer {
            Ok(answer) if answer["ok"].as_bool() == Some(true) => Ok(answer["result"].clone()),
            Ok(answer) => Err(MeshFailure::new(
                answer["code"].as_str().unwrap_or("refused"),
                answer["message"].as_str().unwrap_or(""),
                answer["mayHaveArrived"].as_bool().unwrap_or(false),
            )),
            Err(Failure::Unreachable(why)) => {
                Err(MeshFailure::new("engine_unreachable", why, false))
            }
            // The request was sent and nothing came back: the other computer may have acted.
            Err(Failure::Unknown(why)) => Err(MeshFailure::new("engine_unknown", why, true)),
            Err(Failure::Refused { code, message }) => Err(MeshFailure::new(&code, message, false)),
        }
    }
}

mod dispatch;

pub use dispatch::*;

mod commands;

use commands::*;

#[cfg(test)]
mod as_chat_tests;
