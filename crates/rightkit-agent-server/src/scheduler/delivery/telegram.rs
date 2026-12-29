use super::*;

pub(super) async fn deliver_telegram_chat_result(
    entry: &ScheduleEntry,
    session_id: &str,
    result_status: &str,
    target: &DeliveryTarget,
    source_artifact: Option<&Path>,
    fallback_content: &str,
) -> Result<(), String> {
    let chat_id = telegram_chat_id(target.target.as_deref())?;
    let token = resolve_configured_telegram_token()
        .ok_or_else(|| "Telegram bot token is not configured".to_string())?;
    let api_base = telegram_api_base_url()?;
    let text = telegram_schedule_message(
        entry,
        session_id,
        result_status,
        source_artifact,
        fallback_content,
    );
    let body = serde_json::json!({
        "chat_id": chat_id,
        "text": text,
        "disable_web_page_preview": true,
    });
    let url = format!(
        "{}/bot{}/sendMessage",
        api_base.as_str().trim_end_matches('/'),
        token
    );
    let client = rightkit_agent_daemon::http_client::endpoint_client(&url, Duration::from_secs(10))
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;
    // The bot token is part of the URL path: register it so no error text echoes it.
    let request = rightkit_http::Request::post(url)
        .redact_value(token)
        .json(&body)
        .map_err(|e| format!("Telegram sendMessage failed: {e}"))?;
    let response = client
        .send_any(&request)
        .await
        .map_err(|e| format!("Telegram sendMessage failed: {e}"))?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Telegram sendMessage returned HTTP {}",
            response.status
        ));
    }
    Ok(())
}

pub(in super::super) fn telegram_chat_id(target: Option<&str>) -> Result<i64, String> {
    let raw = target
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "target chat id is required".to_string())?;
    raw.parse::<i64>()
        .map_err(|_| "target chat id must be a numeric Telegram chat id".to_string())
}

pub(super) fn resolve_configured_telegram_token() -> Option<String> {
    let env_vars = std::env::vars().collect::<HashMap<_, _>>();
    let loader = rightkit_agent_config::ConfigLoader::new();
    let config = loader.apply_env(loader.load_files_default(), &env_vars);
    config
        .remote
        .telegram_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

pub(super) fn telegram_api_base_url() -> Result<url::Url, String> {
    url::Url::parse("https://api.telegram.org")
        .map_err(|e| format!("invalid Telegram API base URL: {e}"))
}

pub(super) fn telegram_schedule_message(
    entry: &ScheduleEntry,
    session_id: &str,
    result_status: &str,
    source_artifact: Option<&Path>,
    fallback_content: &str,
) -> String {
    let artifact = source_artifact
        .map(|path| format!("\nArtifact: {}", path.display()))
        .unwrap_or_default();
    truncate_telegram_text(&format!(
        "{} schedule `{}` finished with `{}`.\nSession: `{}`{}\n\n{}",
        rightkit_agent_config::app_name(),
        entry.id,
        result_status,
        session_id,
        artifact,
        delivery_message_content(source_artifact, fallback_content)
    ))
}

pub(in super::super) fn truncate_telegram_text(text: &str) -> String {
    // Telegram's 4096 limit counts UTF-16 code units, not chars.
    const MAX_TELEGRAM_TEXT_UNITS: usize = 4096;
    const MARKER_BUDGET_UNITS: usize = 32;
    if text.encode_utf16().count() <= MAX_TELEGRAM_TEXT_UNITS {
        return text.to_string();
    }
    let mut truncated = String::new();
    let mut units = 0usize;
    for ch in text.chars() {
        units += ch.len_utf16();
        if units > MAX_TELEGRAM_TEXT_UNITS - MARKER_BUDGET_UNITS {
            break;
        }
        truncated.push(ch);
    }
    truncated.push_str(&format!(
        "\n...[truncated by {}]",
        rightkit_agent_config::app_name()
    ));
    truncated
}

#[cfg(test)]
mod tests {
    use super::truncate_telegram_text;

    /// 3000 emoji are 6000 UTF-16 units but only 3000 chars: the old char
    /// count let this through and Telegram refused the message with HTTP 400.
    #[test]
    fn long_emoji_text_is_cut_within_telegram_utf16_limit() {
        let text = "\u{1F600}".repeat(3000);
        let out = truncate_telegram_text(&text);
        assert!(out.contains("...[truncated by"));
        assert!(out.encode_utf16().count() <= 4096);
    }

    #[test]
    fn text_within_the_limit_is_returned_unchanged() {
        let text = "\u{1F600}".repeat(2048);
        assert_eq!(truncate_telegram_text(&text), text);
    }
}
