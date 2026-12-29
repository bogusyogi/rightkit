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

pub mod antigravity;
pub mod asking;
pub mod brand;
pub mod call_adapters;
pub mod calls;
pub mod capability;
pub mod claude_inbound;
pub mod cli;
pub mod codex_health;
pub mod codex_hook;
pub mod confirm;
pub mod control;
pub mod cross_user;
pub mod deliver_claude;
pub mod deliver_codex;
pub mod deliver_hook;
pub mod envelope;
pub mod harness;
pub mod host;
pub mod hub;
pub mod install;
pub mod links;
pub mod mesh;
pub mod muse;
pub mod plugin_install;
pub mod read;
pub mod receipts;
pub mod return_address;
pub mod roster;
pub mod said;
pub mod sendlog;
pub mod serve;
mod stopped;
pub mod store;
mod tail;
mod thread_proof;
pub mod trace;
pub mod trace_view;
#[cfg(feature = "harness-vectors")]
#[doc(hidden)]
pub mod vectors;
pub mod whoami;

pub use rightkit_device_link_types::MemberRole;

/// `n` random bytes as lowercase hex (session ids, tokens, message ids). The system RNG; if it
/// fails, the standard library's per-process hasher keys mixed with the clock.
pub(crate) fn random_hex(n: usize) -> String {
    use ring::rand::SecureRandom;
    let mut bytes = vec![0u8; n];
    if ring::rand::SystemRandom::new().fill(&mut bytes).is_err() {
        use std::hash::{BuildHasher, Hasher};
        for chunk in bytes.chunks_mut(8) {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            let value = hasher.finish().to_le_bytes();
            chunk.copy_from_slice(&value[..chunk.len()]);
        }
    }
    rightkit_fs::digest::hex(&bytes)
}

/// Epoch seconds as RFC 3339; empty when out of range.
pub(crate) fn rfc3339(epoch: u64) -> String {
    i64::try_from(epoch)
        .ok()
        .and_then(|secs| rightkit_time::DateTime::from_unix(secs, 0))
        .map(|at| at.format_rfc3339())
        .unwrap_or_default()
}
pub use envelope::{Attachment, Envelope, EnvelopeError, Sender, Target};
pub use roster::{LocalSession, Peer, RosterEntry};
pub use store::Store;

use deliver_codex::DiscoveryError;
use serde::Serialize;
use serde_json::json;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    /// Not possible here (for example delivery into Claude on Windows).
    #[error("{0}")]
    Unsupported(String),
    #[error("{}", not_found_text(.0))]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    /// A name matches more than one chat. `candidates` is JSON rows: chat, id, machine,
    /// harness, liveness, lastActivityMs, lastActivity.
    #[error("{detail}")]
    Ambiguous {
        detail: String,
        candidates: Vec<serde_json::Value>,
    },
    /// The chat's last activity is older than 6 hours, or its liveness is stale.
    #[error("{0}")]
    Stale(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Delivery(String),
    /// The chat closed or its files are gone.
    #[error("{0}")]
    SessionGone(String),
    /// The chat turned the connection away.
    #[error("{0}")]
    AuthRejected(String),
}

/// What `ChatError::NotFound` says: the name, and the host's command that lists the chats.
fn not_found_text(name: &str) -> String {
    let named = if name.starts_with('"') {
        name.to_string()
    } else {
        format!("\"{name}\"")
    };
    brand::branded(&format!("no chat matches {named}; see `@cli@ chat peers`"))
}

impl From<std::io::Error> for ChatError {
    fn from(error: std::io::Error) -> Self {
        ChatError::Io(error.to_string())
    }
}

impl From<EnvelopeError> for ChatError {
    fn from(error: EnvelopeError) -> Self {
        ChatError::Invalid(error.to_string())
    }
}

/// How a delivery ended, in the words Claude's cross-session messaging uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiptState {
    /// The chat has the message.
    Delivered,
    /// The chat's own queue has it (it shows it at its next turn).
    Queued,
    /// Posted to the chat; receipt not confirmed.
    Sent,
    /// Stored in the chat's chat inbox, not shown yet.
    Held,
    /// The chat's side turned it away (for example too many messages).
    Refused,
    /// The chat can't be pushed to (other protocol, no Codex CLI, Windows).
    Unsupported,
    /// The outcome could not be established; it may or may not have arrived.
    Unknown,
}

impl ReceiptState {
    pub fn as_str(self) -> &'static str {
        match self {
            ReceiptState::Delivered => "delivered",
            ReceiptState::Queued => "queued",
            ReceiptState::Sent => "sent",
            ReceiptState::Held => "held",
            ReceiptState::Refused => "refused",
            ReceiptState::Unsupported => "unsupported",
            ReceiptState::Unknown => "unknown",
        }
    }

    pub fn parse(text: &str) -> Option<ReceiptState> {
        match text {
            "delivered" => Some(ReceiptState::Delivered),
            "queued" => Some(ReceiptState::Queued),
            "sent" => Some(ReceiptState::Sent),
            "held" => Some(ReceiptState::Held),
            "refused" => Some(ReceiptState::Refused),
            "unsupported" => Some(ReceiptState::Unsupported),
            "unknown" => Some(ReceiptState::Unknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Receipt {
    pub msg_id: String,
    /// The receiving chat.
    pub session: String,
    pub state: ReceiptState,
    pub detail: String,
}

impl Receipt {
    fn with(state: ReceiptState, detail: impl Into<String>) -> Receipt {
        Receipt {
            msg_id: String::new(),
            session: String::new(),
            state,
            detail: detail.into(),
        }
    }

    pub fn delivered(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Delivered, detail)
    }

    pub fn held(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Held, detail)
    }

    pub fn refused(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Refused, detail)
    }

    pub fn queued(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Queued, detail)
    }

    pub fn sent(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Sent, detail)
    }

    pub fn unknown(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Unknown, detail)
    }

    /// The chat can't be pushed to (other protocol, no Codex CLI, Windows). The
    /// delivery path then stores the message in Chat inbox and reports `Held`.
    pub fn unsupported(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Unsupported, detail)
    }
}

/// This computer as Chat knows it: the name chats are shown under.
#[derive(Debug, Clone)]
pub struct Identity {
    pub alias: String,
}

fn default_alias() -> String {
    let host = sysinfo::System::host_name().unwrap_or_else(|_| "Computer".to_string());
    clean_alias(host.trim_end_matches(".local"))
}

/// A computer name safe to use in `<device>:<session>` ids: no `:`.
pub fn clean_alias(alias: &str) -> String {
    let cleaned: String = alias
        .chars()
        .map(|c| if c == ':' || c.is_control() { '-' } else { c })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        "Computer".to_string()
    } else {
        cleaned
    }
}

/// This computer's name: what the running hub recorded, else the host name.
pub fn local_identity(store: &Store) -> Result<Identity, ChatError> {
    let alias = store
        .relay_status()
        .map(|s| s.alias)
        .filter(|a| !a.is_empty())
        .map(|a| clean_alias(&a))
        .unwrap_or_else(default_alias);
    Ok(Identity { alias })
}

/// The saved id of this install; `None` when the file holds something else.
fn read_device_id(store: &Store) -> std::io::Result<Option<String>> {
    let text = std::fs::read_to_string(store.root().join("device-id"))?;
    let id = text.trim();
    Ok((id.len() == 36).then(|| id.to_string()))
}

/// The id [`local_device_id`] saved, read only: `None` while there is none.
pub fn saved_device_id(store: &Store) -> Option<String> {
    read_device_id(store).ok().flatten()
}

/// A stable id for this install: `<chat>/device-id`, created on first use. It names this
/// computer to its peers (in chat listings and in every envelope it sends). Empty while the file
/// cannot be read.
pub fn local_device_id(store: &Store) -> String {
    match read_device_id(store) {
        Ok(Some(id)) => return id,
        Ok(None) => {}
        // Missing, or not UTF-8 (invalid content): a new one is made below.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::InvalidData | std::io::ErrorKind::NotFound
            ) => {}
        // Unreadable: no id for now, never a new one in its place.
        Err(_) => return String::new(),
    }
    let id = rightkit_logs::identity::random_uuid();
    let _ = rightkit_fs::private_cached::ensure_dir(store.root());
    // The id names this computer to its peers, so a torn or lost file would change it.
    let _ = rightkit_fs::atomic_write(
        &store.root().join("device-id"),
        format!("{id}\n").as_bytes(),
    );
    id
}

/// Where this computer's chat signing key lives: `<chat>/chat-key.json`, owner-only.
const CHAT_KEY_FILE: &str = "chat-key.json";

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatKeyFile {
    /// The Ed25519 seed, 32 bytes as hex.
    #[serde(default)]
    seed: String,
}

/// This computer's chat signing key (Ed25519), created on first use. It signs every envelope
/// posted to a link (`seal`); its public half is in this computer's chat listing (`chatKey`),
/// which linked computers pin. A key file that exists but cannot be read is never replaced
/// (a new key would make every link refuse this computer as another one): `None`, and
/// envelopes go unsigned, which their receivers show as unverified.
fn chat_key(store: &Store) -> Option<ring::signature::Ed25519KeyPair> {
    use ring::rand::SecureRandom;
    let existing: Option<ChatKeyFile> = store.read_state(CHAT_KEY_FILE);
    let seed_hex = match existing {
        Some(file) if !file.seed.is_empty() => file.seed,
        _ if store.root().join(CHAT_KEY_FILE).exists() => return None,
        _ => {
            let mut seed = [0u8; 32];
            ring::rand::SystemRandom::new().fill(&mut seed).ok()?;
            let fresh = rightkit_fs::digest::hex(&seed);
            let mut kept = String::new();
            // Under the file's lock: two first uses agree on one key.
            store
                .update_state(CHAT_KEY_FILE, |file: &mut ChatKeyFile| {
                    if file.seed.is_empty() {
                        file.seed = fresh;
                    }
                    kept = file.seed.clone();
                })
                .ok()?;
            kept
        }
    };
    let seed = rightkit_fs::digest::unhex(&seed_hex).filter(|s| s.len() == 32)?;
    ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).ok()
}

/// This computer's chat public key as hex, for its chat listing. `None` when there is no
/// usable key (see `chat_key`).
pub fn chat_public_key(store: &Store) -> Option<String> {
    use ring::signature::KeyPair;
    chat_key(store).map(|key| rightkit_fs::digest::hex(key.public_key().as_ref()))
}

/// `env` signed for posting over `link`: the signature covers the envelope and the receiving
/// computer's device id as `link` pinned it (`Envelope::signing_input`). Without a usable key
/// the envelope goes unsigned.
pub(crate) fn seal(store: &Store, link: &links::Link, mut env: Envelope) -> Envelope {
    env.sig.clear();
    env.mode_sig.clear();
    if let Some(key) = chat_key(store) {
        let receiver = link.device_id.as_deref().unwrap_or("");
        env.sig = rightkit_fs::digest::hex(key.sign(&env.signing_input(receiver)).as_ref());
        if !env.mode.is_empty() {
            env.mode_sig =
                rightkit_fs::digest::hex(key.sign(&env.mode_signing_input(receiver)).as_ref());
        }
    }
    env
}

/// Whether `env` carries a signature by the chat key `link` pinned, made for this computer.
/// False for a link with no pinned key, an unsigned envelope or any signature that fails.
fn signed_by(store: &Store, link: &links::Link, env: &Envelope) -> bool {
    key_verifies(link, &env.signing_input(&local_device_id(store)), &env.sig)
}

fn key_verifies(link: &links::Link, input: &[u8], sig: &str) -> bool {
    use ring::signature::{ED25519, UnparsedPublicKey};
    let Some(key) = link
        .chat_key
        .as_deref()
        .and_then(rightkit_fs::digest::unhex)
    else {
        return false;
    };
    let Some(sig) = rightkit_fs::digest::unhex(sig) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, key)
        .verify(input, &sig)
        .is_ok()
}

/// The registry device id of the device link that is the twin of the ssh link whose pinned chat
/// key signed `env`: the signature proves the ssh link, and that link's own pinned device id
/// (not the id the sender wrote in the envelope) names the twin. `None` when no saved ssh link's
/// key verifies, or its computer has no device-link twin.
fn signed_twin_device_id(store: &Store, env: &Envelope) -> Option<String> {
    store.links().into_iter().find_map(|ssh| {
        if mesh::mesh_id(&ssh).is_some() || !signed_by(store, &ssh, env) {
            return None;
        }
        let pinned = ssh.device_id.as_deref()?;
        let twin = links::find_by_device_id(store, pinned)?;
        mesh::mesh_id(&twin).map(str::to_string)
    })
}

/// Every chat that can be messaged: this computer's and the linked ones'
/// (asked over ssh, in parallel).
pub fn all_peers(store: &Store, me: &Identity) -> Vec<Peer> {
    all_peers_within(store, me, None)
}

/// [`all_peers`] with finding the links and every link's poll within one `wait`
/// (`links::list_all_within`, C-D4).
pub fn all_peers_within(store: &Store, me: &Identity, wait: Option<Duration>) -> Vec<Peer> {
    roster::merge_with(
        &roster::local_sessions(store),
        &me.alias,
        &links::list_all_within(store, wait),
        &links::live_sessions_elsewhere(store),
    )
}

/// [`all_peers`] for the `peers` listing: every link's poll gets `wait` once the links are known
/// (`links::list_all_listing`, C-D4). A send resolving a bare local title holds to one budget
/// instead (`links::list_all_within`).
pub fn listed_peers(store: &Store, me: &Identity, wait: Duration) -> Vec<Peer> {
    roster::merge_with(
        &roster::local_sessions(store),
        &me.alias,
        &links::list_all_listing(store, wait),
        &links::live_sessions_elsewhere(store),
    )
}

/// [`all_peers`] from this computer's chats as the caller already has them (the hub's snapshot,
/// `serve`): no sweep of the chat folders.
pub fn all_peers_from(store: &Store, me: &Identity, sessions: &[LocalSession]) -> Vec<Peer> {
    roster::merge_with(
        sessions,
        &me.alias,
        &links::list_all_within(store, None),
        &links::live_sessions_elsewhere(store),
    )
}

/// This computer's chats only (what a linked computer asks for). A Claude Desktop chat whose
/// process runs on another computer, and that a linked computer last listed live, is not listed
/// here: this computer's row for it is stale, and listing it twice would show the chat on two
/// computers.
pub fn local_peers(store: &Store, me: &Identity) -> Vec<Peer> {
    local_peers_from(store, me, &roster::local_sessions(store))
}

/// [`local_peers`] from a roster sweep the caller already made, so one request sweeps the chat
/// folders once (issue #560: a linked computer's `chat.peers` swept them twice, ~290 MB of reads
/// per request on the Dell).
pub fn local_peers_from(
    store: &Store,
    me: &Identity,
    sessions: &[roster::LocalSession],
) -> Vec<Peer> {
    roster::merge_with(
        sessions,
        &me.alias,
        &[],
        &links::live_sessions_elsewhere(store),
    )
}

/// The refusal every entry point gives while Chat is off here.
fn chat_off(store: &Store, msg_id: &str, session: &str) -> Option<Receipt> {
    if store.chat_enabled() {
        return None;
    }
    let device = local_identity(store)
        .map(|me| me.alias)
        .unwrap_or_else(|_| default_alias());
    Some(Receipt {
        msg_id: msg_id.to_string(),
        session: session.to_string(),
        ..Receipt::refused(format!("Chat is off on {device}"))
    })
}

/// `chat_off` for the hub (`hub::handle_control`, `hub::on_local_reply`).
pub(crate) fn chat_off_detail(store: &Store) -> Option<String> {
    chat_off(store, "", "").map(|r| r.detail)
}

