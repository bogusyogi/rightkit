//! Chat over the device link: a paired computer is a chat link beside the ssh links.
//!
//! The device link (`pulse/phone/1` on the mesh, `engine/src/devicelink_host.rs`) carries five
//! methods between two paired computers, the same three commands an ssh link runs plus the
//! receipt update and the trace read:
//!
//! * `chat.peers`: that computer's own chats (what `<cli> chat peers --local --json` prints);
//! * `chat.deliver {envelope}`: deliver one envelope there, answered with the receipt
//!   `{msg_id, status, detail}` `<cli> chat post` prints;
//! * `chat.said {target, limit}`: what the user typed in one chat there (`<cli> chat said --local`);
//! * `chat.receipt {update}`: a receipt update for one of that computer's sending chats;
//! * `chat.trace {id}`: bounded timings for one UUID shared with the calling owner computer.
//!
//! **Who may.** The receiving engine decides per call from the caller's registry record
//! (`rightkit_mesh::devicelink::policy::authorize`): the owner's own computer (a record the owner check admitted, endorsed or
//! joined by token) or a computer holding an unexpired `reversible` grant (a chat message is a
//! reversible request; the grant is the existing effect class, `docs/device-link.md` "Grants",
//! there is no separate `chat` class). A phone is never a chat link.
//!
//! **Who is speaking.** The sender is the device the mesh authenticated, not anything the
//! envelope says: `serve` overwrites `from.device` and `from.device_id` with the caller's registry
//! name and id, clears any signature and sets `Envelope::mesh`, which `origin_of` reads as "this
//! machine is verified" (the mesh stream replaces the ssh link's chat-key signature). Delivery
//! stays at most once: `receive` keeps its journal on `(from.device, id)`, so a resend of one id
//! is a duplicate, not a second message.
//!
//! **Where a link comes from.** Nothing is stored. The process that holds the mesh (the engine)
//! installs a provider (`set_provider`); the CLI installs one that asks the engine
//! (`device.chat.links`, `device.chat.call`). A mesh link is a `Link` whose `ssh` field is
//! `mesh:<device id>` (`mesh_id`), merged with the saved ssh links by `links::all`, `find` and
//! `list_all`; the mesh link wins and the ssh link of the same computer is its fallback.

use super::envelope::Envelope;
use super::links::{self, Link};
use super::roster::{self, Peer};
use super::store::Store;
use super::{Identity, receipts, said};
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};

/// The start of a mesh link's `ssh` field; the rest is the paired device's id.
pub const PREFIX: &str = "mesh:";

pub const PEERS: &str = "chat.peers";
pub const DELIVER: &str = "chat.deliver";
pub const SAID: &str = "chat.said";
pub const RECEIPT: &str = "chat.receipt";
pub const TRACE: &str = "chat.trace";

/// Every method a device link carries for chat.
pub const METHODS: [&str; 5] = [PEERS, DELIVER, SAID, RECEIPT, TRACE];

/// A paired computer that can carry chat: its device-link id and the name it is shown under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshPeer {
    pub device_id: String,
    pub name: String,
}

/// A call over the device link that did not produce an answer. `may_have_arrived` is true only
/// when the request was written and nothing readable came back, so the other computer may have
/// acted: the caller reports `unknown`, and only for a non-answer (`SAME_ID_RETRY_CODES` in
/// links.rs) asks once more over the ssh twin with the same id (C-D19). Every other failure
/// (nothing dialled, a refusal) means nothing was delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshFailure {
    pub code: String,
    pub message: String,
    pub may_have_arrived: bool,
}

impl MeshFailure {
    pub fn new(code: &str, message: impl Into<String>, may_have_arrived: bool) -> MeshFailure {
        MeshFailure {
            code: code.to_string(),
            message: message.into(),
            may_have_arrived,
        }
    }
}

/// Failure codes that mean the device link could not be reached at all (nothing dialled, no
/// engine, a dial that ran out of time before a byte was written). Only these may let a caller
/// try another transport; every other code is a refusal or a policy answer and is terminal
/// (R05: a revoked, unauthorized, expired or unsupported peer must not reach an ssh twin).
const UNREACHABLE_CODES: &[&str] = &[
    "not_mesh",
    "mesh_off",
    "engine_unreachable",
    "host_unreachable",
    "dial_timeout",
    "call_failed",
];

