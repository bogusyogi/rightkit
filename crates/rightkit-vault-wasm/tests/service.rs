//! The web client's own requests through the real account service and the real vault Worker code (lanes L3 and L1),
//! with Cloudflare scripted. The service harness is copied from `rightkit-account-service/tests/routes.rs`.
//! Offline, made-up data.

use rightkit_vault_wasm::{
    Call, CoreKeys, Effect, PinnedOrigin, Reply, SignIn, SignUp, SignUpConfig, WebSync,
    WorkerRequest,
};
use zeroize::Zeroizing;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use rightkit_account_client::{AppProfile, PRANA, WARD};
use rightkit_account_service::{
    AccountConfig, AccountRequest, AccountService, Error, HttpCall, HttpReply, MemoryAccountStore,
    OidcProvider, Outbound, ProvisionRequest, Provisioner, Result, CF_API_BASE, CF_REVOKE_URL,
    CF_TOKEN_URL,
};
use rightkit_vault_sync_server::{
    HttpRequest, HttpResponse, ServiceConfig, SqliteSyncStore, SyncService,
};
use serde_json::{json, Value};

type Outcome = core::result::Result<(), Box<dyn std::error::Error>>;

const NOW: i64 = 1_800_000_000_000;
const WORKER_URL: &str = "https://ward-vault.someone.workers.dev";
const REDIRECT: &str = "https://ward.example.com/cloudflare";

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
    /// The next claim reaches the vault and its answer does not come back.
    lose_claim_reply: Rc<Cell<bool>>,
    jwks: Rc<RefCell<Value>>,
}

