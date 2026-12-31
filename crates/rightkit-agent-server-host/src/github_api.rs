//! GitHub API access for a signed-in host: the API base, the token, one client and the
//! repository listing. The routes that use it are in `rightkit-agent-server-projects` and
//! `rightkit-agent-server-session-routes`.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Json, Response},
};
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const API_BASE_ENV_SUFFIX: &str = "GITHUB_API_BASE_URL";
pub const API_TIMEOUT: Duration = Duration::from_secs(20);
pub const PAGE_SIZE: usize = 100;
pub const MAX_PAGES: usize = 10;

// ─── API base (read once, from the start-up environment only) ────────────────

/// `(base without trailing slash, whether the environment override is active)`.
pub static API_BASE: OnceLock<(String, bool)> = OnceLock::new();

/// The environment variable that overrides the API base: `{ENV_PREFIX}_GITHUB_API_BASE_URL`.
pub fn api_base_env() -> String {
    rightkit_agent_config::env_name(API_BASE_ENV_SUFFIX)
}

/// An override is accepted only as an `https://` URL or an `http://127.0.0.1` /
/// `http://localhost` URL, with no credentials, query or fragment.
pub fn validated_override(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let parsed = url::Url::parse(trimmed).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let allowed = match parsed.scheme() {
        "https" => parsed.host_str().is_some(),
        "http" => matches!(parsed.host_str(), Some("127.0.0.1") | Some("localhost")),
        _ => false,
    };
    allowed.then(|| trimmed.trim_end_matches('/').to_owned())
}

pub fn api_base_state() -> &'static (String, bool) {
    API_BASE.get_or_init(|| {
        match std::env::var(api_base_env())
            .ok()
            .as_deref()
            .and_then(validated_override)
        {
            Some(base) => (base, true),
            None => (DEFAULT_API_BASE.to_owned(), false),
        }
    })
}

/// The GitHub REST API base in force for this daemon process.
pub fn github_api_base() -> &'static str {
    api_base_state().0.as_str()
}

/// `true` when `{ENV_PREFIX}_GITHUB_API_BASE_URL` (GHES or a local fake) is active.
pub fn github_api_base_overridden() -> bool {
    api_base_state().1
}

// ─── Shared helpers (also used by `api_cloud_workspaces`) ────────────────────

pub fn json_error(status: StatusCode, code: &str, message: Option<&str>) -> Response {
    let body = match message {
        Some(message) => json!({"error": code, "message": message}),
        None => json!({"error": code}),
    };
    (status, Json(body)).into_response()
}

pub fn not_connected_response() -> Response {
    json_error(
        StatusCode::CONFLICT,
        "github_not_connected",
        Some("Connect GitHub first: POST /forges/github/connect"),
    )
}

/// The stored token, resolved off the async threads. Blank counts as none.
pub async fn resolve_token() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(crate::github_signin::resolve_access_token)
        .await
        .map_err(|error| error.to_string())?
        .map(|token| token.filter(|token| !token.trim().is_empty()))
}

/// The stored token, or the 409 `github_not_connected` response.
pub async fn require_token() -> Result<String, Box<Response>> {
    match resolve_token().await {
        Ok(Some(token)) => Ok(token),
        _ => Err(Box::new(not_connected_response())),
    }
}

/// Replaces every occurrence of `token` in `text` with `***`.
pub fn scrub_token(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_owned()
    } else {
        text.replace(token, "***")
    }
}

pub fn github_client() -> Result<rightkit_http::AsyncClient, String> {
    rightkit_agent_daemon::http_client::endpoint_client(github_api_base(), API_TIMEOUT)
}

pub enum GithubError {
    /// GitHub answered 401: the stored token is no longer valid.
    Unauthorized,
    /// GitHub answered another non-2xx status.
    Status(u16, String),
    /// Transport, policy, timeout or body failure.
    Transport(String),
}

