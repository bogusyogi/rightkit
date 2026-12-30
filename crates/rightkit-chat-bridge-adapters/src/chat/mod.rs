//! The host app chat: the cross-machine part of AI chats messaging each other.
//! Chats on one computer already talk natively (Claude to Claude over their
//! sockets, Claude to Codex with `codex queue`). the host app links computers over
//! ssh and delivers natively on the receiving side.
//!
//! Pieces
//! * `calls`: durable calls to a chat, a new model chat or a registered agent, answered on the
//!   card they were asked from.
//! * `envelope`: the JSON message (`from`, `to`, `body`).
//! * `links`: linked computers (`links.json`) and the two remote commands run
//!   over ssh: list chats, post one envelope.
//! * `mesh`: chat over the device link (paired computers as links beside ssh): its four methods,
//!   who may use them, and the stamp that names the sender from the mesh.
//! * `store`: inboxes, links, registered chats, the hub's heartbeat.
//! * `receipts`: updates sent back to the sender after a send (seen, picked up, released,
//!   refused, expired), stored per sending chat, posted over the same link as replies.
//! * `roster`: which chats exist (`LocalSession`, `Peer`).
//! * `control`: how the CLI asks the running hub to deliver (files in the state folder).
//! * `hub`: what the hub runs: registration as a Claude peer, heartbeat,
//!   replies routed back over links, control requests, status.
//! * `deliver_claude`, `deliver_codex`: native delivery into a chat here.
//! * `deliver_hook`, `muse`: Muse (and any later hook harness) chats, found in Muse's own index and
//!   reached through the host app plugin's hook.
//! * `install`: puts Chat skill where Claude and Codex load it.
//! * `said`: what a chat's user typed in that chat, read from its transcript (`<cli> chat said`).
//!
//! The agent-facing surface is the CLI (`<cli> chat peers|send|link|status`),
//! built on `all_peers`, `identify` and `send_text`. `Receipt` carries a
//! `ReceiptState`: `Delivered` (the chat has it), `Queued` (the chat's own
//! queue has it), `Sent` (posted, not confirmed), `Held` (stored in the chat's
//! chat inbox, `<cli> chat inbox`; returned only after that write was
//! verified), `Refused`, `Unsupported` (this chat can't be pushed to) and
//! `Unknown` (the outcome could not be established).
//!
//! Chat switch: when Chat is off on a computer (`Store::chat_enabled`),
//! `send_text`, `receive`, `deliver_here` and the hub's control and reply paths
//! return `Refused` (`"Chat is off on <device>"`) and keep no inbox copy.

use deliver_codex::DiscoveryError;
pub use rightkit_chat_bridge_core::chat::*;
use serde_json::json;
use std::time::Duration;

/// Where this computer's chat signing key lives: `<chat>/chat-key.json`, owner-only.
pub const CHAT_KEY_FILE: &str = "chat-key.json";

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ChatKeyFile {
    /// The Ed25519 seed, 32 bytes as hex.
    #[serde(default)]
    pub seed: String,
}

/// What `repeat_receipt` says of a message another delivery holds in progress.
pub const IN_PROGRESS_REPEAT: &str = "is still being delivered to this chat";

/// What `repeat_receipt` says of a message another delivery already finished.
pub const DONE_REPEAT: &str = "already reached this chat and was not delivered again";

/// `DONE_REPEAT` for a delivery that finished as `unknown`.
pub const MAYBE_REPEAT: &str = "may have reached this chat and is not pushed again";

pub type HoldKey = (String, String);

/// Holds on one message for one chat in this process, by chat and message id: receives running
/// (`receiving_turn`), hub deliveries running (`delivering`) and deliveries this hub posted to
/// itself that its worker has not adopted yet (`pending`, `PendingHold`, counted in `count` too).
#[derive(Default)]
pub struct Holders {
    pub count: std::collections::HashMap<HoldKey, usize>,
    /// By the token the request carries (`HANDED_HOLD`): the key and when the hold lapses.
    pub pending: std::collections::HashMap<String, (HoldKey, std::time::Instant)>,
}

impl Holders {
    pub fn add(&mut self, key: &HoldKey) {
        *self.count.entry(key.clone()).or_insert(0) += 1;
    }