impl Clone for World {
    fn clone(&self) -> Self {
        Self {
            vault: self.vault.clone(),
            calls: self.calls.clone(),
            revoked: self.revoked.clone(),
            revoke_fails: self.revoke_fails.clone(),
            lose_claim_reply: self.lose_claim_reply.clone(),
            jwks: self.jwks.clone(),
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
        if call.url == CF_TOKEN_URL {
            let form = form(call.body);
            // The client makes its own PKCE verifier; the fake only needs one.
            assert!(form.contains_key("code_verifier"));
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
                "/accounts?per_page=50" => json!([{"id": "cfaccount1"}]),
                "/memberships?status=accepted&per_page=50" => json!([{"status": "accepted",
                    "account": {"id": "cfaccount1"}, "roles": ["Super Administrator - All Privileges"]}]),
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
            path: path.split_once('?').map_or(path, |(p, _)| p).to_owned(),
            query: path.split_once('?').map(|(_, q)| q.to_owned()),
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
    fn new(app: &'static AppProfile) -> Self {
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
        Self {
            service: AccountService::new(
                MemoryAccountStore::default(),
                world.clone(),
                provisioner,
                config,
            ),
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

#[test]
fn sign_up_provision_and_a_new_browsers_proof_are_accepted() -> Outcome {
    sign_up_provision_and_a_new_browsers_proof_are_accepted_in(&WARD)
}

#[test]
fn sign_up_provision_and_a_new_browsers_proof_are_accepted_for_prana() -> Outcome {
    sign_up_provision_and_a_new_browsers_proof_are_accepted_in(&PRANA)
}

fn sign_up_provision_and_a_new_browsers_proof_are_accepted_in(app: &'static AppProfile) -> Outcome {
    rightkit_vault_wasm::use_app(app);
    let harness = Harness::new(app);
    let send = |url: &str, body: &str| -> (u16, String) {
        let route = url.strip_prefix(app.account_base).unwrap_or("?");
        let (status, value) =
            harness.post(route, &serde_json::from_str(body).unwrap_or(Value::Null));
        (status, value.to_string())
    };
    let text = |s: &str| Zeroizing::new(s.to_owned());
    let (email, account_pw, master) = (
        "ward-dev@example.com",
        "made up account pw",
        "a different made up master",
    );
    let mut keys = CoreKeys::new(None);
    let mut signup = SignUp::new(SignUpConfig {
        cloudflare_client_id: "made-up-client".into(),
        redirect_uri: REDIRECT.into(),
        worker_bundle_hashes: json!({"index.js": "ab".repeat(32)}),
    });
    signup.account(email, account_pw)?;
    let Effect::SignUp(r) = signup.master_password(text(master), &keys)? else {
        return Err("no sign-up request".into());
    };
    let (status, body) = send(&r.url, &r.body);
    signup.signup_answer(status, &body, &mut keys)?;
    let initial_recovery_code = signup.recovery_code(&keys)?;
    signup.sheet_saved()?;
    let Effect::SignIn(r) = signup.connect()? else {
        return Err(format!("{:?}", signup.view()).into());
    };
    let (status, body) = send(&r.url, &r.body);
    let Effect::Redirect {
        url,
        tab_key,
        sealed,
    } = signup.sign_in_answer(status, &body)?
    else {
        return Err(format!("{:?}", signup.view()).into());
    };
    let state = url
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .ok_or("no state")?;
    let back = format!("?code=good-code&state={state}");
    let now = u64::try_from(NOW / 1000)?;
    let Effect::Provision(r) = signup.returned(&back, &tab_key, &sealed, now)? else {
        return Err(format!("{:?}", signup.view()).into());
    };
    let (status, body) = send(&r.url, &r.body);
    assert_eq!(status, 200, "{body}");
    signup.provision_answer(status, &body)?;
    assert!(
        !harness.crons.borrow().is_empty(),
        "the clean-up schedule is set"
    );
    assert_eq!(signup.view().sync_address, Some(WORKER_URL));

    // The new vault's first sync, from the browser that made it.
    let mut made = keys.made.take().ok_or("no vault was made")?;
    let persisted: Value = serde_json::from_str(&made.persisted)?;
    let meta = persisted.get("meta").ok_or("no meta")?.to_string();
    let listed: Value = serde_json::from_str(&made.core.collections()?)?;
    let draft = json!({
        "collection": listed.pointer("/0/id"), "kind": "login", "title": "Made up entry",
        "secrets": { "password": "made up" },
    });
    made.core.save(text(&draft.to_string()), 1001.0)?;
    let address = made
        .core
        .seal_sync_address(&PinnedOrigin::parse(WORKER_URL)?)?;
    let mut sync = WebSync::open(
        &made.core,
        &meta,
        &made.device_keys,
        &made.pin,
        None,
        &address,
    )?;
    let fetch = |call: Call<'_>| {
        let auth = call
            .bearer
            .map(|b| format!("Bearer {b}"))
            .unwrap_or_default();
        let method = if call.post { "POST" } else { "GET" };
        let body = call.json.and_then(|j| serde_json::from_slice(&j).ok());
        let res = harness.vault(method, call.path, &auth, body);
        Some(Reply {
            status: res.status,
            body: res.body,
            retry_after_seconds: None,
        })
    };
    let (report, sent) = sync.first_sync(&mut made.core, &fetch, u64::try_from(NOW)? as f64)?;
    assert!(sent, "{report}");
    // A5 (P1.4): recovery code stays retrievable until first_sync_done() marks setup complete.
    assert!(signup
        .recovery_code(&CoreKeys::new(Some(&made.core)))
        .is_ok());
    signup.first_sync_done()?;

    let mut signin = SignIn::default();
    let r = SignIn::account_request(email, account_pw, "")?;
    let (status, body) = send(&r.url, &r.body);
    assert_eq!(
        signin.account_answer(status, &body)?.as_deref(),
        Some(WORKER_URL)
    );
    let vault = |r: &WorkerRequest| {
        let path = r.url.strip_prefix(WORKER_URL).unwrap_or("?").to_owned();
        let auth = r
            .bearer
            .as_ref()
            .map(|b| format!("Bearer {}", b.as_str()))
            .unwrap_or_default();
        let res = harness.vault("POST", &path, &auth, serde_json::from_str(&r.body).ok());
        (res.status, String::from_utf8_lossy(&res.body).into_owned())
    };
    let (status, body) = vault(&signin.challenge_request()?);
    let prove = signin.challenge_answer(status, &body, master)?;
    let (status, body) = vault(&prove);
    signin.prove_answer(status, &body)?;
    assert!(signin.proven());

    // What the proved browser is given: the header, and a device list that holds the sign-in device.
    let proved: Value = serde_json::from_str(&body)?;
    let session = proved
        .get("session")
        .and_then(Value::as_str)
        .ok_or("no session")?;
    let answer = harness.vault("GET", "/v2/auth/header", &format!("Bearer {session}"), None);
    assert_eq!(answer.status, 200);
    let state: rightkit_vault_sync::SignInState = serde_json::from_slice(&answer.body)?;
    assert_eq!(
        state.header.get("vaultId").and_then(Value::as_str),
        Some(made.core.account())
    );
    assert!(
        !state.wraps.is_empty(),
        "keys are wrapped to the sign-in device"
    );
    assert!(!state.recovery_wraps.is_empty());

    // The new browser opens the vault from the header, joins the device list and syncs the item down.
    let get = |r: &WorkerRequest| {
        let path = r.url.strip_prefix(WORKER_URL).unwrap_or("?").to_owned();
        let auth = r
            .bearer
            .as_ref()
            .map(|b| format!("Bearer {}", b.as_str()))
            .unwrap_or_default();
        let res = harness.vault("GET", &path, &auth, None);
        (res.status, String::from_utf8_lossy(&res.body).into_owned())
    };
    let (status, body) = get(&signin.header_request()?);
    let enroll = signin.header_answer(status, &body, master)?;
    assert!(signin.take_vault()?.is_none(), "not before it is listed");
    let (status, body) = vault(&enroll);
    assert_eq!(status, 200, "{body}");
    signin.enroll_answer(status)?;
    let (mut joined, address) = signin.take_vault()?.ok_or("no vault was joined")?;
    let persisted: Value = serde_json::from_str(&joined.persisted)?;
    let meta = persisted.get("meta").ok_or("no meta")?.to_string();
    let mut sync = WebSync::open(
        &joined.core,
        &meta,
        &joined.device_keys,
        &joined.pin,
        None,
        &address,
    )?;
    let (report, sent) = sync.first_sync(&mut joined.core, &fetch, u64::try_from(NOW)? as f64)?;
    assert!(sent, "{report}");
    let (report, _) = sync.first_sync(
        &mut joined.core,
        &fetch,
        u64::try_from(NOW)? as f64 + 2000.0,
    )?;
    let listed = joined.core.browse("{}")?;
    assert!(listed.contains("Made up entry"), "{listed} {report}");

    // A recovery whose tab closes after the Worker took the new key strands nothing: the recovery code still opens the
    // vault, and the run below resets the password again.
    {
        let cf = rightkit_vault_wasm::Recovery::cf_consent("made-up-client", REDIRECT)?;
        let cf_state = cf
            .url
            .split("state=")
            .nth(1)
            .and_then(|s| s.split('&').next())
            .ok_or("no cf state")?;
        let cf_req = rightkit_vault_wasm::Recovery::cf_returned(
            &format!("?code=good-code&state={cf_state}"),
            &cf.tab_key,
            &cf.sealed,
            REDIRECT,
        )?;
        let (status, body) = send(&cf_req.url, &cf_req.body);
        let mut closed = rightkit_vault_wasm::Recovery::default();
        closed.cf_answer(status, &body)?;
        let mut step = closed.begin_open(
            rightkit_vault_wasm::RecoveryUnlock::Code(initial_recovery_code.clone()),
            text("a passphrase typed into a tab that closed 7"),
        )?;
        while let rightkit_vault_wasm::RecoveryStep::Request(req) = step {
            // Asked for only after the rotate was accepted.
            if req.url.ends_with("/v2/auth/challenge") {
                break;
            }
            let (st, reply_body) = if req.body.is_empty() {
                get(&req)
            } else {
                vault(&req)
            };
            assert_eq!(st, 200, "{reply_body}");
            step = closed.step_open(st, &reply_body)?;
        }
    }

    // End-to-end R9 Contracts 1.2 + 1.4 recovery WITHOUT rebind first (A1 + A7 + A3):
    // Cloudflare proof alone returns account_id, sync_worker_url, recovery_session, recovery_ticket,
    // and access_ticket (never level1_session), and alone opens zero sealed vault data.
    assert!(signup
        .recovery_code(&CoreKeys::new(Some(&made.core)))
        .is_err());

    let cf = rightkit_vault_wasm::Recovery::cf_consent("made-up-client", REDIRECT)?;
    assert!(!cf.url.contains("write"), "recovery only reads: {}", cf.url);
    let cf_state = cf
        .url
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .ok_or("no cf state")?;
    let cf_req = rightkit_vault_wasm::Recovery::cf_returned(
        &format!("?code=good-code&state={cf_state}"),
        &cf.tab_key,
        &cf.sealed,
        REDIRECT,
    )?;
    let (status, body) = send(&cf_req.url, &cf_req.body);
    assert_eq!(status, 200, "{body}");
    let cf_json: serde_json::Value = serde_json::from_str(&body)?;
    assert!(cf_json.get("level1_session").is_none());
    assert!(cf_json.get("recovery_session").is_some());
    assert!(cf_json.get("recovery_ticket").is_some());
    assert!(cf_json.get("access_ticket").is_some());
    assert_eq!(
        cf_json.get("sync_worker_url").and_then(|v| v.as_str()),
        Some(WORKER_URL)
    );

    // A1: fresh Recovery starts directly from cf_answer WITHOUT calling bind_email or account_answer.
    let mut rec = rightkit_vault_wasm::Recovery::default();
    rec.cf_answer(status, &body)?;

    // Prove /recover/cf-prove output alone opens zero sealed vault data: GET /v2/auth/header with
    // recovery_ticket returns only recovery_wraps + nonce + expires_at (no header/roster/wraps/record).
    let probe_header = rec.header_challenge_request()?;
    let (probe_status, probe_body) = get(&probe_header);
    assert_eq!(probe_status, 200, "{probe_body}");
    let probe_json: serde_json::Value = serde_json::from_str(&probe_body)?;
    assert!(probe_json.get("header").is_none());
    assert!(probe_json.get("roster").is_none());
    assert!(probe_json.get("wraps").is_none());
    assert!(probe_json.get("record").is_none());
    assert!(probe_json.get("recovery_wraps").is_some());

    // A3 + A1: Rust-driven begin_open / step_open completes password recovery without any L1 rebind.
    let new_master = "freshly recovered master passphrase 99";
    let mut step = rec.begin_open(
        rightkit_vault_wasm::RecoveryUnlock::Code(initial_recovery_code),
        text(new_master),
    )?;
    while let rightkit_vault_wasm::RecoveryStep::Request(req) = step {
        let (st, reply_body) = if req.body.is_empty() {
            get(&req)
        } else {
            vault(&req)
        };
        assert_eq!(st, 200, "{reply_body}");
        step = rec.step_open(st, &reply_body)?;
    }
    let (mut recovered, _addr, fresh_code) = rec.take_vault()?.ok_or("no recovered vault")?;
    assert!(fresh_code.starts_with("RPR1-"));
    // The code is in what storage was given, sealed, until the person says it was seen: a reload still shows it.
    assert!(!recovered.persisted.contains(fresh_code.as_str()));
    let mut reloaded = rightkit_vault_wasm::Core::open(&recovered.persisted, text(new_master))?;
    assert_eq!(
        reloaded.unshown_recovery_code()?.as_deref(),
        Some(&*fresh_code)
    );
    reloaded.recovery_code_shown()?;
    assert!(reloaded.unshown_recovery_code()?.is_none());
    // The recovered browser publishes the new password's header over the one the server held.
    let recovered_meta = serde_json::from_str::<Value>(&recovered.persisted)?
        .get("meta")
        .ok_or("no meta")?
        .to_string();
    let recovered_address = recovered
        .core
        .seal_sync_address(&PinnedOrigin::parse(WORKER_URL)?)?;
    let mut recovered_sync = WebSync::open(
        &recovered.core,
        &recovered_meta,
        &recovered.device_keys,
        &recovered.pin,
        None,
        &recovered_address,
    )?;
    let at = u64::try_from(NOW)? as f64 + 4000.0;
    let published = std::cell::RefCell::new(None);
    let watched = |call: Call<'_>| {
        if call.post && call.path == "/v2/auth/header" {
            published.replace(
                call.json
                    .as_deref()
                    .and_then(|j| serde_json::from_slice::<Value>(j).ok()),
            );
        }
        fetch(call)
    };
    recovered_sync.first_sync(&mut recovered.core, &watched, at)?;
    let body = published.take().ok_or("no header was published")?;
    let header =
        rightkit_vault_sync::header::Header::from_value(body.get("header").ok_or("no header")?)
            .ok_or("not a header")?;
    rightkit_password_vault::Vault::open_from_bytes(&header.to_file())?.unlock(new_master)?;

    // A7: /login/bind uses recovery_session (never recovery_ticket) and still works after Worker recovery
    // because the two tickets are separate single-use domains.
    let bind_req = rec.bind_email_request(email, "new made up account pw", None)?;
    assert!(bind_req.body.contains("\"recovery_session\""));
    assert!(!bind_req.body.contains("\"recovery_ticket\""));
    let (status, body) = send(&bind_req.url, &bind_req.body);
    assert_eq!(status, 200, "{body}");
    assert_eq!(rec.bind_answer(status, &body)?.as_deref(), Some(WORKER_URL));
    Ok(())
}

/// A recovery passkey made with the vault open reaches the server with the next header, and opens and resets the vault
/// for someone who forgot the master password and has no code.
#[test]
fn a_recovery_passkey_opens_the_vault_after_the_password_is_forgotten() -> Outcome {
    a_recovery_passkey_opens_the_vault_after_the_password_is_forgotten_in(&WARD)
}

#[test]
fn a_recovery_passkey_opens_the_vault_after_the_password_is_forgotten_for_prana() -> Outcome {
    a_recovery_passkey_opens_the_vault_after_the_password_is_forgotten_in(&PRANA)
}

fn a_recovery_passkey_opens_the_vault_after_the_password_is_forgotten_in(
    app: &'static AppProfile,
) -> Outcome {
    rightkit_vault_wasm::use_app(app);
    let harness = Harness::new(app);
    let send = |url: &str, body: &str| -> (u16, String) {
        let route = url.strip_prefix(app.account_base).unwrap_or("?");
        let (status, value) =
            harness.post(route, &serde_json::from_str(body).unwrap_or(Value::Null));
        (status, value.to_string())
    };
    let text = |s: &str| Zeroizing::new(s.to_owned());
    let (email, account_pw, master) = (
        "ward-dev@example.com",
        "made up account pw",
        "a different made up master",
    );
    let mut keys = CoreKeys::new(None);
    let mut signup = SignUp::new(SignUpConfig {
        cloudflare_client_id: "made-up-client".into(),
        redirect_uri: REDIRECT.into(),
        worker_bundle_hashes: json!({"index.js": "ab".repeat(32)}),
    });
    signup.account(email, account_pw)?;
    let Effect::SignUp(r) = signup.master_password(text(master), &keys)? else {
        return Err("no sign-up request".into());
    };
    let (status, body) = send(&r.url, &r.body);
    signup.signup_answer(status, &body, &mut keys)?;
    signup.sheet_saved()?;
    let Effect::SignIn(r) = signup.connect()? else {
        return Err(format!("{:?}", signup.view()).into());
    };
    let (status, body) = send(&r.url, &r.body);
    let Effect::Redirect {
        url,
        tab_key,
        sealed,
    } = signup.sign_in_answer(status, &body)?
    else {
        return Err(format!("{:?}", signup.view()).into());
    };
    let state = url
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .ok_or("no state")?;
    let back = format!("?code=good-code&state={state}");
    let now = u64::try_from(NOW / 1000)?;
    let Effect::Provision(r) = signup.returned(&back, &tab_key, &sealed, now)? else {
        return Err(format!("{:?}", signup.view()).into());
    };
    let (status, body) = send(&r.url, &r.body);
    assert_eq!(status, 200, "{body}");
    signup.provision_answer(status, &body)?;

    let mut made = keys.made.take().ok_or("no vault was made")?;
    let persisted: Value = serde_json::from_str(&made.persisted)?;
    let meta = persisted.get("meta").ok_or("no meta")?.to_string();
    let address = made
        .core
        .seal_sync_address(&PinnedOrigin::parse(WORKER_URL)?)?;
    let fetch = |call: Call<'_>| {
        let auth = call
            .bearer
            .map(|b| format!("Bearer {b}"))
            .unwrap_or_default();
        let method = if call.post { "POST" } else { "GET" };
        let body = call.json.and_then(|j| serde_json::from_slice(&j).ok());
        let res = harness.vault(method, call.path, &auth, body);
        Some(Reply {
            status: res.status,
            body: res.body,
            retry_after_seconds: None,
        })
    };
    let mut sync = WebSync::open(
        &made.core,
        &meta,
        &made.device_keys,
        &made.pin,
        None,
        &address,
    )?;
    let started = u64::try_from(NOW)? as f64;
    let (report, sent) = sync.first_sync(&mut made.core, &fetch, started)?;
    assert!(sent, "{report}");

    // Added after the first publish: the header is unchanged, and the new wrap still has to reach the server.
    assert!(!made.core.recovery_passkey_enabled()?);
    assert!(made.core.recovery_passkey_begin(None).is_err());
    let salt = rightkit_vault_wasm::recovery_prf_salt_hex(made.core.account());
    let options: Value = serde_json::from_str(&made.core.recovery_passkey_begin(Some(&address))?)?;
    assert_eq!(
        options.get("prfSalt").and_then(Value::as_str),
        Some(salt.as_str())
    );
    let prf = vec![7u8; 32];
    let delta: Value = serde_json::from_str(
        &made
            .core
            .recovery_passkey_finish(Zeroizing::new(prf.clone()), 1002.0)?,
    )?;
    assert!(delta.pointer("/meta/passkeyWrap").is_some(), "{delta}");
    assert!(
        delta.pointer("/meta/recoveryWrap").is_some(),
        "the recovery code's wrap stays"
    );
    assert!(made.core.recovery_passkey_enabled()?);
    sync.pass(&mut made.core, &fetch, started + 2000.0)?;

    let cf = rightkit_vault_wasm::Recovery::cf_consent("made-up-client", REDIRECT)?;
    let cf_state = cf
        .url
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .ok_or("no cf state")?;
    let cf_req = rightkit_vault_wasm::Recovery::cf_returned(
        &format!("?code=good-code&state={cf_state}"),
        &cf.tab_key,
        &cf.sealed,
        REDIRECT,
    )?;
    let (status, body) = send(&cf_req.url, &cf_req.body);
    assert_eq!(status, 200, "{body}");
    let mut rec = rightkit_vault_wasm::Recovery::default();
    rec.cf_answer(status, &body)?;
    assert_eq!(rec.prf_salt_hex()?, salt);

    let mut step = rec.begin_open(
        rightkit_vault_wasm::RecoveryUnlock::passkey(prf)?,
        text("freshly recovered master passphrase 99"),
    )?;
    while let rightkit_vault_wasm::RecoveryStep::Request(req) = step {
        let path = req.url.strip_prefix(WORKER_URL).unwrap_or("?").to_owned();
        let auth = req
            .bearer
            .as_ref()
            .map(|b| format!("Bearer {}", b.as_str()))
            .unwrap_or_default();
        let method = if req.body.is_empty() { "GET" } else { "POST" };
        let res = harness.vault(method, &path, &auth, serde_json::from_str(&req.body).ok());
        let reply = String::from_utf8_lossy(&res.body).into_owned();
        assert_eq!(res.status, 200, "{reply}");
        step = rec.step_open(res.status, &reply)?;
    }
    let (recovered, _address, fresh_code) = rec.take_vault()?.ok_or("no recovered vault")?;
    assert!(fresh_code.starts_with("RPR1-"));
    // The root key is the same one, so the passkey still opens it after the recovery and the new code.
    assert!(recovered.core.recovery_passkey_enabled()?);
    Ok(())
}
