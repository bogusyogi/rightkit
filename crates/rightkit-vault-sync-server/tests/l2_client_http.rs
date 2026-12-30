//! The `/v2/auth` routes over real HTTP, driven by the format crates' own client (lane L2): its sync
//! client publishes the sign-in device and its key wraps, and its proof, header, enrolment and
//! rotate code makes every request.

#![cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer, SigningKey};
use rightkit_http::{AddressPolicy, Client, ClientConfig, Request, Response};
use rightkit_password_vault::{ItemDraft, ItemKind, KdfParams, SecretString, Vault};
use rightkit_vault_sync::account_device::{enroll_body, header_body, sign_in_browser, SignInState};
use rightkit_vault_sync::mirror::Mirror;
use rightkit_vault_sync::worker_auth::{
    parse_session, registration, Challenge, RecoveryChallenge, Session, WorkerTarget,
};
use rightkit_vault_sync::{
    generate_recovery_code, sign_in_device_keys, Config, DeviceKeys, DeviceTokens, HttpSyncServer,
    RecoveryKeys, RosterEntry, SyncClient, SyncServer,
};
use rightkit_vault_sync_server::{
    serve_selfhost, SelfHostConfig, Ticket, ACCESS_TICKET_DOMAIN, RECOVERY_TICKET_DOMAIN,
};
use serde_json::{json, Value};

type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;
type Answer<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const ORIGIN: &str = "https://sync.example.com";
const ACCOUNT: &str = "acct-0001";
const CLAIM: &str = "l2-client-test-claim-secret-0123456789abcdef";
const PASSWORD: &str = "correct horse battery staple, made up";
const NEW_PASSWORD: &str = "violet anchor pudding, also made up";

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn http() -> Client {
    Client::new(
        ClientConfig::default()
            .https_only(false)
            .address_policy(AddressPolicy::default().allow_loopback()),
    )
}

fn ticket_key() -> SigningKey {
    SigningKey::from_bytes(&[41; 32])
}

fn ticket(domain: &str, id: u8) -> Answer<String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let ticket = Ticket {
        account_id: ACCOUNT.to_owned(),
        worker_origin: ORIGIN.to_owned(),
        ticket_id: [id; 16],
        expires_at: now.as_secs() + 600,
    };
    let signature = ticket_key().sign(&ticket.signed_bytes(domain)).to_bytes();
    Ok(ticket.encode(domain, &signature))
}

fn post(url: &str, path: &str, bearer: Option<&str>, body: Option<&Value>) -> Answer<Response> {
    let mut request = Request::post(format!("{url}{path}"));
    if let Some(token) = bearer {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    if let Some(body) = body {
        request = request
            .header("content-type", "application/json")
            .body(body.to_string());
    }
    Ok(http().send_any(&request)?)
}

fn get_header(url: &str, bearer: &str) -> Answer<Response> {
    let request = Request::get(format!("{url}/v2/auth/header"))
        .header("authorization", format!("Bearer {bearer}"));
    Ok(http().send_any(&request)?)
}

const TARGET: WorkerTarget<'static> = WorkerTarget {
    account_id: ACCOUNT,
    origin: ORIGIN,
};

fn challenge(url: &str, id: u8) -> Answer<Challenge> {
    let res = post(
        url,
        "/v2/auth/challenge",
        Some(&ticket(ACCESS_TICKET_DOMAIN, id)?),
        None,
    )?;
    assert_eq!(res.status, 200, "{}", res.text());
    Ok(Challenge::parse(res.text().as_bytes())?)
}

fn prove(url: &str, password: &str, id: u8) -> Answer<Option<Session>> {
    let challenge = challenge(url, id)?;
    let keys = challenge.derive_keys(password, ACCOUNT)?;
    let res = post(
        url,
        "/v2/auth/prove",
        None,
        Some(&challenge.prove_body(&keys, TARGET)),
    )?;
    Ok((res.status == 200)
        .then(|| parse_session(res.text().as_bytes()))
        .transpose()?)
}