impl MeshFailure {
    /// True only for a transport-unreachable failure that certainly delivered nothing. A request
    /// that may have arrived is handled in links.rs `post_traced`: a non-answer (`request_failed`,
    /// `answer_timeout`, `engine_unknown`, `engine_unresponsive`) is retried once over ssh with
    /// the same id (C-D19); anything else stays `unknown`; a refusal is terminal (R05).
    pub fn may_fall_back(&self) -> bool {
        !self.may_have_arrived && UNREACHABLE_CODES.contains(&self.code.as_str())
    }

    /// The computer was not reached and nothing was written: the call may be queued for it.
    pub fn peer_asleep(&self) -> bool {
        self.code == "host_unreachable" && !self.may_have_arrived
    }
}

impl std::fmt::Display for MeshFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

/// A method name and `params` a local caller asks to have relayed to a paired computer: the
/// params to send (absent reads as `{}`), or why the request is refused.
pub fn relay_params(method: &str, params: Option<&Value>) -> Result<Value, &'static str> {
    if !METHODS.contains(&method) {
        return Err("`method` is not a chat method");
    }
    match params {
        None | Some(Value::Null) => Ok(json!({})),
        Some(value) if value.is_object() => Ok(value.clone()),
        Some(_) => Err("`params` is an object"),
    }
}

/// The answer to a relayed call: the other computer's result, or why none came.
pub fn relay_reply(called: Result<Value, MeshFailure>) -> Value {
    match called {
        Ok(result) => json!({ "ok": true, "result": result }),
        Err(failure) => json!({
            "ok": false, "code": failure.code, "message": failure.message,
            "mayHaveArrived": failure.may_have_arrived,
        }),
    }
}

/// The message id a queued call is answered with: `deliver` is answered with a "queued" receipt
/// carrying `detail()`, a receipt update as stored, and nothing else may be queued.
pub fn queued_answer(
    method: &str,
    params: &Value,
    detail: impl FnOnce() -> String,
) -> Option<Value> {
    match method {
        DELIVER => {
            let env = links::decode_envelope(params.get("envelope")?.as_str()?).ok()?;
            Some(json!({
                "msg_id": env.id,
                "status": "queued",
                "detail": detail(),
            }))
        }
        RECEIPT => Some(json!({ "ok": true, "stored": true })),
        _ => None,
    }
}

/// Whether a saved ssh link to the same computer as paired device `device_id` answers within
/// `wait`: then a message goes over it now instead of being queued.
pub fn ssh_twin_answers(
    device_id: &str,
    wait: std::time::Duration,
    store_failed: impl FnOnce(std::io::Error),
) -> bool {
    let store = match Store::open_default() {
        Ok(store) => store,
        Err(error) => {
            store_failed(error);
            return false;
        }
    };
    links()
        .iter()
        .find(|link| mesh_id(link) == Some(device_id))
        .and_then(|link| links::twin_of(&store, link))
        .is_some_and(|twin| {
            links::list_chats_identified(&twin, Some(std::time::Instant::now() + wait)).is_ok()
        })
}

/// A queued delivery was answered later: tell the sending chat what became of it.
pub fn settle_queued(params: &Value, answer: &Value, store_failed: impl FnOnce(std::io::Error)) {
    use super::ReceiptState;
    let Some(env) = params["envelope"]
        .as_str()
        .and_then(|text| links::decode_envelope(text).ok())
    else {
        return;
    };
    let store = match Store::open_default() {
        Ok(store) => store,
        Err(error) => return store_failed(error),
    };
    match ReceiptState::parse(answer["status"].as_str().unwrap_or("")) {
        Some(state @ (ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Held)) => {
            receipts::late_delivered(
                &store,
                &env.to.session,
                &env,
                state,
                super::envelope::now_ms()
                    .saturating_sub(env.ts)
                    .max(receipts::LATE_AFTER_MS),
            );
        }
        Some(ReceiptState::Refused | ReceiptState::Unsupported) => receipts::refused_by_owner(
            &store,
            &env.to.session,
            &env,
            answer["detail"].as_str().unwrap_or(""),
        ),
        _ => {}
    }
}

