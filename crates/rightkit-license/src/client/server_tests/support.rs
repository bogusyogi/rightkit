//! The fixture: an in-memory credential backend, a local HTTP server that plays the licence and
//! account service, and clients wired to it. Only the address rule, `https_only` and the origin
//! differ from a product client: no redirects, no retries and the body cap stay as configured.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use rightkit_credentials::{
    Backend, ConditionalDelete, Config, Error, Interaction, Namespace, Result as CredResult,
    Secret, Store,
};
use rightkit_http::AddressPolicy;
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::{
    canonical_lease_envelope, AccountClientConfig, AccountSessionClient, DeviceIdError,
    DeviceIdSource, LeaseEnvelope, LicenseClient, LicenseClientConfig, LicenseSetup,
};

pub const APP: &str = "heardright";
pub const DEVICE: &str = "dev-1";
pub const DEVICE_HASH: &str = "hash-of-dev-1";
pub const ACCOUNT: &str = "license-record";
pub const MARKER: &str = "license-record.rotation-pending";
pub const SESSION_ACCOUNT: &str = "account-session";
/// The licence key the server accepts.
pub const KEY: &str = "KEY-SENTINEL-0001-0002";
/// The activation token the server issues.
pub const ACTIVATION: &str = "SENTINEL_ACTIVATION_TOKEN";
/// The licence id inside every issued token.
pub const LICENSE_ID: &str = "lic_9f8e7d6c";
pub const BRIDGE_TOKEN: &str = "BRIDGE-SENTINEL-0001";
/// The token of the e-mailed sign-in link.
pub const SESSION_CODE: &str = "CODE-SENTINEL-1111";
pub const OWNER_EMAIL: &str = "owner@example.com";
pub const LINK_CODE: &str = "LINK-1234";

pub const ACTIVATE: &str = "/v1/licenses/activate";
pub const REFRESH: &str = "/v1/licenses/refresh";
pub const DEACTIVATE: &str = "/v1/licenses/deactivate";
pub const TRIAL: &str = "/v1/licenses/trial";
pub const LEASE: &str = "/v1/pro/heardright/devices/lease";
pub const RENEW: &str = "/v1/pro/heardright/devices/lease/renew";
pub const REMOVE: &str = "/v1/pro/heardright/devices/lease/remove";
pub const BRIDGE_FROM: &str = "/v1/licenses/bridge/from-activation";
pub const EXCHANGE: &str = "/v1/licenses/bridge/exchange";
pub const LINK_REQUEST: &str = "/v1/pro/heardright/devices/windows-link/request";
pub const LINK_REDEEM: &str = "/v1/pro/heardright/devices/windows-link/redeem";
pub const SIGN_IN: &str = "/v1/shop/auth/magic-link/request";
pub const CONSUME: &str = "/v1/shop/auth/magic-link/consume";
pub const ME: &str = "/v1/shop/auth/me";
pub const LOGOUT: &str = "/v1/shop/auth/logout";
pub const DEVICES: &str = "/v1/shop/account/devices";
pub const DELETE_ACCOUNT: &str = "/v1/shop/account";

pub fn now() -> i64 {
    crate::system_now_unix().unwrap()
}

/// Poll `condition` until it holds or `within` passes.
pub fn wait_for(within: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

// ---- tokens -----------------------------------------------------------------------------

pub fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7_u8; 32])
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A signed term token.
pub fn term_token(app: &str, device: &str, iat: i64, exp: i64) -> String {
    term_token_of(LICENSE_ID, app, device, iat, exp)
}

/// As [`term_token`], for the licence `id`.
pub fn term_token_of(id: &str, app: &str, device: &str, iat: i64, exp: i64) -> String {
    let payload = json!({
        "v": 2, "id": id, "app": app, "tier": "pro", "features": [],
        "device_id": device, "iat": iat, "exp": exp, "license_kind": "term",
        "entitlement_stage": "time_bound", "license_issued_at": iat,
    })
    .to_string();
    let signature = signing_key().sign(payload.as_bytes());
    format!("{}.{}", b64(payload.as_bytes()), b64(&signature.to_bytes()))
}

