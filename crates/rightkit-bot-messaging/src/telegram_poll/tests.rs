use super::*;
use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::task::JoinHandle;

#[test]
fn approval_resolution_payload_uses_daemon_camel_case_contract() {
    let body = approval_resolution_body("tc-1", true);

    assert_eq!(body["toolCallId"], "tc-1");
    assert_eq!(body["approved"], true);
    assert!(body.get("tool_call_id").is_none());
}

#[test]
fn telegram_poll_backoff_doubles_until_cap_and_resets() {
    let mut backoff = TelegramPollBackoff::new(Duration::from_millis(250));
    assert_eq!(backoff.record_failure(), Duration::from_millis(250));
    assert_eq!(backoff.record_failure(), Duration::from_millis(500));
    assert_eq!(backoff.record_failure(), Duration::from_millis(1000));
    backoff.reset();
    assert_eq!(backoff.failures(), 0);
    assert_eq!(backoff.record_failure(), Duration::from_millis(250));

    let mut capped = TelegramPollBackoff::new(Duration::from_secs(30));
    assert_eq!(capped.record_failure(), Duration::from_secs(30));
    assert_eq!(capped.record_failure(), Duration::from_secs(60));
    assert_eq!(capped.record_failure(), Duration::from_secs(60));
}

#[derive(Clone, Default)]
struct FakeTelegramState {
    polls: Arc<AtomicUsize>,
    non_ok_polls_remaining: Arc<AtomicUsize>,
    update_batches_remaining: Arc<AtomicUsize>,
    scripted_update_batches: Arc<Mutex<std::collections::VecDeque<Value>>>,
    sent_messages: Arc<Mutex<Vec<Value>>>,
    reject_send_on_substring: Arc<Mutex<Option<(String, usize)>>>,
    rejected_sends: Arc<AtomicUsize>,
}

#[derive(Clone, Default)]
struct FakeDaemonState {
    created_sessions: Arc<Mutex<Vec<Value>>>,
    recorded_bindings: Arc<Mutex<Vec<Value>>>,
    fanout_messages: Arc<Mutex<Vec<Value>>>,
    fanout_idempotency_headers: Arc<Mutex<Vec<Option<String>>>>,
    interrupts: Arc<AtomicUsize>,
    proactive_events: Arc<Mutex<Vec<ProtocolEvent>>>,
}

async fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn spawn_router(router: Router) -> (u16, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (port, handle)
}

async fn fake_telegram_handler(
    State(state): State<FakeTelegramState>,
    req: Request<Body>,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    if method == Method::GET && path.ends_with("/getUpdates") {
        state.polls.fetch_add(1, Ordering::SeqCst);
        if state
            .non_ok_polls_remaining
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                if remaining > 0 {
                    Some(remaining - 1)
                } else {
                    None
                }
            })
            .is_ok()
        {
            return Json(serde_json::json!({
                "ok": false,
                "description": "temporary Telegram outage"
            }))
            .into_response();
        }
        let scripted = state.scripted_update_batches.lock().unwrap().pop_front();
        let result = if let Some(batch) = scripted {
            batch
        } else if state
            .update_batches_remaining
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                if remaining > 0 {
                    Some(remaining - 1)
                } else {
                    None
                }
            })
            .is_ok()
        {
            serde_json::json!([
                {
                    "update_id": 10,
                    "message": {
                        "from": { "id": 42 },
                        "chat": { "id": 7001 },
                        "text": "hello from telegram"
                    }
                },
                {
                    "update_id": 11,
                    "message": {
                        "from": { "id": 42 },
                        "chat": { "id": 7001 },
                        "text": "/stop"
                    }
                }
            ])
        } else {
            serde_json::json!([])
        };
        return Json(serde_json::json!({ "ok": true, "result": result })).into_response();
    }

    if method == Method::POST && path.ends_with("/sendMessage") {
        let body = to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        let should_reject = {
            let mut guard = state.reject_send_on_substring.lock().unwrap();
            if let Some((needle, remaining)) = guard.as_mut() {
                if *remaining > 0 && text.contains(needle.as_str()) {
                    *remaining -= 1;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if should_reject {
            state.rejected_sends.fetch_add(1, Ordering::SeqCst);
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({
                    "ok": false,
                    "error_code": 429,
                    "description": "Too Many Requests"
                })),
            )
                .into_response();
        }
        state.sent_messages.lock().unwrap().push(value);
        return Json(serde_json::json!({
            "ok": true,
            "result": { "message_id": 1 }
        }))
        .into_response();
    }

    (StatusCode::NOT_FOUND, "unexpected Telegram API request").into_response()
}

