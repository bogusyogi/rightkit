//! Contract C4 end to end. Cloudflare and the identity provider are scripted; the vault behind the
//! claim is the real `SyncService`, so a ticket from this service is checked by the code a user's
//! Worker runs.

#![cfg(not(target_arch = "wasm32"))]
#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD, HEXLOWER};
use ed25519_dalek::{Signer, SigningKey};
use rightkit_account_client::{AppProfile, PRANA, WARD};
use rightkit_account_service::client::{self, account_pw_verifier};
use rightkit_account_service::{
    totp_code, Account, AccountConfig, AccountRequest, AccountService, AccountStore, Browser,
    Error, HeldPermissions, HttpCall, HttpReply, MemoryAccountStore, OidcProvider, Outbound,
    ProvisionRequest, Provisioner, Result, SellRightSessions, Sessions, CF_API_BASE, CF_REVOKE_URL,
    CF_TOKEN_URL, CLEANUP_CRON,
};
use rightkit_account_service::{BundleSource, CloudflareSetupProvisioner};
use rightkit_cloudflare_setup::{sha256_hex, WorkerBundle, WorkerModulePart};
use rightkit_vault_sync::{DeviceKeys, RosterEntry};
use rightkit_vault_sync_server::{
    proof_transcript, rotate_transcript, HttpRequest, HttpResponse, KdfCost, ServiceConfig,
    SqliteSyncStore, SyncService, Ticket, ACCESS_TICKET_DOMAIN, ACCOUNT_SERVICE_ORIGIN,
    ACTION_RECOVER, LEVEL1_SESSION_DOMAIN, RECOVERY_SESSION_DOMAIN, RECOVERY_TICKET_DOMAIN,
};
use rsa::pkcs1v15::SigningKey as RsaSigningKey;
use rsa::signature::SignatureEncoding;
use rsa::traits::PublicKeyParts;
use serde_json::{json, Value};
use sha2::Sha256;

type Outcome = core::result::Result<(), Box<dyn std::error::Error>>;

const NOW: i64 = 1_800_000_000_000;
const WORKER_URL: &str = "https://ward-vault.someone.workers.dev";
const REDIRECT: &str = "https://ward.example.com/cloudflare";
const VERIFIER: &str = "made-up-pkce-verifier-made-up-pkce-verifier-0001";

fn run<F: std::future::Future>(future: F) -> F::Output {
    match tokio::runtime::Builder::new_current_thread().build() {
        Ok(runtime) => runtime.block_on(future),
        Err(err) => unreachable!("no runtime: {err}"),
    }
}

type Vault = Rc<RefCell<Option<Rc<SyncService<SqliteSyncStore>>>>>;

/// Everything outside the two services.
#[derive(Default)]
struct World {
    vault: Vault,
    /// Every call made, as `METHOD url`.
    calls: Rc<RefCell<Vec<String>>>,
    revoked: Rc<RefCell<Vec<String>>>,
    revoke_fails: Rc<Cell<bool>>,
    /// The PKCE verifier the fake expects; a caller sets its own.
    verifier: Rc<RefCell<String>>,
    /// The next claim reaches the vault and its answer does not come back.
    lose_claim_reply: Rc<Cell<bool>>,
    jwks: Rc<RefCell<Value>>,
    shop: Rc<Shop>,
    /// The person's role in their Cloudflare account, and which account that is; the owner of `cfaccount1` when unset.
    role: Rc<Cell<Option<&'static str>>>,
    /// The consent covers a second account of the person's too.
    owns_two: Rc<Cell<bool>>,
    cloudflare: Rc<Cell<Option<&'static str>>>,
    account_name: Rc<Cell<Option<&'static str>>>,
}

const SHOP_ME: &str = "https://shop.example.com/v1/shop/auth/me";
const WEB: &str = "https://ward.example.com";

/// The store engine: the forwarded cookie to the `/me` answer.
#[derive(Default)]
struct Shop {
    sessions: RefCell<BTreeMap<String, Value>>,
    down: Cell<bool>,
    /// The headers of every `/me` call.
    seen: RefCell<Vec<Vec<(&'static str, String)>>>,
}

impl Shop {
    fn sign_in(&self, token: &str, id: &str, email: &str) {
        self.sessions.borrow_mut().insert(
            format!("sr_cust={token}"),
            json!({"id": id, "email": email, "emailVerified": true}),
        );
    }

    fn me(&self, headers: Vec<(&'static str, String)>) -> Result<HttpReply> {
        self.seen.borrow_mut().push(headers.clone());
        if self.down.get() {
            return reply(503, json!({}));
        }
        let cookie = headers.iter().find(|(name, _)| *name == "cookie");
        match cookie.and_then(|(_, value)| self.sessions.borrow().get(value).cloned()) {
            Some(me) => reply(200, me),
            None => reply(401, json!({})),
        }
    }
}

impl Clone for World {
    fn clone(&self) -> Self {
        Self {
            vault: self.vault.clone(),
            calls: self.calls.clone(),
            revoked: self.revoked.clone(),
            revoke_fails: self.revoke_fails.clone(),
            verifier: self.verifier.clone(),
            lose_claim_reply: self.lose_claim_reply.clone(),
            jwks: self.jwks.clone(),
            shop: self.shop.clone(),
            role: self.role.clone(),
            owns_two: self.owns_two.clone(),
            cloudflare: self.cloudflare.clone(),
            account_name: self.account_name.clone(),
        }
    }
}

fn reply(status: u16, body: Value) -> Result<HttpReply> {
    Ok(HttpReply {
        status,
        body: body.to_string().into_bytes(),
    })
}

fn form(body: Option<Vec<u8>>) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(&body.unwrap_or_default())
        .into_owned()
        .collect()
}

#[async_trait(?Send)]
impl Outbound for World {
    async fn send(&self, call: HttpCall) -> Result<HttpReply> {
        self.calls
            .borrow_mut()
            .push(format!("{} {}", call.method, call.url));
        if call.url == SHOP_ME {
            return self.shop.me(call.headers);
        }
        if call.url == CF_TOKEN_URL {
            let form = form(call.body);
            let chosen = self.verifier.borrow().clone();
            let expected = if chosen.is_empty() {
                VERIFIER
            } else {
                chosen.as_str()
            };
            assert_eq!(
                form.get("code_verifier").map(String::as_str),
                Some(expected)
            );
            return match form.get("code").map(String::as_str) {
                Some("good-code") => reply(200, json!({"access_token": "made-up-token"})),
                _ => reply(400, json!({"error": "invalid_grant"})),
            };
        }
        if call.url == CF_REVOKE_URL {
            let token = form(call.body).remove("token").unwrap_or_default();
            if self.revoke_fails.get() {
                return reply(500, json!({}));
            }
            self.revoked.borrow_mut().push(token);
            return reply(200, json!({}));
        }
        if let Some(path) = call.url.strip_prefix(CF_API_BASE) {
            let result = match path {
                "/accounts?per_page=50" => {
                    let first = self.cloudflare.get().unwrap_or("cfaccount1");
                    let mut first = json!({"id": first});
                    if let Some(name) = self.account_name.get() {
                        set(&mut first, "name", json!(name));
                    }
                    if self.owns_two.get() {
                        json!([first, {"id": "cfaccount2"}])
                    } else {
                        json!([first])
                    }
                }
                "/memberships?status=accepted&per_page=50" => {
                    let role = self
                        .role
                        .get()
                        .unwrap_or("Super Administrator - All Privileges");
                    json!([
                        {"status": "accepted", "account": {"id": self.cloudflare.get().unwrap_or("cfaccount1")}, "roles": [role]},
                        {"status": "accepted", "account": {"id": "cfaccount2"}, "roles": ["Super Administrator - All Privileges"]},
                        {"status": "accepted", "account": {"id": "cfaccount2"}, "roles": ["Super Administrator - All Privileges"]}])
                }
                "/accounts/cfaccount2/workers/subdomain" => json!({"subdomain": "someone"}),
                "/accounts/cfaccount2/workers/scripts" => json!([{"id": "ward-vault"}]),
                "/accounts/cfaccount1/workers/subdomain" => json!({"subdomain": "someone"}),
                "/accounts/cfaccount1/workers/scripts" => json!([{"id": "ward-vault"}]),
                _ => return reply(404, json!({})),
            };
            return reply(200, json!({"success": true, "result": result}));
        }
        if call.url == "https://www.googleapis.com/oauth2/v3/certs" {
            return reply(200, self.jwks.borrow().clone());
        }
        if let Some(path) = call.url.strip_prefix(WORKER_URL) {
            let authorization = call
                .headers
                .iter()
                .find(|(name, _)| *name == "authorization")
                .map(|(_, value)| value.clone());
            let res = vault_call(&self.vault, "POST", path, authorization, call.body, NOW).await;
            if path == "/v2/owner/claim" && self.lose_claim_reply.replace(false) {
                return Err(Error::upstream());
            }
            return Ok(HttpReply {
                status: res.status,
                body: res.body,
            });
        }
        Err(Error::upstream())
    }
}

async fn vault_call(
    vault: &Vault,
    method: &str,
    path: &str,
    authorization: Option<String>,
    body: Option<Vec<u8>>,
    now_ms: i64,
) -> HttpResponse {
    // Cloned out, so no borrow is held while the call runs.
    let current = vault.borrow().clone();
    let Some(service) = current else {
        return HttpResponse {
            status: 404,
            headers: Vec::new(),
            body: Vec::new(),
        };
    };
    service
        .handle_request(HttpRequest {
            method: method.to_owned(),
            path: path.to_owned(),
            authorization,
            origin: WORKER_URL.to_owned(),
            body: body.unwrap_or_default(),
            now_ms,
            ..HttpRequest::default()
        })
        .await
}

/// The vault's database, which outlives each upload.
struct VaultDb(PathBuf);

impl VaultDb {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "account-routes-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for VaultDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Stands where `rightkit-cloudflare-setup` does: "deploys" a vault with the vars it was given.
struct FakeProvisioner {
    vault: Vault,
    database: VaultDb,
    crons: Rc<RefCell<Vec<String>>>,
}

#[async_trait(?Send)]
impl Provisioner for FakeProvisioner {
    async fn provision(&self, access_token: &str, request: &ProvisionRequest) -> Result<String> {
        assert_eq!(access_token, "made-up-token");
        assert!(request.claim_secret.len() >= 32);
        *self.crons.borrow_mut() = request.crons.clone();
        let mut vars = request.vars.clone();
        vars.insert(
            "ENROLMENT_CLAIM_SECRET".to_owned(),
            request.claim_secret.clone(),
        );
        vars.insert(
            "SYNC_JWT_SECRET".to_owned(),
            "made-up-jwt-secret-for-the-test-vault-0123456789".to_owned(),
        );
        let config = ServiceConfig::from_env_lookup(|key| vars.get(key).cloned())?;
        // An upload replaces the code and settings and keeps the database.
        let store = SqliteSyncStore::open(self.database.0.join("vault.db"))?;
        *self.vault.borrow_mut() = Some(Rc::new(SyncService::new(store, config)));
        assert_eq!(request.cloudflare_account, "cfaccount1");
        Ok(format!("{WORKER_URL}/"))
    }
}

struct Harness {
    service: AccountService<MemoryAccountStore, World, FakeProvisioner>,
    world: World,
    crons: Rc<RefCell<Vec<String>>>,
    now: Cell<i64>,
}

impl Harness {
    fn new() -> Self {
        Self::for_app(&WARD)
    }

