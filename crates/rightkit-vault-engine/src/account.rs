//! The level-1 account on the desktop: a new vault for a new account, and an existing vault on a new computer
//! (step P3.6, contracts C1, C2 and C4).
//!
//! ```text
//! vault.account.create  {email, account_password, password, collection?} -> {account}
//! vault.account.sign_in {email, account_password, password, totp_code?}   -> {signed_in, account, device_id}
//! vault.account.browser_begin  {new?, forgot?} -> {page}
//! vault.account.browser_finish {}         -> {account}
//! vault.account.browser_open   {password} -> {signed_in, account, device_id?}
//! vault.account.browser_cancel {}         -> {}
//! vault.account.reset_page     {}         -> {page}
//! ```
//!
//! A forgotten master password is reset at the site (`reset_page`). The vault here still has the old one, so the sign-in
//! begins with `forgot`, which needs a vault whose window is locked and keeps to that vault's account. `browser_open`
//! then takes the server's newer header into it (`vault.sync.take_header`) and unlocks it as `vault.unlock` does.
//! Nothing is replaced and no device is enrolled. The password goes only to the sync server this vault already has
//! (`other_server`). A lock, `browser_cancel`, a new `browser_begin` or shutdown after `browser_open` started refuses
//! it (`locked_meanwhile`): the window stays locked, though the file may already hold the new password.
//!
//! The account is signed up first, because its id is the vault's account id; then the vault is created with the master
//! password. The account password never equals the master password, and neither leaves this process: the service gets
//! the verifier `rightkit-account-service` makes. When the address already has an account (an earlier try that stopped
//! between the two steps), the account password signs in to it and the vault is made for it.
//!
//! A person whose account is the site's own signs in through their browser: the window opens `page` there, and
//! `browser_finish` waits until the browser comes back to this computer. Only then is the master password asked for, and
//! `browser_open` opens the vault with it; a wrong one is tried again without the browser, until the sign-in ends after
//! some minutes (`signed_out`). With `new`, the page starts at a new account. The vault is made at the site, so an account
//! without one is told so (`no_vault`), before anybody types a master password.
//!
//! Signing in proves the master password to the person's own sync server (C2), takes the vault header and device list
//! from it, enrols this computer, points sync there and writes the vault last (`vault.sync.sign_in_begin`, `_finish`). The
//! routes and bodies are those of `rightkit-vault-sync`'s `account_device` module, the reference for them.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_account_client::{
    self as client, AppSignIn, ClientError, Request, SignedIn, Transport, WARD,
};
use rightkit_http::{CancelToken, Client, ClientConfig, Request as HttpRequest};
use rightkit_oauth::callback::{CallbackListener, CallbackOptions};
use rightkit_password_vault::engine::{CommandSet, JobError, JobResult, Sink};
use rightkit_vault_sync::worker_auth::{parse_session, Challenge, WorkerTarget};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::{invalid, refuse};

pub const ACCOUNT_CREATE: &str = "vault.account.create";
pub const ACCOUNT_SIGN_IN: &str = "vault.account.sign_in";
pub const ACCOUNT_BROWSER_BEGIN: &str = "vault.account.browser_begin";
pub const ACCOUNT_BROWSER_FINISH: &str = "vault.account.browser_finish";
pub const ACCOUNT_BROWSER_OPEN: &str = "vault.account.browser_open";
pub const ACCOUNT_BROWSER_CANCEL: &str = "vault.account.browser_cancel";
pub const ACCOUNT_RESET_PAGE: &str = "vault.account.reset_page";
pub const METHODS: &[&str] = &[
    ACCOUNT_CREATE,
    ACCOUNT_SIGN_IN,
    ACCOUNT_BROWSER_BEGIN,
    ACCOUNT_BROWSER_FINISH,
    ACCOUNT_BROWSER_OPEN,
    ACCOUNT_BROWSER_CANCEL,
    ACCOUNT_RESET_PAGE,
];
/// How long the person may take in the browser: a new one makes an account and a vault there.
const BROWSER_WAIT: Duration = Duration::from_secs(45 * 60);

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
    browser: Mutex<InBrowser>,
    /// The opens of a vault already here that are under way. Counted under `browser`.
    opening: AtomicUsize,
}

/// One such open, for as long as it lasts.
struct Opening<'a>(&'a AtomicUsize);

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The vault here, as it was when an open of it began.
struct LocalVault {
    account: String,
    /// The engine's count of locks.
    generation: u64,
}

