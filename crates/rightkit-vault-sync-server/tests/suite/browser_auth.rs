//! Contracts C2 and C3 on the Worker, and log compaction (S12), driven through the HTTP surface.

use std::collections::BTreeSet;
use std::path::PathBuf;

use argon2::{Algorithm, Argon2, Params, Version};
use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use ed25519_dalek::{Signer, SigningKey};
use hkdf::Hkdf;
use rightkit_vault_sync::{
    chain_link, DeviceKeys, Hash, OpDraft, OpKind, RosterEntry, SignedCheckpoint, SignedOp,
    ZERO_HASH,
};
use rightkit_vault_sync_server::{
    proof_transcript, rotate_transcript, HttpRequest, HttpResponse, KdfCost, MemorySyncStore,
    ServiceConfig, SqliteSyncStore, SyncService, SyncStore, Ticket, ACCESS_TICKET_DOMAIN,
    RECOVERY_TICKET_DOMAIN,
};
use serde_json::{json, Value};
use sha2::Sha256;

type Outcome = Result<(), Box<dyn std::error::Error>>;

const ORIGIN: &str = "https://vault.example.workers.dev";
const ACCOUNT: &str = "acct-0001";
const APP: &str = "ward";
const CLAIM: &str = "browser-auth-test-claim-secret-0123456789abcdef";
const JWT: &str = "browser-auth-test-jwt-secret-0123456789abcdefgh";
const NOW: i64 = 1_800_000_000_000;
const PASSWORD: &str = "correct horse battery staple, made up";

fn run<F: std::future::Future>(future: F) -> F::Output {
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    match runtime {
        Ok(runtime) => runtime.block_on(future),
        Err(err) => unreachable!("no runtime: {err}"),
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sqlite(name: &str) -> Result<(TempDir, SqliteSyncStore), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("browser-auth-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let store = SqliteSyncStore::open(dir.join("vault.db"))?;
    Ok((TempDir(dir), store))
}

fn ticket_key() -> SigningKey {
    SigningKey::from_bytes(&[41; 32])
}

/// Contract C1's Worker proof key.
fn proof_key(password: &str, salt: &[u8; 16]) -> Result<SigningKey, Box<dyn std::error::Error>> {
    let params = Params::new(64 * 1024, 3, 4, Some(32)).map_err(|e| e.to_string())?;
    let mut stretched = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut stretched)
        .map_err(|e| e.to_string())?;
    let mut info = b"rightkit-password-vault/3 worker-auth-ed25519-seed\0".to_vec();
    info.extend_from_slice(&u32::try_from(ACCOUNT.len())?.to_be_bytes());
    info.extend_from_slice(ACCOUNT.as_bytes());
    let mut seed = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), &stretched)
        .expand(&info, &mut seed)
        .map_err(|e| e.to_string())?;
    Ok(SigningKey::from_bytes(&seed))
}

const SALT: [u8; 16] = [7; 16];
const COST: KdfCost = KdfCost {
    memory_kib: 65536,
    iterations: 3,
    lanes: 4,
};

/// The "ascii" case of `rightkit-password-vault/tests/vectors/ward-v3.json` (lane L2, contracts C1
/// and C2): its client's transcript and signature are what this Worker builds and accepts.
#[test]
fn the_worker_accepts_the_format_crates_published_proof() -> Outcome {
    let nonce: [u8; 16] = [
        0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xab, 0xac, 0xad, 0xae,
        0xaf,
    ];
    let transcript = proof_transcript(
        "acct_00000000000000000000000000000001",
        "https://ward-sync.example.test",
        "prove",
        &nonce,
        1_800_000_060,
    );
    assert_eq!(
        HEXLOWER.encode(&transcript),
        concat!(
            "00000013574152442d574f524b45522d415554482d563100000025616363745f30303030",
            "303030303030303030303030303030303030303030303030303030310000001e68747470",
            "733a2f2f776172642d73796e632e6578616d706c652e746573740000000570726f766500",
            "000010a0a1a2a3a4a5a6a7a8a9aaabacadaeaf000000006b49d23c"
        )
    );
    let public_key: [u8; 32] = HEXLOWER
        .decode(b"f287b301ca67ba394aeafa61517ef1a4d475f70e6dd178c070660aab5334f06c")?
        .try_into()
        .map_err(|_| "key length")?;
    let signature = HEXLOWER.decode(
        concat!(
            "e732217c236cc1e51f6b269ac52d3ff0f3e208972ebda25a159f02f0db518b78",
            "564fa72e011fc1115521aedf769e039feb5d8007010ac21b932e0635f8029808"
        )
        .as_bytes(),
    )?;
    ed25519_dalek::VerifyingKey::from_bytes(&public_key)?.verify_strict(
        &transcript,
        &ed25519_dalek::Signature::from_slice(&signature)?,
    )?;
    Ok(())
}

fn registration(key: &SigningKey) -> Value {
    json!({
        "public_key": HEXLOWER.encode(key.verifying_key().as_bytes()),
        "salt": HEXLOWER.encode(&SALT),
        "kdf": {"memory_kib": 65536, "iterations": 3, "lanes": 4},
    })
}

fn config(storage_cap: u64) -> ServiceConfig {
    let mut config = ServiceConfig::new(JWT, BTreeSet::from([APP.to_owned()]));
    config.single_owner = true;
    config.recovery_app = Some(APP.to_owned());
    config.enrolment_claim_secret = Some(CLAIM.to_owned());
    config.ticket_public_key = Some(*ticket_key().verifying_key().as_bytes());
    config.storage_cap_bytes = storage_cap;
    config
}

struct Worker<S: SyncStore> {
    service: SyncService<S>,
    now: std::cell::Cell<i64>,
    origin: String,
    ip: std::cell::RefCell<String>,
    /// A running Worker to call in place of `service`.
    remote: Option<rightkit_http::Client>,
}

impl<S: SyncStore> Worker<S> {
    fn new(store: S, storage_cap: u64) -> Self {
        Self {
            service: SyncService::new(store, config(storage_cap)),
            now: std::cell::Cell::new(NOW),
            origin: ORIGIN.to_owned(),
            ip: std::cell::RefCell::new("192.0.2.7".to_owned()),
            remote: None,
        }
    }