    pub fn hold(&mut self, key: HoldKey) -> ReceivingTurn {
        self.add(&key);
        ReceivingTurn { key }
    }

    pub fn let_go(&mut self, key: &HoldKey) {
        if let Some(count) = self.count.get_mut(key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.count.remove(key);
            }
        }
    }

    /// Drop the pending holds no worker adopted in time (`PENDING_TTL`); true when any lapsed.
    pub fn lapse(&mut self, now: std::time::Instant) -> bool {
        let lapsed: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, (_, until))| *until <= now)
            .map(|(token, _)| token.clone())
            .collect();
        for token in &lapsed {
            if let Some((key, _)) = self.pending.remove(token) {
                self.let_go(&key);
            }
        }
        !lapsed.is_empty()
    }
}

pub static RECEIVING: std::sync::LazyLock<(std::sync::Mutex<Holders>, std::sync::Condvar)> =
    std::sync::LazyLock::new(Default::default);

/// A hold on a message for one chat; the next receive of it may go once every hold drops.
pub struct ReceivingTurn {
    pub key: HoldKey,
}

impl Drop for ReceivingTurn {
    fn drop(&mut self) {
        holders().let_go(&self.key);
        RECEIVING.1.notify_all();
    }
}

/// The request arg naming the hold a delivery this hub posted to itself took (`PendingHold`).
pub const HANDED_HOLD: &str = "hold";

/// A pending hold lapses this long after it was taken: the control reader claims no request older
/// than this (`control::REQUEST_TTL_MS`). A worker that starts later takes a hold of its own.
pub const PENDING_TTL: Duration = Duration::from_millis(control::REQUEST_TTL_MS);

/// A hold this hub takes on a message before it posts its `deliver` to itself, so the message is
/// held from before the request can be claimed until the worker that claims it adopts the hold
/// (`delivering`). Dropped, it lets go unless a worker adopted it; `hand_off` leaves it for the
/// worker. One no worker adopts lapses at `PENDING_TTL`.
pub struct PendingHold {
    pub token: String,
    pub handed: bool,
}

impl PendingHold {
    pub fn take(session: &str, msg_id: &str) -> Self {
        let token = random_hex(8);
        let key = (session.to_string(), msg_id.to_string());
        let now = std::time::Instant::now();
        let mut holders = holders();
        if holders.lapse(now) {
            RECEIVING.1.notify_all();
        }
        holders.add(&key);
        holders
            .pending
            .insert(token.clone(), (key, now + PENDING_TTL));
        Self {
            token,
            handed: false,
        }
    }

    /// The hub may have claimed the request: its worker adopts the hold.
    pub fn hand_off(mut self) {
        self.handed = true;
    }
}

impl Drop for PendingHold {
    fn drop(&mut self) {
        if self.handed {
            return;
        }
        let mut holders = holders();
        if let Some((key, _)) = holders.pending.remove(&self.token) {
            holders.let_go(&key);
            drop(holders);
            RECEIVING.1.notify_all();
        }
    }
}

/// The request arg carrying the sender's `local_sender_proof` to the hub's `deliver` worker.
pub const PROOF_ARG: &str = "sender_proof";

/// What every envelope of one send from `from` carries whoever it goes to: the sending chat's
/// harness and, for a chat proven from the calling process (#191), the user's latest turns from its
/// transcript (#400). Read once per send: a group send read the whole roster and the transcript
/// again for every chat.
pub struct FromChat {
    pub harness: String,
    pub stamp: Option<Vec<envelope::UserWords>>,
    /// The process the calling command proved its chat runs in (`sender_process_of`), read where
    /// the caller was proved: a group send delivers on other threads, which hold no proof.
    pub sender: Option<store::SenderProcess>,
    pub mode: Option<&'static str>,
}

