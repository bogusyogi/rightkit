use crate::support::*;
use data_encoding::HEXLOWER;
use rightkit_vault_sync::{
    chain_link, sign_session, Action, DeviceId, DeviceKeys, PairingProof, PushItem, RosterEntry,
    SessionChallenge, SignedCheckpoint, ZERO_HASH,
};
use rightkit_vault_sync_server_core::service::*;
use rightkit_vault_sync_server_core::*;
use sha2::Digest as _;
use sha2::Sha256;
use std::collections::BTreeSet;

#[test]
fn device_challenge_and_session_signin_replay_expiry_origin_sig_and_revocation(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d_unknown = DeviceKeys::generate()?;

    let svc = single_owner_service(store);
    let origin = "https://sync.example.com";

    // Claim deployment with d1 and enrol d2, then revoke d2.
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        origin: origin.to_owned(),
        client_ip: Some("198.51.100.1".to_owned()),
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

    let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
    for entry in [enr_d2, rev_d2] {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(format!("Bearer {d1_tok}")),
            body: serde_json::to_vec(&serde_json::json!({ "entry": entry }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 200);
    }

    let ask_challenge =
        |dev: &DeviceKeys,
         ts: i64|
         -> core::result::Result<(String, [u8; 32], u64), Box<dyn std::error::Error>> {
            let resp = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/device/challenge".to_owned(),
                origin: origin.to_owned(),
                client_ip: Some("198.51.100.2".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "device": dev.id().as_str(),
                }))?,
                now_ms: ts,
                ..HttpRequest::default()
            }));
            assert_eq!(resp.status, 200);
            let val: serde_json::Value = serde_json::from_slice(&resp.body)?;
            assert_eq!(val.get("audience"), Some(&serde_json::json!(origin)));
            let ch_hex = val
                .get("challenge")
                .and_then(serde_json::Value::as_str)
                .ok_or("missing challenge")?
                .to_owned();
            let ch_bytes = decode_fixed_hex::<32>(&ch_hex).ok_or("bad challenge hex")?;
            let exp = val
                .get("expiresAt")
                .and_then(serde_json::Value::as_u64)
                .ok_or("missing expiresAt")?;
            Ok((ch_hex, ch_bytes, exp))
        };

    // 1. Happy path: d1 signs challenge -> gets JWT -> JWT works on push & pull!
    let (ch_hex, ch_bytes, exp) = ask_challenge(&d1, NOW_MS)?;
    let sig = sign_session(
        &d1,
        "alice",
        &SessionChallenge {
            challenge: ch_bytes,
            audience: origin.to_owned(),
            expires_at: exp,
        },
    )?;
    let sess_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "device": d1.id().as_str(),
        "challenge": ch_hex,
        "signature": HEXLOWER.encode(&sig),
    }))?;
    let sess = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: origin.to_owned(),
        client_ip: Some("198.51.100.2".to_owned()),
        body: sess_body.clone(),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(sess.status, 200);
    let sess_json: serde_json::Value = serde_json::from_slice(&sess.body)?;
    assert_eq!(
        sess_json.get("expiresIn"),
        Some(&serde_json::json!(DEVICE_SESSION_TTL_S))
    );
    let session_jwt = sess_json
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing session token")?;

    let op1 = make_op(&d1, "alice", 1, "item-1", b"hello-device-jwt")?;
    let push = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        authorization: Some(format!("Bearer {session_jwt}")),
        body: serde_json::to_vec(&serde_json::json!({
            "ops": [{ "seq": 1, "prev": HEXLOWER.encode(&ZERO_HASH), "op": op1 }]
        }))?,
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(push.status, 200);

    // 2. Replay of consumed challenge -> 401 device_refused.
    let replay = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: origin.to_owned(),
        client_ip: Some("198.51.100.2".to_owned()),
        body: sess_body,
        now_ms: NOW_MS + 1_500,
        ..HttpRequest::default()
    }));
    assert_eq!(replay.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&replay.body)?.pointer("/error/code"),
        Some(&serde_json::json!("device_refused"))
    );

    // 3. Expired challenge -> 401 device_refused.
    let (exp_hex, exp_bytes, exp_at) = ask_challenge(&d1, NOW_MS)?;
    let exp_sig = sign_session(
        &d1,
        "alice",
        &SessionChallenge {
            challenge: exp_bytes,
            audience: origin.to_owned(),
            expires_at: exp_at,
        },
    )?;
    let expired = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: origin.to_owned(),
        client_ip: Some("198.51.100.2".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d1.id().as_str(),
            "challenge": exp_hex,
            "signature": HEXLOWER.encode(&exp_sig),
        }))?,
        now_ms: NOW_MS + DEVICE_CHALLENGE_TTL_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(expired.status, 401);

    // 4. Wrong origin -> 401 device_refused.
    let (orig_hex, orig_bytes, orig_exp) = ask_challenge(&d1, NOW_MS)?;
    let orig_sig = sign_session(
        &d1,
        "alice",
        &SessionChallenge {
            challenge: orig_bytes,
            audience: "https://evil.example.com".to_owned(),
            expires_at: orig_exp,
        },
    )?;
    let wrong_orig = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: origin.to_owned(),
        client_ip: Some("198.51.100.2".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d1.id().as_str(),
            "challenge": orig_hex,
            "signature": HEXLOWER.encode(&orig_sig),
        }))?,
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(wrong_orig.status, 401);

    // 5. Bad signature -> 401 device_refused.
    let (bs_hex, bs_bytes, bs_exp) = ask_challenge(&d1, NOW_MS)?;
    let mut bs_sig = sign_session(
        &d1,
        "alice",
        &SessionChallenge {
            challenge: bs_bytes,
            audience: origin.to_owned(),
            expires_at: bs_exp,
        },
    )?;
    if let Some(first) = bs_sig.first_mut() {
        *first ^= 0xff;
    }
    let bad_sig = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: origin.to_owned(),
        client_ip: Some("198.51.100.2".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d1.id().as_str(),
            "challenge": bs_hex,
            "signature": HEXLOWER.encode(&bs_sig),
        }))?,
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_sig.status, 401);

    // 6. Revoked device (d2) and unknown device (d_unknown) -> 401 device_refused.
    for dev in [&d2, &d_unknown] {
        let (hex, bytes, exp_ts) = ask_challenge(dev, NOW_MS)?;
        let sig_b = sign_session(
            dev,
            "alice",
            &SessionChallenge {
                challenge: bytes,
                audience: origin.to_owned(),
                expires_at: exp_ts,
            },
        )?;
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.2".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": dev.id().as_str(),
                "challenge": hex,
                "signature": HEXLOWER.encode(&sig_b),
            }))?,
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_refused"))
        );
    }
    Ok(())
}