    fn send(&self, client: &rightkit_http::Client, request: HttpRequest) -> HttpResponse {
        let mut url = format!("{}{}", self.origin, request.path);
        if let Some(query) = &request.query {
            url = format!("{url}?{query}");
        }
        let mut out = match request.method.as_str() {
            "GET" => rightkit_http::Request::get(url),
            "POST" => rightkit_http::Request::post(url),
            other => unreachable!("{other} is not sent to a running Worker"),
        };
        if let Some(authorization) = request.authorization {
            out = out.header("authorization", authorization);
        }
        if request.method == "POST" {
            out = out
                .header("content-type", "application/json")
                .body(request.body);
        }
        match client.send_any(&out) {
            Ok(res) => HttpResponse {
                status: res.status,
                headers: res
                    .header("retry-after")
                    .map(|v| vec![("retry-after".to_owned(), v.to_owned())])
                    .unwrap_or_default(),
                body: res.text().into_bytes(),
            },
            Err(err) => unreachable!("the local Worker did not answer: {err}"),
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        query: Option<&str>,
        authorization: Option<String>,
        body: Option<&Value>,
    ) -> HttpResponse {
        let request = HttpRequest {
            method: method.to_owned(),
            path: path.to_owned(),
            query: query.map(str::to_owned),
            authorization,
            origin: self.origin.clone(),
            client_ip: Some(self.ip.borrow().clone()),
            body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
            now_ms: self.now.get(),
            ..HttpRequest::default()
        };
        match &self.remote {
            Some(client) => self.send(client, request),
            None => run(self.service.handle_request(request)),
        }
    }

    fn post(&self, path: &str, authorization: Option<String>, body: &Value) -> HttpResponse {
        self.call("POST", path, None, authorization, Some(body))
    }

    fn get(&self, path: &str, query: Option<&str>, token: &str) -> HttpResponse {
        self.call("GET", path, query, Some(format!("Bearer {token}")), None)
    }

    /// Claim as `device`, registering `proof`; returns the device session token.
    fn claim(
        &self,
        device: &DeviceKeys,
        proof: Option<&SigningKey>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mut body = json!({"app": APP, "entry": RosterEntry::bootstrap(ACCOUNT, device)});
        if let (Some(key), Some(map)) = (proof, body.as_object_mut()) {
            map.insert("worker_auth".to_owned(), registration(key));
        }
        let res = self.post("/v2/owner/claim", Some(format!("Claim {CLAIM}")), &body);
        assert_eq!(res.status, 201, "{}", text(&res));
        field(&res, "token")
    }

    fn ticket(&self, domain: &str, id: u8, account: &str, origin: &str, ttl_s: u64) -> String {
        let ticket = Ticket {
            account_id: account.to_owned(),
            worker_origin: origin.to_owned(),
            ticket_id: [id; 16],
            expires_at: u64::try_from(self.now.get() / 1000).unwrap_or(0) + ttl_s,
        };
        let signature = ticket_key().sign(&ticket.signed_bytes(domain)).to_bytes();
        ticket.encode(domain, &signature)
    }

    fn access(&self, id: u8) -> String {
        self.ticket(ACCESS_TICKET_DOMAIN, id, ACCOUNT, &self.origin, 600)
    }

    fn challenge(&self, bearer: &str) -> HttpResponse {
        self.call(
            "POST",
            "/v2/auth/challenge",
            None,
            Some(format!("Bearer {bearer}")),
            None,
        )
    }

    fn signed(
        &self,
        key: &SigningKey,
        action: &str,
        challenge: &HttpResponse,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let nonce_hex = field(challenge, "nonce")?;
        let nonce: [u8; 16] = HEXLOWER
            .decode(nonce_hex.as_bytes())?
            .try_into()
            .map_err(|_| "nonce length")?;
        let expires_at = json_of(challenge)?
            .get("expires_at")
            .and_then(Value::as_u64)
            .ok_or("no expiry")?;
        let message = proof_transcript(ACCOUNT, &self.origin, action, &nonce, expires_at);
        Ok(json!({
            "nonce": nonce_hex,
            "signature": HEXLOWER.encode(&key.sign(&message).to_bytes()),
        }))
    }

    /// The body of a rotate from `old` to the registration of `new`, signed over `challenge`.
    fn rotation(
        &self,
        old: &SigningKey,
        new: &SigningKey,
        challenge: &HttpResponse,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let nonce_hex = field(challenge, "nonce")?;
        let nonce: [u8; 16] = HEXLOWER
            .decode(nonce_hex.as_bytes())?
            .try_into()
            .map_err(|_| "nonce length")?;
        let expires_at = json_of(challenge)?
            .get("expires_at")
            .and_then(Value::as_u64)
            .ok_or("no expiry")?;
        let message = rotate_transcript(
            ACCOUNT,
            &self.origin,
            &nonce,
            expires_at,
            new.verifying_key().as_bytes(),
            &SALT,
            COST,
        );
        let mut body = registration(new);
        if let Some(map) = body.as_object_mut() {
            map.insert("nonce".to_owned(), json!(nonce_hex));
            map.insert(
                "signature".to_owned(),
                json!(HEXLOWER.encode(&old.sign(&message).to_bytes())),
            );
        }
        Ok(body)
    }

    /// The body of a recovery rotate to `new`, signed by a device on the roster (contracts 1.2).
    fn recovery(
        &self,
        ticket: &str,
        held: &DeviceKeys,
        new: &SigningKey,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let bearer = Some(format!("Bearer {ticket}"));
        let asked = self.call("GET", "/v2/auth/header", None, bearer, None);
        assert_eq!(asked.status, 200, "{}", text(&asked));
        let nonce_hex = field(&asked, "nonce")?;
        let nonce: [u8; 16] = HEXLOWER
            .decode(nonce_hex.as_bytes())?
            .try_into()
            .map_err(|_| "nonce length")?;
        let expires_at = at(&json_of(&asked)?, "/expires_at")
            .as_u64()
            .ok_or("no expiry")?;
        let message = rotate_transcript(
            ACCOUNT,
            &self.origin,
            &nonce,
            expires_at,
            new.verifying_key().as_bytes(),
            &SALT,
            COST,
        );
        let mut body = registration(new);
        set(&mut body, "recovery_ticket", json!(ticket));
        set(&mut body, "nonce", json!(nonce_hex));
        set(
            &mut body,
            "signature",
            json!(HEXLOWER.encode(&held.sign(&message))),
        );
        Ok(body)
    }

    /// A proof session made from `key`.
    fn session(
        &self,
        key: &SigningKey,
        ticket_id: u8,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let proved = self.sign_in(key, ticket_id)?;
        assert_eq!(proved.status, 200, "{}", text(&proved));
        Ok(rightkit_vault_sync::worker_auth::parse_session(&proved.body)?.session)
    }

    /// Ticket, challenge, proof. Returns the response to `prove`.
    fn sign_in(
        &self,
        key: &SigningKey,
        ticket_id: u8,
    ) -> Result<HttpResponse, Box<dyn std::error::Error>> {
        let challenge = self.challenge(&self.access(ticket_id));
        assert_eq!(challenge.status, 200, "{}", text(&challenge));
        let proof = self.signed(key, "prove", &challenge)?;
        Ok(self.post("/v2/auth/prove", None, &proof))
    }
}

fn set(body: &mut Value, name: &str, value: Value) {
    if let Some(map) = body.as_object_mut() {
        map.insert(name.to_owned(), value);
    }
}

fn at<'a>(value: &'a Value, path: &str) -> &'a Value {
    value.pointer(path).unwrap_or(&Value::Null)
}

