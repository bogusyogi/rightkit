use super::*;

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

pub(super) fn broadcast_routed(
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
pub(crate) fn receive_found(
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
    // is then told `unknown`. A delivery that ran that long also sends the sender an
    // update with how it ended, so it sees what became of the message and does not send it again. A repeat
    // took the first attempt's receipt unless it ran as long as the redial wait itself.
    // An `Accepted` receipt is still being delivered: nothing is proven yet, and the hub's worker
    // sends the final update (`hub::handle_control`).
    let pending = control::is_accepted(&receipt.detail);
    let late = !pending
        && (!repeat || took_ms >= u64::try_from(REPEAT_WAIT.as_millis()).unwrap_or(u64::MAX));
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
                && !matches!(receipt.state, ReceiptState::Unknown),
            "pid": std::process::id(),
            // `hub` when the hub received it (the device link, or a post a CLI process handed
            // over, `receive_posted`), `cli` when a CLI process did, with no hub to hand it to.
            "process": if hub::is_hub_process() { "hub" } else { "cli" },
        }),
    );
    receipt
}

pub(super) fn receive_inner(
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
    // The turn was not had within `REPEAT_WAIT`: another delivery of this id is still running in
    // this process, so this computer has the message and the answer is `queued`, not `unknown`.
    let running_here = turn.is_none();
    let answer = |receipt: Receipt| {
        if running_here
            && receipt.state == ReceiptState::Unknown
            && receipt.detail.contains(IN_PROGRESS_REPEAT)
        {
            Receipt {
                state: ReceiptState::Queued,
                detail: brand::branded(&format!(
                    "{}: @product@ here has the message and is still delivering it; it is not \
                     delivered twice, and its receipt follows as an update.",
                    control::ACCEPTED
                )),
                ..receipt
            }
        } else {
            receipt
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
            seen => return answer(repeat_receipt(env, &session.id, seen)),
        }
    }
    let delivery = trace::start(store, &env.id, "receiver.delivery");
    // A post received from another computer (or a repeat of one): never a local sender's proof.
    let mut receipt = deliver_received(store, session, env, verdict);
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
    answer(receipt)
}