async fn fake_daemon_handler(State(state): State<FakeDaemonState>, req: Request<Body>) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let authorized = req
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some("Bearer daemon-token");
    if !authorized {
        return (StatusCode::UNAUTHORIZED, "missing bearer token").into_response();
    }

    if method == Method::POST && path == "/sessions" {
        let body = to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        state.created_sessions.lock().unwrap().push(value);
        return Json(serde_json::json!({
            "id": "telegram-default",
            "toolset": "telegram-remote",
            "mcpChannel": "telegram"
        }))
        .into_response();
    }

    if method == Method::POST && path == "/remote/bindings" {
        let body = to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        state.recorded_bindings.lock().unwrap().push(value);
        return Json(serde_json::json!({ "ok": true })).into_response();
    }

    if method == Method::POST && path == "/remote/channels/telegram/fanout" {
        let idempotency_header = req
            .headers()
            .get("idempotency-key")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let body = to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        state.fanout_messages.lock().unwrap().push(value);
        state
            .fanout_idempotency_headers
            .lock()
            .unwrap()
            .push(idempotency_header);
        return Json(serde_json::json!({
            "ok": true,
            "channelId": "telegram",
            "attempted": 1,
            "delivered": 1,
            "failed": 0,
            "results": [{
                "bindingId": "telegram-target",
                "sessionId": "telegram-default",
                "targetRedacted": "telegram:target-1",
                "status": "delivered",
                "seq": 1,
                "error": null
            }]
        }))
        .into_response();
    }

    if method == Method::POST && path == "/sessions/telegram-default/interrupt" {
        state.interrupts.fetch_add(1, Ordering::SeqCst);
        return Json(serde_json::json!({ "ok": true })).into_response();
    }

    if method == Method::GET && path == "/sessions/telegram-default/events/history" {
        let query = req.uri().query().unwrap_or("");
        if let Some(after) = query
            .strip_prefix("after=")
            .and_then(|v| v.parse::<i64>().ok())
        {
            let events: Vec<ProtocolEvent> = state
                .proactive_events
                .lock()
                .unwrap()
                .iter()
                .filter(|ev| crate::daemon::event_seq(ev) > after)
                .cloned()
                .collect();
            return Json(events).into_response();
        }
        return Json(Vec::<rightkit_agent_engine_protocol::ProtocolEvent>::new()).into_response();
    }

    (StatusCode::NOT_FOUND, "unexpected daemon request").into_response()
}

#[tokio::test]
async fn long_poll_loop_submits_message_and_sends_reply_against_local_telegram_api() {
    let telegram = FakeTelegramState::default();
    telegram.update_batches_remaining.store(1, Ordering::SeqCst);
    let daemon = FakeDaemonState::default();

    let (telegram_port, telegram_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_telegram_handler))
            .with_state(telegram.clone()),
    )
    .await;
    let (daemon_port, daemon_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_daemon_handler))
            .with_state(daemon.clone()),
    )
    .await;

    let bindings_dir = tempfile::tempdir().unwrap();
    let runtime_status = new_telegram_runtime_status_store();
    let bot_handle = tokio::spawn(run_telegram_bot_with_api_base(
        "test-token".to_string(),
        vec![42],
        daemon_port,
        "daemon-token".to_string(),
        runtime_status.clone(),
        bindings_dir.path().join("telegram-bindings.json"),
        format!("http://127.0.0.1:{telegram_port}"),
        0,
        Duration::from_millis(1),
    ));

    for _ in 0..100 {
        let submitted = daemon.fanout_messages.lock().unwrap().len();
        let replies = telegram.sent_messages.lock().unwrap().len();
        if submitted >= 1 && replies >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    bot_handle.abort();
    telegram_handle.abort();
    daemon_handle.abort();

    let bindings = daemon.recorded_bindings.lock().unwrap().clone();
    assert_eq!(bindings.len(), 2, "bindings: {bindings:?}");
    assert_eq!(bindings[0]["channelId"], "telegram");
    assert_eq!(bindings[0]["targetKey"], "7001");
    assert_eq!(bindings[0]["sessionId"], "telegram-default");
    assert_eq!(bindings[1]["channelId"], "telegram");
    assert_eq!(bindings[1]["targetKey"], "7001");
    assert_eq!(bindings[1]["sessionId"], "telegram-default");

    let fanout = daemon.fanout_messages.lock().unwrap().clone();
    assert_eq!(fanout.len(), 1, "fanout: {fanout:?}");
    assert_eq!(fanout[0]["text"], "hello from telegram");
    assert_eq!(fanout[0]["source"], "telegram-long-poll");
    assert_eq!(fanout[0]["targetKey"], "7001");
    assert_eq!(fanout[0]["sessionId"], "telegram-default");
    assert_eq!(daemon.interrupts.load(Ordering::SeqCst), 1);

    let created = daemon.created_sessions.lock().unwrap().clone();
    assert_eq!(created.len(), 1, "created: {created:?}");
    assert_eq!(created[0]["id"], "telegram-default");
    assert_eq!(created[0]["title"], "Telegram remote");
    assert_eq!(created[0]["toolset"], "telegram-remote");
    assert_eq!(created[0]["mcpChannel"], "telegram");

    let replies = telegram.sent_messages.lock().unwrap().clone();
    assert_eq!(replies.len(), 2, "replies: {replies:?}");
    assert_eq!(replies[0]["chat_id"], 7001);
    assert_eq!(replies[0]["text"], "📨 Sent.");
    assert_eq!(replies[1]["chat_id"], 7001);
    assert_eq!(replies[1]["text"], "🛑 Stop requested.");

    let runtime = runtime_status.lock().unwrap().clone();
    assert!(runtime.last_success_at.is_some(), "runtime: {runtime:?}");
    assert_eq!(runtime.active_chat_count, 1);
    assert_eq!(runtime.chat_cursors[0].session_id, "telegram-default");
}

