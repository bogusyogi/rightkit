use super::*;

#[test]
fn sqlite_store_round_trips_push_duplicate_race_and_pull(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let dev = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &dev);
    store.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::new(
        store,
        ServiceConfig::new("secret-0123456789abcdef0123456789", apps),
    );

    let op1 = SignedOp::create(
        &dev,
        OpDraft {
            account: "alice",
            counter: 1,
            collection: "vault",
            item: "i1",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: b"sqlite-ciphertext".to_vec(),
        },
    )?;
    let op_racer = SignedOp::create(
        &dev,
        OpDraft {
            account: "alice",
            counter: 2,
            collection: "vault",
            item: "i2",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: b"racer-ciphertext".to_vec(),
        },
    )?;

    // Two competing pushes proposing seq=1 with the same prev=ZERO_HASH:
    // first wins Accepted; second hits SQL conditional-insert conflict -> ChainMismatch.
    let res1 = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: op1.clone(),
        }],
        1_700_000_000_000,
    ))?;
    assert!(matches!(
        res1.outcomes.first(),
        Some(LogOutcome::Accepted { server_seq: 1, .. })
    ));

    let res2 = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: op_racer.clone(),
        }],
        1_700_000_000_001,
    ))?;
    assert!(matches!(
        res2.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: false,
            code: "chain_mismatch",
            ..
        })
    ));
    assert_eq!(res2.head_seq, 1);

    // Direct conditional-insert conflict on SQLite store itself (simulating true TOCTOU race):
    let race_row = NewLogRow {
        seq: 1,
        op_id: op_racer.op_id.clone(),
        link: [9u8; 32],
        prev_link: ZERO_HASH,
        device: dev.id().clone(),
        size_bytes: op_racer.ciphertext.len() as u64,
        bytes_cum: op_racer.ciphertext.len() as u64,
        op_meta_json: crate::store::encode_stored_op_meta(&op_racer)?,
        ciphertext: op_racer.ciphertext.clone(),
        created_at: 1_700_000_000_002,
        erase_cutoff_ms: 1_700_000_000_000,
    };
    let direct_race = block_on(svc.store().append_log_row(&scope, &race_row))?;
    assert!(matches!(
        direct_race,
        AppendRowResult::ChainMismatch { head } if head.seq == 1 && head.link == res1.head_link
    ));

    let page = block_on(svc.pull_log(&scope, 0, 50, Some(dev.id())))?;
    assert_eq!(page.ops.len(), 1);
    assert_eq!(page.ops.first().map(|o| &o.op), Some(&op1));
    assert_eq!(page.head_seq, 1);
    assert!(!page.more);
    Ok(())
}

#[test]
fn sqlite_batched_admission_and_v2_devices_revocation_parity(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_test_jwt;
    use crate::service::HttpRequest;

    const SECRET: &str = "sqlite-test-secret-0123456789abcdef";
    const NOW_S: i64 = 1_700_000_000;
    const NOW_MS: i64 = NOW_S * 1000;

    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &d1), NOW_MS)?;
    // Enroll d2 directly in v2_devices via a roster entry, then revoke ONLY in v2_devices
    // (without adding a v2_roster revoke row) to prove push/pull/admission trust v2_devices.
    let mut enroll_d2 = RosterEntry::bootstrap("alice", &d2);
    enroll_d2.seq = 2;
    store.seed_roster_entry(&scope, &enroll_d2, NOW_MS)?;
    store.revoke_device_row(&scope, d2.id(), 3, NOW_MS)?;
    store.seed_floor(&scope, d1.id(), 0)?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    let svc = SyncService::new(store, cfg);

    let mint = |account: &str, dev: Option<&DeviceId>, iat: i64| -> Result<String> {
        let mut claims = serde_json::json!({
            "sub": account,
            "app": "ward",
            "aud": "rightkit-sync",
            "scp": "sync",
            "iat": iat,
            "exp": iat + 3600,
        });
        if let Some(d) = dev {
            if let Some(obj) = claims.as_object_mut() {
                obj.insert("dev".to_owned(), serde_json::json!(d.as_str()));
            }
        }
        Ok(format!("Bearer {}", mint_test_jwt(SECRET, &claims)?))
    };

    // 1. Single-owner unclaimed -> 403 deployment_unclaimed.
    let d1_auth = mint("alice", Some(d1.id()), NOW_S)?;
    let unclaimed = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(d1_auth.clone()),
        body: b"{}".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(unclaimed.status, 403);

    // 2. Claim deployment for ("ward", "alice"); bob gets 403 owner_mismatch.
    svc.store()
        .seed_deployment_owner("ward", "alice", d1.id(), NOW_MS)?;
    let bob_auth = mint("bob", None, NOW_S)?;
    let wrong_owner = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(bob_auth),
        body: b"{}".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(wrong_owner.status, 403);

    // 3. Device-less token refused with 401 device_token_needed once v2_devices has rows.
    let deviceless = mint("alice", None, NOW_S)?;
    let need_dev = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(deviceless),
        body: b"{}".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(need_dev.status, 401);

    // 4. Device revoked ONLY in v2_devices is refused on admission (401 device_revoked),
    //    on push (permanent device_revoked outcome), AND on pull (409 device_revoked).
    let d2_auth = mint("alice", Some(d2.id()), NOW_S)?;
    let d2_admit = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(d2_auth),
        body: b"{}".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(d2_admit.status, 401);
    let d2_err: serde_json::Value = serde_json::from_slice(&d2_admit.body)?;
    assert_eq!(
        d2_err.pointer("/error/code"),
        Some(&serde_json::json!("device_revoked"))
    );

    let d2_op = SignedOp::create(
        &d2,
        OpDraft {
            account: "alice",
            counter: 1,
            collection: "vault",
            item: "i-rev",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: b"revoked-op".to_vec(),
        },
    )?;
    let d2_push = block_on(svc.push_log(
        &scope,
        &[PushItem {
            seq: 1,
            prev_link: ZERO_HASH,
            op: d2_op,
        }],
        NOW_MS,
    ))?;
    assert!(matches!(
        d2_push.outcomes.first(),
        Some(LogOutcome::Rejected {
            permanent: true,
            code: "device_revoked",
            ..
        })
    ));

    let d2_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
    assert!(matches!(
        d2_pull,
        Err(ServerError::Refused {
            status: 409,
            code: "device_revoked",
            ..
        })
    ));

    // 5. Erased account marker in SQLite refuses tokens with iat * 1000 <= erased_at.
    svc.store().seed_erased_at(&scope, NOW_MS)?;
    let erased_push = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        query: None,
        authorization: Some(d1_auth),
        body: b"{}".to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(erased_push.status, 401);
    let erased_err: serde_json::Value = serde_json::from_slice(&erased_push.body)?;
    assert_eq!(
        erased_err.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );
    Ok(())
}