/// A sign-in in the browser: begun and not yet waited for, or being waited for.
#[derive(Default)]
struct InBrowser {
    begun: Option<(CallbackListener, AppSignIn)>,
    /// For a forgotten master password: the vault here is kept and takes the new one.
    forgot: bool,
    /// Ends the wait of the latest sign-in when another begins.
    cancel: CancelToken,
    /// What the site's sign-in left: good for tickets until it ends. In memory only.
    session: Option<Zeroizing<String>>,
}

impl<T: Transport + Worker + Send + Sync> AccountCommands<T> {
    pub fn new(inner: Arc<dyn CommandSet>, transport: T) -> Self {
        Self {
            inner,
            transport,
            browser: Mutex::default(),
            opening: AtomicUsize::new(0),
        }
    }

    fn create(&self, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        let (email, account_password, password) = credentials(params)?;
        if dry_run {
            return Ok(json!({ "account": null }));
        }
        // A vault that is already here must not leave an account with nothing behind it.
        self.needs_no_vault(emit)?;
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
        self.needs_no_vault(emit)?;
        let signed = client::sign_in(&self.transport, email, account_password, code)
            .map_err(|error| refuse(error.code(), "the account service did not sign you in"))?;
        self.open_vault(&signed, password, emit)
    }

    fn needs_no_vault(&self, emit: &Sink) -> JobResult<()> {
        let status = self.inner.call("vault.status", &json!({}), false, emit)?;
        if status.get("exists").and_then(Value::as_bool) == Some(false) {
            Ok(())
        } else {
            Err(refuse("exists", "this device already has a vault"))
        }
    }

    /// The vault here, whose window is locked.
    fn locked_vault(&self, emit: &Sink) -> JobResult<LocalVault> {
        let status = self.inner.call(
            "vault.status",
            &json!({ "lock_generation": true }),
            false,
            emit,
        )?;
        if status.get("exists").and_then(Value::as_bool) != Some(true) {
            return Err(refuse("not_found", "this device has no vault"));
        }
        if status.get("unlocked").and_then(Value::as_bool) != Some(false) {
            return Err(refuse("unlocked", "the vault is already unlocked"));
        }
        let unreadable = || refuse("error", "the vault's status could not be read");
        Ok(LocalVault {
            account: status
                .get("account")
                .and_then(Value::as_str)
                .ok_or_else(unreadable)?
                .to_string(),
            generation: status
                .get("lock_generation")
                .and_then(Value::as_u64)
                .ok_or_else(unreadable)?,
        })
    }

    /// A sign-in that was left or replaced takes its open with it. That open may be past the last thing it can look
    /// at here, so the window is locked: under the vault lock, its unlock is then either refused or locked again.
    fn stop_opening(&self, emit: &Sink) -> JobResult<()> {
        if self.opening.load(Ordering::SeqCst) > 0 {
            self.inner.call("vault.lock", &json!({}), false, emit)?;
        }
        Ok(())
    }

    fn forgot(&self) -> bool {
        self.browser.lock().is_ok_and(|browser| browser.forgot)
    }

    /// Starts to listen on this computer and answers the page to open in the person's own browser.
    fn browser_begin(&self, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if dry_run {
            return Ok(json!({ "page": null }));
        }
        let forgot = params.get("forgot").and_then(Value::as_bool) == Some(true);
        if forgot {
            self.locked_vault(emit)?;
        } else {
            self.needs_no_vault(emit)?;
        }
        let failed = || refuse("browser", "this computer could not wait for the browser");
        let mut random = [0u8; 64];
        getrandom::fill(&mut random).map_err(|_| failed())?;
        let options = CallbackOptions {
            path: "/signed-in".into(),
            ..CallbackOptions::default()
        };
        let listener =
            CallbackListener::bind(AppSignIn::state_for(&random), options).map_err(|_| failed())?;
        let sign_in = AppSignIn::on_a_computer(&WARD, listener.port(), &random);
        let mut page = sign_in.page();
        if params.get("new").and_then(Value::as_bool) == Some(true) {
            page = page.replacen("/sign-in/app?", "/sign-in/app/new?", 1);
        }
        let mut browser = self.browser.lock().map_err(|_| failed())?;
        browser.cancel.cancel();
        *browser = InBrowser {
            begun: Some((listener, sign_in)),
            forgot,
            cancel: CancelToken::default(),
            session: None,
        };
        drop(browser);
        self.stop_opening(emit)?;
        Ok(json!({ "page": page }))
    }

