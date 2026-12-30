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

use super::Identity;
use super::envelope::Envelope;
use super::links;
use super::receipts;
use super::roster;
use super::roster::Peer;
use super::said;
use super::store::Store;
pub use rightkit_chat_bridge_adapters::chat::mesh::*;
use serde_json::Value;
use serde_json::json;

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
    // Still being delivered there: nothing is proven yet, and its worker sends the update.
    if super::control::is_accepted(answer["detail"].as_str().unwrap_or("")) {
        return;
    }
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