#[test]
fn sqlite_toctou_append_rejects_device_revoked_after_snapshot(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    const NOW_MS: i64 = 1_700_000_000_000;

    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let dev = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &dev), NOW_MS)?;

    // 1. Snapshot observes the device as active at head seq 0.
    let snap = block_on(store.load_log_snapshot(&scope, &[]))?;
    assert_eq!(snap.head.seq, 0);
    assert_eq!(snap.devices.get(dev.id()).map(|d| d.revoked), Some(false));

    let op = SignedOp::create(
        &dev,
        OpDraft {
            account: "alice",
            counter: 1,
            collection: "vault",
            item: "toctou-item",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: b"toctou-ciphertext".to_vec(),
        },
    )?;
    let row = NewLogRow {
        seq: 1,
        op_id: op.op_id.clone(),
        link: rightkit_vault_sync::chain_link(&ZERO_HASH, 1, &op.envelope_hash()),
        prev_link: ZERO_HASH,
        device: dev.id().clone(),
        size_bytes: u64::try_from(op.ciphertext.len())?,
        bytes_cum: u64::try_from(op.ciphertext.len())?,
        op_meta_json: crate::store::encode_stored_op_meta(&op)?,
        ciphertext: op.ciphertext.clone(),
        created_at: NOW_MS + 2,
        erase_cutoff_ms: NOW_MS,
    };

    // 2. Concurrent revocation lands in `v2_devices` AFTER `load_log_snapshot` and BEFORE `append_log_row`.
    store.revoke_device_row(&scope, dev.id(), 2, NOW_MS + 1)?;

    // 3. Atomic SQL guard (`EXISTS (... AND revoked_seq IS NULL)`) refuses the append and persists 0 rows.
    let res = block_on(store.append_log_row(&scope, &row))?;
    assert_eq!(res, AppendRowResult::DeviceRevoked);

    let head = block_on(store.load_log_head(&scope))?;
    assert_eq!(head.seq, 0);
    let page = block_on(store.read_log_page(&scope, 0, 10))?;
    assert!(page.is_empty());
    Ok(())
}