    fn for_app(app: &'static AppProfile) -> Self {
        let world = World::default();
        let crons = Rc::new(RefCell::new(Vec::new()));
        let provisioner = FakeProvisioner {
            vault: world.vault.clone(),
            database: VaultDb::new(),
            crons: crons.clone(),
        };
        let config = AccountConfig {
            app,
            ticket_seed: [5; 32],
            cf_client_id: "made-up-client".to_owned(),
            cf_redirect_uris: vec![REDIRECT.to_owned()],
            web_origin: "https://ward.example.com".to_owned(),
            site_sign_in_only: false,
            providers: vec![OidcProvider::google(vec![
                "made-up-google-client".to_owned()
            ])],
        };
        let mut service = AccountService::new(
            MemoryAccountStore::default(),
            world.clone(),
            provisioner,
            config,
        )
        .with_held_permissions(HeldPermissions::default());
        let sessions = SellRightSessions::new(
            world.clone(),
            "https://shop.example.com",
            "ward-shop",
            "ward.example.com",
        );
        if let Some(sessions) = sessions {
            service = service.with_sessions(Box::new(sessions));
        }
        Self {
            service,
            world,
            crons,
            now: Cell::new(NOW),
        }
    }

    fn post(&self, route: &str, body: &Value) -> (u16, Value) {
        self.post_from("192.0.2.1", route, body)
    }

    fn post_from(&self, ip: &str, route: &str, body: &Value) -> (u16, Value) {
        let bytes = body.to_string().into_bytes();
        let path = format!("/api/account/v1{route}");
        let res = run(self.service.handle(AccountRequest {
            method: "POST",
            path: &path,
            content_type: Some("application/json"),
            client_ip: Some(ip),
            body: &bytes,
            now_ms: self.now.get(),
        }));
        (
            res.status,
            serde_json::from_slice(&res.body).unwrap_or(Value::Null),
        )
    }

    fn browser(
        &self,
        route: &str,
        body: &Value,
        origin: Option<&str>,
        cookie: &str,
    ) -> (u16, Value) {
        let bytes = body.to_string().into_bytes();
        let path = format!("/api/account/v1{route}");
        let res = run(self.service.handle_browser(
            AccountRequest {
                method: "POST",
                path: &path,
                content_type: Some("application/json"),
                client_ip: Some("192.0.2.1"),
                body: &bytes,
                now_ms: self.now.get(),
            },
            Browser {
                origin,
                cookie: Some(cookie),
            },
        ));
        (
            res.status,
            serde_json::from_slice(&res.body).unwrap_or(Value::Null),
        )
    }

    fn session(&self, cookie: &str) -> (u16, Value) {
        self.browser("/session", &json!({}), Some(WEB), cookie)
    }

    fn vault(
        &self,
        method: &str,
        path: &str,
        authorization: &str,
        body: Option<Value>,
    ) -> HttpResponse {
        run(vault_call(
            &self.world.vault,
            method,
            path,
            Some(authorization.to_owned()),
            body.map(|b| b.to_string().into_bytes()),
            self.now.get(),
        ))
    }
}

fn set(body: &mut Value, name: &str, value: Value) {
    if let Some(map) = body.as_object_mut() {
        map.insert(name.to_owned(), value);
    }
}

fn code(body: &Value) -> &str {
    body.pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn string(body: &Value, name: &str) -> core::result::Result<String, String> {
    body.get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("no {name} in {body}"))
}

fn login_body(email: &str) -> Value {
    json!({"email": email, "account_pw_verifier": "11".repeat(32)})
}

fn proof_key() -> SigningKey {
    SigningKey::from_bytes(&[9; 32])
}

fn provision_body(
    level1_session: &str,
    account_id: &str,
) -> core::result::Result<Value, rightkit_vault_sync::Error> {
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    Ok(json!({
        "level1_session": level1_session,
        "oauth_code": "good-code",
        "code_verifier": VERIFIER,
        "redirect_uri": REDIRECT,
        "worker_bundle_hashes": {"index.js": "ab".repeat(32)},
        "public_key": HEXLOWER.encode(proof_key().verifying_key().as_bytes()),
        "salt": "07".repeat(16),
        "kdf": {"memory_kib": 65536, "iterations": 3, "lanes": 4},
        "owner_claim": {"entry": RosterEntry::bootstrap(account_id, &device)},
    }))
}

/// Sign up, connect, then read the vault with a ticket and a proof: the lead's check.
#[test]
fn sign_up_connect_and_open_the_vault() -> Outcome {
    let harness = Harness::new();
    let (status, body) = harness.post("/signup/email", &login_body("Person@Example.COM"));
    assert_eq!(status, 200, "{body}");
    let account_id = string(&body, "account_id")?;

    let (status, body) = harness.post("/login/email", &login_body("person@example.com"));
    assert_eq!(status, 200, "{body}");
    assert!(body.get("sync_worker_url").is_none());
    let access_ticket = string(&body, "access_ticket")?;
    let session = string(&body, "level1_session")?;
    assert!(Ticket::decode(LEVEL1_SESSION_DOMAIN, &session).is_some());

    // Contracts v1.3: a vault access_ticket is never accepted as a level1_session on /cf/provision.
    let (status, refused) = harness.post(
        "/cf/provision",
        &provision_body(&access_ticket, &account_id)?,
    );
    assert_eq!(
        (status, code(&refused)),
        (401, "ticket_refused"),
        "{refused}"
    );

    let request = provision_body(&session, &account_id)?;
    let (status, body) = harness.post("/cf/provision", &request);
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    assert_eq!(*harness.world.revoked.borrow(), ["made-up-token"]);
    assert_eq!(*harness.crons.borrow(), [CLEANUP_CRON]);

    // The session ticket is spent.
    let (_, body) = harness.post("/cf/provision", &request);
    assert_eq!(code(&body), "ticket_refused");

    // The store holds a login, an address and the two email-route values.
    let stored = harness.service.store().dump()?;
    assert_eq!(stored.len(), 1);
    let account = stored.first().ok_or("no account")?;
    assert_eq!(account.login_identity, "email:person@example.com");
    assert_eq!(account.sync_worker_url.as_deref(), Some(WORKER_URL));
    let dump = format!("{stored:?}");
    assert!(!dump.contains("made-up-token"));
    assert!(
        !dump.contains(&"11".repeat(32)),
        "the verifier is hashed again"
    );

    // A later sign-in resolves the vault and issues a ticket it accepts (and refuses level1_session).
    let (status, body) = harness.post("/login/email", &login_body("person@example.com"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    let ticket = string(&body, "access_ticket")?;
    let l1_session = string(&body, "level1_session")?;
    assert_eq!(
        harness
            .vault(
                "POST",
                "/v2/auth/challenge",
                &format!("Bearer {l1_session}"),
                None
            )
            .status,
        401,
        "the sync Worker must refuse a level1_session token"
    );
    let bearer = format!("Bearer {ticket}");
    assert_eq!(
        harness.vault("GET", "/v2/sync/log", &bearer, None).status,
        401
    );

    let challenge = harness.vault("POST", "/v2/auth/challenge", &bearer, None);
    assert_eq!(challenge.status, 200);
    let challenge: Value = serde_json::from_slice(&challenge.body)?;
    let nonce_hex = string(&challenge, "nonce")?;
    let nonce: [u8; 16] = HEXLOWER
        .decode(nonce_hex.as_bytes())?
        .try_into()
        .map_err(|_| "nonce")?;
    let expires_at = challenge
        .get("expires_at")
        .and_then(Value::as_u64)
        .ok_or("expiry")?;
    let signature = proof_key()
        .sign(&proof_transcript(
            &account_id,
            WORKER_URL,
            "prove",
            &nonce,
            expires_at,
        ))
        .to_bytes();
    let proved = harness.vault(
        "POST",
        "/v2/auth/prove",
        "",
        Some(json!({"nonce": nonce_hex, "signature": HEXLOWER.encode(&signature)})),
    );
    assert_eq!(proved.status, 200);
    let session = string(&serde_json::from_slice(&proved.body)?, "session")?;
    let log = harness.vault("GET", "/v2/sync/log", &format!("Bearer {session}"), None);
    assert_eq!(log.status, 200);
    Ok(())
}

#[test]
fn the_permission_is_revoked_when_set_up_fails_and_a_vault_is_never_moved() -> Outcome {
    let harness = Harness::new();
    let (_, body) = harness.post("/signup/email", &login_body("a@example.com"));
    let first = string(&body, "account_id")?;
    let ticket = |email: &str| -> core::result::Result<String, String> {
        let (_, body) = harness.post_from("198.51.100.9", "/login/email", &login_body(email));
        string(&body, "level1_session")
    };

    // A claim the vault refuses (an entry that is not a root self-enrolment).
    let mut bad = provision_body(&ticket("a@example.com")?, &first)?;
    if let Some(seq) = bad.pointer_mut("/owner_claim/entry/seq") {
        *seq = json!(2);
    }
    let (status, body) = harness.post("/cf/provision", &bad);
    assert_eq!((status, code(&body)), (502, "claim_failed"), "{body}");
    assert_eq!(harness.world.revoked.borrow().len(), 1);

    // An unrevoked permission is an error, though the vault is recorded.
    harness.world.revoke_fails.set(true);
    let (status, body) = harness.post(
        "/cf/provision",
        &provision_body(&ticket("a@example.com")?, &first)?,
    );
    assert_eq!((status, code(&body)), (502, "revoke_failed"), "{body}");
    harness.world.revoke_fails.set(false);
    // Running it again upgrades the recorded vault.
    let (status, body) = harness.post(
        "/cf/provision",
        &provision_body(&ticket("a@example.com")?, &first)?,
    );
    assert_eq!(status, 200, "{body}");

    // A second account cannot take over the vault already in that Cloudflare account.
    let (_, body) = harness.post("/signup/email", &login_body("b@example.com"));
    let second = string(&body, "account_id")?;
    let (status, body) = harness.post(
        "/cf/provision",
        &provision_body(&ticket("b@example.com")?, &second)?,
    );
    assert_eq!((status, code(&body)), (409, "vault_taken"), "{body}");

    // Nor may a claim name an account other than the ticket's.
    let (status, _) = harness.post(
        "/cf/provision",
        &provision_body(&ticket("b@example.com")?, &first)?,
    );
    assert_eq!(status, 400);
    Ok(())
}

#[test]
fn only_the_owner_of_the_same_cloudflare_account_proves_or_sets_up_a_vault() -> Outcome {
    let harness = Harness::new();
    let prove =
        json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT});
    let (_, body) = harness.post("/signup/email", &login_body("a@example.com"));
    let account_id = string(&body, "account_id")?;
    let set_up = || -> core::result::Result<(u16, Value), Box<dyn std::error::Error>> {
        let (_, body) = harness.post("/login/email", &login_body("a@example.com"));
        let session = string(&body, "level1_session")?;
        Ok(harness.post("/cf/provision", &provision_body(&session, &account_id)?))
    };
    harness.world.role.set(Some("Workers Platform Admin"));
    let (status, body) = set_up()?;
    assert_eq!((status, code(&body)), (403, "not_the_owner"), "{body}");
    assert!(
        harness.world.vault.borrow().is_none(),
        "nothing was installed"
    );

    harness.world.role.set(None);
    harness.world.owns_two.set(true);
    let (status, body) = set_up()?;
    assert_eq!((status, code(&body)), (409, "choose_cloudflare_account"));
    assert!(
        harness.world.vault.borrow().is_none(),
        "nothing was installed"
    );
    harness.world.owns_two.set(false);
    assert_eq!(set_up()?.0, 200);
    for role in [
        "Administrator",
        "Administrator Read Only",
        "Workers Platform (Read-only)",
        "",
    ] {
        harness.world.role.set(Some(role));
        let (status, body) = harness.post("/recover/cf-prove", &prove);
        assert_eq!((status, code(&body)), (403, "not_proven"), "{role}");
    }
    // The owner of another Cloudflare account that has the vault's address now.
    harness.world.role.set(None);
    harness.world.cloudflare.set(Some("cfaccount2"));
    let (status, body) = harness.post("/recover/cf-prove", &prove);
    assert_eq!((status, code(&body)), (403, "not_proven"), "{body}");
    harness.world.cloudflare.set(None);
    assert_eq!(harness.post("/recover/cf-prove", &prove).0, 200);
    Ok(())
}

#[test]
fn proving_the_cloudflare_account_yields_a_recovery_ticket() -> Outcome {
    let harness = Harness::new();
    let prove =
        json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT});
    let (status, body) = harness.post("/recover/cf-prove", &prove);
    assert_eq!((status, code(&body)), (403, "not_proven"), "{body}");

