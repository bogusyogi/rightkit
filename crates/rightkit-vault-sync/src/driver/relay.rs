//! The pairing relay of the sync worker (`/v2/pair/{slot}`): a mailbox of opaque messages two devices use to pair
//! without carrying text between them. The worker cannot read, reorder or add a message; the six-digit code the person
//! compares is what makes pairing safe, not this transport.
//!
//! ```text
//!   POST   /v2/pair/{slot}                 approver, Bearer sync token, {secretHash}      open the slot
//!   POST   /v2/pair/{slot}/messages        {from, kind, body}                              -> 201 {n}
//!   GET    /v2/pair/{slot}/messages?after  -> {messages: [{n, from, kind, body}], expiresAt}
//! ```
//!
//! The approver authenticates with its sync token (`Authorization: Bearer`) and is `from: "approver"`; the new device
//! with the invitation secret (`Authorization: Pair <secret>`) and is `from: "new"`. Each side reads only the other
//! side's messages. The slot id and the secret are 16 random bytes in lower-case hex; the worker stores
//! SHA-256(secret bytes). The invitation text is `RPI1~<account>~<slot>~<secret>` (`parseInvitation` in
//! `web/src/enroll/types.ts`). The HTTP client is the one `HttpSyncServer` builds: one worker host, HTTPS only, no
//! redirects.
use crate::http::DeviceSession;
use rightkit_http::{Client, ClientConfig, Request};
use serde_json::{json, Value};

use super::header::hex_array;
use super::{refuse, JobError};

pub const REQUEST: &str = "request";
pub const OFFER: &str = "offer";
pub const REVEAL: &str = "reveal";
pub const DRAFT: &str = "draft";
pub const COUNTERSIGNATURE: &str = "countersignature";
pub const BUNDLE: &str = "bundle";
const KINDS: [&str; 6] = [REQUEST, OFFER, REVEAL, DRAFT, COUNTERSIGNATURE, BUNDLE];

/// The longest message body the worker takes (`PAIR_MAX_BODY_CHARS`).
const MAX_BODY_CHARS: usize = 512 * 1024;
/// The most messages one slot holds (`PAIR_MAX_MESSAGES`).
const MAX_MESSAGES: usize = 8;
/// Eight bodies at the longest, with their framing.
const MAX_ANSWER_BYTES: usize = MAX_MESSAGES * MAX_BODY_CHARS + 64 * 1024;
const INVITATION_TAG: &str = "RPI1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The device being added.
    New,
    /// The device that approves it.
    Approver,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::New => "new",
            Role::Approver => "approver",
        }
    }

    fn other(self) -> Role {
        match self {
            Role::New => Role::Approver,
            Role::Approver => Role::New,
        }
    }
}

/// How a side proves it may use the slot.
pub enum Credential {
    /// The invitation secret (32 hex characters).
    Pair(String),
    /// The device session for bearer auth, with bounded 1x retry on `401 device_token_needed`.
    Bearer(Box<DeviceSession>),
}

pub enum RelayError {
    /// The network or the worker is not reachable, or asked to slow down.
    Unavailable,
    /// The slot is unknown or past its ten minutes.
    Expired,
    /// The secret or the token was not accepted.
    Auth,
    /// The worker refused the request; its error code, cleaned.
    Refused(String),
    /// The worker answered with something this client does not accept.
    Malformed(&'static str),
}

impl RelayError {
    pub fn into_job(self) -> JobError {
        match self {
            RelayError::Unavailable => refuse(
                "relay_unavailable",
                "the pairing relay could not be reached; try again in a moment",
            ),
            RelayError::Expired => refuse(
                "pairing_expired",
                "the pairing took too long or was closed: start again",
            ),
            RelayError::Auth => refuse(
                "auth",
                "the sync server did not accept the pairing secret or this device's sync token",
            ),
            RelayError::Refused(code) => refuse(
                "relay_refused",
                format!("the pairing relay refused it: {code}"),
            ),
            RelayError::Malformed(why) => refuse("relay_invalid", why),
        }
    }
}

/// A message from the other side, in the order the worker numbered it.
pub struct Message {
    pub n: u64,
    pub kind: String,
    pub body: String,
}

pub struct Relay {
    client: Client,
    base: String,
    slot: String,
    role: Role,
    credential: Credential,
}

/// A bare DNS name: no scheme, port, path or user info (the same rule `HttpSyncServer` applies).
pub fn checked_host(host: &str) -> Result<String, &'static str> {
    let ok = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        && !host.starts_with(['.', '-'])
        && !host.ends_with('-');
    if ok {
        Ok(host.to_ascii_lowercase())
    } else {
        Err("the sync host must be a bare DNS name, such as sync.example.com")
    }
}

/// `RPI1~<account>~<slot>~<secret>`, with the account as the vault names it.
pub struct Invitation {
    pub account: String,
    pub slot: String,
    pub secret: String,
}

impl Invitation {
    pub fn text(&self) -> String {
        format!(
            "{INVITATION_TAG}~{}~{}~{}",
            self.account, self.slot, self.secret
        )
    }