/// Unix seconds as an RFC 3339 UTC time.
pub fn rfc3339(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

// ---- the credential backend -------------------------------------------------------------

/// An in-memory credential backend with injectable delay and failure.
#[derive(Default)]
pub struct TestBackend {
    items: Mutex<HashMap<String, Secret>>,
    /// Sleep this long inside the NEXT write of a primary item (not the marker), once.
    pub primary_set_delay_ms: AtomicU64,
    /// Fail every write of a primary item with a backend error (nothing is written).
    pub fail_primary_set: AtomicBool,
    /// Every read answers "access denied".
    pub deny_get: AtomicBool,
    /// Every write of a primary item answers "access denied" (nothing is written).
    pub deny_set: AtomicBool,
}

impl TestBackend {
    pub fn text(&self, account: &str) -> Option<String> {
        self.items
            .lock()
            .unwrap()
            .get(account)
            .map(|s| s.expose_str().unwrap().to_string())
    }

    pub fn put_text(&self, account: &str, text: &str) {
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), Secret::from_string(text));
    }
}

impl Backend for TestBackend {
    fn name(&self) -> &'static str {
        "licence-server-test"
    }
    fn get(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<Option<Secret>> {
        if self.deny_get.load(SeqCst) {
            return Err(Error::Denied);
        }
        Ok(self.items.lock().unwrap().get(account).cloned())
    }
    fn exists(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<bool> {
        Ok(self.items.lock().unwrap().contains_key(account))
    }
    fn set(&self, _: &Namespace, account: &str, secret: &Secret, _: Interaction) -> CredResult<()> {
        if !account.ends_with(".rotation-pending") {
            let delay = self.primary_set_delay_ms.swap(0, SeqCst);
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            if self.fail_primary_set.load(SeqCst) {
                return Err(Error::Backend { op: "set", code: 5 });
            }
            if self.deny_set.load(SeqCst) {
                return Err(Error::Denied);
            }
        }
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), secret.clone());
        Ok(())
    }
    fn add_if_absent(
        &self,
        _: &Namespace,
        account: &str,
        secret: &Secret,
        _: Interaction,
    ) -> CredResult<bool> {
        let mut items = self.items.lock().unwrap();
        if items.contains_key(account) {
            return Ok(false);
        }
        items.insert(account.to_string(), secret.clone());
        Ok(true)
    }
    fn delete(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<bool> {
        Ok(self.items.lock().unwrap().remove(account).is_some())
    }
    fn delete_if_equals(
        &self,
        _: &Namespace,
        account: &str,
        expected: &Secret,
        _: Interaction,
    ) -> CredResult<ConditionalDelete> {
        let mut items = self.items.lock().unwrap();
        match items.get(account) {
            None => Ok(ConditionalDelete::Absent),
            Some(current) if current.ct_eq(expected) => {
                items.remove(account);
                Ok(ConditionalDelete::Deleted)
            }
            Some(_) => Ok(ConditionalDelete::Changed),
        }
    }
}

pub struct FixedDevice;

impl DeviceIdSource for FixedDevice {
    fn device_id(&self) -> Result<String, DeviceIdError> {
        Ok(DEVICE.to_string())
    }
    fn device_id_hash(&self) -> Result<String, DeviceIdError> {
        Ok(DEVICE_HASH.to_string())
    }
}

// ---- the service ------------------------------------------------------------------------

/// One request as the server received it.
#[derive(Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub body: Vec<u8>,
}

impl Recorded {
    /// `Null` for a request with no body.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The knobs of the mock service.
pub struct Service {
    /// A forced answer of one path, in place of the normal one.
    answers: Mutex<HashMap<&'static str, (u16, Value)>>,
    delays: Mutex<HashMap<&'static str, Duration>>,
    /// Issued-at of the next token; each issuance adds one.
    pub next_iat: AtomicI64,
    /// Every token issued, to prove none of them leaks.
    pub issued: Mutex<Vec<String>>,
    /// Sign the lease envelope with the wrong key.
    pub bad_signature: AtomicBool,
    /// Put another device hash in the lease.
    pub wrong_hash: AtomicBool,
    /// Seconds until the lease expires (negative: already expired).
    pub lease_ttl: AtomicI64,
    /// Generation of the lease a renew answers with (every other answer carries 1).
    pub renew_generation: AtomicU64,
    /// Issue tokens minted for another app.
    pub wrong_app: AtomicBool,
    /// Issue activation tokens bound to another device.
    pub wrong_device: AtomicBool,
    pub sessions: Mutex<Vec<String>>,
    /// The session tokens that were logged out, in order.
    pub logged_out: Mutex<Vec<String>>,
}

impl Service {
    fn new() -> Self {
        Self {
            answers: Mutex::default(),
            delays: Mutex::default(),
            next_iat: AtomicI64::new(now() - 120),
            issued: Mutex::default(),
            bad_signature: AtomicBool::new(false),
            wrong_hash: AtomicBool::new(false),
            lease_ttl: AtomicI64::new(3600),
            renew_generation: AtomicU64::new(2),
            wrong_app: AtomicBool::new(false),
            wrong_device: AtomicBool::new(false),
            sessions: Mutex::default(),
            logged_out: Mutex::default(),
        }
    }

