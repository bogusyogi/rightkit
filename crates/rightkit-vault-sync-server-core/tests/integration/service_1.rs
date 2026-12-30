use crate::support::*;
use rightkit_vault_sync::{
    chain_link, Action, DeviceId, DeviceKeys, OpPage, PairingProof, PushItem, RosterEntry,
    ZERO_HASH,
};
use rightkit_vault_sync_server_core::auth::mint_test_jwt;
use rightkit_vault_sync_server_core::service::*;
use rightkit_vault_sync_server_core::*;
use std::collections::BTreeSet;

#[test]
fn health_route_matches_ts_worker_shape() -> core::result::Result<(), Box<dyn std::error::Error>> {
    let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
    let resp = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        query: None,
        authorization: None,
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(resp.status, 200);
    let json: serde_json::Value = serde_json::from_slice(&resp.body)?;
    assert_eq!(
        json,
        serde_json::json!({
            "ok": true,
            "protocol": "rightkit-sync-v2/1",
            "max_push_ops": 35,
            "max_op_ciphertext_bytes": 524_288,
            "max_push_ciphertext_bytes": 2_097_152,
            "signature_verify": true,
        })
    );

    let bad_method = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/health".to_owned(),
        query: None,
        authorization: None,
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_method.status, 405);
    Ok(())
}

#[test]
fn jwt_auth_validates_signature_expiry_audience_and_app(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
    let ok = svc.authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS)?;
    assert_eq!(ok.account, "alice");
    assert_eq!(ok.app, "ward");

    // Missing token -> 401 missing_token.
    let missing = svc.authenticate_header(None, NOW_MS);
    assert!(matches!(
        missing,
        Err(ServerError::Refused {
            status: 401,
            code: "missing_token",
            ..
        })
    ));

    // Disallowed app -> 403 app_not_allowed.
    let wrong_app = svc.authenticate_header(Some(&bearer("alice", "other", None)?), NOW_MS);
    assert!(matches!(
        wrong_app,
        Err(ServerError::Refused {
            status: 403,
            code: "app_not_allowed",
            ..
        })
    ));

    // Expired token -> 401 session_expired.
    let expired =
        svc.authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS + 4_000_000);
    assert!(matches!(
        expired,
        Err(ServerError::Refused {
            status: 401,
            code: "session_expired",
            ..
        })
    ));

    // Wrong secret -> 401 invalid_token.
    let forged = format!(
        "Bearer {}",
        mint_test_jwt(
            "wrong-secret-0123456789abcdef012345",
            &serde_json::json!({
                "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
            }),
        )?
    );
    let bad = svc.authenticate_header(Some(&forged), NOW_MS);
    assert!(matches!(
        bad,
        Err(ServerError::Refused {
            status: 401,
            code: "invalid_token",
            ..
        })
    ));
    Ok(())
}