    let (_, body) = harness.post("/signup/email", &login_body("a@example.com"));
    let account_id = string(&body, "account_id")?;
    let (_, body) = harness.post("/login/email", &login_body("a@example.com"));
    let session = string(&body, "level1_session")?;
    let (status, _) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200);

    let (status, body) = harness.post("/recover/cf-prove", &prove);
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "account_id")?, account_id);
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    assert!(body.get("level1_session").is_none());
    let recovery_session = string(&body, "recovery_session")?;
    let decoded_session = Ticket::decode(RECOVERY_SESSION_DOMAIN, &recovery_session)
        .ok_or("not a recovery session")?;
    assert_eq!(decoded_session.ticket.account_id, account_id);
    assert_eq!(decoded_session.ticket.worker_origin, ACCOUNT_SERVICE_ORIGIN);
    let recovery = string(&body, "recovery_ticket")?;
    let decoded =
        Ticket::decode(RECOVERY_TICKET_DOMAIN, &recovery).ok_or("not a recovery ticket")?;
    assert_eq!(decoded.ticket.account_id, account_id);
    assert_eq!(decoded.ticket.worker_origin, WORKER_URL);
    let access = string(&body, "access_ticket")?;
    let decoded_access =
        Ticket::decode(ACCESS_TICKET_DOMAIN, &access).ok_or("not an access ticket")?;
    assert_eq!(decoded_access.ticket.account_id, account_id);
    assert_eq!(decoded_access.ticket.worker_origin, WORKER_URL);
    assert!(Ticket::decode(ACCESS_TICKET_DOMAIN, &recovery).is_none());
    assert!(Ticket::decode(RECOVERY_SESSION_DOMAIN, &recovery).is_none());
    assert!(Ticket::decode(RECOVERY_TICKET_DOMAIN, &recovery_session).is_none());
    assert_eq!(harness.world.revoked.borrow().len(), 3);

    // Contracts v1.4: recovery_session is refused by the Worker.
    let session_at_worker = harness.vault(
        "GET",
        "/v2/auth/header",
        &format!("Bearer {recovery_session}"),
        None,
    );
    assert_eq!(session_at_worker.status, 401);

    // Contracts 1.2: a recovery ticket alone replaces no proof key.
    let new_pk = SigningKey::from_bytes(&[10; 32]).verifying_key().to_bytes();
    let new_salt = [8u8; 16];
    let unsigned = harness.vault(
        "POST",
        "/v2/auth/rotate",
        "",
        Some(json!({
            "public_key": HEXLOWER.encode(&new_pk),
            "salt": HEXLOWER.encode(&new_salt),
            "kdf": {"memory_kib": 65536, "iterations": 3, "lanes": 4},
            "recovery_ticket": recovery,
        })),
    );
    assert_eq!(unsigned.status, 401);

    // Contracts 1.2: GET /v2/auth/header gives a nonce; an enrolled device signs the rotate.
    let header_res = harness.vault(
        "GET",
        "/v2/auth/header",
        &format!("Bearer {recovery}"),
        None,
    );
    assert_eq!(header_res.status, 200);
    let header_json: Value = serde_json::from_slice(&header_res.body)?;
    let nonce_hex = string(&header_json, "nonce")?;
    let nonce: [u8; 16] = HEXLOWER
        .decode(nonce_hex.as_bytes())?
        .try_into()
        .map_err(|_| "nonce")?;
    let expires_at = header_json
        .get("expires_at")
        .and_then(Value::as_u64)
        .ok_or("expiry")?;
    let enrolled = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let _recover_sig = enrolled.sign(&proof_transcript(
        &account_id,
        WORKER_URL,
        ACTION_RECOVER,
        &nonce,
        expires_at,
    ));
    let rotate_sig = enrolled.sign(&rotate_transcript(
        &account_id,
        WORKER_URL,
        &nonce,
        expires_at,
        &new_pk,
        &new_salt,
        KdfCost {
            memory_kib: 65536,
            iterations: 3,
            lanes: 4,
        },
    ));
    let replaced = harness.vault(
        "POST",
        "/v2/auth/rotate",
        "",
        Some(json!({
            "public_key": HEXLOWER.encode(&new_pk),
            "salt": HEXLOWER.encode(&new_salt),
            "kdf": {"memory_kib": 65536, "iterations": 3, "lanes": 4},
            "recovery_ticket": recovery,
            "nonce": nonce_hex,
            "signature": HEXLOWER.encode(&rotate_sig),
        })),
    );
    assert_eq!(replaced.status, 200);

    // A code Cloudflare rejects, or a redirect not registered, proves nothing.
    let mut wrong = prove.clone();
    set(&mut wrong, "oauth_code", json!("bad-code"));
    let (status, _) = harness.post("/recover/cf-prove", &wrong);
    assert_eq!(status, 401);
    let mut elsewhere = prove;
    set(
        &mut elsewhere,
        "redirect_uri",
        json!("https://attacker.example/cb"),
    );
    let (status, _) = harness.post("/recover/cf-prove", &elsewhere);
    assert_eq!(status, 400);
    Ok(())
}

#[test]
fn the_email_route_checks_password_and_authenticator_and_limits_guesses() -> Outcome {
    let harness = Harness::new();
    let seed = [3u8; 20];
    let mut signup = login_body("a@example.com");
    set(&mut signup, "totp_seed", json!(BASE32_NOPAD.encode(&seed)));
    assert_eq!(harness.post("/signup/email", &signup).0, 200);
    let (status, body) = harness.post("/signup/email", &signup);
    assert_eq!((status, code(&body)), (409, "account_exists"));

    let (status, body) = harness.post("/login/email", &login_body("a@example.com"));
    assert_eq!((status, code(&body)), (401, "totp_required"));

    let step = u64::try_from(NOW / 1000 / 30)?;
    let mut login = login_body("a@example.com");
    set(
        &mut login,
        "totp_code",
        json!(totp_code(&seed, step).ok_or("code")?),
    );
    assert_eq!(harness.post("/login/email", &login).0, 200);
    // A code signs in once.
    let (status, body) = harness.post("/login/email", &login);
    assert_eq!((status, code(&body)), (401, "login_refused"));

    // A wrong password and an unknown address answer alike, and both run out.
    let mut wrong = login_body("a@example.com");
    set(&mut wrong, "account_pw_verifier", json!("22".repeat(32)));
    for (ip, body) in [
        ("203.0.113.5", &wrong),
        ("203.0.113.6", &login_body("nobody@example.com")),
    ] {
        for _ in 0..5 {
            let (status, body) = harness.post_from(ip, "/login/email", body);
            assert_eq!((status, code(&body)), (401, "login_refused"));
        }
        let (status, body) = harness.post_from(ip, "/login/email", body);
        assert_eq!((status, code(&body)), (429, "rate_limited"));
    }
    Ok(())
}

#[test]
fn a_stranger_cannot_lock_an_owner_out_of_sign_in() -> Outcome {
    let harness = Harness::new();
    let owner = login_body("a@example.com");
    assert_eq!(harness.post("/signup/email", &owner).0, 200);
    let mut wrong = login_body("a@example.com");
    set(&mut wrong, "account_pw_verifier", json!("22".repeat(32)));
    for ip in ["203.0.113.5", "203.0.113.6"] {
        for _ in 0..6 {
            harness.post_from(ip, "/login/email", &wrong);
        }
        assert_eq!(harness.post_from(ip, "/login/email", &wrong).0, 429);
    }
    assert_eq!(harness.post("/login/email", &owner).0, 200);
    Ok(())
}

#[test]
fn signing_in_to_ones_own_account_does_not_buy_more_guesses() -> Outcome {
    let harness = Harness::new();
    let own = login_body("mine@example.com");
    assert_eq!(harness.post("/signup/email", &own).0, 200);
    let guess = login_body("nobody@example.com");
    // The last two callers are one IPv6 network.
    for ips in [["203.0.113.5"; 2], ["2001:db8::1", "2001:db8::2"]] {
        for _ in 0..5 {
            assert_eq!(harness.post_from(ips[0], "/login/email", &guess).0, 401);
        }
        assert_eq!(harness.post_from(ips[0], "/login/email", &own).0, 200);
        assert_eq!(harness.post_from(ips[1], "/login/email", &guess).0, 429);
    }
    Ok(())
}

#[test]
fn twenty_people_at_one_shared_address_all_sign_in() {
    let harness = Harness::new();
    let people: Vec<Value> = (0..20)
        .map(|i| login_body(&format!("p{i}@example.com")))
        .collect();
    for person in &people {
        assert_eq!(harness.post("/signup/email", person).0, 200);
    }
    for person in &people {
        assert_eq!(harness.post("/login/email", person).0, 200);
    }
    // Sign-up is the tighter of the two: twenty a minute from one network.
    let one_more = login_body("p20@example.com");
    assert_eq!(harness.post("/signup/email", &one_more).0, 429);
    harness.now.set(NOW + 60_000);
    assert_eq!(harness.post("/signup/email", &one_more).0, 200);
}

#[test]
fn the_sixth_guess_is_refused_for_that_account_and_network_only() {
    let harness = Harness::new();
    let owner = login_body("a@example.com");
    let neighbour = login_body("b@example.com");
    assert_eq!(harness.post("/signup/email", &owner).0, 200);
    assert_eq!(harness.post("/signup/email", &neighbour).0, 200);
    let mut wrong = login_body("a@example.com");
    set(&mut wrong, "account_pw_verifier", json!("22".repeat(32)));
    for _ in 0..5 {
        assert_eq!(harness.post("/login/email", &wrong).0, 401);
    }
    let (status, body) = harness.post("/login/email", &wrong);
    assert_eq!((status, code(&body)), (429, "rate_limited"));
    assert_eq!(harness.post("/login/email", &neighbour).0, 200);
    assert_eq!(
        harness.post_from("203.0.113.9", "/login/email", &owner).0,
        200
    );
}

#[test]
fn a_network_ceiling_is_not_used_up_by_refused_guesses_and_recovers() {
    let harness = Harness::new();
    let one = login_body("a@example.com");
    for _ in 0..100 {
        harness.post("/login/email", &one);
    }
    // Five of those counted towards the sixty.
    for i in 0..55 {
        let other = login_body(&format!("p{i}@example.com"));
        assert_eq!(harness.post("/login/email", &other).0, 401);
    }
    let next = login_body("next@example.com");
    assert_eq!(harness.post("/login/email", &next).0, 429);
    harness.now.set(NOW + 60_000);
    assert_eq!(harness.post("/login/email", &next).0, 401);
}

