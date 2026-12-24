/// Run the Telegram long-poll loop. Intended to be spawned as a tokio task.
///
/// - `bot_token`: the Telegram Bot API token
/// - `allowed_users`: Telegram user IDs that are permitted to interact
/// - `port`: local daemon HTTP port (for self-calls)
/// - `daemon_token`: bearer token accepted by the daemon API
/// - `binding_store_path`: the file that keeps which chat is bound to which session
pub async fn run_telegram_bot(
    bot_token: String,
    allowed_users: Vec<u64>,
    port: u16,
    daemon_token: String,
    runtime_status: TelegramRuntimeStatusStore,
    binding_store_path: PathBuf,
) {
    run_telegram_bot_with_api_base(
        bot_token,
        allowed_users,
        port,
        daemon_token,
        runtime_status,
        binding_store_path,
        "https://api.telegram.org".to_string(),
        25,
        Duration::from_secs(5),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn run_telegram_bot_with_api_base(
    bot_token: String,
    allowed_users: Vec<u64>,
    port: u16,
    daemon_token: String,
    runtime_status: TelegramRuntimeStatusStore,
    binding_store_path: PathBuf,
    api_base_url: String,
    poll_timeout_secs: u64,
    retry_delay: Duration,
) {
    // Long polls hold the request open for `poll_timeout_secs`; the ceiling leaves headroom.
    let http = match rightkit_agent_daemon::http_client::endpoint_client(
        &api_base_url,
        Duration::from_secs(poll_timeout_secs.saturating_add(35)),
    ) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(error = %error, "telegram could not build its HTTP client");
            return;
        }
    };
    let daemon = HttpDaemonClient::new(port, daemon_token);
    let default_session = "telegram-default";
    if let Err(error) = daemon
        .ensure_session(
            default_session,
            "Telegram remote",
            "telegram-remote",
            "telegram",
        )
        .await
    {
        tracing::warn!(error = %error, "telegram failed to ensure remote session");
        update_status(&runtime_status, |status| {
            status.last_error_at = Some(status_timestamp());
            status.last_error = Some(format!("failed to ensure remote session: {error}"));
        });
        return;
    }

    let tg_config = TelegramConfig {
        bot_token: bot_token.clone(),
        allowed_users,
        default_session: default_session.to_string(),
    };
    let bot = TelegramBot::new_with_binding_store(daemon, &tg_config, &binding_store_path);
    let allowed_users: HashSet<u64> = tg_config.allowed_users.iter().copied().collect();

    let mut offset: i64 = 0;
    let mut chat_event_seq: HashMap<i64, i64> = HashMap::new();
    let mut chat_event_sessions: HashMap<i64, String> = HashMap::new();
    let mut poll_backoff = TelegramPollBackoff::new(retry_delay);

    update_status(&runtime_status, |status| {
        status.started_at = Some(status_timestamp());
        status.last_error = None;
        status.consecutive_failures = 0;
        status.next_retry_ms = None;
    });
    info!("telegram long-poll loop started");

    loop {
        let url = format!(
            "{}?offset={}&timeout={}",
            telegram_api_url(&api_base_url, &bot_token, "getUpdates"),
            offset,
            poll_timeout_secs
        );

        update_status(&runtime_status, |status| {
            status.last_poll_at = Some(status_timestamp());
            status.update_offset = offset;
        });

        let resp = match http
            .send_any(&rightkit_http::Request::get(url).redact_value(&bot_token))
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let delay = poll_backoff.record_failure();
                tracing::warn!(error = %e, "telegram getUpdates network error");
                update_status(&runtime_status, |status| {
                    status.last_error_at = Some(status_timestamp());
                    status.last_error = Some(format!("getUpdates network error: {e}"));
                    status.consecutive_failures = poll_backoff.failures();
                    status.next_retry_ms = Some(delay.as_millis() as u64);
                });
                tokio::time::sleep(delay).await;
                continue;
            }
        };

        let body: Value = match resp.json() {
            Ok(v) => v,
            Err(e) => {
                let delay = poll_backoff.record_failure();
                tracing::warn!(error = %e, "telegram getUpdates parse error");
                update_status(&runtime_status, |status| {
                    status.last_error_at = Some(status_timestamp());
                    status.last_error = Some(format!("getUpdates parse error: {e}"));
                    status.consecutive_failures = poll_backoff.failures();
                    status.next_retry_ms = Some(delay.as_millis() as u64);
                });
                tokio::time::sleep(delay).await;
                continue;
            }
        };

        if !body.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            let delay = poll_backoff.record_failure();
            tracing::warn!(body = %body, "telegram getUpdates non-ok response");
            update_status(&runtime_status, |status| {
                status.last_error_at = Some(status_timestamp());
                status.last_error = Some(format!("getUpdates non-ok response: {body}"));
                status.consecutive_failures = poll_backoff.failures();
                status.next_retry_ms = Some(delay.as_millis() as u64);
            });
            tokio::time::sleep(delay).await;
            continue;
        }
        poll_backoff.reset();
        update_status(&runtime_status, |status| {
            status.last_success_at = Some(status_timestamp());
            status.last_error = None;
            status.consecutive_failures = 0;
            status.next_retry_ms = None;
            status.update_offset = offset;
        });

        let results = match body.get("result").and_then(|r| r.as_array()) {
            Some(arr) => arr.clone(),
            None => {
                // Empty poll — loop immediately (offset unchanged).
                continue;
            }
        };

        for update in &results {
            let (update_id, tg_update, cq_id) = match parse_update(update) {
                Some(t) => t,
                None => {
                    // Unknown update shape — still advance the offset.
                    if let Some(uid) = update.get("update_id").and_then(|u| u.as_u64()) {
                        offset = offset.max(uid as i64 + 1);
                    }
                    continue;
                }
            };

            // Advance offset before the async call so we never re-process.
            offset = offset.max(update_id as i64 + 1);

            // Answer callbacks immediately to dismiss the Telegram spinner.
            if let Some(ref cqid) = cq_id {
                answer_callback(&http, &api_base_url, &bot_token, cqid).await;
            }

            let authorized_update = allowed_users.contains(&tg_update.user_id());
            let chat_id = tg_update.chat_id();

            // The cursor is taken before the message is submitted, so its own reply is past it.
            if authorized_update {
                follow_chat(&bot, chat_id, &mut chat_event_sessions, &mut chat_event_seq).await;
            }

            match bot.handle(tg_update).await {
                Ok(reply) => send_reply(&http, &api_base_url, &bot_token, reply).await,
                Err(e) => {
                    tracing::warn!(chat_id = %chat_id, error = %e, "telegram update handler error");
                }
            }

            if authorized_update {
                // `/session` may have moved the chat.
                follow_chat(&bot, chat_id, &mut chat_event_sessions, &mut chat_event_seq).await;
                update_chat_cursors(&runtime_status, &chat_event_seq, &chat_event_sessions);
            }
        }

        for (chat_id, after_seq) in chat_event_seq.iter_mut() {
            match bot.event_replies_after(*chat_id, *after_seq).await {
                Ok((next_seq, replies)) => {
                    *after_seq = next_seq;
                    for reply in replies {
                        send_reply(&http, &api_base_url, &bot_token, reply).await;
                    }
                }
                Err(e) => {
                    tracing::warn!(chat_id = %chat_id, error = %e, "telegram event poll error");
                    update_status(&runtime_status, |status| {
                        status.last_error_at = Some(status_timestamp());
                        status.last_error = Some(format!("event poll error: {e}"));
                    });
                }
            }
        }
        update_chat_cursors(&runtime_status, &chat_event_seq, &chat_event_sessions);
    }
}

/// Start following the chat's session from its last event, when the chat is not already following
/// it. When that cannot be read the chat is not followed, rather than sent the whole history.
async fn follow_chat<D: DaemonClient>(
    bot: &TelegramBot<D>,
    chat_id: i64,
    sessions: &mut HashMap<i64, String>,
    cursors: &mut HashMap<i64, i64>,
) {
    let session_id = bot.session_for_chat(chat_id);
    if sessions.get(&chat_id) == Some(&session_id) {
        return;
    }
    match bot.latest_seq(&session_id).await {
        Ok(seq) => {
            sessions.insert(chat_id, session_id);
            cursors.insert(chat_id, seq);
        }
        Err(error) => {
            tracing::warn!(chat_id = %chat_id, error = %error, "telegram could not start following the session");
            sessions.remove(&chat_id);
            cursors.remove(&chat_id);
        }
    }
}
