//! Cloudflare OAuth 2.0 (PKCE S256 + loopback + refresh) over `rightkit-oauth`.
//!
//! Always opens the user's default browser via [`rightkit_oauth::browser::SystemBrowser`].
//! Never logs or prints access tokens or refresh tokens.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rightkit_http::{Client, ClientConfig, Secret};
use rightkit_oauth::browser::{BrowserOpener, SystemBrowser};
use rightkit_oauth::{LoopbackRedirect, MemoryTokenStore, OAuthClient, OAuthConfig, TokenSet, TokenStore};

#[cfg(feature = "secrets")]
use rightkit_oauth::credentials::{Resolution, Resolver, SecretTokenStore};

use crate::error::SetupError;

/// Default Cloudflare OAuth scopes for multi-Worker setup (Workers, D1, R2, Realtime TURN keys, refresh).
pub const CLOUDFLARE_DEFAULT_SCOPES: [&str; 12] = [
    "account-settings.read",
    "memberships.read",
    "workers-scripts.read",
    "workers-scripts.write",
    "d1.read",
    "d1.write",
    "workers-r2.read",
    "workers-r2.write",
    "realtime.admin",
    "realtime.write",
    "realtime.read",
    "offline_access",
];

/// Configuration for a caller's own Cloudflare OAuth client registration.
#[derive(Clone, Debug)]
pub struct CloudflareAuthConfig {
    /// Registered Cloudflare OAuth client ID (each app supplies its own).
    pub client_id: String,
    /// OAuth scopes requested during sign-in.
    pub scopes: Vec<String>,
    /// Loopback redirect listener configuration (defaults to `127.0.0.1:0/oauth/callback`).
    pub redirect: LoopbackRedirect,
    /// Optional token-store account key (defaults to `"cloudflare-oauth"`).
    pub account_key: String,
    /// Optional custom OAuth authorization/token endpoint overrides (for local mock testing only).
    pub authorization_url_override: Option<String>,
    pub token_url_override: Option<String>,
}

impl CloudflareAuthConfig {
    /// Create a Cloudflare OAuth configuration with [`CLOUDFLARE_DEFAULT_SCOPES`] and an
    /// RFC 8252 ephemeral loopback redirect on `127.0.0.1/oauth/callback`.
    pub fn new(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            scopes: CLOUDFLARE_DEFAULT_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            redirect: LoopbackRedirect::default(),
            account_key: "cloudflare-oauth".to_owned(),
            authorization_url_override: None,
            token_url_override: None,
        }
    }

    /// Replace the requested OAuth scopes.
    pub fn with_scopes(
        mut self,
        scopes: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.scopes = scopes.into_iter().map(Into::into).collect();
        self
    }

    /// Pin a specific loopback host, port, and path (for registrations requiring a fixed port).
    pub fn with_redirect(
        mut self,
        host: impl Into<String>,
        port: u16,
        path: impl Into<String>,
    ) -> Self {
        self.redirect = LoopbackRedirect {
            host: host.into(),
            port,
            path: path.into(),
        };
        self
    }

    /// Set the credential store entry key used for storing the OAuth token set.
    pub fn with_account_key(mut self, key: impl Into<String>) -> Self {
        self.account_key = key.into();
        self
    }

    /// Override OAuth endpoints (for loopback mock server tests).
    pub fn with_endpoint_overrides(
        mut self,
        authorization_url: impl Into<String>,
        token_url: impl Into<String>,
    ) -> Self {
        self.authorization_url_override = Some(authorization_url.into());
        self.token_url_override = Some(token_url.into());
        self
    }

    /// Build the underlying [`rightkit_oauth::OAuthConfig`].
    pub fn to_oauth_config(&self) -> Result<OAuthConfig, SetupError> {
        if self.client_id.trim().is_empty() {
            return Err(SetupError::InvalidConfig(
                "Cloudflare OAuth client_id must not be empty".into(),
            ));
        }
        let mut cfg = match (
            &self.authorization_url_override,
            &self.token_url_override,
        ) {
            (Some(auth_url), Some(tok_url)) => {
                let mut c = OAuthConfig::new(self.client_id.clone(), auth_url, tok_url);
                c.scopes = self.scopes.clone();
                c
            }
            (None, None) => OAuthConfig::cloudflare(self.client_id.clone(), self.scopes.clone()),
            _ => {
                return Err(SetupError::InvalidConfig(
                    "both authorization_url_override and token_url_override must be set together"
                        .into(),
                ));
            }
        };
        cfg.redirect = self.redirect.clone();
        Ok(cfg)
    }
}

/// Stored, refreshing Cloudflare OAuth session backed by `rightkit-oauth`.
pub struct CloudflareSession {
    client: OAuthClient,
    store: Arc<dyn TokenStore>,
    account_key: String,
    #[cfg(feature = "secrets")]
    resolver: Resolver,
}

