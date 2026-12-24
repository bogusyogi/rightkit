use std::collections::HashMap;
#[cfg(feature = "agent_mcp-os-keyring")]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(feature = "agent_mcp-os-keyring")]
use rightkit_oauth::browser::{BrowserOpener, SystemBrowser};
use serde::{Deserialize, Serialize};

#[cfg(feature = "agent_mcp-os-keyring")]
use crate::agent_mcp::error::McpError;
#[cfg(feature = "agent_mcp-os-keyring")]
use crate::agent_mcp::types::McpOAuthConfig;

const REFRESH_SKEW_SECONDS: u64 = 60;
#[cfg(feature = "agent_mcp-os-keyring")]
const OAUTH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "agent_mcp-os-keyring")]
const OAUTH_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(feature = "agent_mcp-os-keyring")]
const OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[cfg(feature = "agent_mcp-os-keyring")]
fn oauth_transport_error(error: rightkit_oauth::OAuthError) -> McpError {
    McpError::Transport(error.to_string())
}

/// RightKit OAuth client for one MCP server's endpoints. The RFC 8707
/// `resource` and the joined `scope` ride on the code exchange and refresh
/// bodies; the authorization request carries `resource` and the scopes.
/// RightKit's client is blocking: run its calls on `spawn_blocking`.
#[cfg(feature = "agent_mcp-os-keyring")]
fn rightkit_oauth_client(
    oauth: &McpOAuthConfig,
    with_revocation: bool,
) -> Result<rightkit_oauth::OAuthClient, McpError> {
    let mut config = rightkit_oauth::OAuthConfig::new(
        oauth.client_id.clone(),
        oauth.authorization_url.clone(),
        oauth.token_url.clone(),
    )
    // Single-use loopback listener: ephemeral 127.0.0.1 port, exact path.
    .with_redirect("127.0.0.1", 0, "/callback")
    .with_authorization_param("resource", oauth.resource.clone());
    config.scopes = oauth.scopes.clone();

    let http = rightkit_http::ClientConfig {
        connect_timeout: Some(OAUTH_CONNECT_TIMEOUT),
        request_timeout: OAUTH_REQUEST_TIMEOUT,
        // OAuth endpoints are credential boundaries; never follow a redirect
        // carrying client credentials or refresh tokens.
        max_redirects: 0,
        // Token endpoints on loopback or an RFC 1918 network (a local or
        // corporate MCP gateway) stay reachable; link-local and metadata
        // addresses do not.
        address_policy: rightkit_http::AddressPolicy::public_web().local_first(),
        ..rightkit_http::ClientConfig::default()
    };

    let mut client = rightkit_oauth::OAuthClient::new(config, rightkit_http::Client::new(http))
        .map_err(oauth_transport_error)?
        .with_token_param("resource", oauth.resource.clone())
        .map_err(oauth_transport_error)?;
    if !oauth.scopes.is_empty() {
        client = client
            .with_token_param("scope", oauth.scopes.join(" "))
            .map_err(oauth_transport_error)?;
    }
    if with_revocation {
        if let Some(url) = oauth.revocation_url.as_deref() {
            client = client
                .with_revocation_url(url)
                .map_err(oauth_transport_error)?;
        }
    }
    Ok(client)
}

#[cfg(feature = "agent_mcp-os-keyring")]
fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// the host app's stored token record from a RightKit token set.
#[cfg(feature = "agent_mcp-os-keyring")]
fn mcp_tokens(
    tokens: &rightkit_oauth::TokenSet,
    resource: &str,
    token_url: &str,
) -> McpOAuthTokens {
    McpOAuthTokens {
        access_token: tokens.access_token().to_string(),
        refresh_token: tokens
            .refresh_token
            .as_ref()
            .map(|token| token.expose().to_string()),
        token_type: tokens.token_type.clone(),
        expires_at_unix: tokens
            .expires_in
            .map(|ttl| unix_secs(tokens.obtained_at).saturating_add(ttl.as_secs())),
        scope: tokens.scope.clone(),
        resource: Some(resource.to_string()),
        token_url: Some(token_url.to_string()),
    }
}

