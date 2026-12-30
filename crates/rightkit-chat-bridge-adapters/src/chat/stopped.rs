//! Messages from a linked computer to a Claude chat that is stopped. Each is kept on this
//! computer, one record per message, and handed over once when that same chat runs again; no
//! chat or process is started for it. Held records are bounded in number and age, and a dropped
//! one sends its sender an `expired` receipt.

use super::ENVELOPE_MAX_AGE_MS;
use super::Envelope;
use super::LocalSession;
use super::Receipt;
use super::ReceiptState;
use super::Store;
use super::brand;
use super::codex_hook;
use super::continuity;
use super::deliver_once;
use super::receipts;
use super::roster;
use super::store;
use serde::Deserialize;
use serde::Serialize;

pub const HELD_DIR: &str = "stopped-hold";

pub const RELEASING_DIR: &str = "stopped-releasing";

pub const HELD_PER_CHAT: usize = 20;

pub const HELD_TOTAL: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Held {
    pub session: String,
    pub env: Envelope,
    /// The running process (pid and start) a chat between sessions ran in: the message is for the
    /// chat listed next in that process. `None` for a stopped chat.
    #[serde(default)]
    pub process: Option<(u32, String)>,
}

/// Keep the post `env` for its stopped chat, last active at `last_active_ms`.
pub fn keep_post(store: &Store, env: &Envelope, last_active_ms: u64, now_ms: u64) -> Receipt {
    keep(
        store,
        env,
        &env.to.session,
        None,
        (!env.even_if_stale && !roster::within_terminal_window(last_active_ms, now_ms)).then_some(
            "That chat is stopped and has been idle more than 6 hours, so nothing was kept. \
             Pass --even-if-stale to keep it until the chat is resumed.",
        ),
        "That chat is stopped. @product@ on its computer keeps the message and hands it over \
         once when the same chat is resumed; it is dropped after 24 hours.",
    )
}

/// Keep `env` for `chat`, which is between sessions (`continuity::between`): its process runs and
/// lists no chat, as just after `/clear`.
pub fn keep_for_return(store: &Store, env: &Envelope, chat: &LocalSession) -> Receipt {
    keep(
        store,
        env,
        &chat.id,
        continuity::process_of(chat),
        None,
        "That chat is between sessions (as just after /clear). @product@ on its computer keeps \
         the message and hands it over once when the same chat is listed again; it is dropped if \
         the chat ends first, or after 24 hours.",
    )
}

fn keep(
    store: &Store,
    env: &Envelope,
    session: &str,
    process: Option<(u32, String)>,
    too_old: Option<&str>,
    kept: &str,
) -> Receipt {
    let answer = |receipt: Receipt| Receipt {
        msg_id: env.id.clone(),
        session: session.to_string(),
        ..receipt
    };
    let refuse = |why: &str| answer(Receipt::refused(brand::branded(why)));
    if !codex_hook::safe_component(&env.id) {
        return refuse("the message id is not valid");
    }
    match store.journal_seen(store::origin_key(env), &env.id, &store::payload_hash(env)) {
        store::Seen::New | store::Seen::Duplicate => {}
        store::Seen::Conflict => return refuse("message id reused with different content"),
        store::Seen::Unavailable => {
            return answer(Receipt::unknown(brand::branded(
                "@product@ could not record the message on this computer; send it again.",
            )));
        }
    }
    if store.peek_delivery(session, env) == store::Delivery::New {
        if let Some(why) = too_old {
            return refuse(why);
        }
        let held = store.list_records::<Held>(HELD_DIR);
        let of_chat = held.iter().filter(|(_, h)| h.session == session).count();
        if of_chat >= HELD_PER_CHAT || held.len() >= HELD_TOTAL {
            return refuse(
                "That chat is not running and too many messages already wait for it, so \
                 nothing was kept.",
            );
        }
    }
    deliver_once(store, session, env, || {
        let record = Held {
            session: session.to_string(),
            env: env.clone(),
            process,
        };
        match store.save_record(&store.record_path(HELD_DIR, &env.id), &record) {
            Ok(()) => (answer(Receipt::held(brand::branded(kept))), true),
            Err(e) => (
                answer(Receipt::unknown(format!(
                    "could not keep the message for the chat: {e}"
                ))),
                false,
            ),
        }
    })
}

