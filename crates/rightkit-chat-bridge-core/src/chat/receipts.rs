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
use super::envelope::Envelope;
use super::envelope::now_ms;
use super::envelope::plain_label;
use super::links;
use super::store::Store;
use serde::Deserialize;
use serde::Serialize;

pub const DELIVERED: &str = "delivered";

pub const SEEN: &str = "seen";

pub const PICKED_UP: &str = "picked-up";

pub const RELEASED: &str = "released";

pub const REFUSED: &str = "refused";

pub const EXPIRED: &str = "expired";

/// A slow send ended posted to the chat, not confirmed (the send receipt's `sent`, arriving late).
pub const SENT: &str = "sent";

/// A slow send ended in the chat's inbox, not shown yet (the send receipt's `held`, arriving late).
pub const HELD: &str = "held";

pub const STATES: [&str; 8] = [
    DELIVERED, SENT, HELD, SEEN, PICKED_UP, RELEASED, REFUSED, EXPIRED,
];

pub const WATCH_DIR: &str = "receipt-watch";

pub const OUTBOX_DIR: &str = "receipt-outbox";

pub fn outbox_wait_stage(state: &str) -> Option<&'static str> {
    match state {
        DELIVERED => Some("receipt_outbox_delivered_wait"),
        SEEN => Some("receipt_outbox_seen_wait"),
        PICKED_UP => Some("receipt_outbox_picked_up_wait"),
        RELEASED => Some("receipt_outbox_released_wait"),
        REFUSED => Some("receipt_outbox_refused_wait"),
        EXPIRED => Some("receipt_outbox_expired_wait"),
        _ => None,
    }
}

pub fn outbox_resumed(store: &Store, update: &Update, outcome: &'static str) {
    if let Some(stage) = outbox_wait_stage(&update.state) {
        super::trace::resumed(store, &update.msg_id, stage, outcome);
    }
}

pub fn discard_outbox(store: &Store, path: &std::path::Path, update: &Update) {
    match std::fs::remove_file(path) {
        Ok(()) => outbox_resumed(store, update, "discarded"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            outbox_resumed(store, update, "discarded");
        }
        Err(_) => {}
    }
}

pub const SENDERS_DIR: &str = "senders";

/// A queued Codex message is watched, and an outbound update retried, for this long.
pub const WINDOW_MS: u64 = 24 * 60 * 60 * 1000;

/// Posts that failed this many times are dropped.
pub const OUTBOX_ATTEMPTS: u32 = 50;

/// The most a chat's hook notice is held back by: at most one notice per this many ms.
pub const NOTICE_GAP_MS: u64 = 60_000;

/// The most receipts one notice names; the rest wait for a later notice.
pub const NOTICE_BATCH: usize = 10;

/// A delivery that took this long (ms) may have outlived the sender's wait for the answer (the
/// engine's first attempt waits 15 s, `MESH_FIRST_CALL_WAIT`), so the receiver also sends a
/// `delivered` update. Quicker deliveries are answered in the send receipt alone.
pub const LATE_AFTER_MS: u64 = 12_000;

pub const DETAIL_MAX: usize = 160;

/// One receipt update: what the chat `by` did with message `msg_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    /// Position in the sending chat's receipt list; set when stored (0 on the wire).
    #[serde(default)]
    pub seq: u64,
    /// The id the send receipt printed.
    pub msg_id: String,
    /// One of the state words above.
    pub state: String,
    /// Plain words saying why (cut to 160 characters, see `plain_label`).
    #[serde(default)]
    pub detail: String,
    /// The receiving chat as its computer shows it: `"<chat> on <computer>"`.
    #[serde(default)]
    pub by: String,
    /// The sending chat the update is for, by its id on the sender's computer.
    #[serde(default)]
    pub to: String,
    /// When it happened (ms since the epoch).
    #[serde(default)]
    pub ts: u64,
}