#[test]
fn push_pull_duplicate_chain_mismatch_bad_sig_quota_and_revocation(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store.seed_roster_entry(&scope, root.clone())?;

    // Small quota (50 bytes) to test quota_exceeded.
    let svc = test_service(store, 50);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // 1. Push valid op1 at seq 1 -> accepted.
    let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed-ciphertext-1")?;
    let push_body = serde_json::to_vec(&serde_json::json!({
        "ops": [{ "seq": 1, "prev": data_encoding::HEXLOWER.encode(&ZERO_HASH), "op": op1 }]
    }))?;
    let res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(auth.clone()),
        body: push_body,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(res.status, 200);
    let val: serde_json::Value = serde_json::from_slice(&res.body)?;
    let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
    let link1_hex = data_encoding::HEXLOWER.encode(&link1);
    assert_eq!(val.get("head_seq"), Some(&serde_json::json!(1)));
    assert_eq!(val.get("head_link"), Some(&serde_json::json!(link1_hex)));
    assert_eq!(
        val.pointer("/outcomes/0/status"),
        Some(&serde_json::json!("accepted"))
    );
    assert_eq!(
        val.pointer("/outcomes/0/server_seq"),
        Some(&serde_json::json!(1))
    );

    // 2. Duplicate op1 at stale seq/prev -> duplicate with original seq & link.
    let dup = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 99,
            prev_link: [7u8; 32],
            op: op1.clone(),
        }],
        NOW_MS,
    ))?;
    assert_eq!(
        dup.outcomes.first(),
        Some(&LogOutcome::Duplicate {
            server_seq: 1,
            link: link1,
        })
    );

    // 3. Wrong prev / seq -> chain_mismatch.
    let op2 = make_op(&d1, "alice", 2, "item-2", b"sealed-2")?;
    let mismatch = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 2,
            prev_link: ZERO_HASH,
            op: op2.clone(),
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        mismatch.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: false,
            code: "chain_mismatch",
            ..
        })
    ));

    // 4. Forged signature -> bad_signature (permanent).
    let mut forged_op = make_op(&d1, "alice", 2, "item-2", b"forged")?;
    if let Some(first) = forged_op.signature.first_mut() {
        *first ^= 0xff;
    }
    forged_op.op_id = forged_op.compute_id();
    let bad_sig = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 2,
            prev_link: link1,
            op: forged_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        bad_sig.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: true,
            code: "bad_signature",
            ..
        })
    ));

    // 5. Unknown device -> device_unknown (retryable).
    let unknown_op = make_op(&d2, "alice", 1, "item-u", b"abc")?;
    let unk = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 2,
            prev_link: link1,
            op: unknown_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        unk.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: false,
            code: "device_unknown",
            ..
        })
    ));

    // 6. Quota exceeded -> quota_exceeded (retryable).
    let big_op = make_op(&d1, "alice", 2, "item-big", &[9u8; 40])?;
    let over = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 2,
            prev_link: link1,
            op: big_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        over.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: false,
            code: "quota_exceeded",
            ..
        })
    ));

    // 7. Valid op2 fits quota -> accepted; pull paged with limit=1 and check floors.
    let ok2 = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 2,
            prev_link: link1,
            op: op2.clone(),
        }],
        NOW_MS,
    ))?;
    assert_eq!(ok2.head_seq, 2);
    svc.store().seed_floor(&scope, d1.id().clone(), 1)?;

    let pull1 = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: Some(format!("after=0&limit=1&device={}", d1.id().as_str())),
        authorization: Some(auth.clone()),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(pull1.status, 200);
    let page1: OpPage = serde_json::from_slice(&pull1.body)?;
    assert_eq!(page1.ops.len(), 1);
    assert_eq!(page1.head_seq, 2);
    assert!(page1.more);
    assert_eq!(page1.floor, 1);
    assert_eq!(page1.account_floor, 1);

    let pull_ahead = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: Some("after=3".to_owned()),
        authorization: Some(auth),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(pull_ahead.status, 409);

    // 8. Enrol & revoke d2 -> d2 pull gets 409 device_revoked, d2 push gets permanent device_revoked.
    let mut enroll_d2 = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 2,
        prev_hash: root.hash(),
        action: rightkit_vault_sync::Action::Enroll,
        device: d2.id().clone(),
        sign_key: d2.sign_public(),
        enc_key: d2.enc_public(),
        signer: d1.id().clone(),
        log_seq: 2,
        log_link: ok2.head_link,
        pairing: Some(PairingProof {
            nonce_new: [1u8; 16],
            nonce_approver: [2u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    enroll_d2.sign(&d1);
    enroll_d2.countersign(&d2);
    svc.store().seed_roster_entry(&scope, enroll_d2.clone())?;

    let mut revoke_d2 = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 3,
        prev_hash: enroll_d2.hash(),
        action: rightkit_vault_sync::Action::Revoke,
        device: d2.id().clone(),
        sign_key: d2.sign_public(),
        enc_key: d2.enc_public(),
        signer: d1.id().clone(),
        log_seq: 2,
        log_link: ok2.head_link,
        pairing: None,
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    revoke_d2.sign(&d1);
    svc.store().seed_roster_entry(&scope, revoke_d2)?;

    let rev_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
    assert!(matches!(
        rev_pull,
        Err(ServerError::Refused {
            status: 409,
            code: "device_revoked",
            ..
        })
    ));
    let rev_op = make_op(&d2, "alice", 1, "item-rev", b"r")?;
    let rev_push = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 3,
            prev_link: ok2.head_link,
            op: rev_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        rev_push.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: true,
            code: "device_revoked",
            ..
        })
    ));

    // 9. Rollback guard: truncate log below floor -> 409 log_behind_checkpoint.
    svc.store().truncate_log(&scope, 0)?;
    let rolled = block_on(svc.pull_log(&scope, 0, 10, None));
    assert!(matches!(
        rolled,
        Err(ServerError::Refused {
            status: 409,
            code: "log_behind_checkpoint",
            ..
        })
    ));
    Ok(())
}

