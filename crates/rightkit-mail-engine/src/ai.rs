// OpenAI-compatible BYOK chat client for compose / reader AI actions.
// Uses a user-supplied bearer API key — does NOT go through Google OAuth.
// The HTTP call goes through the shared `rightkit-llm` provider.
// The key is NEVER logged, surfaced in errors, or returned to the frontend.
// The key's slot, save-time validation and read state are `rightkit-ai-keys`.

use rightkit_ai_keys::{validate_key, KeyVault, Provider as KeySlot};
use rightkit_credentials::Store;
use rightkit_llm::openai::OpenAiCompatProvider;
use rightkit_llm::{
    Client, ClientConfig, HttpError, LlmError, Message, Provider, ProxyMode, RetryPolicy,
    StaticCredentials,
};
use serde::Deserialize;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

// ---------------------------------------------------------------------------
// The user's key (rightkit-ai-keys)
// ---------------------------------------------------------------------------

/// The one key slot. Its `id` is the store account that existing installs already hold
/// (`credential_store::account` of the logical name), so a saved key is still found.
fn key_slot() -> Result<&'static [KeySlot; 1], String> {
    static SLOT: OnceLock<[KeySlot; 1]> = OnceLock::new();
    let account = crate::credential_store::account(crate::host::host().credentials.ai_key)?;
    Ok(SLOT.get_or_init(|| {
        [KeySlot {
            id: account,
            display_name: "AI",
            // Required by the table; unused, as no live key check is run.
            models_url: "https://api.openai.com/v1/models",
            aliases: &[],
        }]
    }))
}

fn key_vault() -> Result<KeyVault<impl Fn() -> Result<Store, String>>, String> {
    let open = || crate::credential_store::store().cloned();
    Ok(KeyVault::new(open, key_slot()?))
}

/// The saved key. A slot that cannot be read is an error, never "no key".
pub(crate) fn read_key() -> Result<String, String> {
    match key_vault()?.read_all(false).pop() {
        Some(Ok(key)) if !key.is_empty() => Ok(key),
        Some(Err(error)) => Err(error),
        _ => Err("no AI key configured — add one in Settings".to_string()),
    }
}

/// Validate and store the key; an empty value removes it. Errors never carry the value.
pub(crate) fn write_key(value: &str) -> Result<(), String> {
    crate::outside::refuse("credential write")?;
    let vault = key_vault()?;
    let [slot] = key_slot()?;
    if value.is_empty() {
        return vault.clear(slot.id);
    }
    vault.save(slot.id, validate_key(slot.display_name, value)?)
}

// ---------------------------------------------------------------------------
// Core chat function (rightkit-llm OpenAI-compatible provider)
// ---------------------------------------------------------------------------

/// Credential id the provider asks its `CredentialSource` for.
const PROVIDER_ID: &str = "ai";
/// Sampling temperature the app has always sent.
const TEMPERATURE: f32 = 0.3;
/// Total per-call budget. The previous reqwest client had no timeout at all.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// reqwest's default redirect limit, kept so redirecting gateways still work.
const MAX_REDIRECTS: u32 = 10;

/// The chat request: system + user turn, temperature 0.3, no `max_tokens`
/// field, no retries, one total timeout. Body fields match the previous
/// hand-built request (`model`, `messages`, `temperature`).
pub(crate) fn build_request(
    model: &str,
    system: &str,
    user: &str,
    timeout: Duration,
) -> rightkit_llm::ChatRequest {
    let mut req = rightkit_llm::ChatRequest::new(model, vec![Message::user(user)])
        .without_max_tokens()
        .without_retries()
        .with_timeout(timeout)
        // rightkit-llm 0.2.0 writes the f32 as its shortest decimal, so the wire reads `0.3`.
        .with_temperature(TEMPERATURE);
    // The system message is always sent, even when empty (as before).
    req.system = Some(system.to_string());
    req
}

/// Transport settings for a given proxy mode: no retries (one attempt, as before),
/// reqwest's redirect limit. Timeouts come from the per-call budget.
pub(crate) fn client_config_for(proxy: ProxyMode) -> ClientConfig {
    ClientConfig {
        proxy,
        retry: RetryPolicy::none(),
        max_redirects: MAX_REDIRECTS,
        ..ClientConfig::default()
    }
}