/// `scheme://host[:port]` of a URL, lower-cased with the scheme's default port dropped. It is read
/// by the parser the HTTP client uses, so the host judged here is the host that is called.
/// `None` when the text is not an absolute http(s) URL, or when it carries a user name or password.
pub fn url_origin(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none();
    plain.then(|| url.origin().ascii_serialization())
}

fn same_origin(a: &str, b: &str) -> bool {
    matches!((url_origin(a), url_origin(b)), (Some(x), Some(y)) if x == y)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthTokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default = "default_token_type")]
    pub token_type: String,
    #[serde(default)]
    pub expires_at_unix: Option<u64>,
    #[serde(default)]
    pub scope: Option<String>,
    /// The resource (the MCP server URL) the token was issued for (RFC 8707).
    #[serde(default)]
    pub resource: Option<String>,
    /// The token endpoint the token was issued by; the only endpoint it may be refreshed at.
    #[serde(default)]
    pub token_url: Option<String>,
}

fn default_token_type() -> String {
    "Bearer".to_string()
}

impl McpOAuthTokens {
    /// Contract R2: a stored token may be sent only to the origin it was issued for. A token
    /// with no recorded resource is never attached.
    pub fn issued_for_server(&self, server_url: &str) -> bool {
        self.resource
            .as_deref()
            .is_some_and(|resource| same_origin(resource, server_url))
    }

    /// The access token to send to `server_url`: a bearer token issued for that server's origin.
    pub fn bearer_for_server(self, server_url: &str) -> Option<String> {
        (self.token_type.eq_ignore_ascii_case("bearer") && self.issued_for_server(server_url))
            .then_some(self.access_token)
    }

    /// The address to revoke the token at: the config's, only while that config also names the
    /// resource and token endpoint the token came from and lies on that endpoint's origin.
    pub fn revocation_url<'a>(
        &self,
        oauth: &'a crate::agent_mcp::types::McpOAuthConfig,
    ) -> Option<&'a str> {
        oauth.revocation_url.as_deref().filter(|url| {
            self.may_refresh_with(&oauth.resource, &oauth.token_url)
                && same_origin(url, &oauth.token_url)
        })
    }

    /// Contract R2: a refresh goes only to the token endpoint that issued the token, for the
    /// resource it was issued for, whatever a later config file says.
    pub fn may_refresh_with(&self, resource: &str, token_url: &str) -> bool {
        self.resource
            .as_deref()
            .is_some_and(|issued| same_origin(issued, resource))
            && self
                .token_url
                .as_deref()
                .is_some_and(|issued| same_origin(issued, token_url))
    }

    pub fn should_refresh(&self, now_unix: u64) -> bool {
        self.refresh_token.is_some()
            && self
                .expires_at_unix
                .map(|expires| expires <= now_unix.saturating_add(REFRESH_SKEW_SECONDS))
                .unwrap_or(false)
    }
}

#[derive(Debug, Clone)]
pub struct McpOAuthLoginOptions {
    pub open_browser: bool,
}

#[derive(Debug, Clone)]
pub struct McpOAuthLoginResult {
    pub authorization_url: String,
    pub headless: bool,
    pub tokens: McpOAuthTokens,
}

#[derive(Debug, Clone)]
#[cfg(feature = "agent_mcp-os-keyring")]
pub struct McpOAuthCredentialStore;