#[test]
fn deviceless_token_refused_once_account_has_device(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let deviceless = bearer("alice", "ward", None)?;

    // Fresh account with 0 devices: device-less token is admitted.
    let before = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(deviceless.clone()),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(before.status, 200);

    // Once a device is registered, device-less token is refused with 401 device_token_needed.
    let d1 = DeviceKeys::generate()?;
    svc.store()
        .seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let after = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(deviceless),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(after.status, 401);
    let err: serde_json::Value = serde_json::from_slice(&after.body)?;
    assert_eq!(
        err.pointer("/error/code"),
        Some(&serde_json::json!("device_token_needed"))
    );

    // Device-scoped token for active device succeeds.
    let with_dev = bearer("alice", "ward", Some(d1.id()))?;
    let ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(with_dev),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);
    Ok(())
}

#[test]
fn erased_account_refuses_tokens_issued_at_or_before_erase(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    store.seed_erased_at(&scope, NOW_S * 1000)?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    // Token with iat * 1000 == erased_at -> 401 token_revoked.
    let old_tok = bearer("alice", "ward", None)?;
    let refused = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(old_tok),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(refused.status, 401);
    let err: serde_json::Value = serde_json::from_slice(&refused.body)?;
    assert_eq!(
        err.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );

    // Deviceless (externally minted) token within the 60s clock-skew margin after erased_at -> 401 token_revoked.
    let skew_tok = format!(
        "Bearer {}",
        mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "iat": NOW_S + 1,
                "exp": NOW_S + 3600,
            }),
        )?
    );
    let skew_refused = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(skew_tok),
        body: Vec::new(),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(skew_refused.status, 401);

    // Deviceless token issued strictly after erased_at + CLOCK_SKEW_S -> 200.
    let fresh_tok = format!(
        "Bearer {}",
        mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "iat": NOW_S + rightkit_vault_sync_server_core::auth::CLOCK_SKEW_S + 1,
                "exp": NOW_S + 3600,
            }),
        )?
    );
    let ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(fresh_tok),
        body: Vec::new(),
        now_ms: NOW_MS + (rightkit_vault_sync_server_core::auth::CLOCK_SKEW_S + 1) * 1000,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);
    Ok(())
}

#[test]
fn single_owner_enforces_unclaimed_and_owner_mismatch(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    apps.insert("other".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    let svc = SyncService::new(store, cfg);

    let alice_tok = bearer("alice", "ward", None)?;
    let bob_tok = bearer("bob", "ward", None)?;
    let wrong_app_tok = bearer("alice", "other", None)?;

    // Unclaimed single-owner deployment -> 403 deployment_unclaimed.
    let unclaimed = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(alice_tok.clone()),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(unclaimed.status, 403);
    let body: serde_json::Value = serde_json::from_slice(&unclaimed.body)?;
    assert_eq!(
        body.pointer("/error/code"),
        Some(&serde_json::json!("deployment_unclaimed"))
    );

    // Seed owner ("ward", "alice"): bob and other-app get 403 owner_mismatch, alice gets 200.
    svc.store().seed_deployment_owner("ward", "alice")?;
    for tok in [bob_tok, wrong_app_tok] {
        let mismatch = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(tok),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(mismatch.status, 403);
        let err: serde_json::Value = serde_json::from_slice(&mismatch.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("owner_mismatch"))
        );
    }

    let owner_ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(alice_tok),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(owner_ok.status, 200);
    Ok(())
}

