//! What a paired computer asks of this one, each behind its own gate, and what this computer asks
//! of a paired computer.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_chat_bridge::chat::mesh::{self as chat_mesh, MeshFailure, MeshPeer, PeersState};
use rightkit_mesh::devicelink::guest_duty::{
    device_label as device_name, platform_word as platform_text,
};
use rightkit_mesh::devicelink::{MemberRole, PairedDevice, phone_service, policy};
use rightkit_mesh::link_call::{self, CallFailed, CallMark, RedialWaits, RedialWatch, Route};
use rightkit_mesh::mail_route::MailItem;
use rightkit_mesh::{MeshError, PathLabel, PeerInfo, PeerTrust, RegistryTrust, SyncMesh};
use serde_json::{Value, json};

use crate::consts::{MESH_CALL_WAIT, MESH_DIAL_WAIT, MESH_LINE_MAX, SSH_PROBE_WAIT};
use crate::error::{HostError, str_param};
use crate::google_carry::google_install_here;
use crate::live::LiveMesh;
use crate::log;
use crate::ports::{PeerFeature, Ports, Say};
use crate::settings;
use crate::share_link::mesh_device;
use crate::util::{audit, lock, now_ms, short};

fn chat_enabled(p: &Ports) -> Result<(), HostError> {
    if settings::chat_over_link(p) {
        Ok(())
    } else {
        Err(HostError::new(
            "chat_over_device_link_off",
            p.say(Say::ChatOff),
        ))
    }
}

/// The params of a request, or an empty object when it carries none.
fn params_of<'a>(request: &'a Value, empty: &'a Value) -> &'a Value {
    request
        .get("params")
        .filter(|p| p.is_object())
        .unwrap_or(empty)
}

pub(crate) fn serve_chat(
    p: &Ports,
    record: &PairedDevice,
    method: &str,
    request: &Value,
) -> Result<Value, HostError> {
    if policy::is_phone_platform(&platform_text(&record.device.platform)) {
        return Err(HostError::new(
            "forbidden",
            "chat over the device link is for paired computers only",
        ));
    }
    chat_enabled(p)?;
    let rule = policy::authorize_chat(record, now_ms())
        .map_err(|why| HostError::new("not_granted", why))?;
    if method == "chat.trace" && !policy::is_owner_role(record, rule, MemberRole::Computer) {
        return Err(HostError::new(
            "not_granted",
            "message traces are shared with owner computers only",
        ));
    }
    let empty = json!({});
    let params = params_of(request, &empty);
    let store = rightkit_chat_bridge::chat::store::Store::open_default()
        .map_err(|e| HostError::retry("chat_unavailable", e.to_string()))?;
    let caller = chat_caller(record, rule);
    if let Some(answer) = rightkit_chat_bridge::chat::cross_user::forward(&caller, method, params)
        .map_err(|e| HostError::new("chat_bridge_unavailable", e))?
    {
        return Ok(answer);
    }
    chat_mesh::serve(&store, &caller, method, params)
        .map_err(|refusal| HostError::new(refusal.code, refusal.message))
}

/// Who chat is told the caller is.
fn chat_caller(record: &PairedDevice, rule: &str) -> chat_mesh::Caller {
    chat_mesh::Caller {
        device_id: record.device.device_id.clone(),
        name: device_name(&record.device),
        // Never for a computer that is only on the account's list: it chats as itself.
        owner: rule == "owner",
        role: record.member_role(),
    }
}

pub(crate) fn serve_usage(p: &Ports, record: &PairedDevice) -> Result<Value, HostError> {
    let rule =
        policy::authorize(record, now_ms()).map_err(|why| HostError::new("not_granted", why))?;
    if !policy::is_owner_role(record, rule, MemberRole::Computer) {
        return Err(HostError::new(
            "not_granted",
            "Claude usage is shared with your own computers only",
        ));
    }
    Ok(p.work.usage())
}

pub(crate) fn serve_google_install(
    p: &Ports,
    record: &PairedDevice,
    request: &Value,
) -> Result<Value, HostError> {
    if !policy::is_own_computer(record) {
        return Err(HostError::new(
            "forbidden",
            "a Google sign-in is accepted from the owner's own computers only",
        ));
    }
    let rule =
        policy::authorize(record, now_ms()).map_err(|why| HostError::new("not_granted", why))?;
    if !policy::is_owner_role(record, rule, MemberRole::Computer) {
        return Err(HostError::new(
            "not_granted",
            "a Google sign-in is accepted from the owner's own computers only",
        ));
    }
    let outcome = google_install_here(p, request);
    audit(
        "google.install",
        json!({
            "device": short(&record.device.device_id),
            "outcome": match &outcome { Ok(_) => "installed", Err(e) => e.code.as_str() },
        }),
    );
    outcome
}

