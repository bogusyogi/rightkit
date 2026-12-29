//! Chat as a hub or settings UI shows it: the same operations as the `chat` command line
//! ([`super::cli`]), with the same checks and limits, returning serializable data or a string
//! error. Nothing here panics. Anything that can wait on ssh to a linked computer blocks, so the
//! caller runs it on a blocking thread.
//!
//! The host app supplies the two things it owns through [`ServeHost`]: whether Chat is still
//! starting, and what to do with the folders chats work in.
//!
//! This computer's chats come from the hub's scan lane snapshot (`hub::local_chats`), never from
//! a sweep on the caller's thread: the host app runs these in its own long-lived process, where a
//! sweep could take minutes. While the first sweep runs, listing, reading and sending refuse with
//! the `scanning` answer (`listed`) rather than act on an empty list.

use super as chat;
use super::Peer;
use super::brand::brand;
use super::call_adapters;
use super::call_adapters::Adapter;
use super::call_adapters::CallSetup;
use super::call_adapters::CardUpdate;
use super::call_adapters::Catalog;
use super::calls::Authority;
use super::calls::CallError;
use super::calls::CallIntent;
use super::calls::CallReport;
use super::calls::CallState;
use super::calls::CallTarget;
use super::calls::Calls;
use super::calls::Origin;
use super::calls::Outcome;
use super::calls::Requester;
use super::calls::Target as CallTo;
use super::envelope::now_ms;
use super::identify;
use super::links;
use super::links::Link;
use super::receipts::Update;
use super::roster::LocalSession;
use super::sendlog;
use super::store::Store;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::thread::JoinHandle;

/// What the host app decides for the serving functions.
pub trait ServeHost {
    /// `Err` with the host's retryable "starting" error while its chat registration is running;
    /// every function here returns it unchanged before doing anything.
    fn ready(&self) -> Result<(), String>;
    /// The working folders of the chats listed here, for a host that enrolls them somewhere.
    /// Default: nothing.
    fn note_folders(&self, _folders: Vec<String>) {}
}

/// The chat store and this computer's name.
fn open() -> Result<(Store, chat::Identity), String> {
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let me = chat::local_identity(&store).map_err(|e| e.to_string())?;
    Ok((store, me))
}

/// One linked computer and how its last poll went.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLink {
    device: String,
    ssh: String,
    online: bool,
    last_ok_ms: Option<u64>,
    last_error_ms: Option<u64>,
    last_error: Option<String>,
}

/// `chat status`: the switch, whether the hub runs, chats here and the links.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStatus {
    enabled: bool,
    hub_running: bool,
    device: String,
    chats_here: usize,
    /// The first sweep of this computer's chats since the host started is still running, so
    /// `chats_here` is not known yet.
    scanning: bool,
    links: Vec<ChatLink>,
    /// Codex works in its chats and does not run the hook; null while it does.
    codex_hook_trouble: Option<chat::codex_health::HookTrouble>,
}

pub fn chat_status(host: &dyn ServeHost) -> Result<ChatStatus, String> {
    host.ready()?;
    let (store, me) = open()?;
    let states = links::link_status(&store);
    let links = links::all(&store)
        .into_iter()
        .map(|link| {
            let state = states
                .iter()
                .find(|s| s.device.eq_ignore_ascii_case(&link.device));
            // A computer on the device link has no ssh destination to show.
            let ssh = if chat::mesh::mesh_id(&link).is_some() {
                "device link".to_string()
            } else {
                link.ssh.clone()
            };
            ChatLink {
                online: state.is_some_and(|s| s.online()),
                last_ok_ms: state.and_then(|s| s.last_ok_ms),
                last_error_ms: state.and_then(|s| s.last_error_ms),
                last_error: state.and_then(|s| s.last_error.clone()),
                device: link.device,
                ssh,
            }
        })
        .collect();
    let chats = chat::hub::local_chats(&store);
    let sessions = chats.sessions();
    host.note_folders(sessions.iter().map(|s| s.cwd.clone()).collect());
    Ok(ChatStatus {
        enabled: store.chat_enabled(),
        hub_running: chat::control::hub_running(&store),
        device: me.alias,
        chats_here: sessions.len(),
        scanning: chats.snapshot().is_none(),
        links,
        codex_hook_trouble: chat::codex_health::hook_trouble(),
    })
}