#[tokio::test]
async fn long_poll_loop_recovers_after_transient_telegram_failure() {
    let telegram = FakeTelegramState::default();
    telegram.non_ok_polls_remaining.store(1, Ordering::SeqCst);
    telegram.update_batches_remaining.store(1, Ordering::SeqCst);
    let daemon = FakeDaemonState::default();

    let (telegram_port, telegram_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_telegram_handler))
            .with_state(telegram.clone()),
    )
    .await;
    let (daemon_port, daemon_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_daemon_handler))
            .with_state(daemon.clone()),
    )
    .await;

    let bindings_dir = tempfile::tempdir().unwrap();
    let runtime_status = new_telegram_runtime_status_store();
    let bot_handle = tokio::spawn(run_telegram_bot_with_api_base(
        "test-token".to_string(),
        vec![42],
        daemon_port,
        "daemon-token".to_string(),
        runtime_status.clone(),
        bindings_dir.path().join("telegram-bindings.json"),
        format!("http://127.0.0.1:{telegram_port}"),
        0,
        Duration::from_millis(1),
    ));

    for _ in 0..100 {
        if daemon.interrupts.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    bot_handle.abort();
    telegram_handle.abort();
    daemon_handle.abort();

    assert!(
        telegram.polls.load(Ordering::SeqCst) >= 2,
        "expected retry after transient failure"
    );
    let fanout = daemon.fanout_messages.lock().unwrap().clone();
    assert_eq!(fanout.len(), 1, "fanout: {fanout:?}");
    assert_eq!(daemon.interrupts.load(Ordering::SeqCst), 1);
    let runtime = runtime_status.lock().unwrap().clone();
    assert!(runtime.last_success_at.is_some(), "runtime: {runtime:?}");
    assert_eq!(runtime.last_error, None);
    assert_eq!(runtime.consecutive_failures, 0);
    assert_eq!(runtime.next_retry_ms, None);
}

#[tokio::test]
async fn a_chat_starts_following_at_the_end_of_the_history() {
    let event = ProtocolEvent::RunFailed {
        session_id: "s1".into(),
        seq: 7,
        created_at: "t".into(),
        error: "old".into(),
        kind: String::new(),
        hint: String::new(),
    };
    let config = TelegramConfig {
        bot_token: "t".into(),
        allowed_users: vec![1],
        default_session: "s1".into(),
    };
    let bot = TelegramBot::new(crate::StubDaemon::new().with_events(vec![event]), &config);
    let (mut sessions, mut cursors, mut pending_chunks) =
        (HashMap::new(), HashMap::new(), HashMap::new());
    follow_chat(&bot, 10, &mut sessions, &mut cursors, &mut pending_chunks).await;
    let (_, replies) = bot.event_replies_after(10, cursors[&10]).await.unwrap();
    assert!(replies.is_empty());
}