impl FromChat {
    /// `sessions`: the roster this send already read; `None` reads it.
    pub fn read(
        store: &Store,
        me: &Identity,
        from: &Caller,
        sessions: Option<&[LocalSession]>,
    ) -> FromChat {
        let harness = if from.id == CLI_CALLER_ID {
            String::new()
        } else {
            match sessions {
                Some(sessions) => harness_in(sessions, &from.id),
                None => harness_of_chat(store, &from.id),
            }
        };
        let sender = from.detected.then(|| sender_process_of(&from.id)).flatten();
        let stamp = from
            .detected
            .then(|| said::stamp_for(store, me, &harness, &from.id));
        let mode = (from.detected && harness == "claude")
            .then(|| codex_hook::claude_mode(&from.id))
            .flatten();
        FromChat {
            harness,
            stamp,
            sender,
            mode,
        }
    }
}

/// The chat a chat command runs in: who a message is from and where a
/// native reply should land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub id: String,
    pub name: String,
    /// The calling Claude chat's own messaging socket.
    pub reply_socket: Option<String>,
    /// Proven from the calling process (`identify`): this command descends from the one
    /// process the chat's own registry names for it. Never from `--from`, a route or an
    /// environment variable alone. Only then is the envelope marked verified and the user's
    /// words stamped from its transcript, so a sender cannot attach another
    /// chat's words to its message.
    pub detected: bool,
}

/// What runs as one process above this command, as the chat registries say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatProcess {
    /// Exactly one chat: the Claude chat whose own registry file (`sessions/<pid>.json`) names
    /// this process. The caller is proven (`detected`).
    One(Caller),
    /// A process of the `kind` harness (Codex, Muse), named for it or registered by its hook.
    /// One such process can run several chats (the Codex app's server runs every thread), so it
    /// cannot say by itself which chat runs the command.
    Harness(String),
}

/// How often a Claude registry file that exists but could not be read, parsed or start-checked is
/// read before its folder is passed over, and the pause between reads. Claude rewrites the file
/// every few minutes, and a read during the rewrite sees a partial file (1 send in 9 went out as
/// the CLI on Windows).
pub const REGISTRY_TRIES: u32 = 3;

pub const REGISTRY_PAUSE: Duration = Duration::from_millis(25);

/// The start check a registry read applies (`deliver_claude::start_check`): the gap in seconds
/// between the recorded and the live start, `None` when nothing is recorded.
pub type StartCheck<'a> =
    dyn Fn(u32, Option<&str>, Option<&str>) -> Option<Result<f64, &'static str>> + 'a;

/// What one read of a registry file found.
pub enum RegistryRead {
    Chat(Caller),
    /// Passed over for good: no file, another pid, the host app's own, no session.
    Skip(String),
    /// Passed over for now: unreadable, not JSON, or the start check failed; read again.
    Retry(String),
}

/// The variables a Claude chat sets for the commands it runs.
pub const CLAUDE_VARIABLES: [&str; 3] = [
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
];