/// A chat that can be messaged, here or on a linked computer (`chat peers`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatPeer {
    /// What `send` takes: the chat id here, `<device>:<session>` elsewhere.
    id: String,
    name: String,
    /// `"<chat title> on <device>"`.
    display: String,
    device: String,
    local: bool,
    /// "claude", "codex" or a hook harness such as "muse".
    kind: String,
    /// Claude: busy or idle. Codex: active or idle.
    state: String,
    /// "live", "stale" or "unknown".
    liveness: String,
    updated_ms: Option<u64>,
    /// The last part of the chat's working directory.
    folder: String,
    /// The Claude account label (see `RosterEntry::account`); "" when there is nothing to tell apart.
    account: String,
    /// What may really be done with the chat; null for a row that does not say.
    capability: Option<chat::capability::Capability>,
}

impl From<Peer> for ChatPeer {
    fn from(peer: Peer) -> ChatPeer {
        let folder = std::path::Path::new(&peer.cwd)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        ChatPeer {
            id: peer.id,
            name: peer.name,
            display: peer.display,
            device: peer.device,
            local: peer.local,
            kind: peer.kind,
            state: peer.status,
            liveness: peer.liveness,
            updated_ms: peer.updated_ms,
            folder,
            account: peer.account,
            capability: peer.capability,
        }
    }
}

/// This computer's chats from the scan lane's snapshot, or the `scanning` answer before the
/// first one: no caller lists, reads or proves a sender against a list that is empty only
/// because the first sweep has not finished.
fn listed(store: &Store) -> Result<chat::hub::LocalChats, String> {
    chat::hub::local_chats(store)
        .or_scanning()
        .map_err(str::to_string)
}

/// Every chat that can be messaged, here and on linked computers (asked over ssh in parallel).
pub fn chat_peers(host: &dyn ServeHost) -> Result<Vec<ChatPeer>, String> {
    host.ready()?;
    let (store, me) = open()?;
    let chats = listed(&store)?;
    let peers = chat::all_peers_from(&store, &me, chats.sessions());
    host.note_folders(
        peers
            .iter()
            .filter(|p| p.local)
            .map(|p| p.cwd.clone())
            .collect(),
    );
    Ok(peers.into_iter().map(ChatPeer::from).collect())
}

/// The receipt of one send: the message id, the chat it went to, the state and its detail.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatReceipt {
    msg_id: String,
    chat: String,
    state: String,
    detail: String,
}

/// What one send asks for.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendRequest {
    pub target: String,
    pub text: String,
    /// No reply expected (`chat send --notify`); false when left out.
    #[serde(default)]
    pub notify: bool,
}

/// `chat send <chat> <text>`: the same checks, then the same delivery, from this process.
pub fn chat_send(
    host: &dyn ServeHost,
    target: String,
    text: String,
) -> Result<ChatReceipt, String> {
    let request = ChatSendRequest {
        target,
        text,
        notify: false,
    };
    chat_send_request(host, request)
}

/// `chat_send` with everything a request can say.
pub fn chat_send_request(
    host: &dyn ServeHost,
    request: ChatSendRequest,
) -> Result<ChatReceipt, String> {
    let ChatSendRequest {
        target,
        text,
        notify,
    } = request;
    host.ready()?;
    let target = target.trim().to_string();
    if target.is_empty() {
        return Err("choose a chat to message".to_string());
    }
    if text.trim().is_empty() {
        return Err("the message text is empty".to_string());
    }
    let (store, me) = open()?;
    let env = |name: &str| std::env::var(name).ok();
    let chats = listed(&store)?;
    let sessions = chats.sessions();
    let from = identify(sessions, &env, None).map_err(|e| e.to_string())?;
    let outcome = chat::send_from_roster(&store, &me, &from, &target, &text, notify, sessions)
        .map_err(|e| e.to_string())?;
    Ok(ChatReceipt {
        msg_id: outcome.msg_id,
        chat: outcome.to.display,
        state: outcome.status,
        detail: outcome.detail,
    })
}

/// A message a chat here has not read yet (`chat inbox`: unread only, not marked read).
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// The message id, which `reply` takes.
    id: String,
    /// The chat whose inbox holds it.
    chat: String,
    from: String,
    body: String,
    received_ms: u64,
    /// No reply expected; `reply` to it is refused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    notify: bool,
}

/// The unread messages of every chat here, newest first, and how many the size cap dropped.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatInbox {
    messages: Vec<ChatMessage>,
    evicted: u64,
}

pub fn chat_inbox(host: &dyn ServeHost) -> Result<ChatInbox, String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let chats = listed(&store)?;
    unread(&store, chats.sessions())
}