pub(crate) fn serve_duty(
    p: &Ports,
    record: &PairedDevice,
    method: &str,
    request: &Value,
) -> Result<Value, HostError> {
    if !policy::is_own_computer(record) {
        return Err(HostError::new(
            "forbidden",
            "presence and alerts are exchanged between the owner's own computers only",
        ));
    }
    let rule =
        policy::authorize(record, now_ms()).map_err(|why| HostError::new("not_granted", why))?;
    let from_server = policy::is_owner_role(record, rule, MemberRole::Server);
    let from_computer = policy::is_owner_role(record, rule, MemberRole::Computer);
    let empty = json!({});
    let params = params_of(request, &empty);
    let allowed = match method {
        "presence.report" | "alert.dismiss" | "alert.snooze" => from_computer,
        "alert.show" | "alert.clear" => from_server,
        _ => false,
    };
    let outcome = if allowed {
        p.work.feature(PeerFeature::Duty {
            device: &record.device.device_id,
            method,
            params,
        })
    } else {
        Err((
            "not_granted".to_string(),
            "this computer may not send that request to this one".to_string(),
        ))
    };
    outcome.map_err(|(code, message)| HostError::new(&code, message))
}

pub(crate) fn serve_sync(
    p: &Ports,
    record: &PairedDevice,
    method: &str,
    request: &Value,
) -> Result<Value, HostError> {
    if !policy::is_own_computer(record) {
        return Err(HostError::new(
            "forbidden",
            "sync is exchanged between the owner's own computers only",
        ));
    }
    let rule =
        policy::authorize(record, now_ms()).map_err(|why| HostError::new("not_granted", why))?;
    if rule != "owner" {
        return Err(HostError::new(
            "not_granted",
            "sync is exchanged between the owner's own computers only",
        ));
    }
    let empty = json!({});
    let params = params_of(request, &empty);
    p.work
        .feature(PeerFeature::Sync {
            device: &record.device.device_id,
            method,
            params,
        })
        .map_err(|(code, message)| HostError::new(&code, message))
}

pub(crate) fn serve_relay(
    p: &Ports,
    record: &PairedDevice,
    method: &str,
    request: &Value,
) -> Result<Value, HostError> {
    if !policy::is_own_computer(record) {
        return Err(HostError::new(
            "forbidden",
            "relayed requests come from the owner's always-on computer only",
        ));
    }
    let rule =
        policy::authorize(record, now_ms()).map_err(|why| HostError::new("not_granted", why))?;
    if !policy::is_owner_role(record, rule, MemberRole::Server) {
        return Err(HostError::new(
            "not_granted",
            "relayed requests come from the owner's always-on computer only",
        ));
    }
    let empty = json!({});
    let params = params_of(request, &empty);
    p.work
        .feature(PeerFeature::Relay {
            record,
            root: &p.root,
            method,
            params,
        })
        .map_err(|(code, message)| HostError::new(&code, message))
}

fn mesh_off() -> HostError {
    HostError::retry("mesh_off", "the device link is not running")
}

fn registry_unreadable(error: &MeshError) {
    log::warn(
        "device.registry.unreadable",
        json!({ "reason": error.to_string() }),
    );
}

/// The paired device with this id, for a lookup that has no answer of its own.
fn known_peer(p: &Ports, device_id: &str) -> Option<PeerInfo> {
    p.live
        .trust()?
        .peer_by_device(device_id)
        .unwrap_or_else(|error| {
            registry_unreadable(&error);
            None
        })
}

/// The paired computers as `(id, name)`; `None` while the device link is off.
pub(crate) fn paired_computers(p: &Ports) -> Option<Result<Vec<(String, String)>, MeshError>> {
    let trust = p.live.trust()?;
    Some(trust.members().map(|members| computers(&members)))
}

/// The members that are computers, as `(id, name)`.
fn computers(members: &[PeerInfo]) -> Vec<(String, String)> {
    members
        .iter()
        .filter(|info| !policy::is_phone_platform(&info.platform))
        .map(|info| {
            let device = mesh_device(info);
            (device.device_id, device.name)
        })
        .collect()
}