thread_local! {
    /// Why the last `identify` on this thread proved as it did, when it is worth a trace mark.
    pub static PROOF_NOTE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// Set only while `identify` proves the caller from its process.
    pub static CAPTURING_SENDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The Claude chats (session id) and the processes the last `identify` on this thread verified
    /// from their own registry files: what `sender_process_of` offers a delivered message's route.
    pub static SENDER_PROCESSES: std::cell::RefCell<Vec<(String, store::SenderProcess)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// How long a delivery handed to the hub waits for the chat's verdict. Past it a request the hub
/// took is reported `queued` (it has the message and goes on delivering it, or keeps it in the
/// chat's inbox), so a send never
/// waits for a slow chat. A post from another computer runs this wait inside the ssh command
/// that computer gives up on at `links::REMOTE_TIMEOUT`, so it ends with room for ssh to start.
pub const HUB_VERDICT_WAIT: Duration = Duration::from_secs(15);

const _: () = assert!(HUB_VERDICT_WAIT.as_millis() + 5_000 <= links::REMOTE_TIMEOUT.as_millis());

/// How long one chat of a group send waits for its verdict once the hub has the message; past it
/// the message is reported `queued` and its receipt comes later. One slow chat then never holds
/// the sender (a 12-chat send took over 4 minutes).
pub const GROUP_VERDICT_WAIT: Duration = Duration::from_secs(3);

const _: () = assert!(GROUP_VERDICT_WAIT.as_millis() < HUB_VERDICT_WAIT.as_millis());

/// The listings a group send resolves every pick against (`resolve_target_routed`): each linked
/// computer is asked once for the whole send, not once per pick (12 picks took 12 s), and the
/// listing of every link waits at most `mesh::PEERS_WAIT`, never an offline link's
/// `REMOTE_TIMEOUT` (60 s), before any delivery starts.
#[derive(Default)]
pub struct Listings {
    pub by_link: std::cell::RefCell<Vec<LinkListing>>,
    pub all: std::cell::RefCell<Option<Vec<links::RemoteChats>>>,
}

/// A link's name and what it answered.
pub type LinkListing = (String, Result<links::RemoteListing, String>);

impl Listings {
    /// `links::list_chats_or_twin`, asked once per link.
    pub fn chats_of(
        &self,
        store: &Store,
        link: &links::Link,
    ) -> Result<links::RemoteListing, String> {
        let kept = self
            .by_link
            .borrow()
            .iter()
            .find(|(device, _)| device.eq_ignore_ascii_case(&link.device))
            .map(|(_, listing)| listing.clone());
        if let Some(listing) = kept {
            return listing;
        }
        let listing = links::list_chats_or_twin(store, link);
        self.by_link
            .borrow_mut()
            .push((link.device.clone(), listing.clone()));
        listing
    }

    /// `links::list_all_within` with `mesh::PEERS_WAIT`, asked once. A link that does not answer
    /// in time is listed from its kept listing, as unreachable.
    pub fn all(&self, store: &Store) -> Vec<links::RemoteChats> {
        if let Some(remotes) = self.all.borrow().as_ref() {
            return remotes.clone();
        }
        let remotes = links::list_all_within(store, Some(mesh::PEERS_WAIT));
        *self.all.borrow_mut() = Some(remotes.clone());
        remotes
    }

    /// `resolve_target` for one pick, against `sessions` and the kept listings.
    pub fn resolve(
        &self,
        store: &Store,
        me: &Identity,
        to: &str,
        sessions: &[LocalSession],
    ) -> Result<(Peer, Option<LocalSession>), ChatError> {
        resolve_target_routed(store, me, to, Some(sessions), Some(self))
            .map(|(peer, known, _)| (peer, known))
    }

    /// `all_peers`, from `sessions` and the kept listing.
    pub fn peers(&self, store: &Store, me: &Identity, sessions: &[LocalSession]) -> Vec<Peer> {
        roster::merge_with(
            sessions,
            &me.alias,
            &self.all(store),
            &links::live_sessions_elsewhere(store),
        )
    }
}

/// The most chats one broadcast may reach.
pub const FANOUT_LIMIT: usize = 50;

/// Which chats a send reaches: one named chat, or a group selected at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// One chat, named the way `send` takes a target.
    Chat(String),
    /// Every chat not known to be stale, on every linked computer and here.
    All,
    /// Every chat not known to be stale on the computer with this name (a link's name, or this
    /// computer's).
    Device(String),
    /// Every chat not known to be stale of one kind: "claude" or "codex".
    Kind(String),
}

impl Pick {
    pub fn label(&self) -> String {
        match self {
            Pick::Chat(to) => to.clone(),
            Pick::All => "all chats".to_string(),
            Pick::Device(device) => format!("chats on {device}"),
            Pick::Kind(kind) => format!("{kind} chats"),
        }
    }
}

/// The reserved session id of this computer's QA inbox (`send --self`, `inbox --self`). It is
/// no chat: no roster lists it, and its inbox is kept in the same folder as every chat inbox.
pub const SELF_SESSION: &str = "qa-self";

/// The kind of the QA inbox's peer; no chat has it.
pub const SELF_KIND: &str = "qa-self";

/// A notify-only message: its text, its id, and whether it may go to a stale chat.
pub struct Notice<'a> {
    pub text: &'a str,
    pub id: &'a str,
    pub even_if_stale: bool,
}
/// What `send_text_routed` sends, and by which rules.
pub struct RoutedSend<'a> {
    pub store: &'a Store,
    pub me: &'a Identity,
    pub from: &'a Caller,
    pub to: &'a str,
    pub text: &'a str,
    pub notify: bool,
    /// None: no stale check and no naming (reply, phone, gateway). Some(flag): `send`.
    pub stale: Option<bool>,
    pub sessions: Option<&'a [LocalSession]>,
    pub id: &'a str,
    /// The id of the delivered message a `reply` answers, once the command proved its context; the
    /// only way to the offline fallback. None for every other send.
    pub answering: Option<&'a str>,
}

