//! The requests the extension may make, and the one place a fill is decided.
//!
//! Request: `{ "v": 1, "id": "<1-64 printable ASCII>", "method": "...", "params": { ... } }`.
//! Reply: `{ "v": 1, "id": ..., "ok": true, "result": ... }` or
//! `{ "v": 1, "id": ..., "ok": false, "error": { "code": "...", "reason"?: "..." } }`.
//! Unknown fields are refused, in the request and in every params object.
//!
//! **Signed requests.** The extension sends `hello` and `pair` as they are. Everything else travels inside
//! `signed {key, body, signature}`, where `body` is the JSON text `{method, params, counter}`. The engine checks the
//! key, the signature and the counter first; a host that cannot ask passes nothing on. A `fill` also carries the
//! `token` of a `gesture {page, item_id}` made for a click in the pop-up. Every signed request of an unlocked
//! extension also carries its `session` among the params.
//!
//! | method | params | result |
//! | --- | --- | --- |
//! | `hello` | none | host name, protocol, the browser and extension id the host admitted |
//! | `pair` | `key` | `{ state: "paired" or "pending", code }` |
//! | `gesture` | page, `item_id` | `{ token, expires_in }` |
//! | `popup.*` | as the engine's `popup` module lists | the window command's answer |
//! | `status` | none | `exists`, `unlocked` |
//! | `matches` | page | `items`: `{ id, title, username }` of the logins the matcher offers for the page |
//! | `fill` | page, `item_id` | `{ username, password }` of one item the matcher offers for the page |
//! | `totp` | page, `item_id` | `{ code, valid_for_seconds, period }` of one login the matcher offers for the page |
//! | `generate` | `length`?, `lower`?, `upper`?, `digits`?, `symbols`?, `allowed_symbols`? | `{ value }`, kept in the vault's generated history |
//! | `profiles` | page, `kind`: `card` or `identity` | `items`: `{ id, title, label, address }` to pick from |
//! | `profile_fill` | page, `kind`, `item_id`, `address`?, `cvc`? | the form fields of the one the person picked |
//! | `capture` | page, `username`, `password`, `title`?, `item_id`? | `{ queued: true }` |
//! | `lockdown` | none | `{ locked, agent_sessions, epoch }`, exactly the engine's three fields |
//!
//! *page* is `origin`, `top_origin` and `frame_id`, all taken by the extension from the browser, never from the page.
//! Only the top frame is served: `frame_id` must be 0 and `origin` must equal `top_origin`. A cross-origin frame, a
//! sub-frame, an `http` page, a look-alike or mixed-script host, an IP literal, a userinfo origin: refused.
//!
//! `lockdown` asks the engine whether an agent session is active, on the service the manifests name (see
//! [`crate::upstream::LockdownTarget`]). It fails closed: with no target configured, an engine that cannot be reached
//! or verified, an engine error, or an answer that is not exactly `locked` (bool), `agent_sessions` (u32) and `epoch`
//! (an integer below 2^53) with `locked` agreeing with `agent_sessions > 0`, the reply is `ok` with
//! `{ locked: true, agent_sessions: 0, epoch: 0 }`. It is never `locked: false` unless the engine said so, whole.
//!
//! `capture` never writes the vault. It asks the engine to queue a pending login, which the owner confirms in the
//! app. With an `item_id` it proposes an update of that item, which must be one the matcher offers for the page; the
//! engine still shows the owner the change and never overwrites silently.
use rightkit_password_vault::{MatchPolicy, Refusal, WebBinding, WebOrigin};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::frame::MAX_OUTBOUND_BYTES;
use crate::identity::{Browser, Caller};
use crate::upstream::{Gate, LockdownProbe, Upstream, UpstreamError, AUTHORIZE, PAIR};
use crate::PROTOCOL_VERSION;

/// The most items one `matches` reply lists.
const MAX_MATCHES: usize = 50;
const MAX_REQUEST_ID: usize = 64;
const MAX_ITEM_ID: usize = 128;
const MAX_USERNAME_CHARS: usize = 256;
const MAX_TITLE_CHARS: usize = 300;
const MAX_PASSWORD_BYTES: usize = 1024;
/// The largest epoch a browser can hold exactly (2^53 - 1).
const MAX_SAFE_EPOCH: u64 = (1 << 53) - 1;