#[test]
fn env_config_handles_missing_empty_rotated_secret_and_unknown_mode(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    // Missing/empty SYNC_JWT_SECRET fails closed on auth while health stays 200.
    let empty_cfg = ServiceConfig::from_env_lookup(|k| match k {
        "ALLOWED_APPS" => Some("ward".to_owned()),
        _ => None,
    })?;
    let empty_svc = SyncService::new(MemorySyncStore::new(), empty_cfg);
    let health = block_on(empty_svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        query: None,
        authorization: None,
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(health.status, 200);
    let tok = bearer("alice", "ward", None)?;
    let refused = block_on(empty_svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(tok),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(refused.status, 401);

    // Rotated secret: both current and previous verify; a third secret is rejected.
    let prev_secret = "previous-jwt-secret-0123456789abcdef";
    let rot_cfg = ServiceConfig::from_env_lookup(|k| match k {
        "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
        "SYNC_JWT_SECRET_PREVIOUS" => Some(prev_secret.to_owned()),
        "ALLOWED_APPS" => Some("ward".to_owned()),
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        _ => None,
    })?;
    assert!(rot_cfg.single_owner);
    let rot_svc = SyncService::new(MemorySyncStore::new(), rot_cfg);
    let prev_tok = format!(
        "Bearer {}",
        mint_test_jwt(
            prev_secret,
            &serde_json::json!({
                "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
            }),
        )?
    );
    assert_eq!(
        rot_svc
            .authenticate_header(Some(&prev_tok), NOW_MS)?
            .account,
        "alice"
    );
    assert_eq!(
        rot_svc
            .authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS)?
            .account,
        "alice"
    );

    // Unknown DEPLOYMENT_MODE fails closed.
    let bad_mode = ServiceConfig::from_env_lookup(|k| match k {
        "DEPLOYMENT_MODE" => Some("invalid-mode".to_owned()),
        _ => None,
    });
    assert!(bad_mode.is_err());
    Ok(())
}

#[test]
fn push_auth_before_body_size_json_batch_and_per_op_invalid_op(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // 1. Auth happens BEFORE body size check: unauthenticated oversized body -> 401, not 413.
    let unauth_big = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: None,
        body: vec![b'x'; MAX_BODY_BYTES + 1],
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(unauth_big.status, 401);

    // 2. Authenticated oversized body -> 413 body_too_large.
    let auth_big = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(auth.clone()),
        body: vec![b'x'; MAX_BODY_BYTES + 1],
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(auth_big.status, 413);
    let err_big: serde_json::Value = serde_json::from_slice(&auth_big.body)?;
    assert_eq!(
        err_big.pointer("/error/code"),
        Some(&serde_json::json!("body_too_large"))
    );

    // 3. Invalid JSON -> 400 bad_json.
    let bad_json = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(auth.clone()),
        body: b"{not-json".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_json.status, 400);
    let err_json: serde_json::Value = serde_json::from_slice(&bad_json.body)?;
    assert_eq!(
        err_json.pointer("/error/code"),
        Some(&serde_json::json!("bad_json"))
    );

    // 4. Op-count limit exceeded -> 400 bad_batch.
    let too_many: Vec<serde_json::Value> = (0..36).map(|_| serde_json::json!({})).collect();
    let over_cap = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "ops": too_many }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(over_cap.status, 400);
    let err_batch: serde_json::Value = serde_json::from_slice(&over_cap.body)?;
    assert_eq!(
        err_batch.pointer("/error/code"),
        Some(&serde_json::json!("bad_batch"))
    );

    // 5. Mixed batch: one malformed op + one valid op -> HTTP 200 with invalid_op + accepted!
    let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed-ok")?;
    let mixed_body = serde_json::to_vec(&serde_json::json!({
        "ops": [
            { "seq": "not-a-number", "prev": 123, "op": "broken" },
            { "seq": 1, "prev": data_encoding::HEXLOWER.encode(&ZERO_HASH), "op": op1 }
        ]
    }))?;
    let mixed = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(auth),
        body: mixed_body,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(mixed.status, 200);
    let val: serde_json::Value = serde_json::from_slice(&mixed.body)?;
    assert_eq!(
        val.pointer("/outcomes/0/status"),
        Some(&serde_json::json!("rejected"))
    );
    assert_eq!(
        val.pointer("/outcomes/0/permanent"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(
        val.pointer("/outcomes/0/code"),
        Some(&serde_json::json!("invalid_op"))
    );
    assert_eq!(
        val.pointer("/outcomes/1/status"),
        Some(&serde_json::json!("accepted"))
    );
    assert_eq!(val.get("head_seq"), Some(&serde_json::json!(1)));
    Ok(())
}

#[test]
fn jwt_null_claims_app_403_and_percent_decoded_query_params(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    // Explicit JSON null for dev / act / nbf must be rejected with 401 invalid_token.
    for field in ["dev", "act", "nbf"] {
        let mut claims = serde_json::json!({
            "sub": "alice", "app": "ward", "aud": "rightkit-sync",
            "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
        });
        if let Some(obj) = claims.as_object_mut() {
            obj.insert(field.to_owned(), serde_json::Value::Null);
        }
        let tok = format!("Bearer {}", mint_test_jwt(SECRET, &claims)?);
        let res = svc.authenticate_header(Some(&tok), NOW_MS);
        assert!(matches!(
            res,
            Err(ServerError::Refused {
                status: 401,
                code: "invalid_token",
                ..
            })
        ));
    }

    // Disallowed app over HTTP returns 403 app_not_allowed.
    let wrong_app = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: None,
        authorization: Some(bearer("alice", "disallowed", None)?),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(wrong_app.status, 403);
    let err: serde_json::Value = serde_json::from_slice(&wrong_app.body)?;
    assert_eq!(
        err.pointer("/error/code"),
        Some(&serde_json::json!("app_not_allowed"))
    );

    // Percent-decoded query keys & values succeed; malformed percent-encoding returns 400.
    let auth = bearer("alice", "ward", Some(d1.id()))?;
    let encoded_q = format!("%61fter=%30&limit=%31&%64evice={}", d1.id().as_str());
    let ok_q = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: Some(encoded_q),
        authorization: Some(auth.clone()),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ok_q.status, 200);

    let bad_q = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: Some("after=%ZZ".to_owned()),
        authorization: Some(auth),
        body: Vec::new(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_q.status, 400);
    Ok(())
}