pub fn send_text_routed(ask: RoutedSend<'_>) -> Result<SendOutcome, ChatError> {
    let RoutedSend {
        store,
        me,
        from,
        to,
        text,
        notify,
        stale,
        sessions,
        id,
        answering,
    } = ask;
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(to, &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        let resolved = trace_result(store, id, "recipient.lookup", || {
            resolve_target_routed(store, me, to, sessions, None)
        });
        let (peer, known, note) = match resolved {
            Ok(found) => found,
            // A `reply` command's answer (`answering`) to a Claude chat on this computer that is
            // not running keeps the message in that chat's inbox when its identity and the absence
            // of its process are proven (`offline_claude_reply_target`); anything else stays
            // refused as before.
            Err(error @ ChatError::NotFound(_)) if stale.is_none() && answering.is_some() => {
                return match answering
                    .and_then(|msg| offline_claude_reply_target(store, me, from, to, msg))
                {
                    Some(target) => send_offline_reply(store, me, from, &target, text, id),
                    None => Err(error),
                };
            }
            Err(error @ ChatError::NotFound(_)) if stale == Some(true) => {
                match unlisted_linked_chat(store, to) {
                    Some(peer) => (peer, None, None),
                    None => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        let now = envelope::now_ms();
        if stale == Some(false) && roster::is_stale_recipient(&peer, now) {
            // A chat whose process is alive but idle for hours (a server's terminal chat) is not a
            // dead one: say so, and name the flag that sends to it.
            let alive_note = if peer.liveness == "stale" {
                ""
            } else {
                " Its process is alive; it has only been idle that long."
            };
            let recent = peer
                .updated_ms
                .is_some_and(|at| roster::within_terminal_window(at, now));
            let why = if recent {
                "no running process is confirmed for it"
            } else {
                "more than 6 hours is stale"
            };
            return Err(ChatError::Stale(brand::branded(&format!(
                "{} is stale (liveness {}, last active {}; {why}).{alive_note} \
                 Nothing was sent. Run `@cli@ chat peers`, pick a live chat, or pass --even-if-stale \
                 to send anyway",
                peer.display,
                peer.liveness,
                roster::age_words(peer.updated_ms, now)
            ))));
        }
        let described = roster::describe(&peer, now);
        // The roster this send already read names the sender's harness: no second read.
        let from_chat = sessions.map(|s| FromChat::read(store, me, from, Some(s)));
        let mut outcome = send_to_peer(
            store,
            me,
            from,
            peer,
            known,
            Outgoing {
                text,
                notify,
                attachment: None,
                id,
            },
            Within {
                verdict: HUB_VERDICT_WAIT,
                from_chat: from_chat.as_ref(),
                even_if_stale: stale == Some(true),
            },
        )?;
        if stale.is_some() || note.is_some() {
            let mut named = format!("to {described}");
            if let Some(note) = note {
                named = format!("{named}; {note}");
            }
            outcome.detail = format!("{} [{named}]", outcome.detail);
        }
        Ok(outcome)
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}

/// Most directory entries (registry files, project folders and transcript lookups together) the
/// offline-reply proofs examine for one reply; one more refuses the reply.
pub const OFFLINE_SCAN_ENTRIES: usize = 16_384;

/// Longest the offline-reply proofs may run in all; a slow disk past it refuses the reply.
pub const OFFLINE_SCAN_WAIT: Duration = Duration::from_secs(3);

/// Largest Claude registry file the liveness proof reads; a bigger one proves nothing.
pub const OFFLINE_REGISTRY_MAX_BYTES: u64 = 1024 * 1024;

/// What one offline-reply proof may spend: a count of directory entries and an elapsed deadline.
pub struct ScanBudget {
    pub until: std::time::Instant,
    pub left: usize,
}

impl Default for ScanBudget {
    fn default() -> ScanBudget {
        ScanBudget::new()
    }
}

impl ScanBudget {
    pub fn new() -> ScanBudget {
        ScanBudget {
            until: std::time::Instant::now() + OFFLINE_SCAN_WAIT,
            left: OFFLINE_SCAN_ENTRIES,
        }
    }

    /// Account for one more entry; `false` once the cap is spent or the deadline has passed, and
    /// the proof is then unavailable.
    pub fn spend(&mut self) -> bool {
        if self.left == 0 || std::time::Instant::now() >= self.until {
            return false;
        }
        self.left -= 1;
        true
    }
}

/// How a folder named in the offline-reply proofs looks on disk: a plain folder, absent, or
/// anything else (a link, a file, an unreadable one), which proves nothing.
pub enum PlainDir {
    Plain,
    Absent,
    Unusable,
}

/// Most config folders (the account's, each profile's two and the hand-listed ones) the
/// offline-reply proofs read.
pub const OFFLINE_CONFIGS_MAX: usize = 64;

/// Most files one `--file` send carries (the receiver refuses more: `share_mesh::AGENT_FILES_MAX`).
pub const ATTACH_FILES_MAX: usize = 20;

/// Largest `--file` send in bytes (2 GiB; the receiver refuses more).
pub const ATTACH_BYTES_MAX: u64 = 2 * 1024 * 1024 * 1024;

/// Which chat a `--file` send goes to: the chat a name or id resolves to (`send`), or the exact
/// chat a reply answers (`reply`, from its stored route).
pub enum FileTarget<'a> {
    Named(&'a str),
    Reply { device: &'a str, session: &'a str },
}

/// What the caller's Send hand-off is asked to do: send `paths` to the paired device
/// `device_id`, tagged for the chat `chat` there with `reference`, and return once it arrived.
pub struct FileSendAsk<'a> {
    pub device_id: &'a str,
    pub chat: &'a str,
    pub reference: &'a str,
    pub paths: &'a [String],
}

/// Why the files did not go: `uncertain` when they may have arrived (the receipt is `unknown`).
pub struct FileSendFailure {
    pub uncertain: bool,
    pub message: String,
}

/// The most deliveries of one group send that run at once.
pub const GROUP_SENDS_AT_ONCE: usize = 16;

const _: () = assert!(GROUP_SENDS_AT_ONCE > 1 && GROUP_SENDS_AT_ONCE <= FANOUT_LIMIT);

/// How long a send waits at most for a chat here once the hub has the message, and the sender's
/// harness and stamp when the caller already read them for the whole send (`None` reads them
/// per send).
#[derive(Clone, Copy)]
pub struct Within<'a> {
    pub verdict: Duration,
    pub from_chat: Option<&'a FromChat>,
    pub even_if_stale: bool,
}

impl Within<'static> {
    pub fn standard() -> Self {
        Within {
            verdict: HUB_VERDICT_WAIT,
            from_chat: None,
            even_if_stale: false,
        }
    }
}
/// What `outgoing_envelope` puts into an envelope.
pub struct EnvelopeAsk<'a> {
    pub store: &'a Store,
    pub me: &'a Identity,
    pub from: &'a Caller,
    pub peer: &'a Peer,
    pub text: &'a str,
    pub attachment: Option<Attachment>,
    pub id: &'a str,
    pub from_chat: Option<&'a FromChat>,
}