#[test]
fn sqlite_slice1_owner_claim_roster_device_session_and_rate_limits_parity(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::service::{HttpRequest, RATE_WINDOW_MS};
    use data_encoding::HEXLOWER;
    use rightkit_vault_sync::{sign_session, PairingProof, SessionChallenge};

    const SECRET: &str = "sqlite-slice1-jwt-secret-0123456789abcdef";
    const CLAIM_SECRET: &str = "sqlite-slice1-claim-secret-0123456789abcdef";
    const NOW_MS: i64 = 1_700_000_000_000;
    const ORIGIN: &str = "https://sqlite.example.com";

    let store = SqliteSyncStore::open_in_memory()?;
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    cfg.recovery_app = Some("ward".to_owned());
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    cfg.rate_limit_per_minute = 5;
    let svc = SyncService::new(store, cfg);

    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);

    // 1. Atomic SQLite owner claim: writes v2_deployment_owner + v2_roster + v2_devices.
    let claim = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.5".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(claim.status, 201);
    let claim_json: serde_json::Value = serde_json::from_slice(&claim.body)?;
    let d1_tok = claim_json
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing token")?
        .to_owned();

    // Second claim refused with 409 deployment_already_claimed.
    let claim2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.5".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(claim2.status, 409);

    // 2. Atomic SQLite roster enrol of d2 + idempotent retry + GET pagination.
    let mut enroll_d2 = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 2,
        prev_hash: root.hash(),
        action: Action::Enroll,
        device: d2.id().clone(),
        sign_key: d2.sign_public(),
        enc_key: d2.enc_public(),
        signer: d1.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: [7u8; 16],
            nonce_approver: [8u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    enroll_d2.sign(&d1);
    enroll_d2.countersign(&d2);
    let enr_body = serde_json::to_vec(&serde_json::json!({ "entry": enroll_d2 }))?;

    let enr = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(format!("Bearer {d1_tok}")),
        body: enr_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(enr.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&enr.body)?.get("outcome"),
        Some(&serde_json::json!("appended"))
    );

    let retry = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(format!("Bearer {d1_tok}")),
        body: enr_body,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(retry.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&retry.body)?.get("outcome"),
        Some(&serde_json::json!("already_present"))
    );

    let listed = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        query: Some("after=0&limit=1".to_owned()),
        authorization: Some(format!("Bearer {d1_tok}")),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(listed.status, 200);
    let listed_json: serde_json::Value = serde_json::from_slice(&listed.body)?;
    assert_eq!(listed_json.get("head_seq"), Some(&serde_json::json!(2)));
    assert_eq!(listed_json.get("more"), Some(&serde_json::json!(true)));

    // 3. SQLite device challenge + single-use session consumption for newly enrolled d2!
    let ch = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.6".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d2.id().as_str(),
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ch.status, 200);
    let ch_json: serde_json::Value = serde_json::from_slice(&ch.body)?;
    let ch_hex = ch_json
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?;
    let ch_raw: [u8; 32] = HEXLOWER
        .decode(ch_hex.as_bytes())
        .map_err(|_| "bad hex")?
        .try_into()
        .map_err(|_| "bad len")?;
    let ch_exp = ch_json
        .get("expiresAt")
        .and_then(serde_json::Value::as_u64)
        .ok_or("missing expiresAt")?;
    let sig = sign_session(
        &d2,
        "alice",
        &SessionChallenge {
            challenge: ch_raw,
            audience: ORIGIN.to_owned(),
            expires_at: ch_exp,
        },
    )?;
    let sess_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "device": d2.id().as_str(),
        "challenge": ch_hex,
        "signature": HEXLOWER.encode(&sig),
    }))?;
    let sess = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.6".to_owned()),
        body: sess_body.clone(),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(sess.status, 200);

    // Replay of single-use SQLite challenge -> 401 device_refused.
    let replay = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/device/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.6".to_owned()),
        body: sess_body,
        now_ms: NOW_MS + 1_500,
        ..HttpRequest::default()
    }));
    assert_eq!(replay.status, 401);

    // 4. SQLite authenticated rate_limits windowing (3 requests already used in this window; 2 more pass, 6th returns 429 + Retry-After, next window resets).
    for _ in 0..2 {
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {d1_tok}")),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
    }
    let limited = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {d1_tok}")),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(limited.status, 429);
    assert!(limited
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));

    let reset = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {d1_tok}")),
        now_ms: NOW_MS + RATE_WINDOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reset.status, 200);

    // 5. Expired device challenges are purged when a later challenge is issued.
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    block_on(svc.store().store_device_challenge(
        &scope,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        d1.id(),
        NOW_MS,
        NOW_MS + 10_000,
    ))?;
    block_on(svc.store().store_device_challenge(
        &scope,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        d1.id(),
        NOW_MS,
        NOW_MS + 10_000,
    ))?;
    assert_eq!(svc.store().pending_device_challenge_count()?, 2);
    // At NOW_MS + 20_000 both prior rows are expired and purged when storing the new challenge.
    block_on(svc.store().store_device_challenge(
        &scope,
        "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        d1.id(),
        NOW_MS + 20_000,
        NOW_MS + 140_000,
    ))?;
    assert_eq!(svc.store().pending_device_challenge_count()?, 1);
    Ok(())
}

#[test]
fn sqlite_concurrent_claims_allow_exactly_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::Barrier;

    let temp = TempDbDir::new("claim-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope_a = Scope::for_authenticated_principal("ward", "alice")?;
    let scope_b = Scope::for_authenticated_principal("ward", "bob")?;
    let da = DeviceKeys::generate()?;
    let db = DeviceKeys::generate()?;
    let root_a = RosterEntry::bootstrap("alice", &da);
    let root_b = RosterEntry::bootstrap("bob", &db);
    let hash_a = root_a.hash();
    let hash_b = root_b.hash();
    let json_a = serde_json::to_string(&root_a)?;
    let json_b = serde_json::to_string(&root_b)?;

    let barrier = Barrier::new(2);
    let (res_a, res_b) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier.wait();
            block_on(store_a.claim_owner(&scope_a, &root_a, &hash_a, &json_a, 1_700_000_000_000))
        });
        let t2 = s.spawn(|| {
            barrier.wait();
            block_on(store_b.claim_owner(&scope_b, &root_b, &hash_b, &json_b, 1_700_000_000_000))
        });
        (t1.join(), t2.join())
    });

    let r1 = res_a.map_err(|_| "claim thread A panicked")??;
    let r2 = res_b.map_err(|_| "claim thread B panicked")??;
    let claimed_count = [r1, r2]
        .iter()
        .filter(|&&r| r == ClaimOwnerResult::Claimed)
        .count();
    let already_count = [r1, r2]
        .iter()
        .filter(|&&r| r == ClaimOwnerResult::AlreadyClaimed)
        .count();
    assert_eq!(claimed_count, 1);
    assert_eq!(already_count, 1);
    Ok(())
}