    /// Answer `path` with `status` and `body` until [`restore`](Self::restore).
    pub fn answer(&self, path: &'static str, status: u16, body: Value) {
        self.answers.lock().unwrap().insert(path, (status, body));
    }

    /// Answer `path` with an error status.
    pub fn fail(&self, path: &'static str, status: u16) {
        self.answer(path, status, json!({"error": "SERVER TEXT"}));
    }

    pub fn restore(&self, path: &'static str) {
        self.answers.lock().unwrap().remove(path);
    }

    pub fn delay(&self, path: &'static str, millis: u64) {
        self.delays
            .lock()
            .unwrap()
            .insert(path, Duration::from_millis(millis));
    }

    fn token_for(&self, device: &str) -> String {
        let iat = self.next_iat.fetch_add(1, SeqCst);
        let app = if self.wrong_app.load(SeqCst) {
            "otherapp"
        } else {
            APP
        };
        let token = term_token(app, device, iat, now() + 86_400);
        self.issued.lock().unwrap().push(token.clone());
        token
    }

    fn token(&self) -> String {
        if self.wrong_device.load(SeqCst) {
            self.token_for("another-device")
        } else {
            self.token_for(DEVICE)
        }
    }

    /// A signed lease envelope of `generation`, carrying a token bound to the device hash.
    fn lease(&self, generation: u64) -> Value {
        self.lease_of(LICENSE_ID, "lease-1", generation)
    }

    /// As [`Self::lease`], for the lease `lease_id` of the licence `license_id`.
    pub fn lease_of(&self, license_id: &str, lease_id: &str, generation: u64) -> Value {
        let at = now();
        let hash = if self.wrong_hash.load(SeqCst) {
            "another-device-hash"
        } else {
            DEVICE_HASH
        };
        let envelope = LeaseEnvelope {
            lease_id: lease_id.to_string(),
            device_id_hash: hash.to_string(),
            pool: "computer".to_string(),
            issued_at: rfc3339(at),
            expires_at: rfc3339(at + self.lease_ttl.load(SeqCst)),
            grace_seconds: 60,
            generation,
            unverified_entitlement: None,
        };
        let canonical = canonical_lease_envelope(&envelope).unwrap();
        let key = if self.bad_signature.load(SeqCst) {
            SigningKey::from_bytes(&[9_u8; 32])
        } else {
            signing_key()
        };
        let entitlement = if license_id == LICENSE_ID {
            self.token_for(DEVICE_HASH)
        } else {
            let iat = self.next_iat.fetch_add(1, SeqCst);
            term_token_of(license_id, APP, DEVICE_HASH, iat, now() + 86_400)
        };
        json!({
            "leaseId": envelope.lease_id,
            "deviceIdHash": envelope.device_id_hash,
            "pool": envelope.pool,
            "entitlement": entitlement,
            "issuedAt": envelope.issued_at,
            "expiresAt": envelope.expires_at,
            "graceSeconds": envelope.grace_seconds,
            "generation": generation,
            "signature": b64(&key.sign(canonical.as_bytes()).to_bytes()),
        })
    }

    /// The live (issued and not logged out) session token `request` carries.
    fn session_of(&self, request: &Recorded) -> Option<String> {
        let token = request
            .authorization
            .as_deref()?
            .strip_prefix("Bearer ")?
            .to_string();
        let live = self.sessions.lock().unwrap().contains(&token)
            && !self.logged_out.lock().unwrap().contains(&token);
        live.then_some(token)
    }

    fn respond(&self, request: &Recorded) -> (u16, Value) {
        let delay = self
            .delays
            .lock()
            .unwrap()
            .get(request.path.as_str())
            .copied();
        // The knobs are read before the delay: an answer is decided when the request arrives.
        let forced = self
            .answers
            .lock()
            .unwrap()
            .get(request.path.as_str())
            .cloned();
        let answer = forced.unwrap_or_else(|| self.normal(request));
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
        answer
    }