/// The envelope of one send from `from` to `peer`, as every send builds it: the sender's name,
/// harness and device, the stamped user words of a proven chat (#191) and the verified mark. A
/// chat never sends to itself. `from_chat` is what the caller already read for the whole send
/// (`None` reads it).
pub fn outgoing_envelope(ask: EnvelopeAsk<'_>) -> Result<Envelope, ChatError> {
    let EnvelopeAsk {
        store,
        me,
        from,
        peer,
        text,
        attachment,
        id,
        from_chat,
    } = ask;
    if peer.local && peer.session == from.id {
        return Err(ChatError::Invalid(
            "that is this chat; pick another one".to_string(),
        ));
    }
    receipts::note_sender(store, &from.id);
    let read;
    let from_chat = match from_chat {
        Some(from_chat) => from_chat,
        None => {
            read = FromChat::read(store, me, from, None);
            &read
        }
    };
    let env = Envelope::new(
        Sender {
            device: me.alias.clone(),
            session: from.id.clone(),
            name: format!("{} on {}", from.name, me.alias),
            harness: from_chat.harness.clone(),
            device_id: local_device_id(store),
        },
        Target {
            device: peer.device.clone(),
            session: peer.session.clone(),
        },
        text,
    )?;
    let mut env = env;
    env.id = id.to_string();
    env.attachment = attachment;
    // The user's latest turns in the sending chat (`FromChat`), only for a chat proven from the
    // calling process (#191).
    let mut env = match &from_chat.stamp {
        Some(stamp) => env.stamped(stamp.clone()),
        None => env,
    };
    // Thread proof covers just this outgoing message. Never use it as a
    // process identity, to authorize a different operation or to stamp words.
    let proof = thread_proof::take(id, &from.id);
    if let Some(kind) = proof.as_ref() {
        env.from.harness.clone_from(kind);
    } else if env.from.harness.is_empty()
        && let Some(kind) = thread_proof::harness(&from.id)
    {
        env.from.harness = kind;
    }
    env.verified = from.detected || proof.is_some();
    env.mode = from_chat.mode.unwrap_or_default().to_string();
    Ok(env)
}