fn text(res: &HttpResponse) -> String {
    String::from_utf8_lossy(&res.body).into_owned()
}

fn json_of(res: &HttpResponse) -> Result<Value, serde_json::Error> {
    serde_json::from_slice(&res.body)
}

fn field(res: &HttpResponse, name: &str) -> Result<String, Box<dyn std::error::Error>> {
    Ok(json_of(res)?
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("no {name} in {}", text(res)))?
        .to_owned())
}

fn code(res: &HttpResponse) -> String {
    json_of(res)
        .ok()
        .and_then(|v| {
            v.pointer("/error/code")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// The whole of the "a ticket gets the salt and nothing else" claim, on the SQL the Worker runs.
#[test]
fn a_ticket_gets_a_challenge_and_only_the_proof_gets_sealed_data() -> Outcome {
    let (_dir, store) = sqlite("proof")?;
    let worker = Worker::new(store, 0);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let key = proof_key(PASSWORD, &SALT)?;
    worker.claim(&device, Some(&key))?;

    let ticket = worker.access(1);
    let sealed = [
        "/v2/sync/log",
        "/v2/sync/roster",
        "/v2/sync/checkpoints",
        "/v2/files",
        "/v1/sync/zones/vault/changes",
    ];
    for path in sealed {
        assert_eq!(worker.get(path, None, &ticket).status, 401, "{path}");
    }
    let challenge = worker.challenge(&ticket);
    assert_eq!(challenge.status, 200, "{}", text(&challenge));
    let body = json_of(&challenge)?;
    let mut names: Vec<&str> = body
        .as_object()
        .map(|m| m.keys().map(String::as_str).collect())
        .unwrap_or_default();
    names.sort_unstable();
    assert_eq!(names, ["expires_at", "kdf", "nonce", "salt"]);
    assert!(!text(&challenge).contains(&HEXLOWER.encode(key.verifying_key().as_bytes())));

    // The wrong password, then the right one over a fresh ticket.
    let wrong = proof_key("a different made up password", &SALT)?;
    let proof = worker.signed(&wrong, "prove", &challenge)?;
    let refused = worker.post("/v2/auth/prove", None, &proof);
    assert_eq!(
        (refused.status, code(&refused).as_str()),
        (401, "proof_refused")
    );

    // A nonce is spent even by a failed proof.
    let replay = worker.signed(&key, "prove", &challenge)?;
    assert_eq!(worker.post("/v2/auth/prove", None, &replay).status, 401);

    let proved = worker.sign_in(&key, 2)?;
    assert_eq!(proved.status, 200, "{}", text(&proved));
    let session = rightkit_vault_sync::worker_auth::parse_session(&proved.body)?.session;
    for path in ["/v2/sync/log", "/v2/sync/roster", "/v2/sync/checkpoints"] {
        let res = worker.get(path, None, &session);
        assert_eq!(res.status, 200, "{path} {}", text(&res));
    }

    // Read only: no write, no erase, no pairing, no recovery registration.
    let bearer = Some(format!("Bearer {session}"));
    for path in [
        "/v2/sync/log/push",
        "/v2/sync/roster",
        "/v2/sync/checkpoints",
        "/v2/files/delete",
        "/v1/sync/zones/vault",
        "/v2/recovery/register",
        "/v2/pair/000102030405060708090a0b0c0d0e0f",
    ] {
        let res = worker.post(path, bearer.clone(), &json!({}));
        assert_eq!(
            (res.status, code(&res).as_str()),
            (403, "read_only"),
            "{path}"
        );
    }
    let erase = worker.call("DELETE", "/v1/sync/account", None, bearer, None);
    assert_eq!(
        erase.status,
        400,
        "erase needs its header: {}",
        text(&erase)
    );

    // The session ends.
    worker.now.set(NOW + 601_000);
    assert_eq!(worker.get("/v2/sync/log", None, &session).status, 401);
    Ok(())
}

#[test]
fn tickets_are_single_use_bound_and_short_lived() -> Outcome {
    let (_dir, store) = sqlite("tickets")?;
    let worker = Worker::new(store, 0);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    worker.claim(&device, Some(&SigningKey::from_bytes(&[9; 32])))?;

    let once = worker.access(1);
    assert_eq!(worker.challenge(&once).status, 200);
    assert_eq!(code(&worker.challenge(&once)), "ticket_refused");

    let mut tampered = BASE64URL_NOPAD.decode(worker.access(2).as_bytes())?;
    if let Some(last) = tampered.last_mut() {
        *last ^= 1;
    }
    let refused = [
        BASE64URL_NOPAD.encode(&tampered),
        worker.ticket(ACCESS_TICKET_DOMAIN, 3, "someone-else", ORIGIN, 600),
        worker.ticket(
            ACCESS_TICKET_DOMAIN,
            4,
            ACCOUNT,
            "https://other.example",
            600,
        ),
        worker.ticket(ACCESS_TICKET_DOMAIN, 5, ACCOUNT, "", 600),
        worker.ticket(ACCESS_TICKET_DOMAIN, 6, ACCOUNT, ORIGIN, 0),
        worker.ticket(ACCESS_TICKET_DOMAIN, 7, ACCOUNT, ORIGIN, 3600),
        worker.ticket(RECOVERY_TICKET_DOMAIN, 8, ACCOUNT, ORIGIN, 600),
    ];
    for (index, ticket) in refused.iter().enumerate() {
        let res = worker.challenge(ticket);
        assert_eq!(
            (res.status, code(&res).as_str()),
            (401, "ticket_refused"),
            "{index}"
        );
    }
    Ok(())
}

fn throttle_doubles<S: SyncStore>(store: S) -> Outcome {
    let worker = Worker::new(store, 0);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let key = SigningKey::from_bytes(&[9; 32]);
    let wrong = SigningKey::from_bytes(&[10; 32]);
    worker.claim(&device, Some(&key))?;

    let mut ticket = 0u8;
    let mut fail_five_then_block = |seconds: i64| -> Outcome {
        for _ in 0..5 {
            ticket += 1;
            assert_eq!(worker.sign_in(&wrong, ticket)?.status, 401);
        }
        ticket += 1;
        let blocked = worker.sign_in(&key, ticket)?;
        assert_eq!(blocked.status, 429, "{}", text(&blocked));
        let retry = blocked
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
            .map(|(_, value)| value.clone());
        assert_eq!(retry, Some(seconds.to_string()));
        worker.now.set(worker.now.get() + seconds * 1000);
        Ok(())
    };
    fail_five_then_block(60)?;
    fail_five_then_block(120)?;
    fail_five_then_block(240)?;

    // The right password after the wait clears the count.
    assert_eq!(worker.sign_in(&key, 100)?.status, 200);
    assert_eq!(worker.sign_in(&wrong, 101)?.status, 401);
    Ok(())
}

#[test]
fn five_failures_block_and_the_block_doubles_on_sqlite() -> Outcome {
    let (_dir, store) = sqlite("throttle")?;
    throttle_doubles(store)
}

#[test]
fn five_failures_block_and_the_block_doubles_in_memory() -> Outcome {
    throttle_doubles(MemorySyncStore::new())
}

#[test]
fn the_key_is_replaced_only_with_the_old_one_or_a_recovery_ticket() -> Outcome {
    let (_dir, store) = sqlite("rotate")?;
    let worker = Worker::new(store, 0);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let first = SigningKey::from_bytes(&[9; 32]);
    let second = SigningKey::from_bytes(&[10; 32]);
    let third = SigningKey::from_bytes(&[11; 32]);

    // A vault claimed without a key: the device registers the first one, and only the first.
    let token = worker.claim(&device, None)?;
    assert_eq!(
        code(&worker.challenge(&worker.access(1))),
        "proof_not_configured"
    );
    let bearer = Some(format!("Bearer {token}"));
    assert_eq!(
        worker
            .post("/v2/auth/rotate", bearer.clone(), &registration(&first))
            .status,
        200
    );
    let again = worker.post("/v2/auth/rotate", bearer, &registration(&second));
    assert_eq!(code(&again), "proof_required");

    // Password change: a proof with the old key, over the new key and its settings.
    let challenge = worker.challenge(&worker.access(2));
    let mut old_transcript = registration(&second);
    if let (Some(into), Value::Object(from)) = (
        old_transcript.as_object_mut(),
        worker.signed(&first, "rotate", &challenge)?,
    ) {
        into.extend(from);
    }
    let res = worker.post("/v2/auth/rotate", None, &old_transcript);
    assert_eq!(code(&res), "proof_refused", "the new key is not signed");

    // A key or a setting swapped on the way is refused.
    for (name, value) in [
        (
            "public_key",
            json!(HEXLOWER.encode(third.verifying_key().as_bytes())),
        ),
        ("salt", json!("08".repeat(16))),
        (
            "kdf",
            json!({"memory_kib": 65536, "iterations": 2, "lanes": 1}),
        ),
    ] {
        worker.now.set(worker.now.get() + 3_600_000);
        let id = 40 + u8::try_from(name.len())?;
        let challenge = worker.challenge(&worker.access(id));
        let mut body = worker.rotation(&first, &second, &challenge)?;
        if let Some(map) = body.as_object_mut() {
            map.insert(name.to_owned(), value);
        }
        let res = worker.post("/v2/auth/rotate", None, &body);
        assert_eq!(code(&res), "proof_refused", "{name}");
    }

    worker.now.set(worker.now.get() + 3_600_000);
    let challenge = worker.challenge(&worker.access(3));
    let body = worker.rotation(&first, &second, &challenge)?;
    // A browser may send its proof session along.
    let session = worker.session(&first, 30)?;
    let res = worker.post("/v2/auth/rotate", Some(format!("Bearer {session}")), &body);
    assert_eq!(res.status, 200, "{}", text(&res));
    assert_eq!(worker.sign_in(&first, 4)?.status, 401);
    assert_eq!(worker.sign_in(&second, 5)?.status, 200);

    // Settings below the floor are not stored.
    let weak = json!({"memory_kib": 19456, "iterations": 3, "lanes": 4});
    let challenge = worker.challenge(&worker.access(31));
    let mut body = worker.rotation(&second, &third, &challenge)?;
    set(&mut body, "kdf", weak);
    assert_eq!(worker.post("/v2/auth/rotate", None, &body).status, 400);

    // Forgotten password: a recovery ticket and a held key. The ticket alone is refused.
    let with = |ticket: &str, key: &SigningKey| {
        let mut body = registration(key);
        set(&mut body, "recovery_ticket", json!(ticket));
        body
    };
    let res = worker.post("/v2/auth/rotate", None, &with(&worker.access(6), &third));
    assert_eq!(code(&res), "ticket_refused");
    let recovery = worker.ticket(RECOVERY_TICKET_DOMAIN, 7, ACCOUNT, ORIGIN, 600);
    let res = worker.post("/v2/auth/rotate", None, &with(&recovery, &third));
    assert_eq!(code(&res), "proof_required");
    let stranger = DeviceKeys::from_seeds(&[50; 32], &[51; 32])?;
    let body = worker.recovery(&recovery, &stranger, &third)?;
    assert_eq!(
        code(&worker.post("/v2/auth/rotate", None, &body)),
        "proof_refused"
    );
    let body = worker.recovery(&recovery, &device, &third)?;
    let res = worker.post("/v2/auth/rotate", None, &body);
    assert_eq!(res.status, 200, "{}", text(&res));
    let bearer = Some(format!("Bearer {recovery}"));
    let res = worker.call("GET", "/v2/auth/header", None, bearer, None);
    assert_eq!(res.status, 200, "reading stays possible; rotating does not");
    assert_eq!(worker.sign_in(&third, 8)?.status, 200);
    Ok(())
}

// ---- compaction (S12) ----

struct Log<'a, S: SyncStore> {
    worker: &'a Worker<S>,
    device: DeviceKeys,
    token: String,
    seq: u64,
    link: Hash,
}

impl<S: SyncStore> Log<'_, S> {
    fn op(
        &self,
        item: &str,
        parents: Vec<String>,
        size: usize,
    ) -> Result<SignedOp, Box<dyn std::error::Error>> {
        self.op_at(self.seq + 1, item, parents, size)
    }

    fn op_at(
        &self,
        counter: u64,
        item: &str,
        parents: Vec<String>,
        size: usize,
    ) -> Result<SignedOp, Box<dyn std::error::Error>> {
        Ok(SignedOp::create(
            &self.device,
            OpDraft {
                account: ACCOUNT,
                counter,
                collection: "vault",
                item,
                parents,
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: vec![u8::try_from(counter % 250)? + 1; size],
            },
        )?)
    }

    /// Push one op; `true` when accepted, `false` when the cap refused it.
    fn push(&mut self, op: &SignedOp) -> Result<bool, Box<dyn std::error::Error>> {
        let body = json!({"ops": [{
            "seq": self.seq + 1,
            "prev": HEXLOWER.encode(&self.link),
            "op": op,
        }]});
        let auth = Some(format!("Bearer {}", self.token));
        let res = self.worker.post("/v2/sync/log/push", auth, &body);
        assert_eq!(res.status, 200, "{}", text(&res));
        let answer = json_of(&res)?;
        match answer.pointer("/outcomes/0/status").and_then(Value::as_str) {
            Some("accepted") => {
                self.seq += 1;
                self.link = chain_link(&self.link, self.seq, &op.envelope_hash());
                Ok(true)
            }
            _ => {
                assert!(text(&res).contains("quota_exceeded"), "{}", text(&res));
                Ok(false)
            }
        }
    }

    /// Say this device holds the log up to here.
    fn checkpoint(&self, counter: u64) {
        // Every test claims with these seeds, so this is the roster's first entry.
        let root = DeviceKeys::from_seeds(&[1; 32], &[2; 32])
            .unwrap_or_else(|err| unreachable!("seeds: {err}"));
        let roster = RosterEntry::bootstrap(ACCOUNT, &root);
        let mut cp = SignedCheckpoint {
            account: ACCOUNT.to_owned(),
            device: self.device.id().clone(),
            counter,
            server_seq: self.seq,
            chain_link: self.link,
            roster_seq: 1,
            roster_hash: roster.hash(),
            heads_digest: ZERO_HASH,
            signature: Vec::new(),
        };
        cp.signature = self.device.sign(&cp.signing_bytes());
        let auth = Some(format!("Bearer {}", self.token));
        let res = self
            .worker
            .post("/v2/sync/checkpoints", auth, &json!({"checkpoint": cp}));
        assert_eq!(res.status, 200, "{}", text(&res));
    }

    fn pull(&self, query: &str) -> HttpResponse {
        self.worker.get("/v2/sync/log", Some(query), &self.token)
    }
}

/// Every served op still signs and chains from the first entry; returns how many have no body.
fn verify_chain(
    page: &HttpResponse,
    device: &DeviceKeys,
) -> Result<usize, Box<dyn std::error::Error>> {
    let page = json_of(page)?;
    let mut link = ZERO_HASH;
    let mut emptied = 0;
    let ops = page.get("ops").and_then(Value::as_array).ok_or("no ops")?;
    for (index, served) in ops.iter().enumerate() {
        let op: SignedOp = serde_json::from_value(served.get("op").cloned().ok_or("no op")?)?;
        let key = ed25519_dalek::VerifyingKey::from_bytes(&device.sign_public())?;
        key.verify_strict(
            &op.signing_bytes(),
            &ed25519_dalek::Signature::from_slice(&op.signature)?,
        )?;
        link = chain_link(&link, u64::try_from(index)? + 1, &op.envelope_hash());
        emptied += usize::from(op.ciphertext.is_empty());
    }
    let head = page
        .get("head_link")
        .and_then(Value::as_str)
        .ok_or("no head")?;
    assert_eq!(head, HEXLOWER.encode(&link));
    Ok(emptied)
}

/// Fill the cap with revisions of one item, compact, and carry on.
fn fills_compacts_and_continues<S: SyncStore>(store: S) -> Outcome {
    let worker = Worker::new(store, 1_000);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let token = worker.claim(&device, None)?;
    let mut log = Log {
        worker: &worker,
        device,
        token,
        seq: 0,
        link: ZERO_HASH,
    };

    let mut parents = Vec::new();
    for _ in 0..10 {
        let op = log.op("login", parents, 100)?;
        parents = vec![op.revision.clone()];
        assert!(log.push(&op)?);
    }
    let next = log.op("login", parents.clone(), 100)?;
    assert!(!log.push(&next)?, "the cap is full");

    // Confirmed by checkpoint, but the client has not said it reads compacted rows: nothing goes.
    log.checkpoint(1);
    assert!(!log.push(&next)?);
    assert_eq!(verify_chain(&log.pull("after=0"), &log.device)?, 0);

    assert_eq!(log.pull("after=0&compacted=1").status, 200);
    assert!(log.push(&next)?, "compaction made room");

    // Nine superseded bodies went; the then head and the new one remain.
    let page = log.pull("after=0&compacted=1");
    assert_eq!(verify_chain(&page, &log.device)?, 9);
    let old = log.pull("after=0");
    assert_eq!((old.status, code(&old).as_str()), (409, "client_too_old"));

    // And it keeps going well past what the cap would have held.
    parents = vec![next.revision.clone()];
    for counter in 2..30 {
        log.checkpoint(counter);
        let op = log.op("login", parents, 100)?;
        parents = vec![op.revision.clone()];
        assert!(log.push(&op)?, "push {counter}");
    }

    // Live data still counts: distinct items fill the cap and stay refused.
    let mut held = 0;
    for index in 0..12 {
        log.checkpoint(30 + index);
        let op = log.op(&format!("item-{index}"), Vec::new(), 100)?;
        if !log.push(&op)? {
            break;
        }
        held += 1;
    }
    assert_eq!(
        held, 9,
        "one login head and nine other items fill 1,000 bytes"
    );
    Ok(())
}

#[test]
fn a_full_log_compacts_and_continues_on_sqlite() -> Outcome {
    let (_dir, store) = sqlite("compact")?;
    fills_compacts_and_continues(store)
}

#[test]
fn a_full_log_compacts_and_continues_in_memory() -> Outcome {
    fills_compacts_and_continues(MemorySyncStore::new())
}

/// The same contract against a real Worker on the local runtime, so the D1 statements run.
///
/// Start `rightkit-vault-sync-worker` with `wrangler dev --local` on a fresh database, with the
/// constants above as `ENROLMENT_CLAIM_SECRET`, `ALLOWED_APPS`, the ticket public key and
/// `ACCOUNT_STORAGE_CAP_BYTES = "1000"`, then:
/// `WARD_LOCAL_WORKER=http://127.0.0.1:8787 cargo test --test browser_auth -- --ignored`
#[test]
#[ignore = "needs a running local Worker"]
fn a_local_worker_keeps_the_same_contract() -> Outcome {
    let origin = std::env::var("WARD_LOCAL_WORKER")?;
    let mut worker = Worker::new(MemorySyncStore::new(), 1_000);
    worker.origin = origin;
    worker.remote = Some(rightkit_http::Client::new(
        rightkit_http::ClientConfig::default()
            .https_only(false)
            .address_policy(rightkit_http::AddressPolicy::default().allow_loopback()),
    ));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    worker.now.set(i64::try_from(now.as_millis())?);

    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let key = proof_key(PASSWORD, &SALT)?;
    let token = worker.claim(&device, Some(&key))?;

    let ticket = worker.access(1);
    for path in ["/v2/sync/log", "/v2/sync/roster", "/v2/files"] {
        assert_eq!(worker.get(path, None, &ticket).status, 401, "{path}");
    }
    let challenge = worker.challenge(&ticket);
    assert_eq!(challenge.status, 200, "{}", text(&challenge));
    assert_eq!(code(&worker.challenge(&ticket)), "ticket_refused");

    let proved = worker.sign_in(&key, 2)?;
    assert_eq!(proved.status, 200, "{}", text(&proved));
    let session = rightkit_vault_sync::worker_auth::parse_session(&proved.body)?.session;
    for path in [
        "/v2/sync/log",
        "/v2/sync/roster",
        "/v2/sync/checkpoints",
        "/v2/files",
    ] {
        let res = worker.get(path, None, &session);
        assert_eq!(res.status, 200, "{path} {}", text(&res));
    }
    let write = worker.post(
        "/v2/sync/log/push",
        Some(format!("Bearer {session}")),
        &json!({}),
    );
    assert_eq!(code(&write), "read_only");

    // Rotate with the old key, then by recovery ticket.
    let second = SigningKey::from_bytes(&[10; 32]);
    let challenge = worker.challenge(&worker.access(3));
    let body = worker.rotation(&key, &second, &challenge)?;
    let res = worker.post("/v2/auth/rotate", None, &body);
    assert_eq!(res.status, 200, "{}", text(&res));
    assert_eq!(worker.sign_in(&second, 4)?.status, 200);
    let recovery = worker.ticket(RECOVERY_TICKET_DOMAIN, 5, ACCOUNT, &worker.origin, 600);
    let reset = worker.recovery(&recovery, &device, &key)?;
    let res = worker.post("/v2/auth/rotate", None, &reset);
    assert_eq!(res.status, 200, "{}", text(&res));
    let header = json!({"header": {"format": "made-up"}, "recovery_wraps": [], "record": null});
    let res = worker.post("/v2/auth/header", Some(format!("Bearer {token}")), &header);
    assert_eq!(res.status, 200, "{}", text(&res));
    let res = worker.get("/v2/auth/header", None, &session);
    let answer = json_of(&res)?;
    assert_eq!(at(&answer, "/header/format"), "made-up", "{}", text(&res));

    // Fill, compact, continue.
    let mut log = Log {
        worker: &worker,
        device,
        token,
        seq: 0,
        link: ZERO_HASH,
    };
    let mut parents = Vec::new();
    for _ in 0..10 {
        let op = log.op("login", parents, 100)?;
        parents = vec![op.revision.clone()];
        assert!(log.push(&op)?);
    }
    let next = log.op("login", parents, 100)?;
    assert!(!log.push(&next)?);
    log.checkpoint(1);
    assert_eq!(log.pull("after=0&compacted=1").status, 200);
    assert!(log.push(&next)?, "compaction made room");
    assert_eq!(
        verify_chain(&log.pull("after=0&compacted=1"), &log.device)?,
        9
    );
    assert_eq!(code(&log.pull("after=0")), "client_too_old");

    // Five failures, then blocked.
    let wrong = SigningKey::from_bytes(&[99; 32]);
    for id in 10..15 {
        assert_eq!(worker.sign_in(&wrong, id)?.status, 401);
    }
    let blocked = worker.sign_in(&key, 15)?;
    assert_eq!(blocked.status, 429, "{}", text(&blocked));
    Ok(())
}

/// A batch that reaches the cap part way is not compacted in that request; the next push is, takes
/// one operation and asks for the rest again. This keeps one request inside D1's statement limit.
#[test]
fn compaction_never_shares_a_request_with_a_batch() -> Outcome {
    let (_dir, store) = sqlite("batch")?;
    let worker = Worker::new(store, 500);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let token = worker.claim(&device, None)?;
    let mut log = Log {
        worker: &worker,
        device,
        token,
        seq: 0,
        link: ZERO_HASH,
    };
    let mut parents = Vec::new();
    for _ in 0..3 {
        let op = log.op("login", parents, 100)?;
        parents = vec![op.revision.clone()];
        assert!(log.push(&op)?);
    }
    log.checkpoint(1);
    assert_eq!(log.pull("after=0&compacted=1").status, 200);

    // Four more revisions in one batch: two fit under the cap, the third does not.
    let mut batch = Vec::new();
    let (mut seq, mut link) = (log.seq, log.link);
    for _ in 0..4 {
        let op = log.op_at(seq + 1, "login", parents.clone(), 100)?;
        parents = vec![op.revision.clone()];
        batch.push(json!({"seq": seq + 1, "prev": HEXLOWER.encode(&link), "op": op}));
        seq += 1;
        link = chain_link(&link, seq, &op.envelope_hash());
    }
    let auth = Some(format!("Bearer {}", log.token));
    let statuses = |ops: &[Value]| -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let res = worker.post("/v2/sync/log/push", auth.clone(), &json!({"ops": ops}));
        Ok(json_of(&res)?
            .get("outcomes")
            .and_then(Value::as_array)
            .ok_or_else(|| text(&res))?
            .iter()
            .map(|o| {
                let status = o.get("status").and_then(Value::as_str).unwrap_or("");
                let code = o.get("code").and_then(Value::as_str).unwrap_or("");
                format!("{status} {code}").trim().to_owned()
            })
            .collect())
    };
    let first = statuses(&batch)?;
    assert_eq!(
        first.get(..3).ok_or("outcomes")?,
        ["accepted", "accepted", "rejected quota_exceeded"]
    );
    assert_eq!(
        verify_chain(&log.pull("after=0&compacted=1"), &log.device)?,
        0
    );

    // The client sends what was refused again: compaction runs, one is taken, one is to be resent.
    let second = statuses(batch.get(2..).ok_or("batch")?)?;
    assert_eq!(second, ["accepted", "rejected chain_mismatch"]);
    assert!(verify_chain(&log.pull("after=0&compacted=1"), &log.device)? > 0);
    assert_eq!(statuses(batch.get(3..).ok_or("batch")?)?, ["accepted"]);
    Ok(())
}

