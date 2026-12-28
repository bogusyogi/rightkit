//! [`crate::SyncServer`] over HTTPS with `rightkit-http`: the routes and shapes of [`crate::wire`], carried by a first-party
//! client.
//!
//! * **First party.** [`HttpSyncServer::first_party`] builds a `rightkit-http` client that may reach only the one
//!   worker host the app injects, only over HTTPS, with no redirects and no proxy unless the app builds its own
//!   client and passes it to [`HttpSyncServer::with_client`]. The crate names no host of its own.
//! * **Token.** The bearer token is read from the [`TokenSource`] before every call, so a refreshed token is used at
//!   once. It is registered with the HTTP client as a secret and never appears in an error.
//! * **Retries.** One call is one request. The HTTP client's own retry layer retries a GET after a 5xx or a connect
//!   failure; it does not replay a POST (every POST here is idempotent by design, but the sync pass owns the retry
//!   and its backoff, so a retry never happens twice).
use core::time::Duration;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use rightkit_http::{Client, ClientConfig, ErrorClass, HttpError, Request};
use zeroize::Zeroizing;

use crate::identity::DeviceKeys;
use crate::session::sign_in;
use crate::transport::{FileStore, RefusalCode, Route, StoredFile, TransportError};
use crate::wire::{millis, Answer, Carrier, WireServer, MAX_ANSWER_BYTES};

pub use crate::wire::{base64_decode, base64_encode, error_for_status, push_chunks};

/// Where the bearer token comes from. Called before every request; `None` or empty is `Refused(Auth(401))`.
pub type TokenSource = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// After a refused sign-in the stored token is used for this long before the next try.
const SESSION_RETRY: Duration = Duration::from_secs(60);

/// One attachment, 50 MiB at most, on a slow line.
const FILE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

struct DeviceTokenCache {
    client: Client,
    base: String,
    audience: String,
    account: String,
    keys: DeviceKeys,
    stored: TokenSource,
    // The token, or `None` after a refusal, and when to ask again.
    kept: Mutex<Option<(Option<Zeroizing<String>>, Instant)>>,
}

impl DeviceTokenCache {
    fn new(
        client: Client,
        base: String,
        audience: String,
        account: String,
        keys: DeviceKeys,
        stored: TokenSource,
    ) -> Self {
        Self {
            client,
            base,
            audience,
            account,
            keys,
            stored,
            kept: Mutex::new(None),
        }
    }

    fn try_sign_in(&self) -> Option<(Zeroizing<String>, Duration)> {
        let post = |path: &str, json: Vec<u8>| {
            let req = request(&self.base, true, path, Some(json)).max_response_bytes(16 * 1024);
            let response = self.client.send_any(&req).ok()?;
            (200..300)
                .contains(&response.status)
                .then_some(response.body)
        };
        sign_in(&post, &self.audience, &self.account, &self.keys)
    }

    /// Returns `(bearer_token, used_fallback_account_token)`.
    fn current(&self) -> Option<(String, bool)> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept
            .as_ref()
            .is_none_or(|(_, until)| Instant::now() >= *until)
        {
            let (token, wait) = match self.try_sign_in() {
                Some((token, life)) => (Some(token), life),
                None => (None, SESSION_RETRY),
            };
            *kept = Some((token, Instant::now() + wait));
        }
        match kept.as_ref().and_then(|(token, _)| token.as_ref()) {
            Some(token) => Some((token.to_string(), false)),
            None => (self.stored)().map(|t| (t, true)),
        }
    }

    /// Clears a cached negative `sign_in` refusal and attempts one immediate `sign_in`
    /// after the server answered `401 device_token_needed` to a fallback account token.
    fn refresh_after_device_token_needed(&self) -> Option<String> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        *kept = None;
        match self.try_sign_in() {
            Some((token, life)) => {
                let out = token.to_string();
                *kept = Some((Some(token), Instant::now() + life));
                Some(out)
            }
            None => {
                *kept = Some((None, Instant::now() + SESSION_RETRY));
                None
            }
        }
    }
}

fn is_device_token_needed(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("code"))
                .and_then(|c| c.as_str())
                .map(|code| code == "device_token_needed")
        })
        .unwrap_or(false)
}

/// Carries requests to `https://{host}` with the token of a [`TokenSource`] or an integrated
/// device-session token cache that retries once on `401 device_token_needed`.
pub struct HttpCarrier {
    client: Client,
    base: String,
    token: Option<TokenSource>,
    session: Option<Arc<DeviceTokenCache>>,
}

pub type HttpSyncServer = WireServer<HttpCarrier>;

impl HttpSyncServer {
    /// A server at `https://{host}` reached through a first-party client: only `host`, only HTTPS. `host` is a bare
    /// DNS name (no scheme, port, path or user info).
    pub fn first_party(host: &str, token: TokenSource) -> Result<HttpSyncServer, TransportError> {
        let host = checked_host(host)?;
        let client = Client::new(ClientConfig::first_party(vec![host.clone()]).https_only(true));
        HttpSyncServer::with_client(client, &host, token)
    }

