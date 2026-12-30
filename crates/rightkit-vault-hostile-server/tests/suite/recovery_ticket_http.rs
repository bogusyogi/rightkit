//! Contracts 1.2 & 1.3 real-HTTP attack suite (ISS-17, P2.4):
//! Proves against a live `rightkit-vault-sync-server` over real HTTP that:
//! 1. Forged, wrong-domain (`ACCESS_TICKET_DOMAIN` / `LEVEL1_SESSION_DOMAIN`), wrong-origin, or
//!    expired recovery tickets are refused on every `/v2/auth/*` recovery route.
//! 2. Even a genuine `recovery_ticket` minted by a compromised Orthic account service without a
//!    held key yields ZERO vault header, ZERO roster, ZERO key wraps, and CANNOT rotate
//!    `worker_auth_pk` or access legacy `/v2/recovery/*` routes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer, SigningKey};
use rightkit_http::{AddressPolicy, Client, ClientConfig, Request, Response};
use rightkit_password_vault::{KdfParams, RecoveryMethod, Vault};
use rightkit_vault_sync::account_device::header_body;
use rightkit_vault_sync::worker_auth::{registration, Challenge, RecoveryChallenge, WorkerTarget};
use rightkit_vault_sync::{
    generate_recovery_code, recovery, sign_in_device_keys, Config, DeviceKeys, HttpSyncServer,
    RosterEntry, SyncClient,
};
use rightkit_vault_sync_server::{
    serve_selfhost, SelfHostConfig, Ticket, ACCESS_TICKET_DOMAIN, ACCOUNT_SERVICE_ORIGIN,
    LEVEL1_SESSION_DOMAIN, RECOVERY_SESSION_DOMAIN, RECOVERY_TICKET_DOMAIN,
};
use serde_json::{json, Value};

type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;
type Answer<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const ORIGIN: &str = "https://sync.hostile-test.example";
const ACCOUNT: &str = "acct-hostile-01";
const CLAIM: &str = "hostile-test-claim-secret-0123456789abcdef";
const PASSWORD: &str = "correct horse battery staple, synthetic";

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

fn mint_ticket(
    key: &SigningKey,
    domain: &str,
    origin: &str,
    id: u8,
    offset_s: i64,
) -> Answer<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let expires_at = if offset_s >= 0 {
        now.saturating_add(u64::try_from(offset_s).unwrap_or(0))
    } else {
        now.saturating_sub(u64::try_from(-offset_s).unwrap_or(0))
    };
    let ticket = Ticket {
        account_id: ACCOUNT.to_owned(),
        worker_origin: origin.to_owned(),
        ticket_id: [id; 16],
        expires_at,
    };
    let sig = key.sign(&ticket.signed_bytes(domain)).to_bytes();
    Ok(ticket.encode(domain, &sig))
}

fn get(url: &str, path: &str, bearer: &str) -> Answer<Response> {
    let req =
        Request::get(format!("{url}{path}")).header("authorization", format!("Bearer {bearer}"));
    Ok(http().send_any(&req)?)
}