/// `prove` needs no credential, so a stranger's junk must not count against the owner's account:
/// only an attempt on a challenge that was really issued does.
#[test]
fn strangers_cannot_lock_the_owner_out_and_addresses_cannot_dodge_the_account_limit() -> Outcome {
    let (_dir, store) = sqlite("lockout")?;
    let worker = Worker::new(store, 0);
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let key = SigningKey::from_bytes(&[9; 32]);
    let wrong = SigningKey::from_bytes(&[10; 32]);
    worker.claim(&device, Some(&key))?;

    let junk = json!({"nonce": "00".repeat(16), "signature": "00".repeat(64)});
    for host in 1..=20 {
        *worker.ip.borrow_mut() = format!("198.51.100.{host}");
        assert_eq!(worker.post("/v2/auth/prove", None, &junk).status, 401);
    }
    *worker.ip.borrow_mut() = "192.0.2.7".to_owned();
    assert_eq!(worker.sign_in(&key, 1)?.status, 200);

    // Real guesses from a new address each time still run out, per account.
    for id in 2..7 {
        *worker.ip.borrow_mut() = format!("203.0.113.{id}");
        assert_eq!(worker.sign_in(&wrong, id)?.status, 401);
    }
    *worker.ip.borrow_mut() = "203.0.113.99".to_owned();
    assert_eq!(worker.sign_in(&key, 7)?.status, 429);
    Ok(())
}