fn unread(store: &Store, sessions: &[LocalSession]) -> Result<ChatInbox, String> {
    let mut inbox = ChatInbox::default();
    for session in sessions {
        let refused = store.refused_inbox(&session.id);
        let entries = store
            .take_unread_ack(&session.id, None, false)
            .map_err(|e| e.to_string())?;
        inbox.evicted += store.inbox_evicted(&session.id);
        inbox.messages.extend(
            entries
                .into_iter()
                .filter(|entry| !refused.contains(&entry.env.id))
                .map(|entry| ChatMessage {
                    notify: entry.env.notify,
                    id: entry.env.id,
                    chat: session.name.clone(),
                    from: entry.env.from.name,
                    body: entry.env.body,
                    received_ms: entry.received,
                }),
        );
    }
    inbox
        .messages
        .sort_by(|a, b| (b.received_ms, &b.id).cmp(&(a.received_ms, &a.id)));
    Ok(inbox)
}

/// The most messages one inbox page holds.
const PAGE_CAP: usize = 500;

/// One page of the unread messages, newest first.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatInboxPage {
    messages: Vec<ChatMessage>,
    evicted: u64,
    /// Every unread message, this page's included.
    total: usize,
    /// What `before` takes for the next older page; `None` on the last one.
    next: Option<String>,
}

/// `chat_inbox` in pages: the newest `limit` (1 to 500) unread messages older than `before`, a
/// `next` of an earlier page. Nothing is marked read.
pub fn chat_inbox_page(
    host: &dyn ServeHost,
    before: Option<String>,
    limit: usize,
) -> Result<ChatInboxPage, String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let chats = listed(&store)?;
    page(unread(&store, chats.sessions())?, before.as_deref(), limit)
}

/// The page of `inbox`, which is newest first. The cursor names the last message handed out, so
/// a message that arrives between two pages neither repeats nor hides one.
fn page(inbox: ChatInbox, before: Option<&str>, limit: usize) -> Result<ChatInboxPage, String> {
    let before = before
        .map(|cursor| {
            cursor
                .split_once(':')
                .and_then(|(at, id)| Some((at.parse::<u64>().ok()?, id.to_string())))
                .ok_or_else(|| "not an inbox page cursor".to_string())
        })
        .transpose()?;
    let limit = limit.clamp(1, PAGE_CAP);
    let total = inbox.messages.len();
    let mut older: Vec<ChatMessage> = inbox
        .messages
        .into_iter()
        .filter(|m| {
            before
                .as_ref()
                .is_none_or(|(at, id)| (m.received_ms, &m.id) < (*at, id))
        })
        .collect();
    let more = older.len() > limit;
    older.truncate(limit);
    let next = older
        .last()
        .filter(|_| more)
        .map(|m| format!("{}:{}", m.received_ms, m.id));
    Ok(ChatInboxPage {
        messages: older,
        evicted: inbox.evicted,
        total,
        next,
    })
}

/// The inbox without its messages: how many are unread, and a `generation` that changes when
/// that may have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    generation: String,
    unread: usize,
    evicted: u64,
}

/// What a closed inbox polls. The inbox files are read only when the generation is new.
pub fn chat_summary(host: &dyn ServeHost) -> Result<ChatSummary, String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let chats = listed(&store)?;
    Ok(summary(&store, chats.sessions()))
}

fn summary(store: &Store, sessions: &[LocalSession]) -> ChatSummary {
    static LAST: Mutex<Option<ChatSummary>> = Mutex::new(None);
    let mut stamps = format!("{}\n", store.root().display());
    for session in sessions {
        stamps.push_str(&session.id);
        stamps.push('=');
        stamps.push_str(&store.inbox_stamp(&session.id));
        stamps.push('\n');
    }
    // Taken before the files are read: a change made while they are read gives a new
    // generation at the next ask.
    let generation = rightkit_fs::digest::sha256_bytes(stamps.as_bytes());
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(known) = last.as_ref().filter(|k| k.generation == generation) {
        return known.clone();
    }
    let now = ChatSummary {
        unread: sessions.iter().map(|s| store.unread_count(&s.id)).sum(),
        evicted: sessions.iter().map(|s| store.inbox_evicted(&s.id)).sum(),
        generation,
    };
    *last = Some(now.clone());
    now
}

/// What became of the messages sent from here since `cursor`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatReceipts {
    updates: Vec<Update>,
    /// What `after` takes next time.
    cursor: u64,
}

/// The receipt updates of `chat_send`'s messages numbered after `after` (0: every one kept).
/// Nothing is marked read.
pub fn chat_receipts(host: &dyn ServeHost, after: u64) -> Result<ChatReceipts, String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    Ok(receipts(&store, after))
}