/// Build the AI client: the OS proxy, else the environment proxy rather than losing AI
/// calls (the pairing `google::build_with_proxy_fallback` owns for every client).
pub(crate) fn new_client() -> Result<Client, HttpError> {
    crate::google::build_with_proxy_fallback(|proxy| Client::try_new(client_config_for(proxy)))
}

/// Map a crate error to the strings the UI has always shown. No key is ever
/// included: the crate redacts credentials and this uses status codes only.
pub(crate) fn map_error(err: LlmError) -> String {
    match err {
        LlmError::Status { status, .. }
        | LlmError::Auth { status, .. }
        | LlmError::Http(HttpError::Status { status, .. }) => {
            format!("AI API returned {status}")
        }
        LlmError::Malformed(m) if m == "missing choices field" || m == "empty choices array" => {
            "AI API returned no choices".to_string()
        }
        // A refusal or content-filter stop. The provider's message may echo user content,
        // so it is not included.
        LlmError::Refused { .. } => "AI API refused or filtered the request".to_string(),
        LlmError::Malformed(m) | LlmError::Http(HttpError::Json(m)) => {
            format!("parse error: {m}")
        }
        other => format!("request error: {other}"),
    }
}

/// Blocking core, with the client and timeout injected so tests can point it
/// at a loopback server.
pub(crate) fn chat_blocking(
    client: Client,
    timeout: Duration,
    base_url: &str,
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
) -> Result<String, String> {
    let creds = StaticCredentials::default().with(PROVIDER_ID, api_key);
    let provider = OpenAiCompatProvider::new(PROVIDER_ID, base_url, client, Arc::new(creds));
    let resp = provider
        .complete(&build_request(model, system, user, timeout))
        .map_err(map_error)?;
    Ok(resp.text())
}

/// POST a single-turn chat completion to any OpenAI-compatible endpoint.
///
/// `base_url` is e.g. `https://api.openai.com/v1`. The key is transmitted once
/// as a bearer token and never included in errors. The provider call is
/// blocking, so it runs on the blocking pool.
pub async fn chat(
    base_url: &str,
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
) -> Result<String, String> {
    crate::outside::refuse("AI request")?;
    let (base_url, api_key, model, system, user) = (
        base_url.to_string(),
        api_key.to_string(),
        model.to_string(),
        system.to_string(),
        user.to_string(),
    );
    tokio::task::spawn_blocking(move || {
        let client = new_client().map_err(|e| format!("request error: {e}"))?;
        chat_blocking(
            client,
            CALL_TIMEOUT,
            &base_url,
            &api_key,
            &model,
            &system,
            &user,
        )
    })
    .await
    .map_err(|e| format!("request error: {e}"))?
}

// ---------------------------------------------------------------------------
// Action enum
// ---------------------------------------------------------------------------

/// Compose / reader AI actions exposed to the frontend via window commands.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiAction {
    Proofread,
    Shorter,
    Warmer,
    MoreDirect,
    SummarizeThread,
    DraftReply,
}

impl AiAction {
    /// The system message sent verbatim to the model for this action. It is how the model behaves,
    /// not wording a person reads; a mail app hands this to `host::AiConfig::prompt`.
    pub fn default_prompt(self) -> &'static str {
        match self {
            AiAction::Proofread => {
                "Fix spelling, grammar, and punctuation only. \
                 Return only the corrected text, no commentary."
            }
            AiAction::Shorter => {
                "Shorten this email while preserving its meaning and tone. \
                 Return only the revised text."
            }
            AiAction::Warmer => {
                "Rewrite this email in a warmer, friendlier tone. \
                 Return only the revised text."
            }
            AiAction::MoreDirect => {
                "Rewrite this email to be more direct and concise. \
                 Return only the revised text."
            }
            AiAction::SummarizeThread => {
                "Summarize the key points and any open action items from this \
                 email thread in 3-5 bullet points."
            }
            AiAction::DraftReply => {
                "Draft a concise, professional reply to this email thread. \
                 Return only the reply text, ready to send."
            }
        }
    }
}

#[cfg(test)]
mod tests;