    /// Waits for the browser to come back and keeps the sign-in it brought.
    fn browser_finish(&self, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if dry_run {
            return Ok(json!({ "account": null }));
        }
        let local = if self.forgot() {
            Some(self.locked_vault(emit)?.account)
        } else {
            self.needs_no_vault(emit)?;
            None
        };
        let ended = || refuse("browser", "the sign-in in the browser did not finish");
        let (begun, cancel) = {
            let mut browser = self.browser.lock().map_err(|_| ended())?;
            (browser.begun.take(), browser.cancel.clone())
        };
        let (listener, sign_in) = begun.ok_or_else(ended)?;
        let code = listener
            .wait(BROWSER_WAIT, Some(&cancel))
            .map_err(|_| ended())?;
        let request = sign_in.finish_with(code.expose());
        let (status, body) = self
            .transport
            .post(&request)
            .map_err(|_| refuse("offline", "the account service did not answer"))?;
        let signed = client::read_sign_in(status, &body)
            .map_err(|error| refuse(error.code(), "the account service did not sign you in"))?;
        if local.is_some_and(|account| account != signed.account_id) {
            return Err(other_account());
        }
        if signed.sync_worker_url.is_none() {
            return Err(no_vault());
        }
        let mut browser = self.browser.lock().map_err(|_| ended())?;
        // Another sign-in began, or the person left, while this one was being answered: it keeps nothing.
        if cancel.is_cancelled() {
            return Err(ended());
        }
        browser.session = Some(Zeroizing::new(signed.level1_session));
        Ok(json!({ "account": signed.account_id }))
    }

    /// Opens the vault of the account the browser signed in. The server takes each ticket once, so each try gets its own.
    fn browser_open(&self, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        let password = params
            .get("password")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| invalid("`password` must be text"))?;
        if dry_run {
            return Ok(json!({ "signed_in": false }));
        }
        let ended = || refuse("signed_out", "sign in on the website again");
        // Counted and its token taken before the vault's count of locks is read: a cancel from here on either is seen
        // by the check below, or locks the window after that count.
        let (cancel, forgot, _opening) = {
            let browser = self.browser.lock().map_err(|_| ended())?;
            let opening = browser.forgot.then(|| {
                self.opening.fetch_add(1, Ordering::SeqCst);
                Opening(&self.opening)
            });
            (browser.cancel.clone(), browser.forgot, opening)
        };
        let local = if forgot {
            let local = self.locked_vault(emit)?;
            if cancel.is_cancelled() {
                return Err(ended());
            }
            Some(local)
        } else {
            self.needs_no_vault(emit)?;
            None
        };
        let session = self
            .browser
            .lock()
            .map_err(|_| ended())?
            .session
            .clone()
            .ok_or_else(ended)?;
        let (status, body) = self
            .transport
            .post(&WARD.sign_in_again_request(&session))
            .map_err(|_| refuse("offline", "the account service did not answer"))?;
        let signed = client::read_sign_in(status, &body).map_err(|error| match error {
            ClientError::Refused => ended(),
            other => refuse(other.code(), "the account service did not sign you in"),
        })?;
        let opened = match local {
            Some(local) => self.take_new_password(&signed, &local, password, emit)?,
            None => self.open_vault(&signed, password, emit)?,
        };
        if let Ok(mut browser) = self.browser.lock() {
            // Not a sign-in that began meanwhile.
            if !cancel.is_cancelled() {
                browser.session = None;
                browser.forgot = false;
            }
        }
        Ok(opened)
    }

    /// The person left the sign-in: nothing waits for the browser any more and nothing of it is kept.
    fn browser_cancel(&self, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if !dry_run {
            if let Ok(mut browser) = self.browser.lock() {
                browser.cancel.cancel();
                *browser = InBrowser::default();
            }
            self.stop_opening(emit)?;
        }
        Ok(json!({}))
    }

    /// The master password was reset at the site: the vault here takes the new header and is unlocked with it.
    fn take_new_password(
        &self,
        signed: &SignedIn,
        local: &LocalVault,
        password: &str,
        emit: &Sink,
    ) -> JobResult<Value> {
        let account = local.account.as_str();
        if signed.account_id != account {
            return Err(other_account());
        }
        self.needs_own_server(signed, emit)?;
        let proved = self.prove(signed, password)?;
        self.inner.call(
            "vault.sync.take_header",
            &json!({ "account": account, "password": password, "state": proved.state,
                "lock_generation": local.generation }),
            false,
            emit,
        )?;
        // The window's own unlock: the same lock, idle clock, events and sync as any other. A lock since this open
        // began, also one between these two calls, refuses it.
        self.inner.call(
            "vault.unlock",
            &json!({ "password": password, "lock_generation": local.generation }),
            false,
            emit,
        )?;
        Ok(json!({ "signed_in": true, "account": account }))
    }

    /// A vault that is here keeps to its own sync server: nothing made from the password is sent to another.
    fn needs_own_server(&self, signed: &SignedIn, emit: &Sink) -> JobResult<()> {
        let status = self
            .inner
            .call("vault.sync.status", &json!({}), false, emit)?;
        let own = status
            .get("host")
            .and_then(Value::as_str)
            .ok_or_else(|| refuse("not_synced", "this vault has no sync server"))?;
        let named = signed
            .sync_worker_url
            .as_deref()
            .and_then(|url| host_of(url.trim_end_matches('/')))
            .ok_or_else(no_vault)?;
        if !named.eq_ignore_ascii_case(own) {
            return Err(refuse(
                "other_server",
                "the account names another sync server than this vault's",
            ));
        }
        Ok(())
    }

    /// Proves the master password to the person's own sync server and fetches what it holds for this account.
    fn prove<'a>(&self, signed: &'a SignedIn, password: &str) -> JobResult<Proved<'a>> {
        let origin = signed
            .sync_worker_url
            .as_deref()
            .map(|url| url.trim_end_matches('/'))
            .ok_or_else(no_vault)?;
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
        Ok(Proved {
            origin,
            host,
            session: Zeroizing::new(session.session),
            state,
        })
    }

    /// Proves the master password to the person's own sync server and brings the vault here.
    fn open_vault(&self, signed: &SignedIn, password: &str, emit: &Sink) -> JobResult<Value> {
        let Proved {
            origin,
            host,
            session,
            state,
        } = self.prove(signed, password)?;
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
        // The server and the settings come first: whatever fails up to here leaves no vault behind, and the next try
        // starts afresh.
        let begun = self.inner.call(
            "vault.sync.sign_in_begin",
            &json!({ "account": signed.account_id, "password": password, "state": state }),
            false,
            emit,
        )?;
        let finish = |write: bool| {
            self.inner.call(
                "vault.sync.sign_in_finish",
                &json!({ "device_id": begun.get("device_id"), "write": write }),
                false,
                emit,
            )
        };
        let enrolled = post(
            "/v2/auth/enroll",
            Some(&session),
            begun.get("enroll").cloned().unwrap_or_default(),
            "enrolment",
        )
        .and_then(|_| {
            self.inner.call(
                "vault.sync.configure",
                &json!({ "host": host }),
                false,
                emit,
            )
        });
        if let Err(failure) = enrolled {
            // The device keys and the sealed vault are not kept for a try that is over.
            let _ = finish(false);
            return Err(failure);
        }
        finish(true)?;
        Ok(json!({
            "signed_in": true,
            "account": signed.account_id,
            "device_id": begun.get("device_id"),
        }))
    }
}