/// The timing span of one attempt at a `deliver` call, keyed by the message id; none for other
/// methods or when the envelope or the store cannot be read.
pub fn deliver_span(
    method: &str,
    params: &Value,
    stage: &'static str,
) -> Option<super::trace::Span> {
    if method != DELIVER {
        return None;
    }
    params
        .get("envelope")
        .and_then(Value::as_str)
        .and_then(|encoded| links::decode_envelope(encoded).ok())
        .and_then(|env| {
            Store::open_default()
                .ok()
                .map(|store| super::trace::start(&store, &env.id, stage))
        })
}

/// How the provider's last lookup of the paired computers went (#500: a failed lookup used to
/// read as "no paired computers", and names and targets changed between runs with no error).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeersState {
    /// Why the lookup failed; `None` when it answered.
    pub error: Option<String>,
    /// When the lookup failed and a saved list stands in: how old that list is (ms).
    pub list_age_ms: Option<u64>,
}

impl PeersState {
    /// The sentence `<cli> chat status` and `peers` print; `None` when the lookup answered.
    pub fn note(&self) -> Option<String> {
        let error = self.error.as_ref()?;
        Some(match self.list_age_ms {
            Some(age) => super::brand::branded(&format!(
                "device link: could not ask @product@ for the paired computers ({error}); using the list saved {} ago",
                age_words(age)
            )),
            None => super::brand::branded(&format!(
                "device link: could not ask @product@ for the paired computers ({error}); no saved list, so only ssh links are used"
            )),
        })
    }
}

fn age_words(age_ms: u64) -> String {
    let secs = age_ms / 1000;
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}min", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// What reaches paired computers: the engine's mesh, or the CLI's connection to the engine.
pub trait MeshChat: Send + Sync {
    /// The paired computers (never phones) chat may be tried with. A provider whose lookup can
    /// fail answers with its last good list then, and says so in `state`.
    fn peers(&self) -> Vec<MeshPeer>;
    /// How the last `peers` went.
    fn state(&self) -> PeersState {
        PeersState::default()
    }
    /// One call to a paired computer's `method` with `params`: its answer, or why none came.
    fn call(&self, device_id: &str, method: &str, params: Value) -> Result<Value, MeshFailure>;
    /// `call` for a read-only question that must not hold the caller long: a provider that
    /// can bound its wait answers within `wait` or fails; the default is `call`.
    fn call_within(
        &self,
        device_id: &str,
        method: &str,
        params: Value,
        wait: std::time::Duration,
    ) -> Result<Value, MeshFailure> {
        let _ = wait;
        self.call(device_id, method, params)
    }
}

/// How long `status` and `peers` wait for one linked computer's `chat.peers` over the device link
/// (#582: they waited 30 to 43 s on a slow peer). Past it the link shows its last good listing as
/// unreachable (`links::poll`), the same as a computer that is down. The engine goes on with the
/// call and warms its answer cache; nothing is sent twice, a listing is a read.
pub const PEERS_WAIT: std::time::Duration = std::time::Duration::from_secs(9);

static PROVIDER: RwLock<Option<Arc<dyn MeshChat>>> = RwLock::new(None);

/// Install the provider this process reaches the device link through (replaces any earlier one).
pub fn set_provider(provider: Arc<dyn MeshChat>) {
    if let Ok(mut slot) = PROVIDER.write() {
        *slot = Some(provider);
    }
}

fn provider() -> Option<Arc<dyn MeshChat>> {
    PROVIDER.read().ok().and_then(|slot| slot.clone())
}

/// How the last lookup of the paired computers went (`PeersState`); the default when no provider
/// is installed.
pub fn peers_state() -> PeersState {
    provider().map(|p| p.state()).unwrap_or_default()
}

/// The paired device id of a mesh link; `None` for an ssh link.
pub fn mesh_id(link: &Link) -> Option<&str> {
    link.ssh.strip_prefix(PREFIX)
}