#[test]
fn sqlite_concurrent_roster_appends_same_seq_allow_exactly_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync::PairingProof;
    use std::sync::Barrier;

    let temp = TempDbDir::new("roster-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d3 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store_a.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

    let make_enr = |sub: &DeviceKeys, nonce_byte: u8| {
        let mut e = RosterEntry {
            suite: rightkit_vault_sync::SUITE_HYBRID,
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: Action::Enroll,
            device: sub.id().clone(),
            sign_key: sub.sign_public(),
            enc_key: sub.enc_public(),
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [nonce_byte; 16],
                nonce_approver: [nonce_byte; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        e.sign(&d1);
        e.countersign(sub);
        e
    };
    let e2 = make_enr(&d2, 2);
    let e3 = make_enr(&d3, 3);
    let h2 = e2.hash();
    let h3 = e3.hash();
    let j2 = serde_json::to_string(&e2)?;
    let j3 = serde_json::to_string(&e3)?;

    let caller_guard = RosterWriteGuard::Caller(CallerGuard {
        erase_cutoff_ms: 1_700_000_000_000,
        device: Some(d1.id()),
    });
    let barrier = Barrier::new(2);
    let (res_a, res_b) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier.wait();
            block_on(store_a.append_roster_entry(
                &scope,
                caller_guard,
                &e2,
                &h2,
                &j2,
                1_700_000_000_001,
            ))
        });
        let t2 = s.spawn(|| {
            barrier.wait();
            block_on(store_b.append_roster_entry(
                &scope,
                caller_guard,
                &e3,
                &h3,
                &j3,
                1_700_000_000_001,
            ))
        });
        (t1.join(), t2.join())
    });

    let r1 = res_a.map_err(|_| "roster thread A panicked")??;
    let r2 = res_b.map_err(|_| "roster thread B panicked")??;
    let appended_count = [r1, r2]
        .iter()
        .filter(|&&r| r == AppendRosterResult::Appended)
        .count();
    let taken_count = [r1, r2]
        .iter()
        .filter(|&&r| r == AppendRosterResult::SeqTaken)
        .count();
    assert_eq!(appended_count, 1);
    assert_eq!(taken_count, 1);
    Ok(())
}

#[test]
fn sqlite_concurrent_device_challenge_consume_allows_exactly_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::Barrier;

    let temp = TempDbDir::new("challenge-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store_a.seed_roster_entry(
        &scope,
        &RosterEntry::bootstrap("alice", &d1),
        1_700_000_000_000,
    )?;
    let ch = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    block_on(store_a.store_device_challenge(
        &scope,
        ch,
        d1.id(),
        1_700_000_000_000,
        1_700_000_120_000,
    ))?;

    let barrier = Barrier::new(2);
    let (res_a, res_b) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier.wait();
            block_on(store_a.consume_device_challenge(
                &scope,
                ch,
                d1.id(),
                1_700_000_001_000,
                false,
            ))
        });
        let t2 = s.spawn(|| {
            barrier.wait();
            block_on(store_b.consume_device_challenge(
                &scope,
                ch,
                d1.id(),
                1_700_000_001_000,
                false,
            ))
        });
        (t1.join(), t2.join())
    });

    let l1 = res_a.map_err(|_| "challenge thread A panicked")??;
    let l2 = res_b.map_err(|_| "challenge thread B panicked")??;
    let winners = [l1.expires_at, l2.expires_at]
        .iter()
        .filter(|e| e.is_some())
        .count();
    let losers = [l1.expires_at, l2.expires_at]
        .iter()
        .filter(|e| e.is_none())
        .count();
    assert_eq!(winners, 1);
    assert_eq!(losers, 1);
    Ok(())
}

#[test]
fn sqlite_concurrent_checkpoints_never_regress_and_same_counter_has_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::Barrier;

    let temp = TempDbDir::new("checkpoint-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store_a.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

    let make_cp = |counter: u64, heads_byte: u8| {
        let mut cp = SignedCheckpoint {
            account: "alice".to_owned(),
            device: d1.id().clone(),
            counter,
            server_seq: 0,
            chain_link: ZERO_HASH,
            roster_seq: 1,
            roster_hash: root.hash(),
            heads_digest: [heads_byte; 32],
            signature: Vec::new(),
        };
        cp.signature = d1.sign(&cp.signing_bytes());
        cp
    };

    // 1. Two threads race with DIFFERENT checkpoints at the same counter = 1 -> exactly 1 Updated, 1 Stale.
    let cp_a = make_cp(1, 0xaa);
    let cp_b = make_cp(1, 0xbb);
    let json_a = serde_json::to_string(&cp_a)?;
    let json_b = serde_json::to_string(&cp_b)?;
    let barrier = Barrier::new(2);
    let (r_a, r_b) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier.wait();
            block_on(store_a.put_checkpoint(
                &scope,
                &cp_a,
                &json_a,
                1_700_000_000_000,
                1_700_000_000_100,
            ))
        });
        let t2 = s.spawn(|| {
            barrier.wait();
            block_on(store_b.put_checkpoint(
                &scope,
                &cp_b,
                &json_b,
                1_700_000_000_000,
                1_700_000_000_100,
            ))
        });
        (t1.join(), t2.join())
    });
    let res1 = r_a.map_err(|_| "cp thread A panicked")??;
    let res2 = r_b.map_err(|_| "cp thread B panicked")??;
    let updated = [res1, res2]
        .iter()
        .filter(|&&r| r == PutCheckpointResult::Updated)
        .count();
    let stale = [res1, res2]
        .iter()
        .filter(|&&r| r == PutCheckpointResult::Stale)
        .count();
    assert_eq!(updated, 1);
    assert_eq!(stale, 1);

    // 2. Two threads race counter = 2 vs counter = 3 -> stored counter ends at 3 (never regresses to 2).
    let cp_2 = make_cp(2, 0x22);
    let cp_3 = make_cp(3, 0x33);
    let json_2 = serde_json::to_string(&cp_2)?;
    let json_3 = serde_json::to_string(&cp_3)?;
    let barrier2 = Barrier::new(2);
    let (r2, r3) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier2.wait();
            block_on(store_a.put_checkpoint(
                &scope,
                &cp_2,
                &json_2,
                1_700_000_000_000,
                1_700_000_000_200,
            ))
        });
        let t2 = s.spawn(|| {
            barrier2.wait();
            block_on(store_b.put_checkpoint(
                &scope,
                &cp_3,
                &json_3,
                1_700_000_000_000,
                1_700_000_000_200,
            ))
        });
        (t1.join(), t2.join())
    });
    let _ = r2.map_err(|_| "cp2 thread panicked")??;
    let _ = r3.map_err(|_| "cp3 thread panicked")??;
    let prefetch = block_on(store_a.load_checkpoint_prefetch(&scope, &cp_3))?;
    let dev = prefetch.device.ok_or("missing device")?;
    assert_eq!(dev.ck_counter, 3);
    Ok(())
}