#[tokio::test]
async fn proactive_reply_resumes_after_middle_chunk_rejection_without_skipping_buttons() {
    use rightkit_agent_engine_protocol::{AssistantMessagePhase, ToolCall, TranscriptMessage};

    let telegram = FakeTelegramState::default();
    telegram.update_batches_remaining.store(1, Ordering::SeqCst);
    // Reject the middle chunk 4 times (> SEND_REPLY_MAX_ATTEMPTS), forcing both inline retry
    // exhaustion on poll 1 and cross-poll checkpoint resume on poll 2.
    *telegram.reject_send_on_substring.lock().unwrap() = Some(("MIDCHUNK-".to_string(), 4));

    let long_risk = format!(
        "CHUNK0-{}\nMIDCHUNK-{}\nTAILCHUNK-{}",
        "a".repeat(3800),
        "b".repeat(3800),
        "c".repeat(500)
    );
    let daemon = FakeDaemonState::default();
    *daemon.proactive_events.lock().unwrap() = vec![
        ProtocolEvent::ToolApprovalRequested {
            session_id: "telegram-default".into(),
            seq: 5,
            created_at: "t".into(),
            call: ToolCall {
                extra_content: None,
                id: "tc-chunk".into(),
                name: "deploy".into(),
                arguments_json: "{}".into(),
            },
            risk_label: long_risk,
            proposed_change: None,
            policy_source: None,
            middleware_decisions: vec![],
            effects: None,
            details: None,
        },
        ProtocolEvent::AssistantMessageCompleted {
            session_id: "telegram-default".into(),
            seq: 6,
            created_at: "t".into(),
            message: TranscriptMessage::Assistant {
                id: "a-follow".into(),
                created_at: "t".into(),
                content: "follow-up answer".into(),
                reasoning_content: None,
                tool_calls: vec![],
                pinned: false,
                origin: None,
            },
            phase: AssistantMessagePhase::Final,
        },
    ];

    let (telegram_port, telegram_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_telegram_handler))
            .with_state(telegram.clone()),
    )
    .await;
    let (daemon_port, daemon_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_daemon_handler))
            .with_state(daemon.clone()),
    )
    .await;

    let bindings_dir = tempfile::tempdir().unwrap();
    let runtime_status = new_telegram_runtime_status_store();
    let bot_handle = tokio::spawn(run_telegram_bot_with_api_base(
        "test-token".to_string(),
        vec![42],
        daemon_port,
        "daemon-token".to_string(),
        runtime_status.clone(),
        bindings_dir.path().join("telegram-bindings.json"),
        format!("http://127.0.0.1:{telegram_port}"),
        0,
        Duration::from_millis(1),
    ));

    assert!(
        wait_for(Duration::from_secs(30), || {
            runtime_status
                .lock()
                .unwrap()
                .chat_cursors
                .first()
                .is_some_and(|c| c.last_pushed_seq >= 6)
        })
        .await,
        "timed out waiting for proactive reply recovery and cursor advancement"
    );

    bot_handle.abort();
    telegram_handle.abort();
    daemon_handle.abort();

    assert_eq!(
        telegram.rejected_sends.load(Ordering::SeqCst),
        4,
        "expected all 4 transient middle-chunk rejections to be retried"
    );

    let sent = telegram.sent_messages.lock().unwrap().clone();
    let chunk0: Vec<&Value> = sent
        .iter()
        .filter(|m| {
            m.get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("CHUNK0-"))
        })
        .collect();
    let chunk1: Vec<&Value> = sent
        .iter()
        .filter(|m| {
            m.get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("MIDCHUNK-"))
        })
        .collect();
    let chunk2: Vec<&Value> = sent
        .iter()
        .filter(|m| {
            m.get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("TAILCHUNK-"))
        })
        .collect();
    let followup: Vec<&Value> = sent
        .iter()
        .filter(|m| {
            m.get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("follow-up answer"))
        })
        .collect();

    assert_eq!(chunk0.len(), 1, "chunk 0 must be sent once, not duplicated");
    assert_eq!(
        chunk1.len(),
        1,
        "middle chunk must recover and be sent once"
    );
    assert_eq!(chunk2.len(), 1, "final chunk must not be skipped");
    assert_eq!(
        chunk2[0]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "approve:tc-chunk"
    );
    assert_eq!(
        chunk2[0]["reply_markup"]["inline_keyboard"][0][1]["callback_data"],
        "deny:tc-chunk"
    );
    assert_eq!(
        followup.len(),
        1,
        "subsequent event reply must be delivered after recovery"
    );

    let runtime = runtime_status.lock().unwrap().clone();
    assert_eq!(runtime.chat_cursors.len(), 1);
    assert_eq!(runtime.chat_cursors[0].last_pushed_seq, 6);
}