#[test]
fn a_blocked_network_leaves_nothing_behind_for_the_logins_it_names() {
    let harness = Harness::new();
    for i in 0..=60 {
        harness.post("/login/email", &login_body(&format!("p{i}@example.com")));
    }
    // Refused by the network's ceiling: they do not count as tries at this login.
    harness.now.set(NOW + 30_000);
    let owner = login_body("owner@example.com");
    for _ in 0..6 {
        assert_eq!(harness.post("/login/email", &owner).0, 429);
    }
    harness.now.set(NOW + 60_000);
    assert_eq!(harness.post("/login/email", &owner).0, 401);
}

#[test]
fn an_ipv6_site_has_a_ceiling_across_its_networks() {
    let harness = Harness::new();
    for i in 0..300 {
        let ip = format!("2001:db8:1:{:x}::1", i / 5);
        let body = login_body(&format!("p{i}@example.com"));
        assert_eq!(harness.post_from(&ip, "/login/email", &body).0, 401);
    }
    let body = login_body("next@example.com");
    let fresh = "2001:db8:1:ffff::1";
    assert_eq!(harness.post_from(fresh, "/login/email", &body).0, 429);
    let elsewhere = "2001:db8:2::1";
    assert_eq!(harness.post_from(elsewhere, "/login/email", &body).0, 401);
    harness.now.set(NOW + 60_000);
    assert_eq!(harness.post_from(fresh, "/login/email", &body).0, 401);
}

fn google_token(
    key: &RsaSigningKey<Sha256>,
    claims: &Value,
) -> core::result::Result<String, serde_json::Error> {
    let head = BASE64URL_NOPAD.encode(&serde_json::to_vec(&json!({"alg": "RS256", "kid": "k1"}))?);
    let body = BASE64URL_NOPAD.encode(&serde_json::to_vec(claims)?);
    let signature = key.sign(format!("{head}.{body}").as_bytes()).to_vec();
    Ok(format!(
        "{head}.{body}.{}",
        BASE64URL_NOPAD.encode(&signature)
    ))
}

#[test]
fn a_google_token_signs_in_once_and_only_when_it_is_ours() -> Outcome {
    let mut rng = getrandom::rand_core::UnwrapErr(getrandom::SysRng);
    let private = rsa::PrivateKey::new(&mut rng, 2048)?;
    let number = |n: &rsa::BoxedUint| BASE64URL_NOPAD.encode(&n.to_be_bytes_trimmed_vartime());
    let harness = Harness::new();
    *harness.world.jwks.borrow_mut() = json!({"keys": [{
        "kty": "RSA", "kid": "k1",
        "n": number(private.as_ref().n()),
        "e": number(private.as_ref().e()),
    }]});
    let key = RsaSigningKey::<Sha256>::new(private);

    let now = NOW / 1000;
    let claims = json!({
        "iss": "https://accounts.google.com", "aud": "made-up-google-client",
        "sub": "1234567890", "iat": now, "exp": now + 3600, "nonce": "n-1",
    });
    let token = google_token(&key, &claims)?;
    let login = json!({"provider": "google", "id_token": token, "nonce": "n-1"});
    let (status, body) = harness.post("/login/oauth", &login);
    assert_eq!(status, 200, "{body}");
    let account_id = string(&body, "account_id")?;
    assert_eq!(harness.post("/login/oauth", &login).0, 401, "replayed");

    let mut later = claims.clone();
    set(&mut later, "iat", json!(now + 1));
    let again =
        json!({"provider": "google", "id_token": google_token(&key, &later)?, "nonce": "n-1"});
    let (_, body) = harness.post("/login/oauth", &again);
    assert_eq!(string(&body, "account_id")?, account_id);

    for (field, value) in [
        ("aud", json!("someone-else")),
        ("iss", json!("https://evil.example")),
        ("exp", json!(now - 1)),
        ("iat", json!(now - 3600)),
        ("nonce", json!("n-2")),
    ] {
        let mut bad = claims.clone();
        set(&mut bad, field, value);
        let body =
            json!({"provider": "google", "id_token": google_token(&key, &bad)?, "nonce": "n-1"});
        assert_eq!(
            harness
                .post_from(
                    &format!("203.0.113.{}", field.len() + 20),
                    "/login/oauth",
                    &body
                )
                .0,
            401,
            "{field}"
        );
    }
    let unproven = json!({"provider": "cloudflare", "id_token": "x"});
    let (status, body) = harness.post_from("203.0.113.8", "/login/oauth", &unproven);
    assert_eq!((status, code(&body)), (501, "provider_not_available"));
    let stored = harness.service.store().dump()?;
    assert_eq!(stored.len(), 1);
    assert!(stored
        .iter()
        .all(|a| a.password_check.is_none() && a.totp_seed.is_none()));
    Ok(())
}

/// The claim lands and its answer is lost. The retry finds the Worker claimed, and the account must
/// recognise it as its own rather than be refused for good.
#[test]
fn a_lost_claim_answer_does_not_strand_the_account() -> Outcome {
    let harness = Harness::new();
    let (_, body) = harness.post("/signup/email", &login_body("a@example.com"));
    let account_id = string(&body, "account_id")?;
    let (_, body) = harness.post("/login/email", &login_body("a@example.com"));
    harness.world.lose_claim_reply.set(true);
    let session = string(&body, "level1_session")?;
    let (status, body) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    Ok(())
}

/// A permission left standing is reported even when set-up failed too.
#[test]
fn an_unrevoked_permission_is_reported_over_a_set_up_failure() -> Outcome {
    let harness = Harness::new();
    let (_, body) = harness.post("/signup/email", &login_body("a@example.com"));
    let account_id = string(&body, "account_id")?;
    let (_, body) = harness.post("/login/email", &login_body("a@example.com"));
    let mut bad = provision_body(&string(&body, "level1_session")?, &account_id)?;
    if let Some(seq) = bad.pointer_mut("/owner_claim/entry/seq") {
        *seq = json!(2);
    }
    harness.world.revoke_fails.set(true);
    let (status, body) = harness.post("/cf/provision", &bad);
    assert_eq!((status, code(&body)), (502, "revoke_failed"), "{body}");
    Ok(())
}

/// R9 and C4 1.1: the Cloudflare proof binds a new login at once; the old one stops working.
#[test]
fn a_lost_login_is_replaced_after_proving_cloudflare_or_from_a_session() -> Outcome {
    let harness = Harness::new();
    // As a client makes it.
    let email = |address: &str, password: &str| -> core::result::Result<Value, String> {
        let verifier = account_pw_verifier(address, password).ok_or("verifier")?;
        Ok(json!({"email": address, "account_pw_verifier": verifier}))
    };
    let (_, body) = harness.post("/signup/email", &email("a@example.com", "made up one")?);
    let account_id = string(&body, "account_id")?;
    let (_, body) = harness.post("/signup/email", &email("other@example.com", "made up two")?);
    assert!(body.get("account_id").is_some());
    let (_, body) = harness.post("/login/email", &email("a@example.com", "made up one")?);
    let session = string(&body, "level1_session")?;
    let (status, _) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200);

    let prove =
        json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT});
    let (_, body) = harness.post("/recover/cf-prove", &prove);
    let recovery_session = string(&body, "recovery_session")?;
    let bind = |ticket_name: &str, ticket: &str, mut login: Value| {
        set(&mut login, ticket_name, json!(ticket));
        harness.post("/login/bind", &login)
    };

    // Another account's address cannot be taken.
    let (status, body) = bind(
        "recovery_session",
        &recovery_session,
        email("other@example.com", "x made up")?,
    );
    assert_eq!((status, code(&body)), (409, "account_exists"), "{body}");
    // The recovery_session was spent by that attempt.
    let (_, body) = bind(
        "recovery_session",
        &recovery_session,
        email("new@example.com", "made up three")?,
    );
    assert_eq!(code(&body), "ticket_refused");

    let (_, body) = harness.post("/recover/cf-prove", &prove);
    let recovery_session = string(&body, "recovery_session")?;
    // A recovery_session is not a level1_session.
    let (_, body) = bind(
        "level1_session",
        &recovery_session,
        email("new@example.com", "made up three")?,
    );
    assert_eq!(code(&body), "ticket_refused");
    let (status, body) = bind(
        "recovery_session",
        &recovery_session,
        email("new@example.com", "made up three")?,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "account_id")?, account_id);
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    let (status, _) = harness.post("/login/email", &email("a@example.com", "made up one")?);
    assert_eq!(status, 401);

    // A minute later: attempts are limited per address, and a success gives none back.
    harness.now.set(harness.now.get() + 61_000);
    // From a signed-in session: an access_ticket is refused on /login/bind (Contracts v1.3),
    // while level1_session succeeds.
    let (_, body) = harness.post("/login/email", &email("new@example.com", "made up three")?);
    let access = string(&body, "access_ticket")?;
    let l1_session = string(&body, "level1_session")?;
    let mut login = email("new@example.com", "made up three")?;
    set(
        &mut login,
        "totp_seed",
        json!(BASE32_NOPAD.encode(&[4u8; 20])),
    );
    let (status, _) = bind("access_ticket", &access, login.clone());
    assert_eq!(status, 400, "access_ticket field is not accepted");
    let (status, body) = bind("level1_session", &access, login.clone());
    assert_eq!(
        (status, code(&body)),
        (401, "ticket_refused"),
        "a sync Worker access_ticket must never work on /login/bind"
    );
    let (status, body) = bind("level1_session", &l1_session, login);
    assert_eq!(status, 200, "{body}");
    let (_, body) = harness.post("/login/email", &email("new@example.com", "made up three")?);
    assert_eq!(code(&body), "totp_required");
    // Without a ticket nothing is bound.
    let (status, _) = harness.post("/login/bind", &email("evil@example.com", "made up four")?);
    assert_eq!(status, 400);
    Ok(())
}

#[test]
fn worker_recovery_ticket_is_refused_on_login_bind() -> Outcome {
    let harness = Harness::new();
    let email = |address: &str, password: &str| -> core::result::Result<Value, String> {
        let verifier = account_pw_verifier(address, password).ok_or("verifier")?;
        Ok(json!({"email": address, "account_pw_verifier": verifier}))
    };
    let (_, body) = harness.post("/signup/email", &email("a@example.com", "made up one")?);
    let account_id = string(&body, "account_id")?;
    let (_, body) = harness.post("/login/email", &email("a@example.com", "made up one")?);
    let session = string(&body, "level1_session")?;
    let (status, _) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200);
    let (_, body) = harness.post(
        "/recover/cf-prove",
        &json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT}),
    );
    let recovery_ticket = string(&body, "recovery_ticket")?;
    let bind = |ticket_name: &str, ticket: &str, mut login: Value| {
        set(&mut login, ticket_name, json!(ticket));
        harness.post("/login/bind", &login)
    };
    let (status, _) = bind(
        "recovery_ticket",
        &recovery_ticket,
        email("new@example.com", "made up three")?,
    );
    assert_eq!(status, 400, "recovery_ticket field is not accepted");
    let (status, body) = bind(
        "recovery_session",
        &recovery_ticket,
        email("new@example.com", "made up three")?,
    );
    assert_eq!(
        (status, code(&body)),
        (401, "ticket_refused"),
        "Worker-scoped recovery_ticket must never work as recovery_session on /login/bind"
    );
    let (status, body) = bind(
        "level1_session",
        &recovery_ticket,
        email("new@example.com", "made up three")?,
    );
    assert_eq!((status, code(&body)), (401, "ticket_refused"));
    Ok(())
}

// ---- the real set-up, over the service's own outbound seam ----

/// The parts of Cloudflare's API the set-up reads and writes, remembering what was made.
#[derive(Clone, Default)]
struct CloudflareApi {
    made: Rc<RefCell<Vec<String>>>,
    /// The vault is there already, with a bucket bound to it.
    bound: bool,
    settings_down: bool,
    uploads: Rc<RefCell<Vec<String>>>,
}