#[test]
fn sqlite_concurrent_pair_request_allows_exactly_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::Barrier;

    let temp = TempDbDir::new("pair-request-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let slot = "0123456789abcdef0123456789abcdef";
    let secret_hash = [0x55u8; 32];
    let now_ms = 1_700_000_000_000i64;
    let opened = block_on(store_a.open_pair_slot(
        &scope,
        CallerGuard {
            erase_cutoff_ms: now_ms,
            device: None,
        },
        slot,
        &secret_hash,
        now_ms,
        now_ms + 600_000,
    ))?;
    assert_eq!(
        opened,
        OpenPairSlotResult::Opened {
            expires_at: now_ms + 600_000
        }
    );

    let barrier = Barrier::new(2);
    let (r_a, r_b) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier.wait();
            block_on(store_a.post_pair_message(PostPairMessageInput {
                slot,
                role: "new",
                kind: "request",
                body: "req-a",
                now_ms: now_ms + 1_000,
                max_messages: 8,
                approver_erase_cutoff_ms: None,
            }))
        });
        let t2 = s.spawn(|| {
            barrier.wait();
            block_on(store_b.post_pair_message(PostPairMessageInput {
                slot,
                role: "new",
                kind: "request",
                body: "req-b",
                now_ms: now_ms + 1_000,
                max_messages: 8,
                approver_erase_cutoff_ms: None,
            }))
        });
        (t1.join(), t2.join())
    });
    let res1 = r_a.map_err(|_| "pair thread A panicked")??;
    let res2 = r_b.map_err(|_| "pair thread B panicked")??;
    let posted = [res1, res2]
        .iter()
        .filter(|&&r| r == PostPairMessageResult::Posted { n: 1 })
        .count();
    let conflict = [res1, res2]
        .iter()
        .filter(|&&r| r == PostPairMessageResult::RequestExists)
        .count();
    assert_eq!(posted, 1);
    assert_eq!(conflict, 1);
    Ok(())
}

#[test]
fn sqlite_slice2_checkpoints_pair_and_recovery_parity(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_device_token;
    use crate::service::{HttpRequest, PAIR_LINGER_MS, RECOVERY_CHALLENGE_TTL_MS};
    use data_encoding::HEXLOWER;
    use rightkit_vault_sync::PairingProof;
    use sha2::{Digest, Sha256};

    const SECRET: &str = "sqlite-slice2-jwt-secret-0123456789abcdef";
    const NOW_MS: i64 = 1_700_000_000_000;
    const ORIGIN: &str = "https://sqlite.example.com";

    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let rec1 = DeviceKeys::generate()?;
    let rec2 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store.seed_roster_entry(&scope, &root, NOW_MS)?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc = SyncService::new(store, cfg);
    let tok = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?;
    let auth = format!("Bearer {tok}");

    // 1. Checkpoints: POST + GET over SQLite.
    let mut cp = SignedCheckpoint {
        account: "alice".to_owned(),
        device: d1.id().clone(),
        counter: 1,
        server_seq: 0,
        chain_link: ZERO_HASH,
        roster_seq: 1,
        roster_hash: root.hash(),
        heads_digest: [0x44u8; 32],
        signature: Vec::new(),
    };
    cp.signature = d1.sign(&cp.signing_bytes());
    let cp_put = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(cp_put.status, 200);
    let cp_get = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(cp_get.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&cp_get.body)?
            .get("checkpoints")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    // 2. Pairing over SQLite: open -> request -> bundle -> linger -> expiry sweep.
    let slot = "11223344556677889900aabbccddeeff";
    let secret_bytes = [0x7au8; 16];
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
        client_ip: Some("203.0.113.10".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(open.status, 201);
    let req_msg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("203.0.113.11".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "request",
            "body": "hello-sqlite",
        }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(req_msg.status, 201);
    let bundle_msg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "bundle",
            "body": "bundle-sqlite",
        }))?,
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(bundle_msg.status, 201);
    let poll = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {secret_hex}")),
        client_ip: Some("203.0.113.11".to_owned()),
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(poll.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&poll.body)?.get("expiresAt"),
        Some(&serde_json::json!(NOW_MS + 300 + PAIR_LINGER_MS))
    );
    // Opening another slot after linger expiry sweeps the expired slot from SQLite.
    let open2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/pair/ffeeddccbbaa00998877665544332211".to_owned(),
        authorization: Some(auth.clone()),
        client_ip: Some("203.0.113.10".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
        now_ms: NOW_MS + 300 + PAIR_LINGER_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(open2.status, 201);
    assert_eq!(svc.store().pending_pair_slot_count()?, 1);

    // 3. Recovery over SQLite: register -> challenge (with purge) -> session -> bundle -> enroll.
    let reg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(auth),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec1.sign_public()),
            "meta": { "k": "v" },
            "generation": 1,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reg.status, 200);

    let lookup = HEXLOWER.encode(&[0x12u8; 32]);
    // Issue one challenge that expires, then another after TTL -> old challenge purged.
    let ch_old = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.12".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ch_old.status, 200);
    let t_ch = NOW_MS + RECOVERY_CHALLENGE_TTL_MS + 1_000;
    let ch = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.12".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
        now_ms: t_ch,
        ..HttpRequest::default()
    }));
    assert_eq!(ch.status, 200);
    assert_eq!(svc.store().pending_recovery_token_count("challenge")?, 1);
    let ch_j: serde_json::Value = serde_json::from_slice(&ch.body)?;
    let ch_hex = ch_j
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?;
    let ch_exp = ch_j
        .get("expiresAt")
        .and_then(serde_json::Value::as_i64)
        .ok_or("missing expiresAt")?;
    let msg = format!("rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}");
    let sig = rec1.sign(&rightkit_vault_sync::recovery_proof_bytes(&msg));
    let sess = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.12".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
            "challenge": ch_hex,
            "signature": HEXLOWER.encode(&sig),
        }))?,
        now_ms: t_ch + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(sess.status, 200);
    let rec_tok = serde_json::from_slice::<serde_json::Value>(&sess.body)?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing recovery token")?
        .to_owned();

    let bundle = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/recovery/bundle".to_owned(),
        authorization: Some(format!("Bearer {rec_tok}")),
        client_ip: Some("203.0.113.12".to_owned()),
        now_ms: t_ch + 2_000,
        ..HttpRequest::default()
    }));
    assert_eq!(bundle.status, 200);

    let mut enroll_d2 = RosterEntry {
        suite: rightkit_vault_sync::SUITE_HYBRID,
        account: "alice".to_owned(),
        seq: 2,
        prev_hash: root.hash(),
        action: Action::Enroll,
        device: d2.id().clone(),
        sign_key: d2.sign_public(),
        enc_key: d2.enc_public(),
        signer: d1.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: [3u8; 16],
            nonce_approver: [4u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    enroll_d2.sign(&d1);
    enroll_d2.countersign(&d2);
    let enr = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/enroll".to_owned(),
        authorization: Some(format!("Bearer {rec_tok}")),
        client_ip: Some("203.0.113.12".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "entry": enroll_d2,
            "statement": { "recovered_by": "sqlite-test" },
            "newVerifier": HEXLOWER.encode(&rec2.sign_public()),
        }))?,
        now_ms: t_ch + 3_000,
        ..HttpRequest::default()
    }));
    assert_eq!(enr.status, 201);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&enr.body)?.get("generation"),
        Some(&serde_json::json!(2))
    );
    Ok(())
}

