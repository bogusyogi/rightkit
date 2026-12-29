//! Credentials and provider choice the context carries for the cloud and web tools.


#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudflareConfig {
    pub api_token: String,
    pub account_id: String,
}

impl std::fmt::Debug for CloudflareConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudflareConfig")
            .field("api_token", &"<redacted>")
            .field("account_id", &self.account_id)
            .finish()
    }
}

/// User-supplied Fly.io credential. The token is the user's own Fly.io API
/// token (personal access token or org-scoped deploy token); the host app never
/// issues or proxies it.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlyioConfig {
    pub api_token: String,
    /// Fly.io org slug (e.g. "personal") the app/machine belongs to.
    pub org_slug: String,
}

/// Configuration for the web search provider.
#[derive(Debug, Clone)]
pub struct WebSearchConfig {
    pub provider: String,
    pub api_key: String,
}