/// The mesh links of this moment: one per paired computer the provider names. Empty when no
/// provider is installed or the device link is not running.
pub fn links() -> Vec<Link> {
    provider()
        .map(|p| p.peers())
        .unwrap_or_default()
        .into_iter()
        .filter(|peer| !peer.device_id.is_empty() && !peer.name.trim().is_empty())
        .map(|peer| Link {
            device: peer.name.trim().to_string(),
            ssh: format!("{PREFIX}{}", peer.device_id),
            device_id: Some(peer.device_id),
            ..Link::default()
        })
        .collect()
}

/// One call over `link`, which must be a mesh link.
pub fn call(link: &Link, method: &str, params: Value) -> Result<Value, MeshFailure> {
    let id =
        mesh_id(link).ok_or_else(|| MeshFailure::new("not_mesh", "not a device link", false))?;
    let provider = provider().ok_or_else(|| {
        MeshFailure::new(
            "mesh_off",
            super::brand::branded(
                "the device link is not reachable from here (is @product@ running?)",
            ),
            false,
        )
    })?;
    provider.call(id, method, params)
}

/// `call` for a read-only question with a short bound (`MeshChat::call_within`, #582).
pub fn call_within(
    link: &Link,
    method: &str,
    params: Value,
    wait: std::time::Duration,
) -> Result<Value, MeshFailure> {
    let id =
        mesh_id(link).ok_or_else(|| MeshFailure::new("not_mesh", "not a device link", false))?;
    let provider = provider().ok_or_else(|| {
        MeshFailure::new(
            "mesh_off",
            super::brand::branded(
                "the device link is not reachable from here (is @product@ running?)",
            ),
            false,
        )
    })?;
    provider.call_within(id, method, params, wait)
}

/// The device that called, as the mesh proved it (never read from the request).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Caller {
    pub device_id: String,
    pub name: String,
    /// the device-link policy said "owner": the owner's own computer. A grant holder is not, and gets no
    /// verified machine, no stamped user words and no `chat.said`.
    pub owner: bool,
    /// The caller's role from this computer's registry (`PairedDevice::member_role`).
    pub role: rightkit_device_link_types::MemberRole,
}

/// A refusal of a served call, with a stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        code,
        message: message.into(),
    }
}

/// Serve one chat method for `caller`, already authorized by the engine (`rightkit_mesh::devicelink::policy::authorize`).
pub fn serve(
    store: &Store,
    caller: &Caller,
    method: &str,
    params: &Value,
) -> Result<Value, Refusal> {
    if method == TRACE {
        return serve_trace(store, caller, params);
    }
    let me = super::local_identity(store).map_err(|e| refuse("unavailable", e.to_string()))?;
    match method {
        PEERS => peers_listing(store, &me),
        DELIVER => {
            let text = params
                .get("envelope")
                .and_then(Value::as_str)
                .ok_or_else(|| refuse("invalid_params", "missing param `envelope`"))?;
            let mut env: Envelope =
                links::decode_envelope(text).map_err(|e| refuse("invalid_params", e))?;
            if caller.owner && caller.role == rightkit_device_link_types::MemberRole::Computer {
                super::trace::allow_peer(store, &env.id, &caller.device_id);
            }
            stamp(&mut env, caller);
            // A group send's chat asks for a shorter verdict wait (`links::post_traced_within`).
            let verdict = params.get("verdict_ms").and_then(Value::as_u64);
            let receipt = super::receive_within(store, &env, verdict);
            Ok(
                json!({"msg_id": receipt.msg_id, "status": receipt.state.as_str(),
                      "detail": receipt.detail}),
            )
        }
        SAID => {
            // Role as well as `owner`: a guest may carry `owner`, and this method must not rest on the engine guard alone.
            if !caller.owner || caller.role != rightkit_device_link_types::MemberRole::Computer {
                return Err(refuse(
                    "not_granted",
                    "the user's typed words are shared with the owner's own computers only",
                ));
            }
            let target = params
                .get("target")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| refuse("invalid_params", "missing param `target`"))?;
            let limit = params
                .get("limit")
                .and_then(Value::as_u64)
                .map_or(said::DEFAULT_LIMIT, |n| n as usize)
                .clamp(1, said::MAX_LIMIT);
            let (kind, session) = match target.split_once(':') {
                Some((kind, id))
                    if matches!(kind, "claude" | "codex")
                        || super::codex_hook::valid_hook_harness(kind) =>
                {
                    (Some(kind), id)
                }
                _ => (None, target),
            };
            Ok(match said::read_local(store, &me, kind, session, limit) {
                Ok(found) => {
                    let mut value = found.to_json();
                    value["ok"] = json!(true);
                    value
                }
                Err(said::SaidError::Refused(why)) => {
                    json!({"ok": false, "refused": true, "error": why})
                }
                Err(said::SaidError::Failed(why)) => {
                    json!({"ok": false, "refused": false, "error": why})
                }
            })
        }
        RECEIPT => {
            let text = params
                .get("update")
                .and_then(Value::as_str)
                .ok_or_else(|| refuse("invalid_params", "missing param `update`"))?;
            let bytes = links::unb64(text.trim())
                .ok_or_else(|| refuse("invalid_params", "`update` is not base64"))?;
            let update: receipts::Update = serde_json::from_slice(&bytes)
                .map_err(|e| refuse("invalid_params", e.to_string()))?;
            Ok(
                match receipts::apply_remote_from(store, update, Some(caller)) {
                    Ok(stored) => json!({"ok": true, "stored": stored}),
                    Err(refusal) => {
                        json!({"ok": false, "code": refusal.code, "error": refusal.error})
                    }
                },
            )
        }
        _ => Err(refuse("unknown_method", "unknown chat method")),
    }
}