fn receipts(store: &Store, after: u64) -> ChatReceipts {
    let mut updates = store.receipts_after(chat::CLI_CALLER_ID, 0);
    let newest = updates.iter().map(|u| u.seq).max().unwrap_or(0);
    // A cursor past the newest is from a list since removed, whose numbers started again.
    if after <= newest {
        updates.retain(|u| u.seq > after);
    }
    ChatReceipts {
        updates,
        cursor: newest,
    }
}

/// What a new link reported: its name, its ssh host, the chats it lists and the name it gave.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLinked {
    device: String,
    ssh: String,
    chats: usize,
    their_name: String,
}

/// `chat link <device> <ssh-host> [--<cli> PATH]`. `links::add` checks the link over ssh before
/// saving it, so this waits on the network. `cli` defaults to the brand's command (on PATH).
pub fn chat_link(
    host: &dyn ServeHost,
    device: String,
    ssh_host: String,
    cli: Option<String>,
) -> Result<ChatLinked, String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    let cli = cli
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or(&brand().cli)
        .to_string();
    let link = Link {
        device: device.trim().to_string(),
        ssh: ssh_host.trim().to_string(),
        cli,
        ..Link::default()
    };
    let listing = links::add(&store, link.clone())?;
    Ok(ChatLinked {
        device: link.device,
        ssh: link.ssh,
        chats: listing.chats.len(),
        their_name: listing.device,
    })
}

/// `chat unlink <device>`: removes the saved link; nothing is contacted.
pub fn chat_unlink(host: &dyn ServeHost, device: String) -> Result<(), String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    if links::remove(&store, &device)? {
        Ok(())
    } else {
        Err(format!("no link named {device}"))
    }
}

/// What a host supplies for `@` calls.
pub trait CallHost: ServeHost {
    /// The configured profiles, models and agents, read fresh for each call.
    fn call_setup(&self) -> CallSetup;
    /// The text of one explicitly shared reference; `None` refuses the call.
    fn call_context(&self, _reference: &str) -> Option<String> {
        None
    }
}

/// How long a call waits for its answer.
const CALL_TTL_MS: u64 = 24 * 3600 * 1000;

/// What the `@` picker offers (`ChatCallClient.catalog`).
pub fn chat_call_catalog(host: &dyn CallHost) -> Result<Catalog, String> {
    host.ready()?;
    let (store, me) = open()?;
    let chats = listed(&store)?;
    let peers = chat::all_peers_from(&store, &me, chats.sessions());
    Ok(call_adapters::catalog(&host.call_setup(), &peers))
}

/// Make the owner's call (`ChatCallClient.call`); only the host's own composer may reach this.
/// Asking again with the same `call_id` never sends twice. A model or agent call returns when
/// its chat has answered, so this blocks.
pub fn chat_call(
    host: &dyn CallHost,
    call_id: String,
    target: CallTo,
    brief: String,
    context_refs: Vec<String>,
) -> Result<CardUpdate, String> {
    host.ready()?;
    let (store, me) = open()?;
    call_in(host, &store, &me, call_id, target, brief, context_refs)
}

