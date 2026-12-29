/// Send a reply to Telegram via `sendMessage`.
fn telegram_api_url(api_base_url: &str, bot_token: &str, method: &str) -> String {
    format!(
        "{}/bot{}/{}",
        api_base_url.trim_end_matches('/'),
        bot_token,
        method
    )
}

/// Bounded per-chunk retry attempts inside one `send_reply` call for definite transient rejections.
const SEND_REPLY_MAX_ATTEMPTS: usize = 3;
/// Cap on inline retry backoff inside `send_reply`; longer waits defer to the next poll pass.
const SEND_REPLY_MAX_BACKOFF: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SendReplyError {
    /// Zero-based index of the first chunk not confirmed delivered.
    next_chunk: usize,
    /// True for definite transient rejections (429/5xx/connect failure) safe to retry later.
    retryable: bool,
    /// True when the request may already have been delivered (do not blindly duplicate).
    ambiguous: bool,
    error: String,
}

#[derive(Debug)]
enum TelegramPostError {
    Transient {
        message: String,
        retry_after: Option<Duration>,
    },
    Ambiguous(String),
    Permanent(String),
}

impl TelegramPostError {
    fn message(&self) -> &str {
        match self {
            TelegramPostError::Transient { message, .. }
            | TelegramPostError::Ambiguous(message)
            | TelegramPostError::Permanent(message) => message,
        }
    }
}

async fn send_reply(
    client: &Client,
    api_base_url: &str,
    bot_token: &str,
    reply: TelegramReply,
    base_retry_delay: Duration,
) -> Result<(), SendReplyError> {
    send_reply_from(client, api_base_url, bot_token, reply, 0, base_retry_delay).await
}

async fn send_reply_from(
    client: &Client,
    api_base_url: &str,
    bot_token: &str,
    reply: TelegramReply,
    start_chunk: usize,
    base_retry_delay: Duration,
) -> Result<(), SendReplyError> {
    let url = telegram_api_url(api_base_url, bot_token, "sendMessage");

    // Build inline keyboard if buttons are present.
    let reply_markup = if reply.buttons.is_empty() {
        Value::Null
    } else {
        build_inline_keyboard(&reply.buttons)
    };

    // Telegram rejects a message longer than 4096 UTF-16 units, so long replies go out in
    // chunks; the buttons ride on the last chunk so they sit under the full text.
    let chunks = split_telegram_text(&reply.text, TELEGRAM_MAX_MESSAGE_UTF16);
    let last = chunks.len().saturating_sub(1);
    for (index, chunk) in chunks.into_iter().enumerate().skip(start_chunk) {
        let mut body = serde_json::json!({
            "chat_id": reply.chat_id,
            "text": chunk,
        });
        if index == last && !reply_markup.is_null() {
            body["reply_markup"] = reply_markup.clone();
        }
        let mut attempt = 0usize;
        loop {
            match telegram_post_classified(client, url.clone(), bot_token, &body).await {
                Ok(()) => break,
                Err(TelegramPostError::Transient {
                    message,
                    retry_after,
                }) => {
                    attempt += 1;
                    let delay = retry_after.unwrap_or_else(|| {
                        let factor = 1u32 << attempt.saturating_sub(1).min(10);
                        base_retry_delay.saturating_mul(factor)
                    });
                    if attempt >= SEND_REPLY_MAX_ATTEMPTS || delay > SEND_REPLY_MAX_BACKOFF {
                        return Err(SendReplyError {
                            next_chunk: index,
                            retryable: true,
                            ambiguous: false,
                            error: message,
                        });
                    }
                    tokio::time::sleep(delay.min(SEND_REPLY_MAX_BACKOFF)).await;
                }
                Err(TelegramPostError::Ambiguous(message)) => {
                    return Err(SendReplyError {
                        next_chunk: index,
                        retryable: false,
                        ambiguous: true,
                        error: message,
                    });
                }
                Err(TelegramPostError::Permanent(message)) => {
                    return Err(SendReplyError {
                        next_chunk: index,
                        retryable: false,
                        ambiguous: false,
                        error: message,
                    });
                }
            }
        }
    }
    Ok(())
}

/// Telegram's `sendMessage` text limit, counted in UTF-16 code units.
const TELEGRAM_MAX_MESSAGE_UTF16: usize = 4096;

/// Split `text` into pieces of at most `max_utf16` UTF-16 units each, never inside a
/// character, preferring to break after a newline. Empty text yields one empty piece.
fn split_telegram_text(text: &str, max_utf16: usize) -> Vec<String> {
    let max_utf16 = max_utf16.max(2);
    let mut chunks = Vec::new();
    let mut rest = text;
    loop {
        let mut units = 0usize;
        let mut end = rest.len();
        let mut last_newline = None;
        for (offset, ch) in rest.char_indices() {
            if units + ch.len_utf16() > max_utf16 {
                end = offset;
                break;
            }
            units += ch.len_utf16();
            if ch == '\n' {
                last_newline = Some(offset + 1);
            }
        }
        if end == rest.len() {
            chunks.push(rest.to_string());
            return chunks;
        }
        // Break at a newline only when it keeps at least half a chunk.
        let cut = last_newline.filter(|cut| *cut >= end / 2).unwrap_or(end);
        chunks.push(rest[..cut].to_string());
        rest = &rest[cut..];
    }
}