/// `chat.trace`: the timings of one message, for the owner computer it was sent to or from.
fn serve_trace(store: &Store, caller: &Caller, params: &Value) -> Result<Value, Refusal> {
    if !caller.owner || caller.role != rightkit_device_link_types::MemberRole::Computer {
        return Err(refuse(
            "not_granted",
            "message traces are shared with owner computers only",
        ));
    }
    let id = params
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| super::trace::valid_id(id))
        .ok_or_else(|| refuse("invalid_params", "missing or invalid message UUID"))?;
    // A UUID is not an authorization credential: only this message's corresponding
    // authenticated peer can read its timings. No chat or message scan is performed.
    let incoming = store.reply_route(id).is_some_and(|route| {
        route.msg_id == id && route.mesh_device_id.as_deref() == Some(caller.device_id.as_str())
    });
    let sent: Option<Value> = store.read_record(&store.record_path("sent-messages", id));
    let outgoing = sent.is_some_and(|note| {
        note["msg_id"].as_str() == Some(id)
            && note["device_id"].as_str() == Some(caller.device_id.as_str())
    });
    if !incoming && !outgoing && !super::trace::allows_peer(store, id, &caller.device_id) {
        return Err(refuse(
            "not_granted",
            "no message trace shared with this peer",
        ));
    }
    let events =
        super::trace::read_local(store, id).map_err(|why| refuse("trace_unavailable", why))?;
    Ok(json!({"events": events}))
}

/// Put the mesh-proven sender on `env`: the caller's registry name and id replace whatever the
/// envelope said, any signature (made for an ssh link) is dropped, and `mesh` records that the
/// device link vouched for the machine. Names are cut to the envelope's own field limit.
fn stamp(env: &mut Envelope, caller: &Caller) {
    env.from.device = caller.name.chars().take(100).collect();
    env.from.device_id = caller.device_id.clone();
    env.mesh = caller.device_id.clone();
    env.mesh_owner = caller.owner;
    // The role is the registry's word, never the sender's.
    env.mesh_role = caller.role.as_str().to_string();
    env.sig.clear();
    if !caller.owner || caller.role == rightkit_device_link_types::MemberRole::Guest {
        // A grant holder's or a guest's claim to have proven the sending chat, and the user words
        // it stamped, are its own say-so: neither is believed. A guest passes the device-link
        // policy as owner, but what it says the user typed is not the user's.
        env.verified = false;
        env.said.clear();
    }
}