/// An update for a sender on another computer, kept until a link takes it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outbox {
    /// The sending computer's name, as the envelope named it.
    pub to_device: String,
    pub update: Update,
    #[serde(default)]
    pub attempts: u32,
    /// Earliest time (ms) of the next post; a failed post waits longer each time.
    #[serde(default)]
    pub next_ms: u64,
}

/// A queued Codex message whose pick-up is watched. `queue_id` is Codex's own queue id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Watch {
    pub msg_id: String,
    pub queue_id: String,
    /// The queue row is a wake line: the body waits in the hook inbox, so the row leaving the
    /// queue is no pick-up.
    #[serde(default)]
    pub wake_only: bool,
    pub from_device: String,
    pub from_session: String,
    /// The receiving chat, `"<chat> on <computer>"`.
    pub by: String,
    pub created_ms: u64,
}

pub fn clip(text: &str) -> String {
    plain_label(text, DETAIL_MAX)
}

/// This computer's name, or empty when it is unknown.
pub fn computer_of(store: &Store) -> String {
    super::local_identity(store)
        .map(|me| me.alias)
        .unwrap_or_default()
}

/// `"<chat> on <computer>"`, the way chats are shown.
pub fn by_label(chat: &str, computer: &str) -> String {
    format!("{chat} on {computer}")
}

/// The receiving chat for message `msg_id` as this computer shows it: the chat's name from its
/// route, else its id.
pub fn by_for(store: &Store, msg_id: &str, session: &str) -> String {
    let chat = store
        .reply_route(msg_id)
        .map(|route| {
            if route.to_name.is_empty() {
                route.to_session
            } else {
                route.to_name
            }
        })
        .unwrap_or_else(|| session.to_string());
    by_label(&chat, &computer_of(store))
}

/// Record that the chat `by` now reports `state` for message `msg_id`, which `from_device`'s
/// chat `from_session` sent. Best effort.
pub fn report(
    store: &Store,
    msg_id: &str,
    from_device: &str,
    from_session: &str,
    by: &str,
    state: &str,
    detail: &str,
) {
    let span = super::trace::start(store, msg_id, "receipt_update");
    let update = Update {
        seq: 0,
        msg_id: msg_id.to_string(),
        state: state.to_string(),
        detail: clip(detail),
        by: clip(by),
        to: from_session.to_string(),
        ts: now_ms(),
    };
    if from_device == computer_of(store) {
        let result = store.append_receipt(from_session, &update);
        span.finish(if result.is_ok() { "stored" } else { "failed" });
    } else {
        let key = format!("{msg_id}-{state}-{from_session}");
        let item = Outbox {
            to_device: from_device.to_string(),
            update,
            attempts: 0,
            next_ms: 0,
        };
        let result = store.save_record(&store.record_path(OUTBOX_DIR, &key), &item);
        if result.is_ok()
            && let Some(stage) = outbox_wait_stage(state)
        {
            super::trace::waiting(store, msg_id, stage);
        }
        span.finish(if result.is_ok() { "queued" } else { "failed" });
    }
}

/// Tell the sender how the delivery of `env` to chat `session` here ended, after it was told
/// `queued` or may have given up waiting: `delivered` only when the chat or its own queue has it,
/// else `sent`, `held` or `refused`. A `queued` receipt proves the chat's own queue only with a
/// watched row of the whole message in Codex's queue (`watch_codex_queue`); every other one (a
/// hook inbox here, a bare wake line) waits on this computer and is `held`. An `unknown` end says nothing. The outbox key is per message
/// and state, so a repeat of the same id replaces the update, never doubles it.
pub fn final_receipt(
    store: &Store,
    session: &str,
    env: &Envelope,
    state: super::ReceiptState,
    detail: &str,
) {
    use super::ReceiptState as S;
    let in_own_queue = || {
        store
            .read_record::<Watch>(&store.record_path(WATCH_DIR, &env.id))
            .is_some_and(|watch| !watch.wake_only)
    };
    let update = match state {
        S::Delivered => DELIVERED,
        S::Queued if in_own_queue() => DELIVERED,
        S::Queued => HELD,
        S::Sent => SENT,
        S::Held => HELD,
        S::Refused | S::Unsupported => REFUSED,
        S::Unknown => return,
    };
    let by = by_for(store, &env.id, session);
    report(
        store,
        &env.id,
        &env.from.device,
        &env.from.session,
        &by,
        update,
        detail,
    );
}

