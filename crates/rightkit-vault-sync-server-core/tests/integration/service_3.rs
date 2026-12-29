use crate::support::*;
use data_encoding::BASE64URL_NOPAD;
use data_encoding::HEXLOWER;
use rightkit_vault_sync::{DeviceKeys, PushItem, RosterEntry, ZERO_HASH};
use rightkit_vault_sync_server_core::auth::mint_test_jwt;
use rightkit_vault_sync_server_core::service::*;
use rightkit_vault_sync_server_core::*;
use sha2::Digest as _;
use sha2::Sha256;
use std::collections::BTreeSet;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn recovery_webauthn_decoy_and_es256_session_sign_count_flow(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
    use p256::pkcs8::EncodePublicKey as _;

    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let rec_v = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc = SyncService::new(store, cfg);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // 1. Before any authenticator is registered, webauthn/challenge returns a deterministic decoy ID.
    let decoy1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/challenge".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.50".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(decoy1.status, 200);
    let decoy_ids = serde_json::from_slice::<serde_json::Value>(&decoy1.body)?
        .get("credentialIds")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .ok_or("missing credentialIds")?;
    assert_eq!(decoy_ids.len(), 1);

    // 2. Register a real P-256 ES256 WebAuthn authenticator.
    let sk = SigningKey::from_slice(&[0x5au8; 32])?;
    let spki = sk.verifying_key().to_public_key_der()?;
    let spki_b64 = BASE64URL_NOPAD.encode(spki.as_bytes());
    let cred_id = "cred-es256-real-1";
    let rp_id = "vault.example.com";
    let rp_origin = "https://vault.example.com";

    let reg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec_v.sign_public()),
            "meta": { "v": 1 },
            "generation": 1,
            "webauthn": [{
                "id": cred_id,
                "publicKey": spki_b64,
                "alg": -7,
                "rpId": rp_id,
                "origin": rp_origin,
            }],
        }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(reg.status, 200);

    // 3. Challenge returns the real credential ID.
    let issue_wa = |ts: i64| -> core::result::Result<String, Box<dyn std::error::Error>> {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.51".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
            now_ms: ts,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 200);
        let j: serde_json::Value = serde_json::from_slice(&r.body)?;
        assert_eq!(j.get("credentialIds"), Some(&serde_json::json!([cred_id])));
        Ok(j.get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?
            .to_owned())
    };

    let make_wa_assertion =
        |ch_hex: &str,
         sign_count: u32|
         -> core::result::Result<serde_json::Value, Box<dyn std::error::Error>> {
            let ch_bytes = HEXLOWER.decode(ch_hex.as_bytes())?;
            let cdj = serde_json::to_vec(&serde_json::json!({
                "type": "webauthn.get",
                "challenge": BASE64URL_NOPAD.encode(&ch_bytes),
                "origin": rp_origin,
            }))?;
            let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
            let mut auth_data = Vec::with_capacity(37);
            auth_data.extend_from_slice(&rp_hash);
            auth_data.push(0x05);
            auth_data.extend_from_slice(&sign_count.to_be_bytes());
            let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
            let mut msg = Vec::with_capacity(auth_data.len() + 32);
            msg.extend_from_slice(&auth_data);
            msg.extend_from_slice(&cdj_hash);
            let sig: P256Sig = sk.sign(&msg);
            let raw_bytes: [u8; 64] = sig
                .to_bytes()
                .as_slice()
                .try_into()
                .map_err(|_| "bad p256 sig len")?;
            let der_sig = rightkit_vault_sync_server_core::webauthn::encode_der_p256(&raw_bytes);
            Ok(serde_json::json!({
                "id": cred_id,
                "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
                "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
                "signature": BASE64URL_NOPAD.encode(&der_sig),
            }))
        };

    // 4. Valid assertion with signCount = 10 -> 200 { token, scope: "recovery" } and persists signCount = 10.
    let ch1 = issue_wa(NOW_MS + 1_000)?;
    let s1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.51".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": ch1,
            "assertion": make_wa_assertion(&ch1, 10)?,
        }))?,
        now_ms: NOW_MS + 1_500,
        ..HttpRequest::default()
    }));
    assert_eq!(s1.status, 200);

    // 5. Next assertion with non-advancing signCount = 10 -> refused 401 recovery_failed!
    let ch2 = issue_wa(NOW_MS + 2_000)?;
    let s2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.51".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": ch2,
            "assertion": make_wa_assertion(&ch2, 10)?,
        }))?,
        now_ms: NOW_MS + 2_500,
        ..HttpRequest::default()
    }));
    assert_eq!(s2.status, 401);

    // 6. Advancing signCount = 11 -> 200!
    let ch3 = issue_wa(NOW_MS + 3_000)?;
    let s3 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.51".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": ch3,
            "assertion": make_wa_assertion(&ch3, 11)?,
        }))?,
        now_ms: NOW_MS + 3_500,
        ..HttpRequest::default()
    }));
    assert_eq!(s3.status, 200);
    Ok(())
}