/// Put `env` into a chat on this computer from this process: Claude and Codex
/// chats are pushed directly (`deliver_claude::deliver_via`,
/// `deliver_codex::deliver`); anything not delivered keeps the message in the
/// chat's inbox for `<cli> chat inbox`, and says `Held` only once that write
/// succeeded. `reply_socket` (the sending Claude chat's own messaging socket)
/// is where a Claude target replies; without one the hub's reply listener is
/// used, and the route back is saved for it. A message this chat already has (the same id) is
/// not delivered again: the receipt is the one it got the first time (`deliver_once`).
pub fn deliver_local_via(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Receipt {
    deliver_local_via_proven(store, session, env, reply_socket, None)
}

/// `deliver_local_via` for a message a local sender proved itself for: `proof` is the process
/// that sender's command proved its Claude chat runs in (`local_sender_proof`). It is kept with the
/// message's route once the delivery has been kept, by this process, at completion (`proven`).
fn deliver_local_via_proven(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    proof: Option<&store::SenderProcess>,
) -> Receipt {
    deliver_once(store, &session.id, env, || {
        proven(
            store,
            session,
            env,
            proof,
            deliver_local_push(store, session, env, reply_socket),
        )
    })
}

/// The receipt for a message the chat's delivery record already has (`Store::begin_delivery`):
/// the one it got then, a delivery still running, or a reused id.
fn repeat_receipt(env: &Envelope, session: &str, seen: store::Delivery) -> Receipt {
    let receipt = |state: ReceiptState, detail: String| Receipt {
        msg_id: env.id.clone(),
        session: session.to_string(),
        state,
        detail,
    };
    let which = |_msg_id: &str| "This message".to_string();
    match seen {
        store::Delivery::Done {
            msg_id,
            state,
            detail,
        } => {
            let state = ReceiptState::parse(&state).unwrap_or(ReceiptState::Unknown);
            let said = if state == ReceiptState::Unknown {
                MAYBE_REPEAT
            } else {
                DONE_REPEAT
            };
            let detail = format!("{} {said}. {detail}", which(&msg_id));
            receipt(state, detail.trim().to_string())
        }
        // Not yet in the chat or its inbox, so not `sent`: the caller checks `inbox`/`status`.
        store::Delivery::InProgress { msg_id } => receipt(
            ReceiptState::Unknown,
            brand::branded(&format!(
                "{} {IN_PROGRESS_REPEAT} (or its delivery stopped midway); it \
                 is not delivered twice. When it finishes, the receipt arrives as an update: \
                 `@cli@ chat receipt {}` shows it; do not resend.",
                which(&msg_id),
                env.id
            )),
        ),
        store::Delivery::Conflict | store::Delivery::New => receipt(
            ReceiptState::Refused,
            "message id reused with different content".to_string(),
        ),
    }
}

/// What `repeat_receipt` says of a message another delivery holds in progress.
const IN_PROGRESS_REPEAT: &str = "is still being delivered to this chat";
/// What `repeat_receipt` says of a message another delivery already finished.
const DONE_REPEAT: &str = "already reached this chat and was not delivered again";
/// `DONE_REPEAT` for a delivery that finished as `unknown`.
const MAYBE_REPEAT: &str = "may have reached this chat and is not pushed again";

/// Whether `receipt` is `repeat_receipt`'s answer: the message's delivery record was claimed by
/// another delivery of the same id first (`deliver_once`), so this attempt pushed nothing. Only
/// `repeat_receipt` writes these texts. An older hub writes `DONE_REPEAT` for an `unknown`
/// record too, so its answer to `deliver` is read the same way.
fn lost_the_claim(receipt: &Receipt) -> bool {
    (receipt.state == ReceiptState::Unknown && receipt.detail.contains(IN_PROGRESS_REPEAT))
        || receipt.detail.contains(DONE_REPEAT)
        || receipt.detail.contains(MAYBE_REPEAT)
}

type HoldKey = (String, String);

/// Holds on one message for one chat in this process, by chat and message id: receives running
/// (`receiving_turn`), hub deliveries running (`delivering`) and deliveries this hub posted to
/// itself that its worker has not adopted yet (`pending`, `PendingHold`, counted in `count` too).
#[derive(Default)]
struct Holders {
    count: std::collections::HashMap<HoldKey, usize>,
    /// By the token the request carries (`HANDED_HOLD`): the key and when the hold lapses.
    pending: std::collections::HashMap<String, (HoldKey, std::time::Instant)>,
}

impl Holders {
    fn add(&mut self, key: &HoldKey) {
        *self.count.entry(key.clone()).or_insert(0) += 1;
    }

    fn hold(&mut self, key: HoldKey) -> ReceivingTurn {
        self.add(&key);
        ReceivingTurn { key }
    }

    fn let_go(&mut self, key: &HoldKey) {
        if let Some(count) = self.count.get_mut(key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.count.remove(key);
            }
        }
    }

    /// Drop the pending holds no worker adopted in time (`PENDING_TTL`); true when any lapsed.
    fn lapse(&mut self, now: std::time::Instant) -> bool {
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

static RECEIVING: std::sync::LazyLock<(std::sync::Mutex<Holders>, std::sync::Condvar)> =
    std::sync::LazyLock::new(Default::default);

fn holders() -> std::sync::MutexGuard<'static, Holders> {
    RECEIVING
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A hold on a message for one chat; the next receive of it may go once every hold drops.
pub(super) struct ReceivingTurn {
    key: HoldKey,
}

impl Drop for ReceivingTurn {
    fn drop(&mut self) {
        holders().let_go(&self.key);
        RECEIVING.1.notify_all();
    }
}

/// The request arg naming the hold a delivery this hub posted to itself took (`PendingHold`).
const HANDED_HOLD: &str = "hold";

/// A pending hold lapses this long after it was taken: the control reader claims no request older
/// than this (`control::REQUEST_TTL_MS`). A worker that starts later takes a hold of its own.
const PENDING_TTL: Duration = Duration::from_millis(control::REQUEST_TTL_MS);

/// A hold this hub takes on a message before it posts its `deliver` to itself, so the message is
/// held from before the request can be claimed until the worker that claims it adopts the hold
/// (`delivering`). Dropped, it lets go unless a worker adopted it; `hand_off` leaves it for the
/// worker. One no worker adopts lapses at `PENDING_TTL`.
struct PendingHold {
    token: String,
    handed: bool,
}

impl PendingHold {
    fn take(session: &str, msg_id: &str) -> Self {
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
    fn hand_off(mut self) {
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

/// Wait, until `until`, for every other receive of `env` to chat `session` in this process, and
/// every hub delivery of it (`delivering`), to end, then take the turn. Two transports carry the
/// same id (pulse#852: a device-link attempt and the sender's ssh retry, which the hub receives
/// too, `receive_posted`); taking turns makes the second look at the journal and the chat's
/// delivery record only after the first, and the delivery it handed the hub, are done with them,
/// so it is a repeat and gets the first's receipt. A first attempt answers at its verdict while
/// the hub's `deliver` may still wait behind another message to the chat (`session_lock`); that
/// delivery holds the message from before its request could be claimed (`PendingHold`), so the
/// second waits for it. `None` when the wait ran out: the caller goes on, and the delivery record
/// still keeps the chat to one delivery.
fn receiving_turn(
    session: &str,
    env: &Envelope,
    until: std::time::Instant,
) -> Option<ReceivingTurn> {
    let key = (session.to_string(), env.id.clone());
    let mut running = holders();
    let mut queued = false;
    loop {
        let now = std::time::Instant::now();
        if running.lapse(now) {
            RECEIVING.1.notify_all();
        }
        if !running.count.contains_key(&key) {
            return Some(running.hold(key));
        }
        if !queued {
            queued = true;
            qa_mark("turn_queued");
        }
        let left = until.saturating_duration_since(now);
        if left.is_zero() {
            return None;
        }
        let lapses = running
            .pending
            .values()
            .filter(|(held, _)| *held == key)
            .map(|(_, at)| at.saturating_duration_since(now))
            .min()
            .unwrap_or(left);
        running = RECEIVING
            .1
            .wait_timeout(running, left.min(lapses))
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
}

/// The hub's `deliver` request holds its message for its chat, without waiting, until
/// `hub::handle_control` has done all its work, keeping the message in the chat's inbox
/// included, so a receive of the same id waits for it (`receiving_turn`). A request this hub
/// posted to itself adopts the hold taken before it was published (`PendingHold`); any other
/// (a CLI process's) takes one here. `None` for a request without a chat or a readable envelope.
pub(super) fn delivering(request: &control::Request) -> Option<ReceivingTurn> {
    let session = request.args["session"].as_str()?;
    let envelope = request.args["envelope"].as_str()?;
    let key = (
        session.to_string(),
        links::decode_envelope_local(envelope).ok()?.id,
    );
    let mut holders = holders();
    if let Some(token) = request.args[HANDED_HOLD].as_str()
        && holders
            .pending
            .get(token)
            .is_some_and(|(held, _)| *held == key)
    {
        holders.pending.remove(token);
        return Some(ReceivingTurn { key });
    }
    Some(holders.hold(key))
}

/// Deliver `env` to the chat `session` at most once. The chat's delivery record is checked and
/// the message marked in progress under one lock (`Store::begin_delivery`); a repeat gets the
/// first delivery's receipt (`repeat_receipt`) and `push` does not run. `push` returns its
/// receipt and whether the message was kept (reached the chat or its inbox): a kept one is
/// recorded with that receipt, anything else is forgotten so a resend tries again. When the
/// record cannot be taken (its lock timed out or it could not be written) nothing is pushed:
/// an untracked push is what let a retried id reach the chat again. The message goes to
/// the chat's inbox instead, so it is never dropped, and the sender gets `held`.
fn deliver_once(
    store: &Store,
    session: &str,
    env: &Envelope,
    push: impl FnOnce() -> (Receipt, bool),
) -> Receipt {
    qa_pause("before_claim");
    // A delivery that died midway keeps its message before `begin_delivery` would close the
    // entry as `unknown`; the entry is then answered as a repeat below.
    if store.delivery_abandoned(session, env) && !keep_abandoned(store, session, env) {
        return Receipt {
            msg_id: env.id.clone(),
            session: session.to_string(),
            ..Receipt::unknown("Its delivery stopped midway and no copy could be kept.")
        };
    }
    match store.begin_delivery(session, env) {
        Ok(store::Delivery::New) => qa_pause("after_claim"),
        Ok(seen) => return repeat_receipt(env, session, seen),
        // Never dropped: the message is kept in the chat's inbox and the sender is told `held`
        // (`unknown` would have it sent again, and pushed besides). `unknown` only when the
        // inbox could not take it either.
        Err(_) => {
            return match store.append_inbox(session, env) {
                Ok(_) => {
                    // Recorded as held, so a resend of this id is answered from the record.
                    store.record_inbox_delivery(session, env);
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.to_string(),
                        ..Receipt::held(brand::branded(
                            "@product@ could not record the message for this chat; it is kept in the chat inbox.",
                        ))
                    }
                }
                Err(e) => Receipt::unknown(brand::branded(&format!(
                    "@product@ could not record or store the message for this chat ({e}); send it again."
                ))),
            };
        }
    }
    let (receipt, kept) = push();
    if kept {
        let state = receipt.state.as_str();
        let _ = store.finish_delivery(session, &env.id, state, &receipt.detail);
    } else {
        store.forget_delivery(session, &env.id);
    }
    receipt
}

/// Test builds only (`test-overrides`): `RIGHTKIT_CHAT_PAUSE` lists `point=gate` entries, joined
/// like a search path (`std::env::join_paths`). The first arrival at `point` in this process
/// writes `<gate>.arrived.<pid>` and waits until `<gate>.release` exists, at most ten minutes,
/// so a test can stop two attempts at the journal or the delivery claim in a chosen order
/// (pulse#852). Later arrivals pass. Not compiled into a release build.
#[cfg(feature = "test-overrides")]
fn qa_pause(point: &str) {
    let Some(gate) = qa_arrive(point) else {
        return;
    };
    let release = std::path::PathBuf::from(format!("{gate}.release"));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(600);
    while !release.exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Test builds only (`test-overrides`): the first arrival at `point` in this process, when
/// `RIGHTKIT_CHAT_PAUSE` names it, writes `<gate>.arrived.<pid>` and returns the gate.
#[cfg(feature = "test-overrides")]
fn qa_arrive(point: &str) -> Option<String> {
    static ARRIVED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    let list = std::env::var_os("RIGHTKIT_CHAT_PAUSE")?;
    let gate = std::env::split_paths(&list).find_map(|entry| {
        let entry = entry.to_string_lossy().into_owned();
        let (name, gate) = entry.split_once('=')?;
        (name == point).then(|| gate.to_string())
    })?;
    let first = ARRIVED
        .lock()
        .map(|mut arrived| arrived.insert(point.to_string()))
        .unwrap_or(false);
    if !first {
        return None;
    }
    std::fs::write(format!("{gate}.arrived.{}", std::process::id()), point).ok()?;
    Some(gate)
}

/// Test builds only (`test-overrides`): marks the first arrival at `point` like `qa_pause` and
/// never waits, so it may run under a lock. `turn_queued` marks an attempt that found another
/// attempt at the same id holding the receiving turn: the proof a retry overlapped the first.
#[cfg(feature = "test-overrides")]
fn qa_mark(point: &str) {
    let _ = qa_arrive(point);
}

#[cfg(not(feature = "test-overrides"))]
fn qa_pause(_point: &str) {}

#[cfg(not(feature = "test-overrides"))]
fn qa_mark(_point: &str) {}

/// The entry of a delivery that died midway (`Store::delivery_abandoned`) is closed only once
/// the message is kept: `queued` when a hook inbox of the chat already holds it
/// (`codex_hook::holds`, no second copy), else `held` after the inbox copy is written. False,
/// with the entry left open, when the inbox could not take it.
fn keep_abandoned(store: &Store, session: &str, env: &Envelope) -> bool {
    if codex_hook::holds(store.root(), session, &env.id) {
        let state = ReceiptState::Queued.as_str();
        let _ = store.finish_delivery(session, &env.id, state, &hook_holds_it());
        return true;
    }
    // The record lock is not held here: the order is inbox lock, then record lock. An append
    // that wrote nothing because another delivery closed the entry meanwhile leaves that entry
    // as it is.
    if store.append_inbox(session, env).is_err()
        || !store.read_inbox(session).iter().any(|e| e.env.id == env.id)
    {
        return false;
    }
    let _ = store.finish_delivery(
        session,
        &env.id,
        ReceiptState::Held.as_str(),
        &brand::branded(
            "Its delivery stopped midway and may have reached the chat; a copy is in the chat inbox.",
        ),
    );
    true
}

/// The detail of a message recorded `queued` because a hook inbox holds it.
fn hook_holds_it() -> String {
    brand::branded(
        "Its delivery stopped midway; the chat's @product@ hook holds it and hands it over.",
    )
}

/// A control request for a delivery that the hub never answered and that has expired (the hub
/// stopped while it waited): its message is kept in the chat's inbox, once, so a sender told
/// the hub had it does not lose it (`keep_abandoned` when its delivery had begun). False when
/// the message could not be kept, so the caller keeps its request.
pub(crate) fn keep_unanswered(store: &Store, session: &str, env: &Envelope) -> bool {
    if store.delivery_abandoned(session, env) {
        return keep_abandoned(store, session, env);
    }
    let in_inbox = || store.read_inbox(session).iter().any(|e| e.env.id == env.id);
    let hooked = codex_hook::holds(store.root(), session, &env.id);
    let receipt = |state: ReceiptState, detail: String| Receipt {
        msg_id: env.id.clone(),
        session: session.to_string(),
        state,
        detail,
    };
    let _ = deliver_once(store, session, env, || {
        if hooked {
            return (receipt(ReceiptState::Queued, hook_holds_it()), true);
        }
        match store.append_inbox(session, env) {
            Ok(_) => (
                receipt(
                    ReceiptState::Held,
                    brand::branded(
                        "@product@ stopped before delivering it; kept in the chat inbox.",
                    ),
                ),
                true,
            ),
            Err(e) => (
                Receipt::unknown(format!("could not store the message: {e}")),
                false,
            ),
        }
    });
    !matches!(store.peek_delivery(session, env), store::Delivery::New) || in_inbox()
}

/// `deliver_local_via` without the delivery record: the push itself, and whether the message
/// was kept (it reached the chat, or its inbox).
fn deliver_local_push(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> (Receipt, bool) {
    let receipt = |state: ReceiptState, detail: String| Receipt {
        msg_id: env.id.clone(),
        session: session.id.clone(),
        state,
        detail,
    };
    if session.kind == return_address::KIND {
        return return_address::push(store, env);
    }
    // Every push names `<cli> chat reply <id>` in its header (Claude and Codex alike, over
    // any route), so the route for that id is stored before the text can reach the chat. If
    // it cannot be stored, nothing is delivered and the receipt says why.
    if let Err(why) = save_reply_route_for(store, session, env) {
        sendlog::event(
            rightkit_logs::Level::Warn,
            "chat.route.refused",
            json!({ "harness": session.kind }),
        );
        return (receipt(ReceiptState::Refused, why), false);
    }
    sendlog::event(
        rightkit_logs::Level::Info,
        "chat.route.saved",
        json!({ "harness": session.kind }),
    );
    let pushed = match session.kind.as_str() {
        "claude" => deliver_claude::deliver_via(session, env, reply_socket),
        "codex" => deliver_codex::deliver(store, session, env),
        antigravity::KIND => antigravity::deliver(session, env),
        // Muse reads its messages through the host app plugin's hook (core/src/chat/deliver_hook.rs).
        // Any harness that registers through the plugin's hook is reached the same way.
        kind if codex_hook::valid_hook_harness(kind) => deliver_hook::deliver(session, env),
        // ChatGPT has no socket to push into: it reads its inbox through the gateway's
        // `chat_inbox` (core/src/remote/gptchat.rs).
        "chatgpt" => Err(ChatError::Unsupported(
            "ChatGPT reads this with its chat_inbox tool, whenever it chooses to".to_string(),
        )),
        other => Err(ChatError::Unsupported(format!(
            "can't push into a {other} chat; it reads its chat inbox"
        ))),
    };
    let (state, detail) = match pushed {
        Ok(r) if reached_chat(r.state) => {
            return (
                Receipt {
                    msg_id: env.id.clone(),
                    session: session.id.clone(),
                    ..r
                },
                true,
            );
        }
        Ok(r) => (r.state, r.detail),
        // A message the chat can never take (too long to send) is refused, not kept.
        Err(ChatError::Invalid(why)) => return (receipt(ReceiptState::Refused, why), false),
        Err(e) => (ReceiptState::Held, e.to_string()),
    };
    // A message the push already left in the chat's hook inbox of the host app (a failed idle wake
    // does, `deliver_claude::wake_idle_desktop`) has its one copy there: the hook hands it over at the
    // chat's next prompt. A second copy in the chat inbox would be read again by `<cli> chat
    // inbox` and answered with a second `released` receipt, so none is written. A hook that
    // claimed it between the wake's enqueue and this check holds it already (`claimed_claude`),
    // so that case needs no chat-inbox copy either.
    let hook_claimed = session.kind == "claude"
        && codex_hook::claimed_claude(&session.id, deliver_claude::shim::env_id(env));
    let hook_waiting = session.kind == "claude"
        && !hook_claimed
        && codex_hook::pending_claude(&session.id, deliver_claude::shim::env_id(env));
    let stored = if hook_claimed || hook_waiting {
        Ok(0)
    } else {
        store.append_inbox(&session.id, env)
    };
    match stored {
        Ok(_) => {
            let state = match state {
                ReceiptState::Refused | ReceiptState::Unknown => state,
                _ if hook_claimed => ReceiptState::Queued,
                _ => ReceiptState::Held,
            };
            // One true sentence per case: the wake's own text says "kept in the chat inbox",
            // which is false once the message is in the hook inbox, so it is not repeated.
            let detail = if hook_claimed {
                brand::branded(
                    "The idle wake did not report delivery, but the chat's @product@ hook has claimed the message and hands it over to the chat. Its one copy is with the hook; none is kept in the chat inbox.",
                )
            } else if hook_waiting {
                brand::branded(
                    "The idle wake did not deliver the message. Its one copy waits in the chat's @product@ hook inbox, which hands it over at the chat's next prompt, tool call or end of turn; none is kept in the chat inbox.",
                )
            } else {
                format!("{detail} (kept in the chat inbox)")
            };
            (receipt(state, detail), true)
        }
        Err(e) => not_stored(
            receipt(
                ReceiptState::Unknown,
                format!("could not store the message: {e} ({detail})"),
            ),
            state,
        ),
    }
}

/// A push that left the message out of the chat's inbox too. Not recorded, so a resend delivers
/// it; but after a push whose outcome is unknown the chat may have it, so the record is kept and
/// the same id is never pushed again.
fn not_stored(receipt: Receipt, pushed: ReceiptState) -> (Receipt, bool) {
    (receipt, pushed == ReceiptState::Unknown)
}

/// Store the route a `<cli> chat reply <env.id>` from `session` follows, under the id the
/// header text prints. The id must survive the header's cleaning unchanged (letters, digits
/// and `-`, at most 64), and an id already routed to a different sender or chat is never
/// re-pointed: the route only lets the receiver of a message answer its sender.
fn save_reply_route_for(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
) -> Result<(), String> {
    let clean = !env.id.is_empty()
        && env.id.len() <= 64
        && env
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !clean {
        return Err(
            "the message id can't be used in a reply command, so no reply route was stored \
             and the message was not delivered"
                .to_string(),
        );
    }
    // The route names the sender's computer as this computer's link does, when the message's
    // link can be determined (the sender's own name for itself can differ, #428/#366).
    let link = sender_link(store, env);
    let from_device = link
        .as_ref()
        .map(|link| link.device.clone())
        .unwrap_or_else(|| env.from.device.clone());
    // The registry device id `chat::confirm` reads the sender's role by: the device the mesh
    // stamped, else the device link that is the twin of the ssh link whose pinned chat key signed
    // the envelope (never the sender's own claimed device id). A sender on this computer is the
    // owner's own. Anything else (an ssh link with no device-link twin) is `None`: unknown, never
    // "not required".
    let mesh_device_id = if !env.mesh.is_empty() {
        Some(env.mesh.clone())
    } else if let Some(id) = signed_twin_device_id(store, env) {
        Some(id)
    } else if link.is_none() && claims_this_computer(store, env) {
        Some(confirm::LOCAL_SENDER.to_string())
    } else {
        None
    };
    if let Some(old) = store.reply_route(&env.id)
        && (old.from_device != from_device
            || old.from_session != env.from.session
            || old.to_session != session.id)
    {
        return Err(
            "the message id is already routed to another chat, so no reply route was stored \
             and the message was not delivered"
                .to_string(),
        );
    }
    // No sender process is stored here: the route is saved before the message is pushed, and a
    // process proof is granted only once the delivery was kept (`bind_sender_proof`, from
    // `proven`). A route saved again keeps the process already bound to it.
    store
        .save_reply_route_from(
            &store::ReplyRoute {
                msg_id: env.id.clone(),
                from_device,
                from_session: env.from.session.clone(),
                to_session: session.id.clone(),
                to_name: session.name.clone(),
                created_ms: envelope::now_ms(),
                mesh_device_id,
                payload_hash: store::payload_hash(env),
                to_pid: session.pid,
                to_start: registry_start(&session.raw),
                to_cwd: Some(session.cwd.clone()).filter(|c| !c.is_empty()),
                notify: env.notify,
            },
            None,
        )
        .map_err(|e| {
            format!("could not store the reply route ({e}), so the message was not delivered")
        })
}

/// The route a `<cli> chat reply <id>` follows. A notify-only message has one (its receipts and
/// `said` use it) but takes no reply, so it is refused here, before anything is sent.
pub(crate) fn answerable_route(store: &Store, id: &str) -> Result<store::ReplyRoute, String> {
    let route = store
        .reply_route(id)
        .ok_or("no route for that message id (routes are kept 30 days)")?;
    if route.notify {
        return Err(
            "that message was sent notify-only: its sender expects no reply, so nothing was sent"
                .to_string(),
        );
    }
    Ok(route)
}

/// Whether a reply that names no route of its own, from chat `to_session` back to chat
/// `from_session`, could only be an answer to notify-only messages: every one that chat sent here
/// since `since_ms` was one.
pub(crate) fn only_notices(
    store: &Store,
    to_session: &str,
    from_session: &str,
    since_ms: u64,
) -> bool {
    let mut routes = store
        .reply_routes_since(since_ms)
        .into_iter()
        .filter(|r| r.to_session == to_session && r.from_session == from_session)
        .peekable();
    routes.peek().is_some() && routes.all(|r| r.notify)
}

/// Why a notify-only message must not go to `peer`: its computer does not say it takes notices,
/// so it could show the message as one to reply to. `None` for a chat on this computer.
fn notify_refusal(store: &Store, peer: &Peer) -> Option<String> {
    if peer.local
        || links::find(store, &peer.device).is_some_and(|l| links::takes_notify(store, &l))
    {
        return None;
    }
    Some(brand::branded(&format!(
        "Nothing was sent: {} does not say its @product@ takes notify-only messages (an older \
         version, or its chat list has not been read), so it could ask its chat for a reply. \
         Update @product@ there, or send without --notify",
        peer.device
    )))
}

/// The process a local sender's own command proved its Claude chat runs in (`sender_process_of`,
/// from the `identify` this very command ran), for `env` only when it is a verified message from
/// that chat. It is read where the sender is proved and travels with the delivery request
/// (`PROOF_ARG`) to the process that completes the delivery. Nothing comes from the envelope's
/// own words, the user or the environment, and a post received from another computer is never
/// given one.
fn local_sender_proof(env: &Envelope) -> Option<store::SenderProcess> {
    if !env.verified {
        return None;
    }
    sender_process_of(&env.from.session)
}

/// The request arg carrying the sender's `local_sender_proof` to the hub's `deliver` worker.
const PROOF_ARG: &str = "sender_proof";

/// The sender process a hub `deliver` request carries (`PROOF_ARG`); `None` when it carries none
/// or an unusable one. It is only read for a request of the local control channel, which also
/// carries the envelope as `decode_envelope_local` reads it; a post received from another
/// computer (`receive`) never reaches it.
fn request_sender_proof(request: &control::Request) -> Option<store::SenderProcess> {
    serde_json::from_value::<store::SenderProcess>(request.args[PROOF_ARG].clone())
        .ok()
        .filter(|p| p.pid != 0 && !p.start.is_empty())
}

/// Hand `outcome`, the receipt of a delivery to `session` and whether the message was kept, on
/// after granting the local sender's process proof (`proof`) to its route when, and only when,
/// the delivery was kept: it reached the chat or its inbox (`delivered`, `queued`, `sent`,
/// `held`). A refused, unknown or unkept delivery grants nothing, so the offline reply stays
/// refused.
fn proven(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    proof: Option<&store::SenderProcess>,
    outcome: (Receipt, bool),
) -> (Receipt, bool) {
    let (receipt, kept) = outcome;
    if kept
        && matches!(
            receipt.state,
            ReceiptState::Delivered
                | ReceiptState::Queued
                | ReceiptState::Sent
                | ReceiptState::Held
        )
        && let Some(proof) = proof
    {
        bind_sender_proof(store, session, env, proof);
    }
    (receipt, kept)
}

/// Keep `sender`, the process the sending Claude chat was proved to run in, with the route of the
/// message just delivered. It is only called once the delivery was kept (`proven`), by the process
/// that completed it, after that same process saved the route (`save_reply_route_for`), so the
/// route is there. Only a verified message is bound, and only on a route that already exists for
/// exactly this message: same id and payload, from this sender's chat to `session`, marked as a
/// local sender and carrying no process yet. Nothing is created or replaced, and a failure leaves
/// the route as it was, so the offline reply stays refused. Best effort: it never changes the
/// delivery or its receipt.
fn bind_sender_proof(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    sender: &store::SenderProcess,
) {
    if !env.verified {
        return;
    }
    let payload_hash = store::payload_hash(env);
    let _ = store.bind_reply_route_sender(&env.id, sender, |route| {
        route.payload_hash == payload_hash
            && route.to_session == session.id
            && route.from_session == env.from.session
            && route.from_device == env.from.device
            && route.mesh_device_id.as_deref() == Some(confirm::LOCAL_SENDER)
    });
}

/// The harness a chat on this computer runs in: "claude", "codex", "muse" or another hook harness, empty when it is not
/// one of this computer's chats (a plain terminal).
pub fn harness_of_chat(store: &Store, id: &str) -> String {
    harness_in(&roster::local_sessions(store), id)
}

/// `harness_of_chat` from a roster already read.
fn harness_in(sessions: &[LocalSession], id: &str) -> String {
    sessions
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.kind.clone())
        .unwrap_or_default()
}

/// What every envelope of one send from `from` carries whoever it goes to: the sending chat's
/// harness and, for a chat proven from the calling process (#191), the user's latest turns from its
/// transcript (#400). Read once per send: a group send read the whole roster and the transcript
/// again for every chat.
struct FromChat {
    harness: String,
    stamp: Option<Vec<envelope::UserWords>>,
    /// The process the calling command proved its chat runs in (`sender_process_of`), read where
    /// the caller was proved: a group send delivers on other threads, which hold no proof.
    sender: Option<store::SenderProcess>,
    mode: Option<&'static str>,
}

impl FromChat {
    /// `sessions`: the roster this send already read; `None` reads it.
    fn read(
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

/// The link a message came over, as this computer knows it. The sender's own words are not
/// trusted for the machine: the sender's stable device id (`from.device_id`, which the sender
/// also reports in its chat listing and the link pinned) names the link. `None` when no link
/// can be determined.
fn sender_link(store: &Store, env: &Envelope) -> Option<links::Link> {
    let id = env.from.device_id.trim();
    if id.is_empty() || id.eq_ignore_ascii_case(&local_device_id(store)) {
        return None;
    }
    links::find_by_device_id(store, id)
}

/// A post claiming to be a linked computer by its stable device id (in any case) that the
/// computer did not sign: a caller-chosen sender impersonating a known computer (#191), refused
/// rather than delivered marked unverified. `forged_by` decides from the computer's links.
/// A meshed envelope is left to the device link's own authenticated stream. A post with no device
/// id naming a link is not judged here: it names no linked computer and shows UNVERIFIED under
/// the name it gave (`origin_of`).
fn forged_sender_detail(store: &Store, env: &Envelope) -> Option<String> {
    let meshed = !env.mesh.is_empty() && env.mesh == env.from.device_id;
    if meshed {
        return None;
    }
    let link = sender_link(store, env)?;
    let twin = links::twin_of(store, &link);
    forged_by(&link, twin.as_ref(), |l| signed_by(store, l, env))
}

/// Pick the key that verified this envelope. A paired device can receive an
/// SSH fallback under its mesh name. Only its resolved, pinned SSH link can
/// attest the post, never another machine with the same display name.
fn pinned_signer<'a>(
    link: &'a links::Link,
    twin: Option<&'a links::Link>,
    signed: impl Fn(&links::Link) -> bool,
) -> Option<&'a links::Link> {
    std::iter::once(link)
        .chain(twin)
        .find(|l| l.chat_key.is_some() && signed(l))
}

fn signing_link(store: &Store, link: &links::Link, env: &Envelope) -> Option<links::Link> {
    let twin = links::twin_of(store, link).filter(|ssh| {
        ssh.device_id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(&env.from.device_id))
    });
    pinned_signer(link, twin.as_ref(), |l| signed_by(store, l, env)).cloned()
}

/// `forged_sender_detail`'s verdict for a computer's `link` (the device link when it has one)
/// and its ssh `twin`. Only an ssh link pins a chat key (a device link carries none). When one is
/// pinned, a post signed by none of the pinned keys is refused. When none is, the post is let
/// through marked unverified: a computer this one knows by device link alone may still reach it
/// over its own ssh link when the device link fails (links are one-way), and an ssh link whose
/// key is not pinned yet is in its trust-on-first-use window right after `chat link`.
fn forged_by(
    link: &links::Link,
    twin: Option<&links::Link>,
    signed: impl Fn(&links::Link) -> bool,
) -> Option<String> {
    let pinned = link.chat_key.is_some() || twin.is_some_and(|l| l.chat_key.is_some());
    let refused = pinned && pinned_signer(link, twin, signed).is_none();
    refused.then(|| {
        brand::branded(&format!(
            "this message claims to be from \"{}\", a linked computer, but is not signed by its \
             pinned chat key; it was refused, not delivered",
            link.device
        ))
    })
}

/// Who sent `env`, as this computer states it. The machine is stamped here, with the name of
/// the link the message came over (`sender_link`), not the name the sender gave itself, and
/// only when the envelope is signed by the chat key that link pinned (`signed_by`); otherwise
/// the machine is marked unverified. The harness and chat are the sender's own labels and
/// are shown as such. A message from this computer has no machine (its device is left out;
/// `receive` refuses a post that claims this computer). The sender counts as verified only
/// when its host app proved the sending chat from its process (`Envelope::verified`) and that
/// The host app is this computer's or verified; only then are the user's stamped words shown.
pub fn origin_of(env: &Envelope) -> envelope::Origin {
    origin_in(Store::open_default().ok().as_ref(), env)
}

fn origin_in(store: Option<&Store>, env: &Envelope) -> envelope::Origin {
    let claimed = env.from.device.trim().to_string();
    // Arrived over the device link: the engine stamped the sender's name and id from the mesh's
    // authenticated stream (`mesh::serve`), so no chat key is needed to believe the machine.
    let meshed = !env.mesh.is_empty() && env.mesh == env.from.device_id;
    // Only the owner's own computers vouch for the machine; a grant holder shows unverified.
    let mesh_trusted = meshed && env.mesh_owner;
    let linked = if meshed {
        None
    } else {
        store.and_then(|store| {
            sender_link(store, env)
                .map(|link| (signing_link(store, &link, env).is_some(), link.device))
        })
    };
    let from_here = !meshed && store.is_some_and(|store| claims_this_computer(store, env));
    let (machine, unverified) = if meshed {
        (Some(claimed), !mesh_trusted)
    } else {
        match linked {
            Some((signed, name)) => (Some(name), !signed),
            None if from_here => (None, false),
            None => (Some(claimed), true),
        }
    };
    // A machine no link vouches for cannot vouch for its chat or its user's words either.
    // A terminal (#795) has no chat, so it is never verified and carries no user words, whatever
    // the envelope claims.
    let terminal = env.from.session == CLI_CALLER_ID;
    let sender_verified = !unverified && env.verified && !terminal;
    envelope::Origin {
        harness: envelope::harness_word(&env.from),
        chat: envelope::chat_title(&env.from),
        machine,
        unverified,
        sender_verified,
        terminal,
        role: if meshed && env.mesh_role != "computer" {
            envelope::plain_label(&env.mesh_role, 16)
        } else {
            String::new()
        },
        said: if sender_verified {
            env.said.clone()
        } else {
            Vec::new()
        },
        attachment: attachment_note(env),
        notify: env.notify,
    }
}

pub(crate) fn sender_mode(env: &Envelope) -> Option<&'static str> {
    sender_mode_in(Store::open_default().ok().as_ref(), env)
}

fn sender_mode_in(store: Option<&Store>, env: &Envelope) -> Option<&'static str> {
    let mode = envelope::known_mode(&env.mode)?;
    if env.from.harness != "claude" || !origin_in(store, env).sender_verified {
        return None;
    }
    let meshed = !env.mesh.is_empty() && env.mesh == env.from.device_id;
    if !meshed {
        let store = store?;
        if let Some(link) = sender_link(store, env) {
            // The same key must sign the envelope and the permission mode.
            let link = signing_link(store, &link, env)?;
            let input = env.mode_signing_input(&local_device_id(store));
            if !key_verifies(&link, &input, &env.mode_sig) {
                return None;
            }
        }
    }
    Some(mode)
}

/// Whether `env` names this computer as its sender: this computer's device id, or no id and
/// this computer's name with no link answering to it. An envelope with another computer's id
/// and this computer's name does not: it is shown under that name, unverified.
fn claims_this_computer(store: &Store, env: &Envelope) -> bool {
    let id = env.from.device_id.trim();
    if !id.is_empty() {
        return id.eq_ignore_ascii_case(&local_device_id(store));
    }
    let me = local_identity(store).map(|me| me.alias).unwrap_or_default();
    env.from.device.trim().eq_ignore_ascii_case(&me) && sender_link(store, env).is_none()
}

/// Whether the chat `session` has not yet been handed a host app Chat message, so the message
/// for it carries the full introduction. A store that cannot be read counts as not yet met.
pub fn first_contact_pending(session: &str) -> bool {
    !Store::open_default().is_ok_and(|store| store.chat_met(session))
}

fn reached_chat(state: ReceiptState) -> bool {
    matches!(
        state,
        ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Sent
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct SendOutcome {
    pub msg_id: String,
    pub to: Peer,
    /// A `ReceiptState` word, from whichever computer the chat is on.
    pub status: String,
    pub detail: String,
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

/// The name a chat signs its messages with. A Codex chat says so (`"Codex chat <title>"`), so the
/// receiving chat's `from-name` reads `"Codex chat <title> on <device> via the host app"` (from another
/// computer; `"Codex chat <title> via the host app"` from this one, `deliver_claude::sender_name`) and its
/// reader can tell the sender is a Codex chat (docs/chat-delivery-research-2026-10-11.md).
pub fn sender_name_of(session: &LocalSession) -> String {
    if session.kind == "codex" && !session.name.to_lowercase().starts_with("codex") {
        format!("Codex chat {}", session.name)
    } else {
        session.name.clone()
    }
}

/// The chat id and name used outside any chat (a plain terminal).
pub const CLI_CALLER_ID: &str = "cli";

/// The caller outside any chat (a plain terminal).
fn cli_caller() -> Caller {
    Caller {
        id: CLI_CALLER_ID.to_string(),
        name: format!("{} CLI", brand::product()),
        reply_socket: None,
        detected: false,
    }
}

/// How many processes above this command are searched for the chat it runs in.
const ANCESTRY_DEPTH: usize = 16;

/// A process above this command: its id and its name in lowercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ancestor {
    pub pid: u32,
    pub name: String,
}

/// One process in this command's ancestry: what the process table says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AncestryStep {
    pub pid: u32,
    /// Lowercase image name.
    pub name: String,
    pub parent: Option<u32>,
    /// Start time in seconds since the epoch; 0 when the host would not say.
    pub start: u64,
}

/// This command and the processes above it as the process table shows them, and why the walk
/// stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ancestry {
    pub own: AncestryStep,
    /// Nearest first, at most `ANCESTRY_DEPTH`.
    pub ancestors: Vec<AncestryStep>,
    pub ended: String,
}

/// Walk up from this process. A parent that started after its child is not its parent (its id
/// was reused after the real parent ended) and ends the walk, as does a parent no longer in the
/// process table. `None` when this process is not in the process table.
pub fn read_ancestry() -> Option<Ancestry> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let step = |p: &sysinfo::Process| AncestryStep {
        pid: p.pid().as_u32(),
        name: p.name().to_string_lossy().to_ascii_lowercase(),
        parent: p.parent().map(|pid| pid.as_u32()),
        start: p.start_time(),
    };
    let mut child = system.process(Pid::from_u32(std::process::id()))?;
    let own = step(child);
    let mut ancestors = Vec::new();
    let ended = loop {
        if ancestors.len() >= ANCESTRY_DEPTH {
            break format!("depth limit {ANCESTRY_DEPTH}");
        }
        let Some(parent_pid) = child.parent() else {
            break "no parent process id".to_string();
        };
        let Some(parent) = system.process(parent_pid) else {
            break format!("parent {parent_pid} is not in the process table (it has ended)");
        };
        let (born, child_born) = (parent.start_time(), child.start_time());
        if parent.pid() == child.pid() {
            break "a process is its own parent".to_string();
        }
        if born > 0 && child_born > 0 && born > child_born {
            break format!(
                "parent {} started at {born}, after its child {} at {child_born} (pid reused)",
                parent.pid(),
                child.pid()
            );
        }
        ancestors.push(step(parent));
        child = parent;
    };
    Some(Ancestry {
        own,
        ancestors,
        ended,
    })
}

/// This command's ancestors, nearest first, at most `ANCESTRY_DEPTH` (`read_ancestry`). `None`
/// when this process is not in the process table, so nothing can be proven.
pub fn caller_ancestors() -> Option<Vec<Ancestor>> {
    read_ancestry().map(|found| {
        found
            .ancestors
            .into_iter()
            .map(|a| Ancestor {
                pid: a.pid,
                name: a.name,
            })
            .collect()
    })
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

/// The environment variable a harness names its chat in, for the commands it runs.
fn harness_variable(kind: &str) -> String {
    if kind == "codex" {
        "CODEX_THREAD_ID".to_string()
    } else if kind == antigravity::KIND {
        "ANTIGRAVITY_CONVERSATION_ID".to_string()
    } else {
        format!("{}_SESSION_ID", kind.to_ascii_uppercase().replace('-', "_"))
    }
}

/// How often a Claude registry file that exists but could not be read, parsed or start-checked is
/// read before its folder is passed over, and the pause between reads. Claude rewrites the file
/// every few minutes, and a read during the rewrite sees a partial file (1 send in 9 went out as
/// the CLI on Windows).
const REGISTRY_TRIES: u32 = 3;
const REGISTRY_PAUSE: Duration = Duration::from_millis(25);

/// The Claude chat whose own registry file (`<dir>/<pid>.json`) names process `pid`, for the
/// first folder in `claude_dirs` where one verifies: its `pid` is `pid`, it is not the host app's own
/// registration, it names a session, and its recorded start is the process's (a file an ended
/// chat left names a pid that now belongs to another process). The notes say, folder by
/// folder, why each file was skipped (`<cli> chat whoami`).
fn registry_chat(
    sessions: &[LocalSession],
    claude_dirs: &[std::path::PathBuf],
    pid: u32,
) -> (Option<Caller>, Vec<String>) {
    registry_chat_with(
        sessions,
        claude_dirs,
        pid,
        &|path| std::fs::read(path),
        &deliver_claude::start_check,
        REGISTRY_PAUSE,
    )
}

/// The start check a registry read applies (`deliver_claude::start_check`): the gap in seconds
/// between the recorded and the live start, `None` when nothing is recorded.
type StartCheck<'a> =
    dyn Fn(u32, Option<&str>, Option<&str>) -> Option<Result<f64, &'static str>> + 'a;

/// What one read of a registry file found.
enum RegistryRead {
    Chat(Caller),
    /// Passed over for good: no file, another pid, the host app's own, no session.
    Skip(String),
    /// Passed over for now: unreadable, not JSON, or the start check failed; read again.
    Retry(String),
}

/// `registry_chat` with the file reader, the start check and the pause between reads given, so
/// a test can fail a read.
fn registry_chat_with(
    sessions: &[LocalSession],
    claude_dirs: &[std::path::PathBuf],
    pid: u32,
    read: &dyn Fn(&std::path::Path) -> std::io::Result<Vec<u8>>,
    start_check: &StartCheck<'_>,
    pause: Duration,
) -> (Option<Caller>, Vec<String>) {
    let mut notes = Vec::new();
    for dir in claude_dirs {
        let path = dir.join(format!("{pid}.json"));
        let mut tries = 0;
        loop {
            tries += 1;
            match registry_read(sessions, dir, &path, pid, read, start_check) {
                RegistryRead::Chat(caller) => return (Some(caller), notes),
                RegistryRead::Skip(note) => notes.push(note),
                RegistryRead::Retry(note) if tries >= REGISTRY_TRIES => {
                    notes.push(format!("{note} (read {tries} times)"));
                }
                RegistryRead::Retry(_) => {
                    std::thread::sleep(pause);
                    continue;
                }
            }
            break;
        }
    }
    (None, notes)
}

/// One read of `<dir>/<pid>.json` (`registry_chat_with`).
fn registry_read(
    sessions: &[LocalSession],
    dir: &std::path::Path,
    path: &std::path::Path,
    pid: u32,
    read: &dyn Fn(&std::path::Path) -> std::io::Result<Vec<u8>>,
    start_check: &StartCheck<'_>,
) -> RegistryRead {
    let bytes = match read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return RegistryRead::Skip(format!(
                "{}: no registry file ({})",
                dir.display(),
                error.kind()
            ));
        }
        // Windows refuses a read while Claude writes the file.
        Err(error) => {
            return RegistryRead::Retry(format!(
                "{}: registry file unreadable ({})",
                dir.display(),
                error.kind()
            ));
        }
    };
    // Claude writes plain JSON; a byte-order mark is tolerated the way the roster does.
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return RegistryRead::Retry(format!(
            "{}: registry file is not valid JSON",
            dir.display()
        ));
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    if let Some(entry) = text("entrypoint")
        .filter(|e| e.starts_with(brand::brand().entrypoint_prefix.as_str()) || e == "cc-post")
    {
        return RegistryRead::Skip(format!(
            "{}: registry file is {}'s own (entrypoint {entry}), not a chat",
            dir.display(),
            brand::product()
        ));
    }
    let recorded_pid = value.get("pid").and_then(serde_json::Value::as_u64);
    if recorded_pid != Some(u64::from(pid)) {
        return RegistryRead::Skip(format!(
            "{}: registry file names pid {recorded_pid:?}, not {pid}",
            dir.display()
        ));
    }
    let Some(id) = text("sessionId") else {
        return RegistryRead::Skip(format!("{}: registry file has no sessionId", dir.display()));
    };
    let recorded = text("procStart");
    let domain = text("pidDomain");
    match start_check(pid, recorded.as_deref(), domain.as_deref()) {
        None => {}
        Some(Ok(gap)) if gap <= 2.0 => {}
        Some(Ok(gap)) => {
            return RegistryRead::Retry(format!(
                "{}: start identity false: the recorded start differs from the live process by {gap:.0} s (pid reused by another process)",
                dir.display()
            ));
        }
        Some(Err(why)) => {
            return RegistryRead::Retry(format!("{}: start identity false: {why}", dir.display()));
        }
    }
    // While `identify` proves this command's caller, keep the process proven here for the route of
    // the message it sends (`SenderProcess`): only a start the live process matches counts.
    if CAPTURING_SENDER.get()
        && pid != 0
        && let Some(start) = registry_start(&value)
        && matches!(
            start_check(pid, Some(start.as_str()), domain.as_deref()),
            Some(Ok(gap)) if gap <= 2.0
        )
    {
        SENDER_PROCESSES.with(|found| {
            let mut found = found.borrow_mut();
            let entry = (
                id.clone(),
                store::SenderProcess {
                    pid,
                    start,
                    domain: domain.clone(),
                },
            );
            if found.len() < ANCESTRY_DEPTH && !found.contains(&entry) {
                found.push(entry);
            }
        });
    }
    let listed = sessions.iter().find(|s| s.id == id);
    RegistryRead::Chat(Caller {
        name: listed.map_or_else(|| "Claude chat".to_string(), sender_name_of),
        reply_socket: text("messagingSocketPath"),
        id,
        detected: true,
    })
}

/// What `ancestor` is, from the Claude registry folders `claude_dirs` (a `<pid>.json` that
/// names it, whose recorded start matches the process) and the chats harness hooks
/// registered (`registered`). the host app's own registration (the hub's) is not a chat, nor is a
/// harness registration whose process is not that harness's own (`is_harness_process`): an older
/// hook registered its parent, a Claude chat, as Muse.
pub fn chat_process(
    sessions: &[LocalSession],
    registered: &[store::RegisteredSession],
    claude_dirs: &[std::path::PathBuf],
    ancestor: &Ancestor,
) -> Option<ChatProcess> {
    chat_process_noting(sessions, registered, claude_dirs, ancestor).0
}

/// `chat_process`, plus why each registry folder did not name the process (`registry_chat`),
/// from the same reads.
fn chat_process_noting(
    sessions: &[LocalSession],
    registered: &[store::RegisteredSession],
    claude_dirs: &[std::path::PathBuf],
    ancestor: &Ancestor,
) -> (Option<ChatProcess>, Vec<String>) {
    let (caller, notes) = registry_chat(sessions, claude_dirs, ancestor.pid);
    let found = match caller {
        Some(caller) => Some(ChatProcess::One(caller)),
        None => other_chat_process(registered, ancestor),
    };
    (found, notes)
}

/// `chat_process` for a process no Claude registry file names.
fn other_chat_process(
    registered: &[store::RegisteredSession],
    ancestor: &Ancestor,
) -> Option<ChatProcess> {
    let pid = ancestor.pid;
    let harness = |kind: &str| kind == "codex" || codex_hook::valid_hook_harness(kind);
    if let Some(found) = registered.iter().find(|r| {
        r.pid == pid
            && harness(r.kind.as_str())
            && codex_hook::is_harness_process(r.kind.as_str(), &ancestor.name)
    }) {
        return Some(ChatProcess::Harness(found.kind.clone()));
    }
    if is_agy(&ancestor.name) {
        return Some(ChatProcess::Harness(antigravity::KIND.to_string()));
    }
    std::iter::once(&"codex")
        .chain(codex_hook::HOOK_HARNESSES)
        .find(|kind| ancestor.name.contains(**kind))
        .map(|kind| ChatProcess::Harness(kind.to_string()))
}

/// Whether a process name is Antigravity's `agy` (`agy`, `agy.exe`, with or without a folder).
/// The whole name, not a part of one: `legacy.exe` is not agy.
fn is_agy(name: &str) -> bool {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.eq_ignore_ascii_case("agy") || file.eq_ignore_ascii_case("agy.exe")
}

/// The calling chat, proven from the calling process rather than taken from its environment
///. `ancestors` are this command's ancestor processes, nearest first (`None`: they could
/// not be read); `chat_process` says what each one is. The nearest one that is a chat decides:
/// * a Claude chat's own process: that chat, proven (`detected`). A
///   `CLAUDE_CODE_MESSAGING_SOCKET` naming another chat's socket is refused.
/// * a harness process (Codex, Muse): the chat its variable (`CODEX_THREAD_ID`,
///   `MUSE_SESSION_ID`) names, not proven, because one such process runs several chats: its
///   messages are marked unverified and carry no user words. A variable naming a chat of
///   another harness is refused; no variable is a plain terminal.
/// * no chat above it: a plain terminal (`the host app CLI`), and any chat variable in the
///   environment is refused, since nothing shows this command runs in that chat. So is a
///   chat variable when the processes could not be read.
///
/// Every variable is only checked against the process, never trusted alone.
///
/// Before it settles on any ancestor, or on no chat, it looks once more at the nearer ancestors
/// it passed over: a Claude chat's registry file read while Claude rewrote it fails its check,
/// and the chat that launched it (a farther Claude chat) must not stand in for it. Only a
/// verified registry file counts then too.
pub fn prove_caller(
    sessions: &[LocalSession],
    env: &dyn Fn(&str) -> Option<String>,
    ancestors: Option<&[Ancestor]>,
    chat_process: &dyn Fn(&Ancestor) -> Option<ChatProcess>,
) -> Result<Caller, ChatError> {
    prove_caller_noting(sessions, env, ancestors, chat_process).map(|(caller, _)| caller)
}

/// `prove_caller`, plus a trace note (a token) when the proof took the second look or ended at a
/// harness without its variable.
fn prove_caller_noting(
    sessions: &[LocalSession],
    env: &dyn Fn(&str) -> Option<String>,
    ancestors: Option<&[Ancestor]>,
    chat_process: &dyn Fn(&Ancestor) -> Option<ChatProcess>,
) -> Result<(Caller, Option<String>), ChatError> {
    let var = |name: &str| {
        env(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let refuse = |name: &str, value: &str, why: &str| {
        ChatError::Invalid(brand::branded(&format!(
            "{name} names the chat \"{value}\", but {why}. @product@ takes the sender from the \
             calling process, not from the environment, so nothing was sent as that chat"
        )))
    };
    let mut claims: Vec<String> = [
        "CLAUDE_CODE_MESSAGING_SOCKET",
        "CLAUDE_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
    ]
    .iter()
    .map(|name| name.to_string())
    .collect();
    claims.extend(
        std::iter::once(&"codex")
            .chain(codex_hook::HOOK_HARNESSES)
            .map(|kind| harness_variable(kind)),
    );
    claims.push(harness_variable(antigravity::KIND));
    // A harness registered through the plugin's hook names its chat the same way.
    for kind in sessions
        .iter()
        .map(|s| s.kind.as_str())
        .filter(|kind| codex_hook::valid_hook_harness(kind))
    {
        let name = harness_variable(kind);
        if !claims.contains(&name) {
            claims.push(name);
        }
    }
    let unproven = |why: &str| match claims
        .iter()
        .find_map(|name| var(name.as_str()).map(|value| (name.as_str(), value)))
    {
        Some((name, value)) => Err(refuse(name, value.as_str(), why)),
        None => Ok(cli_caller()),
    };
    let Some(ancestors) = ancestors else {
        return unproven("this computer's process list could not be read to check it")
            .map(|caller| (caller, None));
    };
    let accept = |caller: Caller| {
        if let Some(socket) = var("CLAUDE_CODE_MESSAGING_SOCKET")
            && caller
                .reply_socket
                .as_deref()
                .is_some_and(|own| own != socket)
        {
            return Err(refuse(
                "CLAUDE_CODE_MESSAGING_SOCKET",
                socket.as_str(),
                format!("this command runs in the Claude chat \"{}\"", caller.name).as_str(),
            ));
        }
        Ok(caller)
    };
    let second_look = |passed: &[&Ancestor]| {
        passed
            .iter()
            .copied()
            .find_map(|ancestor| match chat_process(ancestor) {
                Some(ChatProcess::One(caller)) => Some((ancestor.pid, caller)),
                _ => None,
            })
    };
    let mut passed: Vec<&Ancestor> = Vec::new();
    for ancestor in ancestors {
        let found = match chat_process(ancestor) {
            None => {
                passed.push(ancestor);
                continue;
            }
            Some(found) => {
                if let Some((pid, caller)) = second_look(passed.as_slice()) {
                    let note = format!("proven_on_second_look_pid_{pid}");
                    return accept(caller).map(|caller| (caller, Some(note)));
                }
                found
            }
        };
        match found {
            ChatProcess::One(caller) => return accept(caller).map(|caller| (caller, None)),
            ChatProcess::Harness(kind) => {
                let variable = harness_variable(&kind);
                let Some(id) = var(variable.as_str()) else {
                    let note = format!("harness_{kind}_pid_{}_without_variable", ancestor.pid);
                    return Ok((cli_caller(), Some(note)));
                };
                let listed = sessions.iter().find(|s| s.id == id);
                if let Some(other) = listed.filter(|s| s.kind != kind) {
                    return Err(refuse(
                        variable.as_str(),
                        id.as_str(),
                        format!(
                            "that is a {} chat and this command runs in {kind}",
                            other.kind
                        )
                        .as_str(),
                    ));
                }
                if CAPTURING_SENDER.get() {
                    thread_proof::remember(Some((&id, &kind)));
                }
                let word: String = kind
                    .chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .chain(kind.chars().skip(1))
                    .collect();
                return Ok((
                    Caller {
                        name: listed.map_or_else(
                            || format!("{word} chat {}", id.chars().take(8).collect::<String>()),
                            sender_name_of,
                        ),
                        id,
                        reply_socket: None,
                        detected: false,
                    },
                    None,
                ));
            }
        }
    }
    if let Some((pid, caller)) = second_look(passed.as_slice()) {
        let note = format!("proven_on_second_look_pid_{pid}");
        return accept(caller).map(|caller| (caller, Some(note)));
    }
    unproven("this command does not run inside any chat").map(|caller| (caller, None))
}

/// Work out the calling chat. With `from` (`--from`, a chat id or title on this computer) it is
/// a lookup by name, for reading that chat's inbox or receipts: it proves nothing (`detected`
/// is false) and a send never takes its sender from it. Without `from`, the chat is proven
/// from this process's ancestors (`prove_caller`), reading Claude's registry folders and the
/// chats the host app registered.
pub fn identify(
    sessions: &[LocalSession],
    env: &dyn Fn(&str) -> Option<String>,
    from: Option<&str>,
) -> Result<Caller, ChatError> {
    thread_proof::remember(None);
    SENDER_PROCESSES.with(|found| found.borrow_mut().clear());
    let caller_of = |s: &LocalSession| Caller {
        id: s.id.clone(),
        name: sender_name_of(s),
        reply_socket: if s.kind == "claude" {
            s.messaging_socket.clone()
        } else {
            None
        },
        detected: false,
    };
    if let Some(wanted) = from {
        let wanted = wanted.trim().to_lowercase();
        let named: Vec<&LocalSession> = sessions
            .iter()
            .filter(|s| s.name.to_lowercase() == wanted)
            .collect();
        let hit = sessions
            .iter()
            .find(|s| s.id.to_lowercase() == wanted)
            .or(if named.len() == 1 {
                Some(named[0])
            } else {
                None
            });
        return hit.map(caller_of).ok_or(ChatError::NotFound(wanted));
    }
    let registered = Store::open_default()
        .map(|store| store.registered_sessions())
        .unwrap_or_default();
    let claude_dirs: Vec<std::path::PathBuf> = deliver_claude::sessions_dirs()
        .into_iter()
        .map(|(dir, _)| dir)
        .collect();
    let ancestry = read_ancestry();
    let ancestors: Option<Vec<Ancestor>> = ancestry.as_ref().map(|found| {
        found
            .ancestors
            .iter()
            .map(|a| Ancestor {
                pid: a.pid,
                name: a.name.clone(),
            })
            .collect()
    });
    PROOF_NOTE.with(|kept| *kept.borrow_mut() = None);
    CAPTURING_SENDER.set(true);
    let proved = prove_caller_noting(sessions, env, ancestors.as_deref(), &|ancestor| {
        chat_process(sessions, &registered, &claude_dirs, ancestor)
    });
    CAPTURING_SENDER.set(false);
    let (caller, note) = proved.map_err(|error| match error {
        ChatError::Invalid(message) => ChatError::Invalid(format!(
            "{message}. Proof trace: {}",
            proof_trace(sessions, ancestry.as_ref(), &claude_dirs)
        )),
        other => other,
    })?;
    // A plain terminal while a Claude chat's variables are set is a proof that failed: keep why
    // for the send trace (`trace_sender_proof`) and the whole proof trace in the log.
    let claude_variables = CLAUDE_VARIABLES
        .iter()
        .any(|name| env(name).is_some_and(|value| !value.trim().is_empty()));
    let note = note
        .or_else(|| thread_proof::harness(&caller.id).map(|kind| format!("{kind}_harness_only")))
        .or_else(|| {
            (caller.id == CLI_CALLER_ID && claude_variables)
                .then(|| "cli_with_claude_variables".to_string())
        });
    if let Some(note) = note {
        if caller.id == CLI_CALLER_ID && claude_variables {
            sendlog::event(
                rightkit_logs::Level::Warn,
                "chat.sender.unproven",
                json!({
                    "reason": note.as_str(),
                    "proofTrace": proof_trace(sessions, ancestry.as_ref(), &claude_dirs),
                }),
            );
        }
        PROOF_NOTE.with(|kept| *kept.borrow_mut() = Some(note));
    }
    Ok(caller)
}

/// The variables a Claude chat sets for the commands it runs.
const CLAUDE_VARIABLES: [&str; 3] = [
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
];

thread_local! {
    /// Why the last `identify` on this thread proved as it did, when it is worth a trace mark.
    static PROOF_NOTE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// Set only while `identify` proves the caller from its process.
    static CAPTURING_SENDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The Claude chats (session id) and the processes the last `identify` on this thread verified
    /// from their own registry files: what `sender_process_of` offers a delivered message's route.
    static SENDER_PROCESSES: std::cell::RefCell<Vec<(String, store::SenderProcess)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The one process the last `identify` on this thread verified the Claude chat `session` runs in;
/// `None` when it verified none, or more than one differing process, for that chat.
fn sender_process_of(session: &str) -> Option<store::SenderProcess> {
    SENDER_PROCESSES.with(|found| {
        let found = found.borrow();
        let mut mine = found.iter().filter(|(id, _)| id == session).map(|(_, p)| p);
        let first = mine.next()?;
        mine.all(|p| p == first).then(|| first.clone())
    })
}

/// Mark the send trace `id` with why the sender proof just made (`identify`) fell back to a plain
/// terminal or needed its second look, so `<cli> chat trace` shows it. Nothing otherwise.
pub fn trace_sender_proof(store: &Store, id: &str) {
    if let Some(note) = PROOF_NOTE.with(|kept| kept.borrow_mut().take()) {
        trace::mark(store, id, "sender.proof", &note);
    }
}

/// The process start a Claude registry file records: `procStart` on macOS, `procStartFt` on
/// Windows (the same two keys the key file uses).
fn registry_start(value: &serde_json::Value) -> Option<String> {
    deliver_claude::text_of(&value["procStart"])
        .or_else(|| deliver_claude::text_of(&value["procStartFt"]))
}

/// Whether the proven calling chat is the Claude chat a reply route was saved for, after that
/// chat's session id changed while its process did not (compaction or a session switch inside the
/// same live Claude; #506). It holds only when the caller was proven from its own registry file
/// (`detected`) and the registry file of the process the route recorded (`to_pid`, in
/// `claude_dirs`) now names the proven session, still records the start the route saved (macOS
/// `procStart` or Windows `procStartFt`), and that process is live with that start. It reads the
/// registry file itself, not the chat roster, so a chat the roster filters out (terminal chat past
/// its listing window, another entrypoint) is still recognised. A route without a recorded start
/// is never accepted, and a pid reused by another process has another start, so a different chat
/// is never taken for the one that received the message.
pub fn route_successor(
    claude_dirs: &[std::path::PathBuf],
    proven: &Caller,
    to_pid: Option<u32>,
    to_start: Option<&str>,
) -> bool {
    let (Some(pid), Some(start)) = (to_pid, to_start.filter(|s| !s.is_empty())) else {
        return false;
    };
    if !proven.detected {
        return false;
    }
    claude_dirs.iter().any(|dir| {
        let Ok(bytes) = std::fs::read(dir.join(format!("{pid}.json"))) else {
            return false;
        };
        let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
            return false;
        };
        let text = |key: &str| deliver_claude::text_of(&value[key]);
        let own = text("entrypoint").is_some_and(|e| {
            e.starts_with(brand::brand().entrypoint_prefix.as_str()) || e == "cc-post"
        });
        let recorded = registry_start(&value);
        !own && value.get("pid").and_then(serde_json::Value::as_u64) == Some(u64::from(pid))
            && text("sessionId").as_deref() == Some(proven.id.as_str())
            && recorded.as_deref() == Some(start)
            && matches!(
                deliver_claude::start_check(pid, recorded.as_deref(), text("pidDomain").as_deref()),
                Some(Ok(gap)) if gap <= 2.0
            )
    })
}

/// Whether the proven calling chat is the Claude chat a reply route was saved for, after that
/// chat's whole process was restarted (a resume after a quit or crash; #793). `route_successor`
/// needs the old process alive, so it refuses this case. This one holds only when all of these
/// are true: the caller was proven from its own registry file (`detected`); that file (in
/// `claude_dirs`) names the proven session, is not Pulse's own entrypoint, and has the same
/// non-empty listed title (profile label included) and working folder the route recorded; the
/// route recorded the receiving
/// process (`to_pid` and `to_start`) and that process is verifiably gone or is another process
/// (its start no longer matches); and the caller is a different process from it. A chat that
/// shares a name and folder with the addressed one while that one still runs is never accepted.
pub fn route_restarted(
    claude_dirs: &[std::path::PathBuf],
    proven: &Caller,
    route: &store::ReplyRoute,
) -> bool {
    let (Some(pid), Some(start)) = (
        route.to_pid,
        route.to_start.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return false;
    };
    let (Some(cwd), false) = (
        route.to_cwd.as_deref().filter(|c| !c.is_empty()),
        route.to_name.is_empty(),
    ) else {
        return false;
    };
    if !proven.detected {
        return false;
    }
    // The recorded process must be verifiably not the live one it was: a start that cannot be
    // compared on this platform is no proof, so it refuses.
    let old_gone = match deliver_claude::start_check(pid, Some(start), None) {
        Some(Ok(gap)) => gap > 2.0,
        Some(Err(_)) => true,
        None => false,
    };
    if !old_gone {
        return false;
    }
    let labelled = deliver_claude::sessions_dirs();
    claude_dirs.iter().any(|dir| {
        let label = labelled
            .iter()
            .find(|(known, _)| known == dir)
            .and_then(|(_, label)| label.as_deref());
        let Ok(listing) = std::fs::read_dir(dir) else {
            return false;
        };
        listing.flatten().any(|entry| {
            let Ok(bytes) = std::fs::read(entry.path()) else {
                return false;
            };
            let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
                return false;
            };
            let text = |key: &str| deliver_claude::text_of(&value[key]);
            let own = text("entrypoint").is_some_and(|e| {
                e.starts_with(brand::brand().entrypoint_prefix.as_str()) || e == "cc-post"
            });
            let new_pid = value.get("pid").and_then(serde_json::Value::as_u64);
            let named = text("name").map(|name| name.trim().to_string());
            let title = named
                .filter(|name| !name.is_empty())
                .map(|name| match label {
                    Some(label) => format!("{name} ({label})"),
                    None => name,
                });
            !own && text("sessionId").as_deref() == Some(proven.id.as_str())
                && new_pid.is_some_and(|p| p != u64::from(pid))
                && title.as_deref() == Some(route.to_name.as_str())
                && text("cwd").as_deref() == Some(cwd)
        })
    })
}

/// One line saying which step of the sender proof failed, for a refusal and `<cli> chat whoami`:
/// how far the walk went and why it ended, the chain of processes seen, what was expected, and
/// why the registry files of the most likely chat process (a `claude`-named ancestor, else the
/// last one seen) did not count. Names pids, image names and folders only, never a secret.
pub fn proof_trace(
    sessions: &[LocalSession],
    ancestry: Option<&Ancestry>,
    claude_dirs: &[std::path::PathBuf],
) -> String {
    let Some(found) = ancestry else {
        return "this process is not in the process table, so no ancestor could be checked"
            .to_string();
    };
    let chain: Vec<String> = found
        .ancestors
        .iter()
        .map(|a| format!("{}:{}", a.pid, a.name))
        .collect();
    let last = found
        .ancestors
        .last()
        .map_or_else(|| "none".to_string(), |a| format!("{} {}", a.pid, a.name));
    let suspect = found
        .ancestors
        .iter()
        .find(|a| a.name.contains("claude"))
        .or(found.ancestors.last());
    let why = suspect.map_or_else(String::new, |a| {
        let (_, notes) = registry_chat(sessions, claude_dirs, a.pid);
        format!(
            "; registry check of {} {}: {}",
            a.pid,
            a.name,
            notes.join(" | ")
        )
    });
    format!(
        "this command {} {}; walked {} of at most {ANCESTRY_DEPTH} ancestors [{}]; walk ended: {}; \
         last process seen: {last}; expected: an ancestor whose <claude config>/sessions/<pid>.json \
         names that pid with a matching start, in one of {} registry folders, or a Codex/hook \
         harness process{why}",
        found.own.pid,
        found.own.name,
        found.ancestors.len(),
        chain.join(" < "),
        found.ended,
        claude_dirs.len()
    )
}

/// Whether a direct post from this process reaches a Claude chat here. On
/// macOS a chat accepts a peer message only from a process descending from a
/// registered session: a chat's own shell is one; `<cli>` run by sshd is not.
fn direct_post_trusted() -> bool {
    !cfg!(unix) || std::env::var("CLAUDE_CODE_MESSAGING_SOCKET").is_ok_and(|v| !v.trim().is_empty())
}

/// How long a delivery handed to the hub waits for the chat's verdict. Past it a request the hub
/// took is reported `queued` (it has the message and goes on delivering it, or keeps it in the
/// chat's inbox), so a send never
/// waits for a slow chat. A post from another computer runs this wait inside the ssh command
/// that computer gives up on at `links::REMOTE_TIMEOUT`, so it ends with room for ssh to start.
const HUB_VERDICT_WAIT: Duration = Duration::from_secs(15);
const _: () = assert!(HUB_VERDICT_WAIT.as_millis() + 5_000 <= links::REMOTE_TIMEOUT.as_millis());

/// How long one chat of a group send waits for its verdict once the hub has the message; past it
/// the message is reported `queued` and its receipt comes later. One slow chat then never holds
/// the sender (a 12-chat send took over 4 minutes).
const GROUP_VERDICT_WAIT: Duration = Duration::from_secs(3);
const _: () = assert!(GROUP_VERDICT_WAIT.as_millis() < HUB_VERDICT_WAIT.as_millis());

/// Whether `verdict` is a group send's short wait, not a single send's `HUB_VERDICT_WAIT`.
fn group_verdict(verdict: Duration) -> bool {
    verdict < HUB_VERDICT_WAIT
}

/// Put `env` into a chat on this computer the way that works here: through
/// the running hub (a registered peer) when a direct post would be dropped,
/// else directly. `reply_socket` as in `deliver_local_via`. Refused while the
/// chat is off.
pub fn deliver_here(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Receipt {
    let proof = local_sender_proof(env);
    deliver_here_within(
        store,
        session,
        env,
        reply_socket,
        HUB_VERDICT_WAIT,
        proof.as_ref(),
    )
}

/// `deliver_here`, waiting at most `verdict` for the chat's verdict once the hub has the message.
/// `proof` is the sender process a local send proved (`local_sender_proof`); `None` for a message
/// that is not a local sender's own send (a post received from another computer).
fn deliver_here_within(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    verdict: Duration,
    proof: Option<&store::SenderProcess>,
) -> Receipt {
    let receipt = deliver_here_by_route(store, session, env, reply_socket, verdict, proof);
    if reached_chat(receipt.state) {
        store.note_chat_met(&session.id);
    }
    receipt
}

/// `deliver_here` without the first-contact record: the route that works here.
fn deliver_here_by_route(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    verdict: Duration,
    proof: Option<&store::SenderProcess>,
) -> Receipt {
    if let Some(off) = chat_off(store, &env.id, &session.id) {
        return off;
    }
    if session.kind == return_address::KIND {
        return deliver_local_via(store, session, env, reply_socket);
    }
    let needs_hub = session.kind == "claude" && !direct_post_trusted();
    // The hub owns the reply listener on both platforms: a delivery it posts advertises a
    // real reply address. A CLI without one keeps a local message for its target. The hub is preferred
    // whenever it runs; the direct post stays for when it does not (and is trusted). One chat of
    // a group send (`verdict` shorter than `HUB_VERDICT_WAIT`) of any kind also goes through the
    // hub when it runs, so the sender waits at most `verdict`: here a Codex delivery takes up to
    // about 20 s and an Antigravity turn up to 50 s. A single send keeps its own route.
    let prefer_hub =
        (session.kind == "claude" || group_verdict(verdict)) && control::hub_running(store);
    if (needs_hub || prefer_hub) && control::hub_running(store) {
        // A message the chat already has is answered from its delivery record without asking
        // the hub (the hub checks the record again under its lock before it pushes).
        match store.peek_delivery(&session.id, env) {
            store::Delivery::New => {}
            seen => return repeat_receipt(env, &session.id, seen),
        }
        let mut args = json!({"session": session.id, "envelope": links::encode_envelope(env)});
        if let Some(socket) = reply_socket {
            args["reply_socket"] = json!(socket);
        }
        // The hub completes this delivery, possibly after this command has its verdict: it binds
        // the proof itself once the message is kept (`hub::handle_control_inner`).
        if let Some(proof) = proof {
            args[PROOF_ARG] = json!(proof);
        }
        let result = |state: ReceiptState, detail: String| Receipt {
            msg_id: env.id.clone(),
            session: session.id.clone(),
            state,
            detail,
        };
        // The hub posting to itself holds the message before the request can be claimed, so a
        // receive of the same id waits for the worker that claims it, which adopts the hold
        // (pulse#852: the first attempt returns at its verdict, before that worker starts).
        let pending = hub::is_hub_process().then(|| {
            let pending = PendingHold::take(&session.id, &env.id);
            args[HANDED_HOLD] = json!(pending.token);
            pending
        });
        let answer = control::call_settling(store, "deliver", args, HUB_VERDICT_WAIT, verdict);
        // Claimed, or perhaps claimed at the last moment: the worker adopts it. Withdrawn, never
        // published or answered (the worker is done): let go.
        let maybe_claimed = answer.as_ref().is_err_and(|e| {
            control::is_accepted(e) || (control::is_unknown_outcome(e) && !control::is_withdrawn(e))
        });
        if let Some(pending) = pending {
            if maybe_claimed {
                pending.hand_off();
            } else {
                drop(pending);
            }
        }
        return match answer {
            Ok(reply) if reply["ok"].as_bool() == Some(true) => result(
                reply["status"]
                    .as_str()
                    .and_then(ReceiptState::parse)
                    .unwrap_or(ReceiptState::Unknown),
                reply["detail"].as_str().unwrap_or("").to_string(),
            ),
            Ok(reply) => result(
                ReceiptState::Unknown,
                reply["error"]
                    .as_str()
                    .map_or_else(|| brand::branded("@product@ refused"), str::to_string),
            ),
            // The hub took the request and is still pushing it (an idle Desktop chat being
            // woken, a slow chat): the hub delivers it once and, if that fails or it stops
            // first, keeps it in the chat's inbox (`control::settle_unkept`), so the message is
            // queued for the chat, not lost and not yet posted.
            Err(e) if control::is_accepted(&e) => result(ReceiptState::Queued, e),
            Err(e) => result(ReceiptState::Unknown, e),
        };
    }
    if needs_hub {
        let push = || {
            // No hub (the headless server while its chat service, `hub::headless`, is not running,
            // or Chat is off there, which is refused above): a busy chat is reached through the same route a
            // running hub takes, `deliver_claude::deliver_by_hook`: the message goes into the
            // chat's hook inbox of the host app, which the hook hands over at the chat's next prompt, tool
            // call or end of turn, and it is taken back out if the hook has not claimed it
            // within that function's short wait (the roster can say `busy` after the turn ended).
            // The reply route is saved first so the hook's `seen` and `picked-up` receipts
            // reach the sender. A taken-back message falls through to the chat inbox below: one
            // copy only, never also left in the hook inbox, where `<cli> chat inbox` cannot see
            // it and nothing expires it.
            let wanted = deliver_claude::hook_route_wanted(session);
            if wanted
                && save_reply_route_for(store, session, env).is_ok()
                && let Some(r) = deliver_claude::deliver_by_hook(session, env)
            {
                return (
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.id.clone(),
                        ..r
                    },
                    true,
                );
            }
            let how_read = if env.notify {
                brand::branded(
                    "@product@ isn't running here and the chat's hook did not take the message. Kept in the chat inbox: read it with `@cli@ chat inbox`. Notify only: it takes no reply.",
                )
            } else if wanted {
                brand::branded(
                    "@product@ isn't running here and the chat's hook did not claim the message in time (or could not take it). Kept in the chat inbox: read it with `@cli@ chat inbox`, answer with `@cli@ chat reply <id>`.",
                )
            } else {
                brand::branded(
                    "@product@ isn't running here, and a Claude chat takes a message through its @product@ hook only while a turn is running (hook delivery on, hook seen in the last 6 hours). Kept in the chat inbox: read it with `@cli@ chat inbox`.",
                )
            };
            // A held message is read with `<cli> chat inbox` and answered with `<cli> chat
            // reply <id>`: without its reply route that answer fails with "no route for that
            // message id". Best effort: a message whose route cannot be saved is still
            // kept.
            let _ = save_reply_route_for(store, session, env);
            match store.append_inbox(&session.id, env) {
                Ok(_) => (
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.id.clone(),
                        state: ReceiptState::Held,
                        detail: how_read,
                    },
                    true,
                ),
                Err(e) => (
                    Receipt {
                        msg_id: env.id.clone(),
                        session: session.id.clone(),
                        state: ReceiptState::Unknown,
                        detail: format!("could not store the message: {e}"),
                    },
                    false,
                ),
            }
        };
        // The proof is granted to the route only once the message was kept (`proven`).
        return deliver_once(store, &session.id, env, || {
            proven(store, session, env, proof, push())
        });
    }
    deliver_local_via_proven(store, session, env, reply_socket, proof)
}

/// Whether `text` names a chat exactly: `<kind>:<id>` or a bare 36-character uuid.
fn exact_local_id(text: &str) -> Option<&str> {
    let text = text.trim();
    if let Some((kind, id)) = text.split_once(':')
        && (matches!(kind, "claude" | "codex") || codex_hook::valid_hook_harness(kind))
        && !id.is_empty()
    {
        return Some(id);
    }
    let uuid_shaped = text.len() == 36
        && text.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    uuid_shaped.then_some(text)
}

/// The chat `to` names, with its local session when it is on this computer.
/// Exact ids are resolved without asking any link; `<device>:<chat>` and
/// `"<chat> on <device>"` ask only that device's link; everything else (fuzzy
/// titles) falls back to full discovery.
fn resolve_target(
    store: &Store,
    me: &Identity,
    to: &str,
) -> Result<(Peer, Option<LocalSession>), ChatError> {
    resolve_target_routed(store, me, to, None, None).map(|(peer, known, _)| (peer, known))
}

/// The listings a group send resolves every pick against (`resolve_target_routed`): each linked
/// computer is asked once for the whole send, not once per pick (12 picks took 12 s), and the
/// listing of every link waits at most `mesh::PEERS_WAIT`, never an offline link's
/// `REMOTE_TIMEOUT` (60 s), before any delivery starts.
#[derive(Default)]
struct Listings {
    by_link: std::cell::RefCell<Vec<LinkListing>>,
    all: std::cell::RefCell<Option<Vec<links::RemoteChats>>>,
}

/// A link's name and what it answered.
type LinkListing = (String, Result<links::RemoteListing, String>);

impl Listings {
    /// `links::list_chats_or_twin`, asked once per link.
    fn chats_of(&self, store: &Store, link: &links::Link) -> Result<links::RemoteListing, String> {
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
    fn all(&self, store: &Store) -> Vec<links::RemoteChats> {
        if let Some(remotes) = self.all.borrow().as_ref() {
            return remotes.clone();
        }
        let remotes = links::list_all_within(store, Some(mesh::PEERS_WAIT));
        *self.all.borrow_mut() = Some(remotes.clone());
        remotes
    }

    /// `resolve_target` for one pick, against `sessions` and the kept listings.
    fn resolve(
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
    fn peers(&self, store: &Store, me: &Identity, sessions: &[LocalSession]) -> Vec<Peer> {
        roster::merge_with(
            sessions,
            &me.alias,
            &self.all(store),
            &links::live_sessions_elsewhere(store),
        )
    }
}

/// `all_peers` from `sessions`, this computer's chats as already read; with `listings` from the
/// listings kept for this send.
fn peers_in(
    store: &Store,
    me: &Identity,
    listings: Option<&Listings>,
    sessions: &[LocalSession],
) -> Vec<Peer> {
    match listings {
        Some(kept) => kept.peers(store, me, sessions),
        None => roster::merge_with(
            sessions,
            &me.alias,
            &links::list_all_within(store, None),
            &links::live_sessions_elsewhere(store),
        ),
    }
}

/// `resolve_target`, plus the receipt sentence when a name matched several chats and went to the
/// only live one (`roster::resolve_routed`). `listings` keeps what linked computers answered
/// for the next pick of the same send.
fn resolve_target_routed(
    store: &Store,
    me: &Identity,
    to: &str,
    supplied: Option<&[LocalSession]>,
    listings: Option<&Listings>,
) -> Result<(Peer, Option<LocalSession>, Option<String>), ChatError> {
    let scanned = std::cell::LazyCell::new(|| roster::local_sessions(store));
    let sessions = || supplied.unwrap_or_else(|| scanned.as_slice());
    let local_peer = |s: &LocalSession| {
        roster::merge(std::slice::from_ref(s), &me.alias, &[])
            .into_iter()
            .next()
    };
    if let Some((peer, session)) = return_address::target(store, me, to) {
        return Ok((peer, Some(session), None));
    }
    if let Some(id) = exact_local_id(to) {
        let mut found = sessions()
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(id))
            .cloned();
        if found.is_none() {
            found = match roster::resolve_exact_codex(id) {
                Ok(session) => session,
                Err(DiscoveryError::NoSource) => None,
                Err(e) => {
                    return Err(ChatError::Delivery(format!(
                        "couldn't look up the Codex chat \"{id}\": {e}"
                    )));
                }
            };
        }
        if found.is_none() {
            found = roster::resolve_exact_hook(store, id);
        }
        if let Some(session) = found {
            // A Claude Desktop chat whose process runs on another computer has a local row that
            // is not live; when a linked computer lists that session live, the message goes
            // there, never to the dead local row. Decided from the kept listings, which
            // ask no computer; the full listing then finds the live row.
            if session.kind == "claude"
                && session.liveness != "live"
                && links::live_sessions_elsewhere(store).contains(session.id.as_str())
                && let Some(peer) = peers_in(store, me, listings, sessions())
                    .into_iter()
                    .find(|p| !p.local && p.session == session.id)
            {
                return Ok((peer, None, None));
            }
            if let Some(peer) = local_peer(&session) {
                return Ok((peer, Some(session), None));
            }
        }
    }
    // (device as typed, text before it, text after it): the device may be typed as a link's name
    // or as the name that computer reports for itself, and is restated as the link's name.
    let mut devices: Vec<(String, String, String)> = to
        .match_indices(':')
        .map(|(i, _)| (to[..i].to_string(), String::new(), to[i..].to_string()))
        .collect();
    if let Some((head, device)) = to.rsplit_once(" on ") {
        devices.push((
            device.trim().to_string(),
            format!("{head} on "),
            String::new(),
        ));
    }
    // A fully qualified local address needs no remote roster. In particular, an offline
    // link must not delay a send between two chats on this computer.
    let local_query = match to.rsplit_once(" on ") {
        Some((_, device)) if device.trim().eq_ignore_ascii_case(&me.alias) => Some(to),
        Some(_) => None,
        None => to.split_once(':').and_then(|(device, session)| {
            device.eq_ignore_ascii_case(&me.alias).then_some(session)
        }),
    };
    if let Some(query) = local_query {
        let sessions = sessions();
        let peers = local_peers_from(store, me, sessions);
        let (peer, note) = roster::resolve_routed(&peers, query)?;
        let known = sessions
            .iter()
            .find(|session| session.id == peer.session)
            .cloned();
        return Ok((peer, known, note));
    }
    // The link a name pointed at, and the target restated in that link's name. Once a name
    // pointed at a link, nothing on another computer may answer for it.
    let mut named: Option<(String, String)> = None;
    for (device, before, after) in devices {
        let Some(link) = links::find(store, &device) else {
            continue;
        };
        let query = format!("{before}{}{after}", link.device);
        named = Some((link.device.clone(), query.clone()));
        let listing = match listings {
            Some(kept) => kept.chats_of(store, &link),
            None => links::list_chats_or_twin(store, &link),
        };
        if let Err(e) = &listing
            && to.contains(':')
            && !to.contains(" on ")
        {
            return Err(ChatError::Delivery(e.clone()));
        }
        let remote = [links::RemoteChats {
            link,
            listing,
            cached: None,
        }];
        let peers = roster::merge(&[], &me.alias, &remote);
        match roster::resolve_routed(&peers, &query) {
            Ok((peer, note)) => return Ok((peer, None, note)),
            // Two chats answer to the name there: say so, never fall back to a wider search.
            Err(e @ (ChatError::Invalid(_) | ChatError::Ambiguous { .. })) => return Err(e),
            Err(_) => {}
        }
    }
    let sessions = sessions();
    // A bare local title still needs the other rosters for duplicate-name protection. Give
    // that read the peers-listing deadline. Keep full transport waits for remote-only lookups.
    let local_title = named.is_none()
        && sessions
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(to.trim()));
    let wait = local_title.then_some(mesh::PEERS_WAIT);
    let remotes = match listings {
        Some(kept) => kept.all(store),
        None => links::list_all_within(store, wait),
    };
    let peers = roster::merge_with(
        sessions,
        &me.alias,
        &remotes,
        &links::live_sessions_elsewhere(store),
    );
    let query = named.as_ref().map_or(to, |(_, query)| query.as_str());
    let (peer, note) = roster::resolve_routed(&peers, query)?;
    // The peer must be on the computer the name pointed at, under whichever of its names the
    // listing used (the device link's name, its ssh twin's, or the name it reports, #500).
    if let Some((link, _)) = &named
        && !peer.device.eq_ignore_ascii_case(link)
        && !links::find(store, &peer.device).is_some_and(|l| l.device.eq_ignore_ascii_case(link))
    {
        return Err(ChatError::NotFound(to.to_string()));
    }
    let known = if peer.local {
        sessions.iter().find(|s| s.id == peer.session).cloned()
    } else {
        None
    };
    Ok((peer, known, note))
}

/// The chat `to` names (as `send` resolves it), without its local session.
pub fn resolve_peer(store: &Store, me: &Identity, to: &str) -> Result<Peer, ChatError> {
    resolve_target(store, me, to).map(|(peer, _)| peer)
}

/// The address a reply to a message goes to. A sender on this computer is addressed by
/// its chat id. A sender elsewhere named itself (its own hostname), which can differ from
/// the name this computer's link to it carries, so the link is found by that name (any
/// letter case) and otherwise by asking every link which one reports the sender's chat.
/// Exactly one link must report it; the sender's identity stays unverified either way.
pub fn reply_address(
    store: &Store,
    me: &Identity,
    from_device: &str,
    from_session: &str,
) -> Result<String, String> {
    if from_device == me.alias {
        return Ok(from_session.to_string());
    }
    if let Some(link) = links::find(store, from_device) {
        return Ok(format!("{}:{}", link.device, from_session));
    }
    let mut matches: Vec<String> = Vec::new();
    let mut unreachable: Vec<String> = Vec::new();
    for remote in links::list_all(store) {
        match &remote.listing {
            Ok(listing) if listing.chats.iter().any(|c| c.session == from_session) => {
                matches.push(remote.link.device.clone());
            }
            Ok(_) => {}
            Err(_) => unreachable.push(remote.link.device.clone()),
        }
    }
    match matches.as_slice() {
        [device] => Ok(format!("{device}:{from_session}")),
        [] => {
            let mut text = brand::branded(&format!(
                "no link is named \"{from_device}\" and no linked computer lists chat {from_session}; \
                 check `@cli@ chat peers` and `@cli@ chat link`"
            ));
            if !unreachable.is_empty() {
                text.push_str(&format!(" (not reachable: {})", unreachable.join(", ")));
            }
            Err(text)
        }
        many => Err(format!(
            "more than one link lists chat {from_session} (the sender calls itself \
             \"{from_device}\"): {}; send to \"<chat> on <link>\" instead",
            many.join(", ")
        )),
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
    fn label(&self) -> String {
        match self {
            Pick::Chat(to) => to.clone(),
            Pick::All => "all chats".to_string(),
            Pick::Device(device) => format!("chats on {device}"),
            Pick::Kind(kind) => format!("{kind} chats"),
        }
    }
}

/// A peer that is only a name, for a receipt with no chat behind it.
fn placeholder(label: &str, alias: &str) -> Peer {
    Peer {
        id: label.to_string(),
        session: label.to_string(),
        name: label.to_string(),
        display: label.to_string(),
        device: alias.to_string(),
        device_alias: alias.to_string(),
        local: true,
        kind: String::new(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
    }
}

/// The reserved session id of this computer's QA inbox (`send --self`, `inbox --self`). It is
/// no chat: no roster lists it, and its inbox is kept in the same folder as every chat inbox.
pub const SELF_SESSION: &str = "qa-self";

/// The kind of the QA inbox's peer; no chat has it.
pub const SELF_KIND: &str = "qa-self";

/// The QA inbox as the recipient of a send.
fn self_peer(alias: &str) -> Peer {
    Peer {
        id: SELF_SESSION.to_string(),
        session: SELF_SESSION.to_string(),
        kind: SELF_KIND.to_string(),
        status: "idle".to_string(),
        liveness: "live".to_string(),
        ..placeholder(&format!("QA inbox on {alias}"), alias)
    }
}

fn is_self_peer(peer: &Peer) -> bool {
    peer.local && peer.session == SELF_SESSION && peer.kind == SELF_KIND
}

/// The last hand-off of a send to the QA inbox: the message is written to it, once per id, and
/// the receipt is `delivered` only when that write succeeded. No chat receives it.
fn deliver_self(store: &Store, env: &Envelope) -> Receipt {
    deliver_once(store, SELF_SESSION, env, || {
        match store.append_inbox(SELF_SESSION, env) {
            Ok(_) => (
                Receipt {
                    msg_id: env.id.clone(),
                    session: SELF_SESSION.to_string(),
                    ..Receipt::delivered(brand::branded(
                        "Written to this computer's QA inbox; no chat received it. Read it with `@cli@ chat inbox --self`.",
                    ))
                },
                true,
            ),
            Err(e) => (
                Receipt::unknown(format!("could not store the message in the QA inbox: {e}")),
                false,
            ),
        }
    })
}

/// `send --self`: the send path of `send_text_routed` with the QA inbox as the one recipient.
/// The envelope is built, limited, stamped, traced and receipted as for a chat; only the final
/// hand-off differs (`deliver_self`). Refused while Chat is off here.
pub fn send_self_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let peer = self_peer(&me.alias);
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: peer,
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        send_to_peer(
            store,
            me,
            from,
            peer,
            None,
            Outgoing {
                text,
                notify: false,
                attachment: None,
                id,
            },
            Within::standard(),
        )
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}

/// The receipt for a send that never reached its chat (the target did not resolve, or the
/// delivery failed before a receipt came back).
pub fn failed_traced(label: &str, alias: &str, error: &ChatError, id: &str) -> SendOutcome {
    let mut outcome = failed(label, alias, error);
    outcome.msg_id = id.to_string();
    outcome
}

pub fn failed(label: &str, alias: &str, error: &ChatError) -> SendOutcome {
    let status = match error {
        ChatError::NotFound(_)
        | ChatError::Invalid(_)
        | ChatError::Ambiguous { .. }
        | ChatError::Stale(_) => ReceiptState::Refused,
        _ => ReceiptState::Unknown,
    };
    SendOutcome {
        msg_id: String::new(),
        to: placeholder(label, alias),
        status: status.as_str().to_string(),
        detail: error.to_string(),
    }
}

/// Whether a chat is in a group selection (never a named chat, never a stale one).
fn in_group(pick: &Pick, peer: &Peer) -> bool {
    if peer.liveness == "stale" {
        return false;
    }
    match pick {
        Pick::All => true,
        Pick::Device(device) => {
            peer.device.eq_ignore_ascii_case(device)
                || peer.device_alias.eq_ignore_ascii_case(device)
        }
        Pick::Kind(kind) => peer.kind == *kind,
        Pick::Chat(_) => false,
    }
}

/// Send `text` from `from` to the chat `to` names. A chat on this computer
/// gets it at once; a chat on a linked computer gets it over ssh, and this
/// waits for that computer's receipt. Refused while Chat is off here.
pub fn send_text(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_traced(store, me, from, to, text, &new_trace_id())
}

/// `send_text` as the `send` command routes it (#627): a chat whose last activity is older than
/// 6 hours, or whose liveness is stale outside the recent idle Codex queue route, is refused (`ChatError::Stale`) unless `even_if_stale`;
/// the receipt names the chat it went to. `reply` and other exact-address callers use `send_text`.
pub fn send_text_checked(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        Some(even_if_stale),
        None,
        &new_trace_id(),
        None,
    )
}

/// Send using the same local roster that identified the CLI caller.
pub fn send_text_checked_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        Some(even_if_stale),
        Some(sessions),
        &new_trace_id(),
        None,
    )
}