#[test]
fn sqlite_put_checkpoint_sql_guards_refuse_revoked_regression_and_stale_counter(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

    let make_cp = |counter: u64, server_seq: u64, heads_byte: u8| {
        let mut cp = SignedCheckpoint {
            account: "alice".to_owned(),
            device: d1.id().clone(),
            counter,
            server_seq,
            chain_link: ZERO_HASH,
            roster_seq: 1,
            roster_hash: root.hash(),
            heads_digest: [heads_byte; 32],
            signature: Vec::new(),
        };
        cp.signature = d1.sign(&cp.signing_bytes());
        cp
    };

    // Initial commit at counter=2, server_seq=5 succeeds.
    let cp_init = make_cp(2, 5, 0x11);
    let init_json = serde_json::to_string(&cp_init)?;
    assert_eq!(
        block_on(store.put_checkpoint(
            &scope,
            &cp_init,
            &init_json,
            1_700_000_000_000,
            1_700_000_000_100,
        ))?,
        PutCheckpointResult::Updated
    );

    // 1. SQL guard `ck_counter < ?4`: lower counter (1 < 2) and differing equal counter (2 == 2) return Stale.
    let cp_lower = make_cp(1, 5, 0x22);
    let lower_json = serde_json::to_string(&cp_lower)?;
    assert_eq!(
        block_on(store.put_checkpoint(
            &scope,
            &cp_lower,
            &lower_json,
            1_700_000_000_000,
            1_700_000_000_200,
        ))?,
        PutCheckpointResult::Stale
    );
    let cp_fork = make_cp(2, 5, 0x33);
    let fork_json = serde_json::to_string(&cp_fork)?;
    assert_eq!(
        block_on(store.put_checkpoint(
            &scope,
            &cp_fork,
            &fork_json,
            1_700_000_000_000,
            1_700_000_000_200,
        ))?,
        PutCheckpointResult::Stale
    );

    // 2. SQL guard `ck_seq <= ?5`: higher counter (3 > 2) with regressed seq (4 < 5) returns Stale.
    let cp_reg = make_cp(3, 4, 0x44);
    let reg_json = serde_json::to_string(&cp_reg)?;
    assert_eq!(
        block_on(store.put_checkpoint(
            &scope,
            &cp_reg,
            &reg_json,
            1_700_000_000_000,
            1_700_000_000_300,
        ))?,
        PutCheckpointResult::Stale
    );

    // 3. SQL guard `revoked_seq IS NULL`: once device row is revoked, advancing counter+seq returns Stale.
    store.revoke_device_row(&scope, d1.id(), 2, 1_700_000_000_350)?;
    let cp_after_rev = make_cp(4, 6, 0x55);
    let rev_json = serde_json::to_string(&cp_after_rev)?;
    assert_eq!(
        block_on(store.put_checkpoint(
            &scope,
            &cp_after_rev,
            &rev_json,
            1_700_000_000_000,
            1_700_000_000_400,
        ))?,
        PutCheckpointResult::Stale
    );

    // Verify stored checkpoint remained at counter=2, seq=5.
    let prefetch = block_on(store.load_checkpoint_prefetch(&scope, &cp_after_rev))?;
    let dev = prefetch.device.ok_or("missing device")?;
    assert_eq!(dev.ck_counter, 2);
    assert_eq!(dev.ck_seq, 5);
    Ok(())
}