#[test]
fn recovery_webauthn_challenge_fails_closed_503_when_jwt_secret_empty(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new("", apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc = SyncService::new(MemorySyncStore::new(), cfg);

    let resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/challenge".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.60".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(resp.status, 503);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&resp.body)?.pointer("/error/code"),
        Some(&serde_json::json!("auth_not_configured"))
    );
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn recovery_webauthn_survives_stranger_failure_flood_and_runs_dummy_verify(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
    use p256::pkcs8::EncodePublicKey as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let rec_v = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

    let calls = Arc::new(AtomicUsize::new(0));
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc = SyncService::with_verifier(
        store,
        cfg,
        CountingVerifier {
            calls: Arc::clone(&calls),
        },
    );
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    let sk = SigningKey::from_slice(&[0x7cu8; 32])?;
    let spki = sk.verifying_key().to_public_key_der()?;
    let cred_id = "cred-dos-test-1";
    let rp_id = "vault.example.com";
    let rp_origin = "https://vault.example.com";
    let reg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec_v.sign_public()),
            "meta": { "v": 1 },
            "generation": 1,
            "webauthn": [{
                "id": cred_id,
                "publicKey": BASE64URL_NOPAD.encode(spki.as_bytes()),
                "alg": -7,
                "rpId": rp_id,
                "origin": rp_origin,
            }],
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reg.status, 200);

    // Stranger floods 25 failed WebAuthn sessions across distinct IPs; each missing challenge
    // executes dummy verify_strict and increments per-account failure count.
    let calls_before = calls.load(Ordering::SeqCst);
    let fake_assertion = serde_json::json!({
        "id": "unknown-cred",
        "clientDataJSON": "e30",
        "authenticatorData": "AAAA",
        "signature": "AAAA",
    });
    for i in 1..=25u32 {
        let f = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some(format!("198.51.102.{i}")),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "challenge": HEXLOWER.encode(&[0x44u8; 32]),
                "assertion": fake_assertion,
            }))?,
            now_ms: NOW_MS + i64::from(i) * 10,
            ..HttpRequest::default()
        }));
        assert_eq!(f.status, 401);
    }
    assert_eq!(calls.load(Ordering::SeqCst), calls_before + 25);
    assert_eq!(svc.store().recovery_failure_count(&scope)?, 25);

    // Unknown credential on a real consumed challenge ALSO runs dummy verify_strict.
    let ch_unk = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/challenge".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.61".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
        now_ms: NOW_MS + 500,
        ..HttpRequest::default()
    }));
    assert_eq!(ch_unk.status, 200);
    let ch_unk_hex = serde_json::from_slice::<serde_json::Value>(&ch_unk.body)?
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?
        .to_owned();
    let unk_resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.61".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": ch_unk_hex,
            "assertion": fake_assertion,
        }))?,
        now_ms: NOW_MS + 600,
        ..HttpRequest::default()
    }));
    assert_eq!(unk_resp.status, 401);
    assert_eq!(calls.load(Ordering::SeqCst), calls_before + 26);

    // Immediately after 26 failures, the owner's valid passkey STILL opens a recovery session (200)!
    let ch_ok = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/challenge".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.62".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
        now_ms: NOW_MS + 700,
        ..HttpRequest::default()
    }));
    assert_eq!(ch_ok.status, 200);
    let ch_ok_hex = serde_json::from_slice::<serde_json::Value>(&ch_ok.body)?
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?
        .to_owned();
    let ch_bytes = HEXLOWER.decode(ch_ok_hex.as_bytes())?;
    let cdj = serde_json::to_vec(&serde_json::json!({
        "type": "webauthn.get",
        "challenge": BASE64URL_NOPAD.encode(&ch_bytes),
        "origin": rp_origin,
    }))?;
    let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
    let mut auth_data = Vec::with_capacity(37);
    auth_data.extend_from_slice(&rp_hash);
    auth_data.push(0x05);
    auth_data.extend_from_slice(&1u32.to_be_bytes());
    let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
    let mut msg = Vec::with_capacity(auth_data.len() + 32);
    msg.extend_from_slice(&auth_data);
    msg.extend_from_slice(&cdj_hash);
    let sig: P256Sig = sk.sign(&msg);
    let raw_bytes: [u8; 64] = sig
        .to_bytes()
        .as_slice()
        .try_into()
        .map_err(|_| "bad p256 sig len")?;
    let der_sig = rightkit_vault_sync_server_core::webauthn::encode_der_p256(&raw_bytes);

    let ok = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.62".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": ch_ok_hex,
            "assertion": {
                "id": cred_id,
                "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
                "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
                "signature": BASE64URL_NOPAD.encode(&der_sig),
            },
        }))?,
        now_ms: NOW_MS + 800,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);
    assert_eq!(svc.store().recovery_failure_count(&scope)?, 0);
    Ok(())
}