    fn normal(&self, request: &Recorded) -> (u16, Value) {
        let body = request.json();
        let refused = (
            400,
            json!({"ok": false, "status": "invalid", "message": "SERVER TEXT"}),
        );
        let ok = (200, json!({"ok": true}));
        let unknown = (404, json!({"error": "SERVER TEXT"}));
        let dead = (401, json!({"error": "SERVER TEXT"}));
        let leased = |generation| {
            (
                200,
                json!({"ok": true, "status": "active", "activationToken": ACTIVATION,
                    "lease": self.lease(generation)}),
            )
        };
        match request.path.as_str() {
            ACTIVATE if body["licenseKey"] == KEY => (
                200,
                json!({"ok": true, "status": "active", "activationToken": ACTIVATION,
                    "signedToken": self.token(), "message": "SERVER TEXT"}),
            ),
            ACTIVATE => refused,
            REFRESH if body["activationToken"] == ACTIVATION => (
                200,
                json!({"ok": true, "status": "active", "signedToken": self.token()}),
            ),
            REFRESH => refused,
            DEACTIVATE | REMOVE | TRIAL | SIGN_IN => ok,
            LEASE if body["licenseKey"] == KEY => leased(1),
            LEASE => unknown,
            RENEW => (
                200,
                json!({"ok": true, "lease": self.lease(self.renew_generation.load(SeqCst))}),
            ),
            BRIDGE_FROM if body["activationToken"] == ACTIVATION => (
                200,
                json!({"ok": true, "status": "active", "bridgeToken": BRIDGE_TOKEN}),
            ),
            BRIDGE_FROM => refused,
            EXCHANGE if body["bridgeToken"] == BRIDGE_TOKEN => leased(1),
            EXCHANGE => refused,
            LINK_REQUEST if body["activationToken"] == ACTIVATION => (
                200,
                json!({"code": LINK_CODE, "expiresAt": rfc3339(now() + 600)}),
            ),
            LINK_REDEEM if body["code"] == LINK_CODE => leased(1),
            CONSUME if body["token"] == SESSION_CODE => {
                let mut sessions = self.sessions.lock().unwrap();
                let token = format!("SESSION-SENTINEL-{}", sessions.len() + 1);
                sessions.push(token.clone());
                (
                    200,
                    json!({"token": token, "customer": {"email": OWNER_EMAIL, "id": "cust_1"}}),
                )
            }
            CONSUME => (409, json!({"error": "SERVER TEXT"})),
            LOGOUT => {
                if let Some(token) = self.session_of(request) {
                    self.logged_out.lock().unwrap().push(token);
                }
                ok
            }
            path if path.starts_with(DELETE_ACCOUNT) || path == ME => {
                if self.session_of(request).is_none() {
                    dead
                } else if path == ME {
                    (200, json!({"email": OWNER_EMAIL, "id": "cust_1"}))
                } else if path == DEVICES {
                    (
                        200,
                        json!({"items": [{
                            "id": "row-1", "licenseKey": KEY, "appKey": APP, "platform": "macos",
                            "pool": "computer", "label": "Work Mac", "state": "active",
                            "lastSeenAt": rfc3339(now() - 60),
                            "activatedAt": rfc3339(now() - 3600), "generation": 2
                        }]}),
                    )
                } else if path.ends_with("/gone") {
                    unknown
                } else {
                    ok
                }
            }
            _ => unknown,
        }
    }
}

// ---- the server -------------------------------------------------------------------------

struct Server {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Recorded>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start(service: Arc<Service>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the test server");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, stopping) = (requests.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for connection in listener.incoming() {
                if stopping.load(SeqCst) {
                    break;
                }
                let Ok(stream) = connection else { continue };
                let (service, seen) = (service.clone(), seen.clone());
                std::thread::spawn(move || {
                    // A client that timed out has gone: nothing to report.
                    let _ = serve(stream, &service, &seen);
                });
            }
        });
        Self {
            addr,
            requests,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(stream: TcpStream, service: &Service, seen: &Mutex<Vec<Recorded>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let (mut authorization, mut length) = (None, 0);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("authorization") {
                authorization = Some(value.trim().to_string());
            } else if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let request = Recorded {
        method,
        path,
        authorization,
        body,
    };
    seen.lock().unwrap().push(request.clone());
    let (status, answer) = service.respond(&request);
    let answer = answer.to_string();
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 {status} Status\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}",
        answer.len()
    )?;
    out.flush()
}

// ---- the fixture ------------------------------------------------------------------------