#[test]
fn sqlite_concurrent_recovery_enroll_allows_exactly_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_device_token;
    use crate::service::HttpRequest;
    use data_encoding::HEXLOWER;
    use rightkit_vault_sync::PairingProof;
    use std::sync::Barrier;

    const SECRET: &str = "sqlite-rec-enroll-race-secret-0123456789";
    const NOW_MS: i64 = 1_700_000_000_000;
    const ORIGIN: &str = "https://sqlite.example.com";

    let temp = TempDbDir::new("recovery-enroll-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let d3 = DeviceKeys::generate()?;
    let rec1 = DeviceKeys::generate()?;
    let rec_new_a = DeviceKeys::generate()?;
    let rec_new_b = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    store_a.seed_roster_entry(&scope, &root, NOW_MS)?;

    let make_svc = |s: SqliteSyncStore| {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = Some("ward".to_owned());
        SyncService::new(s, cfg)
    };
    let svc_a = make_svc(store_a);
    let svc_b = make_svc(store_b);

    // Register recovery verifier & open one recovery session.
    let tok = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?;
    let reg = block_on(svc_a.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(format!("Bearer {tok}")),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec1.sign_public()),
            "meta": { "v": 1 },
            "generation": 1,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(reg.status, 200);

    let lookup = HEXLOWER.encode(&[0x44u8; 32]);
    let ch = block_on(svc_a.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.20".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(ch.status, 200);
    let ch_j: serde_json::Value = serde_json::from_slice(&ch.body)?;
    let ch_hex = ch_j
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?;
    let ch_exp = ch_j
        .get("expiresAt")
        .and_then(serde_json::Value::as_i64)
        .ok_or("missing expiresAt")?;
    let msg = format!("rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}");
    let sig = rec1.sign(&rightkit_vault_sync::recovery_proof_bytes(&msg));
    let sess = block_on(svc_a.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/session".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.20".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
            "challenge": ch_hex,
            "signature": HEXLOWER.encode(&sig),
        }))?,
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(sess.status, 200);
    let rec_tok = serde_json::from_slice::<serde_json::Value>(&sess.body)?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing token")?
        .to_owned();

    let make_enr = |sub: &DeviceKeys, nonce_byte: u8| {
        let mut e = RosterEntry {
            suite: rightkit_vault_sync::SUITE_HYBRID,
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: Action::Enroll,
            device: sub.id().clone(),
            sign_key: sub.sign_public(),
            enc_key: sub.enc_public(),
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [nonce_byte; 16],
                nonce_approver: [nonce_byte; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        e.sign(&d1);
        e.countersign(sub);
        e
    };
    let body_a = serde_json::to_vec(&serde_json::json!({
        "entry": make_enr(&d2, 2),
        "statement": { "branch": "a" },
        "newVerifier": HEXLOWER.encode(&rec_new_a.sign_public()),
    }))?;
    let body_b = serde_json::to_vec(&serde_json::json!({
        "entry": make_enr(&d3, 3),
        "statement": { "branch": "b" },
        "newVerifier": HEXLOWER.encode(&rec_new_b.sign_public()),
    }))?;

    let barrier = Barrier::new(2);
    let (r_a, r_b) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier.wait();
            block_on(svc_a.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/enroll".to_owned(),
                authorization: Some(format!("Bearer {rec_tok}")),
                client_ip: Some("203.0.113.21".to_owned()),
                body: body_a.clone(),
                now_ms: NOW_MS + 500,
                ..HttpRequest::default()
            }))
        });
        let t2 = s.spawn(|| {
            barrier.wait();
            block_on(svc_b.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/enroll".to_owned(),
                authorization: Some(format!("Bearer {rec_tok}")),
                client_ip: Some("203.0.113.22".to_owned()),
                body: body_b.clone(),
                now_ms: NOW_MS + 500,
                ..HttpRequest::default()
            }))
        });
        (t1.join(), t2.join())
    });

    let resp1 = r_a.map_err(|_| "enroll thread A panicked")?;
    let resp2 = r_b.map_err(|_| "enroll thread B panicked")?;
    let (winner, loser) = if resp1.status == 201 {
        (&resp1, &resp2)
    } else {
        (&resp2, &resp1)
    };
    assert_eq!(winner.status, 201);
    // The loser either meets the winner's claim, or comes after it spent the session.
    let loser_json = serde_json::from_slice::<serde_json::Value>(&loser.body)?;
    let refusal = (
        loser.status,
        loser_json
            .pointer("/error/code")
            .and_then(serde_json::Value::as_str),
    );
    assert!(
        matches!(
            refusal,
            (403, Some("recovery_consumed")) | (401, Some("invalid_token"))
        ),
        "{refusal:?}"
    );
    let roster_rows: i64 =
        Connection::open(&path)?.query_row("SELECT COUNT(*) FROM v2_roster", [], |r| r.get(0))?;
    assert_eq!(roster_rows, 2);
    Ok(())
}