#[test]
fn checkpoint_counter_zero_and_store_stale_race_mapping(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let inner = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    inner.seed_roster_entry(&scope, root.clone())?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::new(
        StaleCheckpointStore(inner),
        ServiceConfig::new(SECRET, apps),
    );
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // 1. counter == 0 refused with 400 bad_checkpoint.
    let cp0 = make_signed_checkpoint(
        &d1,
        "alice",
        0,
        (0, ZERO_HASH),
        (1, root.hash()),
        [0x11u8; 32],
    );
    let r0 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp0 }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r0.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r0.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_checkpoint"))
    );

    // 2. Concurrent store race (`PutCheckpointResult::Stale`) maps to 409 checkpoint_stale.
    let cp1 = make_signed_checkpoint(
        &d1,
        "alice",
        1,
        (0, ZERO_HASH),
        (1, root.hash()),
        [0x11u8; 32],
    );
    let r1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth),
        body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp1 }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r1.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r1.body)?.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_stale"))
    );
    Ok(())
}

#[test]
fn pair_and_route_validation_errors_and_utf8_byte_limit(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    let slot = "0123456789abcdef0123456789abcdef";
    let secret_bytes = [0x31u8; 16];
    let secret_hex = HEXLOWER.encode(&secret_bytes);
    let secret_hash_hex = {
        let mut h = Sha256::new();
        h.update(secret_bytes);
        let d: [u8; 32] = h.finalize().into();
        HEXLOWER.encode(&d)
    };
    let open = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}"),
        authorization: Some(auth.clone()),
        client_ip: Some("198.51.100.70".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(open.status, 201);

    let error_code =
        |resp: &HttpResponse| -> core::result::Result<String, Box<dyn std::error::Error>> {
            Ok(serde_json::from_slice::<serde_json::Value>(&resp.body)?
                .pointer("/error/code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned())
        };

    // 1. bad_slot (non-hex and wrong length).
    for bad_path in ["/v2/pair/not-a-valid-slot", "/v2/pair/abcd/messages"] {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: bad_path.to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 400);
        assert_eq!(error_code(&r)?, "bad_slot");
    }

    // 2. bad_kind (unknown kind AND approver sending kind="request").
    let r_unk = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "bogus",
            "body": "x",
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_unk.status, 400);
    assert_eq!(error_code(&r_unk)?, "bad_kind");

    let r_req_approver = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "request",
            "body": "x",
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_req_approver.status, 400);
    assert_eq!(error_code(&r_req_approver)?, "bad_kind");

    // 3. bad_sender (approver sends from="new" AND new device sends from="approver").
    let r_sender1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "offer",
            "body": "x",
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_sender1.status, 400);
    assert_eq!(error_code(&r_sender1)?, "bad_sender");

    let r_sender2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.71".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "offer",
            "body": "x",
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_sender2.status, 400);
    assert_eq!(error_code(&r_sender2)?, "bad_sender");

    // 4. bad_cursor on pairing, log, and roster routes.
    for path in [
        format!("/v2/pair/{slot}/messages"),
        "/v2/sync/log".to_owned(),
        "/v2/sync/roster".to_owned(),
    ] {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path,
            query: Some("after=notanumber".to_owned()),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 400);
        assert_eq!(error_code(&r)?, "bad_cursor");
    }

    // 5. body_too_large on multi-byte UTF-8 pair body: 200,000 '€' chars = 200,000 UTF-16 units
    //    (<= 512 KiB) but 600,000 UTF-8 bytes (> PAIR_MAX_BODY_BYTES = 524,288) -> 413 body_too_large!
    let multibyte = "€".repeat(200_000);
    assert!(multibyte.encode_utf16().count() <= PAIR_MAX_BODY_BYTES);
    assert!(multibyte.len() > PAIR_MAX_BODY_BYTES);
    let r_utf8 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "offer",
            "body": multibyte,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_utf8.status, 413);
    assert_eq!(error_code(&r_utf8)?, "body_too_large");

    // 6. body_too_large on raw request bodies exceeding route caps.
    let r_cp_big = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth.clone()),
        body: vec![b' '; CHECKPOINT_POST_MAX_BODY_BYTES + 1],
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_cp_big.status, 413);
    assert_eq!(error_code(&r_cp_big)?, "body_too_large");

    let r_open_big = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/pair/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        authorization: Some(auth),
        client_ip: Some("198.51.100.72".to_owned()),
        body: vec![b' '; PAIR_OPEN_MAX_BODY_BYTES + 1],
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_open_big.status, 413);
    assert_eq!(error_code(&r_open_big)?, "body_too_large");
    Ok(())
}