fn post(url: &str, path: &str, bearer: Option<&str>, body: &Value) -> Answer<Response> {
    let mut req = Request::post(format!("{url}{path}"))
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some(token) = bearer {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    Ok(http().send_any(&req)?)
}

fn run_attacks(url: &str, real_key: &SigningKey) -> Outcome {
    let keys = |seed: u8| DeviceKeys::from_seeds(&[seed; 32], &[seed + 100; 32]);
    let vault =
        Vault::create_in_memory_for_account(ACCOUNT, PASSWORD, "Personal", KdfParams::minimum())?;

    // Owner claims vault, enrolls sign-in device, and publishes header + recovery wrap.
    let claim = json!({
        "app": "ward",
        "entry": RosterEntry::bootstrap(ACCOUNT, &keys(1)?),
        "worker_auth": registration(&vault)?,
    });
    let res = http().send_any(
        &Request::post(format!("{url}/v2/owner/claim"))
            .header("authorization", format!("Claim {CLAIM}"))
            .body(claim.to_string()),
    )?;
    assert_eq!(res.status, 201, "{}", res.text());
    let device_token = res
        .json::<Value>()?
        .pointer("/token")
        .and_then(Value::as_str)
        .ok_or("no claim token")?
        .to_owned();

    let server = HttpSyncServer::with_device_session(
        http(),
        url,
        ORIGIN,
        ACCOUNT,
        keys(1)?,
        Box::new(|| None),
    )?;
    let mut member = SyncClient::create(ACCOUNT, keys(1)?, Config::default())?;
    member.register_collection("c1", &[7; 32])?;
    member.sync(&server, 1)?;
    let root_key = vault.export_root_key()?;
    let sign_in = sign_in_device_keys(root_key.expose(), ACCOUNT)?;
    member.enroll_sign_in_device(&sign_in)?;
    member.sync(&server, 2)?;
    let code = generate_recovery_code()?;
    let wrap = vault.recovery_wrap(
        RecoveryMethod::Code,
        recovery::canonicalize(&code)?.as_bytes(),
    )?;
    let header_payload = header_body(
        &json!({"format": "rightkit-password-vault/3", "vaultId": ACCOUNT}),
        &[serde_json::to_value(&wrap)?],
        &json!({"version": 1}),
    );
    assert_eq!(
        post(url, "/v2/auth/header", Some(&device_token), &header_payload)?.status,
        200
    );

    // Attack 1: forged signing key, wrong domain (access / level1_session / recovery_session), wrong origin, expired.
    let attacker_key = SigningKey::from_bytes(&[99; 32]);
    let bad_tickets = [
        mint_ticket(&attacker_key, RECOVERY_TICKET_DOMAIN, ORIGIN, 1, 600)?,
        mint_ticket(real_key, ACCESS_TICKET_DOMAIN, ORIGIN, 2, 600)?,
        mint_ticket(real_key, LEVEL1_SESSION_DOMAIN, ORIGIN, 3, 600)?,
        mint_ticket(
            real_key,
            RECOVERY_SESSION_DOMAIN,
            ACCOUNT_SERVICE_ORIGIN,
            6,
            600,
        )?,
        mint_ticket(real_key, RECOVERY_SESSION_DOMAIN, ORIGIN, 7, 600)?,
        mint_ticket(
            real_key,
            RECOVERY_TICKET_DOMAIN,
            "https://other.example",
            4,
            600,
        )?,
        mint_ticket(real_key, RECOVERY_TICKET_DOMAIN, ORIGIN, 5, -120)?,
    ];
    let probe_pending = vault.prepare_password_reset("probe invalid ticket 123456")?;
    let (probe_kdf, probe_salt) = probe_pending.kdf();
    let probe_pk = HEXLOWER.encode(&probe_pending.public_key());
    for bad in &bad_tickets {
        assert_eq!(get(url, "/v2/auth/header", bad)?.status, 401);
        assert_eq!(
            post(
                url,
                "/v2/auth/recover",
                Some(bad),
                &json!({"nonce": "00".repeat(16), "signature": "00".repeat(64)}),
            )?
            .status,
            401
        );
        assert_eq!(
            post(
                url,
                "/v2/auth/rotate",
                None,
                &json!({
                    "recovery_ticket": bad,
                    "public_key": probe_pk,
                    "salt": probe_salt,
                    "kdf": probe_kdf,
                    "nonce": "00".repeat(16),
                    "signature": "00".repeat(64),
                }),
            )?
            .status,
            401
        );
    }

    // Attack 2: genuine recovery ticket (compromised Orthic) without any held key.
    let stolen_ticket = mint_ticket(real_key, RECOVERY_TICKET_DOMAIN, ORIGIN, 10, 600)?;
    let header_res = get(url, "/v2/auth/header", &stolen_ticket)?;
    assert_eq!(header_res.status, 200);
    let body = header_res.json::<Value>()?;
    assert!(
        body.get("header").is_none(),
        "must never return header on ticket alone"
    );
    assert!(
        body.get("roster").is_none(),
        "must never return roster on ticket alone"
    );
    assert!(
        body.get("wraps").is_none(),
        "must never return key wraps on ticket alone"
    );
    assert!(
        body.get("record").is_none(),
        "must never return record on ticket alone"
    );
    assert!(body.get("recovery_wraps").is_some());

    // Trying to read full state with an attacker's key fails and spends the nonce.
    let challenge = RecoveryChallenge::parse(body.to_string().as_bytes())?;
    let target = WorkerTarget {
        account_id: ACCOUNT,
        origin: ORIGIN,
    };
    let attacker_device = keys(77)?;
    assert_eq!(
        post(
            url,
            "/v2/auth/recover",
            Some(&stolen_ticket),
            &challenge.recover_body(&attacker_device, target),
        )?
        .status,
        401
    );

    // Trying to rotate worker_auth_pk with ticket alone (unsigned) or attacker signature fails.
    let attacker_pending = vault.prepare_password_reset("attacker chosen password 99")?;
    let (kdf, salt) = attacker_pending.kdf();
    let unsigned = json!({
        "recovery_ticket": stolen_ticket,
        "public_key": HEXLOWER.encode(&attacker_pending.public_key()),
        "salt": salt,
        "kdf": kdf,
    });
    assert_eq!(post(url, "/v2/auth/rotate", None, &unsigned)?.status, 401);

    let fresh_header = get(url, "/v2/auth/header", &stolen_ticket)?;
    assert_eq!(fresh_header.status, 200);
    let fresh_challenge = RecoveryChallenge::parse(fresh_header.text().as_bytes())?;
    let forged_rotate =
        fresh_challenge.rotate_body(&stolen_ticket, &attacker_device, &attacker_pending, target)?;
    assert_eq!(
        post(url, "/v2/auth/rotate", None, &forged_rotate)?.status,
        401
    );

    // Legacy /v2/recovery/* endpoints are disabled on Ward.
    for legacy in [
        "/v2/recovery/challenge",
        "/v2/recovery/session",
        "/v2/recovery/enroll",
        "/v2/recovery/webauthn/session",
    ] {
        assert_eq!(
            post(url, legacy, None, &json!({"account": ACCOUNT}))?.status,
            404,
            "{legacy}"
        );
    }

    // Owner's original master password still proves cleanly: nothing was rotated.
    let access = mint_ticket(real_key, ACCESS_TICKET_DOMAIN, ORIGIN, 20, 600)?;
    let ch_res = post(url, "/v2/auth/challenge", Some(&access), &json!({}))?;
    assert_eq!(ch_res.status, 200);
    let ch = Challenge::parse(ch_res.text().as_bytes())?;
    let owner_keys = ch.derive_keys(PASSWORD, ACCOUNT)?;
    let prove_res = post(
        url,
        "/v2/auth/prove",
        None,
        &ch.prove_body(&owner_keys, target),
    )?;
    assert_eq!(prove_res.status, 200);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forged_or_keyless_recovery_ticket_gets_no_vault_and_rotates_nothing() -> Outcome {
    let dir =
        TempDir(std::env::temp_dir().join(format!("rk-hostile-recovery-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0)?;
    let ticket_key = SigningKey::from_bytes(&[55; 32]);
    let env: BTreeMap<&str, String> = [
        ("SELFHOST_DATA_DIR", dir.0.to_string_lossy().into_owned()),
        ("SELFHOST_HOST", "127.0.0.1".into()),
        ("SELFHOST_PORT", "0".into()),
        ("SELFHOST_PUBLIC_ORIGIN", ORIGIN.into()),
        (
            "SYNC_JWT_SECRET",
            "hostile-recovery-jwt-secret-0123456789abcdef".into(),
        ),
        ("ALLOWED_APPS", "ward".into()),
        ("RECOVERY_APP", "ward".into()),
        ("DEPLOYMENT_MODE", "single-owner".into()),
        ("ENROLMENT_CLAIM_SECRET", CLAIM.into()),
        (
            "ACCESS_TICKET_PUBLIC_KEY",
            HEXLOWER.encode(ticket_key.verifying_key().as_bytes()),
        ),
    ]
    .into();
    let running = serve_selfhost(SelfHostConfig::from_env_lookup(|key| {
        env.get(key).cloned()
    })?)
    .await?;
    let url = format!("http://{}", running.addr());
    tokio::task::spawn_blocking(move || run_attacks(&url, &ticket_key)).await??;
    running.shutdown().await?;
    Ok(())
}