#[test]
fn rate_limits_authenticated_and_ip_throttles_return_429_with_retry_after_and_reset(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.rate_limit_per_minute = 3;
    cfg.single_owner = true;
    cfg.recovery_app = Some("ward".to_owned());
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    let svc = SyncService::new(store, cfg);
    svc.store().seed_deployment_owner("ward", "alice")?;

    let auth = bearer("alice", "ward", None)?;

    // 1. Authenticated rate limit: 3 allowed, 4th returns 429 rate_limited + Retry-After header.
    for _ in 0..3 {
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
    }
    let limited = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(limited.status, 429);
    let limited_json: serde_json::Value = serde_json::from_slice(&limited.body)?;
    assert_eq!(
        limited_json.pointer("/error/code"),
        Some(&serde_json::json!("rate_limited"))
    );
    let retry_after = limited
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, v)| v.parse::<u64>().ok())
        .ok_or("missing Retry-After header on 429")?;
    assert!((1..=60).contains(&retry_after));

    // Next minute window resets cleanly.
    let next_window = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(auth),
        now_ms: NOW_MS + RATE_WINDOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(next_window.status, 200);

    // 2. Unauthenticated IP throttle on /v2/owner/claim (CLAIM_IP_PER_MIN = 10).
    for _ in 0..CLAIM_IP_PER_MIN {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
            client_ip: Some("198.51.100.77".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 401);
    }
    let ip_limited = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
        client_ip: Some("198.51.100.77".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ip_limited.status, 429);
    assert!(ip_limited
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));

    // A different IP is not blocked, and the original IP resets on the next minute window.
    let other_ip = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
        client_ip: Some("198.51.100.88".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(other_ip.status, 401);

    let reset_ip = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
        client_ip: Some("198.51.100.77".to_owned()),
        now_ms: NOW_MS + RATE_WINDOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reset_ip.status, 401);
    Ok(())
}

#[test]
fn expired_device_challenges_are_purged_and_do_not_accumulate(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let svc = single_owner_service(store);
    let d1 = DeviceKeys::generate()?;

    let req_challenge = |ts: i64| -> core::result::Result<(), Box<dyn std::error::Error>> {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.9".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d1.id().as_str(),
            }))?,
            now_ms: ts,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 200);
        Ok(())
    };

    req_challenge(NOW_MS)?;
    req_challenge(NOW_MS + 1_000)?;
    assert_eq!(svc.store().pending_device_challenge_count()?, 2);

    // After DEVICE_CHALLENGE_TTL_MS both earlier challenges are expired; issuing a new one purges them.
    req_challenge(NOW_MS + DEVICE_CHALLENGE_TTL_MS + 2_000)?;
    assert_eq!(svc.store().pending_device_challenge_count()?, 1);
    Ok(())
}