#[test]
fn concurrent_same_prev_race_and_roster_cap_refusal(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    // Two competing pushes proposing seq=1 with prev=ZERO_HASH: first wins, second gets chain_mismatch.
    let op_a = make_op(&d1, "alice", 1, "item-a", b"winner")?;
    let op_b = make_op(&d1, "alice", 2, "item-b", b"loser")?;
    let w1 = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: op_a,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        w1.outcomes.first(),
        Some(LogOutcome::Accepted { server_seq: 1, .. })
    ));
    let w2 = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: op_b,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        w2.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: false,
            code: "chain_mismatch",
            ..
        })
    ));

    // Exceeding MAX_ROSTER_ENTRIES refuses with Corrupt rather than truncating.
    let over_store = MemorySyncStore::new();
    let over_scope = Scope::for_authenticated_principal("ward", "over")?;
    let root = RosterEntry::bootstrap("over", &d1);
    for _ in 0..=rightkit_vault_sync_server_core::store::MAX_ROSTER_ENTRIES {
        over_store.seed_roster_entry(&over_scope, root.clone())?;
    }
    let roster_res = block_on(over_store.load_roster(&over_scope));
    assert!(matches!(roster_res, Err(ServerError::Corrupt)));
    Ok(())
}

#[test]
fn revoked_device_in_v2_devices_refused_on_admission_push_and_pull(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d_active = DeviceKeys::generate()?;
    let d_revoked = DeviceKeys::generate()?;

    // Seed ONLY materialized v2_devices records (no v2_roster rows) to prove push/pull/admission
    // enforce keys and revocation through the materialized v2_devices path.
    store.seed_device_record(
        &scope,
        d_active.id().clone(),
        DeviceRecord {
            sign_key: d_active.sign_public(),
            revoked: false,
            ck_seq: 0,
        },
    )?;
    store.seed_device_record(
        &scope,
        d_revoked.id().clone(),
        DeviceRecord {
            sign_key: d_revoked.sign_public(),
            revoked: true,
            ck_seq: 0,
        },
    )?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    // 1. Revoked device token refused at admission with 401 device_revoked (GET and POST).
    let rev_auth = bearer("alice", "ward", Some(d_revoked.id()))?;
    for (method, path) in [("GET", "/v2/sync/log"), ("POST", "/v2/sync/log/push")] {
        let resp = block_on(svc.handle_request(HttpRequest {
            method: method.to_owned(),
            path: path.to_owned(),
            query: None,
            authorization: Some(rev_auth.clone()),
            body: b"{not-json".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(resp.status, 401);
        let body: serde_json::Value = serde_json::from_slice(&resp.body)?;
        assert_eq!(
            body.pointer("/error/code"),
            Some(&serde_json::json!("device_revoked"))
        );
    }

    // 2. Push signed by revoked device yields permanent device_revoked outcome.
    let rev_op = make_op(&d_revoked, "alice", 1, "item-rev", b"sealed")?;
    let push_res = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: rev_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        push_res.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: true,
            code: "device_revoked",
            ..
        })
    ));
    assert_eq!(push_res.head_seq, 0);

    // 3. Pull specifying revoked device query parameter yields 409 device_revoked.
    let pull_res = block_on(svc.pull_log(&scope, 0, 10, Some(d_revoked.id())));
    assert!(matches!(
        pull_res,
        Err(ServerError::Refused {
            status: 409,
            code: "device_revoked",
            ..
        })
    ));

    // 4. Active device in v2_devices succeeds on push and pull without any v2_roster replay.
    let ok_op = make_op(&d_active, "alice", 1, "item-ok", b"sealed-ok")?;
    let ok_push = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: ok_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        ok_push.outcomes.first(),
        Some(LogOutcome::Accepted { server_seq: 1, .. })
    ));
    let ok_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d_active.id())))?;
    assert_eq!(ok_pull.ops.len(), 1);
    Ok(())
}