/// The receiving side finished delivering `env` to chat `session` here and it took `took_ms`:
/// when that is past `LATE_AFTER_MS` the sender may have been told `unknown` already, so queue the
/// update for how it ended (G-C2, `final_receipt`). `state` is the send receipt's own word.
pub fn late_delivered(
    store: &Store,
    session: &str,
    env: &Envelope,
    state: super::ReceiptState,
    took_ms: u64,
) {
    if took_ms < LATE_AFTER_MS {
        return;
    }
    final_receipt(
        store,
        session,
        env,
        state,
        &format!(
            "answered after {} s, receipt {}",
            took_ms / 1000,
            state.as_str()
        ),
    );
}

/// The hook wrote message `msg_id` into a chat's hook output here (claimed, then emitted): it is
/// on its way to that chat's model. Reported only after the output was written; a claim whose
/// output failed goes back to the inbox and is reported when a later run emits it.
pub fn seen(store: &Store, msg_id: &str) {
    super::trace::resumed(store, msg_id, "hook_queue_wait", "emitted");
    super::trace::mark(store, msg_id, "hook_pickup", "emitted");
    note_route(
        store,
        msg_id,
        SEEN,
        "handed to the chat as added context; not yet in its transcript",
    );
}

/// A hidden Codex delivery's body header is in the chat's transcript: the harness took the hook's
/// output, so the sender gets `picked-up` now, not when the wake line left Codex's queue.
pub fn body_confirmed(store: &Store, msg_id: &str) {
    super::trace::mark(store, msg_id, "harness_pickup", "transcript_observed");
    note_route(
        store,
        msg_id,
        PICKED_UP,
        "the message is in the chat's transcript",
    );
}

/// How much of the end of a transcript `codex_hook::confirm_bodies` reads before it looks
/// further.
pub const TRANSCRIPT_TAIL: u64 = 4 * 1024 * 1024;

/// How far back the first look of `picked_up_in_transcript` for a message reaches; each later
/// look reads only what the chat wrote since the last one.
pub const PICKUP_FIRST_LOOK: u64 = 64 * 1024 * 1024;

/// Marks of messages already reported picked up from a transcript (one per message id).
pub const PICKUP_DIR: &str = "receipt-pickup";