    /// A first-party HTTPS server integrated with device-key sign-in and bounded 1x retry when a
    /// deviceless fallback account token receives `401 device_token_needed` (for example right
    /// after bootstrap or pairing finishes).
    pub fn first_party_device(
        host: &str,
        account: &str,
        keys: DeviceKeys,
        stored: TokenSource,
    ) -> Result<HttpSyncServer, TransportError> {
        let host = checked_host(host)?;
        let client = Client::new(ClientConfig::first_party(vec![host.clone()]).https_only(true));
        let base = format!("https://{host}");
        let session = Arc::new(DeviceTokenCache::new(
            client.clone(),
            base.clone(),
            base.clone(),
            account.to_string(),
            keys,
            stored,
        ));
        Ok(WireServer::new(HttpCarrier {
            client,
            base,
            token: None,
            session: Some(session),
        }))
    }

    /// The same with a client the app configured (a proxy, trust roots, timeouts). The client's address policy is
    /// the app's responsibility; this crate only ever builds `https://{host}` URLs.
    pub fn with_client(
        client: Client,
        host: &str,
        token: TokenSource,
    ) -> Result<HttpSyncServer, TransportError> {
        let host = checked_host(host)?;
        Ok(WireServer::new(HttpCarrier {
            client,
            base: format!("https://{host}"),
            token: Some(token),
            session: None,
        }))
    }

    /// Same as [`HttpSyncServer::first_party_device`], with a caller-configured client, base URL
    /// (`https://...` or loopback `http://127.0.0.1[:port]` / `http://localhost[:port]` /
    /// `http://[::1][:port]`), and expected `https://` sign-in audience.
    pub fn with_device_session(
        client: Client,
        base_url: &str,
        audience: &str,
        account: &str,
        keys: DeviceKeys,
        stored: TokenSource,
    ) -> Result<HttpSyncServer, TransportError> {
        let base = checked_base_url(base_url)?;
        let aud = checked_base_url(audience)?;
        if !aud.starts_with("https://") {
            return Err(TransportError::Rejected(
                "the session audience must use https://".to_string(),
            ));
        }
        let session = Arc::new(DeviceTokenCache::new(
            client.clone(),
            base.clone(),
            aud,
            account.to_string(),
            keys,
            stored,
        ));
        Ok(WireServer::new(HttpCarrier {
            client,
            base,
            token: None,
            session: Some(session),
        }))
    }
}

fn request(base: &str, post: bool, path: &str, json: Option<Vec<u8>>) -> Request {
    let url = format!("{base}{path}");
    let request = if post {
        Request::post(url)
    } else {
        Request::get(url)
    };
    match json {
        Some(json) => request
            .header("content-type", "application/json")
            .body(json),
        None => request,
    }
}

impl Carrier for HttpCarrier {
    fn send(
        &self,
        post: bool,
        path: &str,
        json: Option<Vec<u8>>,
    ) -> Result<Answer, TransportError> {
        self.exchange(
            || request(&self.base, post, path, json.clone()),
            MAX_ANSWER_BYTES,
        )
    }

    fn files(&self) -> Option<&dyn FileStore> {
        Some(self)
    }
}

impl HttpCarrier {
    fn next_token(&self) -> Option<(String, bool)> {
        if let Some(session) = &self.session {
            return session.current();
        }
        self.token
            .as_ref()
            .and_then(|src| (src)())
            .map(|t| (t, false))
    }

    fn exchange(&self, build: impl Fn() -> Request, cap: usize) -> Result<Answer, TransportError> {
        let (token, used_fallback) = match self.next_token() {
            Some((token, used_fallback)) if !token.is_empty() => (token, used_fallback),
            _ => {
                return Err(TransportError::Refused {
                    code: RefusalCode::Auth(401),
                    message: "no sync token".to_string(),
                })
            }
        };
        let req = build().bearer(&token).max_response_bytes(cap);
        let response = self.client.send_any(&req).map_err(transport_error)?;
        if response.status == 401 && used_fallback && is_device_token_needed(&response.body) {
            if let Some(session) = &self.session {
                if let Some(device_token) = session.refresh_after_device_token_needed() {
                    let retry_req = build().bearer(&device_token).max_response_bytes(cap);
                    let retry_resp = self.client.send_any(&retry_req).map_err(transport_error)?;
                    return Ok(Answer {
                        status: retry_resp.status,
                        retry_after: retry_resp.retry_after(),
                        body: retry_resp.body,
                    });
                }
            }
        }
        Ok(Answer {
            status: response.status,
            retry_after: response.retry_after(),
            body: response.body,
        })
    }