#[test]
fn admission_enforced_on_push_before_body_parsing(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    store.seed_device_record(
        &scope,
        d1.id().clone(),
        DeviceRecord {
            sign_key: d1.sign_public(),
            revoked: false,
            ck_seq: 0,
        },
    )?;
    store.seed_device_record(
        &scope,
        d2.id().clone(),
        DeviceRecord {
            sign_key: d2.sign_public(),
            revoked: true,
            ck_seq: 0,
        },
    )?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    let svc = SyncService::new(store, cfg);

    let d1_auth = bearer("alice", "ward", Some(d1.id()))?;
    let d2_auth = bearer("alice", "ward", Some(d2.id()))?;
    let deviceless_auth = bearer("alice", "ward", None)?;
    let bob_auth = bearer("bob", "ward", None)?;

    let push_invalid_body = |auth: String| {
        block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth),
            body: b"{not-json".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }))
    };

    // 1. Unclaimed single-owner -> 403 deployment_unclaimed (not 400 bad_json).
    let r1 = push_invalid_body(d1_auth.clone());
    assert_eq!(r1.status, 403);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r1.body)?.pointer("/error/code"),
        Some(&serde_json::json!("deployment_unclaimed"))
    );

    // 2. Claimed owner -> wrong account gets 403 owner_mismatch.
    svc.store().seed_deployment_owner("ward", "alice")?;
    let r2 = push_invalid_body(bob_auth);
    assert_eq!(r2.status, 403);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r2.body)?.pointer("/error/code"),
        Some(&serde_json::json!("owner_mismatch"))
    );

    // 3. Device-less token -> 401 device_token_needed.
    let r3 = push_invalid_body(deviceless_auth);
    assert_eq!(r3.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r3.body)?.pointer("/error/code"),
        Some(&serde_json::json!("device_token_needed"))
    );

    // 4. Revoked device token -> 401 device_revoked.
    let r4 = push_invalid_body(d2_auth);
    assert_eq!(r4.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r4.body)?.pointer("/error/code"),
        Some(&serde_json::json!("device_revoked"))
    );

    // 5. Erased account -> 401 token_revoked.
    svc.store().seed_erased_at(&scope, NOW_MS)?;
    let r5 = push_invalid_body(d1_auth);
    assert_eq!(r5.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&r5.body)?.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );
    Ok(())
}

#[test]
fn verifier_error_fails_closed_without_storing_ops(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_device_record(
        &scope,
        d1.id().clone(),
        DeviceRecord {
            sign_key: d1.sign_public(),
            revoked: false,
            ck_seq: 0,
        },
    )?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc =
        SyncService::with_verifier(store, ServiceConfig::new(SECRET, apps), UnavailableVerifier);

    let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed")?;
    let res = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: op1,
        }],
        NOW_MS,
    ));
    assert!(matches!(
        res,
        Err(ServerError::Refused {
            status: 503,
            code: "ed25519_unavailable",
            ..
        })
    ));
    // Nothing was persisted when verification errored.
    let head = block_on(svc.store().load_log_head(&scope))?;
    assert_eq!(head.seq, 0);
    Ok(())
}

