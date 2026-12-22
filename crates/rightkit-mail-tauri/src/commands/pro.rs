// Power-user ("pro") command surface: BYOK AI actions, translation, and the local
// anti-phishing trust check. These are
// gated off by default in the UI (T26) and isolated here so the core mail
// command surface stays free of the AI code paths. Extracted from the
// commands monolith (M6, slice 1).

use super::run_blocking;
use tauri::State;

// The base-URL rule (`validate_provider_url`) and the AI settings moved to `engine_api/ai.rs`
// with engine-split Move 8: the settings live in the core's database and the key is read where
// the request is made.

/// Credential name of a supported translate provider's key.
fn translate_key_name(provider: &str) -> Result<String, String> {
    match provider {
        "google" | "deepl" => Ok(format!(
            "{}{provider}",
            rightkit_mail_engine::host::host()
                .credentials
                .translate_prefix
        )),
        other => Err(format!("unknown translate provider: {other}")),
    }
}

/// Translate text via a BYOK provider. The key is read from the OS credential
/// store and never crosses IPC.
#[tauri::command]
pub async fn translate_text(
    provider: String,
    text: String,
    target: String,
) -> Result<rightkit_mail_engine::translation::TranslateResult, String> {
    let name = translate_key_name(&provider)?;
    let key = run_blocking("translate_text", move || {
        rightkit_mail_engine::credentials::read_named(&name)
    })
    .await?
    .ok_or_else(|| format!("no API key stored for translate provider: {provider}"))?;
    rightkit_mail_engine::translation::translate(&provider, &key, &text, &target).await
}

/// Store a BYOK translation key in the OS credential store.
#[tauri::command]
pub async fn set_translate_key(provider: String, key: String) -> Result<(), String> {
    let name = translate_key_name(&provider)?;
    run_blocking("set_translate_key", move || {
        rightkit_mail_engine::credentials::write_named(&name, &key)
    })
    .await?
}

/// Run a BYOK AI action ("proofread"|"shorter"|"warmer"|"more_direct"|
/// "summarize_thread"|"draft_reply") over text. The engine (`ai.run`) reads base_url/model from
/// settings and the key from the credential store, so the key never crosses IPC.
#[tauri::command]
pub async fn ai_run(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    action: String,
    text: String,
) -> Result<String, String> {
    let out = rightkit_mail_engine::engine::forward(
        &engine,
        "ai.run",
        serde_json::json!({ "action": action, "text": text }),
    )
    .await?;
    out.as_str()
        .map(str::to_string)
        .ok_or_else(|| "ai_run: not text".to_string())
}

/// Store the BYOK AI key in the OS credential store. The engine (`ai.set_key`) writes it, so the
/// process that reads it for `ai.run` is the one that stored it.
#[tauri::command]
pub async fn set_ai_key(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    key: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(&engine, "ai.set_key", serde_json::json!({ "key": key }))
        .await
        .map(|_| ())
}

/// Set the AI base URL + model (settings). The engine (`ai.set_config`) rejects SSRF-risky URLs
/// before persisting.
#[tauri::command]
pub async fn set_ai_config(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    base_url: String,
    model: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "ai.set_config",
        serde_json::json!({ "base_url": base_url, "model": model }),
    )
    .await
    .map(|_| ())
}

/// Local anti-phishing assessment of a message (pure heuristics, no network).
/// The webview passes the fields it already holds. ReadOnly.
#[tauri::command]
pub async fn trust_check(
    from_addr: String,
    from_name: String,
    reply_to: Option<String>,
    body_html: String,
) -> rightkit_mail::trust::TrustReport {
    // CPU-heavy HTML scan: keep it off the command thread. A join failure
    // (the heuristic panicked) degrades to "no adverse findings".
    run_blocking("trust_check", move || {
        rightkit_mail::trust::assess(&from_addr, &from_name, reply_to.as_deref(), &body_html)
    })
    .await
    .unwrap_or_else(|_| rightkit_mail::trust::TrustReport {
        level: "info".into(),
        findings: Vec::new(),
    })
}
