//! Receipts back to the sender. A send receipt says what happened when the message was sent.
//! These updates say what happened later, once the receiving side learns it:
//! * `delivered`: the receiving chat had the message, but only after the sender stopped waiting
//!   for the send's answer (it was told `unknown`, #437, contract G-C2). Sent by the receiver
//!   only when its delivery ran past `LATE_AFTER_MS` or the sender was answered `queued` first;
//! * `sent`, `held`: that late end when the send was only posted, or is in the chat inbox;
//! * `seen`: the chat's hook claimed the message and wrote it into its output for the chat's model
//!   (persisted -> claimed -> emitted; a claim whose output was never written is recovered after
//!   120 s and handed over again, so delivery is at least once). The harness may still have
//!   thrown that output away, so for a hidden Codex delivery (a one-line wake in Codex's queue,
//!   the body in the hook inbox) this is also "woken, body pending";
//! * `picked-up`: the message itself is in the chat: a Codex thread took a message queued whole
//!   from its queue, or the chat's own transcript shows it (a Claude socket delivery's id,
//!   `picked_up_in_transcript`; a hidden Codex delivery's header, `body_confirmed`). A wake line
//!   leaving Codex's queue is not a pick-up, and a body whose header never shows goes back to the
//!   inbox once (`codex_hook::confirm_bodies`);
//! * `released`: a held message was read from the chat inbox (`inbox --ack`), or the chat that
//!   held it said it let it through;
//! * `refused`: the owner refused a held message (`inbox --refuse`), or the chat said it refused
//!   it after holding it;
//! * `expired`: a held message was dropped unread from the inbox, or a queued Codex message was
//!   not taken within 24 hours, or the chat reported it expired.
//!
//! `delivered` is otherwise the send receipt itself, not an update.
//!
//! Each update is addressed to the sending chat's id. On the sender's computer it lands in that
//! chat's receipt list (`<cli> chat receipts`, and the receipt lines of `<cli> chat inbox`), and
//! a chat whose hook runs gets a short notice of new ones (`take_notice`, batched, rate-limited,
//! switch `chatReceiptNotices`). A sender on this computer is written at once. A sender on
//! another computer is queued in `receipt-outbox` and posted over the same link replies use
//! (`<cli> chat receipt-post`); the hub's background pass posts it and retries. Hooks and the
//! CLI never wait for ssh. Best effort: an update that cannot be written is dropped silently.
//!
//! As with envelopes, ssh authenticates the computer and nothing else. The update text is cut
//! to plain words, so a linked computer cannot put markup into a chat's notice.

use super::codex_hook;
use super::deliver_codex;
use super::envelope::now_ms;
use super::links;
use super::store::Store;
pub use rightkit_chat_bridge_core::chat::receipts::*;
use serde::Deserialize;
use serde::Serialize;

/// How `post_receipt`'s error names a computer's `invalid-receipt` answer.
const UNREADABLE_RECEIPT: &str = "(invalid-receipt)";

/// The hub's background pass: report picked-up or expired watches, then post queued updates.
pub fn background(store: &Store) {
    // One pass at a time in this process: `drain_outbox` takes no lock of its own, so two passes
    // at once (the headless host's receipt thread and the chat tick's) could post one queued
    // receipt twice. A pass that finds another running skips; every caller repeats within seconds
    // (the tick every 2 s, the bridge's thread every 10 s), so a skipped pass is only a later one.
    let _one = match PASS.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    check_watches(store);
    drain_outbox(store);
}

pub fn check_watches(store: &Store) {
    let now = now_ms();
    for (path, watch) in store.list_records::<Watch>(WATCH_DIR) {
        let taken = deliver_codex::queue_row_pending(&watch.queue_id) == Some(false);
        // A wake line's row leaving the queue, or staying past the window, is no verdict on the
        // message: its sender hears about the body (`seen`, `picked-up`), not about the wake.
        if watch.wake_only {
            if taken {
                super::trace::resumed(store, &watch.msg_id, "codex_queue_wait", "wake_line_taken");
                store.remove_record(&path);
            } else if now.saturating_sub(watch.created_ms) > WINDOW_MS {
                super::trace::resumed(
                    store,
                    &watch.msg_id,
                    "codex_queue_wait",
                    "wake_line_expired",
                );
                store.remove_record(&path);
            }
            continue;
        }
        let (state, detail) = if taken {
            (
                PICKED_UP,
                "the Codex thread took the message from its queue",
            )
        } else if now.saturating_sub(watch.created_ms) > WINDOW_MS {
            (EXPIRED, "not taken from the Codex queue within 24 hours")
        } else {
            continue;
        };
        super::trace::resumed(
            store,
            &watch.msg_id,
            "codex_queue_wait",
            if state == PICKED_UP {
                "queue_row_removed"
            } else {
                "expired"
            },
        );
        report(
            store,
            &watch.msg_id,
            &watch.from_device,
            &watch.from_session,
            &watch.by,
            state,
            detail,
        );
        store.remove_record(&path);
    }
}

