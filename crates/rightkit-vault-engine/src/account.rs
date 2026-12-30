//! The level-1 account on the desktop: a new vault for a new account, and an existing vault on a new computer
//! (step P3.6, contracts C1, C2 and C4).
//!
//! ```text
//! vault.account.create  {email, account_password, password, collection?} -> {account}
//! vault.account.sign_in {email, account_password, password, totp_code?}   -> {signed_in, account, device_id}
//! ```
//!
//! The account is signed up first, because its id is the vault's account id; then the vault is created with the master
//! password. The account password never equals the master password, and neither leaves this process: the service gets
//! the verifier `rightkit-account-service` makes. When the address already has an account (an earlier try that stopped
//! between the two steps), the account password signs in to it and the vault is made for it.
//!
//! Signing in proves the master password to the person's own sync server (C2), takes the vault header and device list
//! from it, has `vault.sync.sign_in` write the vault and enrol this computer, and points sync there. The routes and
//! bodies are those of `rightkit-vault-sync`'s `account_device` module, the reference for them.
use std::sync::Arc;
use std::time::Duration;

use rightkit_account_client::{self as client, ClientError, Request, Transport};
use rightkit_http::{Client, ClientConfig, Request as HttpRequest};
use rightkit_password_vault::engine::{CommandSet, JobResult, Sink};
use rightkit_vault_sync::worker_auth::{parse_session, Challenge, WorkerTarget};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::{invalid, refuse};

pub const ACCOUNT_CREATE: &str = "vault.account.create";
pub const ACCOUNT_SIGN_IN: &str = "vault.account.sign_in";
pub const METHODS: &[&str] = &[ACCOUNT_CREATE, ACCOUNT_SIGN_IN];

const HOST: &str = "ward.orthiclabs.com";
const WAIT: Duration = Duration::from_secs(30);
/// A vault header with its device list and wraps.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

/// One request to the person's own sync server.
pub struct WorkerCall<'a> {
    /// `false` posts `body`.
    pub get: bool,
    pub url: String,
    pub bearer: Option<&'a str>,
    pub body: Option<String>,
}

/// The sync server's side of the network.
pub trait Worker {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String>;
}

/// HTTPS to the one host named by each request, following no redirect.
pub struct ServiceTransport;

fn send(host: &str, mut request: HttpRequest) -> Result<(u16, Vec<u8>), String> {
    let mut config = ClientConfig::first_party(vec![host.to_string()]).https_only(true);
    config.max_redirects = 0;
    request = request.timeout(WAIT).max_response_bytes(MAX_ANSWER);
    let answer = Client::new(config)
        .send_any(&request)
        .map_err(|error| request.scrub(&error.to_string()))?;
    Ok((answer.status, answer.body))
}

impl Transport for ServiceTransport {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        send(
            HOST,
            HttpRequest::post(request.url.clone())
                .header("content-type", "application/json")
                .redact_value(request.body.clone())
                .body(request.body.clone().into_bytes()),
        )
    }
}

impl Worker for ServiceTransport {
    fn call(&self, call: &WorkerCall<'_>) -> Result<(u16, Vec<u8>), String> {
        let host = host_of(&call.url).ok_or("the sync server address is not usable")?;
        let mut request = if call.get {
            HttpRequest::get(call.url.clone())
        } else {
            HttpRequest::post(call.url.clone())
        };
        if let Some(token) = call.bearer {
            request = request.bearer(token);
        }
        if let Some(body) = &call.body {
            request = request
                .header("content-type", "application/json")
                .redact_value(body.clone())
                .body(body.clone().into_bytes());
        }
        send(host, request)
    }
}

/// The host of `https://host`: anything with a path, a port or a user is refused.
fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    (!host.is_empty() && !host.contains(['@', ':', '?', '#'])).then_some(host)
}

/// The window's commands, with the account's in front of them.
pub struct AccountCommands<T> {
    inner: Arc<dyn CommandSet>,
    transport: T,
}

impl<T: Transport + Worker + Send + Sync> AccountCommands<T> {
    pub fn new(inner: Arc<dyn CommandSet>, transport: T) -> Self {
        Self { inner, transport }
    }

    fn create(&self, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        let (email, account_password, password) = credentials(params)?;
        if dry_run {
            return Ok(json!({ "account": null }));
        }
        // A vault that is already here must not leave an account with nothing behind it.
        let status = self.inner.call("vault.status", &json!({}), false, emit)?;
        if status.get("exists").and_then(Value::as_bool) != Some(false) {
            return Err(refuse("exists", "this device already has a vault"));
        }
        let account_id = match client::sign_up(&self.transport, email, account_password) {
            Err(ClientError::AccountExists) => {
                client::sign_in(&self.transport, email, account_password, None)
                    .map(|signed_in| signed_in.account_id)
            }
            other => other,
        }
        .map_err(|error| refuse(error.code(), "the account service did not sign you up"))?;
        let mut create = json!({ "account_id": account_id, "password": password });
        if let Some(collection) = params.get("collection").and_then(Value::as_str) {
            create["collection"] = json!(collection);
        }
        self.inner.call("vault.create", &create, dry_run, emit)
    }