/// How long a `chat.peers` answer built from one snapshot is served again (issue #560). The
/// answer comes from the hub's scan lane snapshot (`hub::local_chats`, swept every few seconds),
/// so a chat started moments ago can be missing for one sweep plus this long. Delivery looks a
/// chat the snapshot lacks up by its id, so only the listing lags.
const PEERS_CACHE: std::time::Duration = std::time::Duration::from_secs(15);

/// The `chat.peers` refusal while the hub has no snapshot yet (its first sweep is still running).
/// A refusal, not an empty listing: every asking computer, older builds included, keeps its last
/// listing of this one (`links::poll`, `cached_listing`) instead of storing no chats, and asks no
/// ssh twin (a refusal is terminal; the twin's `peers --local` would sweep the same busy disk).
fn scanning_refusal() -> Refusal {
    refuse(
        "scanning",
        "this computer is still listing its chats; try again in a few seconds",
    )
}

/// The `chat.peers` answer, always at once (bogusyogi/pulse#849): built from the scan lane's last
/// snapshot and served from memory while that snapshot is current and the answer is younger than
/// [`PEERS_CACHE`]. It never sweeps and never waits for a sweep: the asking peer gives up after
/// 30 s, and a sweep can take minutes, after which every waiter's answer was written to a closed
/// stream. With no snapshot yet it refuses with [`scanning_refusal`].
fn peers_listing(store: &Store, me: &Identity) -> Result<Value, Refusal> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    /// The last answer built: who asked about which store, the snapshot it came from, when.
    struct Answer {
        key: String,
        snapshot_at: Instant,
        built: Instant,
        value: Value,
    }
    static CACHE: Mutex<Option<Answer>> = Mutex::new(None);
    let began = Instant::now();
    let _ = roster::take_lock_wait();
    // The answer depends on who asks about which store (N10): the key names both.
    let key = format!("{}|{}", store.root().display(), me.alias);
    let mut cache_wait = Duration::ZERO;
    // A poisoned lock (a panic while the cache was written) is recovered, once logged, and the
    // cache starts empty: it never silently turns the cache off.
    let mut lock_cache = || {
        let waited = Instant::now();
        let cache = CACHE.lock().unwrap_or_else(|poisoned| {
            eprintln!(
                "{}: the chat.peers cache lock was poisoned; recovered and cleared",
                super::brand::brand().chat_marker()
            );
            let mut cache = poisoned.into_inner();
            *cache = None;
            CACHE.clear_poison();
            cache
        });
        cache_wait += waited.elapsed();
        cache
    };
    let chats = super::hub::local_chats(store);
    let Some(snapshot) = chats.snapshot() else {
        return Err(scanning_refusal());
    };
    if let Some(answer) = lock_cache().as_ref()
        && answer.key == key
        && answer.snapshot_at == snapshot.at
        && answer.built.elapsed() < PEERS_CACHE
    {
        return Ok(answer.value.clone());
    }
    let building = Instant::now();
    let list = super::local_peers_from(store, me, &snapshot.sessions);
    let listed = building.elapsed();
    let value = listing_json_from(store, me, &list, &snapshot.sessions);
    let built = building.elapsed();
    *lock_cache() = Some(Answer {
        key,
        snapshot_at: snapshot.at,
        built: Instant::now(),
        value: value.clone(),
    });
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
    // One line per answer built (answers served from this cache are not logged): how long it took,
    // how old the snapshot was and how long its sweep ran, and how long this answer waited for a
    // lock (the snapshot's and the cache's), so a slow `chat.peers` names its cause in the hub log.
    super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.peers.sweep",
        json!({
            "durationMs": ms(began.elapsed()),
            "snapshotAgeMs": ms(snapshot.at.elapsed()),
            "sweepMs": ms(snapshot.sweep),
            "lockWaitMs": ms(roster::take_lock_wait().saturating_add(cache_wait)),
            "peersMs": ms(listed),
            "listingMs": ms(built.saturating_sub(listed)),
            "sessions": snapshot.sessions.len(),
            "pid": std::process::id(),
        }),
    );
    Ok(value)
}