#[test]
fn pair_rate_limits_enforce_ip_open_and_request_caps(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let mut auths = Vec::new();
    for idx in 0..30u32 {
        let acct = format!("user{idx}");
        let scope = Scope::for_authenticated_principal("ward", &acct)?;
        let d = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap(&acct, &d))?;
        let token = bearer(&acct, "ward", Some(d.id()))?;
        auths.push((acct, token));
    }
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    let secret_bytes = [0x55u8; 16];
    let secret_hex = HEXLOWER.encode(&secret_bytes);
    let secret_hash_hex = {
        let mut h = Sha256::new();
        h.update(secret_bytes);
        let d: [u8; 32] = h.finalize().into();
        HEXLOWER.encode(&d)
    };
    let open_body = serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?;

    // 1. PAIR_OPEN_PER_IP (20/min) across distinct accounts from one IP -> 21st returns 429.
    for i in 0..PAIR_OPEN_PER_IP {
        let idx = usize::try_from(i)?;
        let (_, auth) = auths.get(idx).ok_or("missing auth")?;
        let slot = format!("{:032x}", 0x1000 + i);
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(auth.clone()),
            client_ip: Some("198.51.100.80".to_owned()),
            body: open_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 201);
    }
    let (_, auth20) = auths.get(20).ok_or("missing auth 20")?;
    let open_ip_429 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{:032x}", 0x1999u32),
        authorization: Some(auth20.clone()),
        client_ip: Some("198.51.100.80".to_owned()),
        body: open_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(open_ip_429.status, 429);

    // 2. PAIR_OPEN_PER_ACCOUNT (10/min) across distinct IPs for one account -> 11th returns 429.
    let (_, acct_auth) = auths.get(21).ok_or("missing auth 21")?;
    for i in 0..PAIR_OPEN_PER_ACCOUNT {
        let slot = format!("{:032x}", 0x2000 + i);
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(acct_auth.clone()),
            client_ip: Some(format!("198.51.110.{i}")),
            body: open_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 201);
    }
    let open_acct_429 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{:032x}", 0x2999u32),
        authorization: Some(acct_auth.clone()),
        client_ip: Some("198.51.110.99".to_owned()),
        body: open_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(open_acct_429.status, 429);

    // 3. PAIR_IP_PER_MIN (120/min) for unauthenticated `Pair` calls from one IP -> 121st returns 429.
    let poll_slot = format!("{:032x}", 0x2000u32);
    for _ in 0..PAIR_IP_PER_MIN {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{poll_slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.81".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 200);
    }
    let pair_ip_429 = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{poll_slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.81".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(pair_ip_429.status, 429);

    // 4. PAIR_REQUEST_PER_IP (10/min) across distinct accounts/slots from one IP -> 11th returns 429.
    let req_body = serde_json::to_vec(&serde_json::json!({
        "from": "new",
        "kind": "request",
        "body": "hello",
    }))?;
    for i in 0..PAIR_REQUEST_PER_IP {
        let slot = format!("{:032x}", 0x1000 + i);
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.82".to_owned()),
            body: req_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 201);
    }
    let req_ip_429 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{:032x}/messages", 0x1000 + PAIR_REQUEST_PER_IP),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.82".to_owned()),
        body: req_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(req_ip_429.status, 429);

    // 5. PAIR_REQUEST_PER_ACCOUNT (10/min) across distinct IPs for one account's slots -> 11th returns 429.
    //    Open 11th slot for user21 in a fresh minute window, then send 11 requests from distinct IPs in that window.
    let t2 = NOW_MS + RATE_WINDOW_MS * 2;
    let (_, acct22_auth) = auths.get(22).ok_or("missing auth 22")?;
    // Open 10 slots in window t2 + 1 slot in window t2 + RATE_WINDOW_MS so all 11 slots are live!
    for i in 0..PAIR_OPEN_PER_ACCOUNT {
        let slot = format!("{:032x}", 0x3000 + i);
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(acct22_auth.clone()),
            client_ip: Some(format!("198.51.120.{i}")),
            body: open_body.clone(),
            now_ms: t2,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 201);
    }
    let t3 = t2 + RATE_WINDOW_MS;
    let slot11 = format!("{:032x}", 0x3000 + PAIR_OPEN_PER_ACCOUNT);
    let r11 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot11}"),
        authorization: Some(acct22_auth.clone()),
        client_ip: Some("198.51.120.99".to_owned()),
        body: open_body,
        now_ms: t3,
        ..HttpRequest::default()
    }));
    assert_eq!(r11.status, 201);

    for i in 0..PAIR_REQUEST_PER_ACCOUNT {
        let slot = format!("{:032x}", 0x3000 + i);
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some(format!("198.51.121.{i}")),
            body: req_body.clone(),
            now_ms: t3 + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 201);
    }
    let req_acct_429 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot11}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.121.99".to_owned()),
        body: req_body,
        now_ms: t3 + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(req_acct_429.status, 429);
    assert!(req_acct_429
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
    Ok(())
}