pub struct Fixture {
    pub dir: TempDir,
    pub backend: Arc<TestBackend>,
    pub store: Store,
    pub service: Arc<Service>,
    server: Server,
    config: LicenseClientConfig,
}

impl Fixture {
    pub fn license_dir(&self) -> PathBuf {
        self.dir.path().join("license")
    }

    pub fn clock_path(&self) -> PathBuf {
        self.license_dir().join("clock.json")
    }

    fn origin(&self) -> String {
        format!("http://{}", self.server.addr)
    }

    /// A new client over the same directory, store and server (another "process").
    pub fn client(&self) -> LicenseClient {
        self.client_with(|config| config)
    }

    pub fn client_with(
        &self,
        change: impl FnOnce(LicenseClientConfig) -> LicenseClientConfig,
    ) -> LicenseClient {
        self.client_at(&self.origin(), change)
    }

    /// A client that talks to `origin`.
    pub fn client_at(
        &self,
        origin: &str,
        change: impl FnOnce(LicenseClientConfig) -> LicenseClientConfig,
    ) -> LicenseClient {
        let mut client = LicenseClient::new(
            LicenseSetup::configured(change(self.config.clone())),
            Arc::new(FixedDevice),
        )
        .unwrap();
        Arc::get_mut(client.core.as_mut().unwrap())
            .unwrap()
            .transport
            .set_test_origin(origin);
        client
    }

    pub fn account_client(&self) -> AccountSessionClient {
        self.account_client_with(|config| config)
    }

    pub fn account_client_with(
        &self,
        change: impl FnOnce(AccountClientConfig) -> AccountClientConfig,
    ) -> AccountSessionClient {
        let mut config = AccountClientConfig::new(&self.config, self.store.clone());
        config.set_test_origin(&self.origin());
        AccountSessionClient::new(change(config), self.client()).unwrap()
    }

    /// The requests received for `path`, in order.
    pub fn sent(&self, path: &str) -> Vec<Recorded> {
        let requests = self.server.requests.lock().unwrap();
        requests
            .iter()
            .filter(|r| r.path == path)
            .cloned()
            .collect()
    }

    /// The JSON bodies received for `path`.
    pub fn bodies(&self, path: &str) -> Vec<Value> {
        self.sent(path).iter().map(Recorded::json).collect()
    }

    pub fn request_count(&self) -> usize {
        self.server.requests.lock().unwrap().len()
    }

    /// The stored licence item, as text.
    pub fn record(&self) -> Option<String> {
        self.backend.text(ACCOUNT)
    }

    pub fn envelope(&self) -> Value {
        serde_json::from_str(&self.record().expect("a stored record")).unwrap()
    }

    pub fn session_item(&self) -> Value {
        let text = self.backend.text(SESSION_ACCOUNT).expect("a session item");
        serde_json::from_str(&text).unwrap()
    }

    pub fn assert_no_secret(&self, what: &str, text: &str) {
        let mut secrets = self.service.issued.lock().unwrap().clone();
        secrets.extend(self.service.sessions.lock().unwrap().iter().cloned());
        secrets.extend([KEY, ACTIVATION, BRIDGE_TOKEN, SESSION_CODE].map(String::from));
        for secret in secrets {
            assert!(!text.contains(&secret), "{what} leaks a secret: {text}");
        }
    }
}

pub fn fixture() -> Fixture {
    fixture_with(Duration::from_secs(5))
}

/// `store_timeout` is the credential store's per-call timeout.
pub fn fixture_with(store_timeout: Duration) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(TestBackend::default());
    let store = Store::open(
        Config::new(Namespace::new("rk-license-server-test").unwrap())
            .backend(backend.clone())
            .timeout(store_timeout),
    );
    assert!(
        !store.guard_active(),
        "a credential guard variable replaced the test store"
    );
    let service = Arc::new(Service::new());
    let server = Server::start(service.clone());
    let mut config = LicenseClientConfig::new(
        APP,
        "licence-test.example",
        "1.0.0",
        signing_key().verifying_key().to_bytes(),
        store.clone(),
        dir.path().join("license"),
    )
    .unwrap();
    // The one difference from a product transport: plain HTTP to the loopback address.
    config.http.https_only = false;
    config.http.address_policy =
        AddressPolicy::default().allow_if(vec!["127.0.0.1".into()], |ip| ip.is_loopback());
    Fixture {
        dir,
        backend,
        store,
        service,
        server,
        config,
    }
}