#[tokio::test]
async fn redelivered_update_across_restart_reuses_idempotency_key_while_distinct_updates_differ() {
    let telegram = FakeTelegramState::default();
    let daemon = FakeDaemonState::default();

    let (telegram_port, telegram_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_telegram_handler))
            .with_state(telegram.clone()),
    )
    .await;
    let (daemon_port, daemon_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_daemon_handler))
            .with_state(daemon.clone()),
    )
    .await;

    let bindings_dir = tempfile::tempdir().unwrap();
    let binding_path = bindings_dir.path().join("telegram-bindings.json");
    let bot_token = "987654321:secret-part-never-exposed".to_string();

    // First poller instance receives update 500 and stops before Telegram acknowledges the offset.
    telegram
        .scripted_update_batches
        .lock()
        .unwrap()
        .push_back(serde_json::json!([
            {
                "update_id": 500,
                "message": {
                    "from": { "id": 42 },
                    "chat": { "id": 7001 },
                    "text": "deploy now"
                }
            }
        ]));

    let first_handle = tokio::spawn(run_telegram_bot_with_api_base(
        bot_token.clone(),
        vec![42],
        daemon_port,
        "daemon-token".to_string(),
        new_telegram_runtime_status_store(),
        binding_path.clone(),
        format!("http://127.0.0.1:{telegram_port}"),
        0,
        Duration::from_millis(1),
    ));
    assert!(
        wait_for(Duration::from_secs(30), || {
            !daemon.fanout_messages.lock().unwrap().is_empty()
        })
        .await,
        "timed out waiting for first update fanout"
    );
    first_handle.abort();

    // A server of its own: a request the first poller left open would take the second batch from a shared one, while
    // Telegram keeps an update until it is acknowledged.
    let telegram = FakeTelegramState::default();
    let (restarted_port, restarted_handle) = spawn_router(
        Router::new()
            .fallback(any(fake_telegram_handler))
            .with_state(telegram.clone()),
    )
    .await;

    // Fresh poller instance after restart receives update 500 redelivered AND a distinct legitimate
    // update 501 with identical text.
    telegram
        .scripted_update_batches
        .lock()
        .unwrap()
        .push_back(serde_json::json!([
            {
                "update_id": 500,
                "message": {
                    "from": { "id": 42 },
                    "chat": { "id": 7001 },
                    "text": "deploy now"
                }
            },
            {
                "update_id": 501,
                "message": {
                    "from": { "id": 42 },
                    "chat": { "id": 7001 },
                    "text": "deploy now"
                }
            }
        ]));

    let second_handle = tokio::spawn(run_telegram_bot_with_api_base(
        bot_token,
        vec![42],
        daemon_port,
        "daemon-token".to_string(),
        new_telegram_runtime_status_store(),
        binding_path,
        format!("http://127.0.0.1:{restarted_port}"),
        0,
        Duration::from_millis(1),
    ));
    assert!(
        wait_for(Duration::from_secs(30), || {
            daemon.fanout_messages.lock().unwrap().len() >= 3
        })
        .await,
        "timed out waiting for replayed and distinct updates"
    );
    second_handle.abort();
    restarted_handle.abort();
    telegram_handle.abort();
    daemon_handle.abort();

    let fanout = daemon.fanout_messages.lock().unwrap().clone();
    let headers = daemon.fanout_idempotency_headers.lock().unwrap().clone();
    assert_eq!(fanout.len(), 3, "fanout: {fanout:?}");
    assert_eq!(headers.len(), 3, "headers: {headers:?}");

    let k0 = fanout[0]["idempotencyKey"].as_str().unwrap();
    let k1 = fanout[1]["idempotencyKey"].as_str().unwrap();
    let k2 = fanout[2]["idempotencyKey"].as_str().unwrap();
    assert_eq!(k0, "telegram:bot-987654321:500");
    assert_eq!(
        k0, k1,
        "redelivered update 500 across restart must reuse the exact same idempotencyKey"
    );
    assert_eq!(k2, "telegram:bot-987654321:501");
    assert_ne!(
        k1, k2,
        "two legitimate updates with identical text and distinct update_ids must differ"
    );
    assert!(
        !k0.contains("secret-part-never-exposed"),
        "bot token secret must never appear in idempotencyKey: {k0}"
    );
    assert_eq!(headers[0].as_deref(), Some(k0));
    assert_eq!(headers[1].as_deref(), Some(k1));
    assert_eq!(headers[2].as_deref(), Some(k2));
}
