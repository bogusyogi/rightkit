use super::*;

/// The receipt when the chat answered nothing. Claude tells a hold or refusal to the sending
/// chat, so a send the chat's `crossSessionInbound` or a permission-mode mismatch will hold
/// is said to be held or refused here, not `sent`. A later pick-up upgrades it.
fn unanswered(session: &LocalSession, mode: &str, reply_socket: Option<&str>) -> Receipt {
    let setting = super::super::claude_inbound::of_session(session);
    match expected_hold(setting, mode, codex_hook::claude_mode(&session.id)) {
        Some((true, why)) => shim::refused(&why),
        Some((false, why)) => shim::held(&why),
        None => shim::sent(&unconfirmed(reply_socket)),
    }
}

/// Whether Claude will refuse (`true`) or hold (`false`) the message, and why, from what can
/// be known beforehand: the chat's setting, and both permission modes when no setting decides.
fn expected_hold(
    setting: Inbound,
    sender_mode: &str,
    chat_mode: Option<&str>,
) -> Option<(bool, String)> {
    let advice = super::super::receipts::HOLD_ADVICE;
    match setting {
        Inbound::Refuse => Some((
            true,
            "The receiving chat's crossSessionInbound setting refuses messages from other chats. Set it to accept there, then send again.".to_string(),
        )),
        Inbound::Hold => Some((
            false,
            format!("The receiving chat's crossSessionInbound setting holds it. {advice}."),
        )),
        Inbound::Unset => chat_mode
            .filter(|chat| !sender_mode.is_empty() && *chat != sender_mode)
            .map(|chat| {
                (
                    false,
                    format!(
                        "The receiving chat holds it because its permission mode ({chat}) differs from the sender's ({sender_mode}). {advice}."
                    ),
                )
            }),
        Inbound::Accept => None,
    }
}

pub fn sender_reach(session: &LocalSession, sender_mode: Option<&str>) -> Option<String> {
    if session.kind != "claude" || hook_route_wanted(session) {
        return None;
    }
    let setting = super::super::claude_inbound::of_session(session);
    let Some(mode) = sender_mode else {
        return (setting != Inbound::Accept).then(|| {
            "wait:the sender's permission mode is not known and this chat's crossSessionInbound setting is not accept; the message waits in its chat inbox".to_string()
        });
    };
    if session.messaging_socket.is_none() && session.raw["desktopIdle"].as_bool() != Some(true) {
        return None;
    }
    expected_hold(setting, mode, codex_hook::claude_mode(&session.id))
        .map(|(refused, why)| format!("{}:{why}", if refused { "none" } else { "hold" }))
}