    /// One answer from the sync server, or a refusal that names the step.
    fn worker(&self, call: WorkerCall<'_>, step: &str) -> JobResult<Vec<u8>> {
        let (status, body) = self.transport.call(&call).map_err(|_| {
            refuse(
                "offline",
                format!("the sync server did not answer ({step})"),
            )
        })?;
        match status {
            200..=299 => Ok(body),
            401 | 403 => Err(refuse(
                "login_refused",
                format!("the sync server refused ({step})"),
            )),
            429 => Err(refuse("rate_limited", "too many tries; wait and try again")),
            _ => Err(refuse(
                "service_error",
                format!("the sync server failed ({step})"),
            )),
        }
    }

    fn sign_in(&self, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        let (email, account_password, password) = credentials(params)?;
        let code = params.get("totp_code").and_then(Value::as_str);
        if dry_run {
            return Ok(json!({ "signed_in": false }));
        }
        let status = self.inner.call("vault.status", &json!({}), false, emit)?;
        if status.get("exists").and_then(Value::as_bool) != Some(false) {
            return Err(refuse("exists", "this device already has a vault"));
        }
        let signed = client::sign_in(&self.transport, email, account_password, code)
            .map_err(|error| refuse(error.code(), "the account service did not sign you in"))?;
        let origin = signed
            .sync_worker_url
            .as_deref()
            .map(|url| url.trim_end_matches('/'))
            .ok_or_else(|| refuse("no_vault", "this account has no vault on a server yet"))?;
        let host = host_of(origin)
            .ok_or_else(|| refuse("service_error", "the sync server address is not usable"))?;
        let post = |path: &str, bearer: Option<&str>, body: Value, step: &str| {
            self.worker(
                WorkerCall {
                    get: false,
                    url: format!("{origin}{path}"),
                    bearer,
                    body: Some(body.to_string()),
                },
                step,
            )
        };
        let unreadable = |_| refuse("service_error", "the sync server's answer is not readable");

        let answer = post(
            "/v2/auth/challenge",
            Some(&signed.access_ticket),
            json!({}),
            "challenge",
        )?;
        let challenge = Challenge::parse(&answer).map_err(unreadable)?;
        let keys = challenge
            .derive_keys(password, &signed.account_id)
            .map_err(unreadable)?;
        let target = WorkerTarget {
            account_id: &signed.account_id,
            origin,
        };
        let answer = post(
            "/v2/auth/prove",
            None,
            challenge.prove_body(&keys, target),
            "password",
        )?;
        let session = parse_session(&answer).map_err(unreadable)?;
        let state = self.worker(
            WorkerCall {
                get: true,
                url: format!("{origin}/v2/auth/header"),
                bearer: Some(&session.session),
                body: None,
            },
            "header",
        )?;
        let state: Value = serde_json::from_slice(&state)
            .map_err(|_| refuse("service_error", "the sync server's answer is not readable"))?;
        let written = self.inner.call(
            "vault.sync.sign_in",
            &json!({ "account": signed.account_id, "password": password, "state": state }),
            false,
            emit,
        )?;
        let enroll = written.get("enroll").cloned().unwrap_or_default();
        // If this fails the vault is here but this computer is not on the device list; removing the vault and signing
        // in again is the way back.
        post(
            "/v2/auth/enroll",
            Some(&session.session),
            enroll,
            "enrolment",
        )?;
        self.inner.call(
            "vault.sync.configure",
            &json!({ "host": host }),
            false,
            emit,
        )?;
        Ok(json!({
            "signed_in": true,
            "account": signed.account_id,
            "device_id": written.get("device_id"),
        }))
    }
}

/// The address and the two passwords, which must differ.
fn credentials(params: &Value) -> JobResult<(&str, &str, &str)> {
    let text = |name: &str| {
        params
            .get(name)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| invalid(format!("`{name}` must be text")))
    };
    let (email, account_password, password) =
        (text("email")?, text("account_password")?, text("password")?);
    let nfc = |value: &str| Zeroizing::new(value.nfc().collect::<String>());
    if nfc(account_password) == nfc(password) {
        return Err(refuse(
            "same_password",
            "the account password and the master password must differ",
        ));
    }
    Ok((email, account_password, password))
}

impl<T: Transport + Worker + Send + Sync> CommandSet for AccountCommands<T> {
    fn methods(&self) -> Vec<String> {
        let mut methods = self.inner.methods();
        methods.extend(METHODS.iter().map(|m| (*m).to_string()));
        methods
    }

    fn is_long(&self, method: &str, params: &Value) -> bool {
        METHODS.contains(&method) || self.inner.is_long(method, params)
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        match method {
            ACCOUNT_CREATE => return self.create(params, dry_run, emit),
            ACCOUNT_SIGN_IN => return self.sign_in(params, dry_run, emit),
            _ => {}
        }
        self.inner.call(method, params, dry_run, emit)
    }

    fn call_conn(
        &self,
        conn: u64,
        method: &str,
        params: &Value,
        dry_run: bool,
        emit: &Sink,
    ) -> JobResult<Value> {
        match method {
            ACCOUNT_CREATE => return self.create(params, dry_run, emit),
            ACCOUNT_SIGN_IN => return self.sign_in(params, dry_run, emit),
            _ => {}
        }
        self.inner.call_conn(conn, method, params, dry_run, emit)
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }
}