#[test]
fn sealed_files_upload_download_list_idempotent_quota_conflict_bad_file_delete_and_unavailable(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    let d1 = DeviceKeys::generate()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let auth = bearer("alice", "ward", Some(d1.id()))?;
    let id1 = "00000000000000000000000000000001";
    let id2 = "00000000000000000000000000000002";
    let body1 = b"sealed-ciphertext-alpha".to_vec();
    let sha1_hex = HEXLOWER.encode(Sha256::digest(&body1).as_slice());

    // 1. Without a blob store (`NoopBlobStore`), every /v2/files route returns 503 blob_store_unavailable.
    let noop_store = MemorySyncStore::new();
    noop_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let noop_svc = test_service(noop_store, DEFAULT_STORAGE_CAP_BYTES);
    for (method, path, body, cl, sha) in [
        ("GET", "/v2/files", Vec::new(), None, None),
        (
            "GET",
            "/v2/files/00000000000000000000000000000001",
            Vec::new(),
            None,
            None,
        ),
        (
            "POST",
            "/v2/files/00000000000000000000000000000001",
            body1.clone(),
            Some(body1.len().to_string()),
            Some(sha1_hex.clone()),
        ),
        (
            "POST",
            "/v2/files/delete",
            serde_json::to_vec(&serde_json::json!({ "ids": [id1] }))?,
            None,
            None,
        ),
    ] {
        let r = block_on(noop_svc.handle_request(HttpRequest {
            method: method.to_owned(),
            path: path.to_owned(),
            authorization: Some(auth.clone()),
            content_length: cl,
            x_rightkit_sha256: sha,
            body,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 503);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r.body)?.pointer("/error/code"),
            Some(&serde_json::json!("blob_store_unavailable"))
        );
    }

    // 2. With MemoryBlobStore and file_cap_bytes = body1.len() (exact tight quota):
    let store = MemorySyncStore::new();
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.file_cap_bytes = u64::try_from(body1.len())?;
    let svc =
        SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());

    // Missing headers -> 400 bad_request.
    let bad_hdr = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        body: body1.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_hdr.status, 400);

    // Declared size > MAX_FILE_BYTES -> 413 body_too_large before reading body.
    let too_big = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        content_length: Some((MAX_FILE_BYTES + 1).to_string()),
        x_rightkit_sha256: Some(sha1_hex.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(too_big.status, 413);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&too_big.body)?.pointer("/error/code"),
        Some(&serde_json::json!("body_too_large"))
    );

    // SHA-256 mismatch -> 400 bad_file (not stored).
    let bad_sha = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        content_length: Some(body1.len().to_string()),
        x_rightkit_sha256: Some(HEXLOWER.encode(&[0xaa; 32])),
        body: body1.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_sha.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bad_sha.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_file"))
    );

    // Truncated body (len != content-length) -> 400 bad_file (not stored).
    let trunc = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        content_length: Some(body1.len().to_string()),
        x_rightkit_sha256: Some(sha1_hex.clone()),
        body: b"short".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(trunc.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&trunc.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_file"))
    );

    // Valid upload -> 200 { stored: true }.
    let put1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        content_length: Some(body1.len().to_string()),
        x_rightkit_sha256: Some(sha1_hex.clone()),
        body: body1.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(put1.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&put1.body)?,
        serde_json::json!({ "stored": true })
    );

    // Idempotent retry of same id + sha256 EVEN AT QUOTA -> 200 { stored: true }.
    let put1_retry = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        content_length: Some(body1.len().to_string()),
        x_rightkit_sha256: Some(sha1_hex),
        body: body1.clone(),
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(put1_retry.status, 200);

    // Same id with different sha256 -> 409 file_exists.
    let conflict = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        content_length: Some(3.to_string()),
        x_rightkit_sha256: Some(HEXLOWER.encode(Sha256::digest(b"xyz").as_slice())),
        body: b"xyz".to_vec(),
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(conflict.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&conflict.body)?.pointer("/error/code"),
        Some(&serde_json::json!("file_exists"))
    );

    // New id past byte quota -> 413 quota_exceeded.
    let over_quota = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id2}"),
        authorization: Some(auth.clone()),
        content_length: Some(1.to_string()),
        x_rightkit_sha256: Some(HEXLOWER.encode(Sha256::digest(b"a").as_slice())),
        body: b"a".to_vec(),
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(over_quota.status, 413);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&over_quota.body)?.pointer("/error/code"),
        Some(&serde_json::json!("quota_exceeded"))
    );

    // Download -> 200 raw bytes + exact security headers.
    let got = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(got.status, 200);
    assert_eq!(got.body, body1);
    assert!(got
        .headers
        .iter()
        .any(|(k, v)| k == "content-type" && v == "application/octet-stream"));
    assert!(got
        .headers
        .iter()
        .any(|(k, v)| k == "x-content-type-options" && v == "nosniff"));
    assert!(got
        .headers
        .iter()
        .any(|(k, v)| k == "cache-control" && v == "no-store"));

    // List -> 200 { files: [{ id, size, uploaded }] }.
    let listed = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/files".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(listed.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&listed.body)?,
        serde_json::json!({
            "files": [{
                "id": id1,
                "size": body1.len(),
                "uploaded": NOW_MS,
            }]
        })
    );

    // Delete -> 200 { deleted: 1 } and subsequent GET -> 404 file_missing.
    let del = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/files/delete".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "ids": [id1] }))?,
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(del.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&del.body)?,
        serde_json::json!({ "deleted": 1 })
    );
    let gone = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{id1}"),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 400,
        ..HttpRequest::default()
    }));
    assert_eq!(gone.status, 404);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&gone.body)?.pointer("/error/code"),
        Some(&serde_json::json!("file_missing"))
    );

    // 3. MAX_FILES (1000) cap enforcement.
    let store_many = MemorySyncStore::new();
    store_many.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let blobs_many = MemoryBlobStore::new();
    let tiny_sha: [u8; 32] = Sha256::digest(b"x").into();
    for i in 0..MAX_FILES {
        let key = format!("ward/alice/v2-files/{i:032x}");
        let _ = block_on(blobs_many.put_if_absent(&key, b"x".to_vec(), 1, &tiny_sha, NOW_MS))?;
    }
    let mut apps2 = BTreeSet::new();
    apps2.insert("ward".to_owned());
    let svc_many = SyncService::with_verifier_and_blobs(
        store_many,
        {
            let mut cfg = ServiceConfig::new(SECRET, apps2);
            cfg.file_cap_count = u64::try_from(MAX_FILES)?;
            cfg
        },
        DalekVerifier,
        blobs_many,
    );
    let over_count = block_on(svc_many.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/files/ffffffffffffffffffffffffffffffff".to_owned(),
        authorization: Some(auth),
        content_length: Some(1.to_string()),
        x_rightkit_sha256: Some(HEXLOWER.encode(&tiny_sha)),
        body: b"x".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(over_count.status, 413);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&over_count.body)?.pointer("/error/code"),
        Some(&serde_json::json!("quota_exceeded"))
    );
    Ok(())
}