/// The fixed error codes. Nothing else ever reaches the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    BadRequest,
    UnsupportedVersion,
    UnknownMethod,
    /// Not the top frame, or the frame's origin is not the top origin.
    FrameRefused,
    /// The page origin is not one the matcher accepts. The reason is a stable matcher name.
    OriginRefused(Refusal),
    /// No item the matcher offers for this page has that id. Also the answer for an id that does not exist.
    NoMatch,
    /// The item has no password to fill.
    NoSecret,
    /// The owner is being asked in the app. The extension asks again with the same request.
    ApprovalPending,
    /// The owner refused this fill.
    Denied,
    Locked,
    NoVault,
    /// The request was not signed.
    SignatureRequired,
    /// The signing key is not paired with the app.
    Unpaired,
    /// A fill without a fresh click of its own.
    NoGesture,
    /// The login picked for an update was not offered for this sign-in, or the offer is over.
    NotOffered,
    /// The login changed after it was offered.
    Conflict,
    /// An agent is at work, so the browser gets nothing.
    AgentActive,
    EngineUnavailable,
    EngineRefused,
    EngineIdentity,
    ResponseTooLarge,
    Internal,
}

impl Code {
    pub const fn as_str(self) -> &'static str {
        match self {
            Code::BadRequest => "bad_request",
            Code::UnsupportedVersion => "unsupported_version",
            Code::UnknownMethod => "unknown_method",
            Code::FrameRefused => "frame_refused",
            Code::OriginRefused(_) => "origin_refused",
            Code::NoMatch => "no_match",
            Code::NoSecret => "no_secret",
            Code::ApprovalPending => "approval_pending",
            Code::Denied => "denied",
            Code::Locked => "locked",
            Code::NoVault => "no_vault",
            Code::SignatureRequired => "signature_required",
            Code::Unpaired => "unpaired",
            Code::NoGesture => "no_gesture",
            Code::NotOffered => "not_offered",
            Code::Conflict => "conflict",
            Code::AgentActive => "agent_active",
            Code::EngineUnavailable => "engine_unavailable",
            Code::EngineRefused => "engine_refused",
            Code::EngineIdentity => "engine_identity",
            Code::ResponseTooLarge => "response_too_large",
            Code::Internal => "internal",
        }
    }
}