impl GithubError {
    pub fn into_response(self) -> Response {
        match self {
            GithubError::Unauthorized => json_error(
                StatusCode::CONFLICT,
                "github_reconnect_required",
                Some("GitHub rejected the stored sign-in: POST /forges/github/connect"),
            ),
            GithubError::Status(404, _) => {
                json_error(StatusCode::NOT_FOUND, "github_not_found", None)
            }
            GithubError::Status(status, message) => json_error(
                StatusCode::BAD_GATEWAY,
                "github_error",
                Some(&format!("GitHub answered {status}: {message}")),
            ),
            GithubError::Transport(message) => json_error(
                StatusCode::BAD_GATEWAY,
                "github_unreachable",
                Some(&message),
            ),
        }
    }
}

/// One authenticated GitHub GET. `url` must be built from [`github_api_base`].
pub async fn github_get_json(
    client: &rightkit_http::AsyncClient,
    url: &str,
    token: &str,
) -> Result<Value, GithubError> {
    let request = rightkit_http::Request::get(url)
        .bearer(token)
        .header("User-Agent", format!("{}/1.0", crate::host_identity::app()))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    let response = rightkit_agent_daemon::http_client::send_any(client, &request)
        .await
        .map_err(|error| GithubError::Transport(scrub_token(&error, token)))?;
    if response.status == 401 {
        return Err(GithubError::Unauthorized);
    }
    if !rightkit_agent_daemon::http_client::is_success(response.status) {
        let message = serde_json::from_str::<Value>(&response.text())
            .ok()
            .and_then(|body| {
                body.get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let message: String = scrub_token(&message, token).chars().take(200).collect();
        return Err(GithubError::Status(response.status, message));
    }
    response
        .json::<Value>()
        .map_err(|error| GithubError::Transport(scrub_token(&error.to_string(), token)))
}

/// Pages `{base}{path}?per_page=100&page=N` (cap [`MAX_PAGES`]) and collects the array under `key`.
pub async fn paged(
    client: &rightkit_http::AsyncClient,
    token: &str,
    path: &str,
    key: &str,
) -> Result<Vec<Value>, GithubError> {
    let base = github_api_base();
    let mut out = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = format!("{base}{path}?per_page={PAGE_SIZE}&page={page}");
        let body = github_get_json(client, &url, token).await?;
        let items = body
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let count = items.len();
        out.extend(items);
        if count < PAGE_SIZE {
            break;
        }
    }
    Ok(out)
}

/// One repository both the App installation and the user can reach.
#[derive(Clone)]
pub struct ForgeRepository {
    pub provider_id: u64,
    pub full_name: String,
    pub private: bool,
    pub default_branch: String,
    pub installation_id: u64,
}

impl ForgeRepository {
    pub fn to_json(&self) -> Value {
        json!({
            "providerId": self.provider_id,
            "fullName": self.full_name,
            "private": self.private,
            "defaultBranch": self.default_branch,
            "installationId": self.installation_id,
        })
    }
}

pub async fn list_installation_repositories(
    client: &rightkit_http::AsyncClient,
    token: &str,
    installation_id: u64,
) -> Result<Vec<ForgeRepository>, GithubError> {
    let path = format!("/user/installations/{installation_id}/repositories");
    let rows = paged(client, token, &path, "repositories").await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            Some(ForgeRepository {
                provider_id: row.get("id")?.as_u64()?,
                full_name: row.get("full_name")?.as_str()?.to_owned(),
                private: row.get("private").and_then(Value::as_bool).unwrap_or(false),
                default_branch: row
                    .get("default_branch")
                    .and_then(Value::as_str)
                    .unwrap_or("main")
                    .to_owned(),
                installation_id,
            })
        })
        .collect())
}

pub struct Installation {
    pub id: u64,
    pub account: String,
    pub repository_selection: String,
}

pub async fn list_installations(
    client: &rightkit_http::AsyncClient,
    token: &str,
) -> Result<Vec<Installation>, GithubError> {
    let rows = paged(client, token, "/user/installations", "installations").await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            Some(Installation {
                id: row.get("id")?.as_u64()?,
                account: row
                    .get("account")
                    .and_then(|account| account.get("login"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                repository_selection: match row.get("repository_selection").and_then(Value::as_str)
                {
                    Some("all") => "all".to_owned(),
                    _ => "selected".to_owned(),
                },
            })
        })
        .collect())
}