pub(crate) fn state_unavailable(error: MeshError) -> HostError {
    HostError::retry("state_unavailable", error.to_string())
}

pub(crate) fn claude_usage_computers(p: &Arc<Ports>) -> Result<Value, HostError> {
    let peers = paired_computers(p)
        .ok_or_else(mesh_off)?
        .map_err(state_unavailable)?;
    let computers = link_call::gather_from_peers(
        &peers,
        "claudeAccounts",
        "the call stopped unexpectedly",
        |device_id| {
            peer_call(p, device_id, "usage.read", &json!({})).map_err(|failure| failure.message)
        },
    );
    Ok(json!({ "computers": computers }))
}

/// The paired computers as `(id, name)` and the ids of revoked devices.
type HistoryPairings = (Vec<(String, String)>, Vec<String>);

impl LiveMesh {
    /// The paired computers as `(id, name)`; `None` while the device link is off.
    pub fn history_peers(&self) -> Option<Vec<(String, String)>> {
        let p = self.ports()?;
        paired_computers(&p).map(|peers| {
            peers.unwrap_or_else(|error| {
                registry_unreadable(&error);
                Vec::new()
            })
        })
    }

    /// The paired computers as `(id, name)` and the ids of revoked devices, from one read of the
    /// registry. `None` while the mesh is not running or the registry cannot be read.
    pub fn history_pairings(&self) -> Option<HistoryPairings> {
        self.mesh()?;
        let trust = RegistryTrust::new(self.ports()?.registry_path());
        let (members, ended) = trust
            .members_and_ended()
            .map_err(|error| registry_unreadable(&error))
            .ok()?;
        Some((computers(&members), ended))
    }

    /// One page of a paired computer's history.
    pub fn history_pull(&self, device_id: &str, cursor: &Value) -> Result<Value, HostError> {
        let p = self.ports().ok_or_else(mesh_off)?;
        let mesh = p.live.mesh().ok_or_else(mesh_off)?;
        let trust = p.live.trust().ok_or_else(mesh_off)?;
        let key = trust
            .peer_by_device(device_id)
            .map_err(state_unavailable)?
            .map(|peer| peer.endpoint)
            .ok_or_else(|| HostError::new("unknown_device", "that device is no longer paired"))?;
        link_call::call_once(
            phone_route(&p, &mesh, &key),
            "ledger.history",
            &json!({ "cursor": cursor }),
            &CallMark::default(),
            MESH_CALL_WAIT,
        )
        .map_err(|failed| match failed.code.as_str() {
            "host_unreachable" | "request_failed" => HostError::retry(&failed.code, failed.message),
            _ => HostError::new(&failed.code, failed.message),
        })
    }

    /// Whether the computer is reached on the local network right now.
    pub fn peer_on_direct_local_path(&self, device_id: &str) -> bool {
        let Some(p) = self.ports() else {
            return false;
        };
        let Some(mesh) = p.live.mesh() else {
            return false;
        };
        let Some(peer) = known_peer(&p, device_id) else {
            return false;
        };
        mesh.on_live_nearby_path(&peer.endpoint, now_ms(), 15_000)
    }