const DATABASE_ID: &str = "11111111-1111-1111-1111-111111111111";

fn envelope(result: Value) -> Result<HttpReply> {
    reply(
        200,
        json!({"success": true, "errors": [], "messages": [], "result": result}),
    )
}

#[async_trait(?Send)]
impl Outbound for CloudflareApi {
    async fn send(&self, call: HttpCall) -> Result<HttpReply> {
        let Some(path) = call.url.strip_prefix(CF_API_BASE) else {
            return Err(Error::upstream());
        };
        assert!(call
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("authorization")
                && value == "Bearer made-up-token"));
        let path = path.split('?').next().unwrap_or(path);
        let did = format!("{} {path}", call.method);
        self.made.borrow_mut().push(did.clone());
        let sent = String::from_utf8_lossy(call.body.as_deref().unwrap_or_default()).into_owned();
        let base = "/accounts/0123456789abcdef0123456789abcdef";
        let script = format!("{base}/workers/scripts/ward-vault");
        match (call.method, path) {
            ("GET", "/accounts") => {
                envelope(json!([{"id": "0123456789abcdef0123456789abcdef", "name": "made up"}]))
            }
            ("GET", p) if p == format!("{base}/workers/subdomain") => {
                envelope(json!({"subdomain": "someone"}))
            }
            ("GET", p) if p == format!("{base}/workers/scripts") => envelope(if self.bound {
                json!([{"id": "ward-vault"}])
            } else {
                json!([])
            }),
            ("GET", p) if p == format!("{script}/settings") && self.settings_down => {
                reply(500, json!({}))
            }
            ("GET", p) if p == format!("{script}/settings") && self.bound => envelope(json!({
                "tags": ["ward-vault"],
                "bindings": [
                    {"type": "d1", "name": "DB_0", "id": DATABASE_ID},
                    {"type": "r2_bucket", "name": "BLOBS", "bucket_name": "made-up-bucket"},
                ],
            })),
            ("GET", p) if p == format!("{script}/settings") => reply(
                404,
                json!({"success": false, "errors": [{"code": 10007, "message": "not found"}], "result": null}),
            ),
            ("GET", p) if p == format!("{base}/d1/database") => envelope(if self.bound {
                json!([{"uuid": DATABASE_ID, "name": "ward-vault-db"}])
            } else {
                json!([])
            }),
            ("POST", p) if p == format!("{base}/d1/database") => envelope(
                json!({"uuid": "11111111-1111-1111-1111-111111111111", "name": "ward-vault-db"}),
            ),
            ("GET", p) if p == format!("{base}/r2/buckets") => envelope(if self.bound {
                json!({"buckets": [{"name": "made-up-bucket"}]})
            } else {
                json!({"buckets": []})
            }),
            ("POST", p) if p == format!("{base}/r2/buckets") => {
                envelope(json!({"name": "ward-vault-blobs"}))
            }
            ("GET", p) if p == format!("{script}/secrets") => envelope(json!([])),
            ("PUT", p)
                if p == script
                    || p == format!("{script}/secrets")
                    || p == format!("{script}/schedules") =>
            {
                if p == script {
                    self.uploads.borrow_mut().push(sent);
                }
                envelope(json!({}))
            }
            ("PATCH", p) if p == format!("{script}/settings") => envelope(json!({})),
            ("POST", p) if p == format!("{script}/subdomain") => envelope(json!({"enabled": true})),
            _ => unreachable!("the set-up made a call this fake does not know: {did}"),
        }
    }
}

struct FixedBundle(WorkerBundle);

#[async_trait(?Send)]
impl BundleSource for FixedBundle {
    async fn load(&self) -> Result<WorkerBundle> {
        Ok(self.0.clone())
    }
}

/// The provisioner of the hosts over `api`, and one request to it.
fn real_set_up(
    api: &CloudflareApi,
) -> (
    CloudflareSetupProvisioner<CloudflareApi, FixedBundle>,
    ProvisionRequest,
) {
    let code = b"export default {}".to_vec();
    let hash = sha256_hex(&code);
    let provisioner = CloudflareSetupProvisioner {
        outbound: api.clone(),
        bundles: FixedBundle(WorkerBundle {
            main_module: "index.js".to_owned(),
            compatibility_date: "2026-04-01".to_owned(),
            compatibility_flags: Vec::new(),
            parts: vec![WorkerModulePart {
                name: "index.js".to_owned(),
                content_type: "application/javascript+module".to_owned(),
                content: code,
                sha256: hash.clone(),
            }],
        }),
    };
    let request = ProvisionRequest {
        app: &WARD,
        cloudflare_account: "0123456789abcdef0123456789abcdef".to_owned(),
        bundle_hashes: BTreeMap::from([("index.js".to_owned(), hash)]),
        vars: BTreeMap::from([("DEPLOYMENT_MODE".to_owned(), "single-owner".to_owned())]),
        claim_secret: "made-up-claim-secret-0123456789abcdef".to_owned(),
        crons: vec![CLEANUP_CRON.to_owned()],
        now_ms: NOW,
    };
    (provisioner, request)
}

/// `apply_over` in `rightkit-cloudflare-setup`, driven through `Outbound`: the path the Worker host
/// takes. The whole set-up: database, upload, secret, schedule, address.
#[test]
fn the_worker_hosts_set_up_creates_the_vault_and_its_schedule() -> Outcome {
    let api = CloudflareApi::default();
    let (provisioner, request) = real_set_up(&api);
    let url = run(provisioner.provision("made-up-token", &request))?;
    assert_eq!(url, WORKER_URL);
    let made = api.made.borrow();
    for expected in [
        "POST /accounts/0123456789abcdef0123456789abcdef/d1/database",
        "PUT /accounts/0123456789abcdef0123456789abcdef/workers/scripts/ward-vault",
        "PUT /accounts/0123456789abcdef0123456789abcdef/workers/scripts/ward-vault/schedules",
    ] {
        assert!(made.iter().any(|m| m == expected), "{expected} in {made:?}");
    }
    // A new free account has no R2 and would be refused.
    assert!(!made.iter().any(|m| m.contains("/r2/")), "{made:?}");
    Ok(())
}

