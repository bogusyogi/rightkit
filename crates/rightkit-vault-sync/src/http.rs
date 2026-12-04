//! [`SyncServer`] over HTTPS with `rightkit-http`: the sync worker's `rightkit-sync-v2/1` routes for the roster, the
//! operation log and the checkpoints, and its `rightkit-sync-http/1` record store for key wraps.
//!
//! * **First party.** [`HttpSyncServer::first_party`] builds a `rightkit-http` client that may reach only the one
//!   worker host the app injects, only over HTTPS, with no redirects and no proxy unless the app builds its own
//!   client and passes it to [`HttpSyncServer::with_client`]. The crate names no host of its own.
//! * **Token.** The bearer token is read from the [`TokenSource`] before every call, so a refreshed token is used at
//!   once. It is registered with the HTTP client as a secret and never appears in an error.
//! * **Retries.** One call is one request. The HTTP client's own retry layer retries a GET after a 5xx or a connect
//!   failure; it does not replay a POST (every POST here is idempotent by design, but the sync pass owns the retry
//!   and its backoff, so a retry never happens twice).
//! * **Statuses.** 429 and 5xx are `Unavailable` (with `Retry-After`); 401 and 403 are `Refused(Auth)`; 404, 409,
//!   410 and 422 carry the worker's `error.code` through [`refusal_from_worker`]; anything else is `Rejected`. The
//!   server's text is cut to 200 printable characters and is untrusted.
//! * **Limits.** A push is cut into several requests when it has more than `max_ops` operations or more than
//!   `max_ciphertext_bytes` of ciphertext (the worker's `max_push_ops` and 2 MiB; defaults 40 and 2 MiB, the free
//!   plan). The positions and links in a push are the client's, so cutting it changes nothing the worker checks. If
//!   one request is not fully accepted the later ones are not sent and report `SeqTaken` without a request, which
//!   is what the worker answers for the rest of a push after a refusal.

use core::time::Duration;

use rightkit_http::{Client, ClientConfig, ErrorClass, HttpError, Request, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::checkpoint::SignedCheckpoint;
use crate::codec::{hex_32, Hash};
use crate::identity::DeviceId;
use crate::keydist::KeyWrap;
use crate::roster::RosterEntry;
use crate::transport::{
    refusal_from_worker, AppendOutcome, OpPage, PushItem, PushOutcome, RefusalCode, Route,
    SyncServer, TransportError,
};

/// Where the bearer token comes from. Called before every request; `None` or empty is `Refused(Auth(401))`.
pub type TokenSource = Box<dyn Fn() -> Option<String> + Send + Sync>;

const MAX_PAGES: usize = 64;
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 200;
const WRAP_CHUNK: usize = 20;
const WRAP_TYPE: &str = "Wrap";
const DEFAULT_WRAP_ZONE: &str = "wraps";
const DEFAULT_PUSH_OPS: usize = 40;
const DEFAULT_PUSH_BYTES: usize = 2 * 1024 * 1024;

pub struct HttpSyncServer {
    client: Client,
    base: String,
    token: TokenSource,
    wrap_zone: String,
    max_push_ops: usize,
    max_push_bytes: usize,
}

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
        Ok(HttpSyncServer {
            client,
            base: format!("https://{host}"),
            token,
            wrap_zone: DEFAULT_WRAP_ZONE.to_string(),
            max_push_ops: DEFAULT_PUSH_OPS,
            max_push_bytes: DEFAULT_PUSH_BYTES,
        })
    }

    /// The v1 zone that holds key wraps (default `wraps`). A v1 account may hold 16 zones.
    pub fn with_wrap_zone(mut self, zone: &str) -> Result<HttpSyncServer, TransportError> {
        let ok = !zone.is_empty()
            && zone.len() <= 64
            && zone
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
        if !ok {
            return Err(TransportError::Rejected(
                "the wrap zone must match [A-Za-z0-9._-]{1,64}".to_string(),
            ));
        }
        self.wrap_zone = zone.to_string();
        Ok(self)
    }

    /// The worker's push limits (`GET /v2/sync/health`: `max_push_ops`, `max_push_ciphertext_bytes`).
    pub fn with_push_limits(
        mut self,
        max_ops: usize,
        max_ciphertext_bytes: usize,
    ) -> HttpSyncServer {
        self.max_push_ops = max_ops.max(1);
        self.max_push_bytes = max_ciphertext_bytes.max(1);
        self
    }

    fn call(&self, route: Route, request: Request) -> Result<Response, TransportError> {
        let token = match (self.token)() {
            Some(token) if !token.is_empty() => token,
            _ => {
                return Err(TransportError::Refused {
                    code: RefusalCode::Auth(401),
                    message: "no sync token".to_string(),
                })
            }
        };
        let request = request.bearer(&token).max_response_bytes(MAX_ANSWER_BYTES);
        let response = self.client.send_any(&request).map_err(transport_error)?;
        if (200..300).contains(&response.status) {
            Ok(response)
        } else {
            Err(error_for_status(
                route,
                response.status,
                &response.body,
                response.retry_after(),
            ))
        }
    }

    fn get(&self, route: Route, path: &str) -> Result<Response, TransportError> {
        self.call(route, Request::get(format!("{}{}", self.base, path)))
    }

    fn post<T: Serialize>(
        &self,
        route: Route,
        path: &str,
        body: &T,
    ) -> Result<Response, TransportError> {
        let request = Request::post(format!("{}{}", self.base, path))
            .json(body)
            .map_err(transport_error)?;
        self.call(route, request)
    }

    fn zone_path(&self, tail: &str) -> String {
        format!("/v1/sync/zones/{}{}", self.wrap_zone, tail)
    }
}