/// One pass over the held records: drop the expired, drop those whose chat `ended`, and `push`
/// each whose chat `running` finds.
/// A record is claimed before the push, so no pass pushes it twice; a claim left by a pass that
/// died, or by a push that kept the message nowhere, goes to the chat inbox instead of being
/// pushed again.
pub fn release(
    store: &Store,
    now_ms: u64,
    running: impl Fn(&Held) -> Option<LocalSession>,
    ended: impl Fn(&Held) -> bool,
    push: impl Fn(&LocalSession, &Envelope) -> (Receipt, bool),
) {
    for (path, held) in store.list_records::<Held>(RELEASING_DIR) {
        if settle_claim(store, &held, &running, &ended) {
            store.remove_record(&path);
        }
    }
    let mut waiting = store.list_records::<Held>(HELD_DIR);
    waiting.sort_by_key(|(_, held)| held.env.ts);
    for (path, held) in waiting {
        let Held { session, env, .. } = &held;
        let expired = now_ms.saturating_sub(env.ts) > ENVELOPE_MAX_AGE_MS;
        let chat = if expired { None } else { running(&held) };
        if expired || (chat.is_none() && ended(&held)) {
            if std::fs::remove_file(&path).is_ok() {
                let (why, outcome) = if expired {
                    (
                        "the chat was not resumed within 24 hours; the message was dropped",
                        receipts::EXPIRED,
                    )
                } else {
                    (
                        "the chat ended before it came back; the message was not delivered",
                        receipts::REFUSED,
                    )
                };
                let state = ReceiptState::Refused.as_str();
                let _ = store.finish_delivery(session, &env.id, state, why);
                receipts::stopped_outcome(store, session, env, outcome, why);
            }
            continue;
        }
        let Some(chat) = chat else {
            continue;
        };
        let claim = store.record_path(RELEASING_DIR, &env.id);
        if store.save_record(&claim, &held).is_err() || std::fs::remove_file(&path).is_err() {
            continue;
        }
        let (pushed, kept) = push(&chat, env);
        if !kept && pushed.state != ReceiptState::Refused {
            continue;
        }
        let state = pushed.state.as_str();
        let _ = store.finish_delivery(session, &env.id, state, &pushed.detail);
        // Under the chat's new session id too: a sender's retry that finds it there is a repeat.
        if chat.id != *session && store.begin_delivery(&chat.id, env).is_ok() {
            let _ = store.finish_delivery(&chat.id, &env.id, state, &pushed.detail);
        }
        match pushed.state {
            ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Sent => {
                let how = format!("handed to the resumed chat ({state})");
                receipts::stopped_outcome(store, session, env, receipts::RELEASED, &how);
            }
            ReceiptState::Refused => {
                let why = &pushed.detail;
                receipts::stopped_outcome(store, session, env, receipts::REFUSED, why);
            }
            // The chat did not take it. The push's own inbox write was skipped (holding the
            // message made its delivery record), so write it here; the claim stays until then.
            // Not for a chat with a new session id: that id had no record, so the push wrote it.
            ReceiptState::Held if chat.id == *session && !recover_claim(store, &held) => continue,
            // Held in the chat inbox, or not known: the inbox reports its own release.
            _ => {}
        }
        store.remove_record(&claim);
    }
}

/// The claim a pass that died left behind. `false`: the claim has to stay. A chat that was
/// between sessions gets the message under the id its process lists now, never only under the one
/// it had, which nothing reads; while the process lists no chat the claim waits, and when the chat
/// has ended it is dropped and its sender told.
fn settle_claim(
    store: &Store,
    held: &Held,
    running: &impl Fn(&Held) -> Option<LocalSession>,
    ended: &impl Fn(&Held) -> bool,
) -> bool {
    if held.process.is_none() {
        return recover_claim(store, held);
    }
    let Held { session, env, .. } = held;
    // The pass that claimed it got as far as recording what the chat answered.
    if let store::Delivery::Done { state, .. } = store.peek_delivery(session, env)
        && state != ReceiptState::Held.as_str()
    {
        return true;
    }
    match running(held) {
        Some(chat) => recover_claim(
            store,
            &Held {
                session: chat.id,
                ..held.clone()
            },
        ),
        None if ended(held) => {
            let why =
                "the chat ended while the message was handed over; it may not have reached it";
            let state = ReceiptState::Refused.as_str();
            let _ = store.finish_delivery(session, &env.id, state, why);
            receipts::stopped_outcome(store, session, env, receipts::REFUSED, why);
            true
        }
        None => false,
    }
}