fn journey(url: &str) -> Outcome {
    let keys = |seed: u8| DeviceKeys::from_seeds(&[seed; 32], &[seed + 100; 32]);
    let mut vault =
        Vault::create_in_memory_for_account(ACCOUNT, PASSWORD, "Personal", KdfParams::minimum())?;

    // The first device claims the vault with the proof key, then syncs a collection and publishes
    // the sign-in device with its wraps.
    let claim = json!({
        "app": "ward",
        "entry": RosterEntry::bootstrap(ACCOUNT, &keys(1)?),
        "worker_auth": registration(&vault)?,
    });
    let request = Request::post(format!("{url}/v2/owner/claim"))
        .header("authorization", format!("Claim {CLAIM}"))
        .body(claim.to_string());
    let res = http().send_any(&request)?;
    assert_eq!(res.status, 201, "{}", res.text());
    let device_token = res
        .json::<Value>()?
        .pointer("/token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    // The recovery code's proof, signed by L2's `RecoveryKeys`, opens a recovery session.
    let code = generate_recovery_code()?;
    let recovery_keys = RecoveryKeys::derive(&code, ACCOUNT)?;
    let body =
        json!({"verifier": recovery_keys.verifier_hex(), "meta": {"version": 1}, "generation": 1});
    let res = post(
        url,
        "/v2/recovery/register",
        Some(&device_token),
        Some(&body),
    )?;
    assert_eq!(res.status, 200, "{}", res.text());
    // The code-only routes are not served on a Ward vault (contracts 1.2).
    let asked = json!({"account": ACCOUNT, "lookup": recovery_keys.lookup_id()});
    for path in [
        "/v2/recovery/challenge",
        "/v2/recovery/session",
        "/v2/recovery/enroll",
        "/v2/recovery/webauthn/session",
    ] {
        assert_eq!(post(url, path, None, Some(&asked))?.status, 404, "{path}");
    }

    let server = HttpSyncServer::with_device_session(
        http(),
        url,
        ORIGIN,
        ACCOUNT,
        keys(1)?,
        Box::new(|| None),
    )?;
    let mut member = SyncClient::create(ACCOUNT, keys(1)?, Config::default())?;
    member.register_collection("c1", &[5; 32])?;
    member.sync(&server, 1)?;
    let root_key = vault.export_root_key()?;
    let sign_in = sign_in_device_keys(root_key.expose(), ACCOUNT)?;
    member.enroll_sign_in_device(&sign_in)?;
    member.sync(&server, 2)?;
    let header = header_body(
        &json!({"format": "made-up"}),
        &[],
        &json!({"signed": "made-up"}),
    );
    let res = post(url, "/v2/auth/header", Some(&device_token), Some(&header))?;
    assert_eq!(res.status, 200, "{}", res.text());
    assert_eq!(get_header(url, &device_token)?.status, 200);

    // A new browser: the password, then the header, the wraps and its own enrolment.
    let session = prove(url, PASSWORD, 1)?.ok_or("the password was refused")?;
    let res = get_header(url, &session.session)?;
    assert_eq!(res.status, 200, "{}", res.text());
    let state: SignInState = serde_json::from_str(&res.text())?;
    assert!(!state.wraps.is_empty(), "the sign-in device's wraps");
    assert!(state.wraps.iter().all(|w| w.recipient == *sign_in.id()));
    assert_eq!(
        state.record.pointer("/signed").and_then(Value::as_str),
        Some("made-up")
    );
    let browser = keys(3)?;
    let entry = sign_in_browser(&state, &mut vault, &browser)?;
    let res = post(
        url,
        "/v2/auth/enroll",
        Some(&device_token),
        Some(&enroll_body(&entry)),
    )?;
    assert_eq!(res.status, 401, "enrolling takes a proof session");
    let res = post(
        url,
        "/v2/auth/enroll",
        Some(&session.session),
        Some(&enroll_body(&entry)),
    )?;
    assert_eq!(res.status, 200, "{}", res.text());
    let tokens = DeviceTokens::with_client(http(), url, ORIGIN, ACCOUNT, browser)?;
    assert!(rightkit_sync::http::TokenSource::bearer(&tokens)?.is_some());

    // A password change, signed by the old key over the new one.
    let pending = vault.prepare_password_change(PASSWORD, NEW_PASSWORD)?;
    let body = challenge(url, 2)?.rotate_body(&pending, TARGET)?;
    let res = post(url, "/v2/auth/rotate", None, Some(&body))?;
    assert_eq!(res.status, 200, "{}", res.text());
    vault.commit_password(pending)?;
    assert!(prove(url, PASSWORD, 3)?.is_none());
    assert!(prove(url, NEW_PASSWORD, 4)?.is_some());

    // A forgotten password (contracts 1.2), driven through L2's `HttpSyncServer` recovery transport.
    let recovery = ticket(RECOVERY_TICKET_DOMAIN, 5)?;
    let alone_bytes = server
        .auth_recovery_challenge(&recovery)?
        .ok_or("no recovery challenge")?;
    let alone: Value = serde_json::from_slice(&alone_bytes)?;
    let mut names: Vec<&str> = alone
        .as_object()
        .map(|m| m.keys().map(String::as_str).collect())
        .unwrap_or_default();
    names.sort_unstable();
    assert_eq!(names, ["expires_at", "nonce", "recovery_wraps"]);
    let first_challenge = RecoveryChallenge::parse(&alone_bytes)?;

    let pending = vault.prepare_password_reset(PASSWORD)?;
    let (kdf, salt) = pending.kdf();
    let unsigned_rotate = json!({
        "recovery_ticket": recovery,
        "public_key": HEXLOWER.encode(&pending.public_key()),
        "salt": salt,
        "kdf": kdf,
    });
    assert!(
        server.auth_rotate(&unsigned_rotate).is_err(),
        "a ticket alone replaces no key"
    );

    // The key the user holds: the sign-in device, from the root key a recovery wrap opens.
    let held = sign_in_device_keys(vault.export_root_key()?.expose(), ACCOUNT)?;
    assert!(
        server
            .auth_recover(&recovery, &first_challenge.recover_body(&keys(9)?, TARGET))
            .is_err(),
        "a key that is not on the roster"
    );
    assert!(
        server
            .auth_recover(&recovery, &first_challenge.recover_body(&held, TARGET))
            .is_err(),
        "the nonce was spent"
    );
    let second_bytes = server
        .auth_recovery_challenge(&recovery)?
        .ok_or("no second recovery challenge")?;
    let second_challenge = RecoveryChallenge::parse(&second_bytes)?;
    let full_bytes = server
        .auth_recover(&recovery, &second_challenge.recover_body(&held, TARGET))?
        .ok_or("no recovered state")?;
    let state: SignInState = serde_json::from_slice(&full_bytes)?;
    assert!(!state.wraps.is_empty() && !state.roster.is_empty());

    // The rotate: the same key over the 1.1 transcript, with the second nonce.
    let rotate_challenge = RecoveryChallenge::parse(&full_bytes)?;
    let rotate_body = rotate_challenge.rotate_body(&recovery, &held, &pending, TARGET)?;
    assert!(server.auth_rotate(&rotate_body)?);
    assert!(
        server.auth_rotate(&rotate_body).is_err(),
        "the rotate nonce and ticket are spent"
    );
    vault.commit_password(pending)?;
    assert!(prove(url, PASSWORD, 6)?.is_some());
    Ok(())
}

fn compacted_journey(url: &str) -> Outcome {
    let keys = |seed: u8| DeviceKeys::from_seeds(&[seed; 32], &[seed + 100; 32]);
    let mut first =
        Vault::create_in_memory_for_account(ACCOUNT, PASSWORD, "Personal", KdfParams::minimum())?;
    let claim = json!({
        "app": "ward",
        "entry": RosterEntry::bootstrap(ACCOUNT, &keys(1)?),
        "worker_auth": registration(&first)?,
    });
    let request = Request::post(format!("{url}/v2/owner/claim"))
        .header("authorization", format!("Claim {CLAIM}"))
        .body(claim.to_string());
    assert_eq!(http().send_any(&request)?.status, 201);

    let server_a = HttpSyncServer::with_device_session(
        http(),
        url,
        ORIGIN,
        ACCOUNT,
        keys(1)?,
        Box::new(|| None),
    )?;
    let mut mirror_a = Mirror::new(
        SyncClient::create(ACCOUNT, keys(1)?, Config::default())?,
        None,
    );
    let collection = first.collections()?.remove(0).id;
    let payload = "x".repeat(2000);
    let item_id = first
        .save(
            ItemDraft {
                id: None,
                collection: collection.clone(),
                kind: ItemKind::Note,
                title: "Compacted v1".into(),
                username: None,
                origins: Vec::new(),
                fields: BTreeMap::new(),
                secrets: [("note".into(), SecretString::new(payload.clone()))].into(),
                meta: None,
                keep_history: false,
            },
            1000,
        )?
        .id;
    mirror_a.pass(&mut first, &server_a, true, 1000);
    mirror_a.pass(&mut first, &server_a, true, 1500);
    assert_eq!(
        mirror_a.status().get("code"),
        Some(&json!("ok")),
        "v1: {}",
        mirror_a.status()
    );
    for rev in 2u64..=6 {
        first.save(
            ItemDraft {
                id: Some(item_id.clone()),
                collection: collection.clone(),
                kind: ItemKind::Note,
                title: format!("Compacted v{rev}"),
                username: None,
                origins: Vec::new(),
                fields: BTreeMap::new(),
                secrets: [("note".into(), SecretString::new(format!("{payload}-{rev}")))].into(),
                meta: None,
                keep_history: false,
            },
            1000 + rev,
        )?;
        mirror_a.pass(&mut first, &server_a, true, 1000 + rev * 1000);
        mirror_a.pass(&mut first, &server_a, true, 1500 + rev * 1000);
        assert_eq!(
            mirror_a.status().get("code"),
            Some(&json!("ok")),
            "v{rev}: {}",
            mirror_a.status()
        );
    }

    // Confirm the server actually compacted superseded ciphertexts (ISS-06).
    let page = server_a.ops_since(0, 100, keys(1)?.id())?;
    let sizes: Vec<(u64, usize)> = page
        .ops
        .iter()
        .map(|o| (o.server_seq, o.op.ciphertext.len()))
        .collect();
    assert!(
        page.ops.iter().any(|o| o.op.ciphertext.is_empty()),
        "expected server compaction to clear superseded Put ciphertext, ops={sizes:?}"
    );

    // Enroll a second device via the sign-in device and pull the compacted log into a fresh vault.
    let sign_in = sign_in_device_keys(first.export_root_key()?.expose(), ACCOUNT)?;
    let mut member = SyncClient::restore(
        ACCOUNT,
        keys(1)?,
        Config::default(),
        &mirror_a.client().snapshot(),
    )?;
    for c in first.collections()? {
        let ep = first.collection_epoch(&c.id)?;
        member.load_collection_key(&c.id, ep, first.export_collection_key(&c.id, ep)?.expose())?;
    }
    member.enroll_sign_in_device(&sign_in)?;
    member.sync(&server_a, 10_000)?;
    let roster = server_a.roster_since(0)?;
    let wraps = server_a.wraps_for(sign_in.id())?;
    let state = SignInState {
        header: rightkit_vault_sync::header::Header::from_file(&first.skeleton_bytes()?)
            .ok_or("header")?
            .to_value(),
        roster: roster.clone(),
        wraps,
        recovery_wraps: Vec::new(),
        record: Value::Null,
    };
    let mut second = Vault::open_from_bytes(&first.skeleton_bytes()?)?;
    second.unlock(PASSWORD)?;
    let entry = sign_in_browser(&state, &mut second, &keys(2)?)?;
    let _ = server_a.roster_append(&entry)?;
    let server_b = HttpSyncServer::with_device_session(
        http(),
        url,
        ORIGIN,
        ACCOUNT,
        keys(2)?,
        Box::new(|| None),
    )?;
    let joined = SyncClient::join(ACCOUNT, keys(2)?, keys(1)?.id().clone(), Config::default())?;
    let mut snap = joined.snapshot();
    snap.roster = server_b.roster_since(0)?;
    let client_b = SyncClient::restore(ACCOUNT, keys(2)?, Config::default(), &snap)?;
    let mut mirror_b = Mirror::new(client_b, None);
    mirror_b.pass(&mut second, &server_b, true, 11_000);
    assert_eq!(
        mirror_b.status().get("code"),
        Some(&json!("ok")),
        "second: {}",
        mirror_b.status()
    );
    let titles: Vec<String> = second.list()?.into_iter().map(|i| i.title).collect();
    assert_eq!(titles, vec!["Compacted v6"]);
    assert_eq!(
        second.reveal(&item_id, "note")?.expose(),
        format!("{payload}-6")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compacted_log_pulls_sync_cleanly_to_a_fresh_device() -> Outcome {
    let dir = TempDir(std::env::temp_dir().join(format!("rk-l2-compacted-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0)?;
    let env: BTreeMap<&str, String> = [
        ("SELFHOST_DATA_DIR", dir.0.to_string_lossy().into_owned()),
        ("SELFHOST_HOST", "127.0.0.1".into()),
        ("SELFHOST_PORT", "0".into()),
        ("SELFHOST_PUBLIC_ORIGIN", ORIGIN.into()),
        (
            "SYNC_JWT_SECRET",
            "l2-client-test-jwt-secret-0123456789abcdefgh".into(),
        ),
        ("ALLOWED_APPS", "ward".into()),
        ("RECOVERY_APP", "ward".into()),
        ("DEPLOYMENT_MODE", "single-owner".into()),
        ("ENROLMENT_CLAIM_SECRET", CLAIM.into()),
        (
            "ACCESS_TICKET_PUBLIC_KEY",
            HEXLOWER.encode(ticket_key().verifying_key().as_bytes()),
        ),
        ("ACCOUNT_STORAGE_CAP_BYTES", "12000".into()),
    ]
    .into();
    let running = serve_selfhost(SelfHostConfig::from_env_lookup(|key| {
        env.get(key).cloned()
    })?)
    .await?;
    let url = format!("http://{}", running.addr());
    tokio::task::spawn_blocking(move || compacted_journey(&url)).await??;
    running.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_format_crates_client_signs_in_a_browser_and_changes_the_password() -> Outcome {
    let dir = TempDir(std::env::temp_dir().join(format!("rk-l2-client-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0)?;
    let env: BTreeMap<&str, String> = [
        ("SELFHOST_DATA_DIR", dir.0.to_string_lossy().into_owned()),
        ("SELFHOST_HOST", "127.0.0.1".into()),
        ("SELFHOST_PORT", "0".into()),
        ("SELFHOST_PUBLIC_ORIGIN", ORIGIN.into()),
        (
            "SYNC_JWT_SECRET",
            "l2-client-test-jwt-secret-0123456789abcdefgh".into(),
        ),
        ("ALLOWED_APPS", "ward".into()),
        ("RECOVERY_APP", "ward".into()),
        ("DEPLOYMENT_MODE", "single-owner".into()),
        ("ENROLMENT_CLAIM_SECRET", CLAIM.into()),
        (
            "ACCESS_TICKET_PUBLIC_KEY",
            HEXLOWER.encode(ticket_key().verifying_key().as_bytes()),
        ),
    ]
    .into();
    let running = serve_selfhost(SelfHostConfig::from_env_lookup(|key| {
        env.get(key).cloned()
    })?)
    .await?;
    let url = format!("http://{}", running.addr());
    tokio::task::spawn_blocking(move || journey(&url)).await??;
    running.shutdown().await?;
    Ok(())
}