#[test]
fn setting_up_again_keeps_the_bucket_the_vault_has() -> Outcome {
    let api = CloudflareApi {
        bound: true,
        ..CloudflareApi::default()
    };
    let (provisioner, request) = real_set_up(&api);
    assert_eq!(
        run(provisioner.provision("made-up-token", &request))?,
        WORKER_URL
    );
    let uploads = api.uploads.borrow();
    assert_eq!(uploads.len(), 1);
    assert!(uploads.iter().all(|u| u.contains(r#""type":"r2_bucket""#)
        && u.contains(r#""bucket_name":"made-up-bucket""#)
        && u.contains(r#""name":"BLOBS""#)));
    assert!(!api
        .made
        .borrow()
        .iter()
        .any(|m| m.starts_with("POST") && m.contains("/r2/")));

    // What the Worker has cannot be read: nothing is written over it.
    let api = CloudflareApi {
        bound: true,
        settings_down: true,
        ..CloudflareApi::default()
    };
    let (provisioner, request) = real_set_up(&api);
    let failed = run(provisioner.provision("made-up-token", &request));
    assert!(failed.is_err_and(|e| e.code == "setup_failed"));
    assert!(api.uploads.borrow().is_empty());
    assert!(api.made.borrow().iter().all(|m| m.starts_with("GET")));
    Ok(())
}

/// Both services sign with the same key here, so only the app's own texts tell them apart.
#[test]
fn each_app_opens_its_own_vault_and_refuses_the_others_session() -> Outcome {
    let made = |app: &'static AppProfile| -> core::result::Result<_, Box<dyn std::error::Error>> {
        let harness = Harness::for_app(app);
        let (status, body) = harness.post("/signup/email", &login_body("person@example.com"));
        assert_eq!(status, 200, "{body}");
        let account_id = string(&body, "account_id")?;
        let (status, body) = harness.post("/login/email", &login_body("person@example.com"));
        assert_eq!(status, 200, "{body}");
        Ok((harness, account_id, string(&body, "level1_session")?))
    };
    let (ward, ward_id, ward_session) = made(&WARD)?;
    let (prana, prana_id, prana_session) = made(&PRANA)?;
    let issued = Ticket::decode(PRANA.level1_session_domain, &prana_session)
        .ok_or("not a session of its app")?;
    assert!(issued
        .ticket
        .worker_origin
        .starts_with(&format!("{}#", PRANA.account_origin)));
    assert!(Ticket::decode(LEVEL1_SESSION_DOMAIN, &prana_session).is_none());

    for (harness, session, id) in [
        (&ward, &prana_session, &prana_id),
        (&prana, &ward_session, &ward_id),
    ] {
        let (status, body) = harness.post("/cf/provision", &provision_body(session, id)?);
        assert_eq!((status, code(&body)), (401, "ticket_refused"), "{body}");
    }
    for (harness, session, id, domain) in [
        (&ward, &ward_session, &ward_id, WARD.access_ticket_domain),
        (
            &prana,
            &prana_session,
            &prana_id,
            PRANA.access_ticket_domain,
        ),
    ] {
        // The claim is answered by the real vault, set up for that app.
        let (status, body) = harness.post("/cf/provision", &provision_body(session, id)?);
        assert_eq!(status, 200, "{body}");
        let (status, body) = harness.post("/login/email", &login_body("person@example.com"));
        assert_eq!(status, 200, "{body}");
        assert!(Ticket::decode(domain, &string(&body, "access_ticket")?).is_some());
    }
    Ok(())
}

// ---- the client every platform uses, against this service ----

struct ToService<'a>(&'a Harness);

impl client::Transport for ToService<'_> {
    fn post(&self, request: &client::Request) -> core::result::Result<(u16, Vec<u8>), String> {
        let route = request
            .url
            .strip_prefix(client::ACCOUNT_BASE)
            .ok_or("another host")?;
        let body: Value = serde_json::from_str(&request.body).map_err(|e| e.to_string())?;
        let (status, answer) = self.0.post(route, &body);
        Ok((status, answer.to_string().into_bytes()))
    }
}

#[test]
fn the_client_signs_up_and_in_and_names_each_refusal() -> Outcome {
    use client::ClientError;
    let harness = Harness::new();
    let service = ToService(&harness);
    let account_id = client::sign_up(&service, "Person@Example.com", "made up one")?;
    assert_eq!(
        client::sign_up(&service, "person@example.com", "made up one"),
        Err(ClientError::AccountExists)
    );
    let signed_in = client::sign_in(&service, "person@example.com", "made up one", None)?;
    assert_eq!(signed_in.account_id, account_id);
    assert_eq!(signed_in.sync_worker_url, None);
    assert!(Ticket::decode(ACCESS_TICKET_DOMAIN, &signed_in.access_ticket).is_some());
    assert_eq!(
        client::sign_in(&service, "person@example.com", "wrong made up", None),
        Err(ClientError::Refused)
    );
    assert_eq!(
        client::sign_in(&service, "not-an-address", "made up one", None),
        Err(ClientError::InvalidInput)
    );

    // With an authenticator the code is asked for, then accepted.
    let seed = [6u8; 20];
    let l1_session = signed_in.level1_session;
    assert!(Ticket::decode(LEVEL1_SESSION_DOMAIN, &l1_session).is_some());
    let bind_req = client::bind_email_with_session_request(
        &l1_session,
        "person@example.com",
        "made up one",
        Some(&BASE32_NOPAD.encode(&seed)),
    )?;
    let (status, _) = client::Transport::post(&service, &bind_req)?;
    assert_eq!(status, 200);
    assert_eq!(
        client::sign_in(&service, "person@example.com", "made up one", None),
        Err(ClientError::TotpRequired)
    );
    let code = totp_code(&seed, u64::try_from(NOW / 1000 / 30)?).ok_or("code")?;
    client::sign_in(&service, "person@example.com", "made up one", Some(&code))?;
    Ok(())
}

/// The verifier is made by the caller and is random: the service passes on the one it is given.
#[test]
fn a_caller_chosen_pkce_verifier_reaches_cloudflare_unchanged() -> Outcome {
    let harness = Harness::new();
    let chosen = "a-different-made-up-pkce-verifier-of-43-or-more-characters";
    *harness.world.verifier.borrow_mut() = chosen.to_owned();
    let prove =
        json!({"oauth_code": "good-code", "code_verifier": chosen, "redirect_uri": REDIRECT});
    let (status, body) = harness.post("/recover/cf-prove", &prove);
    assert_eq!((status, code(&body)), (403, "not_proven"), "{body}");
    Ok(())
}

#[test]
fn a_shop_session_gets_what_an_email_login_gets_and_only_its_cookie_is_forwarded() -> Outcome {
    let harness = Harness::new();
    harness.world.shop.sign_in(
        "tok1",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "a@example.com",
    );
    let (status, _) = harness.post("/signup/email", &login_body("b@example.com"));
    assert_eq!(status, 200);
    let (_, email) = harness.post("/login/email", &login_body("b@example.com"));
    let (status, body) = harness.session("sr_admin=secret; sr_cust=tok1; other=private");
    assert_eq!(status, 200, "{body}");
    let names = |v: &Value| v.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>());
    let mut expected = email.clone();
    set(&mut expected, "email", json!("a@example.com"));
    assert_eq!(names(&body), names(&expected));
    assert_eq!(string(&body, "email")?, "a@example.com");
    let session = string(&body, "level1_session")?;
    assert!(Ticket::decode(LEVEL1_SESSION_DOMAIN, &session).is_some());

    let seen = harness.world.shop.seen.borrow();
    let headers = seen.first().ok_or("the store was not asked")?;
    assert_eq!(
        *headers,
        [
            ("accept", "application/json".to_owned()),
            ("cookie", "sr_cust=tok1".to_owned()),
            ("x-store-slug", "ward-shop".to_owned()),
            ("x-forwarded-host", "ward.example.com".to_owned()),
        ]
    );
    Ok(())
}

/// The service takes no host from a request: what a caller forges, in the body or beside the
/// session cookie, leaves the store it asks about unchanged.
#[test]
fn a_forged_host_from_the_caller_changes_nothing_sent_to_the_store() -> Outcome {
    let harness = Harness::new();
    harness.world.shop.sign_in(
        "tok1",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "a@example.com",
    );
    let (status, body) = harness.browser(
        "/session",
        &json!({"host": "evil.example.com", "store": "evil", "identity_origin": "https://evil.example.com"}),
        Some(WEB),
        "host=evil.example.com; x-forwarded-host=evil.example.com; x-store-slug=evil; sr_cust=tok1",
    );
    assert_eq!(status, 200, "{body}");
    let seen = harness.world.shop.seen.borrow();
    let headers = seen.first().ok_or("the store was not asked")?;
    assert!(headers.contains(&("x-forwarded-host", "ward.example.com".to_owned())));
    assert!(headers.contains(&("x-store-slug", "ward-shop".to_owned())));
    assert!(!format!("{headers:?}").contains("evil"));
    Ok(())
}

#[test]
fn a_shop_account_follows_the_customer_id_in_one_store() -> Outcome {
    let harness = Harness::new();
    let elsewhere = Account {
        account_id: "other-store-account".to_owned(),
        login_identity: "sellright:other:1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b".to_owned(),
        sync_worker_url: None,
        password_check: None,
        totp_seed: None,
    };
    assert!(run(harness.service.store().create(&elsewhere))?);
    harness.world.shop.sign_in(
        "tok1",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "a@example.com",
    );
    let (_, body) = harness.session("sr_cust=tok1");
    let first = string(&body, "account_id")?;
    assert_ne!(first, "other-store-account");
    let (_, body) = harness.session("sr_cust=tok1");
    assert_eq!(string(&body, "account_id")?, first);
    harness.world.shop.sign_in(
        "tok2",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "new@example.com",
    );
    let (_, body) = harness.session("sr_cust=tok2");
    assert_eq!(string(&body, "account_id")?, first);
    let stored = harness.service.store().dump()?;
    assert_eq!(stored.len(), 2);
    assert!(stored
        .iter()
        .any(|a| a.login_identity == "sellright:ward:1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b"));
    Ok(())
}

#[test]
fn a_customer_id_that_another_store_could_also_give_is_refused() -> Outcome {
    let harness = Harness::new();
    for id in [
        "1",
        "1B4E28BA-2FA1-4D3B-A3F5-EF19B5A7633B",
        "1b4e28ba2fa14d3ba3f5ef19b5a7633b",
        "",
    ] {
        harness.world.shop.sign_in("tok1", id, "a@example.com");
        let (status, _) = harness.session("sr_cust=tok1");
        assert_eq!(status, 502, "{id}");
    }
    assert!(harness.service.store().dump()?.is_empty());
    Ok(())
}

/// What the page at the site sends for an app that began, and the code the browser carries back.
fn let_in(harness: &Harness, app: &client::AppSignIn, cookie: &str) -> (u16, Value) {
    let page = app.page().replace("%3A", ":").replace("%2F", "/");
    let part = |name: &str| {
        let from = page.split(&format!("{name}=")).nth(1).unwrap_or("");
        from.split('&').next().unwrap_or("").to_owned()
    };
    let body = json!({"redirect_uri": part("redirect_uri"), "code_challenge": part("code_challenge"),
        "state": part("state")});
    harness.browser("/session/app", &body, Some(WEB), cookie)
}

#[test]
fn an_app_signs_in_through_the_browser_to_the_same_account() -> Outcome {
    let harness = Harness::new();
    let person = "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b";
    harness.world.shop.sign_in("tok1", person, "a@example.com");
    let (_, web) = harness.session("sr_cust=tok1");
    let begin = |seed: u8| client::AppSignIn::on_a_computer(&client::WARD, 50_123, &[seed; 64]);

    let (status, body) = let_in(&harness, &begin(1), "sr_cust=tok1");
    assert_eq!(status, 200, "{body}");
    let returned = string(&body, "return_to")?;
    let service = ToService(&harness);
    // Another app that saw the address cannot use the code, and its try spends it.
    let stolen: Value = serde_json::from_str(&begin(1).finish(&returned)?.body)?;
    let mut other = stolen.clone();
    set(&mut other, "code_verifier", json!("x".repeat(43)));
    assert_eq!(harness.post("/login/app", &other).0, 401);
    assert_eq!(harness.post("/login/app", &stolen).0, 401);

    let (_, body) = let_in(&harness, &begin(1), "sr_cust=tok1");
    let request = begin(1).finish(&string(&body, "return_to")?)?;
    let (status, answer) = client::Transport::post(&service, &request)?;
    let signed = client::read_sign_in(status, &answer)?;
    assert_eq!(signed.account_id, string(&web, "account_id")?);
    assert_eq!(
        client::Transport::post(&service, &request)?.0,
        401,
        "a code works once"
    );
    Ok(())
}

#[test]
fn a_current_sign_in_gives_another_ticket_and_nothing_longer() -> Outcome {
    let harness = Harness::new();
    let person = "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b";
    harness.world.shop.sign_in("tok1", person, "a@example.com");
    let (_, first) = harness.session("sr_cust=tok1");
    let session = json!({"level1_session": string(&first, "level1_session")?});
    let (status, again) = harness.post("/login/again", &session);
    assert_eq!(status, 200, "{again}");
    assert_eq!(again.get("account_id"), first.get("account_id"));
    assert_ne!(again.get("access_ticket"), first.get("access_ticket"));
    assert!(again.get("level1_session").is_none(), "{again}");
    assert_eq!(harness.post("/login/again", &session).0, 200, "not spent");
    // The ticket itself is no session, and a session ends when it says.
    let ticket = json!({"level1_session": string(&first, "access_ticket")?});
    assert_eq!(harness.post("/login/again", &ticket).0, 401);
    // A ticket given late ends with the session.
    harness.now.set(harness.now.get() + 590_000);
    let (_, late) = harness.post("/login/again", &session);
    assert_eq!(
        late.get("ticket_expires_at"),
        first.get("session_expires_at")
    );
    harness.now.set(harness.now.get() + 11_000);
    assert_eq!(harness.post("/login/again", &session).0, 401);
    Ok(())
}

#[test]
fn a_changed_sign_in_ends_the_sessions_before_it() -> Outcome {
    let harness = Harness::new();
    let email = |address: &str, password: &str| -> core::result::Result<Value, String> {
        let verifier = account_pw_verifier(address, password).ok_or("verifier")?;
        Ok(json!({"email": address, "account_pw_verifier": verifier}))
    };
    let first = email("a@example.com", "made up one")?;
    harness.post("/signup/email", &first);
    let (_, old) = harness.post("/login/email", &first);
    let (_, other) = harness.post("/login/email", &first);
    let old = json!({"level1_session": string(&old, "level1_session")?});
    assert_eq!(harness.post("/login/again", &old).0, 200);
    let mut changed = email("a@example.com", "made up two")?;
    set(
        &mut changed,
        "level1_session",
        json!(string(&other, "level1_session")?),
    );
    assert_eq!(harness.post("/login/bind", &changed).0, 200);
    assert_eq!(harness.post("/login/again", &old).0, 401);
    Ok(())
}

#[test]
fn a_cookie_name_with_anything_added_is_another_cookie() -> Outcome {
    let harness = Harness::new();
    let person = "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b";
    harness.world.shop.sign_in("tok1", person, "a@example.com");
    for added in ['\u{a0}', '\u{85}', '\u{2000}', '\u{3000}', '\u{b}', '\u{c}'] {
        for cookie in [
            format!("{added}sr_cust=tok1"),
            format!("sr_cust{added}=tok1"),
            format!("sr_cust=tok1{added}"),
        ] {
            assert_eq!(harness.session(&cookie).0, 401, "{cookie:?}");
        }
    }
    assert_eq!(harness.session("other=1; \tsr_cust=tok1 ").0, 200);
    // Another site's cookie may hold anything; it signs nobody out.
    assert_eq!(harness.session("x=\u{e9}\u{fffd}; sr_cust=tok1").0, 200);
    Ok(())
}

#[test]
fn a_code_for_an_app_goes_only_to_the_app_and_lives_a_minute() -> Outcome {
    let harness = Harness::new();
    let person = "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b";
    harness.world.shop.sign_in("tok1", person, "a@example.com");
    let challenge = "c".repeat(43);
    let state = "s".repeat(43);
    for redirect in [
        "https://evil.example.com/signed-in",
        "http://127.0.0.1:80/signed-in",
        "http://127.0.0.1:50123/other",
        "http://127.0.0.1:50123@evil.example.com/signed-in",
        "http://localhost:50123/signed-in",
        "https://prana.orthiclabs.com/signed-in/app",
        "https://ward.orthiclabs.com/signed-in/app?x=1",
    ] {
        let body = json!({"redirect_uri": redirect, "code_challenge": challenge, "state": state});
        let (status, _) = harness.browser("/session/app", &body, Some(WEB), "sr_cust=tok1");
        assert_eq!(status, 400, "{redirect}");
    }
    let phone = || client::AppSignIn::on_a_phone(&client::WARD, &[3; 64]);
    assert_eq!(let_in(&harness, &phone(), "").0, 401, "signed out");
    let page = phone();
    let (status, body) = let_in(&harness, &page, "sr_cust=tok1");
    assert_eq!(status, 200, "{body}");
    let request: Value = serde_json::from_str(&page.finish(&string(&body, "return_to")?)?.body)?;
    // It is no session, and it is gone after a minute.
    let code = request.get("code").cloned().unwrap_or(Value::Null);
    let (status, _) = harness.post("/cf/provision", &json!({"level1_session": code}));
    assert_eq!(status, 401);
    harness.now.set(harness.now.get() + 61_000);
    assert_eq!(harness.post("/login/app", &request).0, 401, "too late");
    Ok(())
}

#[test]
fn a_shop_session_is_refused_without_proof_and_an_outage_is_not_signed_out() -> Outcome {
    let harness = Harness::new();
    harness.world.shop.sign_in(
        "tok1",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "a@example.com",
    );
    for origin in [
        None,
        Some(""),
        Some("null"),
        Some("https://evil.example.com"),
        Some("https://ward.example.com.evil.example.com"),
        Some("https://ward.example.com/"),
        Some("http://ward.example.com"),
    ] {
        let (status, body) = harness.browser("/session", &json!({}), origin, "sr_cust=tok1");
        assert_eq!((status, code(&body)), (403, "origin_refused"), "{body}");
    }
    assert!(harness.world.shop.seen.borrow().is_empty());

    for cookie in ["", "sr_cust=unknown", "sr_cust=tok1; sr_cust=planted"] {
        let (status, body) = harness.session(cookie);
        assert_eq!((status, code(&body)), (401, "signed_out"), "{body}");
    }
    harness.world.shop.sessions.borrow_mut().insert(
        "sr_cust=unproven".to_owned(),
        json!({"id": "6f9619ff-8b86-4d01-b42d-00c04fc964ff", "emailVerified": false}),
    );
    let (status, body) = harness.session("sr_cust=unproven");
    assert_eq!((status, code(&body)), (403, "email_unverified"), "{body}");
    harness.world.shop.down.set(true);
    let (status, body) = harness.session("sr_cust=tok1");
    assert_eq!((status, code(&body)), (502, "upstream_error"), "{body}");
    assert!(harness.service.store().dump()?.is_empty());
    Ok(())
}

#[test]
fn a_vault_moves_to_a_shop_customer_only_with_both_proofs() -> Outcome {
    let harness = Harness::new();
    harness.world.shop.sign_in(
        "tok1",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "a@example.com",
    );
    harness.post("/signup/email", &login_body("old@example.com"));
    let (_, body) = harness.post("/login/email", &login_body("old@example.com"));
    let vault_account = string(&body, "account_id")?;
    let session = string(&body, "level1_session")?;
    let (status, _) = harness.post("/cf/provision", &provision_body(&session, &vault_account)?);
    assert_eq!(status, 200);

    // Signing in at the store first makes an empty account; it does not block the move.
    let (_, body) = harness.session("sr_cust=tok1");
    assert_ne!(string(&body, "account_id")?, vault_account);
    // The shop session alone, or its level-1 session, moves nothing.
    let session = string(&body, "level1_session")?;
    let (status, body) = harness.browser("/login/bind", &json!({}), Some(WEB), "sr_cust=tok1");
    assert_eq!((status, code(&body)), (400, "bad_request"), "{body}");
    let mut change = login_body("evil@example.com");
    set(&mut change, "level1_session", json!(session));
    let (status, body) = harness.post("/login/bind", &change);
    assert_eq!((status, code(&body)), (403, "recovery_required"), "{body}");

    let prove =
        json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT});
    let (_, body) = harness.post("/recover/cf-prove", &prove);
    let bind = json!({"recovery_session": string(&body, "recovery_session")?});
    // The Cloudflare proof alone moves nothing either, and a refusal does not spend it.
    let (status, body) = harness.browser("/login/bind", &bind, Some(WEB), "");
    assert_eq!((status, code(&body)), (401, "signed_out"), "{body}");
    for origin in [None, Some("https://evil.example.com")] {
        let (status, body) = harness.browser("/login/bind", &bind, origin, "sr_cust=tok1");
        assert_eq!((status, code(&body)), (403, "origin_refused"), "{body}");
    }
    let (status, body) = harness.browser("/login/bind", &bind, Some(WEB), "sr_cust=tok1");
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "account_id")?, vault_account);
    let (_, body) = harness.session("sr_cust=tok1");
    assert_eq!(string(&body, "account_id")?, vault_account);
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    let (status, _) = harness.post("/login/email", &login_body("old@example.com"));
    assert_eq!(status, 401);
    Ok(())
}