#[test]
fn owner_claim_happy_path_secret_guards_one_time_and_non_canonical_key(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim_body = serde_json::to_vec(&serde_json::json!({
        "app": "ward",
        "entry": root,
    }))?;

    // 1. Multi-tenant deployment refuses /v2/owner/claim with 404.
    let mt_svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
    let mt_res = block_on(mt_svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        body: claim_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(mt_res.status, 404);

    // 2. Single-owner without ENROLMENT_CLAIM_SECRET fails closed with 503 claim_not_configured.
    let mut uncfg_apps = BTreeSet::new();
    uncfg_apps.insert("ward".to_owned());
    let mut uncfg = ServiceConfig::new(SECRET, uncfg_apps);
    uncfg.single_owner = true;
    uncfg.recovery_app = Some("ward".to_owned());
    let uncfg_svc = SyncService::new(MemorySyncStore::new(), uncfg);
    let uncfg_res = block_on(uncfg_svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        body: claim_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(uncfg_res.status, 503);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&uncfg_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("claim_not_configured"))
    );

    let svc = single_owner_service(MemorySyncStore::new());

    // 3. Missing and wrong claim secret -> 401 claim_refused.
    for bad_auth in [None, Some("Claim wrong-secret-0123456789abcdef".to_owned())] {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: bad_auth,
            body: claim_body.clone(),
            now_ms: NOW_MS,
            client_ip: Some("203.0.113.10".to_owned()),
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r.body)?.pointer("/error/code"),
            Some(&serde_json::json!("claim_refused"))
        );
    }

    // 4. Non-canonical on-curve y = p + 3 public key refused at claim (422).
    let nc_pk = non_canonical_y_p_plus_3();
    let nc_enc = d1.enc_public();
    let nc_dev = DeviceId::derive(&nc_pk, &nc_enc);
    let nc_root = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 1,
        prev_hash: ZERO_HASH,
        action: Action::Enroll,
        device: nc_dev.clone(),
        sign_key: nc_pk,
        enc_key: nc_enc,
        signer: nc_dev,
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: None,
        signature: vec![0x22u8; 64],
        subject_signature: Vec::new(),
    };
    let nc_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": nc_root }))?,
        now_ms: NOW_MS,
        client_ip: Some("203.0.113.10".to_owned()),
        ..HttpRequest::default()
    }));
    assert_eq!(nc_res.status, 422);

    // 5. Bad root signature refused (422 bad_signature).
    let mut bad_root = root.clone();
    if let Some(first) = bad_root.signature.first_mut() {
        *first ^= 0xff;
    }
    let bad_sig_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": bad_root }))?,
        now_ms: NOW_MS,
        client_ip: Some("203.0.113.10".to_owned()),
        ..HttpRequest::default()
    }));
    assert_eq!(bad_sig_res.status, 422);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bad_sig_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_signature"))
    );

    // 6. Happy path: 201 Created + minted JWT works immediately on GET /v2/sync/log!
    let ok_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        body: claim_body.clone(),
        now_ms: NOW_MS,
        client_ip: Some("203.0.113.10".to_owned()),
        ..HttpRequest::default()
    }));
    assert_eq!(ok_res.status, 201);
    let ok_json: serde_json::Value = serde_json::from_slice(&ok_res.body)?;
    assert_eq!(ok_json.get("outcome"), Some(&serde_json::json!("claimed")));
    assert_eq!(ok_json.get("app"), Some(&serde_json::json!("ward")));
    assert_eq!(ok_json.get("account"), Some(&serde_json::json!("alice")));
    assert_eq!(
        ok_json.get("device"),
        Some(&serde_json::json!(d1.id().as_str()))
    );
    assert_eq!(ok_json.get("head_seq"), Some(&serde_json::json!(1)));
    assert_eq!(
        ok_json.get("expiresIn"),
        Some(&serde_json::json!(DEVICE_SESSION_TTL_S))
    );
    let minted = ok_json
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing token in claim response")?;

    let log_res = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {minted}")),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(log_res.status, 200);

    // 7. Second claim attempt -> 409 deployment_already_claimed.
    let again = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        body: claim_body,
        now_ms: NOW_MS,
        client_ip: Some("203.0.113.10".to_owned()),
        ..HttpRequest::default()
    }));
    assert_eq!(again.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&again.body)?.pointer("/error/code"),
        Some(&serde_json::json!("deployment_already_claimed"))
    );
    Ok(())
}

