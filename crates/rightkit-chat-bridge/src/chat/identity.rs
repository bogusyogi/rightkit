use super::*;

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

/// What `ChatError::NotFound` says: the name, and the host's command that lists the chats.
pub(super) fn not_found_text(name: &str) -> String {
    let named = if name.starts_with('"') {
        name.to_string()
    } else {
        format!("\"{name}\"")
    };
    brand::branded(&format!("no chat matches {named}; see `@cli@ chat peers`"))
}

pub(super) fn default_alias() -> String {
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
pub(super) fn read_device_id(store: &Store) -> std::io::Result<Option<String>> {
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

/// This computer's chat signing key (Ed25519), created on first use. It signs every envelope
/// posted to a link (`seal`); its public half is in this computer's chat listing (`chatKey`),
/// which linked computers pin. A key file that exists but cannot be read is never replaced
/// (a new key would make every link refuse this computer as another one): `None`, and
/// envelopes go unsigned, which their receivers show as unverified.
pub(super) fn chat_key(store: &Store) -> Option<ring::signature::Ed25519KeyPair> {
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
pub(super) fn signed_by(store: &Store, link: &links::Link, env: &Envelope) -> bool {
    key_verifies(link, &env.signing_input(&local_device_id(store)), &env.sig)
}

pub(super) fn key_verifies(link: &links::Link, input: &[u8], sig: &str) -> bool {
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
pub(super) fn signed_twin_device_id(store: &Store, env: &Envelope) -> Option<String> {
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
pub(super) fn chat_off(store: &Store, msg_id: &str, session: &str) -> Option<Receipt> {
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
pub(super) fn deliver_local_via_proven(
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
pub(super) fn repeat_receipt(env: &Envelope, session: &str, seen: store::Delivery) -> Receipt {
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

/// Whether `receipt` is `repeat_receipt`'s answer: the message's delivery record was claimed by
/// another delivery of the same id first (`deliver_once`), so this attempt pushed nothing. Only
/// `repeat_receipt` writes these texts. An older hub writes `DONE_REPEAT` for an `unknown`
/// record too, so its answer to `deliver` is read the same way.
pub(super) fn lost_the_claim(receipt: &Receipt) -> bool {
    (receipt.state == ReceiptState::Unknown && receipt.detail.contains(IN_PROGRESS_REPEAT))
        || receipt.detail.contains(DONE_REPEAT)
        || receipt.detail.contains(MAYBE_REPEAT)
}

pub(super) fn holders() -> std::sync::MutexGuard<'static, Holders> {
    RECEIVING
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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
pub(super) fn receiving_turn(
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
pub(crate) fn delivering(request: &control::Request) -> Option<ReceivingTurn> {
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
pub(super) fn deliver_once(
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
pub(super) fn qa_pause(point: &str) {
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
pub(super) fn qa_arrive(point: &str) -> Option<String> {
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
pub(super) fn qa_mark(point: &str) {
    let _ = qa_arrive(point);
}

#[cfg(not(feature = "test-overrides"))]
pub(super) fn qa_pause(_point: &str) {}

#[cfg(not(feature = "test-overrides"))]
pub(super) fn qa_mark(_point: &str) {}

/// The entry of a delivery that died midway (`Store::delivery_abandoned`) is closed only once
/// the message is kept: `queued` when a hook inbox of the chat already holds it
/// (`codex_hook::holds`, no second copy), else `held` after the inbox copy is written. False,
/// with the entry left open, when the inbox could not take it.
pub(super) fn keep_abandoned(store: &Store, session: &str, env: &Envelope) -> bool {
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
pub(super) fn hook_holds_it() -> String {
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
pub(super) fn deliver_local_push(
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
pub(super) fn not_stored(receipt: Receipt, pushed: ReceiptState) -> (Receipt, bool) {
    (receipt, pushed == ReceiptState::Unknown)
}

/// Store the route a `<cli> chat reply <env.id>` from `session` follows, under the id the
/// header text prints. The id must survive the header's cleaning unchanged (letters, digits
/// and `-`, at most 64), and an id already routed to a different sender or chat is never
/// re-pointed: the route only lets the receiver of a message answer its sender.
pub(super) fn save_reply_route_for(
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
pub(super) fn notify_refusal(store: &Store, peer: &Peer) -> Option<String> {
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
pub(super) fn local_sender_proof(env: &Envelope) -> Option<store::SenderProcess> {
    if !env.verified {
        return None;
    }
    sender_process_of(&env.from.session)
}

/// The sender process a hub `deliver` request carries (`PROOF_ARG`); `None` when it carries none
/// or an unusable one. It is only read for a request of the local control channel, which also
/// carries the envelope as `decode_envelope_local` reads it; a post received from another
/// computer (`receive`) never reaches it.
pub(super) fn request_sender_proof(request: &control::Request) -> Option<store::SenderProcess> {
    serde_json::from_value::<store::SenderProcess>(request.args[PROOF_ARG].clone())
        .ok()
        .filter(|p| p.pid != 0 && !p.start.is_empty())
}

/// Hand `outcome`, the receipt of a delivery to `session` and whether the message was kept, on
/// after granting the local sender's process proof (`proof`) to its route when, and only when,
/// the delivery was kept: it reached the chat or its inbox (`delivered`, `queued`, `sent`,
/// `held`). A refused, unknown or unkept delivery grants nothing, so the offline reply stays
/// refused.
pub(super) fn proven(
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
pub(super) fn bind_sender_proof(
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
pub(super) fn harness_in(sessions: &[LocalSession], id: &str) -> String {
    sessions
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.kind.clone())
        .unwrap_or_default()
}

/// The link a message came over, as this computer knows it. The sender's own words are not
/// trusted for the machine: the sender's stable device id (`from.device_id`, which the sender
/// also reports in its chat listing and the link pinned) names the link. `None` when no link
/// can be determined.
pub(super) fn sender_link(store: &Store, env: &Envelope) -> Option<links::Link> {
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
pub(super) fn forged_sender_detail(store: &Store, env: &Envelope) -> Option<String> {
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
pub(super) fn pinned_signer<'a>(
    link: &'a links::Link,
    twin: Option<&'a links::Link>,
    signed: impl Fn(&links::Link) -> bool,
) -> Option<&'a links::Link> {
    std::iter::once(link)
        .chain(twin)
        .find(|l| l.chat_key.is_some() && signed(l))
}

pub(super) fn signing_link(
    store: &Store,
    link: &links::Link,
    env: &Envelope,
) -> Option<links::Link> {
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
pub(super) fn forged_by(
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

pub(super) fn origin_in(store: Option<&Store>, env: &Envelope) -> envelope::Origin {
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

pub(super) fn sender_mode_in(store: Option<&Store>, env: &Envelope) -> Option<&'static str> {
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
pub(super) fn claims_this_computer(store: &Store, env: &Envelope) -> bool {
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

pub(super) fn reached_chat(state: ReceiptState) -> bool {
    matches!(
        state,
        ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Sent
    )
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

/// The caller outside any chat (a plain terminal).
pub(super) fn cli_caller() -> Caller {
    Caller {
        id: CLI_CALLER_ID.to_string(),
        name: format!("{} CLI", brand::product()),
        reply_socket: None,
        detected: false,
    }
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

/// The environment variable a harness names its chat in, for the commands it runs.
pub(super) fn harness_variable(kind: &str) -> String {
    if kind == "codex" {
        "CODEX_THREAD_ID".to_string()
    } else if kind == antigravity::KIND {
        "ANTIGRAVITY_CONVERSATION_ID".to_string()
    } else {
        format!("{}_SESSION_ID", kind.to_ascii_uppercase().replace('-', "_"))
    }
}

/// The Claude chat whose own registry file (`<dir>/<pid>.json`) names process `pid`, for the
/// first folder in `claude_dirs` where one verifies: its `pid` is `pid`, it is not the host app's own
/// registration, it names a session, and its recorded start is the process's (a file an ended
/// chat left names a pid that now belongs to another process). The notes say, folder by
/// folder, why each file was skipped (`<cli> chat whoami`).
pub(super) fn registry_chat(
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

/// `registry_chat` with the file reader, the start check and the pause between reads given, so
/// a test can fail a read.
pub(super) fn registry_chat_with(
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
pub(super) fn registry_read(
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
pub(super) fn chat_process_noting(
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
pub(super) fn other_chat_process(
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
pub(super) fn is_agy(name: &str) -> bool {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.eq_ignore_ascii_case("agy") || file.eq_ignore_ascii_case("agy.exe")
}