/// How far the transcript was read without finding a message (one per message id).
pub const PICKUP_SCAN_DIR: &str = "receipt-pickup-scan";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickupMark {
    pub msg_id: String,
    pub ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickupScan {
    pub transcript: String,
    pub offset: u64,
    pub ts: u64,
}

/// Whether one string of the record `value` holds the whole body of message `id`.
fn record_holds_body(value: &serde_json::Value, id: &str) -> bool {
    use serde_json::Value;
    match value {
        Value::String(text) => {
            super::envelope::BodyProof::of(id, text).is_some_and(|proof| proof.held_by(id, text))
        }
        Value::Array(items) => items.iter().any(|item| record_holds_body(item, id)),
        Value::Object(fields) => fields.values().any(|item| record_holds_body(item, id)),
        _ => false,
    }
}

/// The ids of `wanted` whose whole body a record of `transcript` from byte `from` holds, and
/// the byte after the last complete record read.
fn bodies_in(
    transcript: &std::path::Path,
    from: u64,
    wanted: &[String],
) -> std::io::Result<(Vec<String>, u64)> {
    use std::io::{BufRead, Seek};
    let mut file = std::fs::File::open(transcript)?;
    file.seek(std::io::SeekFrom::Start(from))?;
    let mut reader = std::io::BufReader::new(file);
    let (mut shown, mut read_to, mut line) = (Vec::new(), from, Vec::new());
    loop {
        line.clear();
        let got = reader.read_until(b'\n', &mut line)?;
        // A record still being written is read again on the next look.
        if got == 0 || line.last() != Some(&b'\n') {
            return Ok((shown, read_to));
        }
        read_to += got as u64;
        let raw = String::from_utf8_lossy(&line);
        let named: Vec<&String> = wanted
            .iter()
            .filter(|id| !shown.contains(*id) && raw.contains(id.as_str()))
            .collect();
        if named.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        for id in named {
            if record_holds_body(&record, id) {
                shown.push(id.clone());
            }
        }
    }
}

/// A Claude chat's hook ran for `session` with its transcript at `transcript`. A message pushed
/// over a Claude socket gets no verdict from Claude (delivery and release notices only), so it
/// stays `sent`. The chat's own transcript is the proof: a route saved here for this chat whose
/// whole body (length and SHA-256, `envelope::marked_body`) one record of the transcript holds
/// was taken into the chat's context, and its sender hears `picked-up`, once. The id alone, as
/// in a header or a wake line, proves nothing. With no unmarked route newer than `WINDOW_MS`
/// for this chat the transcript is not opened.
pub fn picked_up_in_transcript(store: &Store, session: &str, transcript: &str) {
    let now = now_ms();
    let open: Vec<_> = store
        .reply_routes_since(now.saturating_sub(WINDOW_MS))
        .into_iter()
        .filter(|r| r.to_session == session)
        .filter(|r| !store.record_path(PICKUP_DIR, &r.msg_id).is_file())
        .collect();
    if open.is_empty() {
        return;
    }
    let path = std::path::Path::new(transcript);
    let Ok(length) = std::fs::metadata(path).map(|m| m.len()) else {
        return;
    };
    let from = open
        .iter()
        .map(|route| {
            store
                .list_records::<PickupScan>(PICKUP_SCAN_DIR)
                .into_iter()
                .find(|(file, scan)| {
                    *file == store.record_path(PICKUP_SCAN_DIR, &route.msg_id)
                        && scan.transcript == transcript
                        && scan.offset <= length
                })
                .map_or(length.saturating_sub(PICKUP_FIRST_LOOK), |(_, scan)| {
                    scan.offset
                })
        })
        .min()
        .unwrap_or(0);
    let wanted: Vec<String> = open.iter().map(|r| r.msg_id.clone()).collect();
    let Ok((shown, read_to)) = bodies_in(path, from, &wanted) else {
        return;
    };
    for route in open {
        if !shown.contains(&route.msg_id) {
            let scan = PickupScan {
                transcript: transcript.to_string(),
                offset: read_to,
                ts: now,
            };
            let _ = store.save_record(&store.record_path(PICKUP_SCAN_DIR, &route.msg_id), &scan);
            continue;
        }
        store.remove_record(&store.record_path(PICKUP_SCAN_DIR, &route.msg_id));
        super::trace::resumed(
            store,
            &route.msg_id,
            "claude_pickup_wait",
            "transcript_observed",
        );
        super::trace::mark(
            store,
            &route.msg_id,
            "harness_pickup",
            "transcript_observed",
        );
        note_route(
            store,
            &route.msg_id,
            PICKED_UP,
            "the message is in the chat's transcript",
        );
        let mark = PickupMark {
            msg_id: route.msg_id.clone(),
            ts: now,
        };
        let _ = store.save_record(&store.record_path(PICKUP_DIR, &route.msg_id), &mark);
    }
}

/// The hook set message `msg_id` aside because it was too large to hand to the chat whole.
pub fn hook_refused(store: &Store, msg_id: &str) {
    super::trace::resumed(store, msg_id, "hook_queue_wait", "refused");
    note_route(
        store,
        msg_id,
        REFUSED,
        "too large for the chat's hook to hand over whole; it was not cut",
    );
}

/// What a sender can do about a message the receiving chat holds or dropped.
pub const HOLD_ADVICE: &str = "Approve it in that chat, or set its crossSessionInbound to accept";

/// A chat's own notice about message `msg_id` (its `peer_message_status` frame, from the reply
/// hub): `delivered` after a hold means released, `held` is reported held, `refused`, `denied`,
/// `dropped` and `expired` refused, each with the reason and what to do. Other statuses change
/// nothing.
pub fn from_chat_status(store: &Store, msg_id: &str, status: &str, reason: &str) {
    let state = match status {
        "delivered" => RELEASED,
        "held" | "hold" => HELD,
        "refused" | "denied" | "dropped" | "expired" => REFUSED,
        _ => return,
    };
    super::trace::resumed(
        store,
        msg_id,
        "claude_pickup_wait",
        match status {
            "delivered" => "reported_delivered",
            "held" | "hold" => "held",
            "expired" => "expired",
            _ => "refused",
        },
    );
    let reason = reason.trim();
    let detail = match status {
        "delivered" if reason.is_empty() => "the chat said so".to_string(),
        "delivered" => reason.to_string(),
        "held" | "hold" => format!("Held for approval. {HOLD_ADVICE}. {reason}"),
        "expired" => {
            format!("Held and expired undelivered. {HOLD_ADVICE}, then send again. {reason}")
        }
        other => format!(
            "The receiving chat reported it {other}; send again only if it should get it. {reason}"
        ),
    };
    note_route(store, msg_id, state, detail.trim());
}

/// Report through the route saved for `msg_id` (the sender and the chat it went to).
pub fn note_route(store: &Store, msg_id: &str, state: &str, detail: &str) {
    let Some(route) = store.reply_route(msg_id) else {
        return;
    };
    let chat = if route.to_name.is_empty() {
        route.to_session.clone()
    } else {
        route.to_name.clone()
    };
    let by = by_label(&chat, &computer_of(store));
    report(
        store,
        msg_id,
        &route.from_device,
        &route.from_session,
        &by,
        state,
        detail,
    );
}

/// A held message was read from `session`'s inbox (`inbox --ack`).
pub fn released(store: &Store, session: &str, env: &Envelope) {
    let by = by_for(store, &env.id, session);
    report(
        store,
        &env.id,
        &env.from.device,
        &env.from.session,
        &by,
        RELEASED,
        "read from the chat inbox by its owner",
    );
}

/// A held message was refused by its owner (`inbox --refuse`).
pub fn refused_by_owner(store: &Store, session: &str, env: &Envelope, reason: &str) {
    let by = by_for(store, &env.id, session);
    report(
        store,
        &env.id,
        &env.from.device,
        &env.from.session,
        &by,
        REFUSED,
        reason,
    );
}

/// A held message was dropped unread from `session`'s inbox to keep the inbox small.
pub fn expired(store: &Store, session: &str, env: &Envelope) {
    let by = by_for(store, &env.id, session);
    report(
        store,
        &env.id,
        &env.from.device,
        &env.from.session,
        &by,
        EXPIRED,
        "dropped unread from the chat inbox to keep it small",
    );
}

/// What became of a message kept for a stopped chat (`chat::stopped`): `released`, `refused`
/// or `expired`.
pub fn stopped_outcome(store: &Store, session: &str, env: &Envelope, state: &str, detail: &str) {
    let by = by_for(store, &env.id, session);
    report(
        store,
        &env.id,
        &env.from.device,
        &env.from.session,
        &by,
        state,
        detail,
    );
}

/// A message went into Codex's own queue (`queue_id`, which the queue row carries): watch it
/// until the thread takes it. `chat_name` is the receiving Codex chat.
pub fn watch_codex_queue(store: &Store, env: &Envelope, queue_id: &str, chat_name: &str) {
    watch_queue(store, env, queue_id, chat_name, false);
}

/// `watch_codex_queue` for a wake line (hidden delivery): the row leaving the queue is only
/// noted in the trace, and the sender hears `picked-up` once the body shows in the transcript.
pub fn watch_codex_wake_line(store: &Store, env: &Envelope, queue_id: &str, chat_name: &str) {
    watch_queue(store, env, queue_id, chat_name, true);
}

pub fn watch_queue(
    store: &Store,
    env: &Envelope,
    queue_id: &str,
    chat_name: &str,
    wake_only: bool,
) {
    super::trace::waiting(store, &env.id, "codex_queue_wait");
    let watch = Watch {
        msg_id: env.id.clone(),
        queue_id: queue_id.to_string(),
        wake_only,
        from_device: env.from.device.clone(),
        from_session: env.from.session.clone(),
        by: by_label(chat_name, &computer_of(store)),
        created_ms: now_ms(),
    };
    let _ = store.save_record(&store.record_path(WATCH_DIR, &env.id), &watch);
}

/// Held by whoever runs the watches and the outbox, so two passes never post one receipt twice.
pub static PASS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The longest one pass over the receipt outbox posts; the rest wait for the next pass
/// (bogusyogi/pulse#693).
pub const OUTBOX_PASS_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Why a receipt was not stored: a code the sending computer can log, and the reason in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub error: String,
}