pub fn deliver_via_inner(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Result<Receipt, ChatError> {
    // A notify-only message never gets the sending chat's own socket to answer on: a native
    // answer comes to the reply hub, which does not relay it (`hub::on_local_reply`), and the
    // chat's hold or refusal notice still arrives there.
    let reply_socket = reply_socket.filter(|_| !env.notify);
    // A sender whose mode is not known is sent without one, never with a guess: Claude takes it only
    // where the user's own setting accepts messages from their other chats.
    let mode = match super::super::sender_mode(env) {
        Some(mode) => mode,
        None if super::super::claude_inbound::of_session(session) == Inbound::Accept => "",
        None => return Ok(wait_for_hook(session, env)),
    };
    if session.raw["desktopIdle"].as_bool() == Some(true) {
        return wake_idle_desktop(session, env, reply_socket);
    }
    if let Some(receipt) = deliver_by_hook(session, env) {
        return Ok(receipt);
    }
    let pid = shim::session_pid(session);
    let files = match open_session(pid, &expectation(session)) {
        Ok(Ok(files)) => files,
        Ok(Err(reason)) => return Ok(shim::unsupported(&reason)),
        // The registry names this session but its key file is unusable: deliver
        // straight to its messaging socket when that is allowed.
        Err(OpenError::Refused(error)) => return Err(error),
        Err(OpenError::KeyFileUnusable { error, socket }) => {
            match live_socket_fallback(session, pid, &socket, &error.to_string()) {
                Some(socket) => SessionFiles {
                    socket,
                    token: String::new(),
                },
                None => return Err(error),
            }
        }
    };
    #[cfg(unix)]
    note_chat_socket(&files.socket);
    let peer_key = shim::env_peer_key(env);
    let peer_key = peer_key.as_str();
    let route = match reply_socket {
        Some(address) => ReplyRoute::Listening(address.to_string()),
        None => {
            note_last_peer(&session.id, peer_key);
            // A Desktop chat signs its replies with its Desktop record id.
            if let Some(host) = session.raw["hostSessionId"].as_str() {
                note_last_peer(host, peer_key);
            }
            reply_route(peer_key)
        }
    };
    // A frame without a reply address is dropped by the chat without a word. For a remote post when no
    // reply route exists, a stable placeholder is advertised so the message is still
    // deliverable; the receipt says replies are unavailable, and a chat that answers
    // the placeholder reaches nobody.
    let mut reply_note: Option<String> = None;
    let reply_from = Some(match route {
        ReplyRoute::Listening(address) => format!("uds:{address}"),
        // A notify-only message needs no return address, so it is pushed with the placeholder.
        ReplyRoute::Unavailable(why)
            if !env.notify && env.from.device.eq_ignore_ascii_case(&env.to.device) =>
        {
            // No usable return address. Keep a single copy for the target instead of posting
            // with a fictitious pipe, where Claude's replies and refusal notices are lost.
            if Store::open_default().is_ok_and(|store| store.claude_hook_delivery())
                && codex_hook::claude_hook_seen_recently(&session.id, HOOK_SEEN_WITHIN)
                && codex_hook::enqueue_claude(&session.id, shim::env_id(env), &agent_text(env))
                    .is_ok()
            {
                return Ok(shim::queued(&format!(
                    "Queued for this Claude chat's next hook. Reply with `{} chat reply <id>`.",
                    super::super::envelope::cli()
                )));
            }
            return Ok(shim::held(&format!(
                "Claude's reply listener is unavailable ({why}). Read with `{cli} chat inbox` and answer with `{cli} chat reply <id>`.",
                cli = super::super::envelope::cli()
            )));
        }
        ReplyRoute::Unavailable(why) => {
            eprintln!(
                "{}: reply route unavailable ({why}); advertising a placeholder",
                super::super::brand::brand().chat_marker()
            );
            reply_note = (!env.notify).then(|| format!("Replies are unavailable ({why})."));
            if cfg!(windows) {
                format!(
                    r"uds:\\.\pipe\{}-noreply",
                    super::super::brand::brand().reply_dir_name
                )
            } else {
                format!(
                    "uds:/tmp/{}-noreply.sock",
                    super::super::brand::brand().reply_dir_name
                )
            }
        }
    });
    let user = user_frame(env, peer_key, reply_from.as_deref(), mode)?;
    let mut frames = Vec::new();
    if cfg!(windows) {
        frames.push(json!({"type": "auth", "token": files.token}));
    }
    frames.push(user);
    let mut lines = Vec::new();
    for frame in frames {
        lines.push(frame_line(&frame)?);
    }
    let ChatStream {
        mut writer,
        reader,
        abort,
    } = connect(&files.socket).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound
        | std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::PermissionDenied => {
            shim::gone("This chat's messaging socket is not accepting connections.")
        }
        std::io::ErrorKind::TimedOut => shim::io(&format!("Couldn't reach the chat: {e}")),
        _ => shim::io(&format!("Couldn't reach the chat: {}", e.kind())),
    })?;

    // The write stage has 3 s. The stream has no timeout of its own, so a watcher aborts it when
    // the bound passes, and the failed write is then reported as the chat not taking the message.
    let writing = watch(Arc::clone(&abort), Instant::now() + ACK_WINDOW, None);
    let sent: Result<(), ChatError> = (|| {
        for line in lines {
            writer
                .write_all(line.as_bytes())
                .and_then(|_| writer.flush())
                .map_err(|e| {
                    if writing.fired() {
                        shim::io(&format!("The chat did not take the message: {e}"))
                    } else {
                        shim::gone(&super::super::brand::branded(
                            "The chat closed the connection while @product@ was sending.",
                        ))
                    }
                })?;
        }
        Ok(())
    })();
    writing.finish();
    sent?;
    if let Ok(store) = Store::open_default() {
        super::super::trace::mark(&store, &env.id, "claude_socket_submission", "written");
        super::super::trace::waiting(&store, &env.id, "claude_pickup_wait");
    }

    let (tx, rx) = mpsc::channel::<Value>();
    // Ends at the chat's close, after 10 s or after 64 KiB, whichever comes first (a watcher
    // aborts the stream at the deadline: a blocked read cannot time out by itself).
    let reading = watch(abort, Instant::now() + ACK_DEADLINE, None);
    std::thread::spawn(move || {
        read_lines(
            reader,
            Instant::now() + ACK_DEADLINE,
            ACK_MAX_BYTES,
            |line| match serde_json::from_str::<Value>(line.trim()) {
                Ok(frame) => tx.send(frame).is_ok(),
                Err(_) => true,
            },
        );
        reading.finish();
    });
    let posted = Instant::now();
    let deadline = posted + ACK_WINDOW;
    let mut heard_anything = false;
    let finish = |receipt: Receipt| -> Receipt {
        match &reply_note {
            Some(note) => Receipt {
                detail: format!("{} {note}", receipt.detail).trim().to_string(),
                ..receipt
            },
            None => receipt,
        }
    };
    loop {
        // Claude answers on the reply address, not on this connection: nothing when it
        // takes the message, a notice within a moment when it holds or refuses it.
        if let Some(receipt) = status_receipt(shim::env_id(env)) {
            return Ok(finish(receipt));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(finish(unanswered(session, mode, reply_socket)));
        }
        match rx.recv_timeout(left.min(STATUS_POLL)) {
            Ok(frame) => {
                heard_anything = true;
                match classify(&frame) {
                    Some(Verdict::Delivered(r)) => return Ok(finish(shim::delivered(&r))),
                    Some(Verdict::Queued(r)) => return Ok(finish(shim::queued(&r))),
                    Some(Verdict::Held(r)) => return Ok(finish(shim::held(&r))),
                    Some(Verdict::Refused(r)) => {
                        let r = if r.is_empty() {
                            "refused by that session's settings".to_string()
                        } else {
                            r
                        };
                        return Ok(finish(shim::refused(&r)));
                    }
                    Some(Verdict::Protocol(r)) => return Ok(shim::unsupported(&r)),
                    Some(Verdict::AuthRejected(r)) => return Err(shim::auth_rejected(&r)),
                    None => {}
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let grace = (posted + STATUS_GRACE).min(deadline);
                while Instant::now() < grace {
                    if let Some(receipt) = status_receipt(shim::env_id(env)) {
                        return Ok(finish(receipt));
                    }
                    std::thread::sleep(STATUS_POLL);
                }
                return if heard_anything || !cfg!(windows) {
                    Ok(finish(unanswered(session, mode, reply_socket)))
                } else {
                    Err(shim::auth_rejected(
                        "The chat closed the connection right after the handshake.",
                    ))
                };
            }
        }
    }
}

#[cfg(test)]
mod expected_hold_tests {
    use super::*;

    #[test]
    fn a_silent_send_is_held_or_refused_when_the_chat_will_hold_or_refuse_it() {
        let ask = |setting, sender, chat| expected_hold(setting, sender, chat).map(|(r, _)| r);
        assert_eq!(ask(Inbound::Refuse, "bypass", None), Some(true));
        assert_eq!(ask(Inbound::Hold, "bypass", Some("bypass")), Some(false));
        assert_eq!(
            ask(Inbound::Unset, "bypass", Some("prompting")),
            Some(false)
        );
        assert_eq!(ask(Inbound::Unset, "bypass", Some("bypass")), None);
        assert_eq!(ask(Inbound::Unset, "bypass", None), None);
        assert_eq!(ask(Inbound::Accept, "bypass", Some("prompting")), None);
    }
}