    /// One call to a paired computer: its answer, or a code and a sentence.
    pub fn peer_json(
        &self,
        device_id: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, (String, String)> {
        let Some(p) = self.ports() else {
            let off = mesh_off();
            return Err((off.code, off.message));
        };
        peer_call(&p, device_id, method, params).map_err(|failure| (failure.code, failure.message))
    }
}

fn phone_route<'a>(p: &Ports, mesh: &'a SyncMesh, endpoint: &'a [u8; 32]) -> Route<'a> {
    Route {
        mesh,
        endpoint,
        alpn: p.names.alpn_phone,
        dial_wait: MESH_DIAL_WAIT,
        send_max: phone_service::LINE_MAX as usize,
        read_max: MESH_LINE_MAX,
    }
}

const MESH_CHAT_TOTAL_WAIT: Duration = Duration::from_secs(85);
const MESH_FIRST_CALL_WAIT: Duration = Duration::from_secs(15);
const MESH_DELIVER_REDIAL_WAIT: Duration = Duration::from_secs(55);
const _: () = assert!(
    MESH_FIRST_CALL_WAIT.as_secs() + MESH_DIAL_WAIT.as_secs() + MESH_DELIVER_REDIAL_WAIT.as_secs()
        <= MESH_CHAT_TOTAL_WAIT.as_secs()
);

fn chat_peer_call(
    p: &Arc<Ports>,
    device_id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, MeshFailure> {
    chat_enabled(p).map_err(|e| MeshFailure::new(&e.code, e.message, false))?;
    peer_call(p, device_id, method, params).or_else(|failure| {
        failure
            .peer_asleep()
            .then(|| chat_queue(p, device_id, method, params))
            .flatten()
            .ok_or(failure)
    })
}

fn chat_queue(p: &Ports, device_id: &str, method: &str, params: &Value) -> Option<Value> {
    let mail = p.mail.current()?;
    let peer = known_peer(p, device_id)?;
    let answer = chat_mesh::queued_answer(method, params, || {
        format!(
            "{} is asleep or offline. The message is queued and arrives if it wakes within 24 hours.",
            mesh_device(&peer).name
        )
    })?;
    if chat_mesh::ssh_twin_answers(device_id, SSH_PROBE_WAIT, chat_store_failed) {
        return None;
    }
    let item = MailItem::Chat {
        method: method.to_string(),
        params: params.clone(),
    };
    mail.deposit(&peer.endpoint, &item).ok().map(|_| answer)
}

fn chat_store_failed(error: io::Error) {
    log::step_failed("device.mailbox.chat_store", error);
}

pub(crate) fn chat_settled(params: &Value, answer: &Value) {
    chat_mesh::settle_queued(params, answer, chat_store_failed);
}

fn mesh_failure(failed: CallFailed) -> MeshFailure {
    MeshFailure::new(&failed.code, failed.message, failed.may_have_arrived)
}

pub(crate) fn peer_call(
    p: &Arc<Ports>,
    device_id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, MeshFailure> {
    let ports = Arc::clone(p);
    let (id, method, params) = (device_id.to_string(), method.to_string(), params.clone());
    link_call::within(
        "chat-peer-call",
        MESH_CHAT_TOTAL_WAIT,
        move |mark| chat_peer_call_now(&ports, &id, &method, &params, mark),
        || {
            if let Some(mesh) = p.live.mesh()
                && let Some(peer) = known_peer(p, device_id)
            {
                mesh.forget_shared_key(&peer.endpoint, p.names.alpn_phone);
            }
        },
        |sent| log::receiver_gone("chat_peer_call", sent),
    )
    .map_err(mesh_failure)
}

fn chat_peer_call_now(
    p: &Ports,
    device_id: &str,
    method: &str,
    params: &Value,
    mark: &CallMark,
) -> Result<Value, CallFailed> {
    let off = || CallFailed::new("mesh_off", "the device link is not running", false);
    let mesh = p.live.mesh().ok_or_else(off)?;
    let trust = p.live.trust().ok_or_else(off)?;
    let peer = trust
        .peer_by_device(device_id)
        .map_err(|error| CallFailed::new("state_unavailable", error.to_string(), false))?
        .filter(|peer| !policy::is_phone_platform(&peer.platform))
        .ok_or_else(|| CallFailed::new("unknown_device", "that computer is not paired", false))?;
    let redial_wait = if method == chat_mesh::DELIVER {
        MESH_DELIVER_REDIAL_WAIT
    } else {
        MESH_CALL_WAIT
    };
    link_call::call_redialing(
        phone_route(p, &mesh, &peer.endpoint),
        method,
        params,
        mark,
        RedialWaits {
            first: MESH_FIRST_CALL_WAIT,
            redial: redial_wait,
        },
        &ChatAttempts {
            device_id,
            method,
            params,
        },
    )
}

struct ChatAttempts<'a> {
    device_id: &'a str,
    method: &'a str,
    params: &'a Value,
}

impl RedialWatch for ChatAttempts<'_> {
    type Attempt = Option<rightkit_chat_bridge::chat::trace::Span>;

    fn began(&self, redial: bool) -> Self::Attempt {
        let stage = if redial {
            "transport.mesh.redial"
        } else {
            "transport.mesh.attempt"
        };
        chat_mesh::deliver_span(self.method, self.params, stage)
    }

    fn ended(&self, span: Self::Attempt, outcome: &Result<Value, CallFailed>) {
        if let Some(span) = span {
            span.finish(match outcome {
                Ok(receipt) => receipt["status"].as_str().unwrap_or("answered"),
                Err(failure) => failure.code.as_str(),
            });
        }
    }

    fn before_redial(&self, failure: &CallFailed) {
        log::warn(
            "device.chat.redial",
            json!({ "device": self.device_id, "code": failure.code }),
        );
    }
}

/// The last list of paired computers chat was given, and why the last lookup failed.
struct ChatPeers {
    saved: Option<(Vec<MeshPeer>, u64)>,
    error: Option<String>,
}

static CHAT_PEERS: Mutex<ChatPeers> = Mutex::new(ChatPeers {
    saved: None,
    error: None,
});

/// The chat bridge's way to the paired computers.
pub(crate) struct EngineChat {
    pub(crate) p: Arc<Ports>,
}

impl chat_mesh::MeshChat for EngineChat {
    fn peers(&self) -> Vec<MeshPeer> {
        let found = chat_enabled(&self.p)
            .ok()
            .and_then(|()| paired_computers(&self.p));
        let mut last = lock(&CHAT_PEERS);
        match found {
            None => {
                last.error = None;
                Vec::new()
            }
            Some(Ok(computers)) => {
                let peers: Vec<MeshPeer> = computers
                    .into_iter()
                    .map(|(device_id, name)| MeshPeer { device_id, name })
                    .collect();
                last.error = None;
                last.saved = Some((peers.clone(), now_ms()));
                peers
            }
            Some(Err(error)) => {
                registry_unreadable(&error);
                last.error = Some(error.to_string());
                last.saved
                    .as_ref()
                    .map(|(peers, _)| peers.clone())
                    .unwrap_or_default()
            }
        }
    }

