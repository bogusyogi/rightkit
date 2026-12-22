// BYOK text translation via Google Cloud Translation v2 and DeepL Free/Pro.
// Both providers use API-key auth — this module sends through rightkit-http's
// shared outbound client and intentionally does NOT touch the `crate::google::Google`
// OAuth client. Pro-tier feature (backlog #12).  Keys are stored per-provider in the OS
// credential store.

use crate::google::http_client;
use rightkit_http::{form_encode, Request};
use serde::Deserialize;
use std::fmt::Display;

// ---------------------------------------------------------------------------
// Public surface
// ---------------------------------------------------------------------------

/// Returned by `translate()` for both providers.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TranslateResult {
    pub translated_text: String,
    /// BCP-47 language code detected by the provider (e.g. "en", "fr").
    pub detected_source: String,
}

/// Translate `text` into `target_lang` using `provider` ("google" | "deepl").
///
/// * `api_key` — BYOK; **never** included in any error message or log line.
/// * `target_lang` — BCP-47 for Google ("fr"), uppercase ISO 639-1 for DeepL
///   ("FR"). The function uppercases automatically for DeepL.
/// * Returns `Err(String)` with a human-readable message that contains at most
///   an HTTP status code — never the key.
pub async fn translate(
    provider: &str,
    api_key: &str,
    text: &str,
    target_lang: &str,
) -> Result<TranslateResult, String> {
    crate::outside::refuse("translation")?;
    match provider {
        "google" => translate_google(api_key, text, target_lang).await,
        "deepl" => translate_deepl(api_key, text, target_lang).await,
        other => Err(format!("unknown translate provider: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Google Cloud Translation v2
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct GoogleTranslation {
    #[serde(rename = "translatedText")]
    translated_text: String,
    #[serde(rename = "detectedSourceLanguage", default)]
    detected_source_language: String,
}

#[derive(Deserialize)]
struct GoogleData {
    translations: Vec<GoogleTranslation>,
}

#[derive(Deserialize)]
struct GoogleResp {
    data: GoogleData,
}

async fn translate_google(
    api_key: &str,
    text: &str,
    target_lang: &str,
) -> Result<TranslateResult, String> {
    // The key rides in the query string, and is registered as a redacted value so it
    // is scrubbed from any rightkit-http error or retry event.
    let base_url = "https://translation.googleapis.com/language/translate/v2";
    let url = format!("{base_url}?{}", form_encode(&[("key", api_key)]));

    let body = serde_json::json!({
        "q": [text],
        "target": target_lang,
        "format": "text"
    });

    let req = Request::post(url)
        .redact_value(api_key)
        .json(&body)
        .map_err(|e| safe_request_error("google translate", e))?;
    let resp = http_client()
        .map_err(|e| safe_request_error("google translate", e))?
        .send_any(&req)
        .await
        .map_err(|e| safe_request_error("google translate", e))?;

    if !(200..300).contains(&resp.status) {
        return Err(format!("google translate HTTP {}", resp.status));
    }

    let parsed: GoogleResp = resp
        .json()
        .map_err(|e| safe_parse_error("google translate", e))?;

    let t = parsed
        .data
        .translations
        .into_iter()
        .next()
        .ok_or_else(|| "google translate: empty translations array".to_string())?;

    Ok(TranslateResult {
        translated_text: t.translated_text,
        detected_source: t.detected_source_language,
    })
}

// ---------------------------------------------------------------------------
// DeepL  (Free endpoint: api-free.deepl.com; Pro endpoint: api.deepl.com)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct DeepLTranslation {
    text: String,
    detected_source_language: String,
}

#[derive(Deserialize)]
struct DeepLResp {
    translations: Vec<DeepLTranslation>,
}

/// DeepL Free keys end in `:fx` and only work on the Free host; Pro keys only
/// on the Pro host.
fn deepl_url(api_key: &str) -> &'static str {
    if api_key.ends_with(":fx") {
        "https://api-free.deepl.com/v2/translate"
    } else {
        "https://api.deepl.com/v2/translate"
    }
}

async fn translate_deepl(
    api_key: &str,
    text: &str,
    target_lang: &str,
) -> Result<TranslateResult, String> {
    let url = deepl_url(api_key);

    let target = target_lang.to_uppercase();
    let req = Request::post(url)
        .secret_header("Authorization", format!("DeepL-Auth-Key {api_key}"))
        .form(&[("text", text), ("target_lang", target.as_str())]);
    let resp = http_client()
        .map_err(|e| safe_request_error("deepl translate", e))?
        .send_any(&req)
        .await
        .map_err(|e| safe_request_error("deepl translate", e))?;

    if !(200..300).contains(&resp.status) {
        return Err(format!("deepl translate HTTP {}", resp.status));
    }

    let parsed: DeepLResp = resp
        .json()
        .map_err(|e| safe_parse_error("deepl translate", e))?;

    let t = parsed
        .translations
        .into_iter()
        .next()
        .ok_or_else(|| "deepl translate: empty translations array".to_string())?;

    Ok(TranslateResult {
        translated_text: t.text,
        detected_source: t.detected_source_language,
    })
}

fn safe_request_error(provider: &str, _err: impl Display) -> String {
    format!("{provider} request failed")
}

fn safe_parse_error(provider: &str, _err: impl Display) -> String {
    format!("{provider} parse error")
}
