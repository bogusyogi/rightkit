//! Requests from the webview to the app's own API host (release status and license client), made
//! through rightkit-http so the webview never needs CORS access to it.

use std::io::Read;
use std::time::Duration;

const MAX_BYTES: u64 = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
}

/// Request from the webview. `body` is already-serialized JSON text, required for POST
/// and refused for GET.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrandRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub body: Option<String>,
}

/// Status and body handed back to the webview. The body is returned for every status so
/// the license client can read `{ok:false, status}` from 4xx responses.
#[derive(Debug, serde::Serialize)]
pub struct BrandResponse {
    pub status: u16,
    pub body: String,
}

/// Only the API host's `/v1/` API may be requested. The webview supplies the URL, so the
/// command must not become a general proxy.
pub(crate) fn validate_url(url: &str) -> Result<(), String> {
    let prefix = format!("https://{}/v1/", crate::shell_config::config().api_host);
    let rest = url.strip_prefix(&prefix).ok_or_else(|| {
        format!(
            "request URL is outside the {} API",
            rightkit_ingest_protocol::host::host().product
        )
    })?;
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(
            "request URL contains whitespace, control characters or a backslash".to_string(),
        );
    }
    let path = rest.split(['?', '#']).next().unwrap_or("");
    if path.is_empty() || path.split('/').any(|segment| segment == "..") || url.contains('#') {
        return Err("request URL has an invalid path".to_string());
    }
    Ok(())
}

pub(crate) fn parse_method(method: &str) -> Result<Method, String> {
    match method {
        "GET" => Ok(Method::Get),
        "POST" => Ok(Method::Post),
        _ => Err("only GET and POST are allowed".to_string()),
    }
}

/// POST needs a JSON body; GET has none. Returns the body to send.
pub(crate) fn validate_body(
    method: Method,
    body: Option<String>,
) -> Result<Option<String>, String> {
    match (method, body) {
        (Method::Get, None) => Ok(None),
        (Method::Get, Some(_)) => Err("GET requests take no body".to_string()),
        (Method::Post, None) => Err("POST requests need a JSON body".to_string()),
        (Method::Post, Some(text)) => {
            if text.len() as u64 > MAX_BYTES {
                return Err("request body is too large".to_string());
            }
            serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|error| format!("request body is not JSON: {error}"))?;
            Ok(Some(text))
        }
    }
}

/// Response bytes must be UTF-8 and within the cap.
pub(crate) fn decode_response_body(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("response body is too large".to_string());
    }
    String::from_utf8(bytes).map_err(|_| "response body is not UTF-8".to_string())
}

/// Host and scheme pinning is rightkit-http's first-party policy: only the app's API host,
/// only HTTPS, on every redirect hop, and its resolved addresses must be public. The
/// `/v1/` path scope stays in `validate_url` because the policy pins hosts, not paths.
fn client_config() -> rightkit_http::ClientConfig {
    let mut config = rightkit_http::ClientConfig::first_party(vec![crate::shell_config::config()
        .api_host
        .to_string()]);
    config.user_agent = crate::shell_config::config().api_user_agent.to_string();
    config.connect_timeout = Some(REQUEST_TIMEOUT);
    config.request_timeout = REQUEST_TIMEOUT;
    config.response_timeout = Some(REQUEST_TIMEOUT);
    config.recv_body_timeout = Some(REQUEST_TIMEOUT);
    config.max_redirects = 0;
    config.max_redirects_will_error = true;
    config.proxy = rightkit_http::ProxyMode::Environment;
    config
}

fn client() -> rightkit_http::Client {
    rightkit_http::Client::new(client_config())
}

fn send_blocking(request: BrandRequest) -> Result<BrandResponse, String> {
    validate_url(&request.url)?;
    let method = parse_method(&request.method)?;
    let body = validate_body(method, request.body)?;
    let built = match (method, body) {
        (Method::Get, _) => rightkit_http::Request::get(request.url.as_str())
            .header("Accept", "application/json")
            .timeout(REQUEST_TIMEOUT),
        (Method::Post, Some(text)) => rightkit_http::Request::post(request.url.as_str())
            .header("Accept", "application/json")
            .header("content-type", "application/json")
            .body(text)
            .timeout(REQUEST_TIMEOUT),
        (Method::Post, None) => return Err("POST requests need a JSON body".to_string()),
    };
    let response = client()
        .stream_any(&built)
        .map_err(|error| format!("request failed: {error}"))?;
    let status = response.status;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read response body: {error}"))?;
    Ok(BrandResponse {
        status,
        body: decode_response_body(bytes)?,
    })
}

#[tauri::command]
pub async fn brand_request(request: BrandRequest) -> Result<BrandResponse, String> {
    tauri::async_runtime::spawn_blocking(move || send_blocking(request))
        .await
        .map_err(|error| format!("request task failed: {error}"))?
}