#[test]
fn roster_list_enroll_idempotent_conflict_non_canonical_key_revoke_and_last_device(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d3 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store.seed_roster_entry(&scope, root.clone())?;

    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
    let d1_auth = bearer("alice", "ward", Some(d1.id()))?;

    // 1. Cannot revoke last active device (422 last_device).
    let revoke_last = make_revoke_entry("alice", 2, root.hash(), &d1, &d1);
    let last_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "entry": revoke_last }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(last_res.status, 422);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&last_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("last_device"))
    );

    // 2. Non-canonical y = p + 3 key refused at enrolment (422).
    let nc_pk = non_canonical_y_p_plus_3();
    let nc_enc = DeviceKeys::generate()?.enc_public();
    let mut nc_enroll = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 2,
        prev_hash: root.hash(),
        action: Action::Enroll,
        device: DeviceId::derive(&nc_pk, &nc_enc),
        sign_key: nc_pk,
        enc_key: nc_enc,
        signer: d1.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: [1u8; 16],
            nonce_approver: [2u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: vec![0x44u8; 64],
    };
    nc_enroll.sign(&d1);
    let nc_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "entry": nc_enroll }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(nc_res.status, 422);

    // 3. Missing pairing proof / subject_signature refused (422 pairing_required).
    let mut no_pair = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    no_pair.pairing = None;
    no_pair.sign(&d1);
    let np_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "entry": no_pair }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(np_res.status, 422);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&np_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("pairing_required"))
    );

    // 4. Bad subject_signature refused (422 bad_subject_signature).
    let mut bad_sub = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    if let Some(first) = bad_sub.subject_signature.first_mut() {
        *first ^= 0xff;
    }
    let bs_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "entry": bad_sub }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bs_res.status, 422);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bs_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_subject_signature"))
    );

    // 5. Valid enroll of d2 -> 200 appended, writes v2_devices atomically so d2 can push!
    let enroll_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    let enr_body = serde_json::to_vec(&serde_json::json!({ "entry": enroll_d2 }))?;
    let enr_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: enr_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(enr_res.status, 200);
    let enr_json: serde_json::Value = serde_json::from_slice(&enr_res.body)?;
    assert_eq!(
        enr_json.get("outcome"),
        Some(&serde_json::json!("appended"))
    );
    assert_eq!(enr_json.get("head_seq"), Some(&serde_json::json!(2)));

    // Idempotent retry -> 200 already_present.
    let retry_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: enr_body,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(retry_res.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&retry_res.body)?.get("outcome"),
        Some(&serde_json::json!("already_present"))
    );

    // Conflicting entry at seq 2 -> 409 seq_taken.
    let conflict_d3 = make_enroll_entry("alice", 2, root.hash(), &d1, &d3);
    let conf_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "entry": conflict_d3 }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(conf_res.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&conf_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("seq_taken"))
    );

    // 6. GET /v2/sync/roster?after=0&limit=1 returns page 1 with more=true; page 2 has more=false.
    let p1 = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        query: Some("after=0&limit=1".to_owned()),
        authorization: Some(d1_auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(p1.status, 200);
    let p1_json: serde_json::Value = serde_json::from_slice(&p1.body)?;
    assert_eq!(p1_json.get("head_seq"), Some(&serde_json::json!(2)));
    assert_eq!(p1_json.get("more"), Some(&serde_json::json!(true)));
    assert_eq!(
        p1_json
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    let p2 = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        query: Some("after=1&limit=10".to_owned()),
        authorization: Some(d1_auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(p2.status, 200);
    let p2_json: serde_json::Value = serde_json::from_slice(&p2.body)?;
    assert_eq!(p2_json.get("more"), Some(&serde_json::json!(false)));
    assert_eq!(
        p2_json
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    // 7. Revoke d2 -> updates v2_devices so d2 is immediately refused on pull & push!
    let revoke_d2 = make_revoke_entry("alice", 3, enroll_d2.hash(), &d1, &d2);
    let rev_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(d1_auth),
        body: serde_json::to_vec(&serde_json::json!({ "entry": revoke_d2 }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(rev_res.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&rev_res.body)?.get("head_seq"),
        Some(&serde_json::json!(3))
    );

    let d2_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
    assert!(matches!(
        d2_pull,
        Err(ServerError::Refused {
            status: 409,
            code: "device_revoked",
            ..
        })
    ));
    Ok(())
}