pub fn drain_outbox(store: &Store) {
    let Ok(me) = super::local_identity(store) else {
        return;
    };
    let began = std::time::Instant::now();
    for (path, mut item) in store.list_records::<Outbox>(OUTBOX_DIR) {
        if item.next_ms > now_ms() {
            continue;
        }
        if began.elapsed() >= OUTBOX_PASS_BUDGET {
            break;
        }
        let link = super::reply_address(store, &me, &item.to_device, &item.update.to)
            .ok()
            .and_then(|address| {
                address
                    .split_once(':')
                    .map(|(device, _)| device.to_string())
            })
            .and_then(|device| links::find(store, &device));
        let linked = link.is_some();
        let span = super::trace::start(store, &item.update.msg_id, "receipt_post");
        let answer = link.map(|link| links::post_receipt(&link, &item.update));
        // That computer cannot read this update (an older build has no `sent` or `held`) and
        // will answer the same every time: drop it rather than post it again.
        if answer
            .as_ref()
            .is_some_and(|a| matches!(a, Err(why) if why.contains(UNREADABLE_RECEIPT)))
        {
            span.finish("unreadable");
            discard_outbox(store, &path, &item.update);
            continue;
        }
        let posted = answer.is_some_and(|a| a.is_ok());
        span.finish(if posted {
            "posted"
        } else if linked {
            "failed"
        } else {
            "no_link"
        });
        if posted {
            outbox_resumed(store, &item.update, "posted");
            super::sendlog::event(
                rightkit_logs::Level::Info,
                "chat.receipt.posted",
                serde_json::json!({ "attempt": item.attempts + 1 }),
            );
            store.remove_record(&path);
            continue;
        }
        item.attempts += 1;
        item.next_ms = now_ms() + u64::from(item.attempts.min(30)) * 60_000;
        let stale = now_ms().saturating_sub(item.update.ts) > WINDOW_MS;
        let dropped = item.attempts >= OUTBOX_ATTEMPTS || stale;
        super::sendlog::event(
            rightkit_logs::Level::Warn,
            "chat.receipt.post_failed",
            serde_json::json!({
                "attempt": item.attempts,
                "linked": linked,
                "stale": stale,
                "dropped": dropped,
            }),
        );
        super::trace::mark(
            store,
            &item.update.msg_id,
            "receipt_retry",
            if dropped { "dropped" } else { "scheduled" },
        );
        if dropped {
            discard_outbox(store, &path, &item.update);
        } else {
            let _ = store.save_record(&path, &item);
        }
    }
}

/// SSH receipts authenticate the complete update with the peer's pinned chat key.
/// Legacy unsigned receipts are deliberately rejected; mesh receipts retain transport authentication.
#[derive(Debug, Serialize, Deserialize)]
pub struct SignedUpdate {
    pub update: Update,
    pub recipient: String,
    pub signature: String,
}

impl SignedUpdate {
    pub fn input(update: &Update, recipient: &str) -> Vec<u8> {
        // A fixed tuple and struct field order provide unambiguous, domain-separated framing.
        serde_json::to_vec(&(
            super::brand::brand().receipt_domain.as_str(),
            recipient,
            update,
        ))
        .unwrap_or_default()
    }

    pub fn seal(store: &Store, link: &links::Link, update: &Update) -> Result<Self, String> {
        let recipient = link
            .device_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or("receipt requires a pinned recipient identity")?;
        let key = super::chat_key(store).ok_or("receipt signing key unavailable")?;
        Ok(Self {
            update: update.clone(),
            recipient: recipient.to_string(),
            signature: rightkit_fs::digest::hex(key.sign(&Self::input(update, recipient)).as_ref()),
        })
    }
}