#[test]
fn device_session_runs_dummy_ed25519_verify_on_unknown_revoked_and_missing_challenge(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    // Verify the dummy key and dummy signature pass strict canonical pre-checks so both
    // DalekVerifier and WebCrypto execute full Ed25519 curve verification.
    assert!(
        rightkit_vault_sync_server_core::crypto::check_strict_ed25519_inputs(
            &DUMMY_VERIFY_KEY,
            &DUMMY_SIGNATURE
        )
    );

    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d_active = DeviceKeys::generate()?;
    let d_revoked = DeviceKeys::generate()?;
    let d_unknown = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d_active);
    let enr = make_enroll_entry("alice", 2, root.hash(), &d_active, &d_revoked);
    let rev = make_revoke_entry("alice", 3, enr.hash(), &d_active, &d_revoked);
    store.seed_roster_entry(&scope, root)?;
    store.seed_roster_entry(&scope, enr)?;
    store.seed_roster_entry(&scope, rev)?;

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

    let dummy_ch = HEXLOWER.encode(&[0x55u8; 32]);
    let dummy_sig = HEXLOWER.encode(&[0x66u8; 64]);

    // 1. Unknown device with missing challenge -> still invokes verify_strict once.
    let r1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.20".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d_unknown.id().as_str(),
            "challenge": dummy_ch,
            "signature": dummy_sig,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r1.status, 401);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // 2. Revoked device with real unexpired challenge -> still invokes verify_strict once.
    let ch_resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/challenge".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.20".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d_revoked.id().as_str(),
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ch_resp.status, 200);
    let ch_hex = serde_json::from_slice::<serde_json::Value>(&ch_resp.body)?
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?
        .to_owned();

    let r2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: "https://sync.example.com".to_owned(),
        client_ip: Some("198.51.100.20".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d_revoked.id().as_str(),
            "challenge": ch_hex,
            "signature": dummy_sig,
        }))?,
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(r2.status, 401);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    Ok(())
}

#[test]
fn roster_post_body_cap_allows_16k_whitespace_while_enforcing_8k_entry_cap(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store.seed_roster_entry(&scope, root.clone())?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // 1. Body padded with whitespace to ~12 KiB (> 9 KiB, <= 16 KiB) with valid small entry succeeds.
    let enroll_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let compact = serde_json::to_string(&serde_json::json!({ "entry": enroll_d2 }))?;
    let padded = format!("{}{}", " ".repeat(11_000), compact);
    assert!(padded.len() > MAX_ROSTER_ENTRY_BYTES + 1024);
    assert!(padded.len() <= ROSTER_POST_MAX_BODY_BYTES);
    let ok = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(auth.clone()),
        body: padded.into_bytes(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);

    // 2. Body exceeding 16 KiB -> 413 body_too_large.
    let over_raw = vec![b' '; ROSTER_POST_MAX_BODY_BYTES + 1];
    let r_raw = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(auth.clone()),
        body: over_raw,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_raw.status, 413);

    // 3. Raw body under 16 KiB whose serialized `entry` exceeds 8 KiB -> 413 body_too_large.
    let bloated_entry = serde_json::to_vec(&serde_json::json!({
        "entry": { "padding": "a".repeat(MAX_ROSTER_ENTRY_BYTES + 64) }
    }))?;
    assert!(bloated_entry.len() <= ROSTER_POST_MAX_BODY_BYTES);
    let r_entry = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(auth),
        body: bloated_entry,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(r_entry.status, 413);
    Ok(())
}