/// A session issued before the account's sign-in changed is refused, however it was issued.
#[test]
fn a_changed_sign_in_ends_the_sessions_issued_before_it() -> Outcome {
    let harness = Harness::new();
    harness.world.shop.sign_in(
        "tok1",
        "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b",
        "a@example.com",
    );
    let (_, body) = harness.session("sr_cust=tok1");
    let account_id = string(&body, "account_id")?;
    let session = string(&body, "level1_session")?;
    let (status, body) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200, "{body}");
    let (_, body) = harness.session("sr_cust=tok1");
    let from_shop = string(&body, "level1_session")?;

    let prove =
        json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT});
    let (_, body) = harness.post("/recover/cf-prove", &prove);
    let mut bind = login_body("owner@example.com");
    set(
        &mut bind,
        "recovery_session",
        json!(string(&body, "recovery_session")?),
    );
    let (status, body) = harness.post("/login/bind", &bind);
    assert_eq!(status, 200, "{body}");
    let from_email = string(&body, "level1_session")?;

    let change = |session: &str, address: &str| {
        let mut change = login_body(address);
        set(&mut change, "level1_session", json!(session));
        harness.post("/login/bind", &change)
    };
    let (status, body) = change(&from_shop, "other@example.com");
    assert_eq!((status, code(&body)), (401, "ticket_refused"), "{body}");

    let (_, body) = harness.post("/login/email", &login_body("owner@example.com"));
    let earlier = string(&body, "level1_session")?;
    let (status, body) = change(&from_email, "new@example.com");
    assert_eq!(status, 200, "{body}");
    let (status, body) = change(&earlier, "owner@example.com");
    assert_eq!((status, code(&body)), (401, "ticket_refused"), "{body}");
    Ok(())
}

/// Of two changes made from the same login, the second is refused.
#[test]
fn a_login_is_replaced_only_while_it_is_the_one_read() -> Outcome {
    let store = MemoryAccountStore::default();
    let was = Account {
        account_id: "acct_1".to_owned(),
        login_identity: "email:a@example.com".to_owned(),
        sync_worker_url: None,
        password_check: Some("00$00".to_owned()),
        totp_seed: None,
    };
    assert!(run(store.create(&was))?);
    let mut first = was.clone();
    first.password_check = Some("11$11".to_owned());
    let mut second = was.clone();
    second.login_identity = "email:b@example.com".to_owned();
    assert!(run(store.set_login(&was, &first))?);
    assert!(!run(store.set_login(&was, &second))?);
    assert_eq!(run(store.by_id("acct_1"))?.as_ref(), Some(&first));
    // A vault recorded meanwhile also counts as a change.
    assert!(run(store.set_worker("acct_1", WORKER_URL, "cfaccount1"))?);
    assert!(!run(store.set_login(&first, &second))?);
    Ok(())
}

/// A store where another request changes the login just before this one does.
struct Overtaken {
    inner: MemoryAccountStore,
    by: RefCell<Option<Account>>,
}

#[async_trait(?Send)]
impl AccountStore for Overtaken {
    async fn create(&self, account: &Account) -> Result<bool> {
        self.inner.create(account).await
    }
    async fn by_login(&self, login_identity: &str) -> Result<Option<Account>> {
        self.inner.by_login(login_identity).await
    }
    async fn by_id(&self, account_id: &str) -> Result<Option<Account>> {
        self.inner.by_id(account_id).await
    }
    async fn by_worker(&self, url: &str, cloudflare_account: &str) -> Result<Vec<Account>> {
        self.inner.by_worker(url, cloudflare_account).await
    }
    async fn set_login(&self, was: &Account, account: &Account) -> Result<bool> {
        let first = self.by.borrow_mut().take();
        if let Some(mut first) = first {
            first.account_id = was.account_id.clone();
            assert!(self.inner.set_login(was, &first).await?);
        }
        self.inner.set_login(was, account).await
    }
    async fn set_worker(
        &self,
        account_id: &str,
        url: &str,
        cloudflare_account: &str,
    ) -> Result<bool> {
        self.inner
            .set_worker(account_id, url, cloudflare_account)
            .await
    }
    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        self.inner.insert_once(id, expires_at_ms).await
    }
    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        self.inner.count_attempt(key, now_ms).await
    }
    async fn count_window(&self, key: &str, limit: i64, now_ms: i64) -> Result<i64> {
        self.inner.count_window(key, limit, now_ms).await
    }
    async fn blocked_until(&self, key: &str) -> Result<i64> {
        self.inner.blocked_until(key).await
    }
}

#[test]
fn of_two_sign_in_changes_at_once_the_second_is_told_to_sign_in_again() -> Outcome {
    let world = World::default();
    let owner = Account {
        account_id: String::new(),
        login_identity: "email:owner@example.com".to_owned(),
        sync_worker_url: None,
        password_check: None,
        totp_seed: None,
    };
    let service = AccountService::new(
        Overtaken {
            inner: MemoryAccountStore::default(),
            by: RefCell::new(Some(owner)),
        },
        world.clone(),
        FakeProvisioner {
            vault: world.vault.clone(),
            database: VaultDb::new(),
            crons: Rc::default(),
        },
        AccountConfig {
            app: &WARD,
            ticket_seed: [5; 32],
            cf_client_id: "made-up-client".to_owned(),
            cf_redirect_uris: vec![REDIRECT.to_owned()],
            web_origin: "https://ward.example.com".to_owned(),
            site_sign_in_only: false,
            providers: Vec::new(),
        },
    );
    let post = |route: &str, body: &Value| -> (u16, Value) {
        let res = run(service.handle(AccountRequest {
            method: "POST",
            path: &format!("/api/account/v1{route}"),
            content_type: Some("application/json"),
            client_ip: Some("192.0.2.1"),
            body: &body.to_string().into_bytes(),
            now_ms: NOW,
        }));
        (
            res.status,
            serde_json::from_slice(&res.body).unwrap_or(Value::Null),
        )
    };
    post("/signup/email", &login_body("a@example.com"));
    let (_, body) = post("/login/email", &login_body("a@example.com"));
    let mut change = login_body("second@example.com");
    set(
        &mut change,
        "level1_session",
        json!(string(&body, "level1_session")?),
    );
    let (status, body) = post("/login/bind", &change);
    assert_eq!((status, code(&body)), (401, "ticket_refused"), "{body}");
    let kept = run(service.store().by_login("email:owner@example.com"))?;
    assert!(kept.is_some());
    assert!(run(service.store().by_login("email:second@example.com"))?.is_none());
    Ok(())
}