    fn relayed(&self, device_id: &str) -> bool {
        relayed(&self.p, device_id)
    }

    fn state(&self) -> PeersState {
        let last = lock(&CHAT_PEERS);
        PeersState {
            error: last.error.clone(),
            list_age_ms: last
                .error
                .as_ref()
                .and(last.saved.as_ref())
                .map(|(_, at)| now_ms().saturating_sub(*at)),
        }
    }

    fn call(&self, device_id: &str, method: &str, params: Value) -> Result<Value, MeshFailure> {
        chat_peer_call(&self.p, device_id, method, &params)
    }
}

/// Whether the live path to `device_id` runs over a relay now. No open connection is not a relay.
fn relayed(p: &Ports, device_id: &str) -> bool {
    let Some(peer) = p
        .live
        .trust()
        .and_then(|trust| trust.peer_by_device(device_id).ok().flatten())
    else {
        return false;
    };
    p.live
        .mesh()
        .and_then(|mesh| mesh.peer_path(&peer.endpoint))
        .is_some_and(|path| path.live && path.label == PathLabel::Relay)
}

pub(crate) fn chat_links(p: &Arc<Ports>) -> Result<Value, HostError> {
    chat_enabled(p)?;
    let peers = paired_computers(p)
        .transpose()
        .map_err(state_unavailable)?
        .unwrap_or_default();
    Ok(json!({
        "peers": peers
            .into_iter()
            .map(|(device_id, name)| {
                let relayed = relayed(p, &device_id);
                json!({ "deviceId": device_id, "name": name, "relayed": relayed })
            })
            .collect::<Vec<_>>(),
    }))
}

pub(crate) fn chat_call(p: &Arc<Ports>, params: &Value) -> Result<Value, HostError> {
    let device_id = str_param(params, "deviceId")?;
    let method = str_param(params, "method")?;
    let inner = chat_mesh::relay_params(method, params.get("params")).map_err(HostError::params)?;
    Ok(chat_mesh::relay_reply(chat_peer_call(
        p, device_id, method, &inner,
    )))
}

#[cfg(test)]
mod listed_caller_tests {
    use rightkit_mesh::devicelink::PairedDevice;
    use serde_json::json;

    use super::chat_caller;

    /// A computer that is only on the account's list chats as itself: its claims are not the owner's, so what it
    /// says the user typed, its permission mode and its proof of the sending chat are not believed.
    #[test]
    fn a_listed_computer_is_never_the_owner_to_chat() {
        let record: PairedDevice = serde_json::from_value(json!({
            "schema_version": 1, "pairing_id": "account-list:x", "public_key": "00",
            "device": {"schema_version": 1, "device_id": "d1", "platform": "windows"},
            "paired_at_ms": 1, "revision": 1, "state": {"state": "active"}, "grants": [],
            "grants_expire_at_ms": 9, "manage_peers": false, "introduced_by": "account-list",
        }))
        .expect("a registry record");
        assert!(!chat_caller(&record, "listed").owner);
        assert!(chat_caller(&record, "owner").owner);
    }
}