#[test]
fn roster_negative_cases_signer_revoked_key_reuse_device_present_seq_gap_prev_hash_and_too_many_devices(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d3 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
    store.seed_roster_entry(&scope, root)?;
    store.seed_roster_entry(&scope, enr_d2)?;
    store.seed_roster_entry(&scope, rev_d2.clone())?;

    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    let post_entry =
        |entry: &RosterEntry| -> core::result::Result<(u16, String), Box<dyn std::error::Error>> {
            let resp = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/sync/roster".to_owned(),
                authorization: Some(auth.clone()),
                body: serde_json::to_vec(&serde_json::json!({ "entry": entry }))?,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            let code = serde_json::from_slice::<serde_json::Value>(&resp.body)?
                .pointer("/error/code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            Ok((resp.status, code))
        };

    // 1. seq_gap (seq = 5 when head is 3) -> 422 seq_gap.
    let gap = make_enroll_entry("alice", 5, rev_d2.hash(), &d1, &d3);
    assert_eq!(post_entry(&gap)?, (422, "seq_gap".to_owned()));

    // 2. prev_hash_mismatch -> 422 prev_hash_mismatch.
    let bad_prev = make_enroll_entry("alice", 4, [0x99u8; 32], &d1, &d3);
    assert_eq!(
        post_entry(&bad_prev)?,
        (422, "prev_hash_mismatch".to_owned())
    );

    // 3. signer_revoked (d2 was revoked at seq 3) -> 422 signer_revoked.
    let rev_signer = make_enroll_entry("alice", 4, rev_d2.hash(), &d2, &d3);
    assert_eq!(post_entry(&rev_signer)?, (422, "signer_revoked".to_owned()));

    // 4. device_present (re-enrolling already-present/revoked d2) -> 422 device_present.
    let dup_dev = make_enroll_entry("alice", 4, rev_d2.hash(), &d1, &d2);
    assert_eq!(post_entry(&dup_dev)?, (422, "device_present".to_owned()));

    // 5. key_reuse (new device reusing d1's sign_key with fresh enc_key) -> 422 key_reuse.
    let fresh_enc = DeviceKeys::generate()?.enc_public();
    let mut reuse_entry = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 4,
        prev_hash: rev_d2.hash(),
        action: Action::Enroll,
        device: DeviceId::derive(&d1.sign_public(), &fresh_enc),
        sign_key: d1.sign_public(),
        enc_key: fresh_enc,
        signer: d1.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: [1u8; 16],
            nonce_approver: [2u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    reuse_entry.sign(&d1);
    reuse_entry.countersign(&d1);
    assert_eq!(post_entry(&reuse_entry)?, (422, "key_reuse".to_owned()));

    // 6. too_many_devices (fill up to MAX_ACTIVE_DEVICES = 32, then 33rd fails with 422 too_many_devices).
    let mut head_seq = 3u64;
    let mut head_hash = rev_d2.hash();
    for _ in 1..MAX_ACTIVE_DEVICES {
        let extra = DeviceKeys::generate()?;
        head_seq += 1;
        let e = make_enroll_entry("alice", head_seq, head_hash, &d1, &extra);
        head_hash = e.hash();
        svc.store().seed_roster_entry(&scope, e)?;
    }
    let overflow_dev = DeviceKeys::generate()?;
    let over_entry = make_enroll_entry("alice", head_seq + 1, head_hash, &d1, &overflow_dev);
    assert_eq!(
        post_entry(&over_entry)?,
        (422, "too_many_devices".to_owned())
    );
    Ok(())
}

#[test]
fn missing_client_ip_uses_fallback_throttle_bucket_and_returns_429_with_retry_after(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let svc = single_owner_service(MemorySyncStore::new());

    for _ in 0..CLAIM_IP_PER_MIN {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
            client_ip: None,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 401);
    }

    let limited = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
        client_ip: None,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(limited.status, 429);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&limited.body)?.pointer("/error/code"),
        Some(&serde_json::json!("rate_limited"))
    );
    assert!(limited
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
    Ok(())
}