    fn file_call(
        &self,
        build: impl Fn() -> Request,
        cap: usize,
    ) -> Result<Vec<u8>, TransportError> {
        let answer = self.exchange(build, cap)?;
        if (200..300).contains(&answer.status) {
            return Ok(answer.body);
        }
        Err(error_for_status(
            Route::Files,
            answer.status,
            &answer.body,
            answer.retry_after,
        ))
    }
}

fn unreadable() -> TransportError {
    TransportError::Rejected("the file list is not readable".to_string())
}

impl FileStore for HttpCarrier {
    fn list(&self) -> Result<Vec<StoredFile>, TransportError> {
        #[derive(serde::Deserialize)]
        struct Listed {
            files: Vec<StoredFile>,
        }
        let body = self.file_call(
            || request(&self.base, false, "/v2/files", None),
            MAX_ANSWER_BYTES,
        )?;
        let listed: Listed = serde_json::from_slice(&body).map_err(|_| unreadable())?;
        Ok(listed.files)
    }

    fn get(&self, id: &str, size: u64) -> Result<Vec<u8>, TransportError> {
        let cap = usize::try_from(size).map_err(|_| unreadable())?;
        let path = format!("/v2/files/{id}");
        self.file_call(
            || request(&self.base, false, &path, None).timeout(FILE_TIMEOUT),
            cap,
        )
    }

    fn put(&self, id: &str, sha256_hex: &str, sealed: Vec<u8>) -> Result<(), TransportError> {
        let path = format!("/v2/files/{id}");
        self.file_call(
            || {
                request(&self.base, true, &path, None)
                    .header("content-type", "application/octet-stream")
                    .header("x-rightkit-sha256", sha256_hex)
                    .timeout(FILE_TIMEOUT)
                    .body(sealed.clone())
            },
            MAX_ANSWER_BYTES,
        )
        .map(|_| ())
    }

    fn delete(&self, ids: &[String]) -> Result<(), TransportError> {
        let json =
            serde_json::to_vec(&serde_json::json!({ "ids": ids })).map_err(|_| unreadable())?;
        self.file_call(
            || request(&self.base, true, "/v2/files/delete", Some(json.clone())),
            MAX_ANSWER_BYTES,
        )
        .map(|_| ())
    }
}

/// Tokens this device gets by signing in with its own key (`session`), renewed as they run out. While the server does
/// not know the device yet (the first device of an account, before its roster is there), or refuses, `stored` answers.
pub fn device_tokens(
    host: &str,
    account: &str,
    keys: DeviceKeys,
    stored: TokenSource,
) -> Result<TokenSource, TransportError> {
    let host = checked_host(host)?;
    let client = Client::new(ClientConfig::first_party(vec![host.clone()]).https_only(true));
    let base = format!("https://{host}");
    let cache = DeviceTokenCache::new(
        client,
        base.clone(),
        base,
        account.to_string(),
        keys,
        stored,
    );
    Ok(Box::new(move || cache.current().map(|(tok, _)| tok)))
}

fn checked_base_url(raw: &str) -> Result<String, TransportError> {
    if raw.is_empty() || raw.len() > 512 || raw.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return Err(TransportError::Rejected(
            "the worker base URL must be a bare origin".to_string(),
        ));
    }
    let (is_https, authority) = if let Some(rest) = raw.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(TransportError::Rejected(
            "the worker base URL must start with https:// (or loopback http://)".to_string(),
        ));
    };
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return Err(TransportError::Rejected(
            "the worker base URL must not contain path, query, fragment or userinfo".to_string(),
        ));
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((inner, tail)) = rest.split_once(']') else {
            return Err(TransportError::Rejected(
                "invalid IPv6 host in worker base URL".to_string(),
            ));
        };
        if !tail.is_empty() && !tail.starts_with(':') {
            return Err(TransportError::Rejected(
                "invalid port in worker base URL".to_string(),
            ));
        }
        format!("[{inner}]")
    } else {
        authority
            .split_once(':')
            .map_or(authority, |(h, _)| h)
            .to_ascii_lowercase()
    };
    let loopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]";
    if !is_https && !loopback {
        return Err(TransportError::Rejected(
            "plain http:// is allowed only for loopback hosts".to_string(),
        ));
    }
    Ok(raw.to_string())
}

fn checked_host(host: &str) -> Result<String, TransportError> {
    let ok = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        && !host.starts_with(['.', '-'])
        && !host.ends_with('-');
    if !ok {
        return Err(TransportError::Rejected(
            "the worker host must be a bare DNS name".to_string(),
        ));
    }
    Ok(host.to_ascii_lowercase())
}

/// A request that got no answer.
fn transport_error(error: HttpError) -> TransportError {
    match error.class() {
        ErrorClass::Transport | ErrorClass::Timeout | ErrorClass::Cancelled => {
            TransportError::Unavailable {
                retry_after_ms: None,
            }
        }
        ErrorClass::RateLimit { retry_after } => TransportError::Unavailable {
            retry_after_ms: retry_after.map(millis),
        },
        _ => TransportError::Rejected(error.to_string()),
    }
}