#[test]
fn shop_sign_in_needs_all_its_settings() {
    for (origin, store, host) in [
        ("", "ward", "ward.example.com"),
        ("https://shop.example.com", "", "ward.example.com"),
        ("https://shop.example.com", "ward", ""),
        ("http://shop.example.com", "ward", "ward.example.com"),
    ] {
        assert!(SellRightSessions::new(World::default(), origin, store, host).is_none());
    }
    let service = AccountService::new(
        MemoryAccountStore::default(),
        World::default(),
        FakeProvisioner {
            vault: Vault::default(),
            database: VaultDb::new(),
            crons: Rc::default(),
        },
        AccountConfig {
            app: &WARD,
            ticket_seed: [5; 32],
            cf_client_id: "made-up-client".to_owned(),
            cf_redirect_uris: vec![],
            web_origin: WEB.to_owned(),
            site_sign_in_only: false,
            providers: vec![],
        },
    );
    let res = run(service.handle(AccountRequest {
        method: "POST",
        path: "/api/account/v1/session",
        content_type: Some("application/json"),
        client_ip: None,
        body: b"{}",
        now_ms: NOW,
    }));
    assert_eq!(res.status, 501);
}

#[test]
fn a_page_of_another_origin_reaches_no_route_and_an_app_without_one_does() {
    let harness = Harness::new();
    for route in [
        "/login/email",
        "/cf/provision",
        "/recover/cf-prove",
        "/signup/email",
    ] {
        for origin in ["https://shop.example.com", "null", ""] {
            let (status, body) = harness.browser(route, &json!({}), Some(origin), "");
            assert_eq!(
                (status, code(&body)),
                (403, "origin_refused"),
                "{route} {origin}"
            );
        }
        assert_ne!(harness.post(route, &json!({})).0, 403, "{route}");
        assert_ne!(
            harness.browser(route, &json!({}), Some(WEB), "").0,
            403,
            "{route}"
        );
    }
}

#[test]
fn cors_names_the_configured_origin_only_and_is_never_a_wildcard() {
    let headers = rightkit_account_service::cors_headers(WEB);
    let value = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(value("access-control-allow-origin"), Some(WEB));
    assert_eq!(value("access-control-allow-credentials"), Some("true"));
    assert_eq!(value("vary"), Some("Origin"));
    assert_eq!(value("cache-control"), Some("no-store"));
}

#[test]
fn the_host_only_cookie_name_shuts_out_a_planted_plain_one() -> Outcome {
    let world = World::default();
    world.shop.sessions.borrow_mut().insert(
        "__Host-sr_cust=mine".to_owned(),
        json!({"id": "1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b", "email": "a@example.com", "emailVerified": true}),
    );
    let sessions = |name: &str| {
        SellRightSessions::new(
            world.clone(),
            "https://shop.example.com",
            "ward-shop",
            "ward.example.com",
        )
        .and_then(|s| s.cookie(name))
    };
    assert!(sessions("other").is_none());
    let sessions = sessions("__Host-sr_cust").ok_or("no sessions")?;
    let both = "sr_cust=planted; __Host-sr_cust=mine";
    assert_eq!(
        run(sessions.customer(both))?.map(|c| c.id).as_deref(),
        Some("1b4e28ba-2fa1-4d3b-a3f5-ef19b5a7633b")
    );
    assert_eq!(run(sessions.customer("sr_cust=planted"))?, None);
    Ok(())
}

// ---- a permission that could not be revoked ----

/// An account and a current session of it.
fn signed_up(
    harness: &Harness,
    email: &str,
) -> core::result::Result<(String, String), Box<dyn std::error::Error>> {
    harness.post("/signup/email", &login_body(email));
    let (status, body) = harness.post("/login/email", &login_body(email));
    assert_eq!(status, 200, "{body}");
    Ok((
        string(&body, "account_id")?,
        string(&body, "level1_session")?,
    ))
}

fn revocations_tried(harness: &Harness) -> usize {
    let calls = harness.world.calls.borrow();
    calls.iter().filter(|c| c.ends_with(CF_REVOKE_URL)).count()
}

fn prove_body() -> Value {
    json!({"oauth_code": "good-code", "code_verifier": VERIFIER, "redirect_uri": REDIRECT})
}

#[test]
fn a_permission_that_stood_is_revoked_later_by_its_own_account_only() -> Outcome {
    let harness = Harness::new();
    let (account_id, session) = signed_up(&harness, "a@example.com")?;
    let (_, stranger) = signed_up(&harness, "b@example.com")?;

    harness.world.revoke_fails.set(true);
    let (status, body) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!((status, code(&body)), (502, "revoke_failed"), "{body}");
    assert_eq!(string(&body, "sync_worker_url")?, WORKER_URL);
    assert!(body.get("setup_error").is_none());
    let until = u64::try_from(NOW / 1000)? + 14 * 60;
    assert_eq!(
        body.get("cleanup_expires_at").and_then(Value::as_u64),
        Some(until)
    );
    assert!(!body.to_string().contains("made-up-token"), "{body}");

    let mine = json!({"level1_session": session});
    let (status, body) = harness.post("/cf/cleanup", &mine);
    assert_eq!((status, code(&body)), (502, "revoke_failed"), "{body}");
    harness.world.revoke_fails.set(false);

    let tried = revocations_tried(&harness);
    let calls = harness.world.calls.borrow().len();
    assert_eq!(
        harness.post("/cf/cleanup", &json!({"level1_session": stranger})),
        (200, json!({"removed": false}))
    );
    assert_eq!(revocations_tried(&harness), tried);
    for bad in [
        json!({}),
        json!({"level1_session": session, "cleanup_token": "x"}),
    ] {
        assert_eq!(harness.post("/cf/cleanup", &bad).0, 400);
    }
    let forged = json!({"level1_session": "made-up"});
    assert_eq!(harness.post("/cf/cleanup", &forged).0, 401);
    let elsewhere = Some("https://evil.example.com");
    let (status, body) = harness.browser("/cf/cleanup", &mine, elsewhere, "");
    assert_eq!((status, code(&body)), (403, "origin_refused"));

    assert_eq!(
        harness.post("/cf/cleanup", &mine),
        (200, json!({"removed": true}))
    );
    assert_eq!(*harness.world.revoked.borrow(), ["made-up-token"]);
    // Revoking is all it did.
    assert_eq!(harness.world.calls.borrow().len(), calls + 1);
    assert_eq!(
        harness.post("/cf/cleanup", &mine),
        (200, json!({"removed": false}))
    );
    assert_eq!(revocations_tried(&harness), tried + 1);
    Ok(())
}

#[test]
fn a_permission_is_dropped_when_its_time_has_passed() -> Outcome {
    let harness = Harness::new();
    let (account_id, session) = signed_up(&harness, "a@example.com")?;
    harness.world.revoke_fails.set(true);
    harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    harness.world.revoke_fails.set(false);

    harness.now.set(NOW + 14 * 60_000);
    let old = json!({"level1_session": session});
    assert_eq!(
        harness.post("/cf/cleanup", &old).0,
        401,
        "the session has ended too"
    );
    let (_, session) = signed_up(&harness, "a@example.com")?;
    let tried = revocations_tried(&harness);
    assert_eq!(
        harness.post("/cf/cleanup", &json!({"level1_session": session})),
        (200, json!({"removed": false}))
    );
    assert_eq!(revocations_tried(&harness), tried);
    Ok(())
}

#[test]
fn a_set_up_that_failed_is_still_said_to_have_failed() -> Outcome {
    let harness = Harness::new();
    let (account_id, session) = signed_up(&harness, "a@example.com")?;
    let mut bad = provision_body(&session, &account_id)?;
    if let Some(seq) = bad.pointer_mut("/owner_claim/entry/seq") {
        *seq = json!(2);
    }
    harness.world.revoke_fails.set(true);
    let (status, body) = harness.post("/cf/provision", &bad);
    assert_eq!((status, code(&body)), (502, "revoke_failed"), "{body}");
    assert_eq!(string(&body, "setup_error")?, "claim_failed");
    assert!(body.get("sync_worker_url").is_none());
    assert!(body.get("cleanup_expires_at").is_some());
    Ok(())
}

#[test]
fn a_permission_left_by_a_recovery_proof_is_revoked_with_its_token_only() -> Outcome {
    let harness = Harness::new();
    harness.world.revoke_fails.set(true);
    let (status, body) = harness.post("/recover/cf-prove", &prove_body());
    assert_eq!((status, code(&body)), (502, "revoke_failed"), "{body}");
    assert!(body.get("cleanup_expires_at").is_some());
    let mine = json!({"cleanup_token": string(&body, "cleanup_token")?});
    harness.world.revoke_fails.set(false);

    let tried = revocations_tried(&harness);
    assert_eq!(
        harness.post("/cf/cleanup", &json!({"cleanup_token": "made-up"})),
        (200, json!({"removed": false}))
    );
    assert_eq!(revocations_tried(&harness), tried);
    assert_eq!(
        harness.post("/cf/cleanup", &mine),
        (200, json!({"removed": true}))
    );
    assert_eq!(
        harness.post("/cf/cleanup", &mine),
        (200, json!({"removed": false}))
    );
    assert_eq!(revocations_tried(&harness), tried + 1);
    Ok(())
}

#[test]
fn the_cloudflare_accounts_name_is_given_when_cloudflare_gives_one() -> Outcome {
    let harness = Harness::new();
    let (account_id, session) = signed_up(&harness, "a@example.com")?;
    let (status, body) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200, "{body}");
    assert!(body.get("cloudflare_account_name").is_none());
    harness.world.account_name.set(Some("made up account"));
    let (_, session) = signed_up(&harness, "a@example.com")?;
    let (status, body) = harness.post("/cf/provision", &provision_body(&session, &account_id)?);
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "cloudflare_account_name")?, "made up account");
    Ok(())
}

#[test]
fn several_vaults_are_listed_to_the_owner_and_no_one_elses() -> Outcome {
    let harness = Harness::new();
    let (first, session) = signed_up(&harness, "a@example.com")?;
    let (status, _) = harness.post("/cf/provision", &provision_body(&session, &first)?);
    assert_eq!(status, 200);
    // A vault from before its time was kept, and one in a Cloudflare account that is not proved.
    let store = harness.service.store();
    for (id, email, cloudflare) in [
        ("acct_old", "old@example.com", "cfaccount1"),
        ("acct_other", "other@example.com", "cfaccount9"),
    ] {
        let account = Account {
            account_id: id.to_owned(),
            login_identity: format!("email:{email}"),
            sync_worker_url: None,
            password_check: None,
            totp_seed: None,
        };
        assert!(run(store.create(&account))?);
        assert!(run(store.set_worker(id, WORKER_URL, cloudflare))?);
    }

    let (status, body) = harness.post("/recover/cf-prove", &prove_body());
    assert_eq!((status, code(&body)), (409, "choose_account"), "{body}");
    let vaults = body
        .get("vaults")
        .and_then(Value::as_array)
        .ok_or("no vaults")?;
    assert_eq!(vaults.len(), 2, "{body}");
    assert!(vaults.contains(&json!({
        "id": first, "created_at": NOW / 1000, "email_masked": "a...@example.com"
    })));
    assert!(vaults.contains(&json!({"id": "acct_old", "email_masked": "o...@example.com"})));

    let choose = |id: &str| {
        let mut body = prove_body();
        set(&mut body, "account_id", json!(id));
        harness.post("/recover/cf-prove", &body)
    };
    let outside = choose("acct_other");
    assert_eq!((outside.0, code(&outside.1)), (403, "not_proven"));
    assert_eq!(outside, choose("acct_nobody"));
    let (status, body) = choose("acct_old");
    assert_eq!(status, 200, "{body}");
    assert_eq!(string(&body, "account_id")?, "acct_old");
    assert_eq!(string(&body, "email_masked")?, "o...@example.com");
    assert!(!body.to_string().contains("old@example.com"), "{body}");
    Ok(())
}