#[test]
fn checkpoints_put_get_idempotent_and_all_refusals(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d_unknown = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
    store.seed_roster_entry(&scope, root.clone())?;
    store.seed_roster_entry(&scope, enr_d2)?;
    store.seed_roster_entry(&scope, rev_d2.clone())?;

    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // Push 2 ops so log head is at seq 2.
    let op1 = make_op(&d1, "alice", 1, "i1", b"ct-1")?;
    let op2 = make_op(&d1, "alice", 2, "i2", b"ct-2")?;
    let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
    let link2 = chain_link(&link1, 2, &op2.envelope_hash());
    let push_res = block_on(svc.push_log(
        &scope,
        &[
            PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op1,
            },
            PushItem {
                seq: 2,
                prev_link: link1,
                op: op2,
            },
        ],
        NOW_MS,
    ))?;
    assert_eq!(push_res.head_seq, 2);
    assert_eq!(push_res.head_link, link2);

    let post_cp = |cp: &SignedCheckpoint| -> core::result::Result<
        (u16, serde_json::Value),
        Box<dyn std::error::Error>,
    > {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        Ok((r.status, serde_json::from_slice(&r.body)?))
    };

    // 1. Valid checkpoint at seq 2, counter 2 -> 200 { accepted: true, counter: 2, floor: 2 }.
    let cp2 = make_signed_checkpoint(
        &d1,
        "alice",
        2,
        (2, link2),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, body) = post_cp(&cp2)?;
    assert_eq!(st, 200);
    assert_eq!(body.get("accepted"), Some(&serde_json::json!(true)));
    assert_eq!(body.get("counter"), Some(&serde_json::json!(2)));
    assert_eq!(body.get("floor"), Some(&serde_json::json!(2)));

    // 2. Idempotent retry of the exact same checkpoint -> 200.
    let (st_dup, _) = post_cp(&cp2)?;
    assert_eq!(st_dup, 200);

    // 3. GET /v2/sync/checkpoints returns stored checkpoint and floors map.
    let listed = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(listed.status, 200);
    let listed_json: serde_json::Value = serde_json::from_slice(&listed.body)?;
    assert_eq!(
        listed_json
            .get("checkpoints")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        listed_json
            .get("floors")
            .and_then(|f| f.get(d1.id().as_str())),
        Some(&serde_json::json!(2))
    );

    // 4. Bad signature -> 422 bad_signature.
    let mut bad_sig = cp2.clone();
    if let Some(first) = bad_sig.signature.first_mut() {
        *first ^= 0xff;
    }
    let (st, j) = post_cp(&bad_sig)?;
    assert_eq!(st, 422);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("bad_signature"))
    );

    // 5. checkpoint_stale (counter 1 < stored 2) -> 409 checkpoint_stale.
    let cp_stale = make_signed_checkpoint(
        &d1,
        "alice",
        1,
        (2, link2),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, j) = post_cp(&cp_stale)?;
    assert_eq!(st, 409);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_stale"))
    );

    // 6. checkpoint_fork (counter 2 == stored 2, different heads_digest/signature) -> 409 checkpoint_fork.
    let cp_fork = make_signed_checkpoint(
        &d1,
        "alice",
        2,
        (2, link2),
        (3, rev_d2.hash()),
        [0x22u8; 32],
    );
    let (st, j) = post_cp(&cp_fork)?;
    assert_eq!(st, 409);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_fork"))
    );

    // 7. checkpoint_regression (counter 3 > 2, server_seq 1 < stored floor 2) -> 409 checkpoint_regression.
    let cp_reg = make_signed_checkpoint(
        &d1,
        "alice",
        3,
        (1, link1),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, j) = post_cp(&cp_reg)?;
    assert_eq!(st, 409);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_regression"))
    );

    // 8. checkpoint_ahead_of_log (server_seq 5 > head 2) -> 409 checkpoint_ahead_of_log.
    let cp_ahead = make_signed_checkpoint(
        &d1,
        "alice",
        3,
        (5, link2),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, j) = post_cp(&cp_ahead)?;
    assert_eq!(st, 409);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_ahead_of_log"))
    );

    // 9. checkpoint_chain_mismatch -> 409 checkpoint_chain_mismatch.
    let cp_chain = make_signed_checkpoint(
        &d1,
        "alice",
        3,
        (2, [0x99u8; 32]),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, j) = post_cp(&cp_chain)?;
    assert_eq!(st, 409);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_chain_mismatch"))
    );

    // 10. checkpoint_roster_mismatch -> 409 checkpoint_roster_mismatch.
    let cp_roster =
        make_signed_checkpoint(&d1, "alice", 3, (2, link2), (3, [0x88u8; 32]), [0x11u8; 32]);
    let (st, j) = post_cp(&cp_roster)?;
    assert_eq!(st, 409);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("checkpoint_roster_mismatch"))
    );

    // 11. Revoked device refused -> 422 device_revoked.
    let cp_rev = make_signed_checkpoint(
        &d2,
        "alice",
        1,
        (2, link2),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, j) = post_cp(&cp_rev)?;
    assert_eq!(st, 422);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("device_revoked"))
    );

    // 12. Unknown device refused -> 422 device_unknown.
    let cp_unk = make_signed_checkpoint(
        &d_unknown,
        "alice",
        1,
        (2, link2),
        (3, rev_d2.hash()),
        [0x11u8; 32],
    );
    let (st, j) = post_cp(&cp_unk)?;
    assert_eq!(st, 422);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("device_unknown"))
    );

    // 13. Account mismatch -> 422 account_mismatch.
    let cp_acct =
        make_signed_checkpoint(&d1, "bob", 3, (2, link2), (3, rev_d2.hash()), [0x11u8; 32]);
    let (st, j) = post_cp(&cp_acct)?;
    assert_eq!(st, 422);
    assert_eq!(
        j.pointer("/error/code"),
        Some(&serde_json::json!("account_mismatch"))
    );
    Ok(())
}