// ---- with the format crate's own client (lane L2) ----

/// A password alone opens the way in: L2's challenge parser, proof and session parser against this
/// Worker, then a new browser enrolled by the sign-in device, then compaction with that device on
/// the roster.
#[test]
fn l2s_client_proves_reads_the_vault_and_enrols_a_browser() -> Outcome {
    use rightkit_password_vault::{KdfParams, Vault};
    use rightkit_vault_sync::account_device::{enroll_body, header_body, SignInState};
    use rightkit_vault_sync::worker_auth::{parse_session, registration, Challenge, WorkerTarget};
    use rightkit_vault_sync::{
        enroll_with_sign_in, sign_in_device_keys, Config, Roster, SyncClient,
    };

    let (_dir, store) = sqlite("l2-client")?;
    let worker = Worker::new(store, 500);
    let vault =
        Vault::create_in_memory_for_account(ACCOUNT, PASSWORD, "Personal", KdfParams::minimum())?;
    let mut member = SyncClient::create(
        ACCOUNT,
        DeviceKeys::from_seeds(&[1; 32], &[2; 32])?,
        Config::default(),
    )?;
    let root_entry = member
        .roster()
        .entries()
        .first()
        .cloned()
        .ok_or("no root")?;
    let claim = json!({"app": APP, "entry": root_entry, "worker_auth": registration(&vault)?});
    let res = worker.post("/v2/owner/claim", Some(format!("Claim {CLAIM}")), &claim);
    assert_eq!(res.status, 201, "{}", text(&res));
    let device_token = field(&res, "token")?;
    let member_auth = Some(format!("Bearer {device_token}"));

    let sign_in = sign_in_device_keys(&[9; 32], ACCOUNT)?;
    let entry = member.enroll_sign_in_device(&sign_in)?;
    let res = worker.post(
        "/v2/sync/roster",
        member_auth.clone(),
        &json!({"entry": entry}),
    );
    assert_eq!(res.status, 200, "{}", text(&res));
    let res = worker.post(
        "/v2/auth/header",
        member_auth,
        &header_body(&json!({"format": "made-up"}), &[], &Value::Null),
    );
    assert_eq!(res.status, 200, "{}", text(&res));

    // The new browser: ticket, challenge, the password, a session.
    let answer = worker.challenge(&worker.access(1));
    let challenge = Challenge::parse(&answer.body)?;
    let keys = challenge.derive_keys(PASSWORD, ACCOUNT)?;
    let target = WorkerTarget {
        account_id: ACCOUNT,
        origin: ORIGIN,
    };
    let proved = worker.post("/v2/auth/prove", None, &challenge.prove_body(&keys, target));
    assert_eq!(proved.status, 200, "{}", text(&proved));
    let session = parse_session(&proved.body)?;
    assert_eq!(session.expires_at, u64::try_from(NOW / 1000)? + 600);

    let res = worker.get("/v2/auth/header", None, &session.session);
    assert_eq!(res.status, 200, "{}", text(&res));
    let state: SignInState = serde_json::from_slice(&res.body)?;
    assert_eq!(at(&state.header, "/format"), "made-up");
    let root = state.roster.first().ok_or("no entries")?.device.clone();
    let mut roster = Roster::new(ACCOUNT, root);
    for entry in &state.roster {
        roster.apply(entry)?;
    }

    let browser = DeviceKeys::from_seeds(&[3; 32], &[4; 32])?;
    let auth = Some(format!("Bearer {}", session.session));
    // A proof session writes nothing but this enrolment.
    let entry = enroll_with_sign_in(&roster, &sign_in_device_keys(&[9; 32], ACCOUNT)?, &browser)?;
    let res = worker.post("/v2/sync/roster", auth.clone(), &json!({"entry": entry}));
    assert_eq!(code(&res), "read_only");
    let header = header_body(&json!({}), &[], &Value::Null);
    let res = worker.post("/v2/auth/header", auth.clone(), &header);
    assert_eq!(code(&res), "read_only");
    let res = worker.post("/v2/auth/enroll", auth.clone(), &enroll_body(&root_entry));
    assert_eq!(code(&res), "sign_in_only");
    let res = worker.post("/v2/auth/enroll", auth, &enroll_body(&entry));
    assert_eq!(res.status, 200, "{}", text(&res));

    // The sign-in device never pulls or checkpoints; it must not stop compaction.
    let browser_token = {
        let res = worker.post(
            "/v2/device/challenge",
            None,
            &json!({"account": ACCOUNT, "device": browser.id()}),
        );
        let challenge = field(&res, "challenge")?;
        let audience = field(&res, "audience")?;
        let expires_at = at(&json_of(&res)?, "/expiresAt").as_u64().ok_or("expiry")?;
        let bytes: [u8; 32] = HEXLOWER
            .decode(challenge.as_bytes())?
            .try_into()
            .map_err(|_| "challenge")?;
        let signature = browser.sign(&rightkit_vault_sync::session_bytes(
            ACCOUNT,
            browser.id(),
            &rightkit_vault_sync::SessionChallenge {
                challenge: bytes,
                audience,
                expires_at,
            },
        ));
        let res = worker.post(
            "/v2/device/session",
            None,
            &json!({"account": ACCOUNT, "device": browser.id(), "challenge": challenge,
                    "signature": HEXLOWER.encode(&signature)}),
        );
        field(&res, "token")?
    };
    let mut log = Log {
        worker: &worker,
        device: DeviceKeys::from_seeds(&[1; 32], &[2; 32])?,
        token: device_token,
        seq: 0,
        link: ZERO_HASH,
    };
    let mut parents = Vec::new();
    for _ in 0..3 {
        let op = log.op("login", parents, 100)?;
        parents = vec![op.revision.clone()];
        assert!(log.push(&op)?);
    }
    // Both syncing devices confirm and say they read compacted rows.
    log.checkpoint(1);
    assert_eq!(log.pull("after=0&compacted=1").status, 200);
    let (seq, link) = (log.seq, log.link);
    let theirs = Log {
        worker: &worker,
        device: browser,
        token: browser_token,
        seq,
        link,
    };
    theirs.checkpoint(1);
    assert_eq!(theirs.pull("after=0&compacted=1").status, 200);
    let next = log.op("login", parents, 300)?;
    assert!(log.push(&next)?, "compaction made room");
    Ok(())
}