impl fmt::Debug for CloudflareSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudflareSession")
            .field("account_key", &self.account_key)
            .finish_non_exhaustive()
    }
}

impl CloudflareSession {
    /// Build a session backed by the OS credential store (`rightkit-credentials`).
    #[cfg(feature = "secrets")]
    pub fn with_credential_store(
        config: CloudflareAuthConfig,
        credential_store: rightkit_credentials::Store,
    ) -> Result<Self, SetupError> {
        let http = Client::new(ClientConfig::default());
        Self::with_token_store_and_http(
            config,
            Arc::new(SecretTokenStore::new(credential_store)),
            http,
        )
    }

    /// Build a session backed by an in-memory token store (for tests or ephemeral runs).
    pub fn with_memory_store(
        config: CloudflareAuthConfig,
        http: Client,
    ) -> Result<Self, SetupError> {
        Self::with_token_store_and_http(config, Arc::new(MemoryTokenStore::new()), http)
    }

    /// Build a session with an explicit [`TokenStore`] and [`Client`].
    pub fn with_token_store_and_http(
        config: CloudflareAuthConfig,
        store: Arc<dyn TokenStore>,
        http: Client,
    ) -> Result<Self, SetupError> {
        let oauth_cfg = config.to_oauth_config()?;
        let client = OAuthClient::new(oauth_cfg.clone(), http)?;
        let account_key = config.account_key;
        #[cfg(feature = "secrets")]
        let resolver = Resolver::new(
            OAuthClient::new(oauth_cfg, Client::new(ClientConfig::default()))?,
            Arc::clone(&store),
            account_key.clone(),
        );
        Ok(Self {
            client,
            store,
            account_key,
            #[cfg(feature = "secrets")]
            resolver,
        })
    }

    /// Build a session where both the interactive client and the background refresher share `http`.
    #[cfg(feature = "secrets")]
    pub fn with_shared_http(
        config: CloudflareAuthConfig,
        store: Arc<dyn TokenStore>,
        http: Client,
    ) -> Result<Self, SetupError> {
        let oauth_cfg = config.to_oauth_config()?;
        let client = OAuthClient::new(oauth_cfg.clone(), http.clone())?;
        let resolver_client = OAuthClient::new(oauth_cfg, http)?;
        let account_key = config.account_key;
        let resolver = Resolver::new(resolver_client, Arc::clone(&store), account_key.clone());
        Ok(Self {
            client,
            store,
            account_key,
            resolver,
        })
    }

    /// Non-interactive token resolution: returns a valid stored token, refreshes an expired one
    /// without opening a browser, or returns [`Resolution::NeedsSignIn`].
    #[cfg(feature = "secrets")]
    pub fn resolve(&self) -> Result<Resolution, SetupError> {
        Ok(self.resolver.resolve()?)
    }

    /// Interactive sign-in through the user's default browser (`SystemBrowser`), PKCE S256,
    /// and a single-use `127.0.0.1` loopback callback. Saves the resulting tokens in the store.
    pub fn sign_in(&self, timeout: Duration) -> Result<Secret, SetupError> {
        self.sign_in_with_opener(&SystemBrowser, timeout)
    }

    /// Interactive sign-in using a custom [`BrowserOpener`] (for tests; embedded webviews are still refused).
    pub fn sign_in_with_opener(
        &self,
        opener: &dyn BrowserOpener,
        timeout: Duration,
    ) -> Result<Secret, SetupError> {
        let tokens = self.client.sign_in_with_browser(opener, timeout)?;
        self.store.save(&self.account_key, &tokens)?;
        Ok(tokens.access_token)
    }

    /// Refresh the stored OAuth sign-in immediately without opening a browser, persisting the
    /// rotated token set back into the credential store.
    pub fn refresh_without_browser(&self) -> Result<Secret, SetupError> {
        let current = self
            .store
            .load(&self.account_key)?
            .ok_or(rightkit_oauth::OAuthError::NeedsReauth)?;
        let fresh = self.client.refresh(&current)?;
        self.store.save(&self.account_key, &fresh)?;
        Ok(fresh.access_token)
    }

    /// Save a pre-obtained [`TokenSet`] into this session's store.
    pub fn save_tokens(&self, tokens: &TokenSet) -> Result<(), SetupError> {
        self.store.save(&self.account_key, tokens)?;
        Ok(())
    }

    /// Load the stored [`TokenSet`] metadata without exposing secrets in logs.
    pub fn load_tokens(&self) -> Result<Option<TokenSet>, SetupError> {
        Ok(self.store.load(&self.account_key)?)
    }

    /// Remove any stored OAuth tokens for this account.
    pub fn sign_out(&self) -> Result<(), SetupError> {
        self.store.delete(&self.account_key)?;
        Ok(())
    }

    /// Return the underlying [`OAuthClient`].
    pub fn oauth_client(&self) -> &OAuthClient {
        &self.client
    }
}