pub fn apply_remote(store: &Store, signed: SignedUpdate) -> Result<bool, Refusal> {
    use ring::signature::{ED25519, UnparsedPublicKey};
    let update = signed.update;
    let device = store
        .read_record::<SentNote>(&store.record_path(SENT_DIR, &update.msg_id))
        .map(|sent| sent.device);
    let identity = device.and_then(|d| links::ssh_link_identity(store, &d));
    let Some((link, id)) = identity else {
        return Err(refuse(
            store,
            &update,
            "unknown-sender",
            "no pinned receipt sender",
        ));
    };
    let verified = link
        .chat_key
        .as_deref()
        .and_then(rightkit_fs::digest::unhex)
        .zip(rightkit_fs::digest::unhex(&signed.signature))
        .is_some_and(|(key, sig)| {
            UnparsedPublicKey::new(&ED25519, key)
                .verify(&SignedUpdate::input(&update, &signed.recipient), &sig)
                .is_ok()
        });
    if signed.recipient != super::local_device_id(store) || !verified {
        return Err(refuse(
            store,
            &update,
            "unverified-receipt",
            "receipt signature or recipient does not match",
        ));
    }
    let caller = super::mesh::Caller {
        device_id: id,
        name: link.device,
        owner: false,
        role: rightkit_device_link_types::MemberRole::Computer,
    };
    apply_checked(store, update, &caller, true)
}

/// Store an update a linked computer sent for one of this computer's sending chats. Refused
/// while Chat is off here (`chat-off`), for a malformed update (`invalid-receipt`), and (R17)
/// unless it matches a message this computer sent: `unknown-message` (no send record),
/// `wrong-sender` (it did not come from the computer the message went to; checked when the
/// mesh `caller` is known), `wrong-chat` (not the chat that sent it), `bad-transition` (a state
/// that does not move forward, or anything after a final one) and `too-many` (over
/// `RECEIPTS_PER_MESSAGE`). A caller's registry name replaces the payload's `by`. Returns
/// whether the update was new.
pub fn apply_remote_from(
    store: &Store,
    update: Update,
    caller: Option<&super::mesh::Caller>,
) -> Result<bool, Refusal> {
    match caller {
        Some(caller) => apply_checked(store, update, caller, false),
        // No proven caller: the ssh route posts a `SignedUpdate` through `apply_remote`; an unsigned
        // update with no caller is never applied (legacy receipts fail closed, R17).
        None => Err(refuse(
            store,
            &update,
            "unknown-sender",
            "receipt without a proven sender or signature",
        )),
    }
}

pub fn apply_checked(
    store: &Store,
    update: Update,
    caller: &super::mesh::Caller,
    via_ssh: bool,
) -> Result<bool, Refusal> {
    let span = super::trace::start(store, &update.msg_id, "receipt_apply");
    let result = apply_checked_inner(store, update, caller, via_ssh);
    span.finish(match &result {
        Ok(true) => "stored",
        Ok(false) => "unchanged",
        Err(_) => "refused",
    });
    result
}