/// Most receipt updates stored for one message (R17); more are refused.
pub const RECEIPTS_PER_MESSAGE: usize = 16;

/// The order receipt states may advance in. `delivered` (a late send answer) < `seen` < `picked-up` < `released`; `refused` and
/// `expired` end a message (nothing may follow them, and they may follow any state).
pub fn state_rank(state: &str) -> u8 {
    match state {
        DELIVERED | SENT | HELD => 0,
        SEEN => 1,
        PICKED_UP => 2,
        RELEASED => 3,
        _ => 4,
    }
}

/// What this computer remembers about a message it sent to another computer: the sending chat,
/// the computer it went to, and when. Written when the post starts (`note_outbound`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentNote {
    pub msg_id: String,
    pub from_session: String,
    /// The linked computer's name, as the link shows it.
    pub device: String,
    /// The paired device-link id when the message went by (or could go by) the device link.
    #[serde(default)]
    pub device_id: String,
    pub ts: u64,
}

pub const SENT_DIR: &str = "sent-messages";

/// Remember that `env` is being posted over `link`, so only that computer can later send a
/// receipt for it. Best effort: a note that cannot be written leaves the message's receipts
/// refused (fail closed).
pub fn note_outbound(store: &Store, env: &Envelope, link: &links::Link) {
    if !codex_hook::safe_component(&env.id) {
        return;
    }
    let note = SentNote {
        msg_id: env.id.clone(),
        from_session: env.from.session.clone(),
        device: link.device.clone(),
        device_id: super::mesh::mesh_id(link)
            .map(str::to_string)
            .or_else(|| link.device_id.clone())
            .unwrap_or_default(),
        ts: now_ms(),
    };
    let _ = store.save_record(&store.record_path(SENT_DIR, &env.id), &note);
}