#[test]
fn strict_single_origin_cors_allowlisting_preflight_and_fail_closed_parsing(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    // 1. Bare origin parser rules.
    assert_eq!(
        parse_allowed_origin("https://vault.example.com").as_deref(),
        Some("https://vault.example.com")
    );
    assert_eq!(
        parse_allowed_origin("https://vault.example.com:8443").as_deref(),
        Some("https://vault.example.com:8443")
    );
    assert_eq!(
        parse_allowed_origin("http://localhost:5173").as_deref(),
        Some("http://localhost:5173")
    );
    assert_eq!(
        parse_allowed_origin("http://127.0.0.1:3000").as_deref(),
        Some("http://127.0.0.1:3000")
    );
    assert_eq!(
        parse_allowed_origin("http://[::1]:8080").as_deref(),
        Some("http://[::1]:8080")
    );
    for bad in [
        "",
        "*",
        "null",
        "http://vault.example.com",
        "https://vault.example.com/",
        "https://vault.example.com/path",
        "https://vault.example.com?q=1",
        "https://vault.example.com#frag",
        "https://user:pass@vault.example.com",
        "https://vault.example.com:443",
        "http://localhost:80",
        "https://VAULT.example.com",
    ] {
        assert_eq!(parse_allowed_origin(bad), None, "must reject {bad}");
    }

    // Single-owner fails closed on >1 origin or any invalid entry.
    assert!(parse_web_origins(
        Some("https://vault1.example.com,https://vault2.example.com"),
        true
    )
    .is_empty());
    assert!(parse_web_origins(Some("*"), true).is_empty());
    assert!(parse_web_origins(Some("http://vault.example.com"), true).is_empty());
    assert_eq!(
        parse_web_origins(Some("https://vault.example.com"), true).len(),
        1
    );

    // 2. End-to-end CORS headers across 2xx, 4xx, OPTIONS preflight, mismatch, same-origin, and /v1/.
    let cfg = ServiceConfig::from_env_lookup(|k| match k {
        "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
        "ALLOWED_APPS" => Some("ward".to_owned()),
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        "WEB_ORIGINS" => Some("https://vault.example.com".to_owned()),
        _ => None,
    })?;
    let svc = SyncService::new(MemorySyncStore::new(), cfg);
    let header = |resp: &HttpResponse, name: &str| -> Option<String> {
        resp.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };

    // Matching origin on GET /v2/sync/health -> ACAO + Vary, no ACAC.
    let ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        origin: "https://api.example.com".to_owned(),
        origin_header: Some("https://vault.example.com".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);
    assert_eq!(
        header(&ok, "access-control-allow-origin").as_deref(),
        Some("https://vault.example.com")
    );
    assert_eq!(header(&ok, "vary").as_deref(), Some("Origin"));
    assert_eq!(header(&ok, "access-control-allow-credentials"), None);

    // Matching origin on 401 error response STILL gets ACAO + Vary.
    let err = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        origin: "https://api.example.com".to_owned(),
        origin_header: Some("https://vault.example.com".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(err.status, 401);
    assert_eq!(
        header(&err, "access-control-allow-origin").as_deref(),
        Some("https://vault.example.com")
    );
    assert_eq!(header(&err, "vary").as_deref(), Some("Origin"));

    // OPTIONS preflight from allowlisted origin -> 204 BEFORE auth.
    let pre = block_on(svc.handle_request(HttpRequest {
        method: "OPTIONS".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        origin: "https://api.example.com".to_owned(),
        origin_header: Some("https://vault.example.com".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(pre.status, 204);
    assert!(pre.body.is_empty());
    assert_eq!(
        header(&pre, "access-control-allow-origin").as_deref(),
        Some("https://vault.example.com")
    );
    assert_eq!(
        header(&pre, "access-control-allow-methods").as_deref(),
        Some("GET, POST, DELETE")
    );
    assert_eq!(
        header(&pre, "access-control-allow-headers").as_deref(),
        Some("authorization, content-type, x-rightkit-sha256")
    );
    assert_eq!(
        header(&pre, "access-control-max-age").as_deref(),
        Some("600")
    );

    // Non-matching origin -> NO ACAO, STILL Vary: Origin; OPTIONS does NOT return 204.
    let evil = block_on(svc.handle_request(HttpRequest {
        method: "OPTIONS".to_owned(),
        path: "/v2/sync/health".to_owned(),
        origin: "https://api.example.com".to_owned(),
        origin_header: Some("https://evil.example.com".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(evil.status, 405);
    assert_eq!(header(&evil, "access-control-allow-origin"), None);
    assert_eq!(header(&evil, "vary").as_deref(), Some("Origin"));

    // Same origin as API -> NO ACAO, STILL Vary: Origin.
    let same = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        origin: "https://vault.example.com".to_owned(),
        origin_header: Some("https://vault.example.com".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(same.status, 200);
    assert_eq!(header(&same, "access-control-allow-origin"), None);
    assert_eq!(header(&same, "vary").as_deref(), Some("Origin"));

    // Non-/v2/ path gets NO CORS headers and NO Vary.
    let v1 = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        origin: "https://api.example.com".to_owned(),
        origin_header: Some("https://vault.example.com".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(v1.status, 401);
    assert_eq!(header(&v1, "access-control-allow-origin"), None);
    assert_eq!(header(&v1, "vary"), None);
    Ok(())
}

#[test]
fn account_erase_removes_all_state_and_blobs_revokes_tokens_and_keeps_owner_claim_locked(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::auth::mint_test_jwt;
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    const CLAIM_SECRET: &str = "slice3-erase-claim-secret-0123456789abcdef";
    let store = MemorySyncStore::new();
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    cfg.recovery_app = Some("ward".to_owned());
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    let svc =
        SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());

    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d3 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);

    // 1. Claim single-owner deployment.
    let claim = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        client_ip: Some("198.51.100.90".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(claim.status, 201);
    let d1_tok = serde_json::from_slice::<serde_json::Value>(&claim.body)?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing token")?
        .to_owned();
    let d1_auth = format!("Bearer {d1_tok}");

    // Enrol & revoke d2, push 1 op, open 1 pair slot, upload 1 sealed file.
    let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    svc.store().seed_roster_entry(&scope, enr_d2)?;
    svc.store().seed_roster_entry(&scope, rev_d2)?;
    let op1 = make_op(&d1, "alice", 1, "i1", b"ct-erase")?;
    let push = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: op1,
        }],
        NOW_MS + 100,
    ))?;
    assert_eq!(push.head_seq, 1);

    let file_body = b"sealed-blob-before-erase".to_vec();
    let file_sha = HEXLOWER.encode(Sha256::digest(&file_body).as_slice());
    let up = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/files/00000000000000000000000000000001".to_owned(),
        authorization: Some(d1_auth.clone()),
        content_length: Some(file_body.len().to_string()),
        x_rightkit_sha256: Some(file_sha),
        body: file_body,
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(up.status, 200);

    let pair_open = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/pair/0123456789abcdef0123456789abcdef".to_owned(),
        authorization: Some(d1_auth.clone()),
        client_ip: Some("198.51.100.90".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "secretHash": HEXLOWER.encode(&[0x11u8; 32]),
        }))?,
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(pair_open.status, 201);

    // 2. Missing confirm header -> 400 confirmation_required.
    let no_confirm = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(d1_auth.clone()),
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(no_confirm.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&no_confirm.body)?.pointer("/error/code"),
        Some(&serde_json::json!("confirmation_required"))
    );

    // 3. Revoked device token cannot erase -> 401 device_revoked.
    let d2_auth = bearer("alice", "ward", Some(d2.id()))?;
    let rev_erase = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(d2_auth),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(rev_erase.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&rev_erase.body)?.pointer("/error/code"),
        Some(&serde_json::json!("device_revoked"))
    );

    // 4. `act: "erase"` token is refused on non-erase routes with 403 erase_only.
    let erase_jwt = mint_test_jwt(
        SECRET,
        &serde_json::json!({
            "sub": "alice",
            "app": "ward",
            "aud": "rightkit-sync",
            "scp": "sync",
            "act": "erase",
            "iat": NOW_MS / 1000,
            "exp": NOW_MS / 1000 + 600,
        }),
    )?;
    let erase_auth = format!("Bearer {erase_jwt}");
    let non_erase = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(erase_auth.clone()),
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(non_erase.status, 403);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&non_erase.body)?.pointer("/error/code"),
        Some(&serde_json::json!("erase_only"))
    );

    // 5. Erase succeeds with active device token -> 200 { erased: { records: 0, zones: 0, blobs: 1, log_ops: 1 } }.
    let erased = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(d1_auth.clone()),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(erased.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&erased.body)?,
        serde_json::json!({
            "erased": {
                "records": 0,
                "zones": 0,
                "blobs": 1,
                "log_ops": 1,
            }
        })
    );
    assert_eq!(svc.store().pending_pair_slot_count()?, 0);

    // 6. Old sync token is revoked (`401 token_revoked`).
    let after_log = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(d1_auth.clone()),
        now_ms: NOW_MS + 2_000,
        ..HttpRequest::default()
    }));
    assert_eq!(after_log.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&after_log.body)?.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );

    // 7. Idempotent retry works with BOTH the original device token and an `act: "erase"` token.
    let retry1 = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(d1_auth),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 2_000,
        ..HttpRequest::default()
    }));
    assert_eq!(retry1.status, 200);

    let retry2 = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(erase_auth),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 2_100,
        ..HttpRequest::default()
    }));
    assert_eq!(retry2.status, 200);

    // 8. CRITICAL POLICY: `POST /v2/owner/claim` stays LOCKED after erase -> 409 deployment_already_claimed!
    let new_root = RosterEntry::bootstrap("mallory", &d3);
    let hijack = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        client_ip: Some("198.51.100.91".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": new_root }))?,
        now_ms: NOW_MS + 3_000,
        ..HttpRequest::default()
    }));
    assert_eq!(hijack.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&hijack.body)?.pointer("/error/code"),
        Some(&serde_json::json!("deployment_already_claimed"))
    );
    Ok(())
}