fn call_in(
    host: &dyn CallHost,
    store: &Store,
    me: &chat::Identity,
    call_id: String,
    target: CallTo,
    brief: String,
    context_refs: Vec<String>,
) -> Result<CardUpdate, String> {
    let calls = Calls::new(store);
    let text = |e: CallError| e.to_string();
    let now = now_ms();
    let known = match calls.get(&call_id, now) {
        Ok(known) if known.intent.target.target == target && known.intent.brief == brief => {
            if known.state != CallState::Queued {
                return Ok(call_adapters::card_of(&known, now));
            }
            Some(known)
        }
        Ok(_) => return Err("this call id has a different call".into()),
        Err(CallError::NotFound) => None,
        Err(e) => return Err(text(e)),
    };
    // Before anything is recorded: a recorded call is sent even when this request fails.
    let chats = match (listed(store), &known) {
        (Ok(chats), _) => chats,
        (Err(_), Some(known)) => return Ok(call_adapters::card_of(known, now)),
        (Err(why), None) => return Err(why),
    };
    if known.is_none() {
        let context = context_refs
            .iter()
            .map(|r| {
                host.call_context(r)
                    .ok_or_else(|| format!("cannot share {r}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let authority = match target {
            CallTo::NewModelChat { .. } => Authority::NoTools,
            _ => Authority::ReadOnly,
        };
        let intent = CallIntent {
            call_id: call_id.clone(),
            origin: Origin {
                device: me.alias.clone(),
                session_id: "composer".into(),
                requester: Requester::Owner,
            },
            parent_thread: "composer".into(),
            parent_message: call_id.clone(),
            target: CallTarget::new(target),
            brief,
            context,
            expires_ms: now + CALL_TTL_MS,
            authority,
        };
        calls.create(intent, None, now).map_err(text)?;
    }
    let peers = chat::all_peers_from(store, me, chats.sessions());
    let setup = host.call_setup();
    let adapter = Adapter {
        store,
        me,
        sessions: chats.sessions(),
        peers: &peers,
        setup: &setup,
    };
    let record = match calls.dispatch(&call_id, &adapter, now) {
        // The queue's runner took it first.
        Err(CallError::State(_)) => calls.get(&call_id, now),
        sent => sent,
    }
    .map_err(text)?;
    Ok(call_adapters::card_of(&record, now_ms()))
}

/// Card changes since a cursor.
#[derive(Serialize)]
pub struct ChatCallUpdates {
    updates: Vec<CardUpdate>,
    /// What `after` takes next time.
    cursor: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Numbered {
    last: u64,
    cards: BTreeMap<String, (u64, CardUpdate)>,
}

/// The chat folders whose queue a thread of this process is sending, and the last failure of one
/// that no poll has reported yet.
#[derive(Default)]
struct Runners {
    running: BTreeSet<PathBuf>,
    failed: BTreeMap<PathBuf, String>,
}

static RUNNERS: Mutex<Runners> = Mutex::new(Runners {
    running: BTreeSet::new(),
    failed: BTreeMap::new(),
});

fn runners() -> std::sync::MutexGuard<'static, Runners> {
    RUNNERS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Held by the one thread sending the queue of a chat folder.
struct Runner(PathBuf);

impl Runner {
    fn claim(root: PathBuf) -> Option<Runner> {
        // `then`, not `then_some`: a refused claim must not release the holder's.
        let claimed = runners().running.insert(root.clone());
        claimed.then(|| Runner(root))
    }

    fn failed(&self, why: String) {
        sendlog::event(
            rightkit_logs::Level::Warn,
            "chat.call.queue.failed",
            serde_json::json!({ "error": why }),
        );
        runners().failed.insert(self.0.clone(), why);
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.failed("it stopped unexpectedly".into());
        }
        runners().running.remove(&self.0);
    }
}

/// Send the queued calls on a thread of their own, unless one already does.
fn run_queue(
    host: &dyn CallHost,
    store: &Store,
    me: &chat::Identity,
) -> Result<Option<JoinHandle<()>>, String> {
    let Some(runner) = Runner::claim(store.root().to_path_buf()) else {
        return Ok(None);
    };
    let chats = listed(store)?;
    let sessions = chats.sessions().to_vec();
    let peers = chat::all_peers_from(store, me, &sessions);
    let setup = host.call_setup();
    let (store, me) = (store.clone(), me.clone());
    std::thread::Builder::new()
        .name("chat-calls".into())
        .spawn(move || {
            let adapter = Adapter {
                store: &store,
                me: &me,
                sessions: &sessions,
                peers: &peers,
                setup: &setup,
            };
            if let Err(e) = Calls::new(&store).run_queued(&adapter, now_ms()) {
                runner.failed(e.to_string());
            }
        })
        .map(Some)
        .map_err(|e| format!("the queued calls could not be run: {e}"))
}

/// Take in replies, start sending what was waiting for a busy target and give the cards that
/// changed after `after` (0: every one kept). This is how a later result reaches its card. The
/// queue is sent on a thread of this process, which must therefore keep running; its failure is
/// the error of a later call. A finished call may be dropped once its card is kept here, and the
/// card once a later `after` acknowledges it.
pub fn chat_call_updates(host: &dyn CallHost, after: u64) -> Result<ChatCallUpdates, String> {
    host.ready()?;
    let (store, me) = open()?;
    updates_in(host, &store, &me, after).map(|(updates, _)| updates)
}

fn updates_in(
    host: &dyn CallHost,
    store: &Store,
    me: &chat::Identity,
    after: u64,
) -> Result<(ChatCallUpdates, Option<std::thread::JoinHandle<()>>), String> {
    if let Some(why) = runners().failed.remove(store.root()) {
        return Err(format!("the queued calls could not be run: {why}"));
    }
    let calls = Calls::new(store);
    let text = |e: CallError| e.to_string();
    let now = now_ms();
    let folder = Store::at_chat_folder(&store.root().join("calls"));
    // Only numbers handed out before this request can have been seen.
    let numbered = folder.read_state::<Numbered>("updates.json");
    let acknowledged = if after <= numbered.map_or(0, |n| n.last) {
        after
    } else {
        0
    };
    let mut waiting = false;
    for call in calls.list(now).map_err(text)? {
        waiting |= call.state == CallState::Queued;
        if matches!(call.state, CallState::Running | CallState::Unknown)
            && let Some(answer) = call_adapters::reply_of(store, &call.intent.call_id)
        {
            let report = CallReport {
                execution: None,
                outcome: Outcome::Answered(answer),
            };
            calls
                .settle(&call.intent.call_id, report, now)
                .map_err(text)?;
        }
    }
    let runner = match waiting {
        true => run_queue(host, store, me)?,
        false => None,
    };
    let now = now_ms();
    calls
        .land(now, |call| {
            let card = call_adapters::card_of(call, now);
            folder.update_state("updates.json", |numbered: &mut Numbered| {
                numbered.take(card);
            })
        })
        .map_err(text)?;
    let kept = calls.list(now).map_err(text)?;
    let mut out = ChatCallUpdates {
        updates: Vec::new(),
        cursor: 0,
    };
    folder
        .update_state("updates.json", |numbered: &mut Numbered| {
            let ids: BTreeSet<&str> = kept.iter().map(|c| c.intent.call_id.as_str()).collect();
            numbered
                .cards
                .retain(|id, card| card.0 > acknowledged || ids.contains(id.as_str()));
            let cards = kept.iter().map(|c| call_adapters::card_of(c, now));
            out = number(numbered, cards.collect(), after);
        })
        .map_err(|e| e.to_string())?;
    Ok((out, runner))
}

/// For the one process that makes calls, at its start: calls left in flight are `unknown`.
pub fn chat_call_recover(host: &dyn CallHost) -> Result<(), String> {
    host.ready()?;
    let store = Store::open_default().map_err(|e| e.to_string())?;
    Calls::new(&store)
        .recover(now_ms())
        .map_err(|e| e.to_string())
}

impl Numbered {
    /// Keep `card`, under the next number when it changed.
    fn take(&mut self, card: CardUpdate) {
        if self
            .cards
            .get(&card.call_id)
            .is_none_or(|(_, known)| *known != card)
        {
            self.last += 1;
            self.cards.insert(card.call_id.clone(), (self.last, card));
        }
    }
}

/// Give each changed card the next number and return those numbered after `after`.
fn number(numbered: &mut Numbered, cards: Vec<CardUpdate>, after: u64) -> ChatCallUpdates {
    for card in cards {
        numbered.take(card);
    }
    // A cursor past the newest is from numbers since removed.
    let after = if after > numbered.last { 0 } else { after };
    let mut newer: Vec<&(u64, CardUpdate)> =
        numbered.cards.values().filter(|c| c.0 > after).collect();
    newer.sort_by_key(|c| c.0);
    ChatCallUpdates {
        updates: newer.into_iter().map(|c| c.1.clone()).collect(),
        cursor: numbered.last,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::super::call_adapters::{CallModel, CallProfile, CardState};
    use super::super::calls::{CallIntent, CallTarget, Origin, Requester};
    use super::super::envelope::{Envelope, Sender, Target, now_ms};
    use super::super::hub::{SCANNING_ANSWER, test_lane};
    use super::super::receipts::Update;
    use super::{
        Authority, CallHost, CallSetup, CallTo, Calls, ChatInbox, ChatMessage, Numbered, ServeHost,
        Store, call_in, chat, listed, page, receipts, summary, updates_in,
    };

    #[test]
    fn peers_inbox_and_send_refuse_with_scanning_before_the_first_snapshot() {
        let store = test_lane::store("serve");
        let _lane = test_lane::hold();
        assert_eq!(listed(&store).err().as_deref(), Some(SCANNING_ANSWER));
        test_lane::publish_for(&store, vec![test_lane::chat("s-serve")]);
        let chats = listed(&store).map(|c| c.sessions().len());
        assert_eq!(chats, Ok(1));
    }

    struct Host(CallSetup);

    impl ServeHost for Host {
        fn ready(&self) -> Result<(), String> {
            Ok(())
        }
    }

    impl CallHost for Host {
        fn call_setup(&self) -> CallSetup {
            self.0.clone()
        }
    }

    fn me() -> chat::Identity {
        chat::local_identity(&test_lane::store("serve-me")).expect("a name")
    }

    fn model() -> CallTo {
        CallTo::NewModelChat {
            provider: "claude".into(),
            profile: "work".into(),
            model: "some-model".into(),
        }
    }

    fn model_intent(id: &str, model: &str) -> CallIntent {
        CallIntent {
            call_id: id.into(),
            origin: Origin {
                device: "here".into(),
                session_id: "composer".into(),
                requester: Requester::Owner,
            },
            parent_thread: "composer".into(),
            parent_message: id.into(),
            target: CallTarget::new(CallTo::NewModelChat {
                provider: "claude".into(),
                profile: "work".into(),
                model: model.into(),
            }),
            brief: "question".into(),
            context: Vec::new(),
            expires_ms: now_ms() + 3_600_000,
            authority: Authority::NoTools,
        }
    }

    fn scratch(name: &str) -> (std::path::PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("chat-{name}-{}", crate::chat::random_hex(8)));
        std::fs::create_dir_all(&dir).expect("a folder");
        let store = Store::new(&dir);
        (dir, store)
    }

    #[test]
    fn a_call_refused_while_scanning_records_nothing() {
        let (dir, store) = scratch("call-scanning");
        let _lane = test_lane::hold();
        let refused = call_in(
            &Host(CallSetup::default()),
            &store,
            &me(),
            "a".into(),
            model(),
            "question".into(),
            Vec::new(),
        );
        assert_eq!(refused.err().as_deref(), Some(SCANNING_ANSWER));
        assert!(Calls::new(&store).list(now_ms()).expect("calls").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_delivered_answer_is_pruned_only_after_its_card_is_kept_and_then_acknowledged() {
        let (dir, store) = scratch("call-prune");
        let _lane = test_lane::hold();
        test_lane::publish_for(&store, Vec::new());
        let calls = Calls::new(&store);
        calls
            .create(model_intent("seed", "some-model"), None, now_ms())
            .expect("made");
        calls.decline("seed", now_ms()).expect("declined");
        Store::at_chat_folder(&store.root().join("calls"))
            .update_state("calls.json", |book: &mut serde_json::Value| {
                let seed = book["calls"]["seed"].clone();
                for n in 0..500_u64 {
                    let id = format!("c{n}");
                    let mut call = seed.clone();
                    call["call_id"] = id.clone().into();
                    call["created_ms"] = (now_ms() + n).into();
                    book["calls"][id] = call;
                }
            })
            .expect("seeded");
        let host = Host(CallSetup::default());
        let (first, _) = updates_in(&host, &store, &me(), 0).expect("updates");
        assert_eq!(first.updates.len(), 501);
        assert_eq!(calls.list(now_ms()).expect("calls").len(), 500);
        let kept = || {
            Store::at_chat_folder(&store.root().join("calls"))
                .read_state::<Numbered>("updates.json")
                .expect("cards")
                .cards
                .len()
        };
        assert_eq!(kept(), 501);
        let (second, _) = updates_in(&host, &store, &me(), first.cursor).expect("updates");
        assert!(second.updates.is_empty());
        assert_eq!(kept(), 500);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    fn program(dir: &std::path::Path, body: &str) -> Host {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude.sh");
        let script = format!("#!/bin/sh\nD='{}'\n{body}\n", dir.display());
        std::fs::write(&path, script).expect("written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("mode");
        Host(CallSetup {
            profiles: vec![CallProfile {
                provider: "claude".into(),
                name: "work".into(),
                config_dir: dir.to_path_buf(),
                unavailable: None,
            }],
            models: ["some-model", "other-model"]
                .map(|model| CallModel {
                    provider: "claude".into(),
                    profile: "work".into(),
                    model: model.into(),
                    label: "Some".into(),
                })
                .to_vec(),
            agents: Vec::new(),
            claude: Some(path),
        })
    }

    #[cfg(unix)]
    const WAIT_FOR_GO: &str = "cat >/dev/null\necho . >>\"$D/starts\"\nn=0\n\
        while [ ! -e \"$D/go\" ] && [ $n -lt 100 ]; do sleep 0.05; n=$((n+1)); done\n";

    #[cfg(unix)]
    #[test]
    fn a_poll_returns_while_the_queue_runs_and_starts_no_second_runner() {
        let (dir, store) = scratch("call-queue");
        let host = program(
            &dir,
            &format!("{WAIT_FOR_GO}echo '{{\"result\":\"done\"}}'"),
        );
        let _lane = test_lane::hold();
        test_lane::publish_for(&store, Vec::new());
        let calls = Calls::new(&store);
        calls
            .create(model_intent("a", "some-model"), None, now_ms())
            .expect("made");
        let (first, runner) = updates_in(&host, &store, &me(), 0).expect("updates");
        assert!(first.updates.iter().all(|c| c.state != CardState::Replied));
        calls
            .create(model_intent("b", "other-model"), None, now_ms())
            .expect("made");
        let (_, second) = updates_in(&host, &store, &me(), 0).expect("updates");
        assert!(second.is_none());
        std::fs::write(dir.join("go"), "").expect("go");
        runner.expect("a runner").join().expect("ran");
        let done = calls.get("a", now_ms()).expect("kept");
        assert_eq!(done.answer.as_deref(), Some("done"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_runner_that_cannot_keep_its_result_is_reported_by_the_next_poll() {
        let (dir, store) = scratch("call-failed");
        let book = store.root().join("calls/calls.json");
        let book = book.display();
        let host = program(
            &dir,
            &format!(
                "cat >/dev/null\ncp '{book}' \"$D/saved\"\necho broken >'{book}'\n\
                 echo '{{\"result\":\"done\"}}'"
            ),
        );
        let _lane = test_lane::hold();
        test_lane::publish_for(&store, Vec::new());
        Calls::new(&store)
            .create(model_intent("a", "some-model"), None, now_ms())
            .expect("made");
        let (_, runner) = updates_in(&host, &store, &me(), 0).expect("updates");
        runner.expect("a runner").join().expect("ran");
        std::fs::copy(dir.join("saved"), store.root().join("calls/calls.json")).expect("restored");
        let failed = updates_in(&host, &store, &me(), 0).err().expect("reported");
        assert!(
            failed.starts_with("the queued calls could not be run"),
            "{failed}"
        );
        assert!(updates_in(&host, &store, &me(), 0).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn envelope(to: &str, body: &str) -> Envelope {
        Envelope::new(
            Sender {
                device: "here".into(),
                session: "a".into(),
                name: "Planner".into(),
                harness: String::new(),
                device_id: String::new(),
            },
            Target {
                device: "here".into(),
                session: to.into(),
            },
            body,
        )
        .expect("an envelope")
    }

    #[test]
    fn the_summary_generation_changes_with_an_arrival_and_a_read() {
        let store = test_lane::store("serve-summary");
        let session = format!("s-sum-{}", now_ms());
        let sessions = vec![test_lane::chat(&session)];
        let empty = summary(&store, &sessions);
        assert_eq!(empty.unread, 0);
        assert_eq!(summary(&store, &sessions), empty);
        let seq = store
            .append_inbox(&session, &envelope(&session, "hello"))
            .expect("stored");
        let one = summary(&store, &sessions);
        assert_eq!(one.unread, 1);
        assert_ne!(one.generation, empty.generation);
        store.ack_inbox(&session, seq).expect("read");
        let read = summary(&store, &sessions);
        assert_eq!(read.unread, 0);
        assert_ne!(read.generation, one.generation);
    }

    fn message(at: u64, id: &str) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            chat: "c".into(),
            from: "f".into(),
            body: "b".into(),
            received_ms: at,
            notify: false,
        }
    }

    #[test]
    fn pages_hand_out_every_message_once_though_one_arrives_between_them() {
        let inbox = |messages| ChatInbox {
            messages,
            evicted: 0,
        };
        let ids = |messages: &[ChatMessage]| -> Vec<String> {
            messages.iter().map(|m| m.id.clone()).collect()
        };
        let old = vec![message(3, "c"), message(2, "b"), message(2, "a")];
        let first = page(inbox(old.clone()), None, 2).expect("a page");
        assert_eq!(ids(&first.messages), ["c", "b"]);
        let mut grown = vec![message(4, "d")];
        grown.extend(old);
        let second = page(inbox(grown), first.next.as_deref(), 2).expect("a page");
        assert_eq!(ids(&second.messages), ["a"]);
        assert_eq!((second.total, second.next), (4, None));
        assert!(page(inbox(Vec::new()), Some("junk"), 2).is_err());
    }

    #[test]
    fn receipts_after_a_cursor_are_only_the_newer_ones() {
        let store = test_lane::store("serve-receipts");
        let id = format!("m-{}", now_ms());
        let before = receipts(&store, 0).cursor;
        for state in ["seen", "picked-up"] {
            let update = Update {
                seq: 0,
                msg_id: id.clone(),
                state: state.into(),
                detail: String::new(),
                by: String::new(),
                to: super::chat::CLI_CALLER_ID.into(),
                ts: 0,
            };
            store
                .append_receipt(super::chat::CLI_CALLER_ID, &update)
                .expect("stored");
        }
        let all = receipts(&store, before);
        assert_eq!(all.updates.len(), 2);
        assert!(receipts(&store, all.cursor).updates.is_empty());
        assert_eq!(
            receipts(&store, all.cursor + 100).updates.len(),
            receipts(&store, 0).updates.len()
        );
    }
}