/// What `<cli> chat peers --local --json` prints: this computer's chats as a linked computer
/// reads them (`links::RemoteListing` plus its device id and chat key).
pub fn listing_json(store: &Store, me: &Identity, list: &[Peer]) -> Value {
    listing_json_from(store, me, list, &roster::local_sessions(store))
}

/// [`listing_json`] from a roster sweep the caller already made.
pub fn listing_json_from(
    store: &Store,
    me: &Identity,
    list: &[Peer],
    sessions: &[roster::LocalSession],
) -> Value {
    let liveness = |id: &str| {
        sessions
            .iter()
            .find(|s| s.id == id)
            .map_or("unknown", |s| s.liveness.as_str())
            .to_string()
    };
    let rows: Vec<Value> = list
        .iter()
        .map(|p| {
            json!({"chat": p.display, "name": p.name, "device": p.device_alias,
                   "kind": p.kind, "status": p.status, "local": p.local, "id": p.id,
                   "session": p.session, "cwd": p.cwd, "updatedMs": p.updated_ms,
                   "liveness": if p.local { liveness(&p.session) } else { p.liveness.clone() },
                   "lastSeenMs": p.last_seen_ms, "wake": p.wake, "account": p.account,
                   "capability": p.capability})
        })
        .collect();
    // `chats` is what a linked computer reads (links::RemoteListing).
    json!({"device": me.alias, "deviceId": super::local_device_id(store),
           "chatKey": super::chat_public_key(store), "peers": rows,
           "claudeAccountNames": rightkit_ai_accounts::names::to_json(&rightkit_ai_accounts::names::load()),
           "chats": list.iter().filter(|p| p.local).map(|p| json!({
               "session": p.session, "name": p.name, "kind": p.kind,
               "cwd": p.cwd, "status": p.status, "updated_ms": p.updated_ms,
               "liveness": liveness(&p.session), "wake": p.wake,
               "account": p.account,
               "capability": p.capability})).collect::<Vec<_>>(),
           "notifyOnly": true,
           "hubRunning": store.relay_alive()})
}

#[cfg(test)]
mod peers_tests {
    use super::super::hub::test_lane::{chat, hold, publish_for, store};
    use super::{Identity, UNREACHABLE_CODES, peers_listing, scanning_refusal};

    #[test]
    fn chat_peers_refuses_before_the_first_snapshot_and_lists_each_new_one() {
        let store = store("peers");
        let me = Identity {
            alias: "Test Computer".to_string(),
        };
        let _lane = hold();
        let refused = peers_listing(&store, &me).map(|_| ()).map_err(|r| r.code);
        assert_eq!(refused, Err("scanning"));
        publish_for(&store, vec![chat("s-first")]);
        let first = peers_listing(&store, &me)
            .map(|v| v.to_string())
            .unwrap_or_default();
        assert!(
            first.contains("s-first") && !first.contains("s-second"),
            "{first}"
        );
        publish_for(&store, vec![chat("s-first"), chat("s-second")]);
        let second = peers_listing(&store, &me)
            .map(|v| v.to_string())
            .unwrap_or_default();
        assert!(
            second.contains("s-second"),
            "the new snapshot is listed: {second}"
        );
    }

    #[test]
    fn with_no_snapshot_chat_peers_refuses_rather_than_list_no_chats() {
        let refusal = scanning_refusal();
        assert_eq!(refusal.code, "scanning");
        // Terminal for the asker: it keeps its last listing and asks no ssh twin.
        assert!(!UNREACHABLE_CODES.contains(&refusal.code));
    }
}

/// Who `chat.said` answers (bogusyogi/rightkit#1977): the request goes through [`serve`] with the
/// role read from a registry record (`PairedDevice::member_role`), as the engine builds its caller.
#[cfg(test)]
mod said_tests {
    use super::super::hub::test_lane::store;
    use super::{Caller, Refusal, SAID, serve};
    use rightkit_device_link_types::{EffectClass, MemberRole, PairedDevice};
    use serde_json::{Value, json};

    const CHAT: &str = "0b9d6f2e-1977-4c1a-9a57-5a1d00001977";