pub fn refuse(store: &Store, update: &Update, code: &'static str, error: &str) -> Refusal {
    let refusal = Refusal {
        code,
        error: error.to_string(),
    };
    log_refusal(store, update, &refusal);
    refusal
}

/// The last refusals of a linked computer's updates, kept for the owner to read.
pub const REFUSALS_FILE: &str = "receipt-refusals.json";

pub const REFUSALS_KEPT: usize = 20;

/// Log a refused update: one line on stderr and an entry (time, code, message id and the chat id
/// it named, plain words only) in `receipt-refusals.json`, the newest `REFUSALS_KEPT`. A write
/// that fails changes nothing: the refusal already stands.
pub fn log_refusal(store: &Store, update: &Update, refusal: &Refusal) {
    let entry = serde_json::json!({
        "ts": now_ms(),
        "code": refusal.code,
        "msgId": clip(&update.msg_id),
        "chat": clip(&update.to),
    });
    eprintln!(
        "{}: refused a receipt update ({}) for chat {}",
        super::brand::brand().chat_marker(),
        refusal.code,
        clip(&update.to)
    );
    let _ = store.update_state(REFUSALS_FILE, |list: &mut Vec<serde_json::Value>| {
        list.push(entry);
        let extra = list.len().saturating_sub(REFUSALS_KEPT);
        list.drain(..extra);
    });
}