/// The sync server's answer to a proved master password.
struct Proved<'a> {
    origin: &'a str,
    host: &'a str,
    session: Zeroizing<String>,
    /// `GET /v2/auth/header`.
    state: Value,
}

fn other_account() -> JobError {
    refuse("other_account", "that is not this vault's account")
}

/// Where a forgotten master password is reset, to be opened in the person's own browser.
fn reset_page() -> Value {
    json!({ "page": format!("https://{HOST}/start/?recover=master") })
}

fn no_vault() -> JobError {
    refuse("no_vault", "this account has no vault on a server yet")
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
            ACCOUNT_BROWSER_BEGIN => return self.browser_begin(params, dry_run, emit),
            ACCOUNT_BROWSER_FINISH => return self.browser_finish(dry_run, emit),
            ACCOUNT_BROWSER_OPEN => return self.browser_open(params, dry_run, emit),
            ACCOUNT_BROWSER_CANCEL => return self.browser_cancel(dry_run, emit),
            ACCOUNT_RESET_PAGE => return Ok(reset_page()),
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
            ACCOUNT_BROWSER_BEGIN => return self.browser_begin(params, dry_run, emit),
            ACCOUNT_BROWSER_FINISH => return self.browser_finish(dry_run, emit),
            ACCOUNT_BROWSER_OPEN => return self.browser_open(params, dry_run, emit),
            ACCOUNT_BROWSER_CANCEL => return self.browser_cancel(dry_run, emit),
            ACCOUNT_RESET_PAGE => return Ok(reset_page()),
            _ => {}
        }
        self.inner.call_conn(conn, method, params, dry_run, emit)
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn shutdown(&self) {
        if let Ok(browser) = self.browser.lock() {
            browser.cancel.cancel();
        }
        self.inner.shutdown();
    }
}