#[test]
fn scheduled_housekeeping_prunes_expired_rows_and_preserves_live_rows(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    let now = NOW_MS + 10 * 24 * 3_600_000;
    let old_hour = now - 2 * 3_600_000;
    let fresh_hour = now - 60_000;
    let old_erase = now - ERASE_MARKER_TTL_MS - 1_000;

    // Seed expired & live rows across all housekeeping tables.
    let _ = block_on(
        svc.store()
            .load_admission_snapshot(&scope, None, false, old_hour, 1),
    )?;
    let _ = block_on(
        svc.store()
            .load_admission_snapshot(&scope, None, false, fresh_hour, 1),
    )?;
    let caller = CallerGuard {
        erase_cutoff_ms: old_hour,
        device: Some(d1.id()),
    };
    let _ = block_on(svc.store().open_pair_slot(
        &scope,
        caller,
        "00000000000000000000000000000001",
        &[1u8; 32],
        old_hour,
        now - 1_000,
    ))?;
    let _ = block_on(svc.store().open_pair_slot(
        &scope,
        caller,
        "00000000000000000000000000000002",
        &[2u8; 32],
        fresh_hour,
        now + 60_000,
    ))?;
    let erase_gen = block_on(svc.store().mark_account_erased(&scope, old_erase))?;
    block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;
    block_on(svc.store().store_device_challenge(
        &scope,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        d1.id(),
        old_hour,
        now - 1_000,
    ))?;
    block_on(svc.store().store_device_challenge(
        &scope,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        d1.id(),
        fresh_hour,
        now + 60_000,
    ))?;
    let _ = block_on(svc.store().bump_throttle("ip_device", "k1", old_hour))?;
    let _ = block_on(svc.store().bump_throttle("ip_device", "k2", fresh_hour))?;
    let _ = block_on(
        svc.store()
            .record_recovery_failure(&scope, now - 2 * 86_400_000),
    )?;

    let report = block_on(svc.prune_housekeeping(now))?;
    assert_eq!(report.rate_windows, 1);
    assert_eq!(report.erase_markers, 1);
    assert_eq!(report.pair_slots, 1);
    assert_eq!(report.recovery_tokens, 1);
    assert_eq!(report.throttle_rows, 2);

    // Live rows survive.
    assert_eq!(svc.store().pending_pair_slot_count()?, 1);
    assert_eq!(svc.store().pending_device_challenge_count()?, 1);
    assert_eq!(block_on(svc.store().load_erased_at(&scope))?, None);
    Ok(())
}
