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
use super::links;
use super::links::Link;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::sync::RwLock;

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
pub const UNREACHABLE_CODES: &[&str] = &[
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

pub fn age_words(age_ms: u64) -> String {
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
    /// Whether the live path to `device_id` runs over a relay. A provider that cannot tell says no.
    fn relayed(&self, device_id: &str) -> bool {
        let _ = device_id;
        false
    }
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

pub static PROVIDER: RwLock<Option<Arc<dyn MeshChat>>> = RwLock::new(None);

/// Install the provider this process reaches the device link through (replaces any earlier one).
pub fn set_provider(provider: Arc<dyn MeshChat>) {
    if let Ok(mut slot) = PROVIDER.write() {
        *slot = Some(provider);
    }
}

pub fn provider() -> Option<Arc<dyn MeshChat>> {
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

/// Whether the device link to `link`'s computer runs over a relay now.
pub fn relayed(link: &Link) -> bool {
    mesh_id(link).is_some_and(|id| provider().is_some_and(|p| p.relayed(id)))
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

pub fn refuse(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        code,
        message: message.into(),
    }
}

/// Put the mesh-proven sender on `env`: the caller's registry name and id replace whatever the
/// envelope said, any signature (made for an ssh link) is dropped, and `mesh` records that the
/// device link vouched for the machine. Names are cut to the envelope's own field limit.
pub fn stamp(env: &mut Envelope, caller: &Caller) {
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
pub const PEERS_CACHE: std::time::Duration = std::time::Duration::from_secs(15);

/// The `chat.peers` refusal while the hub has no snapshot yet (its first sweep is still running).
/// A refusal, not an empty listing: every asking computer, older builds included, keeps its last
/// listing of this one (`links::poll`, `cached_listing`) instead of storing no chats, and asks no
/// ssh twin (a refusal is terminal; the twin's `peers --local` would sweep the same busy disk).
pub fn scanning_refusal() -> Refusal {
    refuse(
        "scanning",
        "this computer is still listing its chats; try again in a few seconds",
    )
}