/// Stable, payload-free failure codes for outbound timing outcomes.
pub fn trace_error_code(error: &ChatError) -> &'static str {
    match error {
        ChatError::Unsupported(_) => "unsupported",
        ChatError::NotFound(_) => "not_found",
        ChatError::Invalid(_) => "invalid",
        ChatError::Ambiguous { .. } => "ambiguous_recipient",
        ChatError::Stale(_) => "stale_recipient",
        ChatError::Io(_) => "io_error",
        ChatError::Delivery(_) => "delivery_error",
        ChatError::SessionGone(_) => "session_gone",
        ChatError::AuthRejected(_) => "auth_rejected",
    }
}

/// Allocate before discovery so an in-flight send is visible to trace latest.
pub fn new_trace_id() -> String {
    rightkit_logs::identity::random_uuid()
}

/// Trace a bounded operation without recording payloads or error details.
pub fn trace_result<T, E>(
    store: &Store,
    id: &str,
    stage: &'static str,
    work: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let span = trace::start(store, id, stage);
    let result = work();
    span.finish(if result.is_ok() { "ok" } else { "error" });
    result
}

/// `send_text` against this computer's chats as the caller already has them (the hub's snapshot,
/// `serve::chat_send`): the target, the sender's harness and the delivery come from `sessions`,
/// with no sweep of the chat folders. An exact id the list lacks (a chat newer than the snapshot,
/// or no snapshot yet) is looked up on its own (`roster::local_session_by_id_within`), whatever
/// its kind; a lookup past its wait is a delivery error ("send it again"), never "not found".
pub fn send_text_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_from_roster(store, me, from, to, text, false, sessions)
}