/// What one send carries: its text, its attachment if any, and its message id.
pub struct Outgoing<'a> {
    pub text: &'a str,
    /// No reply expected (`Envelope::notify`).
    pub notify: bool,
    pub attachment: Option<Attachment>,
    pub id: &'a str,
}

/// Envelopes older than this are refused (a replayed or very late post).
pub const ENVELOPE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

/// How long a post a CLI process took waits for the hub to receive it (`receive_posted`): the
/// longest receive there, a repeat's `REPEAT_WAIT` after its one-chat lookup (`LOOKUP_WAIT`),
/// which also covers a first delivery's longest push (an Antigravity turn, 50 s). The post runs
/// inside the sender's ssh command, which gives up at `links::REMOTE_TIMEOUT`, so it ends with
/// room for ssh to start and answer.
pub const HUB_RECEIVE_WAIT: Duration = REPEAT_WAIT.saturating_add(roster::LOOKUP_WAIT);

const _: () = assert!(HUB_RECEIVE_WAIT.as_millis() + 5_000 <= links::REMOTE_TIMEOUT.as_millis());

/// How long a repeat of an id waits in all, over both of its waits (`settled_delivery`), for the
/// first delivery of that id, still running, to finish. The repeat that matters most is
/// the sender's last chance: the CLI's ssh retry with the same id after the device link gave no
/// answer (C-D19), which runs inside `links::REMOTE_TIMEOUT`. The first delivery it waits for can
/// run as long as a direct wake of an idle chat (`deliver_claude::WAKE_WAIT_DIRECT`, 40 s), so
/// the wait must outlast that, with room for ssh to start and answer. At 25 s the retry gave up
/// on a first delivery that was still waking the chat and the sender was told `unknown` for a
/// message that arrived seconds later. The engine's own 30 s redial is not bound by this: it
/// ends `request_failed` at 30 s and the ssh retry then gets the definite answer.
pub const REPEAT_WAIT: Duration = Duration::from_secs(50);

const _: () = assert!(REPEAT_WAIT.as_millis() + 5_000 <= links::REMOTE_TIMEOUT.as_millis());

pub const REPEAT_POLL: Duration = Duration::from_millis(250);

pub mod antigravity;

pub mod asking;

pub mod call_adapters;

pub mod calls;

pub mod claude_inbound;

pub mod codex_health;

pub mod control;

pub mod deliver_claude;

pub mod deliver_codex;

pub mod hub;

pub mod install;

pub mod links;

pub mod plugin_install;

pub mod read;

pub mod receipts;

pub mod return_address;

pub mod roster;

pub mod said;

pub mod stopped;

pub mod store;

pub mod thread_proof;

pub mod whoami;

mod identity;

pub use identity::*;

mod routing;

pub use routing::*;

mod replies;

pub use replies::*;

#[cfg(test)]
mod restart_tests;

#[cfg(test)]
mod group_send_tests;

#[cfg(test)]
mod proof_tests;

#[cfg(test)]
mod from_chat_tests;