/// The send record of a chat that sent a message from this computer. Written once per chat.
#[derive(Serialize)]
pub struct SenderNote {
    pub session: String,
    pub ts: u64,
}

/// Note that chat `session` sent a message from this computer, so receipts for it are accepted.
pub fn note_sender(store: &Store, session: &str) {
    let path = store.record_path(SENDERS_DIR, session);
    if !path.is_file() {
        let note = SenderNote {
            session: session.to_string(),
            ts: now_ms(),
        };
        let _ = store.save_record(&path, &note);
    }
}

/// Drop queued updates older than the 24-hour window without posting them.
pub fn drop_stale_outbox(store: &Store) {
    for (path, item) in store.list_records::<Outbox>(OUTBOX_DIR) {
        if now_ms().saturating_sub(item.update.ts) > WINDOW_MS {
            discard_outbox(store, &path, &item.update);
        }
    }
}

/// Forget send records older than a week: their receipts are long past `WINDOW_MS`.
pub fn drop_old_sent_notes(store: &Store) {
    for (path, note) in store.list_records::<SentNote>(SENT_DIR) {
        if now_ms().saturating_sub(note.ts) > 7 * 24 * 60 * 60 * 1000 {
            store.remove_record(&path);
        }
    }
}

/// Forget pick-up marks past the window: their routes are gone by then.
pub fn drop_old_pickup_marks(store: &Store) {
    for (path, mark) in store.list_records::<PickupMark>(PICKUP_DIR) {
        if now_ms().saturating_sub(mark.ts) > 2 * WINDOW_MS {
            store.remove_record(&path);
        }
    }
    for (path, scan) in store.list_records::<PickupScan>(PICKUP_SCAN_DIR) {
        if now_ms().saturating_sub(scan.ts) > 2 * WINDOW_MS {
            store.remove_record(&path);
        }
    }
}

/// One receipt update as a line for people and chats, for example
/// `"receipt: <id> picked up by <chat> on <device> (picked-up)"`.
pub fn describe(update: &Update) -> String {
    let by = if update.by.is_empty() {
        "a chat"
    } else {
        update.by.as_str()
    };
    let id = update.msg_id.as_str();
    let detail = update.detail.as_str();
    match update.state.as_str() {
        DELIVERED => format!(
            "receipt: {id} delivered to {by} after a slow send that may have been reported queued or unknown ({detail})"
        ),
        SENT => format!("receipt: {id} sent to {by}, not confirmed, after a slow send ({detail})"),
        HELD => format!("receipt: {id} held in the inbox of {by} after a slow send ({detail})"),
        SEEN => {
            format!("receipt: {id} handed to {by} by its hook, not yet in its transcript (seen)")
        }
        PICKED_UP => format!("receipt: {id} picked up by {by} (picked-up)"),
        RELEASED => format!("receipt: {id} released by {by} (released)"),
        REFUSED => format!("receipt: {id} refused by {by} (refused: {detail})"),
        EXPIRED => format!("receipt: {id} expired before {by} took it (expired: {detail})"),
        other => format!("receipt: {id} {other} from {by} ({detail})"),
    }
}

/// The notice a chat's hook run shows its owner: the chat's new receipt updates, batched.
/// None when the switch (`chatReceiptNotices`) is off, nothing is new, or the last notice was
/// less than `NOTICE_GAP_MS` ago (the updates wait for a later run).
pub fn take_notice(store: &Store, session: &str) -> Option<String> {
    if !store.receipt_notices() {
        return None;
    }
    let updates = store
        .take_receipt_notice(session, now_ms(), NOTICE_GAP_MS, NOTICE_BATCH)
        .ok()?;
    if updates.is_empty() {
        return None;
    }
    let lines: Vec<String> = updates.iter().map(describe).collect();
    Some(lines.join("\n"))
}

#[cfg(test)]
mod notice_tests;
#[cfg(test)]
mod pickup_tests;