/// `send_text_from_roster`, with the notify-only mark when `notify`.
pub(crate) fn send_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    notify: bool,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    let extended: Vec<LocalSession>;
    let mut sessions = sessions;
    if let Some(id) = exact_local_id(to)
        && !sessions.iter().any(|s| s.id.eq_ignore_ascii_case(id))
    {
        match roster::local_session_by_id_within(store, id, roster::LOOKUP_WAIT) {
            Ok(Some(found)) if found.id.eq_ignore_ascii_case(id) => {
                extended = sessions.iter().cloned().chain([found]).collect();
                sessions = &extended;
            }
            Ok(_) => {}
            Err(roster::LookupTimedOut) => {
                return Err(ChatError::Delivery(format!(
                    "couldn't look up the chat \"{id}\" on this computer in time; send it again"
                )));
            }
        }
    }
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        notify,
        None,
        Some(sessions),
        &new_trace_id(),
        None,
    )
}

pub fn send_text_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(store, me, from, to, text, false, None, None, id, None)
}

/// The `reply` command's send to a chat on this computer, after the command proved the reply
/// context (the route of the delivered message `answering`, and that the caller is the chat that
/// received it). Only this entry may keep a reply for a chat that no process runs
/// (`offline_claude_reply_target`), and it re-checks the route of exactly `answering`. A public
/// helper, a file reply and an ordinary send never reach that fallback.
fn send_local_reply_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    id: &str,
    answering: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        None,
        None,
        id,
        Some(answering),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn send_text_checked_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
    sessions: &[LocalSession],
    id: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        text,
        false,
        Some(even_if_stale),
        Some(sessions),
        id,
        None,
    )
}