/// Answer a callback query (dismisses the Telegram spinner on the button).
async fn answer_callback(
    client: &Client,
    api_base_url: &str,
    bot_token: &str,
    callback_query_id: &str,
) {
    let url = telegram_api_url(api_base_url, bot_token, "answerCallbackQuery");
    let body = serde_json::json!({ "callback_query_id": callback_query_id });
    if let Err(e) = telegram_post_classified(client, url, bot_token, &body).await {
        tracing::warn!(
            callback_id = %callback_query_id,
            error = %e.message(),
            "telegram answerCallbackQuery failed"
        );
    }
}

fn telegram_retry_after(
    response: &rightkit_http::Response,
    parsed_body: Option<&Value>,
) -> Option<Duration> {
    response.retry_after().or_else(|| {
        parsed_body
            .and_then(|v| v.pointer("/parameters/retry_after"))
            .and_then(Value::as_u64)
            .map(Duration::from_secs)
    })
}

/// POST a Bot API method and classify failures into definite transient rejections, ambiguous
/// post-send failures, and permanent rejections. The bot token is registered for redaction and
/// never appears in the returned error text.
async fn telegram_post_classified(
    client: &Client,
    url: String,
    bot_token: &str,
    body: &Value,
) -> Result<(), TelegramPostError> {
    let request = rightkit_http::Request::post(url)
        .redact_value(bot_token)
        .json(body)
        .map_err(|e| TelegramPostError::Permanent(e.to_string()))?;
    let response = match client.send_any(&request).await {
        Ok(r) => r,
        Err(e) => {
            if !e.request_may_have_been_delivered() {
                return if matches!(
                    e.class(),
                    rightkit_http::ErrorClass::Transport | rightkit_http::ErrorClass::Timeout
                ) {
                    Err(TelegramPostError::Transient {
                        message: e.to_string(),
                        retry_after: None,
                    })
                } else {
                    Err(TelegramPostError::Permanent(e.to_string()))
                };
            }
            return Err(TelegramPostError::Ambiguous(e.to_string()));
        }
    };
    let parsed: Option<Value> = response.json().ok();
    if response.status == 429 || (500..=599).contains(&response.status) {
        return Err(TelegramPostError::Transient {
            message: format!("Telegram returned HTTP {}", response.status),
            retry_after: telegram_retry_after(&response, parsed.as_ref()),
        });
    }
    if !(200..300).contains(&response.status) {
        return Err(TelegramPostError::Permanent(format!(
            "Telegram returned HTTP {}",
            response.status
        )));
    }
    match parsed {
        Some(ref v) if v.get("ok").and_then(Value::as_bool) == Some(false) => {
            let code = v.get("error_code").and_then(Value::as_u64);
            let message = format!("Telegram returned ok=false (error_code={code:?})");
            if matches!(code, Some(429) | Some(500..=599)) {
                Err(TelegramPostError::Transient {
                    message,
                    retry_after: telegram_retry_after(&response, Some(v)),
                })
            } else {
                Err(TelegramPostError::Permanent(message))
            }
        }
        Some(_) => Ok(()),
        None => Err(TelegramPostError::Ambiguous(
            "Telegram returned an unreadable 2xx response".to_string(),
        )),
    }
}

/// Build Telegram inline keyboard markup JSON from a list of `InlineButton`s.
/// Puts all buttons in a single row.
fn build_inline_keyboard(buttons: &[InlineButton]) -> Value {
    let row: Vec<Value> = buttons
        .iter()
        .map(|b| serde_json::json!({ "text": b.label, "callback_data": b.data }))
        .collect();
    serde_json::json!({ "inline_keyboard": [row] })
}

/// Parse the raw Telegram update JSON into a `TelegramUpdate`, also returning
/// the `update_id` and, for callback queries, the `callback_query_id`.
fn parse_update(update: &Value) -> Option<(u64, TelegramUpdate, Option<String>)> {
    let update_id = update.get("update_id")?.as_u64()?;

    // Plain message
    if let Some(msg) = update.get("message") {
        let user_id = msg.pointer("/from/id")?.as_u64()?;
        let chat_id = msg.pointer("/chat/id")?.as_i64()?;
        let text = msg.get("text")?.as_str()?.to_string();
        return Some((
            update_id,
            TelegramUpdate::Message {
                user_id,
                chat_id,
                text,
            },
            None,
        ));
    }

    // Callback query (inline button tap)
    if let Some(cq) = update.get("callback_query") {
        let cq_id = cq.get("id")?.as_str()?.to_string();
        let user_id = cq.pointer("/from/id")?.as_u64()?;
        let chat_id = cq.pointer("/message/chat/id")?.as_i64()?;
        let data = cq.get("data")?.as_str()?.to_string();
        return Some((
            update_id,
            TelegramUpdate::Callback {
                user_id,
                chat_id,
                data,
            },
            Some(cq_id),
        ));
    }

    None
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------