/// Put a claimed message in the chat inbox unless it already reached the chat or still waits to
/// be pushed. `false`: the claim has to stay.
pub fn recover_claim(store: &Store, held: &Held) -> bool {
    let Held { session, env, .. } = held;
    if store.record_path(HELD_DIR, &env.id).exists() {
        return true;
    }
    match store.peek_delivery(session, env) {
        store::Delivery::Conflict => return true,
        store::Delivery::Done { state, .. } if state != ReceiptState::Held.as_str() => return true,
        _ => {}
    }
    if codex_hook::holds(store.root(), session, &env.id) {
        return true;
    }
    // The record made when the message was held would make the inbox skip it.
    store.forget_delivery(session, &env.id);
    let kept = store.append_inbox(session, env).is_ok();
    if store.begin_delivery(session, env).is_ok() {
        let state = ReceiptState::Held.as_str();
        let _ = store.finish_delivery(session, &env.id, state, "kept for the chat");
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const CHAT: &str = "11111111-2222-3333-4444-555555555555";
    const HOUR: u64 = 3_600_000;

    fn post(id: &str) -> Envelope {
        let mut env = store::read_fault_fixtures::message();
        env.id = id.to_string();
        env.to.session = CHAT.to_string();
        env
    }

    fn chat() -> LocalSession {
        LocalSession {
            id: CHAT.to_string(),
            kind: "claude".to_string(),
            name: String::new(),
            cwd: String::new(),
            status: "idle".to_string(),
            updated_ms: None,
            liveness: "live".to_string(),
            pid: None,
            messaging_socket: None,
            peer_protocol: None,
            entrypoint: None,
            raw: serde_json::Value::Null,
        }
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("chat-stopped-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn pass(store: &Store, now: u64, resumed: bool, pushes: &Cell<usize>) {
        release(
            store,
            now,
            |_| resumed.then(chat),
            |_| false,
            |session, env| {
                pushes.set(pushes.get() + 1);
                let receipt = Receipt {
                    msg_id: env.id.clone(),
                    session: session.id.clone(),
                    ..Receipt::with(ReceiptState::Delivered, "delivered")
                };
                (receipt, true)
            },
        );
    }

    #[test]
    fn a_held_post_is_delivered_once_after_resume_and_a_restart() {
        let dir = folder("once");
        let env = post("held-1");
        let now = env.ts;
        let pushes = Cell::new(0);
        let store = Store::new(&dir);
        assert_eq!(keep_post(&store, &env, now, now).state, ReceiptState::Held);
        assert_eq!(keep_post(&store, &env, now, now).state, ReceiptState::Held);
        pass(&store, now, false, &pushes);
        assert_eq!(pushes.get(), 0);
        let restarted = Store::new(&dir);
        pass(&restarted, now, true, &pushes);
        pass(&Store::new(&dir), now, true, &pushes);
        assert_eq!(pushes.get(), 1);
        let again = keep_post(&restarted, &env, now, now);
        assert_eq!(again.state, ReceiptState::Delivered);
    }

    fn pass_unknown(store: &Store, now: u64, kept: bool, pushes: &Cell<usize>) {
        release(
            store,
            now,
            |_| Some(chat()),
            |_| false,
            |_, _| {
                pushes.set(pushes.get() + 1);
                (Receipt::unknown("could not say"), kept)
            },
        );
    }

    #[test]
    fn a_push_that_kept_nothing_is_delivered_by_the_next_pass_and_a_kept_one_is_not() {
        for (name, kept, copies) in [("lost", false, 1), ("kept", true, 0)] {
            let store = Store::new(&folder(name));
            let env = post(name);
            let now = env.ts;
            let pushes = Cell::new(0);
            assert_eq!(keep_post(&store, &env, now, now).state, ReceiptState::Held);
            pass_unknown(&store, now, kept, &pushes);
            pass_unknown(&store, now, kept, &pushes);
            pass_unknown(&store, now, kept, &pushes);
            assert_eq!(pushes.get(), 1, "{name}");
            assert_eq!(store.read_inbox(CHAT).len(), copies, "{name}");
            assert!(store.list_records::<Held>(RELEASING_DIR).is_empty());
        }
    }

    #[test]
    fn a_stale_chat_a_full_hold_and_an_old_post_are_not_delivered() {
        let dir = folder("bounds");
        let store = Store::new(&dir);
        let mut env = post("old-1");
        let now = env.ts;
        let idle = now - 7 * HOUR;
        let refused = keep_post(&store, &env, idle, now);
        assert_eq!(refused.state, ReceiptState::Refused);
        env.even_if_stale = true;
        assert_eq!(keep_post(&store, &env, idle, now).state, ReceiptState::Held);
        for n in 1..HELD_PER_CHAT {
            let next = post(&format!("more-{n}"));
            assert_eq!(keep_post(&store, &next, now, now).state, ReceiptState::Held);
        }
        let over = keep_post(&store, &post("over"), now, now);
        assert_eq!(over.state, ReceiptState::Refused);
        let pushes = Cell::new(0);
        pass(&store, now + ENVELOPE_MAX_AGE_MS + HOUR, true, &pushes);
        assert_eq!(pushes.get(), 0);
        assert!(store.list_records::<Held>(HELD_DIR).is_empty());
    }
}