impl SyncServer for HttpSyncServer {
    fn roster_since(&self, after_seq: u64) -> Result<Vec<RosterEntry>, TransportError> {
        let mut out = Vec::new();
        let mut cursor = after_seq;
        for _ in 0..MAX_PAGES {
            let response = self.get(Route::Roster, &format!("/v2/sync/roster?after={cursor}"))?;
            let page: RosterPage = json_of(&response)?;
            let Some(last) = page.entries.last() else {
                return Ok(out);
            };
            if last.seq <= cursor {
                return Err(TransportError::Rejected(
                    "the roster page does not advance".to_string(),
                ));
            }
            cursor = last.seq;
            out.extend(page.entries);
            if !page.more {
                return Ok(out);
            }
        }
        Err(TransportError::Rejected(
            "too many pages of roster entries".to_string(),
        ))
    }

    fn roster_append(&self, entry: &RosterEntry) -> Result<AppendOutcome, TransportError> {
        match self.post(Route::Roster, "/v2/sync/roster", &EntryBody { entry }) {
            Ok(response) => {
                let answer: AppendAnswer = json_of(&response)?;
                match answer.outcome.as_str() {
                    "appended" => Ok(AppendOutcome::Appended),
                    "already_present" => Ok(AppendOutcome::AlreadyPresent),
                    _ => Err(TransportError::Rejected(
                        "the server's roster answer is not one this client knows".to_string(),
                    )),
                }
            }
            Err(TransportError::Refused {
                code: RefusalCode::SeqTaken,
                ..
            }) => Ok(AppendOutcome::SeqTaken),
            Err(other) => Err(other),
        }
    }

