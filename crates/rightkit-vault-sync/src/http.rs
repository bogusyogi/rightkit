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
use std::sync::{Mutex, PoisonError};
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

/// Carries requests to `https://{host}` with the token of a [`TokenSource`].
pub struct HttpCarrier {
    client: Client,
    base: String,
    token: TokenSource,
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
            token,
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
        self.exchange(request(&self.base, post, path, json), MAX_ANSWER_BYTES)
    }

    fn files(&self) -> Option<&dyn FileStore> {
        Some(self)
    }
}

impl HttpCarrier {
    fn exchange(&self, request: Request, cap: usize) -> Result<Answer, TransportError> {
        let token = match (self.token)() {
            Some(token) if !token.is_empty() => token,
            _ => {
                return Err(TransportError::Refused {
                    code: RefusalCode::Auth(401),
                    message: "no sync token".to_string(),
                })
            }
        };
        let request = request.bearer(&token).max_response_bytes(cap);
        let response = self.client.send_any(&request).map_err(transport_error)?;
        Ok(Answer {
            status: response.status,
            retry_after: response.retry_after(),
            body: response.body,
        })
    }

    fn file_call(&self, request: Request, cap: usize) -> Result<Vec<u8>, TransportError> {
        let answer = self.exchange(request, cap)?;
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
            request(&self.base, false, "/v2/files", None),
            MAX_ANSWER_BYTES,
        )?;
        let listed: Listed = serde_json::from_slice(&body).map_err(|_| unreadable())?;
        Ok(listed.files)
    }

    fn get(&self, id: &str, size: u64) -> Result<Vec<u8>, TransportError> {
        let cap = usize::try_from(size).map_err(|_| unreadable())?;
        let path = format!("/v2/files/{id}");
        let request = request(&self.base, false, &path, None).timeout(FILE_TIMEOUT);
        self.file_call(request, cap)
    }

    fn put(&self, id: &str, sha256_hex: &str, sealed: Vec<u8>) -> Result<(), TransportError> {
        let request = request(&self.base, true, &format!("/v2/files/{id}"), None)
            .header("content-type", "application/octet-stream")
            .header("x-rightkit-sha256", sha256_hex)
            .timeout(FILE_TIMEOUT)
            .body(sealed);
        self.file_call(request, MAX_ANSWER_BYTES).map(|_| ())
    }

    fn delete(&self, ids: &[String]) -> Result<(), TransportError> {
        let json =
            serde_json::to_vec(&serde_json::json!({ "ids": ids })).map_err(|_| unreadable())?;
        let request = request(&self.base, true, "/v2/files/delete", Some(json));
        self.file_call(request, MAX_ANSWER_BYTES).map(|_| ())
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
    let account = account.to_string();
    // The token, or `None` after a refusal, and when to ask again.
    let kept: Mutex<Option<(Option<Zeroizing<String>>, Instant)>> = Mutex::new(None);
    Ok(Box::new(move || {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept
            .as_ref()
            .is_none_or(|(_, until)| Instant::now() >= *until)
        {
            let post = |path: &str, json: Vec<u8>| {
                let request = request(&base, true, path, Some(json)).max_response_bytes(16 * 1024);
                let response = client.send_any(&request).ok()?;
                (200..300)
                    .contains(&response.status)
                    .then_some(response.body)
            };
            let (token, wait) = match sign_in(&post, &base, &account, &keys) {
                Some((token, life)) => (Some(token), life),
                None => (None, SESSION_RETRY),
            };
            *kept = Some((token, Instant::now() + wait));
        }
        match kept.as_ref().and_then(|(token, _)| token.as_ref()) {
            Some(token) => Some(token.to_string()),
            None => stored(),
        }
    }))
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