impl From<UpstreamError> for Code {
    fn from(error: UpstreamError) -> Code {
        match error {
            UpstreamError::Locked => Code::Locked,
            UpstreamError::NoMatch => Code::NoMatch,
            UpstreamError::NoSecret => Code::NoSecret,
            UpstreamError::ApprovalPending => Code::ApprovalPending,
            UpstreamError::Denied => Code::Denied,
            UpstreamError::NoVault => Code::NoVault,
            UpstreamError::Unpaired => Code::Unpaired,
            UpstreamError::NoGesture => Code::NoGesture,
            UpstreamError::NotOffered => Code::NotOffered,
            UpstreamError::Conflict => Code::Conflict,
            UpstreamError::AgentActive => Code::AgentActive,
            UpstreamError::Unavailable => Code::EngineUnavailable,
            UpstreamError::Refused => Code::EngineRefused,
            UpstreamError::Identity => Code::EngineIdentity,
            UpstreamError::Invalid | UpstreamError::Internal => Code::Internal,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    v: u32,
    /// Present on every request; the answer echoes the request id the host reads from the raw frame.
    #[serde(rename = "id")]
    _id: String,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MatchesParams {
    origin: String,
    top_origin: String,
    frame_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FillParams {
    origin: String,
    top_origin: String,
    frame_id: u64,
    item_id: String,
}

/// What a site's password rules may set. Absent means the engine's own default.
#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
struct GenerateParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    length: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lower: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upper: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    digits: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    symbols: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allowed_symbols: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ProfileKind {
    Card,
    Identity,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfilesParams {
    origin: String,
    top_origin: String,
    frame_id: u64,
    kind: ProfileKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileFillParams {
    origin: String,
    top_origin: String,
    frame_id: u64,
    kind: ProfileKind,
    item_id: String,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    cvc: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureParams {
    origin: String,
    top_origin: String,
    frame_id: u64,
    username: String,
    password: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    item_id: Option<String>,
}

/// The page, as the matcher sees it: top frame only, strict policy (https, no loopback, no IP literals).
fn page_origin(origin: &str, top_origin: &str, frame_id: u64) -> Result<WebOrigin, Code> {
    if frame_id != 0 {
        return Err(Code::FrameRefused);
    }
    let policy = MatchPolicy::default();
    let page = WebOrigin::parse(origin, &policy).map_err(Code::OriginRefused)?;
    let top = WebOrigin::parse(top_origin, &policy).map_err(Code::OriginRefused)?;
    if page != top {
        return Err(Code::FrameRefused);
    }
    // An origin, not a URL: no path, query or fragment rides along.
    let bare = origin.strip_suffix('/').unwrap_or(origin);
    if !bare.eq_ignore_ascii_case(&page.to_string()) {
        return Err(Code::OriginRefused(Refusal::Malformed));
    }
    Ok(page)
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_REQUEST_ID && id.bytes().all(|b| b.is_ascii_graphic())
}

fn valid_item_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ITEM_ID && id.bytes().all(|b| b.is_ascii_graphic())
}

fn clean_text(text: &str, max_chars: usize) -> bool {
    text.chars().count() <= max_chars && !text.chars().any(char::is_control)
}

fn no_params(params: &Value) -> Result<(), Code> {
    match params {
        Value::Null => Ok(()),
        Value::Object(map) if map.is_empty() => Ok(()),
        _ => Err(Code::BadRequest),
    }
}

fn parse_params<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, Code> {
    serde_json::from_value(params).map_err(|_| Code::BadRequest)
}

/// A card's form fields; the security code is last, so a fill without it takes the others.
const CARD_FIELDS: [&str; 5] = ["holder", "number", "expiry_month", "expiry_year", "cvc"];
const IDENTITY_FIELDS: [&str; 9] = [
    "full_name",
    "email",
    "phone",
    "line1",
    "line2",
    "city",
    "region",
    "postal_code",
    "country",
];

/// A text the engine must have given.
fn answer_text<'a>(answer: &'a Value, name: &str) -> Result<&'a str, Code> {
    answer
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(Code::Internal)
}

/// The named texts of an answer and nothing else; one that is missing or not text is null.
fn pick(answer: &Value, names: &[&str]) -> Value {
    let text = |name: &str| answer.get(name).filter(|v| v.is_string()).cloned();
    Value::Object(
        names
            .iter()
            .map(|name| ((*name).to_string(), text(name).unwrap_or(Value::Null)))
            .collect(),
    )
}

/// One login the matcher offers for the page.
struct Offered {
    id: String,
    title: String,
    username: String,
}

/// The host: one admitted caller, one engine.
pub struct Host<U: Upstream> {
    host_name: String,
    upstream: U,
    caller: Caller,
    lockdown: Option<Box<dyn LockdownProbe>>,
    gate: Option<Box<dyn Gate>>,
    /// The extension session of the signed request being answered. It goes with every call made for it.
    session: std::sync::Mutex<Option<Zeroizing<String>>>,
}

/// The signed text, as far as the host reads it. The engine has already checked it, counter included.
#[derive(Deserialize)]
struct Signed {
    method: String,
    #[serde(default)]
    params: Value,
}

/// The lockdown answer when the engine's own cannot be had: locked, with nothing claimed about agents or epochs.
fn locked_reply() -> Value {
    json!({ "locked": true, "agent_sessions": 0, "epoch": 0 })
}

/// The engine's lockdown answer, only if it is exactly the three fields and they agree; rebuilt, never passed through.
fn lockdown_answer(answer: &Value) -> Option<Value> {
    let map = answer.as_object()?;
    if map.len() != 3 {
        return None;
    }
    let locked = map.get("locked")?.as_bool()?;
    let sessions = map.get("agent_sessions")?.as_u64()?;
    let epoch = map.get("epoch")?.as_u64()?;
    if u32::try_from(sessions).is_err() || epoch > MAX_SAFE_EPOCH || locked != (sessions > 0) {
        return None;
    }
    Some(json!({ "locked": locked, "agent_sessions": sessions, "epoch": epoch }))
}

impl<U: Upstream> Host<U> {
    /// A host with no lockdown question configured: `lockdown` answers locked.
    pub fn new(host_name: impl Into<String>, upstream: U, caller: Caller) -> Host<U> {
        Host {
            host_name: host_name.into(),
            upstream,
            caller,
            lockdown: None,
            gate: None,
            session: Default::default(),
        }
    }

    /// Give the host the means to check a signed request. Without it only `hello` is answered.
    pub fn with_gate(mut self, gate: Box<dyn Gate>) -> Host<U> {
        self.gate = Some(gate);
        self
    }

    /// One call to the engine for the request being answered.
    fn ask(&self, method: &str, mut params: Value) -> Result<Value, UpstreamError> {
        let session = self.session.lock().map_err(|_| UpstreamError::Internal)?;
        if let (Some(session), Some(map)) = (session.as_ref(), params.as_object_mut()) {
            map.insert("session".into(), Value::String(session.to_string()));
        }
        self.upstream.call(method, params)
    }

    fn gate(&self, method: &str, params: Value) -> Result<Value, Code> {
        let gate = self.gate.as_ref().ok_or(Code::EngineUnavailable)?;
        Ok(gate.ask_gate(method, params)?)
    }

    /// Give the host the means to ask the engine the lockdown question.
    pub fn with_lockdown(mut self, probe: Box<dyn LockdownProbe>) -> Host<U> {
        self.lockdown = Some(probe);
        self
    }

    fn lockdown(&self) -> Value {
        self.lockdown
            .as_ref()
            .and_then(|probe| probe.ask().ok())
            .and_then(|answer| lockdown_answer(&answer))
            .unwrap_or_else(locked_reply)
    }

    /// Answer one request frame with one reply frame's bytes. Never panics and never fails: a request that cannot be
    /// read gets a `bad_request` reply with a null id.
    pub fn handle(&self, frame: &[u8]) -> Zeroizing<Vec<u8>> {
        let Ok(value) = serde_json::from_slice::<Value>(frame) else {
            return reply(None, Err(Code::BadRequest));
        };
        let Some(id) = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| valid_request_id(id))
            .map(str::to_string)
        else {
            return reply(None, Err(Code::BadRequest));
        };
        let outcome = serde_json::from_value::<Envelope>(value)
            .map_err(|_| Code::BadRequest)
            .and_then(|envelope| self.dispatch(envelope));
        reply(Some(&id), outcome)
    }

    fn dispatch(&self, envelope: Envelope) -> Result<Value, Code> {
        if envelope.v != PROTOCOL_VERSION {
            return Err(Code::UnsupportedVersion);
        }
        match envelope.method.as_str() {
            "hello" => {
                no_params(&envelope.params)?;
                Ok(json!({
                    "host": self.host_name,
                    "protocol": PROTOCOL_VERSION,
                    "browser": match self.caller.browser {
                        Browser::Chromium => "chromium",
                        Browser::Firefox => "firefox",
                    },
                    "extension_id": self.caller.extension_id,
                }))
            }
            "pair" => {
                let answer = self.gate(PAIR, envelope.params)?;
                Ok(pick(&answer, &["state", "code"]))
            }
            "signed" => self.signed(envelope.params),
            _ => Err(Code::SignatureRequired),
        }
    }

    /// A request the engine vouches for: checked there first, then served here.
    fn signed(&self, mut envelope: Value) -> Result<Value, Code> {
        let body = envelope
            .get("body")
            .and_then(Value::as_str)
            .ok_or(Code::BadRequest)?;
        let Signed { method, mut params } =
            serde_json::from_str(body).map_err(|_| Code::BadRequest)?;
        // What this host itself knows of who started it, over anything the caller put there.
        if let Some(map) = envelope.as_object_mut() {
            let browser = match self.caller.browser {
                Browser::Chromium => "chromium",
                Browser::Firefox => "firefox",
            };
            map.insert("browser".into(), Value::from(browser));
            map.insert(
                "extension".into(),
                Value::from(self.caller.extension_id.as_str()),
            );
        }
        let verdict = self.gate(AUTHORIZE, envelope)?;
        if method == "gesture" {
            let token = answer_text(&verdict, "token")?;
            let expires_in = verdict
                .get("expires_in")
                .and_then(Value::as_u64)
                .ok_or(Code::Internal)?;
            return Ok(json!({ "token": token, "expires_in": expires_in }));
        }
        // The pop-up's requests are answered by the engine itself, which names what they may reach.
        if method.starts_with("popup.") {
            return verdict.get("result").cloned().ok_or(Code::UnknownMethod);
        }
        if method == "fill" {
            // Spent by the engine; the fill itself takes the page and the item.
            if let Some(map) = params.as_object_mut() {
                map.remove("token");
                map.remove("document_id");
            }
        }
        // Checked with the rest of the signed text; it is not one of the request's own parameters.
        let session = params
            .as_object_mut()
            .and_then(|map| map.remove("session"))
            .and_then(|value| value.as_str().map(|s| Zeroizing::new(s.to_string())));
        *self.session.lock().map_err(|_| Code::Internal)? = session;
        self.serve(&method, params)
    }

    fn serve(&self, method: &str, params: Value) -> Result<Value, Code> {
        match method {
            "status" => {
                no_params(&params)?;
                let status = self.ask("vault.status", json!({}))?;
                let flag = |name: &str| status.get(name).and_then(Value::as_bool).unwrap_or(false);
                let mut answer = json!({ "exists": flag("exists"), "unlocked": flag("unlocked") });
                // Only whether the device unlock is set up and can be used now; an app that does not say adds nothing.
                if let Some(state) = status.pointer("/device_unlock/state") {
                    answer["device_unlock_ready"] = json!(state == "enrolled");
                }
                Ok(answer)
            }
            "matches" => {
                let p: MatchesParams = parse_params(params)?;
                let page = page_origin(&p.origin, &p.top_origin, p.frame_id)?;
                let items: Vec<Value> = self
                    .offered(&page)?
                    .into_iter()
                    .map(|o| json!({ "id": o.id, "title": o.title, "username": o.username }))
                    .collect();
                Ok(json!({ "items": items }))
            }
            "lockdown" => {
                no_params(&params)?;
                Ok(self.lockdown())
            }
            "fill" => self.fill(parse_params(params)?),
            "capture" => self.capture(parse_params(params)?),
            "totp" => self.totp(parse_params(params)?),
            "generate" => {
                let p: GenerateParams = match params {
                    Value::Null => GenerateParams::default(),
                    params => parse_params(params)?,
                };
                let params = serde_json::to_value(p).map_err(|_| Code::Internal)?;
                let made = self.ask("vault.generate", params)?;
                Ok(json!({ "value": answer_text(&made, "value")? }))
            }
            "profiles" => self.profiles(parse_params(params)?),
            "profile_fill" => self.profile_fill(parse_params(params)?),
            _ => Err(Code::UnknownMethod),
        }
    }

    /// The logins that fill on `page`: what the engine's matcher returned, kept only if the strict matcher, run here
    /// from the item's own saved origins, agrees. The saved origin is the first, the rest are the owner's aliases. An
    /// item whose origins the matcher cannot build is dropped, never guessed at.
    fn offered(&self, page: &WebOrigin) -> Result<Vec<Offered>, Code> {
        let page_text = page.to_string();
        let result = self.ask("vault.matches", json!({ "url": page_text }))?;
        let items = result
            .get("items")
            .and_then(Value::as_array)
            .ok_or(Code::Internal)?;
        let policy = MatchPolicy::default();
        let mut offered = Vec::new();
        for item in items {
            if offered.len() >= MAX_MATCHES {
                break;
            }
            if item.get("kind").and_then(Value::as_str) != Some("login") {
                continue;
            }
            let Some(id) = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| valid_item_id(id))
            else {
                continue;
            };
            let origins: Vec<&str> = item
                .get("origins")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let Some((saved, aliases)) = origins.split_first() else {
                continue;
            };
            let Ok(binding) = WebBinding::new(saved, aliases, &policy) else {
                continue;
            };
            if !binding.decide(&page_text, &policy).is_fill() {
                continue;
            }
            let text = |name: &str| {
                item.get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            offered.push(Offered {
                id: id.to_string(),
                title: text("title"),
                username: text("username"),
            });
        }
        Ok(offered)
    }

    fn fill(&self, p: FillParams) -> Result<Value, Code> {
        let page = page_origin(&p.origin, &p.top_origin, p.frame_id)?;
        if !valid_item_id(&p.item_id) {
            return Err(Code::BadRequest);
        }
        let item = self
            .offered(&page)?
            .into_iter()
            .find(|o| o.id == p.item_id)
            .ok_or(Code::NoMatch)?;
        let revealed = self.ask(
            "vault.reveal",
            json!({ "id": item.id, "field": "password", "url": page.to_string() }),
        )?;
        let password = revealed
            .get("value")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(Code::NoSecret)?;
        Ok(json!({ "username": item.username, "password": password }))
    }

    fn totp(&self, p: FillParams) -> Result<Value, Code> {
        let page = page_origin(&p.origin, &p.top_origin, p.frame_id)?;
        if !valid_item_id(&p.item_id) {
            return Err(Code::BadRequest);
        }
        if !self.offered(&page)?.iter().any(|o| o.id == p.item_id) {
            return Err(Code::NoMatch);
        }
        let code = self.ask(
            "vault.totp",
            json!({ "id": p.item_id, "url": page.to_string() }),
        )?;
        let number = |name: &str| code.get(name).and_then(Value::as_u64).ok_or(Code::Internal);
        Ok(json!({
            "code": answer_text(&code, "code")?,
            "valid_for_seconds": number("valid_for_seconds")?,
            "period": number("period")?,
        }))
    }

    /// The cards or identities to pick from: names, a card's last four digits and an address's city and country, never a value.
    fn profiles(&self, p: ProfilesParams) -> Result<Value, Code> {
        let page = page_origin(&p.origin, &p.top_origin, p.frame_id)?;
        let answer = self.ask(
            "vault.fill.list",
            json!({ "url": page.to_string(), "kind": p.kind }),
        )?;
        let items: Vec<Value> = answer
            .get("items")
            .and_then(Value::as_array)
            .ok_or(Code::Internal)?
            .iter()
            .filter(|item| {
                item.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(valid_item_id)
            })
            .take(MAX_MATCHES)
            .map(|item| pick(item, &["id", "title", "label", "address"]))
            .collect();
        Ok(json!({ "items": items }))
    }

    /// The fields of the one the person picked, rebuilt field by field: nothing else the engine said passes.
    fn profile_fill(&self, p: ProfileFillParams) -> Result<Value, Code> {
        let page = page_origin(&p.origin, &p.top_origin, p.frame_id)?;
        let card = p.kind == ProfileKind::Card;
        let address_ok = p.address.as_deref().is_none_or(valid_item_id);
        if !valid_item_id(&p.item_id)
            || !address_ok
            || (card && p.address.is_some())
            || (!card && p.cvc)
        {
            return Err(Code::BadRequest);
        }
        let answer = self.ask(
            "vault.fill.reveal",
            json!({ "url": page.to_string(), "kind": p.kind, "id": p.item_id, "address": p.address,
                "cvc": p.cvc }),
        )?;
        let fields: &[&str] = match (card, p.cvc) {
            (true, false) => &CARD_FIELDS[..4],
            (true, true) => &CARD_FIELDS,
            _ => &IDENTITY_FIELDS,
        };
        if card {
            answer_text(&answer, "number").map_err(|_| Code::NoSecret)?;
        }
        Ok(pick(&answer, fields))
    }

    fn capture(&self, p: CaptureParams) -> Result<Value, Code> {
        let page = page_origin(&p.origin, &p.top_origin, p.frame_id)?;
        let password = Zeroizing::new(p.password);
        let title = p.title.unwrap_or_else(|| page.host().to_string());
        if !clean_text(&p.username, MAX_USERNAME_CHARS)
            || !clean_text(&title, MAX_TITLE_CHARS)
            || title.trim().is_empty()
            || password.is_empty()
            || password.len() > MAX_PASSWORD_BYTES
            || password.contains('\0')
        {
            return Err(Code::BadRequest);
        }
        if let Some(id) = &p.item_id {
            if !valid_item_id(id) {
                return Err(Code::BadRequest);
            }
            // An update may name only an item the matcher offers for this page.
            if !self.offered(&page)?.iter().any(|o| o.id == *id) {
                return Err(Code::NoMatch);
            }
        }
        let mut params = json!({
            "origin": page.to_string(),
            "username": p.username,
            "password": password.as_str(),
            "title": title,
        });
        if let (Some(id), Some(map)) = (&p.item_id, params.as_object_mut()) {
            map.insert("item_id".to_string(), Value::String(id.clone()));
        }
        self.ask("vault.capture", params)?;
        Ok(json!({ "queued": true }))
    }
}

fn error_body(id: Option<&str>, code: Code) -> Value {
    let mut error = json!({ "code": code.as_str() });
    if let (Code::OriginRefused(reason), Some(map)) = (code, error.as_object_mut()) {
        map.insert(
            "reason".to_string(),
            Value::String(reason.as_str().to_string()),
        );
    }
    json!({ "v": PROTOCOL_VERSION, "id": id, "ok": false, "error": error })
}

fn reply(id: Option<&str>, outcome: Result<Value, Code>) -> Zeroizing<Vec<u8>> {
    let body = match outcome {
        Ok(result) => json!({ "v": PROTOCOL_VERSION, "id": id, "ok": true, "result": result }),
        Err(code) => error_body(id, code),
    };
    let bytes = Zeroizing::new(serde_json::to_vec(&body).unwrap_or_default());
    drop(body);
    if !bytes.is_empty() && bytes.len() <= MAX_OUTBOUND_BYTES {
        return bytes;
    }
    let code = if bytes.is_empty() {
        Code::Internal
    } else {
        Code::ResponseTooLarge
    };
    Zeroizing::new(serde_json::to_vec(&error_body(id, code)).unwrap_or_default())
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