    fn ops_since(
        &self,
        cursor: u64,
        limit: usize,
        device: &DeviceId,
    ) -> Result<OpPage, TransportError> {
        if device.as_str().len() != 32 || !device.as_str().bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(TransportError::Rejected(
                "the device id is not 32 hex characters".to_string(),
            ));
        }
        let path = format!(
            "/v2/sync/log?after={cursor}&limit={limit}&device={}",
            device.as_str()
        );
        let response = self.get(Route::Log, &path)?;
        json_of(&response)
    }

    fn ops_push(&self, ops: &[PushItem]) -> Result<Vec<PushOutcome>, TransportError> {
        let mut outcomes: Vec<PushOutcome> = Vec::with_capacity(ops.len());
        let mut start = 0usize;
        for end in push_chunks(ops, self.max_push_ops, self.max_push_bytes) {
            let chunk = ops.get(start..end).unwrap_or_default();
            start = end;
            if outcomes
                .iter()
                .any(|o| !matches!(o, PushOutcome::Accepted { .. }))
            {
                outcomes.extend(chunk.iter().map(|_| not_sent()));
                continue;
            }
            let response = self.post(Route::Push, "/v2/sync/log/push", &PushBody { ops: chunk })?;
            let answer: PushAnswer = json_of(&response)?;
            if answer.outcomes.len() != chunk.len() {
                return Err(TransportError::Rejected(
                    "the server answered a different number of outcomes".to_string(),
                ));
            }
            outcomes.extend(answer.outcomes.into_iter().map(outcome_of));
        }
        Ok(outcomes)
    }

    fn checkpoint_put(&self, checkpoint: &SignedCheckpoint) -> Result<(), TransportError> {
        self.post(
            Route::Checkpoint,
            "/v2/sync/checkpoints",
            &CheckpointBody { checkpoint },
        )
        .map(|_| ())
    }

    fn checkpoints(&self) -> Result<Vec<SignedCheckpoint>, TransportError> {
        let response = self.get(Route::Checkpoint, "/v2/sync/checkpoints")?;
        let list: CheckpointList = json_of(&response)?;
        Ok(list.checkpoints)
    }

    fn wraps_put(&self, wraps: &[KeyWrap]) -> Result<(), TransportError> {
        if wraps.is_empty() {
            return Ok(());
        }
        // Idempotent: creates the zone or answers that it exists.
        self.call(
            Route::Wraps,
            Request::post(format!("{}{}", self.base, self.zone_path(""))),
        )?;
        for chunk in wraps.chunks(WRAP_CHUNK) {
            let mut records = Vec::with_capacity(chunk.len());
            for wrap in chunk {
                let name = wrap_name(wrap.recipient.as_str(), &wrap.collection, wrap.epoch)?;
                let json = serde_json::to_vec(wrap).map_err(|_| {
                    TransportError::Rejected("a key wrap cannot be encoded".to_string())
                })?;
                records.push(SaveRecord {
                    name,
                    kind: WRAP_TYPE,
                    // The wrap has no clock; its roster position is its logical time.
                    updated_at: wrap.roster_seq,
                    enc: base64_encode(&json),
                });
            }
            let body = SaveBody {
                // Create-only: a second wrap under one name is a `conflict`, which is fine (it is the same grant
                // retried) and never overwrites a wrap that is already stored.
                policy: "if_server_unchanged",
                records,
            };
            let response = self.post(Route::Wraps, &self.zone_path("/save"), &body)?;
            let answer: SaveAnswer = json_of(&response)?;
            if answer.outcomes.len() != chunk.len() {
                return Err(TransportError::Rejected(
                    "the server answered a different number of outcomes".to_string(),
                ));
            }
            if let Some(failed) = answer.outcomes.iter().find(|o| o.status == "error") {
                return Err(TransportError::Rejected(format!(
                    "the server refused a key wrap ({})",
                    clean(&failed.code, 64)
                )));
            }
        }
        Ok(())
    }

    fn wraps_for(&self, recipient: &DeviceId) -> Result<Vec<KeyWrap>, TransportError> {
        let prefix = format!("wrap.{}.", recipient.as_str());
        let mut out = Vec::new();
        let mut since = String::from("0");
        for _ in 0..MAX_PAGES {
            let path = self.zone_path(&format!("/changes?since={since}&limit=200"));
            let response = match self.get(Route::Wraps, &path) {
                Ok(response) => response,
                // The zone does not exist yet: nobody has wrapped anything.
                Err(TransportError::Refused {
                    code: RefusalCode::Other(code),
                    ..
                }) if code == "zone_missing" => return Ok(out),
                Err(other) => return Err(other),
            };
            let page: ChangesPage = json_of(&response)?;
            for record in page.records {
                if record.kind != WRAP_TYPE
                    || record.deleted_at.is_some()
                    || !record.name.starts_with(&prefix)
                {
                    continue;
                }
                let Some(bytes) = record.enc.as_deref().and_then(base64_decode) else {
                    continue;
                };
                let Ok(wrap) = serde_json::from_slice::<KeyWrap>(&bytes) else {
                    continue;
                };
                // The name is the server's; the wrap's own recipient is what the issuer signed.
                if wrap.recipient == *recipient {
                    out.push(wrap);
                }
            }
            if !page.more_coming {
                return Ok(out);
            }
            let advances = !page.new_token.is_empty()
                && page.new_token.len() <= 15
                && page.new_token.bytes().all(|c| c.is_ascii_digit())
                && page.new_token != since;
            if !advances {
                return Err(TransportError::Rejected(
                    "the wrap feed does not advance".to_string(),
                ));
            }
            since = page.new_token;
        }
        Err(TransportError::Rejected(
            "too many pages of wraps".to_string(),
        ))
    }
}