    pub fn parse(text: &str) -> Option<Invitation> {
        let parts: Vec<&str> = text.trim().split('~').collect();
        match parts.as_slice() {
            [tag, account, slot, secret]
                if *tag == INVITATION_TAG
                    && !account.is_empty()
                    && hex_array::<16>(slot).is_some()
                    && hex_array::<16>(secret).is_some() =>
            {
                Some(Invitation {
                    account: (*account).to_string(),
                    slot: (*slot).to_string(),
                    secret: (*secret).to_string(),
                })
            }
            _ => None,
        }
    }
}

/// The worker's `error.code`, printable and cut: untrusted text.
pub fn worker_code(body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("code"))
                .and_then(Value::as_str)
                .map(|code| code.chars().filter(|c| !c.is_control()).take(64).collect())
        })
        .unwrap_or_else(|| "no reason given".to_string())
}

impl Relay {
    pub fn new(
        host: &str,
        slot: &str,
        role: Role,
        credential: Credential,
    ) -> Result<Relay, &'static str> {
        let host = checked_host(host)?;
        let client = Client::new(ClientConfig::first_party(vec![host.clone()]).https_only(true));
        Ok(Relay {
            client,
            base: format!("https://{host}"),
            slot: slot.to_string(),
            role,
            credential,
        })
    }

    fn url(&self, tail: &str) -> String {
        format!("{}/v2/pair/{}{tail}", self.base, self.slot)
    }

    /// One request. The body of a refusal is read for its error code only.
    fn send(&self, build: impl Fn() -> Request) -> Result<Vec<u8>, RelayError> {
        let response = match &self.credential {
            Credential::Pair(secret) => {
                let request = build()
                    .secret_header("Authorization", format!("Pair {secret}"))
                    .max_response_bytes(MAX_ANSWER_BYTES);
                self.client
                    .send_any(&request)
                    .map_err(|_| RelayError::Unavailable)?
            }
            Credential::Bearer(session) => session
                .send(build, MAX_ANSWER_BYTES)
                .ok_or(RelayError::Auth)?
                .map_err(|_| RelayError::Unavailable)?,
        };
        match response.status {
            200..=299 => Ok(response.body),
            401 | 403 => Err(RelayError::Auth),
            404 | 410 => Err(RelayError::Expired),
            429 | 500..=599 => Err(RelayError::Unavailable),
            _ => Err(RelayError::Refused(worker_code(&response.body))),
        }
    }

    /// The approver opens the slot with the hash of the invitation secret. Opening it again with the same hash is
    /// answered 200 by the worker, so a retry is safe.
    pub fn open(&self, secret_hash: &str) -> Result<(), RelayError> {
        let body = serde_json::to_vec(&json!({ "secretHash": secret_hash }))
            .map_err(|_| RelayError::Malformed("the open request could not be encoded"))?;
        let url = self.url("");
        self.send(|| {
            Request::post(&url)
                .header("content-type", "application/json")
                .body(body.clone())
        })
        .map(|_| ())
    }

    pub fn post(&self, kind: &str, body: &str) -> Result<(), RelayError> {
        if body.len() > MAX_BODY_CHARS {
            return Err(RelayError::Malformed("the message is too long to send"));
        }
        let payload =
            serde_json::to_vec(&json!({ "from": self.role.name(), "kind": kind, "body": body }))
                .map_err(|_| RelayError::Malformed("the message could not be encoded"))?;
        let url = self.url("/messages");
        self.send(|| {
            Request::post(&url)
                .header("content-type", "application/json")
                .body(payload.clone())
        })
        .map(|_| ())
    }

    /// The other side's messages numbered after `after`, in order. Anything that is not exactly the expected shape is
    /// refused, not skipped.
    pub fn fetch(&self, after: u64) -> Result<Vec<Message>, RelayError> {
        let url = self.url(&format!("/messages?after={after}"));
        let body = self.send(|| Request::get(&url))?;
        let bad = || {
            RelayError::Malformed(
                "the pairing relay sent a message list this device does not accept",
            )
        };
        let doc: Value = serde_json::from_slice(&body).map_err(|_| bad())?;
        let list = doc
            .get("messages")
            .and_then(Value::as_array)
            .filter(|list| list.len() <= MAX_MESSAGES)
            .ok_or_else(bad)?;
        let mut previous = after;
        let mut out = Vec::with_capacity(list.len());
        for entry in list {
            let n = entry.get("n").and_then(Value::as_u64).ok_or_else(bad)?;
            let from = entry.get("from").and_then(Value::as_str).ok_or_else(bad)?;
            let kind = entry.get("kind").and_then(Value::as_str).ok_or_else(bad)?;
            let text = entry.get("body").and_then(Value::as_str).ok_or_else(bad)?;
            if n <= previous
                || from != self.role.other().name()
                || !KINDS.contains(&kind)
                || text.len() > MAX_BODY_CHARS
            {
                return Err(bad());
            }
            previous = n;
            out.push(Message {
                n,
                kind: kind.to_string(),
                body: text.to_string(),
            });
        }
        Ok(out)
    }
}