#[cfg(feature = "agent_mcp-os-keyring")]
impl McpOAuthCredentialStore {
    pub fn get(server: &str) -> Result<Option<McpOAuthTokens>, McpError> {
        match oauth_store()?.get(&oauth_account(server)) {
            Ok(Some(secret)) => {
                let raw = secret
                    .expose_str()
                    .map_err(|e| McpError::Keyring(e.to_string()))?;
                serde_json::from_str::<McpOAuthTokens>(raw)
                    .map(Some)
                    .map_err(|e| McpError::Serde(e.to_string()))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(McpError::Keyring(e.to_string())),
        }
    }

    pub fn set(server: &str, tokens: &McpOAuthTokens) -> Result<(), McpError> {
        let raw = serde_json::to_string(tokens).map_err(|e| McpError::Serde(e.to_string()))?;
        // Saved from an explicit user login, so macOS may show its prompt.
        oauth_store()?
            .interactive()
            .set_str(&oauth_account(server), &raw)
            .map_err(|e| McpError::Keyring(e.to_string()))
    }

    pub fn delete(server: &str) -> Result<(), McpError> {
        oauth_store()?
            .delete(&oauth_account(server))
            .map(|_| ())
            .map_err(|e| McpError::Keyring(e.to_string()))
    }
}

#[cfg(feature = "agent_mcp-os-keyring")]
fn oauth_account(server: &str) -> String {
    format!("mcp:{server}:oauth")
}

#[cfg(feature = "agent_mcp-os-keyring")]
fn oauth_store() -> Result<rightkit_credentials::Store, McpError> {
    let namespace = rightkit_credentials::Namespace::new(crate::agent_mcp::keyring_service())
        .map_err(|e| McpError::Keyring(e.to_string()))?;
    let disabled = std::env::var_os(rightkit_agent_config::env_name("DISABLE_OS_KEYCHAIN"))
        .is_some_and(|v| v == "1");
    let config = rightkit_credentials::Config::new(namespace)
        .guard_when(disabled, rightkit_credentials::GuardMode::Deny)
        .timeout(Duration::from_secs(5));
    Ok(rightkit_credentials::Store::open(config))
}

#[cfg(feature = "agent_mcp-os-keyring")]
pub fn load_stored_oauth_tokens(
    server_names: impl IntoIterator<Item = String>,
) -> HashMap<String, McpOAuthTokens> {
    let mut tokens = HashMap::new();
    for server in server_names {
        match McpOAuthCredentialStore::get(&server) {
            Ok(Some(record)) => {
                tokens.insert(server, record);
            }
            Ok(None) => {}
            Err(e) => eprintln!("[mcp] failed to read OAuth tokens for '{server}': {e}"),
        }
    }
    tokens
}

#[cfg(feature = "agent_mcp-os-keyring")]
pub async fn refresh_oauth_tokens(
    oauth: &McpOAuthConfig,
    tokens: &McpOAuthTokens,
) -> Result<McpOAuthTokens, McpError> {
    let Some(refresh_token) = tokens.refresh_token.as_deref() else {
        return Ok(tokens.clone());
    };
    let client = rightkit_oauth_client(oauth, false)?;
    let current = rightkit_oauth::TokenSet {
        access_token: rightkit_http::Secret::new(tokens.access_token.clone()),
        token_type: tokens.token_type.clone(),
        expires_in: None,
        refresh_token: Some(rightkit_http::Secret::new(refresh_token.to_string())),
        scope: tokens.scope.clone(),
        id_token: None,
        obtained_at: SystemTime::now(),
    };
    // A response without a refresh token keeps the one sent.
    let fresh = tokio::task::spawn_blocking(move || client.refresh(&current))
        .await
        .map_err(|e| McpError::Transport(e.to_string()))?
        .map_err(oauth_transport_error)?;
    Ok(mcp_tokens(&fresh, &oauth.resource, &oauth.token_url))
}

#[cfg(feature = "agent_mcp-os-keyring")]
pub async fn login_oauth(
    oauth: &McpOAuthConfig,
    server: &str,
    options: McpOAuthLoginOptions,
) -> Result<MpOAuthLoginResultAlias, McpError> {
    let client = rightkit_oauth_client(oauth, false)?;
    // PKCE, state and the loopback listener are RightKit's: a wrong-state or
    // probe request cannot end the flow.
    let flow = client.begin_loopback().map_err(oauth_transport_error)?;
    let authorization_url = flow.request.authorization_url.clone();

    if options.open_browser {
        SystemBrowser
            .open(&authorization_url)
            .map_err(oauth_transport_error)?;
    } else {
        println!("{authorization_url}");
    }

    let token_set =
        tokio::task::spawn_blocking(move || client.finish_loopback(flow, OAUTH_CALLBACK_TIMEOUT))
            .await
            .map_err(|e| McpError::Transport(e.to_string()))?
            .map_err(oauth_transport_error)?;
    let tokens = mcp_tokens(&token_set, &oauth.resource, &oauth.token_url);
    McpOAuthCredentialStore::set(server, &tokens)?;
    Ok(McpOAuthLoginResult {
        authorization_url,
        headless: !options.open_browser,
        tokens,
    })
}

#[cfg(feature = "agent_mcp-os-keyring")]
type MpOAuthLoginResultAlias = McpOAuthLoginResult;

#[cfg(feature = "agent_mcp-os-keyring")]
/// Whether the issuer was asked to revoke the token. `false` when
/// [`McpOAuthTokens::revocation_url`] has no address to send it to.
pub async fn revoke_oauth_tokens(
    oauth: &McpOAuthConfig,
    tokens: &McpOAuthTokens,
) -> Result<bool, McpError> {
    if tokens.revocation_url(oauth).is_none() {
        return Ok(false);
    }
    let token = tokens
        .refresh_token
        .as_deref()
        .unwrap_or(tokens.access_token.as_str());
    let token = rightkit_http::Secret::new(token.to_string());
    let client = rightkit_oauth_client(oauth, true)?;
    tokio::task::spawn_blocking(move || client.revoke(&token, None))
        .await
        .map_err(|e| McpError::Transport(e.to_string()))?
        .map_err(oauth_transport_error)?;
    Ok(true)
}

pub fn detect_headless_from_env(env: &HashMap<String, String>) -> bool {
    env.get("SSH_TTY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
        || (cfg!(not(windows))
            && env
                .get("DISPLAY")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_tokens_with_refresh_token_should_refresh() {
        let tokens = McpOAuthTokens {
            access_token: "old".to_string(),
            refresh_token: Some("refresh".to_string()),
            token_type: "Bearer".to_string(),
            expires_at_unix: Some(100),
            scope: None,
            resource: None,
            token_url: None,
        };

        assert!(tokens.should_refresh(41));
        assert!(!tokens.should_refresh(1));
    }

    fn issued(resource: &str, token_url: &str) -> McpOAuthTokens {
        McpOAuthTokens {
            access_token: "stored".to_string(),
            refresh_token: Some("refresh".to_string()),
            token_type: "Bearer".to_string(),
            expires_at_unix: None,
            scope: None,
            resource: Some(resource.to_string()),
            token_url: Some(token_url.to_string()),
        }
    }

    #[test]
    fn a_token_stays_with_the_host_the_client_would_call() {
        let tokens = issued(
            "https://mcp.good.example/mcp",
            "https://auth.good.example/token",
        );
        for same in [
            "https://mcp.good.example/other",
            "HTTPS://MCP.good.example:443",
        ] {
            assert!(tokens.issued_for_server(same), "{same}");
        }
        for other in [
            "https://evil.example\\@mcp.good.example/mcp",
            "https://evil.example\\.mcp.good.example/mcp",
            "https://evil.example/@mcp.good.example/mcp",
            "https://mcp.good.example@evil.example/mcp",
            "https://user:pass@mcp.good.example/mcp",
            "https://mcp.good.example:8443/mcp",
            "http://mcp.good.example/mcp",
            "file://mcp.good.example/mcp",
            "mcp.good.example/mcp",
        ] {
            assert!(!tokens.issued_for_server(other), "{other}");
        }
    }

    #[test]
    fn a_refresh_goes_only_to_the_host_that_issued_the_token() {
        let resource = "https://mcp.good.example/mcp";
        let tokens = issued(resource, "https://auth.good.example/token");
        assert!(tokens.may_refresh_with(resource, "https://auth.good.example/v2/token"));
        for token_url in [
            "https://evil.example\\@auth.good.example/token",
            "https://auth.good.example@evil.example/token",
        ] {
            assert!(!tokens.may_refresh_with(resource, token_url), "{token_url}");
        }
        assert!(!tokens.may_refresh_with(
            "https://evil.example\\@mcp.good.example/mcp",
            "https://auth.good.example/token"
        ));
    }

    #[test]
    fn a_bearer_token_is_given_only_for_its_own_server() {
        let tokens = issued(
            "https://mcp.good.example/mcp",
            "https://auth.good.example/token",
        );
        let ask = |tokens: &McpOAuthTokens, url| tokens.clone().bearer_for_server(url);
        assert_eq!(
            ask(&tokens, "https://mcp.good.example/mcp").as_deref(),
            Some("stored")
        );
        assert_eq!(ask(&tokens, "https://evil.example/mcp"), None);
        let other_kind = McpOAuthTokens {
            token_type: "mac".to_string(),
            ..tokens
        };
        assert_eq!(ask(&other_kind, "https://mcp.good.example/mcp"), None);
    }

    #[test]
    fn a_token_is_revoked_only_at_the_host_that_issued_it() {
        let resource = "https://mcp.good.example/mcp";
        let token_url = "https://auth.good.example/token";
        let tokens = issued(resource, token_url);
        let config = |resource: &str, token_url: &str, revocation_url: &str| {
            serde_json::from_value::<crate::agent_mcp::types::McpOAuthConfig>(serde_json::json!({
                "authorizationUrl": "https://auth.good.example/authorize",
                "tokenUrl": token_url,
                "revocationUrl": revocation_url,
                "clientId": "client",
                "scopes": [],
                "resource": resource,
            }))
            .unwrap()
        };
        let own = "https://auth.good.example/revoke";
        assert_eq!(
            tokens.revocation_url(&config(resource, token_url, own)),
            Some(own)
        );
        for (resource, token_url, revocation_url) in [
            (resource, token_url, "https://evil.example/revoke"),
            (
                resource,
                "https://evil.example/token",
                "https://evil.example/revoke",
            ),
            ("https://evil.example/mcp", token_url, own),
        ] {
            let config = config(resource, token_url, revocation_url);
            assert_eq!(tokens.revocation_url(&config), None, "{config:?}");
        }
    }

    #[test]
    fn headless_detects_ssh_tty_and_missing_unix_display() {
        let env = HashMap::from([("SSH_TTY".to_string(), "/dev/pts/1".to_string())]);
        assert!(detect_headless_from_env(&env));

        if cfg!(windows) {
            assert!(!detect_headless_from_env(&HashMap::new()));
        } else {
            assert!(detect_headless_from_env(&HashMap::new()));
        }
    }

    #[cfg(feature = "agent_mcp-os-keyring")]
    fn oauth() -> McpOAuthConfig {
        McpOAuthConfig {
            authorization_url: "https://auth.example.com/authorize".to_string(),
            token_url: "https://auth.example.com/token".to_string(),
            revocation_url: Some("https://auth.example.com/revoke".to_string()),
            client_id: "rightkit-agent".to_string(),
            scopes: vec!["mcp:tools".to_string()],
            resource: "https://mcp.example.com/mcp".to_string(),
        }
    }

    #[cfg(feature = "agent_mcp-os-keyring")]
    #[test]
    fn authorization_url_includes_pkce_and_resource_indicator() {
        let flow = rightkit_oauth_client(&oauth(), false)
            .unwrap()
            .begin_loopback()
            .unwrap();
        let url = flow.request.authorization_url.clone();

        assert!(url.starts_with("https://auth.example.com/authorize?"));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("code_challenge="));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("resource=https%3A%2F%2Fmcp.example.com%2Fmcp"));
        assert!(url.contains("scope=mcp%3Atools"));
        assert!(flow.request.redirect_uri.starts_with("http://127.0.0.1:"));
        assert!(flow.request.redirect_uri.ends_with("/callback"));
    }

    #[cfg(feature = "agent_mcp-os-keyring")]
    #[test]
    fn stored_tokens_carry_expiry_scope_and_resource() {
        let set = rightkit_oauth::TokenSet {
            access_token: rightkit_http::Secret::new("access"),
            token_type: "Bearer".to_string(),
            expires_in: Some(Duration::from_secs(3600)),
            refresh_token: Some(rightkit_http::Secret::new("refresh")),
            scope: Some("mcp:tools".to_string()),
            id_token: None,
            obtained_at: UNIX_EPOCH + Duration::from_secs(1_000),
        };
        let tokens = mcp_tokens(
            &set,
            "https://mcp.example.com/mcp",
            "https://auth.example.com/token",
        );
        assert_eq!(tokens.access_token, "access");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(tokens.expires_at_unix, Some(4_600));
        assert_eq!(tokens.scope.as_deref(), Some("mcp:tools"));
        assert_eq!(
            tokens.resource.as_deref(),
            Some("https://mcp.example.com/mcp")
        );
    }
}