#[test]
fn pairing_mailbox_full_lifecycle_errors_expiry_and_rate_limits(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope_a = Scope::for_authenticated_principal("ward", "alice")?;
    let scope_b = Scope::for_authenticated_principal("ward", "bob")?;
    let d_a = DeviceKeys::generate()?;
    let d_b = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope_a, RosterEntry::bootstrap("alice", &d_a))?;
    store.seed_roster_entry(&scope_b, RosterEntry::bootstrap("bob", &d_b))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let auth_a = bearer("alice", "ward", Some(d_a.id()))?;
    let auth_b = bearer("bob", "ward", Some(d_b.id()))?;

    let slot = "0123456789abcdef0123456789abcdef";
    let secret_bytes = [0x42u8; 16];
    let secret_hex = HEXLOWER.encode(&secret_bytes);
    let wrong_secret_hex = HEXLOWER.encode(&[0x99u8; 16]);
    let secret_hash_hex = {
        let mut h = Sha256::new();
        h.update(secret_bytes);
        let d: [u8; 32] = h.finalize().into();
        HEXLOWER.encode(&d)
    };
    let other_hash_hex = HEXLOWER.encode(&[0xaa; 32]);

    // 1. Approver opens slot -> 201 { expiresAt }.
    let open = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}"),
        authorization: Some(auth_a.clone()),
        client_ip: Some("198.51.100.1".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(open.status, 201);
    let open_exp = serde_json::from_slice::<serde_json::Value>(&open.body)?
        .get("expiresAt")
        .and_then(serde_json::Value::as_i64)
        .ok_or("missing expiresAt")?;
    assert_eq!(open_exp, NOW_MS + PAIR_TTL_MS);

    // 2. Idempotent repeat open by same approver -> 200; different approver/hash -> 409 slot_taken.
    let open_retry = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}"),
        authorization: Some(auth_a.clone()),
        client_ip: Some("198.51.100.1".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(open_retry.status, 200);

    let open_taken = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}"),
        authorization: Some(auth_b.clone()),
        client_ip: Some("198.51.100.2".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": other_hash_hex }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(open_taken.status, 409);

    // 3. Wrong invitation secret -> 401 invalid_secret; wrong account approver -> 403 slot_forbidden.
    let bad_sec = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {wrong_secret_hex}")),
        client_ip: Some("198.51.100.3".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "request",
            "body": "hello",
        }))?,
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_sec.status, 401);

    let bad_acct = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth_b),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_acct.status, 403);

    // 4. New device posts `request` -> 201 { n: 1 }; second `request` -> 409 request_exists.
    let req1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.3".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "request",
            "body": "req-payload",
        }))?,
        now_ms: NOW_MS + 2_000,
        ..HttpRequest::default()
    }));
    assert_eq!(req1.status, 201);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&req1.body)?.get("n"),
        Some(&serde_json::json!(1))
    );

    let req2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.3".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "request",
            "body": "req-payload-2",
        }))?,
        now_ms: NOW_MS + 2_100,
        ..HttpRequest::default()
    }));
    assert_eq!(req2.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&req2.body)?.pointer("/error/code"),
        Some(&serde_json::json!("request_exists"))
    );

    // 5. Approver polls (sees only new device's message), replies with `offer` and `bundle`.
    let poll_a = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        query: Some("after=0".to_owned()),
        authorization: Some(auth_a.clone()),
        now_ms: NOW_MS + 3_000,
        ..HttpRequest::default()
    }));
    assert_eq!(poll_a.status, 200);
    let poll_a_json: serde_json::Value = serde_json::from_slice(&poll_a.body)?;
    assert_eq!(
        poll_a_json
            .get("messages")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    let bundle_post = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth_a.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "bundle",
            "body": "sealed-bundle",
        }))?,
        now_ms: NOW_MS + 4_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bundle_post.status, 201);

    // 6. New device polls `bundle` -> sees only approver's message AND expiresAt shortens to now + PAIR_LINGER_MS.
    let poll_new = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.3".to_owned()),
        now_ms: NOW_MS + 5_000,
        ..HttpRequest::default()
    }));
    assert_eq!(poll_new.status, 200);
    let poll_new_json: serde_json::Value = serde_json::from_slice(&poll_new.body)?;
    assert_eq!(
        poll_new_json.get("expiresAt"),
        Some(&serde_json::json!(NOW_MS + 5_000 + PAIR_LINGER_MS))
    );

    // 7. After linger expiry, reading returns 410 pair_expired, and opening another slot sweeps it.
    let expired = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("198.51.100.3".to_owned()),
        now_ms: NOW_MS + 5_000 + PAIR_LINGER_MS + 1,
        ..HttpRequest::default()
    }));
    assert_eq!(expired.status, 410);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&expired.body)?.pointer("/error/code"),
        Some(&serde_json::json!("pair_expired"))
    );

    // Open a second slot after expiry -> sweeps the expired slot so only 1 remains, then test mailbox_full + delete.
    let slot2 = "fedcba9876543210fedcba9876543210";
    let open2_ts = NOW_MS + 5_000 + PAIR_LINGER_MS + 10_000;
    let open2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot2}"),
        authorization: Some(auth_a.clone()),
        client_ip: Some("198.51.100.1".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: open2_ts,
        ..HttpRequest::default()
    }));
    assert_eq!(open2.status, 201);
    assert_eq!(svc.store().pending_pair_slot_count()?, 1);

    for i in 0..PAIR_MAX_MESSAGES {
        let p = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot2}/messages"),
            authorization: Some(auth_a.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "offer",
                "body": format!("m-{i}"),
            }))?,
            now_ms: open2_ts + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(p.status, 201);
    }
    let full = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot2}/messages"),
        authorization: Some(auth_a.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "offer",
            "body": "overflow",
        }))?,
        now_ms: open2_ts + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(full.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&full.body)?.pointer("/error/code"),
        Some(&serde_json::json!("mailbox_full"))
    );

    let del = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: format!("/v2/pair/{slot2}"),
        authorization: Some(auth_a.clone()),
        now_ms: open2_ts + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(del.status, 200);
    assert_eq!(svc.store().pending_pair_slot_count()?, 0);

    // 8. Rate limit on POST /v2/pair/{slot} (PAIR_OPEN_PER_ACCOUNT = 10/min -> 11th returns 429 + Retry-After).
    let rl_ts = open2_ts + RATE_WINDOW_MS * 2;
    for i in 0..PAIR_OPEN_PER_ACCOUNT {
        let s = format!("{i:032x}");
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{s}"),
            authorization: Some(auth_a.clone()),
            client_ip: Some("198.51.100.77".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: rl_ts,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 201);
    }
    let rl = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/pair/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        authorization: Some(auth_a),
        client_ip: Some("198.51.100.77".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: rl_ts,
        ..HttpRequest::default()
    }));
    assert_eq!(rl.status, 429);
    assert!(rl
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
    Ok(())
}