/// A notify-only message: its text, its id, and whether it may go to a stale chat.
pub struct Notice<'a> {
    pub text: &'a str,
    pub id: &'a str,
    pub even_if_stale: bool,
}

/// A notify-only send (`send --notify`), routed as `send_text_checked_from_roster_traced`.
pub fn send_notify_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    notice: Notice<'_>,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_text_routed(
        store,
        me,
        from,
        to,
        notice.text,
        true,
        Some(notice.even_if_stale),
        Some(sessions),
        notice.id,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn send_text_routed(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    notify: bool,
    // None: no stale check and no naming (reply, phone, gateway). Some(flag): `send`.
    stale: Option<bool>,
    sessions: Option<&[LocalSession]>,
    id: &str,
    // The id of the delivered message a `reply` answers, once the command proved its context; the
    // only way to the offline fallback. None for every other send.
    answering: Option<&str>,
) -> Result<SendOutcome, ChatError> {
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
const OFFLINE_SCAN_ENTRIES: usize = 16_384;
/// Longest the offline-reply proofs may run in all; a slow disk past it refuses the reply.
const OFFLINE_SCAN_WAIT: Duration = Duration::from_secs(3);
/// Largest Claude registry file the liveness proof reads; a bigger one proves nothing.
const OFFLINE_REGISTRY_MAX_BYTES: u64 = 1024 * 1024;

/// What one offline-reply proof may spend: a count of directory entries and an elapsed deadline.
struct ScanBudget {
    until: std::time::Instant,
    left: usize,
}

impl ScanBudget {
    fn new() -> ScanBudget {
        ScanBudget {
            until: std::time::Instant::now() + OFFLINE_SCAN_WAIT,
            left: OFFLINE_SCAN_ENTRIES,
        }
    }

    /// Account for one more entry; `false` once the cap is spent or the deadline has passed, and
    /// the proof is then unavailable.
    fn spend(&mut self) -> bool {
        if self.left == 0 || std::time::Instant::now() >= self.until {
            return false;
        }
        self.left -= 1;
        true
    }
}

/// Whether `meta` (from `symlink_metadata`) describes something that is not a link: no symbolic
/// link and, on Windows, no junction or other reparse point.
fn not_a_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink()
}

/// How a folder named in the offline-reply proofs looks on disk: a plain folder, absent, or
/// anything else (a link, a file, an unreadable one), which proves nothing.
enum PlainDir {
    Plain,
    Absent,
    Unusable,
}

fn plain_dir(path: &std::path::Path) -> PlainDir {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && not_a_link(&meta) => PlainDir::Plain,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PlainDir::Absent,
        _ => PlainDir::Unusable,
    }
}

/// `plain_dir` for `path` and every folder above it: `Plain` only when each of them is a plain
/// folder, so no link or junction anywhere in the path can lead a scan out of the folder it
/// names. `Absent` when one is missing (nothing below it exists), and `Unusable` for a link, a
/// file, an unreadable folder or a `..` component. The root and the drive prefix are not folders
/// to read and are skipped.
fn plain_ancestry(path: &std::path::Path) -> PlainDir {
    use std::path::Component;
    let mut walked = std::path::PathBuf::new();
    for part in path.components() {
        walked.push(part.as_os_str());
        match part {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return PlainDir::Unusable,
            Component::Normal(_) => match plain_dir(&walked) {
                PlainDir::Plain => {}
                other => return other,
            },
        }
    }
    PlainDir::Plain
}

/// Whether the process `pid` is listed (running, or not shown to be gone) by the process table.
/// A table that cannot be read says it is listed.
fn process_listed(pid: u32) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return true;
    };
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[target]), true);
    system.process(target).is_some()
}

/// Most config folders (the account's, each profile's two and the hand-listed ones) the
/// offline-reply proofs read.
const OFFLINE_CONFIGS_MAX: usize = 64;

/// The account's own home folder. A unit test gets an empty scratch folder instead, so none of them
/// reads this computer's chats, its Codex queue or its Claude Desktop folders.
#[cfg(not(test))]
pub(crate) fn account_home() -> std::path::PathBuf {
    rightkit_app_host::account_home()
}

#[cfg(test)]
pub(crate) fn account_home() -> std::path::PathBuf {
    let home = std::env::temp_dir().join("rk-chat-test-home");
    std::fs::create_dir_all(&home).expect("a scratch home");
    home
}

/// The folder the environment variable `name` names, when it is set. A unit test takes only one inside
/// the temp folder: a variable of the shell that runs the tests can name the user's real folder.
pub(crate) fn env_folder(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .filter(|v| !cfg!(test) || std::path::Path::new(v).starts_with(std::env::temp_dir()))
}

/// `%APPDATA%` of the account; in a unit test, a folder of the scratch home.
#[cfg(windows)]
pub(crate) fn app_data_folder() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return Some(account_home().join("AppData").join("Roaming"));
    }
    rightkit_app_host::env_var("APPDATA").map(std::path::PathBuf::from)
}

/// The Claude config folders the offline-reply proofs read, and no others: the account's own
/// `.claude`, and, while `claudeProfiles` is on, `<account home>/ClaudeProfiles/<profile>/.claude`
/// and `.../claude-config` for each profile folder (a plain folder, never a link) and the folders
/// the host app's policy lists in `claudeHomes`. Nothing comes from the environment or from a
/// running process. `None` (the proof is unavailable) when the profiles folder or a profile
/// folder is a link or unreadable, or more than `OFFLINE_CONFIGS_MAX` folders or `budget` are
/// spent; each folder is checked again where it is read.
fn offline_claude_configs(
    store: &Store,
    budget: &mut ScanBudget,
) -> Option<Vec<std::path::PathBuf>> {
    let account = crate::chat::account_home();
    let mut configs = vec![account.join(".claude")];
    if store.claude_profiles() {
        let profiles = account.join("ClaudeProfiles");
        match plain_dir(&profiles) {
            PlainDir::Plain => {
                for entry in std::fs::read_dir(&profiles).ok()? {
                    let folder = entry.ok()?.path();
                    if !budget.spend() || configs.len() >= OFFLINE_CONFIGS_MAX {
                        return None;
                    }
                    let meta = std::fs::symlink_metadata(&folder).ok()?;
                    if !not_a_link(&meta) {
                        return None;
                    }
                    if meta.is_dir() {
                        configs.push(folder.join(".claude"));
                        configs.push(folder.join("claude-config"));
                    }
                }
            }
            PlainDir::Absent => {}
            PlainDir::Unusable => return None,
        }
        // A policy file that is unreadable, oversized or lists too many folders makes the proof
        // unavailable; it is never read whole or cut short. A listed folder with a link or
        // junction anywhere in its path (any ancestor, not only its last name) makes it
        // unavailable too: a scan below it could otherwise leave the folder it names.
        for home in store
            .claude_homes_bounded(OFFLINE_CONFIGS_MAX)?
            .into_iter()
            .filter(|home| home.is_absolute())
        {
            if matches!(plain_ancestry(&home), PlainDir::Unusable) {
                return None;
            }
            configs.push(home);
        }
    }
    configs.sort();
    configs.dedup();
    (configs.len() <= OFFLINE_CONFIGS_MAX).then_some(configs)
}

/// Whether the process `pid` is proven gone: no such process, or the pid now has another start
/// than `start` (compared as `deliver_claude::start_check` does). A pid of zero or one that is
/// no process id, a process that runs, a start that cannot be compared (always on Linux) and a
/// process table that cannot be read prove nothing (`false`).
fn claude_process_gone(
    pid: u32,
    start: Option<&str>,
    domain: Option<&str>,
    running: &dyn Fn(u32) -> bool,
) -> bool {
    if pid == 0 || i32::try_from(pid).is_err() {
        return false;
    }
    if !running(pid) && !process_listed(pid) {
        return true;
    }
    // The pid now belongs to another process: the chat's own is gone.
    matches!(
        deliver_claude::start_check(pid, start, domain),
        Some(Ok(gap)) if gap > 2.0
    )
}

/// Whether no process runs the Claude session `id` for this account. It needs the positive proof
/// first: `sender`, the process the chat ran in when it sent the delivered message (kept with that
/// message's route), is gone (`claude_process_gone`). A missing registry file is never that proof:
/// Claude deletes its file on exit, so only the route's own record can say which process ended.
/// Then every registry file naming the session (`sessionId` or `hostSessionId`) in `configs`
/// (`<config>/sessions/*.json`, the files a running Claude writes) must belong to a process that
/// is gone as well, so a resumed session that runs under a new pid keeps the reply refused. A
/// running process, a pid that is missing or zero, a start that cannot be compared, a registry
/// folder or file that is a link, unreadable, unparsable or oversized, and a scan past `budget`
/// all leave it unproven (`false`): the reply stays refused.
fn no_live_claude_process(
    id: &str,
    sender: &store::SenderProcess,
    configs: &[std::path::PathBuf],
    budget: &mut ScanBudget,
) -> bool {
    let running = roster::live_pids();
    if !claude_process_gone(
        sender.pid,
        Some(sender.start.as_str()),
        sender.domain.as_deref(),
        &running,
    ) {
        return false;
    }
    registered_processes_gone(id, configs, budget, &running)
}

/// Whether every registry file in `configs` naming the session `id` belongs to a process that is
/// gone. Anything that cannot be read or compared is `false`.
fn registered_processes_gone(
    id: &str,
    configs: &[std::path::PathBuf],
    budget: &mut ScanBudget,
    running: &dyn Fn(u32) -> bool,
) -> bool {
    use std::io::Read;
    for dir in configs.iter().map(|config| config.join("sessions")) {
        match plain_dir(&dir) {
            PlainDir::Plain => {}
            PlainDir::Absent => continue,
            PlainDir::Unusable => return false,
        }
        let Ok(listing) = std::fs::read_dir(&dir) else {
            return false;
        };
        for entry in listing {
            let Ok(entry) = entry else {
                return false;
            };
            if !budget.spend() {
                return false;
            }
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                return false;
            };
            if !meta.is_file() || !not_a_link(&meta) || meta.len() > OFFLINE_REGISTRY_MAX_BYTES {
                return false;
            }
            let mut bytes = Vec::new();
            let read = std::fs::File::open(&path).and_then(|file| {
                file.take(OFFLINE_REGISTRY_MAX_BYTES + 1)
                    .read_to_end(&mut bytes)
            });
            // One byte past the limit was allowed: reading it means the file is oversized.
            if !read.is_ok_and(|n| u64::try_from(n).is_ok_and(|n| n <= OFFLINE_REGISTRY_MAX_BYTES))
            {
                return false;
            }
            let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
                return false;
            };
            let names = ["sessionId", "hostSessionId"]
                .iter()
                .any(|key| value.get(*key).and_then(serde_json::Value::as_str) == Some(id));
            if !names {
                continue;
            }
            let Some(pid) = value
                .get("pid")
                .and_then(serde_json::Value::as_u64)
                .and_then(|pid| u32::try_from(pid).ok())
            else {
                return false;
            };
            let recorded = registry_start(&value);
            let domain = deliver_claude::text_of(&value["pidDomain"]);
            if !claude_process_gone(pid, recorded.as_deref(), domain.as_deref(), running) {
                return false;
            }
        }
    }
    true
}

/// Whether exactly one Claude transcript (`<config dir>/projects/<folder>/<id>.jsonl`, a regular
/// non-empty file) exists for the session `id` across `configs` (`offline_claude_configs`): the
/// proof that the session exists on this computer though no process runs it. `id` is a checked
/// uuid (`offline_claude_reply_target`), so it carries no path component. A config folder, its
/// `projects` folder, a project folder or the transcript that is a link (a symbolic link, or a
/// junction on Windows), two copies (an ambiguous identity), an unreadable folder and a scan past
/// `budget` all prove nothing.
fn lone_claude_transcript(
    id: &str,
    configs: &[std::path::PathBuf],
    budget: &mut ScanBudget,
) -> Option<std::path::PathBuf> {
    let name = format!("{id}.jsonl");
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    for config in configs {
        match plain_dir(config) {
            PlainDir::Plain => {}
            PlainDir::Absent => continue,
            PlainDir::Unusable => return None,
        }
        let projects = config.join("projects");
        match plain_dir(&projects) {
            PlainDir::Plain => {}
            PlainDir::Absent => continue,
            PlainDir::Unusable => return None,
        }
        let Ok(listing) = std::fs::read_dir(&projects) else {
            return None;
        };
        for entry in listing {
            let Ok(entry) = entry else {
                return None;
            };
            if !budget.spend() {
                return None;
            }
            let folder = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&folder) else {
                return None;
            };
            if !not_a_link(&meta) {
                return None;
            }
            if !meta.is_dir() {
                continue;
            }
            let path = folder.join(&name);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if !not_a_link(&meta) => return None,
                Ok(meta) if meta.is_file() && meta.len() > 0 => found.push(path),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
    }
    found.sort();
    found.dedup();
    (found.len() == 1).then(|| found.remove(0))
}

