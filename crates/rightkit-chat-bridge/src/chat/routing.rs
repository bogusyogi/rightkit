use super::*;

/// Put `env` into a chat on this computer the way that works here: through
/// the running hub (a registered peer) when a direct post would be dropped,
/// else directly. `reply_socket` as in `deliver_local_via`. Refused while the
/// chat is off.
pub fn deliver_here(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Receipt {
    let proof = local_sender_proof(env);
    deliver_here_within(
        store,
        session,
        env,
        reply_socket,
        HUB_VERDICT_WAIT,
        proof.as_ref(),
    )
}

/// `send --self`: the send path of `send_text_routed` with the QA inbox as the one recipient.
/// The envelope is built, limited, stamped, traced and receipted as for a chat; only the final
/// hand-off differs (`deliver_self`). Refused while Chat is off here.
pub fn send_self_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let peer = self_peer(&me.alias);
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: peer,
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        send_to_peer(
            store,
            me,
            from,
            peer,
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

/// Send `text` from `from` to the chat `to` names. A chat on this computer
/// gets it at once; a chat on a linked computer gets it over ssh, and this
/// waits for that computer's receipt. Refused while Chat is off here.
pub fn send_text(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_traced(store, me, from, to, text, &new_trace_id())
}

/// `send_text` as the `send` command routes it (#627): a chat whose last activity is older than
/// 6 hours, or whose liveness is stale outside the recent idle Codex queue route, is refused (`ChatError::Stale`) unless `even_if_stale`;
/// the receipt names the chat it went to. `reply` and other exact-address callers use `send_text`.
pub fn send_text_checked(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(rightkit_chat_bridge_adapters::chat::RoutedSend {
        store,
        me,
        from,
        to,
        text,
        notify: false,
        stale: Some(even_if_stale),
        sessions: None,
        id: &new_trace_id(),
        answering: None,
    })
}

/// Send using the same local roster that identified the CLI caller.
pub fn send_text_checked_from_roster(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    even_if_stale: bool,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_text_routed(rightkit_chat_bridge_adapters::chat::RoutedSend {
        store,
        me,
        from,
        to,
        text,
        notify: false,
        stale: Some(even_if_stale),
        sessions: Some(sessions),
        id: &new_trace_id(),
        answering: None,
    })
}

/// The `reply` command's send to a chat on this computer, after the command proved the reply
/// context (the route of the delivered message `answering`, and that the caller is the chat that
/// received it). Only this entry may keep a reply for a chat that no process runs
/// (`offline_claude_reply_target`), and it re-checks the route of exactly `answering`. A public
/// helper, a file reply and an ordinary send never reach that fallback.
pub(super) fn send_local_reply_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    text: &str,
    id: &str,
    answering: &str,
) -> Result<SendOutcome, ChatError> {
    send_text_routed(rightkit_chat_bridge_adapters::chat::RoutedSend {
        store,
        me,
        from,
        to,
        text,
        notify: false,
        stale: None,
        sessions: None,
        id,
        answering: Some(answering),
    })
}

/// A notify-only send (`send --notify`), routed as `send_text_checked_from_roster_traced`.
pub fn send_notify_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    notice: Notice<'_>,
    sessions: &[LocalSession],
) -> Result<SendOutcome, ChatError> {
    send_text_routed(rightkit_chat_bridge_adapters::chat::RoutedSend {
        store,
        me,
        from,
        to,
        text: notice.text,
        notify: true,
        stale: Some(notice.even_if_stale),
        sessions: Some(sessions),
        id: notice.id,
        answering: None,
    })
}