#[test]
fn sqlite_concurrent_recovery_challenge_allows_exactly_one_winner(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_device_token;
    use crate::service::HttpRequest;
    use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
    use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
    use p256::pkcs8::EncodePublicKey as _;
    use sha2::{Digest, Sha256};
    use std::sync::Barrier;

    const SECRET: &str = "sqlite-rec-ch-race-secret-0123456789abcd";
    const NOW_MS: i64 = 1_700_000_000_000;
    const ORIGIN: &str = "https://sqlite.example.com";

    let temp = TempDbDir::new("recovery-challenge-race")?;
    let path = temp.db_path();
    let store_a = SqliteSyncStore::open(&path)?;
    let store_b = SqliteSyncStore::open(&path)?;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let rec1 = DeviceKeys::generate()?;
    store_a.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &d1), NOW_MS)?;

    let make_svc = |s: SqliteSyncStore| {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = Some("ward".to_owned());
        SyncService::new(s, cfg)
    };
    let svc_a = make_svc(store_a);
    let svc_b = make_svc(store_b);

    let sk = SigningKey::from_slice(&[0x6bu8; 32])?;
    let spki = sk.verifying_key().to_public_key_der()?;
    let cred_id = "cred-sqlite-race-1";
    let rp_id = "vault.example.com";
    let rp_origin = "https://vault.example.com";

    let tok = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?;
    let reg = block_on(svc_a.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(format!("Bearer {tok}")),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec1.sign_public()),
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

    // 1. Two threads race on one Ed25519 recovery proof challenge -> exactly one 200 and one 401 recovery_failed.
    let lookup = HEXLOWER.encode(&[0x77u8; 32]);
    let ch = block_on(svc_a.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.30".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(ch.status, 200);
    let ch_j: serde_json::Value = serde_json::from_slice(&ch.body)?;
    let ch_hex = ch_j
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing challenge")?;
    let ch_exp = ch_j
        .get("expiresAt")
        .and_then(serde_json::Value::as_i64)
        .ok_or("missing expiresAt")?;
    let msg = format!("rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}");
    let sig = rec1.sign(&rightkit_vault_sync::recovery_proof_bytes(&msg));
    let sess_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "lookup": lookup,
        "challenge": ch_hex,
        "signature": HEXLOWER.encode(&sig),
    }))?;

    let barrier1 = Barrier::new(2);
    let (r1, r2) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier1.wait();
            block_on(svc_a.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/session".to_owned(),
                origin: ORIGIN.to_owned(),
                client_ip: Some("203.0.113.31".to_owned()),
                body: sess_body.clone(),
                now_ms: NOW_MS + 200,
                ..HttpRequest::default()
            }))
        });
        let t2 = s.spawn(|| {
            barrier1.wait();
            block_on(svc_b.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/session".to_owned(),
                origin: ORIGIN.to_owned(),
                client_ip: Some("203.0.113.32".to_owned()),
                body: sess_body.clone(),
                now_ms: NOW_MS + 200,
                ..HttpRequest::default()
            }))
        });
        (t1.join(), t2.join())
    });
    let resp1 = r1.map_err(|_| "proof thread A panicked")?;
    let resp2 = r2.map_err(|_| "proof thread B panicked")?;
    let mut st = [resp1.status, resp2.status];
    st.sort_unstable();
    assert_eq!(st, [200, 401]);

    // 2. Two threads race on one WebAuthn recovery challenge -> exactly one 200 and one 401 recovery_failed.
    let wa_ch = block_on(svc_a.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/webauthn/challenge".to_owned(),
        origin: ORIGIN.to_owned(),
        client_ip: Some("203.0.113.33".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(wa_ch.status, 200);
    let wa_hex = serde_json::from_slice::<serde_json::Value>(&wa_ch.body)?
        .get("challenge")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing wa challenge")?
        .to_owned();
    let wa_bytes = HEXLOWER.decode(wa_hex.as_bytes())?;
    let cdj = serde_json::to_vec(&serde_json::json!({
        "type": "webauthn.get",
        "challenge": BASE64URL_NOPAD.encode(&wa_bytes),
        "origin": rp_origin,
    }))?;
    let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
    let mut auth_data = Vec::with_capacity(37);
    auth_data.extend_from_slice(&rp_hash);
    auth_data.push(0x05);
    auth_data.extend_from_slice(&1u32.to_be_bytes());
    let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
    let mut signed = Vec::with_capacity(auth_data.len() + 32);
    signed.extend_from_slice(&auth_data);
    signed.extend_from_slice(&cdj_hash);
    let wa_sig: P256Sig = sk.sign(&signed);
    let raw_bytes: [u8; 64] = wa_sig
        .to_bytes()
        .as_slice()
        .try_into()
        .map_err(|_| "bad p256 sig len")?;
    let der = crate::webauthn::encode_der_p256(&raw_bytes);
    let wa_body = serde_json::to_vec(&serde_json::json!({
        "account": "alice",
        "challenge": wa_hex,
        "assertion": {
            "id": cred_id,
            "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
            "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
            "signature": BASE64URL_NOPAD.encode(&der),
        },
    }))?;

    let barrier2 = Barrier::new(2);
    let (w1, w2) = std::thread::scope(|s| {
        let t1 = s.spawn(|| {
            barrier2.wait();
            block_on(svc_a.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/webauthn/session".to_owned(),
                origin: ORIGIN.to_owned(),
                client_ip: Some("203.0.113.34".to_owned()),
                body: wa_body.clone(),
                now_ms: NOW_MS + 400,
                ..HttpRequest::default()
            }))
        });
        let t2 = s.spawn(|| {
            barrier2.wait();
            block_on(svc_b.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/webauthn/session".to_owned(),
                origin: ORIGIN.to_owned(),
                client_ip: Some("203.0.113.35".to_owned()),
                body: wa_body.clone(),
                now_ms: NOW_MS + 400,
                ..HttpRequest::default()
            }))
        });
        (t1.join(), t2.join())
    });
    let wresp1 = w1.map_err(|_| "wa thread A panicked")?;
    let wresp2 = w2.map_err(|_| "wa thread B panicked")?;
    let mut wst = [wresp1.status, wresp2.status];
    wst.sort_unstable();
    assert_eq!(wst, [200, 401]);
    Ok(())
}
