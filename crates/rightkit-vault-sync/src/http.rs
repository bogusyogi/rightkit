//! [`crate::SyncServer`] over HTTPS with `rightkit-http`: the routes and shapes of [`crate::wire`], carried by a first-party
//! client with integrated device-session authentication.
//!
//! * **First party.** [`HttpSyncServer::first_party_device`] builds a `rightkit-http` client that may reach only the one
//!   worker host the app injects, only over HTTPS, with no redirects and no proxy unless the app builds its own
//!   client and passes it to [`HttpSyncServer::with_device_session`]. The crate names no host of its own.
//! * **Device session.** Every request signs in with this device's key (`session`), renewing short-lived device tokens
//!   as they expire. Until the server knows the device, the fallback [`TokenSource`] answers; if the server responds
//!   `401 device_token_needed` to a fallback token, the cached negative sign-in window is cleared and the request is
//!   retried once with a fresh device token.
//! * **Retries.** `rightkit-http`'s own retry policy is pinned to `max_attempts = 2` (one retry on retryable
//!   `408/425/429/500/502/503/504` or transport failures, honouring backoff and `Retry-After`) with
//!   `retry_unsafe_statuses(true)` on idempotent sync POSTs, plus at most one retry on `401 device_token_needed`
//!   after fallback auth. Longer backoff after repeated failures remains owned by the sync pass.
use core::cell::Cell;
use core::time::Duration;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use rightkit_http::{
    CancelToken, Client, ClientConfig, ErrorClass, HttpError, Request, Response, RetryPolicy,
};
use zeroize::Zeroizing;

use crate::identity::DeviceSigner;
use crate::session::sign_in;
use crate::transport::{FileStore, Live, LiveWait, RefusalCode, Route, StoredFile, TransportError};
use crate::wire::{millis, Answer, Carrier, WireServer, MAX_ANSWER_BYTES};

pub use crate::wire::{base64_decode, base64_encode, error_for_status, push_chunks};

/// Where the fallback account bearer token comes from. Called before requests while the device is not yet signed in;
/// `None` or empty is `Refused(Auth(401))`.
pub type TokenSource = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// After a refused sign-in the stored token is used for this long before the next try.
const SESSION_RETRY: Duration = Duration::from_secs(60);

/// Longer than a server holds a live request open.
const LIVE_TIMEOUT: Duration = Duration::from_secs(40);

/// One attachment, 50 MiB at most, on a slow line.
const FILE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Single retry (2 total attempts) using `rightkit-http`'s built-in backoff and `Retry-After` handling.
fn sync_retry_policy() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 2,
        ..RetryPolicy::default()
    }
}

/// Why the server's last word, or the lack of one, was no use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerTrouble {
    /// No answer: no network, or nothing reached the server in time.
    Unanswered,
    /// The server answered that it cannot serve now (429 or 5xx), or a sign-in got an answer of no use.
    Unavailable,
}

/// First-party HTTP client paired with a device-key session cache and bounded 1x retry when a
/// deviceless fallback account token receives `401 device_token_needed`. It hands out neither the keys nor a token.
pub struct DeviceSession {
    client: Client,
    base: String,
    audience: String,
    account: String,
    keys: DeviceSigner,
    stored: TokenSource,
    // The token, or `None` after a refusal, and when to ask again.
    kept: Mutex<Option<(Option<Zeroizing<String>>, Instant)>>,
    // Of the latest request, whichever call sent it.
    trouble: Mutex<Option<ServerTrouble>>,
}

impl DeviceSession {
    pub fn first_party(
        host: &str,
        account: &str,
        keys: impl Into<DeviceSigner>,
        stored: TokenSource,
    ) -> Result<Self, TransportError> {
        let host = checked_host(host)?;
        let mut config = ClientConfig::first_party(vec![host.clone()]).https_only(true);
        config.retry = sync_retry_policy();
        let client = Client::new(config);
        let base = format!("https://{host}");
        Ok(Self {
            client,
            base: base.clone(),
            audience: base,
            account: account.to_string(),
            keys: keys.into(),
            stored,
            kept: Mutex::new(None),
            trouble: Mutex::new(None),
        })
    }