pub fn apply_checked_inner(
    store: &Store,
    mut update: Update,
    caller: &super::mesh::Caller,
    via_ssh: bool,
) -> Result<bool, Refusal> {
    if let Some(off) = super::chat_off(store, "", "") {
        return Err(Refusal {
            code: "chat-off",
            error: off.detail,
        });
    }
    if !codex_hook::safe_component(&update.msg_id) || !codex_hook::safe_component(&update.to) {
        return Err(Refusal {
            code: "invalid-receipt",
            error: "the receipt names no valid message or chat".to_string(),
        });
    }
    if !STATES.contains(&update.state.as_str()) {
        return Err(Refusal {
            code: "invalid-receipt",
            error: format!("unknown receipt state {}", clip(&update.state)),
        });
    }
    let Some(sent) = store.read_record::<SentNote>(&store.record_path(SENT_DIR, &update.msg_id))
    else {
        return Err(refuse(
            store,
            &update,
            "unknown-message",
            "this computer sent no message with that id",
        ));
    };
    if sent.msg_id != update.msg_id || sent.from_session != update.to {
        return Err(refuse(
            store,
            &update,
            "wrong-chat",
            "that message was not sent by that chat",
        ));
    }
    {
        let same_id = !sent.device_id.is_empty() && sent.device_id == caller.device_id;
        // An ssh link is bound by the name of the link the message went over (a message sent by
        // the device link may be answered over its ssh twin).
        let same_name = (via_ssh || sent.device_id.is_empty())
            && !sent.device.is_empty()
            && links::same_computer_key(&sent.device) == links::same_computer_key(&caller.name);
        if !same_id && !same_name {
            return Err(refuse(
                store,
                &update,
                "wrong-sender",
                "that message did not go to the computer that sent this receipt",
            ));
        }
        update.by = clip(&caller.name);
    }
    let earlier: Vec<Update> = store
        .receipts_after(&update.to, 0)
        .into_iter()
        .filter(|u| u.msg_id == update.msg_id)
        .collect();
    if earlier.iter().any(|u| u.state == update.state) {
        return Ok(false);
    }
    // A late `delivered` is only news to a sender that heard nothing: once any other update for
    // the message is stored the sender knows it arrived, and the update (which may be posted
    // after a later one, the outbox has no order) is dropped without a refusal.
    if matches!(update.state.as_str(), DELIVERED | SENT | HELD) && !earlier.is_empty() {
        return Ok(false);
    }
    if earlier.len() >= RECEIPTS_PER_MESSAGE {
        return Err(refuse(
            store,
            &update,
            "too-many",
            "too many receipts for that message",
        ));
    }
    let top = earlier.iter().map(|u| state_rank(&u.state)).max();
    let ended = earlier.iter().any(|u| state_rank(&u.state) == 4);
    if ended || top.is_some_and(|top| state_rank(&update.state) <= top) {
        return Err(refuse(
            store,
            &update,
            "bad-transition",
            "that receipt does not move the message forward",
        ));
    }
    update.detail = clip(&update.detail);
    update.seq = 0;
    store
        .append_receipt(&update.to, &update)
        .map_err(|e| Refusal {
            code: "not-stored",
            error: e.to_string(),
        })
}

/// Housekeeping, run when the hub starts: report watches that are done or past their window,
/// drop queued updates past theirs, and remove receipt lists past their limits.
pub fn prune(store: &Store) {
    // The same lock as `background`: a prune at the start (now off the start path) must not
    // report a watch the chat tick reports at the same moment.
    let _one = PASS.lock().unwrap_or_else(|p| p.into_inner());
    check_watches(store);
    drop_stale_outbox(store);
    drop_old_sent_notes(store);
    drop_old_pickup_marks(store);
    store.prune_receipt_files();
}

#[cfg(test)]
mod watch_tests {
    use super::*;

    fn store(name: &str) -> Store {
        let root = std::env::temp_dir().join(format!("chat-watch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a chat folder");
        Store::at_chat_folder(&root)
    }

    fn watch(store: &Store, id: &str, wake_only: bool, created_ms: u64) {
        let watch = Watch {
            msg_id: id.to_string(),
            queue_id: format!("no-such-queue-row-{id}"),
            wake_only,
            from_device: "far-computer".to_string(),
            from_session: "sender".to_string(),
            by: "chat on here".to_string(),
            created_ms,
        };
        store
            .save_record(&store.record_path(WATCH_DIR, id), &watch)
            .expect("a watch");
    }

    #[test]
    fn a_wake_only_watch_never_reports_picked_up() {
        let store = store("wake-only");
        let old = now_ms().saturating_sub(WINDOW_MS + 1);
        watch(&store, "m-wake", true, old);
        watch(&store, "m-whole", false, old);
        check_watches(&store);
        // The wake line's watch is dropped without a word to the sender.
        assert!(store.list_records::<Watch>(WATCH_DIR).is_empty());
        let queued = store.list_records::<Outbox>(OUTBOX_DIR);
        assert!(
            queued
                .iter()
                .all(|(_, item)| item.update.msg_id != "m-wake")
        );
        // A watch for a message queued whole still reports: expired, since the scratch home has no
        // Codex queue.
        assert!(
            queued
                .iter()
                .any(|(_, item)| item.update.msg_id == "m-whole")
        );
    }
}