#[test]
fn a_worker_refuses_the_other_apps_ticket_and_proof() -> Outcome {
    use rightkit_vault_sync_server::{proof_transcript_in, PRANA, WARD};
    let device = DeviceKeys::from_seeds(&[1; 32], &[2; 32])?;
    let proof = SigningKey::from_bytes(&[5; 32]);
    for (mine, other) in [(&WARD, &PRANA), (&PRANA, &WARD)] {
        let mut settings = config(1 << 20);
        settings.app = mine;
        let mut worker = Worker::new(MemorySyncStore::default(), 1 << 20);
        worker.service = SyncService::new(MemorySyncStore::default(), settings);
        worker.claim(&device, Some(&proof))?;

        let foreign = worker.ticket(other.access_ticket_domain, 1, ACCOUNT, ORIGIN, 600);
        assert_eq!(worker.challenge(&foreign).status, 401, "{}", mine.id);

        let challenge =
            worker.challenge(&worker.ticket(mine.access_ticket_domain, 2, ACCOUNT, ORIGIN, 600));
        assert_eq!(challenge.status, 200, "{}", text(&challenge));
        for (app, status) in [(other, 401), (mine, 200)] {
            let challenge = worker.challenge(&worker.ticket(
                mine.access_ticket_domain,
                if status == 401 { 3 } else { 4 },
                ACCOUNT,
                ORIGIN,
                600,
            ));
            let nonce_hex = field(&challenge, "nonce")?;
            let nonce: [u8; 16] = HEXLOWER
                .decode(nonce_hex.as_bytes())?
                .try_into()
                .map_err(|_| "nonce length")?;
            let expires_at = json_of(&challenge)?
                .get("expires_at")
                .and_then(Value::as_u64)
                .ok_or("no expiry")?;
            let message = proof_transcript_in(
                app.proof_domain,
                ACCOUNT,
                ORIGIN,
                "prove",
                &nonce,
                expires_at,
            );
            let body = json!({
                "nonce": nonce_hex,
                "signature": HEXLOWER.encode(&proof.sign(&message).to_bytes()),
            });
            let res = worker.post("/v2/auth/prove", None, &body);
            assert_eq!(res.status, status, "{} {}", mine.id, text(&res));
        }
    }
    Ok(())
}