#[test]
fn recovery_full_flow_replay_purge_non_canonical_and_no_lockout_dos(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const ORIGIN: &str = "https://sync.example.com";
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let rec_v1 = DeviceKeys::generate()?;
    let rec_v2 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store.seed_roster_entry(&scope, root.clone())?;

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

    // 1. Register rejects non-canonical on-curve y = p + 3 verifier (400).
    let non_canonical_y_p_plus_3 = [
        0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    let bad_reg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&non_canonical_y_p_plus_3),
            "meta": { "v": 1 },
            "generation": 1,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_reg.status, 400);

    // 2. Register valid recovery verifier at generation 1 -> 200 { generation: 1 }.
    let reg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec_v1.sign_public()),
            "meta": { "v": 1, "salt": "aa" },
            "generation": 1,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reg.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&reg.body)?.get("generation"),
        Some(&serde_json::json!(1))
    );

    // Regressed generation -> 409; huge step -> 422.
    let reg_low = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec_v1.sign_public()),
            "meta": { "v": 1 },
            "generation": 0,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reg_low.status, 409);

    let reg_high = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec_v1.sign_public()),
            "meta": { "v": 1 },
            "generation": 1 + RECOVERY_MAX_STEP + 1,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reg_high.status, 422);

    // 3. Wrong proof on missing challenge still runs constant-timing dummy verify!
    let lookup = HEXLOWER.encode(&[0x33u8; 32]);
    let before_calls = calls.load(Ordering::SeqCst);
    let miss = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.40".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
            "challenge": HEXLOWER.encode(&[0x11u8; 32]),
            "signature": HEXLOWER.encode(&[0x22u8; 64]),
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(miss.status, 401);
    assert_eq!(calls.load(Ordering::SeqCst), before_calls + 1);

    // 4. Stranger floods 25 failed proofs across distinct IPs: failures are counted per account,
    //    but NEVER lock out or block the owner from fetching a challenge or opening a valid session!
    for i in 1..=25u32 {
        let f = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some(format!("198.51.101.{i}")),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
                "challenge": HEXLOWER.encode(&[0x11u8; 32]),
                "signature": HEXLOWER.encode(&[0x22u8; 64]),
            }))?,
            now_ms: NOW_MS + i64::from(i) * 10,
            ..HttpRequest::default()
        }));
        assert_eq!(f.status, 401);
    }
    assert_eq!(svc.store().recovery_failure_count(&scope)?, 26);

    // 5. Immediately in the same minute, the owner's valid recovery kit STILL succeeds (200)!
    let owner_ts = NOW_MS + 1_000;
    let ch = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.41".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
        }))?,
        now_ms: owner_ts,
        ..HttpRequest::default()
    }));
    assert_eq!(ch.status, 200);
    let ch_json: serde_json::Value = serde_json::from_slice(&ch.body)?;
    let ch_hex = ch_json
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?
        .to_owned();
    let ch_exp = ch_json
        .get("expiresAt")
        .and_then(serde_json::Value::as_i64)
        .ok_or("missing expiresAt")?;
    let proof_msg = format!("rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}");
    let proof_sig = rec_v1.sign(&rightkit_vault_sync::recovery_proof_bytes(&proof_msg));
    let sess_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "lookup": lookup,
        "challenge": ch_hex,
        "signature": HEXLOWER.encode(&proof_sig),
    }))?;
    let sess = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.41".to_owned()),
        body: sess_body.clone(),
        now_ms: owner_ts + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(sess.status, 200);
    assert_eq!(svc.store().recovery_failure_count(&scope)?, 0);
    let sess_json: serde_json::Value = serde_json::from_slice(&sess.body)?;
    assert_eq!(sess_json.get("scope"), Some(&serde_json::json!("recovery")));
    let rec_token = sess_json
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing token")?
        .to_owned();

    // Single IP flooding > RECOVERY_IP_PER_MIN is still throttled with 429 + Retry-After.
    for _ in 0..RECOVERY_IP_PER_MIN {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.99".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
            }))?,
            now_ms: owner_ts + 1_050,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 200);
    }
    let ip_limited = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.99".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
        }))?,
        now_ms: owner_ts + 1_050,
        ..HttpRequest::default()
    }));
    assert_eq!(ip_limited.status, 429);
    assert!(ip_limited
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));

    // Replaying the consumed challenge fails with 401.
    let replay = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.41".to_owned()),
        body: sess_body,
        now_ms: owner_ts + 1_100,
        ..HttpRequest::default()
    }));
    assert_eq!(replay.status, 401);

    // Fetch bundle with recovery session token -> 200.
    let bundle = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/recovery/bundle".to_owned(),
        authorization: Some(format!("Bearer {rec_token}")),
        client_ip: Some("198.51.100.41".to_owned()),
        now_ms: owner_ts + 2_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bundle.status, 200);
    let bundle_json: serde_json::Value = serde_json::from_slice(&bundle.body)?;
    assert_eq!(bundle_json.get("generation"), Some(&serde_json::json!(1)));
    assert_eq!(
        bundle_json
            .get("roster")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    // Enroll rejects non-canonical y = p + 3 newVerifier (400) and reused verifier (422).
    let enroll_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let bad_nv = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/enroll".to_owned(),
        authorization: Some(format!("Bearer {rec_token}")),
        client_ip: Some("198.51.100.41".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "entry": enroll_d2,
            "statement": { "recovered": true },
            "newVerifier": HEXLOWER.encode(&non_canonical_y_p_plus_3),
        }))?,
        now_ms: owner_ts + 3_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_nv.status, 400);

    let reuse_nv = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/enroll".to_owned(),
        authorization: Some(format!("Bearer {rec_token}")),
        client_ip: Some("198.51.100.41".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "entry": enroll_d2,
            "statement": { "recovered": true },
            "newVerifier": HEXLOWER.encode(&rec_v1.sign_public()),
        }))?,
        now_ms: owner_ts + 3_100,
        ..HttpRequest::default()
    }));
    assert_eq!(reuse_nv.status, 422);

    // Valid recovery enroll -> 201 { outcome: "appended", generation: 2 } and old session token is deleted!
    let enrolled = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/enroll".to_owned(),
        authorization: Some(format!("Bearer {rec_token}")),
        client_ip: Some("198.51.100.41".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "entry": enroll_d2,
            "statement": { "recovered": true },
            "newVerifier": HEXLOWER.encode(&rec_v2.sign_public()),
        }))?,
        now_ms: owner_ts + 3_200,
        ..HttpRequest::default()
    }));
    assert_eq!(enrolled.status, 201);
    let enr_json: serde_json::Value = serde_json::from_slice(&enrolled.body)?;
    assert_eq!(
        enr_json.get("outcome"),
        Some(&serde_json::json!("appended"))
    );
    assert_eq!(enr_json.get("generation"), Some(&serde_json::json!(2)));

    let old_tok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/recovery/bundle".to_owned(),
        authorization: Some(format!("Bearer {rec_token}")),
        client_ip: Some("198.51.100.41".to_owned()),
        now_ms: owner_ts + 3_300,
        ..HttpRequest::default()
    }));
    assert_eq!(old_tok.status, 401);

    // Expired challenges are purged when a later challenge is issued.
    let ch_old_ts = owner_ts + RECOVERY_CHALLENGE_TTL_MS + 10_000;
    let _ = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.42".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
        }))?,
        now_ms: ch_old_ts,
        ..HttpRequest::default()
    }));
    assert_eq!(svc.store().pending_recovery_token_count("challenge")?, 1);
    let _ = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("198.51.100.42".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
        }))?,
        now_ms: ch_old_ts + RECOVERY_CHALLENGE_TTL_MS + 5_000,
        ..HttpRequest::default()
    }));
    assert_eq!(svc.store().pending_recovery_token_count("challenge")?, 1);
    Ok(())
}