/// When the stopped Claude chat `id` was last active (its one transcript's write time, ms), or
/// `None` when no such chat is proven on this computer or a process still runs it.
fn stopped_claude_chat(store: &Store, id: &str) -> Option<u64> {
    let uuid = id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if !uuid {
        return None;
    }
    let mut budget = ScanBudget::new();
    let configs = offline_claude_configs(store, &mut budget)?;
    let transcript = lone_claude_transcript(id, &configs, &mut budget)?;
    if !registered_processes_gone(id, &configs, &mut budget, &roster::live_pids()) {
        return None;
    }
    let written = std::fs::metadata(transcript).ok()?.modified().ok()?;
    let since = written.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

/// Hand messages kept for stopped chats to those that run again (`sessions`), and drop the
/// expired ones. The hub's delivery pass calls this.
fn release_stopped(store: &Store, sessions: &[LocalSession]) {
    if !store.chat_enabled() {
        return;
    }
    stopped::release(
        store,
        envelope::now_ms(),
        |id| {
            sessions
                .iter()
                .find(|s| s.id == id && s.kind == "claude" && s.liveness != "stale")
                .cloned()
        },
        |session, env| deliver_local_push(store, session, env, None),
    );
}

/// The id of the Claude chat a reply may be kept for while that chat is not running, or `None`
/// (the send stays refused). `answering` is the id of the delivered message the `reply` command
/// answers (`send_local_reply_traced`). All of these must hold: `to` is exactly that chat's id (a
/// bare uuid or `claude:<uuid>`, never a name, device or other harness, and no path component);
/// the caller is a chat proven from its own process (`detected`) and is not that chat; the route
/// saved for exactly the message `answering`, not older than 24 hours, shows that message went to
/// this caller from exactly that chat on this computer (this computer's name and the local sender
/// mark, never a linked or guest computer) and keeps the process that chat ran in when it sent it
/// (`SenderProcess`, proven from its own registry file by the command that sent it); that process
/// has exited and no other process runs the chat (`no_live_claude_process`); and its one
/// transcript is on this computer's disk (`lone_claude_transcript`). Both disk proofs read only
/// the trusted config folders of `offline_claude_configs` and share one bounded budget, and any
/// proof that is unavailable refuses. It widens no authorization: it answers only a chat that
/// wrote to the caller, and a chat found nowhere, or only by its folder or name, gets nothing.
fn offline_claude_reply_target(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    answering: &str,
) -> Option<String> {
    let wanted = to.trim();
    let wanted = wanted.strip_prefix("claude:").unwrap_or(wanted);
    // A bare uuid only: it is also what the transcript file name and the registry compare.
    let uuid_only = wanted.len() == 36 && wanted.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if !from.detected
        || from.id == CLI_CALLER_ID
        || from.id == wanted
        || !uuid_only
        || exact_local_id(wanted) != Some(wanted)
    {
        return None;
    }
    let route = store.reply_route(answering)?;
    let since = envelope::now_ms().saturating_sub(ENVELOPE_MAX_AGE_MS);
    let local_route = route.msg_id == answering
        && route.created_ms >= since
        && route.to_session == from.id
        && route.from_session == wanted
        && route.from_device == me.alias
        && route.mesh_device_id.as_deref() == Some(confirm::LOCAL_SENDER);
    if !local_route {
        return None;
    }
    // No record of the sender's process is no proof that it exited.
    let sender = store.reply_route_sender(answering)?;
    let mut budget = ScanBudget::new();
    let configs = offline_claude_configs(store, &mut budget)?;
    (no_live_claude_process(wanted, &sender, &configs, &mut budget)
        && lone_claude_transcript(wanted, &configs, &mut budget).is_some())
    .then(|| wanted.to_string())
}

/// Keep a reply for the Claude chat `target` (`offline_claude_reply_target`) in that chat's own
/// inbox, once: the envelope is built as every send builds it (`outgoing_envelope`), the message
/// goes through the chat's delivery record (`deliver_once`) and the inbox write under its lock
/// (`Store::append_inbox`), and the receipt is `held` only after that write. The chat reads it
/// with `<cli> chat inbox` once it runs again; nothing is pushed to a process.
fn send_offline_reply(
    store: &Store,
    me: &Identity,
    from: &Caller,
    target: &str,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    let peer = Peer {
        id: target.to_string(),
        session: target.to_string(),
        kind: "claude".to_string(),
        liveness: "stale".to_string(),
        ..placeholder(target, &me.alias)
    };
    let env = outgoing_envelope(store, me, from, &peer, text, None, id, None)?;
    // Only what the reply route stores is read from it: no name, folder or process is claimed.
    let session = LocalSession {
        id: target.to_string(),
        kind: "claude".to_string(),
        name: String::new(),
        cwd: String::new(),
        status: "unknown".to_string(),
        updated_ms: None,
        liveness: "stale".to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: serde_json::Value::Null,
    };
    let delivery = trace::start(store, id, "delivery.local");
    let receipt = deliver_once(store, target, &env, || {
        // The route for `<cli> chat reply <id>` once the chat reads this; best effort, as for any
        // message kept in an inbox, so a route that cannot be saved never loses the message.
        let _ = save_reply_route_for(store, &session, &env);
        match store.append_inbox(target, &env) {
            Ok(_) => (
                Receipt {
                    msg_id: env.id.clone(),
                    session: target.to_string(),
                    ..Receipt::held(brand::branded(
                        "No process runs that chat now, so the reply is kept in its own chat inbox: it reads it with `@cli@ chat inbox` once it is resumed with the same id.",
                    ))
                },
                true,
            ),
            Err(e) => (
                Receipt {
                    msg_id: env.id.clone(),
                    session: target.to_string(),
                    ..Receipt::unknown(format!(
                        "could not store the message in the chat inbox: {e}"
                    ))
                },
                false,
            ),
        }
    });
    delivery.finish(receipt.state.as_str());
    if receipt.state != ReceiptState::Refused {
        store.note_sent(receipt.state.as_str());
    }
    Ok(SendOutcome {
        msg_id: env.id,
        to: peer,
        status: receipt.state.as_str().to_string(),
        detail: receipt.detail,
    })
}

/// Answer the chat `session` on the computer `device`, named exactly by the id a message came
/// from: no title search, no listing. A chat on this computer is addressed as `send_text` does.
/// On a linked computer (found by the link's name or the name it reports, `links::find`) the
/// envelope is delivered by session id even when that computer's chat listing lacks the chat
/// (an idle Desktop chat, #428); the far side resolves it and refuses what it does not have.
pub fn send_reply(
    store: &Store,
    me: &Identity,
    from: &Caller,
    device: &str,
    session: &str,
    text: &str,
) -> Result<SendOutcome, ChatError> {
    send_reply_traced(store, me, from, device, session, text, &new_trace_id())
}

pub fn send_reply_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    device: &str,
    session: &str,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let remote = if device.eq_ignore_ascii_case(&me.alias) {
            None
        } else {
            links::find(store, device)
        };
        let Some(link) = remote else {
            let to = if device.eq_ignore_ascii_case(&me.alias) {
                session.to_string()
            } else {
                format!("{device}:{session}")
            };
            return send_text_traced(store, me, from, &to, text, id);
        };
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(session, &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        send_to_peer(
            store,
            me,
            from,
            reply_peer(&link, session),
            None,
            Outgoing {
                text,
                notify: false,
                attachment: None,
                id,
            },
            Within::standard(),
        )
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}

/// `<link>:<uuid>` for a chat the linked computer does not list: with `--even-if-stale` the send
/// is posted by id, and that computer keeps it if the chat is only stopped.
fn unlisted_linked_chat(store: &Store, to: &str) -> Option<Peer> {
    let (device, session) = to.trim().split_once(':')?;
    let session = session.strip_prefix("claude:").unwrap_or(session);
    let link = links::find(store, device)?;
    (session.len() == 36 && exact_local_id(session) == Some(session))
        .then(|| reply_peer(&link, session))
}

/// The chat `session` on the linked computer `link`, addressed by its id alone (a reply).
fn reply_peer(link: &links::Link, session: &str) -> Peer {
    Peer {
        id: format!("{}:{session}", link.device),
        session: session.to_string(),
        display: format!("{session} on {}", link.device),
        name: session.to_string(),
        device: link.device.clone(),
        device_alias: link.device.clone(),
        local: false,
        kind: String::new(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
    }
}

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

/// Send files and then `text` to a chat on another of the owner's computers. The files go
/// first, through the host app Send over the device link (`transfer` hands them to this computer's
/// engine and waits for them to arrive), tagged with the receiving chat's id from the chat route
/// and a fresh reference; the message then carries that reference, and the receiving host app puts
/// where it saved them in the message's header. A chat on this computer, a computer linked only
/// over ssh, or files that did not arrive are refused and no message is sent.
pub fn send_with_files(
    store: &Store,
    me: &Identity,
    from: &Caller,
    target: FileTarget<'_>,
    text: &str,
    files: &[std::path::PathBuf],
    transfer: &dyn Fn(&FileSendAsk<'_>) -> Result<(), FileSendFailure>,
) -> Result<SendOutcome, ChatError> {
    send_with_files_traced(
        store,
        me,
        from,
        target,
        text,
        files,
        transfer,
        &new_trace_id(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn send_with_files_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    target: FileTarget<'_>,
    text: &str,
    files: &[std::path::PathBuf],
    transfer: &dyn Fn(&FileSendAsk<'_>) -> Result<(), FileSendFailure>,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let label = match &target {
            FileTarget::Named(to) => to.to_string(),
            FileTarget::Reply { device, session } => format!("{device}:{session}"),
        };
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(&label, &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        let peer = trace_result(store, id, "recipient.lookup", || {
            Ok::<_, ChatError>(match target {
                FileTarget::Named(to) => resolve_target(store, me, to)?.0,
                FileTarget::Reply { device, session } => {
                    if device.eq_ignore_ascii_case(&me.alias) {
                        resolve_target(store, me, session)?.0
                    } else {
                        let link = links::find(store, device).ok_or_else(|| {
                            ChatError::NotFound(format!("no link named {device}"))
                        })?;
                        reply_peer(&link, session)
                    }
                }
            })
        })?;
        if peer.local {
            return Err(ChatError::Invalid(
                "--file goes to a chat on another computer; that chat is on this computer, so put \
                the file's path in the message"
                    .to_string(),
            ));
        }
        let link = links::find(store, &peer.device)
            .ok_or_else(|| ChatError::NotFound(format!("no link named {}", peer.device)))?;
        let Some(device_id) = mesh::mesh_id(&link).map(str::to_string) else {
            return Err(ChatError::Invalid(brand::branded(&format!(
                "--file needs the device link to {}; that computer is linked over ssh only (pair it \
                in @product@'s device settings)",
                peer.device
            ))));
        };
        let (paths, bytes) =
            trace_result(store, id, "files.selection", || attachment_paths(files))?;
        let reference = rightkit_logs::identity::random_uuid()
            .replace('-', "")
            .to_ascii_lowercase();
        let attachment = Attachment {
            reference,
            count: u32::try_from(paths.len()).unwrap_or(u32::MAX),
            bytes,
        };
        if !attachment.valid() {
            return Err(ChatError::Invalid(
                "could not make a reference for the files".to_string(),
            ));
        }
        let ask = FileSendAsk {
            device_id: &device_id,
            chat: &peer.session,
            reference: &attachment.reference,
            paths: &paths,
        };
        if let Err(failure) = trace_result(store, id, "files.transfer", || transfer(&ask)) {
            // One line, codes and counts only: never a name or a path.
            sendlog::event(
                rightkit_logs::Level::Warn,
                "chat.attach.failed",
                json!({ "files": paths.len(), "bytes": bytes, "uncertain": failure.uncertain }),
            );
            let (status, detail) = if failure.uncertain {
                (
                    ReceiptState::Unknown,
                    format!(
                        "the files may not have arrived ({}), so the message was not sent; check with \
                        the chat there before sending again",
                        failure.message
                    ),
                )
            } else {
                (
                    ReceiptState::Refused,
                    format!(
                        "the files did not arrive ({}), so the message was not sent",
                        failure.message
                    ),
                )
            };
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: peer,
                status: status.as_str().to_string(),
                detail,
            });
        }
        sendlog::event(
            rightkit_logs::Level::Info,
            "chat.attach.sent",
            json!({ "files": paths.len(), "bytes": bytes }),
        );
        let (file_count, file_bytes) = (attachment.count, attachment.bytes);
        let outcome = send_to_peer(
            store,
            me,
            from,
            peer,
            None,
            Outgoing {
                text,
                notify: false,
                attachment: Some(attachment),
                id,
            },
            Within::standard(),
        )?;
        Ok(with_file_receipt(outcome, file_count, file_bytes))
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}

/// The sender's receipt for a `--file` send: the files were transferred before the message, so a
/// receipt that says only the message's state says nothing about them (#592). The saved path is
/// known only on the receiving computer, so it is not repeated here: the message there names it.
fn with_file_receipt(mut outcome: SendOutcome, files: u32, bytes: u64) -> SendOutcome {
    let state = ReceiptState::parse(&outcome.status).unwrap_or(ReceiptState::Unknown);
    if let Some(line) = file_receipt_line(state, files, bytes) {
        outcome.detail = if outcome.detail.is_empty() {
            line
        } else {
            format!("{} {line}", outcome.detail)
        };
    }
    outcome
}

/// What a `--file` send's receipt adds for a message in `state`: the files are on that computer
/// once the message is delivered, queued or sent there; a held message has not reached its chat
/// yet, so it names where they were saved only once it is delivered. Nothing for a refused,
/// failed or unknown outcome.
fn file_receipt_line(state: ReceiptState, files: u32, bytes: u64) -> Option<String> {
    let line = match state {
        ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Sent => format!(
            "The {files} file(s) ({bytes} bytes) went to that computer ahead of the message; the \
             message there names where they were saved."
        ),
        ReceiptState::Held => format!(
            "The {files} file(s) ({bytes} bytes) are on that computer; the message is held there \
             and names where they were saved once it is delivered."
        ),
        _ => return None,
    };
    Some(brand::branded(&line))
}

/// The files of a `--file` send, checked before anything is sent: each an existing regular file
/// (not a folder), given as an absolute path, no two with the same name (the receiver saves
/// them side by side), at most `ATTACH_FILES_MAX` files and `ATTACH_BYTES_MAX` bytes in all.
fn attachment_paths(files: &[std::path::PathBuf]) -> Result<(Vec<String>, u64), ChatError> {
    if files.is_empty() {
        return Err(ChatError::Invalid("--file needs a file".to_string()));
    }
    if files.len() > ATTACH_FILES_MAX {
        return Err(ChatError::Invalid(format!(
            "at most {ATTACH_FILES_MAX} files per message"
        )));
    }
    let mut paths = Vec::new();
    let mut names = std::collections::HashSet::new();
    let mut bytes: u64 = 0;
    for file in files {
        let path = std::fs::canonicalize(file)
            .map_err(|e| ChatError::Invalid(format!("can't read {}: {e}", file.display())))?;
        let meta = std::fs::metadata(&path)
            .map_err(|e| ChatError::Invalid(format!("can't read {}: {e}", file.display())))?;
        if !meta.is_file() {
            return Err(ChatError::Invalid(format!(
                "{} is not a file (folders are not sent; zip it first)",
                file.display()
            )));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !names.insert(name) {
            return Err(ChatError::Invalid(format!(
                "two files are named {}; rename one",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )));
        }
        bytes = bytes.saturating_add(meta.len());
        paths.push(path.to_string_lossy().into_owned());
    }
    if bytes > ATTACH_BYTES_MAX {
        return Err(ChatError::Invalid(brand::branded(
            "the files are over 2 GiB in all; send them with `@cli@ send` instead",
        )));
    }
    Ok((paths, bytes))
}

/// Header lines that say where this computer saved the files sent ahead of `env`, from
/// this computer's own record of that send (`<state>/agent-files/<reference>.json`, written by
/// the engine when the batch completed), never from the envelope. The record must name the
/// device the device link proved sent the message (`env.mesh`) and the chat it is for; a message
/// that did not come over the device link is not matched. Paths are JSON strings, so a file name
/// cannot end the header. Empty when the message names no files.
pub fn attachment_note(env: &Envelope) -> String {
    let Some(attachment) = env.attachment.as_ref().filter(|a| a.valid()) else {
        return String::new();
    };
    let failed = |why: &str| {
        format!(
            "\n[{}: the sender sent {} file(s), {} bytes, ahead of this message, but {why}]",
            brand::product(),
            attachment.count,
            attachment.bytes
        )
    };
    if env.mesh.is_empty() || env.mesh != env.from.device_id {
        return failed(&brand::branded(
            "the message did not come over the device link, so @product@ could not match it to a \
            received send; ask the sender",
        ));
    }
    let Some(root) = rightkit_app_host::state_root() else {
        return failed(&brand::branded("@product@ could not read its state folder"));
    };
    let record: Option<serde_json::Value> = std::fs::read(
        root.join("agent-files")
            .join(format!("{}.json", attachment.reference)),
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let Some(record) = record else {
        return failed(
            "no completed send with that reference is on this computer (it was refused or did not finish)",
        );
    };
    if record["deviceId"].as_str() != Some(env.mesh.as_str())
        || record["chat"].as_str() != Some(env.to.session.as_str())
    {
        return failed(
            "the send with that reference came from another computer or for another chat",
        );
    }
    let files: Vec<(String, u64)> = record["files"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter_map(|f| {
                    Some((
                        f["path"].as_str()?.to_string(),
                        f["size"].as_u64().unwrap_or(0),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = brand::branded(
        "\n[@product@: files the sender sent ahead of this message, saved on this computer by @product@:",
    );
    for (path, size) in &files {
        let there = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
        out.push_str(&format!(
            "\n{} ({size} bytes){}",
            serde_json::to_string(path).unwrap_or_default(),
            if there { "" } else { " (no longer there)" }
        ));
    }
    if files.len() != attachment.count as usize {
        out.push_str(&format!(
            "\n({} of the {} files the sender named arrived)",
            files.len(),
            attachment.count
        ));
    }
    out.push(']');
    out
}

/// Send `text` from `from` to chats the picks name: one envelope, one message id and one
/// receipt per chat, in order. A named chat that does not resolve gets a `refused` receipt
/// and the rest still go. Group picks reach every chat not known to be stale, never the
/// sending chat itself, and each chat is reached once. More than `FANOUT_LIMIT` chats is
/// refused before anything is sent. Refused while Chat is off here.
pub fn broadcast(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    broadcast_traced(store, me, from, picks, text, &new_trace_id())
}

pub fn broadcast_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
    id: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    broadcast_from_roster_traced(store, me, from, picks, text, None, id)
}

/// `broadcast_traced` against `sessions`, this computer's chats as the caller already read them
/// (the CLI reads them once to prove the sender); `None` reads them here.
pub fn broadcast_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
    sessions: Option<&[LocalSession]>,
    id: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    let message = Outgoing {
        text,
        notify: false,
        attachment: None,
        id,
    };
    broadcast_routed(store, me, from, picks, sessions, message)
}

/// `broadcast_from_roster_traced`, notify-only (`send --notify`).
pub fn broadcast_notify_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
    sessions: Option<&[LocalSession]>,
    id: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    let message = Outgoing {
        text,
        notify: true,
        attachment: None,
        id,
    };
    broadcast_routed(store, me, from, picks, sessions, message)
}

fn broadcast_routed(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    sessions: Option<&[LocalSession]>,
    message: Outgoing<'_>,
) -> Result<Vec<SendOutcome>, ChatError> {
    let Outgoing {
        text, notify, id, ..
    } = message;
    trace::begin(store, id);
    if let Some(off) = chat_off(store, "", "") {
        return Ok(picks
            .iter()
            .map(|pick| SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(&pick.label(), &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail.clone(),
            })
            .collect());
    }
    let mut outcomes: Vec<SendOutcome> = Vec::new();
    let selection = trace::start(store, id, "group.selection");
    let mut targets: Vec<(Peer, Option<LocalSession>, String)> = Vec::new();
    let scanned;
    let sessions: &[LocalSession] = match sessions {
        Some(sessions) => sessions,
        None => {
            scanned = roster::local_sessions(store);
            &scanned
        }
    };
    // Several picks, and any group pick, resolve against one read of this computer's chats and
    // one bounded listing of the linked ones (`Listings`). One `--to` resolves as `send` does.
    let listings = Listings::default();
    let kept = (picks.len() > 1).then_some(&listings);
    let mut members: Option<Vec<Peer>> = None;
    for pick in picks {
        match pick {
            Pick::Chat(to) => {
                let child = new_trace_id();
                trace::mark(store, &child, "group.member", "selected");
                match trace_result(store, &child, "recipient.lookup", || match kept {
                    Some(kept) => kept.resolve(store, me, to, sessions),
                    None => resolve_target_routed(store, me, to, Some(sessions), None)
                        .map(|(peer, known, _)| (peer, known)),
                }) {
                    Ok((peer, known)) => targets.push((peer, known, child)),
                    Err(e) => outcomes.push(failed_traced(to, &me.alias, &e, &child)),
                }
            }
            group => {
                let all = members.get_or_insert_with(|| listings.peers(store, me, sessions));
                for peer in all.iter() {
                    if peer.local && peer.session == from.id {
                        continue;
                    }
                    if in_group(group, peer) {
                        let known = if peer.local {
                            sessions.iter().find(|s| s.id == peer.session).cloned()
                        } else {
                            None
                        };
                        let child = new_trace_id();
                        trace::mark(store, &child, "group.member", "selected");
                        targets.push((peer.clone(), known, child));
                    }
                }
            }
        }
    }
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut plan: Vec<(Peer, Option<LocalSession>, String)> = Vec::new();
    for (peer, known, child) in targets {
        let key = (peer.device.to_lowercase(), peer.session.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        plan.push((peer, known, child));
    }
    let total = plan.len() + outcomes.len();
    if total == 0 {
        return Err(ChatError::NotFound("those targets".into()));
    }
    if total > FANOUT_LIMIT {
        return Err(ChatError::Invalid(format!(
            "those targets are {total} chats; one send reaches at most {FANOUT_LIMIT}, so narrow them"
        )));
    }
    selection.finish("ok");
    // One chat's slow verdict must not hold the others: with more than one, each waits
    // `GROUP_VERDICT_WAIT` and they run side by side, so the send takes about as long as its
    // slowest chat, not the sum.
    let verdict = if plan.len() > 1 {
        GROUP_VERDICT_WAIT
    } else {
        HUB_VERDICT_WAIT
    };
    for (_, _, child) in &plan {
        trace::begin(store, child);
        trace::mark(store, child, "group.parent", id);
        trace::mark(store, id, "group.child", child);
    }
    let from_chat = FromChat::read(store, me, from, Some(sessions));
    let from_chat = &from_chat;
    let sent = run_bounded(plan, GROUP_SENDS_AT_ONCE, |(peer, known, child)| {
        let label = peer.display.clone();
        let sending = trace::start(store, &child, "sender.send");
        let result = send_to_peer(
            store,
            me,
            from,
            peer,
            known,
            Outgoing {
                text,
                notify,
                attachment: None,
                id: &child,
            },
            Within {
                verdict,
                from_chat: Some(from_chat),
                even_if_stale: false,
            },
        );
        sending.finish(match &result {
            Ok(outcome) => ReceiptState::parse(&outcome.status)
                .unwrap_or(ReceiptState::Unknown)
                .as_str(),
            Err(error) => trace_error_code(error),
        });
        match result {
            Ok(outcome) => outcome,
            Err(e) => failed_traced(&label, &me.alias, &e, &child),
        }
    });
    outcomes.extend(sent);
    Ok(outcomes)
}

/// The most deliveries of one group send that run at once.
const GROUP_SENDS_AT_ONCE: usize = 16;
const _: () = assert!(GROUP_SENDS_AT_ONCE > 1 && GROUP_SENDS_AT_ONCE <= FANOUT_LIMIT);

/// `run` over every item, on at most `limit` threads at once; the results in `items`' order.
fn run_bounded<T, R, F>(items: Vec<T>, limit: usize, run: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    let total = items.len();
    let queue = std::sync::Mutex::new(items.into_iter().enumerate());
    let done: std::sync::Mutex<Vec<Option<R>>> =
        std::sync::Mutex::new((0..total).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..limit.clamp(1, total.max(1)) {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap_or_else(|p| p.into_inner()).next();
                    let Some((index, item)) = next else {
                        break;
                    };
                    let result = run(item);
                    done.lock().unwrap_or_else(|p| p.into_inner())[index] = Some(result);
                }
            });
        }
    });
    done.into_inner()
        .unwrap_or_else(|p| p.into_inner())
        .into_iter()
        .flatten()
        .collect()
}

/// How long a send waits at most for a chat here once the hub has the message, and the sender's
/// harness and stamp when the caller already read them for the whole send (`None` reads them
/// per send).
#[derive(Clone, Copy)]
struct Within<'a> {
    verdict: Duration,
    from_chat: Option<&'a FromChat>,
    even_if_stale: bool,
}

impl Within<'static> {
    fn standard() -> Self {
        Within {
            verdict: HUB_VERDICT_WAIT,
            from_chat: None,
            even_if_stale: false,
        }
    }
}

/// The envelope of one send from `from` to `peer`, as every send builds it: the sender's name,
/// harness and device, the stamped user words of a proven chat (#191) and the verified mark. A
/// chat never sends to itself. `from_chat` is what the caller already read for the whole send
/// (`None` reads it).
#[allow(clippy::too_many_arguments)]
fn outgoing_envelope(
    store: &Store,
    me: &Identity,
    from: &Caller,
    peer: &Peer,
    text: &str,
    attachment: Option<Attachment>,
    id: &str,
    from_chat: Option<&FromChat>,
) -> Result<Envelope, ChatError> {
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
struct Outgoing<'a> {
    text: &'a str,
    /// No reply expected (`Envelope::notify`).
    notify: bool,
    attachment: Option<Attachment>,
    id: &'a str,
}

/// Send `outgoing` to a chat already resolved to `peer` (with its local session when it is on this
/// computer): one envelope, one receipt.
fn send_to_peer(
    store: &Store,
    me: &Identity,
    from: &Caller,
    peer: Peer,
    known: Option<LocalSession>,
    outgoing: Outgoing<'_>,
    within: Within<'_>,
) -> Result<SendOutcome, ChatError> {
    let Outgoing {
        text,
        notify,
        attachment,
        id,
    } = outgoing;
    let Within {
        verdict,
        from_chat,
        even_if_stale,
    } = within;
    let mut env = outgoing_envelope(store, me, from, &peer, text, attachment, id, from_chat)?;
    env.even_if_stale = even_if_stale;
    env.notify = notify;
    if notify && let Some(detail) = notify_refusal(store, &peer) {
        return Ok(SendOutcome {
            msg_id: env.id,
            to: peer,
            status: ReceiptState::Unsupported.as_str().to_string(),
            detail,
        });
    }
    if is_self_peer(&peer) {
        let delivery = trace::start(store, id, "delivery.local");
        let receipt = deliver_self(store, &env);
        delivery.finish(receipt.state.as_str());
        return Ok(SendOutcome {
            msg_id: env.id,
            to: peer,
            status: receipt.state.as_str().to_string(),
            detail: receipt.detail,
        });
    }
    if peer.local {
        let session = match known {
            Some(session) => session,
            None => roster::local_sessions(store)
                .into_iter()
                .find(|s| s.id == peer.session)
                .ok_or_else(|| ChatError::NotFound(peer.display.clone()))?,
        };
        let delivery = trace::start(store, id, "delivery.local");
        // This command's own proof of its sending chat goes with the delivery; whichever process
        // completes it (the hub, for a Claude chat) binds it once the message is kept.
        // A group send read the proof where the caller was proved (`FromChat`).
        let proof = from_chat
            .and_then(|chat| chat.sender.clone())
            .filter(|_| env.verified && env.from.session == from.id)
            .or_else(|| local_sender_proof(&env));
        let receipt = deliver_here_within(
            store,
            &session,
            &env,
            from.reply_socket.as_deref(),
            verdict,
            proof.as_ref(),
        );
        delivery.finish(receipt.state.as_str());
        if receipt.state != ReceiptState::Refused {
            store.note_sent(receipt.state.as_str());
        }
        return Ok(SendOutcome {
            msg_id: env.id,
            to: peer,
            status: receipt.state.as_str().to_string(),
            detail: receipt.detail,
        });
    }
    let link = links::find(store, &peer.device)
        .ok_or_else(|| ChatError::NotFound(format!("no link named {}", peer.device)))?;
    trace::remote(store, id, &link.device);
    let delivery = trace::start(store, id, "delivery.remote");
    let env = seal(store, &link, env);
    let started = std::time::Instant::now();
    // One chat of a group send asks the other computer for the same short verdict wait.
    let (posted, trace) = if group_verdict(verdict) {
        links::post_traced_within(store, &link, &env, verdict)
    } else {
        links::post_traced_in(store, &link, &env)
    };
    // One `chat.send` line in the hub log for every send to another computer, whatever came back
    // (#500). No message text, title or address.
    let state = match &posted {
        Ok(receipt) => ReceiptState::parse(receipt["status"].as_str().unwrap_or(""))
            .unwrap_or(ReceiptState::Unknown)
            .as_str()
            .to_string(),
        Err(_) => "error".to_string(),
    };
    sendlog::record(&sendlog::SendRecord {
        device: link.device.clone(),
        transport: trace.transport.to_string(),
        fallback: trace.fallback,
        state,
        error_code: trace.mesh_error.clone().unwrap_or_default(),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    });
    delivery.finish(match &posted {
        Ok(_) => "ok",
        Err(_) => "error",
    });
    let receipt = posted.map_err(ChatError::Delivery)?;
    let status = ReceiptState::parse(receipt["status"].as_str().unwrap_or(""));
    if status != Some(ReceiptState::Refused) {
        store.note_sent(status.unwrap_or(ReceiptState::Unknown).as_str());
    }
    Ok(SendOutcome {
        msg_id: env.id,
        to: peer,
        status: status.unwrap_or(ReceiptState::Unknown).as_str().to_string(),
        detail: receipt["detail"].as_str().unwrap_or("").to_string(),
    })
}

/// Envelopes older than this are refused (a replayed or very late post).
const ENVELOPE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

/// A linked computer posted an envelope here (`<cli> chat post`): put it
/// into the chat it names. Refused while Chat is off, when the envelope
/// is older than 24 hours, when it names this computer as its sender (a post only comes from
/// another computer, so that is a local process posting in this computer's name), and when
/// its id was already received (the same content again is a duplicate, other content under
/// the same id a conflict). Anything else is delivered; its sender is shown as verified only
/// when its link's key signed it (`origin_of`). A duplicate the chat's delivery record has (a
/// post retried after its receipt came too late) is answered with the receipt it got the first
/// time, so the sender gets a definite answer and the chat gets it once.
pub fn receive(store: &Store, env: &Envelope) -> Receipt {
    receive_within(store, env, None)
}

/// How long a post a CLI process took waits for the hub to receive it (`receive_posted`): the
/// longest receive there, a repeat's `REPEAT_WAIT` after its one-chat lookup (`LOOKUP_WAIT`),
/// which also covers a first delivery's longest push (an Antigravity turn, 50 s). The post runs
/// inside the sender's ssh command, which gives up at `links::REMOTE_TIMEOUT`, so it ends with
/// room for ssh to start and answer.
const HUB_RECEIVE_WAIT: Duration = REPEAT_WAIT.saturating_add(roster::LOOKUP_WAIT);
const _: () = assert!(HUB_RECEIVE_WAIT.as_millis() + 5_000 <= links::REMOTE_TIMEOUT.as_millis());

/// `receive` for a post a CLI process took (`<cli> chat post`, which a sender's ssh retry runs).
/// With the hub running here the whole receive is handed to it (control op `hub::RECEIVE`), where
/// the chat comes from the scan lane's snapshot or a bounded lookup of that one chat. Here, with
/// no scan lane, `hub::local_chat` sweeps every chat with no bound, and on a large chat folder that
/// outlasted the sender's `links::REMOTE_TIMEOUT` (pulse#852). Every check runs once, in the hub;
/// nothing is checked or journaled here. A hub that claimed the post and does not answer within
/// `HUB_RECEIVE_WAIT` is `unknown` (send it again): the receive still runs to the end there, and
/// a repeat of the id is answered from its journal and the chat's delivery record, so the chat
/// gets it once. The receive runs here as before, sweeping, whenever the hub ran none of it: no
/// hub, Chat off, a hub that cannot find the chat (`hub::RECEIVE_LOCALLY`: an idle Desktop chat
/// its last sweep did not list, or none yet), a hub that does not know the op, a request that was
/// never written, or one withdrawn unclaimed (`control::is_withdrawn`: a dead hub or a stalled
/// reader). A request the hub took at the last moment is `unknown`, as it may run there.
pub fn receive_posted(store: &Store, env: &Envelope) -> Receipt {
    if hub::is_hub_process() || !store.chat_enabled() || !control::hub_running(store) {
        return receive(store, env);
    }
    let started = std::time::Instant::now();
    let handoff = trace::start(store, &env.id, "receiver.hub_handoff");
    let args = json!({"envelope": links::encode_envelope(env)});
    let answer = control::call(store, hub::RECEIVE, args, HUB_RECEIVE_WAIT);
    let unknown = |detail: String| Receipt {
        msg_id: env.id.clone(),
        session: env.to.session.clone(),
        ..Receipt::unknown(detail)
    };
    // `None`: the hub ran none of the receive, so it runs here.
    let (receipt, outcome) = match answer {
        Ok(reply) if reply["ok"].as_bool() == Some(true) && reply[hub::RECEIVE_LOCALLY] == true => {
            (None, "not_found_in_hub")
        }
        Ok(reply) if reply["ok"].as_bool() == Some(true) => (
            Some(Receipt {
                msg_id: reply["msg_id"].as_str().unwrap_or(&env.id).to_string(),
                session: env.to.session.clone(),
                state: reply["status"]
                    .as_str()
                    .and_then(ReceiptState::parse)
                    .unwrap_or(ReceiptState::Unknown),
                detail: reply["detail"].as_str().unwrap_or("").to_string(),
            }),
            // A hub from before `receive` answers Chat off and busy before it reads the op.
            if reply["receipt"].as_bool() == Some(true) {
                "received"
            } else {
                "answered_before_op"
            },
        ),
        Ok(reply)
            if reply["error"]
                .as_str()
                .is_some_and(|e| e.starts_with(hub::UNKNOWN_REQUEST)) =>
        {
            (None, "old_hub")
        }
        Ok(reply) => (
            Some(unknown(reply["error"].as_str().map_or_else(
                || brand::branded("@product@ refused"),
                str::to_string,
            ))),
            "hub_error",
        ),
        // The hub claimed the post and is still receiving it: its outcome is not known here. It
        // runs to the end in the hub, whose late `delivered` update is a device-link receive's
        // (`receive_found`: a repeat sends none unless it waited out `REPEAT_WAIT`).
        Err(e) if control::is_accepted(&e) => (
            Some(unknown(brand::branded(&format!(
                "@product@ here has the message and did not finish receiving it within {} s; it \
                 reaches the chat at most once, so sending it again is safe.",
                HUB_RECEIVE_WAIT.as_secs()
            )))),
            "no_answer",
        ),
        // Never claimed and withdrawn: the hub did nothing with it.
        Err(e) if control::is_withdrawn(&e) => (None, "unclaimed"),
        // Taken at the last moment: it may still run in the hub.
        Err(e) if control::is_unknown_outcome(&e) => (
            Some(unknown(format!("{e} Send the message again."))),
            "claimed_late",
        ),
        // The request was never written (the hub stopped meanwhile, or its folder failed).
        Err(_) => (None, "not_handed"),
    };
    handoff.finish(receipt.as_ref().map_or(outcome, |r| r.state.as_str()));
    // The receive itself is logged where it ran (`chat.receive`, `process` `hub` or `cli`); this
    // line ties the CLI process's answer to it. Fixed words and numbers only.
    sendlog::event(
        if receipt
            .as_ref()
            .is_some_and(|r| matches!(r.state, ReceiptState::Unknown))
        {
            rightkit_logs::Level::Warn
        } else {
            rightkit_logs::Level::Info
        },
        "chat.receive.handoff",
        json!({
            "state": receipt.as_ref().map_or("local", |r| r.state.as_str()),
            "outcome": outcome,
            "durationMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "pid": std::process::id(),
        }),
    );
    receipt.unwrap_or_else(|| receive(store, env))
}

/// `receive`, with the verdict wait a group send's device-link post asked for (`verdict_ms`,
/// `receiver_verdict`): the chat here is then reported `queued` past that wait, so one slow
/// chat on this computer does not hold the sender.
pub fn receive_within(store: &Store, env: &Envelope, verdict_ms: Option<u64>) -> Receipt {
    receive_found(store, env, verdict_ms, None)
}

/// `receive_within` for a chat the caller already found (`hub::receive_request`, which looks it
/// up before it takes the post); `None` looks it up here.
pub(super) fn receive_found(
    store: &Store,
    env: &Envelope,
    verdict_ms: Option<u64>,
    found: Option<LocalSession>,
) -> Receipt {
    let verdict = receiver_verdict(verdict_ms);
    let started = std::time::Instant::now();
    let mut repeat = false;
    if let Some(link) = sender_link(store, env) {
        let trusted_mesh = !env.mesh.is_empty() && env.mesh == env.from.device_id && env.mesh_owner;
        if trusted_mesh || signing_link(store, &link, env).is_some() {
            trace::remote(store, &env.id, &link.device);
        }
    }
    let acceptance = trace::start(store, &env.id, "receiver.accept");
    let mut reason = "";
    let receipt = receive_inner(store, env, found, &mut repeat, &mut reason, verdict);
    acceptance.finish(receipt.state.as_str());
    let took_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    // The sender stops waiting 15 s after its first attempt and, after a redial, 45 s in all, and
    // is then told `unknown`. A delivery that ran that long also sends the sender a
    // `delivered` update, so it sees the message arrived and does not send it again. A repeat
    // took the first attempt's receipt unless it ran as long as the redial wait itself.
    let late = !repeat || took_ms >= u64::try_from(REPEAT_WAIT.as_millis()).unwrap_or(u64::MAX);
    if late {
        receipts::late_delivered(store, &env.to.session, env, receipt.state, took_ms);
    }
    // One line per inbound chat post on the receiving computer: the outcome and
    // how long it took, so a message that arrived late can be matched to the sender's `unknown`.
    // Fixed words and numbers only: no text, title, session id or sender name.
    sendlog::event(
        if matches!(receipt.state, ReceiptState::Unknown) {
            rightkit_logs::Level::Warn
        } else {
            rightkit_logs::Level::Info
        },
        "chat.receive",
        json!({
            "state": receipt.state.as_str(),
            // A refusal's reason, and `lookup_timeout` for an `unknown` whose chat could not be
            // looked up in time.
            "reason": (receipt.state == ReceiptState::Refused || reason == "lookup_timeout")
                .then_some(reason),
            "repeat": repeat,
            "durationMs": took_ms,
            "lateReceipt": late
                && took_ms >= receipts::LATE_AFTER_MS
                && matches!(
                    receipt.state,
                    ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Held
                ),
            "pid": std::process::id(),
            // `hub` when the hub received it (the device link, or a post a CLI process handed
            // over, `receive_posted`), `cli` when a CLI process did, with no hub to hand it to.
            "process": if hub::is_hub_process() { "hub" } else { "cli" },
        }),
    );
    receipt
}

/// How long a repeat of an id waits in all, over both of its waits (`settled_delivery`), for the
/// first delivery of that id, still running, to finish. The repeat that matters most is
/// the sender's last chance: the CLI's ssh retry with the same id after the device link gave no
/// answer (C-D19), which runs inside `links::REMOTE_TIMEOUT`. The first delivery it waits for can
/// run as long as a direct wake of an idle chat (`deliver_claude::WAKE_WAIT_DIRECT`, 40 s), so
/// the wait must outlast that, with room for ssh to start and answer. At 25 s the retry gave up
/// on a first delivery that was still waking the chat and the sender was told `unknown` for a
/// message that arrived seconds later. The engine's own 30 s redial is not bound by this: it
/// ends `request_failed` at 30 s and the ssh retry then gets the definite answer.
const REPEAT_WAIT: Duration = Duration::from_secs(50);
const _: () = assert!(REPEAT_WAIT.as_millis() + 5_000 <= links::REMOTE_TIMEOUT.as_millis());
const REPEAT_POLL: Duration = Duration::from_millis(250);

/// The delivery record's word on `env` for chat `session`, after waiting (until `until`, which
/// `receive_inner` derives once from `REPEAT_WAIT` for both waits) for a delivery of the same id
/// that is still running. The sender's redial of a slow first attempt (C-D3) lands here: it gets
/// the first attempt's real receipt, not "being delivered".
fn settled_delivery(
    store: &Store,
    session: &str,
    env: &Envelope,
    until: std::time::Instant,
) -> store::Delivery {
    let waiting = trace::start(store, &env.id, "receiver.repeat_wait");
    loop {
        let seen = store.peek_delivery(session, env);
        if !matches!(seen, store::Delivery::InProgress { .. }) || std::time::Instant::now() >= until
        {
            waiting.finish(if matches!(seen, store::Delivery::InProgress { .. }) {
                "pending"
            } else {
                "settled"
            });
            return seen;
        }
        std::thread::sleep(REPEAT_POLL);
    }
}

/// The verdict wait a post asked for, held between 1 s and `HUB_VERDICT_WAIT`;
/// `HUB_VERDICT_WAIT` when it asked for none.
fn receiver_verdict(verdict_ms: Option<u64>) -> Duration {
    verdict_ms.map_or(HUB_VERDICT_WAIT, |ms| {
        Duration::from_millis(ms).clamp(Duration::from_secs(1), HUB_VERDICT_WAIT)
    })
}

fn receive_inner(
    store: &Store,
    env: &Envelope,
    found: Option<LocalSession>,
    repeat: &mut bool,
    reason: &mut &'static str,
    verdict: Duration,
) -> Receipt {
    let refuse = |detail: &str| Receipt {
        msg_id: env.id.clone(),
        session: env.to.session.clone(),
        ..Receipt::refused(detail)
    };
    *reason = "delivery";
    if let Some(off) = chat_off(store, &env.id, &env.to.session) {
        *reason = "chat_off";
        return off;
    }
    if envelope::now_ms().saturating_sub(env.ts) > ENVELOPE_MAX_AGE_MS {
        *reason = "expired";
        return refuse("expired");
    }
    if claims_this_computer(store, env) {
        *reason = "own_sender";
        return refuse(&brand::branded(
            "a post names this computer as its sender; posts come only from linked computers \
             (use `@cli@ chat send` here)",
        ));
    }
    if let Some(detail) = forged_sender_detail(store, env) {
        *reason = "forged_sender";
        return refuse(&detail);
    }
    // In the hub the target comes from the scan lane's snapshot, and a lookup of that one chat
    // (at most `LOOKUP_WAIT`) only when the snapshot does not list it; never a sweep. Every
    // delivery used to sweep every chat folder itself (on the Dell ~7 GB), so under a disk stall a
    // burst of deliveries queued behind sweeps that took minutes. A post a CLI process took is
    // received in the hub when one runs (`receive_posted`), which found the chat before it took
    // the post (`found`); with none, it sweeps for itself.
    let found = match found.or_else(|| return_address::stand_in(store, &env.to.session)) {
        Some(session) => Ok(Some(session)),
        None => {
            let lookup = trace::start(store, &env.id, "receiver.lookup");
            let found = hub::local_chat(
                store,
                &env.to.session,
                roster::LOOKUP_WAIT,
                hub::ChatId::Session,
            );
            lookup.finish(match &found {
                Ok(Some(_)) => "ok",
                Ok(None) => "not_found",
                Err(roster::LookupTimedOut) => "timed_out",
            });
            found
        }
    };
    let session = match found {
        Ok(Some(session)) => session,
        Ok(None) => {
            *reason = "chat_gone";
            return match stopped_claude_chat(store, &env.to.session) {
                Some(last_active) => {
                    *reason = "chat_stopped";
                    stopped::keep_post(store, env, last_active, envelope::now_ms())
                }
                None => refuse("That chat isn't open on this computer any more."),
            };
        }
        // Whether the chat is open is not known: `unknown` (send again), never `refused`.
        Err(roster::LookupTimedOut) => {
            *reason = "lookup_timeout";
            return Receipt {
                msg_id: env.id.clone(),
                session: env.to.session.clone(),
                ..Receipt::unknown(
                    "This computer could not look the chat up in time; send the message again.",
                )
            };
        }
    };
    let session = &session;
    let repeat_until = std::time::Instant::now() + REPEAT_WAIT;
    let turn_wait = trace::start(store, &env.id, "receiver.turn_wait");
    let turn = receiving_turn(&session.id, env, repeat_until);
    turn_wait.finish(if turn.is_some() { "taken" } else { "timed_out" });
    let journal = store.journal_seen(store::origin_key(env), &env.id, &store::payload_hash(env));
    qa_pause("after_journal");
    let seen_before = match journal {
        // The journal keys by origin, and a sender's ssh retry carries another origin than its
        // device-link attempt with the same id (pulse#852): the chat's own delivery record,
        // keyed by id and payload, says whether this is a repeat of a delivery in flight or done.
        store::Seen::New => !matches!(store.peek_delivery(&session.id, env), store::Delivery::New),
        store::Seen::Duplicate => true,
        store::Seen::Conflict => {
            *reason = "id_conflict";
            return refuse("message id reused with different content");
        }
        // The message could not be recorded, so it was not accepted: sending the same id again is safe.
        // It is `unknown` (exit 3, one resend allowed), not `refused` (exit 2, "do not retry").
        store::Seen::Unavailable => {
            return Receipt::unknown(brand::branded(
                "@product@ could not record the message on this computer, so it was not delivered; send it again.",
            ));
        }
    };
    if seen_before {
        *repeat = true;
        match settled_delivery(store, &session.id, env, repeat_until) {
            // The id was seen but the chat has no record of it: the first attempt was never kept
            // (it was refused or failed before the chat or its inbox had it), or is queued in the
            // hub and has not begun. Refusing it as a "duplicate" told the sender nothing was
            // wrong while nothing was delivered. `deliver_once` is the at-most-once gate (it marks
            // the id in progress under one lock), so delivering here cannot reach the chat twice.
            store::Delivery::New => {}
            seen => return repeat_receipt(env, &session.id, seen),
        }
    }
    let delivery = trace::start(store, &env.id, "receiver.delivery");
    // A post received from another computer (or a repeat of one): never a local sender's proof.
    let mut receipt = deliver_here_within(store, session, env, None, verdict, None);
    delivery.finish(receipt.state.as_str());
    // Two attempts at the same id that did not take turns (they ran in two processes, or the turn
    // wait ran out) can both look before either claimed the chat's delivery record (pulse#852):
    // the one that lost the claim in `deliver_once` pushed nothing and got the first's record.
    // That holds for an attempt already counted a repeat too (the journal had the id, the
    // delivery record did not yet): what decides is this attempt's own claim. It waits for the
    // first delivery's receipt below and is not counted.
    let lost = lost_the_claim(&receipt);
    if lost {
        *repeat = true;
    }
    // A repeat that raced the first delivery (it had not marked the id in progress when this one
    // looked) is told "being delivered right now"; wait for the first to finish and give its receipt.
    // It waits only when the first delivery is still running (an `Unknown` for any other reason
    // is final: waiting would only spend the sender's redial wait), and only for what is left of
    // the one `REPEAT_WAIT` budget the first wait started.
    let mut taken_from_first = lost;
    if *repeat && receipt.state == ReceiptState::Unknown {
        let mut seen = store.peek_delivery(&session.id, env);
        if matches!(seen, store::Delivery::InProgress { .. }) {
            seen = settled_delivery(store, &session.id, env, repeat_until);
        }
        if matches!(seen, store::Delivery::Done { .. }) {
            receipt = repeat_receipt(env, &session.id, seen);
            taken_from_first = true;
        }
    }
    // The first delivery counts itself; a repeat counts only a delivery it made itself (the first
    // attempt was never kept), never an answer it took from the first.
    let counted = !taken_from_first && !(*repeat && receipt.state == ReceiptState::Unknown);
    if receipt.state != ReceiptState::Refused && counted {
        store.note_received(receipt.state.as_str());
    }
    receipt
}

#[cfg(test)]
mod notify_tests {
    use super::*;

    fn store(name: &str) -> (std::path::PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("chat-notify-{name}-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).expect("a state folder");
        let store = Store::new(&dir);
        (dir, store)
    }

    fn message(id: &str, notify: bool) -> Envelope {
        let mut env = store::read_fault_tests::message();
        env.id = id.to_string();
        env.notify = notify;
        env
    }

    #[test]
    fn a_notice_is_still_one_after_a_restart_and_takes_no_reply() {
        let (dir, store) = store("reply");
        let chat = hub::test_lane::chat("receiver");
        for env in [message("m-notice", true), message("m-ask", false)] {
            save_reply_route_for(&store, &chat, &env).expect("a route");
            store.append_inbox(&chat.id, &env).expect("kept");
        }
        let store = Store::new(&dir);
        let why = answerable_route(&store, "m-notice").expect_err("no reply");
        assert!(why.contains("notify-only"), "{why}");
        assert!(answerable_route(&store, "m-ask").is_ok());
        let kept: Vec<bool> = store
            .read_inbox(&chat.id)
            .iter()
            .map(|e| e.env.notify)
            .collect();
        assert_eq!(kept, [true, false]);

        // A native answer names no message: it is dropped only when every message was a notice.
        let from = message("m", false).from.session;
        assert!(!only_notices(&store, &chat.id, &from, 0));
        let mut other = message("m-other", true);
        other.from.session = "only-notifies".to_string();
        save_reply_route_for(&store, &chat, &other).expect("a route");
        assert!(only_notices(&store, &chat.id, "only-notifies", 0));
        assert!(!only_notices(&store, &chat.id, "never-wrote", 0));
    }

    #[test]
    fn a_notice_goes_only_to_a_computer_whose_listing_says_it_takes_them() {
        let (_dir, store) = store("older");
        let link = links::Link {
            device: "dell".to_string(),
            ssh: "dell".to_string(),
            ..links::Link::default()
        };
        let kept = link.clone();
        store.edit_links(move |all| all.push(kept)).expect("a link");
        let peer = reply_peer(&link, "s");
        let listed = |listing: serde_json::Value| {
            let listing = serde_json::from_value(listing).expect("a listing");
            links::remember_listing(&store, &link, &listing);
            notify_refusal(&store, &peer)
        };
        assert!(notify_refusal(&store, &peer).is_some(), "never listed");
        let older = serde_json::json!({"device": "dell", "chats": []});
        assert!(listed(older).is_some());
        let me = Identity {
            alias: "dell".to_string(),
        };
        assert_eq!(listed(mesh::listing_json_from(&store, &me, &[], &[])), None);
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;

    fn route(cwd: Option<&str>, name: &str) -> store::ReplyRoute {
        store::ReplyRoute {
            msg_id: "m1".to_string(),
            from_device: "dell".to_string(),
            from_session: "sender".to_string(),
            to_session: "old-session".to_string(),
            to_name: name.to_string(),
            created_ms: 0,
            mesh_device_id: None,
            payload_hash: String::new(),
            to_pid: Some(4242),
            to_start: Some("Thu Dec  4 10:00:00 2026".to_string()),
            to_cwd: cwd.map(str::to_string),
            notify: false,
        }
    }

    fn caller(detected: bool) -> Caller {
        Caller {
            id: "new-session".to_string(),
            name: "Pulsar".to_string(),
            reply_socket: None,
            detected,
        }
    }

    #[test]
    fn restart_needs_a_detected_caller() {
        let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
        assert!(!route_restarted(
            &dirs,
            &caller(false),
            &route(Some("d:/work"), "Pulsar")
        ));
    }

    #[test]
    fn restart_needs_the_recorded_folder_and_name() {
        let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
        assert!(!route_restarted(
            &dirs,
            &caller(true),
            &route(None, "Pulsar")
        ));
        assert!(!route_restarted(
            &dirs,
            &caller(true),
            &route(Some("d:/work"), "")
        ));
    }

    #[test]
    fn restart_needs_a_recorded_process_start() {
        let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
        let mut old = route(Some("d:/work"), "Pulsar");
        old.to_start = None;
        assert!(!route_restarted(&dirs, &caller(true), &old));
    }

    #[test]
    fn restart_needs_a_registry_file_naming_the_caller() {
        let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
        assert!(!route_restarted(
            &dirs,
            &caller(true),
            &route(Some("d:/work"), "Pulsar")
        ));
    }
}

#[cfg(test)]
mod group_send_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn outcomes_keep_the_plan_order() {
        // Later items finish first, so completion order is the reverse of the plan.
        let items: Vec<u64> = (0..24).collect();
        let out = run_bounded(items, 8, |n| {
            std::thread::sleep(Duration::from_millis(48 - 2 * n));
            n * 10
        });
        assert_eq!(out, (0..24).map(|n| n * 10).collect::<Vec<u64>>());
    }

    #[test]
    fn no_more_than_the_limit_run_at_once() {
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let out = run_bounded((0..40).collect::<Vec<usize>>(), 4, |n| {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
            running.fetch_sub(1, Ordering::SeqCst);
            n
        });
        assert_eq!(out.len(), 40);
        let most = most.load(Ordering::SeqCst);
        assert!(most <= 4, "{most} ran at once");
        assert!(most >= 2, "the items ran one at a time");
    }

    #[test]
    fn a_receiver_honours_the_shorter_wait_a_group_post_asks_for() {
        assert_eq!(receiver_verdict(None), HUB_VERDICT_WAIT);
        assert_eq!(receiver_verdict(Some(3_000)), GROUP_VERDICT_WAIT);
        assert_eq!(receiver_verdict(Some(0)), Duration::from_secs(1));
        assert_eq!(receiver_verdict(Some(600_000)), HUB_VERDICT_WAIT);
        assert!(group_verdict(receiver_verdict(Some(3_000))));
        assert!(!group_verdict(receiver_verdict(None)));
    }

    #[test]
    fn an_empty_plan_and_a_zero_limit_still_run() {
        let empty: Vec<u8> = run_bounded(Vec::<u8>::new(), 16, |n| n);
        assert!(empty.is_empty());
        assert_eq!(run_bounded(vec![1, 2, 3], 0, |n: i32| n + 1), vec![2, 3, 4]);
    }
}

#[cfg(test)]
mod proof_tests {
    use super::*;
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const REGISTRY: &[u8] = br#"{"pid":46064,"sessionId":"s-46064","entrypoint":"cli"}"#;

    fn dirs() -> Vec<PathBuf> {
        vec![PathBuf::from("sessions")]
    }

    fn no_start(_: u32, _: Option<&str>, _: Option<&str>) -> Option<Result<f64, &'static str>> {
        None
    }

    fn chat(pid: u32) -> Caller {
        Caller {
            id: format!("s-{pid}"),
            name: "Claude chat".to_string(),
            reply_socket: Some(format!("socket-{pid}")),
            detected: true,
        }
    }

    fn ancestor(pid: u32, name: &str) -> Ancestor {
        Ancestor {
            pid,
            name: name.to_string(),
        }
    }

    /// The Dell's ancestry: bash < the chat 46064 < a claude.exe registered as Muse < claude.exe.
    fn walk() -> Vec<Ancestor> {
        vec![
            ancestor(700, "bash.exe"),
            ancestor(46064, "claude.exe"),
            ancestor(32988, "claude.exe"),
            ancestor(100, "claude.exe"),
        ]
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn claude_env(name: &str) -> Option<String> {
        (name == "CLAUDE_CODE_SESSION_ID").then(|| "s-46064".to_string())
    }

    #[test]
    fn a_registry_file_read_mid_rewrite_is_read_again() {
        let reads = Cell::new(0);
        let read = |_: &Path| {
            reads.set(reads.get() + 1);
            Ok(if reads.get() == 1 {
                br#"{"pid":460"#.to_vec()
            } else {
                REGISTRY.to_vec()
            })
        };
        let (found, _) = registry_chat_with(&[], &dirs(), 46064, &read, &no_start, Duration::ZERO);
        assert_eq!(
            found.map(|c| (c.id, c.detected)),
            Some(("s-46064".to_string(), true))
        );
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn a_refused_read_and_a_failed_start_check_are_tried_again() {
        let reads = Cell::new(0);
        let read = |_: &Path| {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            } else {
                Ok(REGISTRY.to_vec())
            }
        };
        let checks = Cell::new(0);
        let check = |_: u32, _: Option<&str>, _: Option<&str>| {
            checks.set(checks.get() + 1);
            Some(if checks.get() == 1 {
                Err("the live process's start time could not be read")
            } else {
                Ok(0.5)
            })
        };
        let (found, _) = registry_chat_with(&[], &dirs(), 46064, &read, &check, Duration::ZERO);
        assert!(found.is_some_and(|c| c.detected));
        assert_eq!((reads.get(), checks.get()), (3, 2));
    }

    #[test]
    fn a_registry_file_that_never_verifies_is_given_up_after_three_reads() {
        let reads = Cell::new(0);
        let read = |_: &Path| {
            reads.set(reads.get() + 1);
            Ok(b"{".to_vec())
        };
        let (found, notes) =
            registry_chat_with(&[], &dirs(), 46064, &read, &no_start, Duration::ZERO);
        assert!(found.is_none());
        assert_eq!(reads.get(), REGISTRY_TRIES);
        assert!(notes[0].ends_with("(read 3 times)"), "{notes:?}");
    }

    #[test]
    fn a_missing_or_foreign_registry_file_is_read_once() {
        let reads = Cell::new(0);
        let missing = |_: &Path| {
            reads.set(reads.get() + 1);
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        };
        let (found, _) =
            registry_chat_with(&[], &dirs(), 46064, &missing, &no_start, Duration::ZERO);
        assert!(found.is_none());
        assert_eq!(reads.get(), 1);
        reads.set(0);
        let foreign = |_: &Path| {
            reads.set(reads.get() + 1);
            Ok(REGISTRY.to_vec())
        };
        let (found, _) = registry_chat_with(&[], &dirs(), 7, &foreign, &no_start, Duration::ZERO);
        assert!(found.is_none());
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn a_harness_registration_on_another_process_is_not_a_harness() {
        let registered = vec![store::RegisteredSession {
            id: "m1".to_string(),
            kind: "muse".to_string(),
            name: String::new(),
            cwd: String::new(),
            pid: 32988,
            updated: 0,
        }];
        let claude = ancestor(32988, "claude.exe");
        assert_eq!(chat_process(&[], &registered, &[], &claude), None);
        let muse = ancestor(32988, "muse.exe");
        assert_eq!(
            chat_process(&[], &registered, &[], &muse),
            Some(ChatProcess::Harness("muse".to_string()))
        );
    }

    #[test]
    fn a_harness_process_is_named_for_the_harness() {
        for name in ["muse", "muse.exe", "Muse-bin-1.4.11-R6667.1"] {
            assert!(codex_hook::is_harness_process("muse", name), "{name}");
        }
        for name in ["claude.exe", "amuse.exe", "musescore.exe", "bash.exe"] {
            assert!(!codex_hook::is_harness_process("muse", name), "{name}");
        }
    }

    #[test]
    fn a_chat_whose_check_flaked_is_looked_at_again_before_a_harness_without_its_variable() {
        let looks = Cell::new(0);
        let process = |a: &Ancestor| match a.pid {
            46064 => {
                looks.set(looks.get() + 1);
                (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
            }
            32988 => Some(ChatProcess::Harness("muse".to_string())),
            _ => None,
        };
        let walked = walk();
        let (caller, note) =
            prove_caller_noting(&[], &claude_env, Some(walked.as_slice()), &process)
                .expect("proven");
        assert_eq!((caller.id.as_str(), caller.detected), ("s-46064", true));
        assert_eq!(note.as_deref(), Some("proven_on_second_look_pid_46064"));
    }

    #[test]
    fn a_chat_whose_check_flaked_wins_over_the_chat_that_launched_it() {
        let looks = Cell::new(0);
        let process = |a: &Ancestor| match a.pid {
            46064 => {
                looks.set(looks.get() + 1);
                (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
            }
            32988 => Some(ChatProcess::One(chat(32988))),
            _ => None,
        };
        let walked = walk();
        let (caller, note) =
            prove_caller_noting(&[], &claude_env, Some(walked.as_slice()), &process)
                .expect("proven");
        assert_eq!((caller.id.as_str(), caller.detected), ("s-46064", true));
        assert_eq!(note.as_deref(), Some("proven_on_second_look_pid_46064"));
        // A nearer chat that still does not prove leaves the farther one, with no note.
        let never_nearer = |a: &Ancestor| match a.pid {
            32988 => Some(ChatProcess::One(chat(32988))),
            _ => None,
        };
        let (caller, note) =
            prove_caller_noting(&[], &no_env, Some(walked.as_slice()), &never_nearer)
                .expect("proven");
        assert_eq!(caller.id, "s-32988");
        assert!(note.is_none());
    }

    #[test]
    fn a_harness_without_its_variable_is_a_terminal_when_no_nearer_chat_proves() {
        let process = |a: &Ancestor| (a.pid == 32988).then(|| ChatProcess::Harness("muse".into()));
        let walked = walk();
        let (caller, note) =
            prove_caller_noting(&[], &claude_env, Some(walked.as_slice()), &process)
                .expect("terminal");
        assert_eq!(caller.id, CLI_CALLER_ID);
        assert_eq!(
            note.as_deref(),
            Some("harness_muse_pid_32988_without_variable")
        );
    }

    #[test]
    fn a_chat_whose_check_flaked_is_looked_at_again_before_no_chat_is_found() {
        let looks = Cell::new(0);
        let process = |a: &Ancestor| {
            if a.pid != 46064 {
                return None;
            }
            looks.set(looks.get() + 1);
            (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
        };
        let walked = walk();
        let caller = prove_caller(&[], &claude_env, Some(walked.as_slice()), &process)
            .expect("proven, not refused");
        assert_eq!(caller.id, "s-46064");
        // Without the second look the chat variable has nothing to stand on and is refused.
        let never = |_: &Ancestor| None;
        assert!(prove_caller(&[], &claude_env, Some(walked.as_slice()), &never).is_err());
    }

    #[test]
    fn the_second_look_keeps_the_socket_check_and_takes_only_a_proven_chat() {
        let looks = Cell::new(0);
        let process = |a: &Ancestor| match a.pid {
            46064 => {
                looks.set(looks.get() + 1);
                (looks.get() > 1).then(|| ChatProcess::One(chat(46064)))
            }
            32988 => Some(ChatProcess::Harness("muse".to_string())),
            _ => None,
        };
        let other_socket =
            |name: &str| (name == "CLAUDE_CODE_MESSAGING_SOCKET").then(|| "socket-999".to_string());
        let walked = walk();
        assert!(prove_caller(&[], &other_socket, Some(walked.as_slice()), &process).is_err());
        // A nearer process that becomes a harness on the second look proves nothing.
        let flips = Cell::new(0);
        let harness_later = |a: &Ancestor| match a.pid {
            46064 => {
                flips.set(flips.get() + 1);
                (flips.get() > 1).then(|| ChatProcess::Harness("muse".to_string()))
            }
            32988 => Some(ChatProcess::Harness("muse".to_string())),
            _ => None,
        };
        let caller = prove_caller(&[], &claude_env, Some(walked.as_slice()), &harness_later)
            .expect("terminal");
        assert_eq!(caller.id, CLI_CALLER_ID);
    }
}

#[cfg(test)]
mod from_chat_tests {
    use super::*;

    fn session(id: &str, kind: &str) -> LocalSession {
        LocalSession {
            id: id.to_string(),
            kind: kind.to_string(),
            name: format!("{kind} chat"),
            cwd: String::new(),
            status: String::new(),
            updated_ms: None,
            liveness: "live".to_string(),
            pid: None,
            messaging_socket: None,
            peer_protocol: None,
            entrypoint: None,
            raw: serde_json::Value::Null,
        }
    }

    fn caller(id: &str, detected: bool) -> Caller {
        Caller {
            id: id.to_string(),
            name: "chat".to_string(),
            reply_socket: None,
            detected,
        }
    }

    /// A store in a folder that does not exist: a read that reached it would find nothing.
    fn nowhere() -> Store {
        Store::new(&std::env::temp_dir().join("from-chat-tests-never-created"))
    }

    #[test]
    fn the_harness_comes_from_the_roster_given() {
        let sessions = [session("a-1", "claude"), session("m-2", "muse")];
        assert_eq!(harness_in(&sessions, "m-2"), "muse");
        assert_eq!(harness_in(&sessions, "a-1"), "claude");
        assert_eq!(harness_in(&sessions, "gone"), "");
    }

    #[test]
    fn a_send_reads_the_sender_from_the_roster_it_already_has() {
        let me = Identity {
            alias: "here".to_string(),
        };
        let sessions = [session("m-2", "muse")];
        let chat = caller("m-2", false);
        let read = FromChat::read(&nowhere(), &me, &chat, Some(&sessions[..]));
        assert_eq!(read.harness, "muse");
        assert!(
            read.stamp.is_none(),
            "an unproven chat carries no user words"
        );
    }

    #[test]
    fn a_terminal_has_no_harness_and_no_stamp() {
        let me = Identity {
            alias: "here".to_string(),
        };
        let sessions = [session(CLI_CALLER_ID, "claude")];
        let terminal = caller(CLI_CALLER_ID, false);
        let read = FromChat::read(&nowhere(), &me, &terminal, Some(&sessions[..]));
        assert_eq!(read.harness, "");
        assert!(read.stamp.is_none());
    }
}

#[cfg(test)]
mod forged_tests {
    use super::*;

    fn link(device: &str, ssh: &str, key: Option<&str>) -> links::Link {
        links::Link {
            device: device.to_string(),
            ssh: ssh.to_string(),
            chat_key: key.map(str::to_string),
            ..links::Link::default()
        }
    }

    fn fresh(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("chat-forged-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp store");
        Store::new(&dir)
    }

    /// A receiver whose ssh link to the sender pins the sender's device id and chat key, and a
    /// post from that sender, signed for the receiver when `signed`.
    fn linked_pair(name: &str, signed: bool) -> (Store, Envelope) {
        linked_pair_with_mode(name, signed, "")
    }

    fn linked_pair_with_mode(name: &str, signed: bool, mode: &str) -> (Store, Envelope) {
        let sender = fresh(&format!("{name}-from"));
        let receiver = fresh(&format!("{name}-to"));
        let mut to_sender = link("Mac", "mac.local", chat_public_key(&sender).as_deref());
        to_sender.device_id = Some(local_device_id(&sender));
        receiver.save_links(&[to_sender]).expect("links");
        let env = Envelope::new(
            Sender {
                device: "Mac".to_string(),
                session: "s-1".to_string(),
                name: "Claude chat on Mac".to_string(),
                harness: "claude".to_string(),
                device_id: local_device_id(&sender),
            },
            Target {
                device: "Dell".to_string(),
                session: "s-2".to_string(),
            },
            "hello",
        )
        .expect("envelope");
        let mut to_receiver = link("Dell", "dell", None);
        to_receiver.device_id = Some(local_device_id(&receiver));
        let mut env = env;
        env.verified = !mode.is_empty();
        env.mode = mode.to_string();
        let env = if signed {
            seal(&sender, &to_receiver, env)
        } else {
            env
        };
        (receiver, env)
    }

    #[test]
    fn a_post_signed_by_the_pinned_key_is_not_refused() {
        let (receiver, env) = linked_pair("signed", true);
        assert!(!env.sig.is_empty(), "the sender has a chat key");
        assert_eq!(forged_sender_detail(&receiver, &env), None);
    }

    #[test]
    fn an_unsigned_post_naming_a_keyed_computer_is_refused_through_receive() {
        let (receiver, env) = linked_pair("unsigned", false);
        assert!(forged_sender_detail(&receiver, &env).is_some());
        let receipt = receive(&receiver, &env);
        assert_eq!(receipt.state, ReceiptState::Refused);
        assert!(
            receipt.detail.contains("claims to be from \"Mac\""),
            "{}",
            receipt.detail
        );
    }

    #[test]
    fn the_device_id_in_another_case_still_names_the_computer() {
        let (receiver, mut env) = linked_pair("case", false);
        env.from.device_id = env.from.device_id.to_uppercase();
        assert!(forged_sender_detail(&receiver, &env).is_some());
    }

    #[test]
    fn this_computer_s_own_id_in_another_case_is_its_own() {
        let (receiver, mut env) = linked_pair("own", false);
        env.from.device_id = local_device_id(&receiver).to_uppercase();
        assert!(claims_this_computer(&receiver, &env));
        assert_eq!(receive(&receiver, &env).state, ReceiptState::Refused);
    }

    #[test]
    fn a_post_with_no_linked_device_id_is_not_judged_by_its_name() {
        let (receiver, mut env) = linked_pair("noid", false);
        env.from.device_id = String::new();
        assert_eq!(forged_sender_detail(&receiver, &env), None);
        env.from.device_id = "an-unlinked-computer".to_string();
        assert_eq!(forged_sender_detail(&receiver, &env), None);
    }

    #[test]
    fn the_twin_s_pinned_key_counts_when_the_device_link_pins_none() {
        let dev = link("Mac", "mesh:dev-1", None);
        let ssh = link("Mac", "mac.local", Some("bb"));
        assert!(forged_by(&dev, Some(&ssh), |_| false).is_some());
        assert!(forged_by(&dev, Some(&ssh), |l| l.ssh == "mac.local").is_none());
        assert!(forged_by(&dev, Some(&ssh), |l| l.ssh == "mesh:dev-1").is_some());
    }

    #[test]
    fn an_unmeshed_post_naming_a_device_link_only_computer_is_let_through() {
        // B may post here over its own ssh link when the device link fails, signed with a key
        // this computer never pinned: delivered marked unverified, not refused.
        assert!(forged_by(&link("Mac", "mesh:dev-1", None), None, |_| false).is_none());
    }

    /// Paired computers for the test thread that set them; other tests' threads see none, so the
    /// one process-wide provider does not change their links. `chat.deliver` answers delivered.
    struct TestMesh;

    thread_local! {
        static TEST_PEERS: std::cell::RefCell<Vec<mesh::MeshPeer>> =
            const { std::cell::RefCell::new(Vec::new()) };
        /// `Some(calls so far)`: the link drops after each delivery is written.
        static TEST_DROPS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    }

    impl mesh::MeshChat for TestMesh {
        fn peers(&self) -> Vec<mesh::MeshPeer> {
            TEST_PEERS.with(|p| p.borrow().clone())
        }
        fn call(
            &self,
            _device_id: &str,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<serde_json::Value, mesh::MeshFailure> {
            if method == mesh::DELIVER && TEST_DROPS.with(|d| d.get().is_some()) {
                TEST_DROPS.with(|d| d.set(d.get().map(|calls| calls + 1)));
                return Err(mesh::MeshFailure::new(
                    "request_failed",
                    "the link dropped",
                    true,
                ));
            }
            if method == mesh::DELIVER {
                return Ok(json!({"status": "delivered", "detail": "Delivered."}));
            }
            Err(mesh::MeshFailure {
                code: "test_unanswered".to_string(),
                message: "not answered in this test".to_string(),
                may_have_arrived: false,
            })
        }
    }

    fn paired(peers: &[(&str, &str)]) {
        static INSTALLED: std::sync::Once = std::sync::Once::new();
        INSTALLED.call_once(|| mesh::set_provider(std::sync::Arc::new(TestMesh)));
        TEST_PEERS.with(|p| {
            *p.borrow_mut() = peers
                .iter()
                .map(|(id, name)| mesh::MeshPeer {
                    device_id: (*id).to_string(),
                    name: (*name).to_string(),
                })
                .collect();
        });
    }

    #[test]
    fn a_signed_ssh_fallback_keeps_its_sender_and_separate_mode_proof() {
        let (receiver, mut env) = linked_pair_with_mode("fallback-signed", true, "prompting");
        paired(&[("mesh-fallback", "Mac")]);
        let named = sender_link(&receiver, &env).expect("linked sender");
        assert_eq!(mesh::mesh_id(&named), Some("mesh-fallback"));
        assert_eq!(forged_sender_detail(&receiver, &env), None);
        let origin = origin_in(Some(&receiver), &env);
        assert!(!origin.unverified);
        assert!(origin.sender_verified);
        assert_eq!(sender_mode_in(Some(&receiver), &env), Some("prompting"));
        env.mode = "bypass".to_string();
        assert_eq!(sender_mode_in(Some(&receiver), &env), None);
        env.body.push('!');
        assert!(!origin_in(Some(&receiver), &env).sender_verified);
        assert_eq!(receive(&receiver, &env).state, ReceiptState::Refused);
        paired(&[]);
    }

    #[test]
    fn a_twin_without_a_pinned_key_cannot_vouch_for_a_chat() {
        let (receiver, env) = linked_pair_with_mode("fallback-unpinned", true, "prompting");
        let mut links = receiver.links();
        links[0].chat_key = None;
        receiver.save_links(&links).expect("links");
        paired(&[("mesh-unpinned", "Mac")]);
        assert_eq!(forged_sender_detail(&receiver, &env), None);
        let origin = origin_in(Some(&receiver), &env);
        assert!(origin.unverified);
        assert!(!origin.sender_verified);
        assert_eq!(sender_mode_in(Some(&receiver), &env), None);
        paired(&[]);
    }

    #[test]
    fn the_twin_s_key_refuses_an_unsigned_post_through_the_store() {
        let (receiver, env) = linked_pair("twin-store", false);
        let mut links = receiver.links();
        links[0].device = "TwinBox".to_string();
        receiver.save_links(&links).expect("links");
        paired(&[("mesh-twin-store", "TwinBox")]);
        // The sender is named by its device link; only its ssh twin pins the key.
        let named = sender_link(&receiver, &env).expect("the sender's link");
        assert_eq!(mesh::mesh_id(&named), Some("mesh-twin-store"));
        assert!(forged_sender_detail(&receiver, &env).is_some());
        assert_eq!(receive(&receiver, &env).state, ReceiptState::Refused);
        paired(&[]);
    }

    #[test]
    fn a_namesake_listed_first_never_takes_the_twin_of_the_computer_its_id_names() {
        let (receiver, _) = linked_pair("same-name", false);
        let mut links = receiver.links();
        links[0].device = "SameBox".to_string();
        receiver.save_links(&links).expect("links");
        let pinned = links[0]
            .device_id
            .clone()
            .expect("the ssh link pins the sender's id");
        let (a, b) = (
            link("SameBox", "mesh:mesh-same-a", None),
            link("SameBox", "mesh:mesh-same-b", None),
        );
        links::remember_chat_id(&receiver, &b, &pinned);
        for order in [
            [("mesh-same-a", "SameBox"), ("mesh-same-b", "SameBox")],
            [("mesh-same-b", "SameBox"), ("mesh-same-a", "SameBox")],
        ] {
            paired(&order);
            assert!(links::twin_of(&receiver, &a).is_none(), "{order:?}");
            assert_eq!(
                links::twin_of(&receiver, &b).map(|t| t.ssh),
                Some("mac.local".to_string()),
                "{order:?}"
            );
        }
        paired(&[]);
    }

    #[test]
    fn a_namesake_whose_known_id_conflicts_with_the_ssh_pin_takes_no_twin_or_key() {
        let (receiver, mut env) = linked_pair("conflict", false);
        let mut links = receiver.links();
        links[0].device = "ConflictBox".to_string();
        receiver.save_links(&links).expect("links");
        let other = link("ConflictBox", "mesh:mesh-conflict", None);
        links::remember_chat_id(&receiver, &other, "another-computer-chat-id");
        paired(&[("mesh-conflict", "ConflictBox")]);
        assert!(links::twin_of(&receiver, &other).is_none());
        env.from.device_id = "mesh-conflict".to_string();
        assert!(forged_sender_detail(&receiver, &env).is_none());
        paired(&[]);
    }

    #[test]
    fn an_ambiguous_name_decides_no_twin() {
        let (receiver, _) = linked_pair("ambiguous", false);
        let mut links = receiver.links();
        links[0].device = "TwoBox".to_string();
        links[0].device_id = None;
        receiver.save_links(&links).expect("links");
        paired(&[("mesh-two-a", "TwoBox"), ("mesh-two-b", "TwoBox")]);
        assert!(links::twin_of(&receiver, &link("TwoBox", "mesh:mesh-two-a", None)).is_none());
        assert!(links::twin_of(&receiver, &link("TwoBox", "mesh:mesh-two-b", None)).is_none());
        paired(&[]);
    }

    #[test]
    fn this_computer_s_own_id_in_another_case_names_no_link() {
        let (receiver, mut env) = linked_pair("own-link", false);
        // A link to this computer itself (ssh to localhost) pins this computer's own id.
        let mut own = link("Loopback", "localhost", None);
        own.device_id = Some(local_device_id(&receiver));
        let mut links = receiver.links();
        links.push(own);
        receiver.save_links(&links).expect("links");
        env.from.device_id = local_device_id(&receiver).to_uppercase();
        assert!(sender_link(&receiver, &env).is_none());
    }

    #[test]
    fn a_link_that_drops_mid_send_is_unknown_and_not_sent_again() {
        let store = fresh("dropped-link");
        paired(&[("mesh-drop-box", "DropBox")]);
        TEST_DROPS.with(|d| d.set(Some(0)));
        let dropped = links::find(&store, "DropBox").expect("a link");
        let env = Envelope::new(
            Sender {
                device: "Dell".into(),
                session: "s-1".into(),
                name: "Claude chat".into(),
                harness: "claude".into(),
                device_id: String::new(),
            },
            Target {
                device: "DropBox".into(),
                session: "s-9".into(),
            },
            "run it once",
        )
        .expect("an envelope");
        let (posted, _) = links::post_traced_in(&store, &dropped, &env);
        let calls = TEST_DROPS.with(|d| d.replace(None));
        paired(&[]);
        let receipt = posted.expect("a receipt, not a failure");
        assert_eq!(receipt["status"], "unknown", "{receipt}");
        assert_eq!(calls, Some(1));
    }

    #[test]
    fn a_file_send_s_receipt_names_the_files_through_the_send() {
        // The send reads its sender's harness from a real roster sweep (`FromChat::read` ->
        // `harness_of_chat` -> `roster::local_sessions`), which walks the Desktop folders over the
        // process-wide memo that the roster's own tests swap; it takes their guard, so it never
        // runs in the middle of one of them.
        let _serial = roster::lock_tests::serial();
        let store = fresh("file-send");
        paired(&[("mesh-file-box", "FileBox")]);
        let file = std::env::temp_dir().join(format!("chat-file-send-{}.txt", std::process::id()));
        std::fs::write(&file, b"hello").expect("a file");
        let me = Identity {
            alias: "Dell".to_string(),
        };
        let from = Caller {
            id: "s-1".to_string(),
            name: "Claude chat".to_string(),
            reply_socket: None,
            detected: false,
        };
        let outcome = send_with_files_traced(
            &store,
            &me,
            &from,
            FileTarget::Reply {
                device: "FileBox",
                session: "s-9",
            },
            "see the file",
            std::slice::from_ref(&file),
            &|_| Ok(()),
            "m-file-send",
        )
        .expect("a receipt");
        paired(&[]);
        let _ = std::fs::remove_file(&file);
        assert_eq!(outcome.status, "delivered", "{}", outcome.detail);
        assert!(
            outcome
                .detail
                .contains("1 file(s) (5 bytes) went to that computer"),
            "{}",
            outcome.detail
        );
    }

    #[test]
    fn an_ssh_link_before_its_key_is_pinned_lets_the_post_through() {
        assert!(forged_by(&link("Mac", "mac.local", None), None, |_| false).is_none());
        let dev = link("Mac", "mesh:dev-1", None);
        assert!(forged_by(&dev, Some(&link("Mac", "mac.local", None)), |_| false).is_none());
    }

    fn outcome(status: &str) -> SendOutcome {
        SendOutcome {
            msg_id: "m-1".to_string(),
            to: placeholder("Claude chat", "Mac"),
            status: status.to_string(),
            detail: "Delivered.".to_string(),
        }
    }

    #[test]
    fn a_file_send_s_receipt_names_the_files_after_its_detail() {
        let done = with_file_receipt(outcome("delivered"), 2, 10);
        assert!(done.detail.starts_with("Delivered. "), "{}", done.detail);
        assert!(
            done.detail
                .contains("2 file(s) (10 bytes) went to that computer")
        );
        let held = with_file_receipt(outcome("held"), 1, 5);
        assert!(held.detail.contains("held there"), "{}", held.detail);
        assert_eq!(
            with_file_receipt(outcome("refused"), 1, 5).detail,
            "Delivered."
        );
    }

    #[test]
    fn a_file_receipt_line_for_each_state() {
        for state in [
            ReceiptState::Delivered,
            ReceiptState::Queued,
            ReceiptState::Sent,
        ] {
            let line = file_receipt_line(state, 2, 10).expect("a line");
            assert!(
                line.contains("2 file(s) (10 bytes) went to that computer"),
                "{line}"
            );
        }
        for state in [
            ReceiptState::Refused,
            ReceiptState::Unknown,
            ReceiptState::Unsupported,
        ] {
            assert!(file_receipt_line(state, 1, 5).is_none());
        }
    }
}

#[cfg(test)]
mod retry_push_tests {
    use super::store::read_fault_tests::{Scratch, abandoned, message};
    use super::*;

    #[test]
    fn a_post_sent_again_after_its_delivery_died_is_kept_not_closed_as_unknown() {
        let (_scratch, store) = Scratch::new("sent-again");
        let env = message();
        abandoned(&store, &env);
        // `receive` from its chat lookup on: the lookup would sweep this computer's chats.
        let chat = hub::test_lane::chat("s-2");
        let receipt = receive_found(&store, &env, None, Some(chat));
        assert_eq!(receipt.state, ReceiptState::Held);
        assert_eq!(store.read_inbox("s-2").len(), 1);
    }

    #[test]
    fn a_message_kept_in_the_inbox_without_a_record_is_held() {
        let (_scratch, store) = Scratch::new("unrecorded");
        // A file where the records' folder belongs: the record can be neither claimed nor written.
        let record = store.root().join("delivered");
        std::fs::write(&record, b"").expect("a file where the folder belongs");
        let env = message();
        let receipt = deliver_once(&store, "s-2", &env, || unreachable!("no push"));
        assert_eq!(receipt.state, ReceiptState::Held);
        assert_eq!(store.read_inbox("s-2").len(), 1);
    }

    #[test]
    fn an_unknown_push_that_could_not_be_stored_is_not_pushed_again() {
        let (_scratch, store) = Scratch::new("unknown-push");
        let env = message();
        let unknown = || Receipt::unknown("could not store the message".to_string());
        deliver_once(&store, "s-2", &env, || {
            not_stored(unknown(), ReceiptState::Unknown)
        });
        let again = deliver_once(&store, "s-2", &env, || unreachable!("pushed twice"));
        assert_eq!(again.state, ReceiptState::Unknown);
        assert!(again.detail.contains(MAYBE_REPEAT));
    }
}