// ---- wire shapes (the worker's JSON; unknown members are ignored) -------------------------------------------------

#[derive(Deserialize)]
struct RosterPage {
    entries: Vec<RosterEntry>,
    #[serde(default)]
    more: bool,
}

#[derive(Serialize)]
struct EntryBody<'a> {
    entry: &'a RosterEntry,
}

#[derive(Deserialize)]
struct AppendAnswer {
    outcome: String,
}

#[derive(Serialize)]
struct PushBody<'a> {
    ops: &'a [PushItem],
}

#[derive(Deserialize)]
struct PushAnswer {
    outcomes: Vec<WireOutcome>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum WireOutcome {
    Accepted {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Duplicate {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Rejected {
        permanent: bool,
        code: String,
        #[serde(default)]
        message: String,
    },
}

#[derive(Serialize)]
struct CheckpointBody<'a> {
    checkpoint: &'a SignedCheckpoint,
}

#[derive(Deserialize)]
struct CheckpointList {
    checkpoints: Vec<SignedCheckpoint>,
}

#[derive(Serialize)]
struct SaveRecord {
    name: String,
    #[serde(rename = "type")]
    kind: &'static str,
    updated_at: u64,
    enc: String,
}

#[derive(Serialize)]
struct SaveBody {
    policy: &'static str,
    records: Vec<SaveRecord>,
}

#[derive(Deserialize)]
struct SaveAnswer {
    outcomes: Vec<SaveOutcome>,
}

#[derive(Deserialize)]
struct SaveOutcome {
    status: String,
    #[serde(default)]
    code: String,
}

#[derive(Deserialize)]
struct ChangesPage {
    records: Vec<ChangeRecord>,
    new_token: String,
    #[serde(default)]
    more_coming: bool,
}

#[derive(Deserialize)]
struct ChangeRecord {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    deleted_at: Option<u64>,
    #[serde(default)]
    enc: Option<String>,
}

fn outcome_of(wire: WireOutcome) -> PushOutcome {
    match wire {
        WireOutcome::Accepted { server_seq, link } => PushOutcome::Accepted { server_seq, link },
        WireOutcome::Duplicate { server_seq, link } => PushOutcome::Duplicate { server_seq, link },
        WireOutcome::Rejected {
            permanent,
            code,
            message,
        } => PushOutcome::Rejected {
            permanent,
            code: refusal_from_worker(Route::Push, &code),
            reason: clean(&message, MAX_TEXT_CHARS),
        },
    }
}

/// What a push reports for operations that were not sent because an earlier request of the same push was refused.
fn not_sent() -> PushOutcome {
    PushOutcome::Rejected {
        permanent: false,
        code: RefusalCode::SeqTaken,
        reason: "not sent: an earlier operation of this push was not accepted".to_string(),
    }
}

/// The end index of each request a push is cut into: at most `max_ops` operations and `max_bytes` of ciphertext
/// each (one operation always fits alone: the worker's per-operation limit is below its per-push one).
pub fn push_chunks(items: &[PushItem], max_ops: usize, max_bytes: usize) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut count = 0usize;
    let mut bytes = 0usize;
    for (index, item) in items.iter().enumerate() {
        let size = item.op.ciphertext.len();
        if count > 0 && (count >= max_ops || bytes.saturating_add(size) > max_bytes) {
            ends.push(index);
            count = 0;
            bytes = 0;
        }
        count += 1;
        bytes = bytes.saturating_add(size);
    }
    if count > 0 {
        ends.push(items.len());
    }
    ends
}

/// `wrap.<recipient>.<collection>.<epoch>`: the v1 record name of a key wrap (at most 128 characters).
fn wrap_name(recipient: &str, collection: &str, epoch: u64) -> Result<String, TransportError> {
    let name = format!("wrap.{recipient}.{collection}.{epoch}");
    if name.len() > 128 {
        return Err(TransportError::Rejected(
            "a key wrap's record name would be over 128 characters".to_string(),
        ));
    }
    Ok(name)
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

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Printable text only, cut to `max` characters: the server's words are shown, never trusted.
fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn json_of<T: DeserializeOwned>(response: &Response) -> Result<T, TransportError> {
    serde_json::from_slice(&response.body).map_err(|_| {
        TransportError::Rejected(
            "the server's answer is not the JSON this client expects".to_string(),
        )
    })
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

/// The worker's `{"error":{"code","message"}}`, both cut and cleaned. Empty strings when the body is not that.
fn error_body(body: &[u8]) -> (String, String) {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return (String::new(), String::new());
    };
    let field = |name: &str, max: usize| {
        value
            .get("error")
            .and_then(|e| e.get(name))
            .and_then(Value::as_str)
            .map(|s| clean(s, max))
            .unwrap_or_default()
    };
    (field("code", 64), field("message", MAX_TEXT_CHARS))
}

/// The one table from an HTTP status and error body to a [`TransportError`]. Pure: it reads no clock and opens no
/// socket.
pub fn error_for_status(
    route: Route,
    status: u16,
    body: &[u8],
    retry_after: Option<Duration>,
) -> TransportError {
    let (code, message) = error_body(body);
    match status {
        429 | 500..=599 => TransportError::Unavailable {
            retry_after_ms: retry_after.map(millis),
        },
        401 | 403 => TransportError::Refused {
            code: RefusalCode::Auth(status),
            message,
        },
        404 | 409 | 410 | 422 => TransportError::Refused {
            code: refusal_from_worker(route, &code),
            message,
        },
        _ => TransportError::Rejected(format!("HTTP {status}: {code}")),
    }
}

// ---- base64 (the v1 record store carries `enc` as padded standard base64) ----------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn sextet(n: u32) -> char {
    let index = usize::try_from(n & 63).unwrap_or(0);
    B64.get(index).map_or('=', |c| char::from(*c))
}

/// Standard base64 with padding (RFC 4648 section 4).
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk.first().copied().unwrap_or(0));
        let b1 = chunk.get(1).copied();
        let b2 = chunk.get(2).copied();
        let n = (b0 << 16) | (u32::from(b1.unwrap_or(0)) << 8) | u32::from(b2.unwrap_or(0));
        out.push(sextet(n >> 18));
        out.push(sextet(n >> 12));
        out.push(if b1.is_some() { sextet(n >> 6) } else { '=' });
        out.push(if b2.is_some() { sextet(n) } else { '=' });
    }
    out
}

/// Strict standard base64: padded, no whitespace, padding only at the end. `None` otherwise.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let groups = bytes.len() / 4;
    for (index, group) in bytes.chunks(4).enumerate() {
        let last = index + 1 == groups;
        let mut n: u32 = 0;
        let mut pad = 0usize;
        for (position, c) in group.iter().enumerate() {
            let value = match *c {
                b'A'..=b'Z' => u32::from(*c - b'A'),
                b'a'..=b'z' => u32::from(*c - b'a') + 26,
                b'0'..=b'9' => u32::from(*c - b'0') + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if last && position >= 2 => {
                    pad += 1;
                    0
                }
                _ => return None,
            };
            if pad > 0 && *c != b'=' {
                return None;
            }
            n = (n << 6) | value;
        }
        out.push(u8::try_from((n >> 16) & 0xff).ok()?);
        if pad < 2 {
            out.push(u8::try_from((n >> 8) & 0xff).ok()?);
        }
        if pad < 1 {
            out.push(u8::try_from(n & 0xff).ok()?);
        }
    }
    Some(out)
}