    /// A directly paired, active Windows computer as its registry file holds it, the owner check
    /// having admitted it or not. Pairing writes no `role`.
    fn record(admit: bool) -> PairedDevice {
        serde_json::from_value(json!({
            "schema_version": 1,
            "pairing_id": "pairing-1977",
            "device": {"schema_version": 1, "device_id": "device-1977",
                       "platform": "windows", "display_name": "Test Desktop"},
            "public_key": "11".repeat(32),
            "paired_at_ms": 1,
            "revision": 1,
            "state": {"state": "active"},
            "grants": [],
            "grants_expire_at_ms": null,
            "manage_peers": false,
            "admit": admit,
        }))
        .expect("a registry record")
    }

    /// `chat.said` for the computer behind `record`; `owner` is what the device-link policy
    /// (`devicelink::policy::authorize`) says of it.
    fn said(record: &PairedDevice, owner: bool) -> Result<Value, Refusal> {
        let caller = Caller {
            device_id: record.device.device_id.clone(),
            name: "Test Desktop".to_string(),
            owner,
            role: record.member_role(),
        };
        let params = json!({"target": format!("claude:{CHAT}")});
        serve(&store("said"), &caller, SAID, &params)
    }

    fn not_granted() -> Result<Value, Refusal> {
        Err(Refusal {
            code: "not_granted",
            message: "the user's typed words are shared with the owner's own computers only"
                .to_string(),
        })
    }

    /// The positive control: an admitted desktop gets past the refusal and reaches the transcript
    /// reader, which answers that there is no such chat here.
    #[test]
    fn chat_said_answers_an_admitted_desktop() {
        use rightkit_device_link_types::registry::MemberRole;
        // The transcript reader searches the account's Claude folders unless `CLAUDE_CONFIG_DIR`
        // names one, so the body runs in a child of this test binary with a scratch folder.
        const CHILD: &str = "RIGHTKIT_SAID_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let scratch =
                std::env::temp_dir().join(format!("chat-said-config-{}", std::process::id()));
            std::fs::create_dir_all(&scratch).expect("a scratch folder");
            let (_, module) = module_path!().split_once("::").expect("a module path");
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .arg(format!("{module}::chat_said_answers_an_admitted_desktop"))
                .args(["--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("CLAUDE_CONFIG_DIR", &scratch)
                .output()
                .expect("run the child test");
            let _ = std::fs::remove_dir_all(&scratch);
            let report = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{report}");
            assert!(
                report.contains("1 passed"),
                "the child ran no test: {report}"
            );
            return;
        }
        let desktop = record(true);
        // A record that holds `admit` and no stored role reads as a computer (ac9aae784).
        assert_eq!(desktop.member_role(), MemberRole::Computer);
        let me = super::super::local_identity(&store("said"))
            .map(|me| me.alias)
            .unwrap_or_default();
        assert_eq!(
            said(&desktop, true),
            Ok(json!({"ok": false, "refused": true,
                      "error": format!("no claude transcript for chat {CHAT} on {me}")}))
        );
    }

    #[test]
    fn chat_said_refuses_a_guest() {
        let mut guest = record(true);
        guest.guest = Some(
            serde_json::from_value(json!({
                "minted_by": "device-owner",
                "approved_ms": 1,
                "lease_expires_ms": u64::MAX,
                "idle_ms": u64::MAX,
                "check_code": "1-2-3",
            }))
            .expect("a guest pass"),
        );
        // The policy calls a guest "owner", so only its role refuses it.
        assert_eq!(said(&guest, true), not_granted());
    }

    #[test]
    fn chat_said_refuses_a_server() {
        let mut server = record(true);
        server.role = MemberRole::Server;
        assert_eq!(said(&server, true), not_granted());
    }

    #[test]
    fn chat_said_refuses_a_record_with_admit_false() {
        // `owner` as for a record the policy admits another way (a bound owner-check key).
        assert_eq!(said(&record(false), true), not_granted());
    }

    #[test]
    fn chat_said_refuses_a_computer_holding_only_a_grant() {
        let mut holder = record(false);
        holder.role = MemberRole::Computer;
        holder.grants = vec![EffectClass::Reversible];
        assert_eq!(said(&holder, false), not_granted());
    }
}