    pub(crate) fn with_client(
        client: Client,
        base_url: &str,
        audience: &str,
        account: &str,
        keys: impl Into<DeviceSigner>,
        stored: TokenSource,
    ) -> Result<Self, TransportError> {
        let base = checked_base_url(base_url)?;
        let aud = checked_base_url(audience)?;
        if !aud.starts_with("https://") {
            return Err(TransportError::Rejected(
                "the session audience must use https://".to_string(),
            ));
        }
        Ok(Self {
            client,
            base,
            audience: aud,
            account: account.to_string(),
            keys: keys.into(),
            stored,
            kept: Mutex::new(None),
            trouble: Mutex::new(None),
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Every request of this session goes through here, so `trouble` is of the latest one.
    fn send_any(&self, req: &Request) -> Result<Response, HttpError> {
        let answer = self.client.send_any(req);
        let trouble = match &answer {
            Ok(answer) if answer.status == 429 || (500..600).contains(&answer.status) => {
                Some(ServerTrouble::Unavailable)
            }
            Ok(_) => None,
            Err(error) => matches!(
                error.class(),
                ErrorClass::Transport | ErrorClass::Timeout | ErrorClass::Cancelled
            )
            .then_some(ServerTrouble::Unanswered),
        };
        *self.trouble.lock().unwrap_or_else(PoisonError::into_inner) = trouble;
        answer
    }

    /// The token and how long to use it. A failure says whether the server refused this device or gave no usable answer.
    pub(crate) fn sign_in(&self) -> Result<(Zeroizing<String>, Duration), TransportError> {
        let failed = Cell::new(None);
        let post = |path: &str, json: Vec<u8>| {
            let req = request(&self.base, true, path, Some(json)).max_response_bytes(16 * 1024);
            match self.send_any(&req) {
                Ok(answer) if (200..300).contains(&answer.status) => return Some(answer.body),
                Ok(answer) => failed.set(Some(match answer.status {
                    status @ (401 | 403) => TransportError::Refused {
                        code: RefusalCode::Auth(status),
                        message: "the server refused this device".to_string(),
                    },
                    _ => TransportError::Unavailable {
                        retry_after_ms: answer.retry_after().map(millis),
                    },
                })),
                Err(error) => failed.set(Some(transport_error(error))),
            }
            None
        };
        sign_in(&post, &self.audience, &self.account, &self.keys).ok_or_else(|| {
            let error = failed.take().unwrap_or(TransportError::Unavailable {
                retry_after_ms: None,
            });
            // An answer that is not the server's, such as a hotel's sign-in page, refuses nobody.
            if !matches!(error, TransportError::Refused { .. }) {
                self.trouble
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert(ServerTrouble::Unavailable);
            }
            error
        })
    }

    fn try_sign_in(&self) -> Option<(Zeroizing<String>, Duration)> {
        self.sign_in().ok()
    }

    /// Enrols this device as the first one of a single-owner server that nobody has claimed.
    #[cfg(feature = "sync-store")]
    pub(crate) fn claim(&self, app: &str, claim_secret: &str) -> Result<(), TransportError> {
        let entry = crate::roster::RosterEntry::bootstrap(&self.account, &self.keys);
        let body = serde_json::json!({ "app": app, "entry": entry });
        let req = request(
            &self.base,
            true,
            "/v2/owner/claim",
            Some(body.to_string().into_bytes()),
        )
        .secret_header("authorization", format!("Claim {claim_secret}"))
        .max_response_bytes(16 * 1024);
        let answer = self.send_any(&req).map_err(transport_error)?;
        if (200..300).contains(&answer.status) {
            return Ok(());
        }
        Err(error_for_status(
            Route::Roster,
            answer.status,
            &answer.body,
            answer.retry_after(),
        ))
    }

    #[cfg(feature = "sync-store")]
    pub(crate) fn account(&self) -> &str {
        &self.account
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

    /// Sends a request built by `build`, retrying once with a freshly signed-in device token if
    /// the request used the fallback token and received `401 device_token_needed`.
    /// Returns `None` if no non-empty bearer token is available.
    pub fn send(
        &self,
        build: impl Fn() -> Request,
        cap: usize,
    ) -> Option<Result<Response, HttpError>> {
        let (token, used_fallback) = match self.current() {
            Some((token, used_fallback)) if !token.is_empty() => (token, used_fallback),
            _ => return None,
        };
        let req = build().bearer(&token).max_response_bytes(cap);
        let response = match self.send_any(&req) {
            Ok(resp) => resp,
            Err(err) => return Some(Err(err)),
        };
        if response.status == 401 && used_fallback && is_device_token_needed(&response.body) {
            if let Some(device_token) = self.refresh_after_device_token_needed() {
                let retry_req = build().bearer(&device_token).max_response_bytes(cap);
                return Some(self.send_any(&retry_req));
            }
        }
        Some(Ok(response))
    }

    /// Sends a request carrying an explicit bearer token (such as a recovery ticket) rather than the
    /// device's own session token.
    pub(crate) fn send_bearer(
        &self,
        build: impl Fn() -> Request,
        bearer: &str,
        cap: usize,
    ) -> Result<Response, HttpError> {
        let req = build().bearer(bearer).max_response_bytes(cap);
        self.send_any(&req)
    }

    /// Sends a request carrying a large owned body (e.g. up to 50 MiB sealed attachment),
    /// copying `body` ONLY when sending with a fallback token that may trigger the 1x retry.
    pub(crate) fn send_with_body(
        &self,
        build: impl Fn(Vec<u8>) -> Request,
        body: Vec<u8>,
        cap: usize,
    ) -> Option<Result<Response, HttpError>> {
        let (token, used_fallback) = match self.current() {
            Some((token, used_fallback)) if !token.is_empty() => (token, used_fallback),
            _ => return None,
        };
        let retry_body = used_fallback.then(|| body.clone());
        let req = build(body).bearer(&token).max_response_bytes(cap);
        let response = match self.send_any(&req) {
            Ok(resp) => resp,
            Err(err) => return Some(Err(err)),
        };
        if response.status == 401 && used_fallback && is_device_token_needed(&response.body) {
            if let Some(retry_body) = retry_body {
                if let Some(device_token) = self.refresh_after_device_token_needed() {
                    let retry_req = build(retry_body)
                        .bearer(&device_token)
                        .max_response_bytes(cap);
                    return Some(self.send_any(&retry_req));
                }
            }
        }
        Some(Ok(response))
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

/// Carries requests to the sync worker over a [`DeviceSession`], retrying once when a deviceless
/// fallback account token receives `401 device_token_needed`.
pub struct HttpCarrier {
    session: DeviceSession,
    ahead: Mutex<Ahead>,
}

/// Answers a batch brought before they were asked for. Each is given once, and only while the pass it came for runs.
#[derive(Default)]
struct Ahead {
    /// Each with the end of its own life: one that comes later does not lengthen the others'.
    answers: Vec<(String, Answer, Instant)>,
    /// The server has no batches.
    refused: bool,
}

/// Long enough for a person to be verified meanwhile, and too short for an answer to be taken for a later question.
const AHEAD_LIFE: Duration = Duration::from_secs(15);

#[derive(serde::Deserialize)]
struct BatchAnswers {
    answers: Vec<Option<BatchAnswer>>,
}

#[derive(serde::Deserialize)]
struct BatchAnswer {
    status: u16,
    body: serde_json::Value,
}

pub type HttpSyncServer = WireServer<HttpCarrier>;

impl HttpSyncServer {
    /// What was wrong with the latest request, if the server was the reason. A sign-in that failed for want of a server
    /// otherwise shows as a refusal for want of a token.
    pub fn trouble(&self) -> Option<ServerTrouble> {
        *self
            .carrier
            .session
            .trouble
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A first-party HTTPS server integrated with device-key sign-in and bounded 1x retry when a
    /// deviceless fallback account token receives `401 device_token_needed` (for example right
    /// after bootstrap or pairing finishes).
    pub fn first_party_device(
        host: &str,
        account: &str,
        keys: impl Into<DeviceSigner>,
        stored: TokenSource,
    ) -> Result<HttpSyncServer, TransportError> {
        let session = DeviceSession::first_party(host, account, keys, stored)?;
        Ok(WireServer::new(HttpCarrier::new(session)))
    }

    /// Same as [`HttpSyncServer::first_party_device`], with a caller-configured client, base URL
    /// (`https://...` or loopback `http://127.0.0.1[:port]` / `http://localhost[:port]` /
    /// `http://[::1][:port]`), and expected `https://` sign-in audience.
    pub fn with_device_session(
        client: Client,
        base_url: &str,
        audience: &str,
        account: &str,
        keys: impl Into<DeviceSigner>,
        stored: TokenSource,
    ) -> Result<HttpSyncServer, TransportError> {
        let session =
            DeviceSession::with_client(client, base_url, audience, account, keys, stored)?;
        Ok(WireServer::new(HttpCarrier::new(session)))
    }
}

/// The proof routes spend a one-use nonce or ticket: a repeat of an applied request is refused, and the refusal would
/// be read as the answer. `/v2/auth/header` replaces a value and may repeat.
fn one_use(path: &str) -> bool {
    path.starts_with("/v2/auth/") && path != "/v2/auth/header"
}

fn request(base: &str, post: bool, path: &str, json: Option<Vec<u8>>) -> Request {
    let url = format!("{base}{path}");
    let request = if post && one_use(path) {
        Request::post(url).retry(RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        })
    } else if post {
        Request::post(url)
            .retry(sync_retry_policy())
            .retry_unsafe_statuses(true)
    } else {
        Request::get(url).retry(sync_retry_policy())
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
        if let Some(answer) = self.brought(post, path) {
            return Ok(answer);
        }
        self.exchange(
            || request(self.session.base(), post, path, json.clone()),
            MAX_ANSWER_BYTES,
        )
    }

    fn send_ahead(
        &self,
        write: Option<(&str, Vec<u8>)>,
        reads: &[String],
    ) -> Result<Option<Answer>, TransportError> {
        self.batch(write, reads)
    }

    fn send_with_bearer(
        &self,
        post: bool,
        path: &str,
        bearer: &str,
        json: Option<Vec<u8>>,
    ) -> Result<Option<Answer>, TransportError> {
        let response = self
            .session
            .send_bearer(
                || request(self.session.base(), post, path, json.clone()),
                bearer,
                MAX_ANSWER_BYTES,
            )
            .map_err(transport_error)?;
        Ok(Some(Answer {
            status: response.status,
            retry_after: response.retry_after(),
            body: response.body,
        }))
    }

    fn forget_ahead(&self) {
        self.ahead().answers.clear();
    }

    fn live_wait(&self, mark: Option<&str>) -> Option<LiveWait> {
        let (token, _) = self.session.current().filter(|(t, _)| !t.is_empty())?;
        let token = Zeroizing::new(token);
        let client = self.session.client.clone();
        let query = mark
            .filter(|m| m.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
            .map_or(String::new(), |m| format!("?mark={m}"));
        let url = format!("{}/v2/sync/live{query}", self.session.base());
        Some(Box::new(move |stop| {
            let once = RetryPolicy {
                max_attempts: 1,
                ..RetryPolicy::default()
            };
            let req = Request::get(url)
                .retry(once)
                .timeout(LIVE_TIMEOUT)
                .cancel(CancelToken::from_flag(stop))
                .bearer(&token)
                .max_response_bytes(1024);
            live_of(client.send_any(&req))
        }))
    }

    fn files(&self) -> Option<&dyn FileStore> {
        Some(self)
    }
}

impl HttpCarrier {
    fn new(session: DeviceSession) -> HttpCarrier {
        HttpCarrier {
            session,
            ahead: Mutex::default(),
        }
    }

    fn ahead(&self) -> std::sync::MutexGuard<'_, Ahead> {
        self.ahead.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asked for ahead of this pass, and still fresh.
    fn has_all(&self, reads: &[String]) -> bool {
        let now = Instant::now();
        let ahead = self.ahead();
        reads.iter().all(|path| {
            ahead
                .answers
                .iter()
                .any(|(held, _, until)| held == path && now < *until)
        })
    }

    /// What a batch brought for this question. A write makes what was read before it old, a checkpoint's excepted.
    fn brought(&self, post: bool, path: &str) -> Option<Answer> {
        let now = Instant::now();
        let mut ahead = self.ahead();
        if post && path != "/v2/sync/checkpoints" {
            ahead.answers.clear();
        }
        ahead.answers.retain(|(_, _, until)| now < *until);
        if post {
            return None;
        }
        let at = ahead.answers.iter().position(|(held, _, _)| held == path)?;
        Some(ahead.answers.swap_remove(at).1)
    }

    /// `write`, then `reads`, in one request. The answer to `write` comes back and the others are kept for `send`. A
    /// server without batches gets `write` alone, and each read when it is asked for.
    fn batch(
        &self,
        write: Option<(&str, Vec<u8>)>,
        reads: &[String],
    ) -> Result<Option<Answer>, TransportError> {
        let alone = |write: Option<(&str, Vec<u8>)>| {
            write
                .map(|(path, json)| self.send(true, path, Some(json)))
                .transpose()
        };
        if self.ahead().refused || (write.is_none() && self.has_all(reads)) {
            return alone(write);
        }
        let mut calls = Vec::with_capacity(reads.len() + 1);
        if let Some((path, json)) = &write {
            let Ok(json) = serde_json::from_slice::<serde_json::Value>(json) else {
                return alone(write);
            };
            calls.push(serde_json::json!({ "path": path, "post": json }));
        }
        calls.extend(reads.iter().map(|path| serde_json::json!({ "path": path })));
        let body = serde_json::json!({ "calls": calls })
            .to_string()
            .into_bytes();
        let answer = self.exchange(
            || {
                request(
                    self.session.base(),
                    true,
                    "/v2/sync/batch",
                    Some(body.clone()),
                )
            },
            MAX_ANSWER_BYTES,
        )?;
        if matches!(answer.status, 400 | 404 | 405) {
            self.ahead().refused = true;
            return alone(write);
        }
        if !(200..300).contains(&answer.status) {
            return match write {
                Some(_) => Ok(Some(answer)),
                None => Err(error_for_status(
                    Route::Roster,
                    answer.status,
                    &answer.body,
                    answer.retry_after,
                )),
            };
        }
        let unread = || TransportError::Rejected("the batch answer is not readable".to_string());
        let answers: BatchAnswers = serde_json::from_slice(&answer.body).map_err(|_| unread())?;
        if answers.answers.len() != calls.len() {
            return Err(unread());
        }
        let mut answers = answers.answers.into_iter().map(|answer| {
            answer.and_then(|answer| {
                Some(Answer {
                    status: answer.status,
                    body: serde_json::to_vec(&answer.body).ok()?,
                    retry_after: None,
                })
            })
        });
        // A 401 may only mean that this device must sign in first, which the call alone does.
        let first = match &write {
            Some(_) => match answers.next().flatten().ok_or_else(unread)? {
                refused if refused.status == 401 => return alone(write),
                answer => Some(answer),
            },
            None => None,
        };
        let mut ahead = self.ahead();
        if first.is_none() {
            ahead.answers.clear();
        }
        let until = Instant::now() + AHEAD_LIFE;
        for (path, answer) in reads.iter().zip(answers) {
            ahead.answers.retain(|(held, _, _)| held != path);
            if let Some(answer) = answer.filter(|a| a.status != 401) {
                ahead.answers.push((path.clone(), answer, until));
            }
        }
        Ok(first)
    }

    fn no_token() -> TransportError {
        TransportError::Refused {
            code: RefusalCode::Auth(401),
            message: "no sync token".to_string(),
        }
    }

    fn exchange(&self, build: impl Fn() -> Request, cap: usize) -> Result<Answer, TransportError> {
        let response = self
            .session
            .send(build, cap)
            .ok_or_else(Self::no_token)?
            .map_err(transport_error)?;
        Ok(Answer {
            status: response.status,
            retry_after: response.retry_after(),
            body: response.body,
        })
    }

    fn file_answer(answer: Answer) -> Result<Vec<u8>, TransportError> {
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

    fn file_call(
        &self,
        build: impl Fn() -> Request,
        cap: usize,
    ) -> Result<Vec<u8>, TransportError> {
        Self::file_answer(self.exchange(build, cap)?)
    }
}

fn live_of(answer: Result<Response, HttpError>) -> Live {
    #[derive(serde::Deserialize)]
    struct Marked {
        mark: String,
    }
    match answer {
        Ok(answer) if answer.status == 404 => Live::Unserved,
        Ok(answer) if answer.status == 200 => serde_json::from_slice::<Marked>(&answer.body)
            .map_or(Live::Failed, |answer| Live::Mark(answer.mark)),
        _ => Live::Failed,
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
            || request(self.session.base(), false, "/v2/files", None),
            MAX_ANSWER_BYTES,
        )?;
        let listed: Listed = serde_json::from_slice(&body).map_err(|_| unreadable())?;
        Ok(listed.files)
    }

    fn get(&self, id: &str, size: u64) -> Result<Vec<u8>, TransportError> {
        let cap = usize::try_from(size).map_err(|_| unreadable())?;
        let path = format!("/v2/files/{id}");
        self.file_call(
            || request(self.session.base(), false, &path, None).timeout(FILE_TIMEOUT),
            cap,
        )
    }

    fn put(&self, id: &str, sha256_hex: &str, sealed: Vec<u8>) -> Result<(), TransportError> {
        let path = format!("/v2/files/{id}");
        let response = self
            .session
            .send_with_body(
                |body| {
                    request(self.session.base(), true, &path, None)
                        .header("content-type", "application/octet-stream")
                        .header("x-rightkit-sha256", sha256_hex)
                        .timeout(FILE_TIMEOUT)
                        .body(body)
                },
                sealed,
                MAX_ANSWER_BYTES,
            )
            .ok_or_else(Self::no_token)?
            .map_err(transport_error)?;
        Self::file_answer(Answer {
            status: response.status,
            retry_after: response.retry_after(),
            body: response.body,
        })
        .map(|_| ())
    }

    fn delete(&self, ids: &[String]) -> Result<(), TransportError> {
        let json =
            serde_json::to_vec(&serde_json::json!({ "ids": ids })).map_err(|_| unreadable())?;
        self.file_call(
            || {
                request(
                    self.session.base(),
                    true,
                    "/v2/files/delete",
                    Some(json.clone()),
                )
            },
            MAX_ANSWER_BYTES,
        )
        .map(|_| ())
    }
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

#[cfg(test)]
#[path = "../tests/private/http.rs"]
mod retry_tests;
