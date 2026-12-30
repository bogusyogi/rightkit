use super::*;

#[test]
fn sqlite_slice3_erase_preserves_owner_lock_and_prune_housekeeping_parity(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::blobs::FsBlobStore;
    use crate::crypto::DalekVerifier;
    use crate::service::HttpRequest;
    use crate::store::ERASE_MARKER_TTL_MS;
    use data_encoding::HEXLOWER;
    use rightkit_vault_sync::{OpDraft, OpKind, PushItem, SignedOp, ZERO_HASH};
    use sha2::{Digest, Sha256};

    const SECRET: &str = "sqlite-slice3-jwt-secret-0123456789abcdef";
    const CLAIM_SECRET: &str = "sqlite-slice3-claim-secret-0123456789abcd";
    const NOW_MS: i64 = 1_700_000_000_000;

    let temp = TempDbDir::new("slice3-erase-prune")?;
    let db_path = temp.db_path();
    let blobs_dir = temp.0.join("blobs");
    let store = SqliteSyncStore::open(&db_path)?;
    let blobs = FsBlobStore::open(&blobs_dir)?;

    let mut apps = BTreeSet::new();
    apps.insert("rightpass".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    cfg.recovery_app = Some("rightpass".to_owned());
    let svc = SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, blobs);

    let d1 = DeviceKeys::generate()?;
    let rec1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);

    // 1. Claim single-owner deployment.
    let claim = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        client_ip: Some("203.0.113.40".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "app": "rightpass",
            "entry": root,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(claim.status, 201);
    let tok = serde_json::from_slice::<serde_json::Value>(&claim.body)?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing claim token")?
        .to_owned();

    // 2. Push one log op.
    let op = SignedOp::create(
        &d1,
        OpDraft {
            account: "alice",
            counter: 1,
            collection: "vault",
            item: "s3-item",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: b"sealed-op-sqlite".to_vec(),
        },
    )?;
    let push = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/sync/log/push".to_owned(),
        authorization: Some(format!("Bearer {tok}")),
        body: serde_json::to_vec(&serde_json::json!({
            "ops": [PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op,
            }]
        }))?,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(push.status, 200);

    // 3. Upload one sealed file into FsBlobStore.
    let file_id = "0123456789abcdef0123456789abcdef";
    let payload = b"sqlite-slice3-sealed-blob".to_vec();
    let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());
    let put_file = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{file_id}"),
        authorization: Some(format!("Bearer {tok}")),
        content_length: Some(payload.len().to_string()),
        x_rightkit_sha256: Some(sha_hex),
        body: payload.clone(),
        now_ms: NOW_MS + 200,
        ..HttpRequest::default()
    }));
    assert_eq!(put_file.status, 200);
    let get_file = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{file_id}"),
        authorization: Some(format!("Bearer {tok}")),
        now_ms: NOW_MS + 250,
        ..HttpRequest::default()
    }));
    assert_eq!(get_file.status, 200);
    assert_eq!(get_file.body, payload);

    // 4. Open a pairing slot + post one message + register recovery + issue a recovery challenge.
    let slot = "0123456789abcdef0123456789abcdef";
    let pair_secret_bytes = [0x42u8; 16];
    let pair_secret_hex = HEXLOWER.encode(&pair_secret_bytes);
    let pair_secret_hash_hex = HEXLOWER.encode(Sha256::digest(pair_secret_bytes).as_slice());
    let open_pair = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}"),
        authorization: Some(format!("Bearer {tok}")),
        client_ip: Some("203.0.113.41".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({ "secretHash": pair_secret_hash_hex }))?,
        now_ms: NOW_MS + 300,
        ..HttpRequest::default()
    }));
    assert_eq!(open_pair.status, 201);
    let post_pair = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(format!("Pair {pair_secret_hex}")),
        client_ip: Some("203.0.113.42".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "request",
            "body": "opaque",
        }))?,
        now_ms: NOW_MS + 350,
        ..HttpRequest::default()
    }));
    assert_eq!(post_pair.status, 201);
    let reg = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/register".to_owned(),
        authorization: Some(format!("Bearer {tok}")),
        body: serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(&rec1.sign_public()),
            "meta": { "v": 1 },
            "generation": 1,
        }))?,
        now_ms: NOW_MS + 400,
        ..HttpRequest::default()
    }));
    assert_eq!(reg.status, 200);
    let rec_ch = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        client_ip: Some("203.0.113.43".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": HEXLOWER.encode(&[0x55u8; 32]),
        }))?,
        now_ms: NOW_MS + 450,
        ..HttpRequest::default()
    }));
    assert_eq!(rec_ch.status, 200);

    // 5. Erase account via DELETE /v1/sync/account.
    let erase = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(format!("Bearer {tok}")),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(erase.status, 200);
    let erase_json: serde_json::Value = serde_json::from_slice(&erase.body)?;
    assert_eq!(
        erase_json
            .pointer("/erased/log_ops")
            .and_then(serde_json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        erase_json
            .pointer("/erased/blobs")
            .and_then(serde_json::Value::as_u64),
        Some(1)
    );

    // Verify all account tables are empty in SQLite, erased_accounts has 1 row,
    // and v2_deployment_owner STILL has 1 row (locked!).
    let conn = Connection::open(&db_path)?;
    for table in [
        "v2_log",
        "v2_roster",
        "v2_devices",
        "v2_pair_slots",
        "v2_pair_messages",
        "v2_recovery",
        "v2_recovery_tokens",
        "rate_limits",
    ] {
        let count: i64 =
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
        assert_eq!(count, 0, "expected {table} to be empty after erase");
    }
    let erased_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM erased_accounts", [], |r| r.get(0))?;
    assert_eq!(erased_rows, 1);
    let owner_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM v2_deployment_owner", [], |r| r.get(0))?;
    assert_eq!(owner_rows, 1);

    // Old token is refused as revoked.
    let after_log = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {tok}")),
        now_ms: NOW_MS + 2_000,
        ..HttpRequest::default()
    }));
    assert_eq!(after_log.status, 401);
    let after_log_j: serde_json::Value = serde_json::from_slice(&after_log.body)?;
    assert_eq!(
        after_log_j
            .pointer("/error/code")
            .and_then(serde_json::Value::as_str),
        Some("token_revoked")
    );

    // Single-owner claim remains locked after erase!
    let d2 = DeviceKeys::generate()?;
    let root2 = RosterEntry::bootstrap("bob", &d2);
    let reclaim = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        client_ip: Some("203.0.113.44".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "app": "rightpass",
            "entry": root2,
        }))?,
        now_ms: NOW_MS + 2_500,
        ..HttpRequest::default()
    }));
    assert_eq!(reclaim.status, 409);
    let reclaim_j: serde_json::Value = serde_json::from_slice(&reclaim.body)?;
    assert_eq!(
        reclaim_j
            .pointer("/error/code")
            .and_then(serde_json::Value::as_str),
        Some("deployment_already_claimed")
    );

    // 6. Verify prune_housekeeping removes expired rows across all 6 tables while preserving live rows.
    let prune_now = NOW_MS + 10 * 86_400_000;
    let old_hour = prune_now - 2 * 3_600_000;
    let fresh_hour = prune_now - 60_000;
    let old_erase = prune_now - ERASE_MARKER_TTL_MS - 1_000;
    let fresh_erase = prune_now - 60_000;

    conn.execute(
        "INSERT INTO rate_limits (app, account_id, window_start, count) VALUES ('ward', 'old', ?1, 1), ('ward', 'live', ?2, 1)",
        params![old_hour, fresh_hour],
    )?;
    conn.execute(
        "INSERT INTO erased_accounts (app, account_id, erased_at) VALUES ('ward', 'old', ?1), ('ward', 'live', ?2)",
        params![old_erase, fresh_erase],
    )?;
    conn.execute(
        "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at)
         VALUES ('slot_old', 'ward', 'a', 'aa', ?1, ?2), ('slot_live', 'ward', 'a', 'bb', ?1, ?3)",
        params![old_hour, prune_now - 1_000, prune_now + 60_000],
    )?;
    conn.execute(
        "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
         VALUES ('slot_old', 1, 'new', 'request', 'x', ?1), ('slot_live', 1, 'new', 'request', 'y', ?1)",
        params![old_hour],
    )?;
    conn.execute(
        "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
         VALUES ('tok_old', 'device', 'ward', 'a', '', 0, ?1, ?2), ('tok_live', 'device', 'ward', 'a', '', 0, ?1, ?3)",
        params![old_hour, prune_now - 1_000, prune_now + 60_000],
    )?;
    conn.execute(
        "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
         VALUES ('pair_ip', 'old_ip', ?1, 1, 0, 0),
                ('pair_ip', 'live_ip', ?2, 1, 0, 0),
                ('rec_lock', 'ward|old_rec', 0, ?3, 3, 0),
                ('rec_lock', 'ward|live_rec', 0, ?4, 1, 0)",
        params![old_hour, fresh_hour, prune_now - 2 * 86_400_000, fresh_hour],
    )?;

    let report = block_on(svc.prune_housekeeping(prune_now))?;
    // The refused read after the erase counted one request; the other is the seeded old row.
    assert_eq!(report.rate_windows, 2);
    // 'alice' from step 5 (at NOW_MS+1000, >7d ago) + 'old' -> 2 expired markers pruned; 'live' survives.
    assert_eq!(report.erase_markers, 2);
    assert_eq!(report.pair_slots, 1);
    assert_eq!(report.recovery_tokens, 1);
    // All old throttle rows (including step 1/4/5 old IP rows plus old_ip and old_rec) pruned; only live_ip and live_rec survive!
    assert!(report.throttle_rows >= 2);

    let live_rl: i64 = conn.query_row("SELECT COUNT(*) FROM rate_limits", [], |r| r.get(0))?;
    let live_er: i64 = conn.query_row("SELECT COUNT(*) FROM erased_accounts", [], |r| r.get(0))?;
    let live_pm: i64 = conn.query_row("SELECT COUNT(*) FROM v2_pair_messages", [], |r| r.get(0))?;
    let live_ps: i64 = conn.query_row("SELECT COUNT(*) FROM v2_pair_slots", [], |r| r.get(0))?;
    let live_rt: i64 =
        conn.query_row("SELECT COUNT(*) FROM v2_recovery_tokens", [], |r| r.get(0))?;
    let live_th: i64 = conn.query_row("SELECT COUNT(*) FROM v2_throttle", [], |r| r.get(0))?;
    assert_eq!(live_rl, 1);
    assert_eq!(live_er, 1);
    assert_eq!(live_pm, 1);
    assert_eq!(live_ps, 1);
    assert_eq!(live_rt, 1);
    assert_eq!(live_th, 2);
    Ok(())
}

#[test]
fn sqlite_slice3_atomic_guards_half_done_erase_and_concurrent_fs_blob_conflicts(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::{mint_device_token, mint_test_jwt};
    use crate::blobs::FsBlobStore;
    use crate::crypto::DalekVerifier;
    use crate::service::{HttpRequest, RouteHeaders};
    use data_encoding::HEXLOWER;
    use sha2::{Digest, Sha256};
    use std::sync::{Arc, Barrier};

    const SECRET: &str = "sqlite-s3-guards-jwt-secret-0123456789ab";
    const NOW_MS: i64 = 1_700_000_000_000;

    let temp = TempDbDir::new("slice3-guards-races")?;
    let db_path = temp.db_path();
    let blobs_dir = temp.0.join("blobs");
    let store = SqliteSyncStore::open(&db_path)?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let rec_key = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let mut enr_d2 = RosterEntry {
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
        pairing: Some(rightkit_vault_sync::PairingProof {
            nonce_new: [3u8; 16],
            nonce_approver: [4u8; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    enr_d2.sign(&d1);
    enr_d2.countersign(&d2);
    store.seed_roster_entry(&scope, &root, NOW_MS)?;
    store.seed_roster_entry(&scope, &enr_d2, NOW_MS)?;

    let make_svc = |s: SqliteSyncStore| -> Result<_> {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = Some("ward".to_owned());
        Ok(SyncService::with_verifier_and_blobs(
            s,
            cfg,
            DalekVerifier,
            FsBlobStore::open(&blobs_dir)?,
        ))
    };
    let svc = make_svc(store)?;
    let d1_auth = format!(
        "Bearer {}",
        mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?
    );
    let d2_auth = format!(
        "Bearer {}",
        mint_device_token(SECRET, "ward", "alice", d2.id(), NOW_MS / 1000)?
    );

    // 1. Concurrent same-file_id uploads with different bodies over real FsBlobStore + SQLite:
    //    never overwrites; exactly one 200 and one 409 file_exists; GET matches winner bytes.
    let svc_a = make_svc(SqliteSyncStore::open(&db_path)?)?;
    let svc_b = make_svc(SqliteSyncStore::open(&db_path)?)?;
    let body_a = b"sqlite-fs-concurrent-body-alpha".to_vec();
    let body_b = b"sqlite-fs-concurrent-body-bravo!".to_vec();
    let sha_a = HEXLOWER.encode(Sha256::digest(&body_a).as_slice());
    let sha_b = HEXLOWER.encode(Sha256::digest(&body_b).as_slice());
    let file_id = "0123456789abcdef0123456789abcdef";
    let barrier = Arc::new(Barrier::new(2));
    let (r_a, r_b) = std::thread::scope(|s| {
        let b1 = Arc::clone(&barrier);
        let auth1 = d1_auth.clone();
        let p1 = body_a.clone();
        let t1 = s.spawn(move || {
            b1.wait();
            block_on(svc_a.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/files/{file_id}"),
                authorization: Some(auth1),
                content_length: Some(p1.len().to_string()),
                x_rightkit_sha256: Some(sha_a),
                body: p1,
                now_ms: NOW_MS + 100,
                ..HttpRequest::default()
            }))
        });
        let b2 = Arc::clone(&barrier);
        let auth2 = d1_auth.clone();
        let p2 = body_b.clone();
        let t2 = s.spawn(move || {
            b2.wait();
            block_on(svc_b.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/files/{file_id}"),
                authorization: Some(auth2),
                content_length: Some(p2.len().to_string()),
                x_rightkit_sha256: Some(sha_b),
                body: p2,
                now_ms: NOW_MS + 100,
                ..HttpRequest::default()
            }))
        });
        (t1.join(), t2.join())
    });
    let resp_a = r_a.map_err(|_| "file race thread A panicked")?;
    let resp_b = r_b.map_err(|_| "file race thread B panicked")?;
    let mut statuses = [resp_a.status, resp_b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
    let loser = if resp_a.status == 409 {
        &resp_a
    } else {
        &resp_b
    };
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&loser.body)?.pointer("/error/code"),
        Some(&serde_json::json!("file_exists"))
    );
    let winner_body = if resp_a.status == 200 {
        &body_a
    } else {
        &body_b
    };
    let fetched = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{file_id}"),
        authorization: Some(d1_auth.clone()),
        now_ms: NOW_MS + 150,
        ..HttpRequest::default()
    }));
    assert_eq!(fetched.status, 200);
    assert_eq!(&fetched.body, winner_body);

    // 2. Atomic SQL guards on POST /v2/pair/{slot} and POST /v2/recovery/register:
    //    (a) Device revoked between admit and execute -> 401 device_revoked, 0 rows written.
    let adm_pair_rev = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/pair/11111111111111111111111111111111",
        RouteHeaders {
            authorization: Some(&d2_auth),
            client_ip: Some("203.0.113.80"),
            ..RouteHeaders::default()
        },
        NOW_MS + 200,
    ))?;
    let adm_rec_rev = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/recovery/register",
        RouteHeaders {
            authorization: Some(&d2_auth),
            ..RouteHeaders::default()
        },
        NOW_MS + 200,
    ))?;
    svc.store()
        .revoke_device_row(&scope, d2.id(), 3, NOW_MS + 210)?;

    let pair_body = serde_json::to_vec(&serde_json::json!({
        "secretHash": HEXLOWER.encode([0x77u8; 32].as_slice()),
    }))?;
    let rec_body = serde_json::to_vec(&serde_json::json!({
        "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
        "meta": { "v": 1 },
        "generation": 1,
    }))?;
    assert!(matches!(
        block_on(svc.execute_route(
            adm_pair_rev,
            None,
            "https://api.example.com",
            &pair_body,
            NOW_MS + 220,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "device_revoked",
            ..
        })
    ));
    assert!(matches!(
        block_on(svc.execute_route(
            adm_rec_rev,
            None,
            "https://api.example.com",
            &rec_body,
            NOW_MS + 220,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "device_revoked",
            ..
        })
    ));

    //    (b) Account erased between admit and execute -> 401 token_revoked, 0 rows written.
    let adm_pair_er = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/pair/22222222222222222222222222222222",
        RouteHeaders {
            authorization: Some(&d1_auth),
            client_ip: Some("203.0.113.81"),
            ..RouteHeaders::default()
        },
        NOW_MS + 300,
    ))?;
    let adm_rec_er = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/recovery/register",
        RouteHeaders {
            authorization: Some(&d1_auth),
            ..RouteHeaders::default()
        },
        NOW_MS + 300,
    ))?;
    // Also simulates half-done erase (sets erased_accounts + erase_pending without finishing).
    let _ = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 310))?;

    assert!(matches!(
        block_on(svc.execute_route(
            adm_pair_er,
            None,
            "https://api.example.com",
            &pair_body,
            NOW_MS + 320,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    assert!(matches!(
        block_on(svc.execute_route(
            adm_rec_er,
            None,
            "https://api.example.com",
            &rec_body,
            NOW_MS + 320,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));

    let conn = Connection::open(&db_path)?;
    let pair_count: i64 = conn.query_row("SELECT COUNT(*) FROM v2_pair_slots", [], |r| r.get(0))?;
    let rec_count: i64 = conn.query_row("SELECT COUNT(*) FROM v2_recovery", [], |r| r.get(0))?;
    assert_eq!(pair_count, 0);
    assert_eq!(rec_count, 0);

    // 3. Half-done erase in SQLite blocks brand-new token (iat > erased_at) with 409 erase_in_progress,
    //    survives prune_housekeeping, and clears ONLY when DELETE /v1/sync/account retry finishes.
    let _ = block_on(svc.prune_housekeeping(NOW_MS + 10 * 86_400_000))?;
    let pending_after_prune: i64 = conn.query_row(
        "SELECT COUNT(*) FROM v2_throttle WHERE scope = 'erase_pending'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(pending_after_prune, 1);

    let fresh_iat = (NOW_MS + 5_000) / 1000;
    let fresh_jwt = mint_test_jwt(
        SECRET,
        &serde_json::json!({
            "sub": "alice",
            "app": "ward",
            "aud": "rightkit-sync",
            "scp": "sync",
            "dev": d1.id().as_str(),
            "iat": fresh_iat,
            "exp": fresh_iat + 3600,
        }),
    )?;
    let blocked = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {fresh_jwt}")),
        now_ms: NOW_MS + 5_500,
        ..HttpRequest::default()
    }));
    assert_eq!(blocked.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&blocked.body)?.pointer("/error/code"),
        Some(&serde_json::json!("erase_in_progress"))
    );

    let retry = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(d1_auth),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 6_000,
        ..HttpRequest::default()
    }));
    assert_eq!(retry.status, 200);
    let pending_after_finish: i64 = conn.query_row(
        "SELECT COUNT(*) FROM v2_throttle WHERE scope = 'erase_pending'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(pending_after_finish, 0);
    Ok(())
}

#[test]
fn sqlite_roster_bootstrap_racing_erase_and_external_clock_skew_refused_atomically(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_test_jwt;
    use crate::service::{HttpRequest, RouteHeaders, ServiceConfig, SyncService};
    use std::collections::BTreeSet;

    const SECRET: &str = "sqlite-bootstrap-skew-secret-0123456789";
    const NOW_MS: i64 = 1_700_000_000_000;
    const NOW_S: i64 = 1_700_000_000;

    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc = SyncService::new(store, cfg);

    // Externally minted deviceless token with +45s clock skew (within CLOCK_SKEW_S = 60s).
    let skewed_iat = NOW_S + 45;
    let skewed_jwt = mint_test_jwt(
        SECRET,
        &serde_json::json!({
            "sub": "alice",
            "app": "ward",
            "aud": "rightkit-sync",
            "scp": "sync",
            "iat": skewed_iat,
            "exp": skewed_iat + 3600,
        }),
    )?;
    let skewed_auth = format!("Bearer {skewed_jwt}");

    // Admit POST /v2/sync/roster (seq 1 bootstrap) BEFORE erase lands at NOW_MS.
    let admitted_boot = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/sync/roster",
        RouteHeaders {
            authorization: Some(&skewed_auth),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;

    // Account erase completes at NOW_MS (erased_at = NOW_MS, which is >= skewed_iat*1000 - 60_000!).
    let erase_gen = block_on(svc.store().mark_account_erased(&scope, NOW_MS))?;
    block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;

    // 1. Atomic SQL guard inside `append_roster_entry` refuses bootstrap -> 401 token_revoked, 0 rows written!
    let d1 = DeviceKeys::generate()?;
    let root_body = serde_json::to_vec(&serde_json::json!({
        "entry": RosterEntry::bootstrap("alice", &d1),
    }))?;
    let boot_res = block_on(svc.execute_route(
        admitted_boot,
        None,
        "https://api.example.com",
        &root_body,
        NOW_MS + 1_000,
    ));
    assert!(matches!(
        boot_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    let conn = svc.store().lock_conn()?;
    let roster_count: i64 = conn.query_row("SELECT COUNT(*) FROM v2_roster", [], |r| r.get(0))?;
    let device_count: i64 = conn.query_row("SELECT COUNT(*) FROM v2_devices", [], |r| r.get(0))?;
    drop(conn);
    assert_eq!(roster_count, 0);
    assert_eq!(device_count, 0);

    // 2. SQLite admission also refuses the skewed backend token with 401 token_revoked.
    let adm = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(skewed_auth),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(adm.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&adm.body)?.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );
    Ok(())
}

#[test]
fn sqlite_concurrent_erases_generation_token_prevents_early_clear(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    const NOW_MS: i64 = 1_700_000_000_000;

    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;

    // Two overlapping erases bump the generation token on the same `v2_throttle` PK row.
    let gen1 = block_on(store.mark_account_erased(&scope, NOW_MS + 100))?;
    let gen2 = block_on(store.mark_account_erased(&scope, NOW_MS + 200))?;
    assert_eq!(gen1, 1);
    assert_eq!(gen2, 2);

    // Earlier finisher (`gen1`) MUST NOT delete Erase 2's `erase_pending` marker.
    block_on(store.clear_erase_pending(&scope, gen1))?;
    let state_mid = block_on(store.load_erase_state(&scope))?;
    assert!(state_mid.erase_pending);
    assert_eq!(state_mid.erased_at, Some(NOW_MS + 200));

    // Newer finisher (`gen2`) clears the marker cleanly.
    block_on(store.clear_erase_pending(&scope, gen2))?;
    let state_end = block_on(store.load_erase_state(&scope))?;
    assert!(!state_end.erase_pending);
    assert_eq!(state_end.erased_at, Some(NOW_MS + 200));
    Ok(())
}

#[test]
fn sqlite_opens_and_reads_existing_ts_migrations_0001_to_0005_database(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_device_token;
    use crate::service::{HttpRequest, ServiceConfig, SyncService};
    use data_encoding::HEXLOWER;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;

    const SECRET: &str = "ts-migration-compat-secret-0123456789abcdef";
    const CLAIM_SECRET: &str = "ts-migration-claim-secret-0123456789abcdef";
    const NOW_MS: i64 = 1_700_000_000_000;
    const NOW_S: i64 = 1_700_000_000;

    let migrations_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rightkit-vault-sync-worker/migrations");
    let migration_files = [
        "0001_init.sql",
        "0002_erase_and_compaction.sql",
        "0003_account_log.sql",
        "0004_pair_and_recovery.sql",
        "0005_single_owner_claim.sql",
    ];

    let temp = TempDbDir::new("ts-migrations-compat")?;
    let db_path = temp.db_path();

    let d1 = DeviceKeys::generate()?;
    let rec_key = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let root_json = serde_json::to_string(&root)?;
    let root_hash_hex = encode_hash_hex(&root.hash());
    let zero_hex = encode_hash_hex(&ZERO_HASH);
    let sign_key_hex = encode_hash_hex(&d1.sign_public());

    let op1 = SignedOp::create(
        &d1,
        OpDraft {
            account: "alice",
            counter: 1,
            collection: "vault",
            item: "ts-item-1",
            parents: Vec::new(),
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: b"ts-migrated-ciphertext".to_vec(),
        },
    )?;
    let link1 = rightkit_vault_sync::chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
    let link1_hex = encode_hash_hex(&link1);
    let op1_meta = crate::store::encode_stored_op_meta(&op1)?;

    let mut cp1 = SignedCheckpoint {
        account: "alice".to_owned(),
        device: d1.id().clone(),
        counter: 1,
        server_seq: 1,
        chain_link: link1,
        roster_seq: 1,
        roster_hash: root.hash(),
        heads_digest: [0x77u8; 32],
        signature: Vec::new(),
    };
    cp1.signature = d1.sign(&cp1.signing_bytes());
    let cp1_json = serde_json::to_string(&cp1)?;

    let slot = "0123456789abcdef0123456789abcdef";
    let secret_bytes = [0x42u8; 16];
    let secret_hash: [u8; 32] = Sha256::digest(secret_bytes.as_slice()).into();
    let secret_hash_hex = HEXLOWER.encode(secret_hash.as_slice());

    let rec_token = "ts_migrated_recovery_session_token_0123456789";
    let rec_token_hash: [u8; 32] =
        Sha256::digest(format!("rightpass-recovery-session|{rec_token}").as_bytes()).into();
    let rec_token_hash_hex = HEXLOWER.encode(rec_token_hash.as_slice());

    // 1. Build a TS-migrated SQLite database from raw 0001..0005 SQL files and seed all 11 tables.
    {
        let raw_conn = Connection::open(&db_path)?;
        for file in migration_files {
            let sql = std::fs::read_to_string(migrations_dir.join(file))?;
            raw_conn.execute_batch(&sql)?;
        }
        raw_conn.execute(
            "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
             VALUES (1, 'rightpass', 'alice', ?1, ?2)",
            params![d1.id().as_str(), NOW_MS - 500],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
             VALUES ('rightpass', 'alice', 1, ?1, ?2, 'Enroll', ?3, ?3, 0, ?4, ?5)",
            params![root_hash_hex, zero_hex, d1.id().as_str(), root_json, NOW_MS - 500],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq, ck_counter, ck_seq, ck_body, ck_at)
             VALUES ('rightpass', 'alice', ?1, ?2, 1, 1, 1, ?3, ?4)",
            params![d1.id().as_str(), sign_key_hex, cp1_json, NOW_MS - 200],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
             VALUES ('rightpass', 'alice', 1, ?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8)",
            params![
                op1.op_id,
                link1_hex,
                zero_hex,
                d1.id().as_str(),
                i64::try_from(op1.ciphertext.len())?,
                op1_meta,
                op1.ciphertext.as_slice(),
                NOW_MS - 300,
            ],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at, next_n, has_request)
             VALUES (?1, 'rightpass', 'alice', ?2, ?3, ?4, 2, 1)",
            params![slot, secret_hash_hex, NOW_MS - 100, NOW_MS + 300_000],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
             VALUES (?1, 1, 'new', 'request', 'ts-sealed-pair-request', ?2)",
            params![slot, NOW_MS - 50],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_recovery (app, account_id, verifier, generation, state, meta, statements, webauthn, updated_at)
             VALUES ('rightpass', 'alice', ?1, 2, 'active', '{\"kdf\":\"argon2id\"}', '[]', '[]', ?2)",
            params![encode_hash_hex(&rec_key.sign_public()), NOW_MS - 100],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             VALUES (?1, 'session', 'rightpass', 'alice', '', 2, ?2, ?3)",
            params![rec_token_hash_hex, NOW_MS - 50, NOW_MS + 600_000],
        )?;
        raw_conn.execute(
            "INSERT INTO erased_accounts (app, account_id, erased_at)
             VALUES ('rightpass', 'former-user', ?1)",
            params![NOW_MS - 1_000],
        )?;
        let rate_window = (NOW_MS / 60_000) * 60_000;
        raw_conn.execute(
            "INSERT INTO rate_limits (app, account_id, window_start, count)
             VALUES ('rightpass', 'alice', ?1, 5)",
            params![rate_window],
        )?;
        raw_conn.execute(
            "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
             VALUES ('ip_device', 'ts-ip-key', ?1, 3, 0, 0)",
            params![rate_window],
        )?;
    }

    // 2. Open the TS-migrated DB with Rust `SqliteSyncStore::open` (zero errors, zero data loss).
    let store = SqliteSyncStore::open(&db_path)?;
    let alice_scope = Scope::for_authenticated_principal("rightpass", "alice")?;
    let former_scope = Scope::for_authenticated_principal("rightpass", "former-user")?;

    let mut apps = BTreeSet::new();
    apps.insert("rightpass".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    cfg.recovery_app = Some("rightpass".to_owned());
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    let svc = SyncService::new(store, cfg);
    let auth = format!(
        "Bearer {}",
        mint_device_token(SECRET, "rightpass", "alice", d1.id(), NOW_S)?
    );

    // Verify v2_deployment_owner is honored and claim is locked.
    assert_eq!(
        block_on(svc.store().load_deployment_owner())?,
        Some(("rightpass".to_owned(), "alice".to_owned()))
    );
    let d_other = DeviceKeys::generate()?;
    let claim_resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        authorization: Some(format!("Claim {CLAIM_SECRET}")),
        client_ip: Some("198.51.100.10".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "app": "rightpass",
            "entry": RosterEntry::bootstrap("mallory", &d_other),
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(claim_resp.status, 409);

    // Verify v2_roster is readable.
    let roster_resp = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/roster".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(roster_resp.status, 200);
    let roster_json: serde_json::Value = serde_json::from_slice(&roster_resp.body)?;
    assert_eq!(roster_json.get("head_seq"), Some(&serde_json::json!(1)));

    // Verify v2_log + v2_devices checkpoint floor are readable.
    let log_resp = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        query: Some(format!("after=0&limit=10&device={}", d1.id().as_str())),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(log_resp.status, 200);
    let log_json: serde_json::Value = serde_json::from_slice(&log_resp.body)?;
    assert_eq!(log_json.get("head_seq"), Some(&serde_json::json!(1)));
    assert_eq!(log_json.get("floor"), Some(&serde_json::json!(1)));
    assert_eq!(
        log_json.pointer("/ops/0/op/item"),
        Some(&serde_json::json!("ts-item-1"))
    );

    // Verify v2_devices checkpoint body is readable.
    let cp_resp = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/checkpoints".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(cp_resp.status, 200);
    let cp_json: serde_json::Value = serde_json::from_slice(&cp_resp.body)?;
    assert_eq!(
        cp_json.pointer("/checkpoints/0/counter"),
        Some(&serde_json::json!(1))
    );

    // Verify v2_pair_slots + v2_pair_messages are readable.
    let pair_resp = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/pair/{slot}/messages"),
        authorization: Some(auth),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(pair_resp.status, 200);
    let pair_json: serde_json::Value = serde_json::from_slice(&pair_resp.body)?;
    assert_eq!(
        pair_json.pointer("/messages/0/body"),
        Some(&serde_json::json!("ts-sealed-pair-request"))
    );

    // Verify v2_recovery + v2_recovery_tokens are readable.
    let bundle_resp = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/recovery/bundle".to_owned(),
        authorization: Some(format!("Bearer {rec_token}")),
        client_ip: Some("198.51.100.10".to_owned()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bundle_resp.status, 200);
    let bundle_json: serde_json::Value = serde_json::from_slice(&bundle_resp.body)?;
    assert_eq!(bundle_json.get("generation"), Some(&serde_json::json!(2)));
    assert_eq!(
        bundle_json.pointer("/meta/kdf"),
        Some(&serde_json::json!("argon2id"))
    );

    // Verify erased_accounts, rate_limits, and v2_throttle rows were preserved and active.
    assert_eq!(
        block_on(svc.store().load_erased_at(&former_scope))?,
        Some(NOW_MS - 1_000)
    );
    let rate_window = (NOW_MS / 60_000) * 60_000;
    let snap = block_on(svc.store().load_admission_snapshot(
        &alice_scope,
        Some(d1.id()),
        true,
        rate_window,
        1,
    ))?;
    // 5 seeded + 4 authenticated requests above + 1 here = 10.
    assert_eq!(snap.rate_count, 10);
    assert_eq!(
        block_on(
            svc.store()
                .bump_throttle("ip_device", "ts-ip-key", rate_window)
        )?,
        4
    );
    svc.store().flush()?;
    Ok(())
}

#[test]
fn log_safe_point_waits_for_every_active_device(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let keys = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &keys), 0)?;
    let svc = SyncService::new(store, ServiceConfig::new("s", BTreeSet::new()));
    assert_eq!(block_on(svc.log_safe_point(&scope))?, 0);
    svc.store().seed_floor(&scope, keys.id(), 7)?;
    assert_eq!(block_on(svc.log_safe_point(&scope))?, 7);
    Ok(())
}

#[test]
fn reserving_again_keeps_a_committed_file_in_sqlite(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = SqliteSyncStore::open_in_memory()?;
    crate::ledger::testkit::assert_reserving_keeps_a_committed_file(store.file_ledger())?;
    Ok(())
}

#[test]
fn reservation_expiry_and_tombstones_in_sqlite(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = SqliteSyncStore::open_in_memory()?;
    crate::ledger::testkit::assert_reservation_keeps_expiry_and_tombstone_blocks_backfill(
        store.file_ledger(),
    )?;
    Ok(())
}

#[test]
fn interrupted_ttl_upload_preserves_expiration_across_reopen_and_reconcile(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::auth::mint_device_token;
    use crate::blobs::{BlobStore as _, FsBlobStore, PutBlobResult};
    use crate::crypto::DalekVerifier;
    use crate::service::HttpRequest;
    use sha2::{Digest as _, Sha256};

    const SECRET: &str = "secret-0123456789abcdef0123456789";
    let temp = TempDbDir::new("ttl-reconcile")?;
    let db_path = temp.db_path();
    let blob_dir = temp.0.join("blobs");
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let dev = DeviceKeys::generate()?;
    let id = "000000000000000000000000000000aa";
    let key = format!("ward/alice/v2-files/{id}");
    let body = b"ephemeral-sealed-attachment".to_vec();
    let sha: [u8; 32] = Sha256::digest(&body).into();
    let t0: i64 = 1_700_000_000_000;
    let ttl_ms: i64 = 10_000_000;
    let expires_at = t0 + ttl_ms;

    let make_config = || {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.file_class_ttl_ms.insert("ephemeral".to_owned(), ttl_ms);
        cfg
    };

    // 1. Reserve with TTL class and write the blob, then stop BEFORE `commit_file`.
    {
        let store = SqliteSyncStore::open(db_path.clone())?;
        store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &dev), t0)?;
        let blobs = FsBlobStore::open(blob_dir.clone())?;
        let cfg = make_config();
        let reservation = LedgerFile {
            app: "ward".to_owned(),
            account: "alice".to_owned(),
            id: id.to_owned(),
            size: u64::try_from(body.len())?,
            sha256: Some(data_encoding::HEXLOWER.encode(&sha)),
            committed: false,
            at: t0,
            expires_at: Some(expires_at),
        };
        assert!(block_on(store.file_ledger().reserve(
            &reservation,
            FileCaps {
                bytes: cfg.file_cap_bytes,
                files: cfg.file_cap_count,
            },
        ))?);
        let put = block_on(blobs.put_if_absent(
            &key,
            body.clone(),
            u64::try_from(body.len())?,
            &sha,
            t0,
        ))?;
        assert_eq!(put, PutBlobResult::Stored);
    }

    // 2. Reopen SQLite + FsBlobStore and run scheduled reconciliation after the 1-hour
    //    reservation timeout (before the file's TTL deadline).
    let store = SqliteSyncStore::open(db_path)?;
    let blobs = FsBlobStore::open(blob_dir)?;
    let svc = SyncService::with_verifier_and_blobs(store, make_config(), DalekVerifier, blobs);

    let after_stale = t0 + 3_600_001;
    block_on(svc.run_scheduled(after_stale))?;
    let committed = block_on(svc.store().file_ledger().find(&scope, id))?
        .ok_or("reconciled file missing from ledger")?;
    assert!(committed.committed);
    assert_eq!(committed.expires_at, Some(expires_at));

    let live_token = mint_device_token(SECRET, "ward", "alice", dev.id(), after_stale / 1000)?;
    let live_auth = format!("Bearer {live_token}");

    // Before deadline: file is listed.
    let list_live = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/files".to_owned(),
        authorization: Some(live_auth),
        now_ms: after_stale,
        ..HttpRequest::default()
    }));
    assert_eq!(list_live.status, 200);
    let live_json: serde_json::Value = serde_json::from_slice(&list_live.body)?;
    assert_eq!(
        live_json
            .get("files")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len),
        1
    );

    // 3. Advance past deadline: file is excluded from listings and downloads, then swept.
    let after_expiry = expires_at + 1;
    let expired_token = mint_device_token(SECRET, "ward", "alice", dev.id(), after_expiry / 1000)?;
    let expired_auth = format!("Bearer {expired_token}");
    let list_expired = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/files".to_owned(),
        authorization: Some(expired_auth.clone()),
        now_ms: after_expiry,
        ..HttpRequest::default()
    }));
    assert_eq!(list_expired.status, 200);
    let expired_json: serde_json::Value = serde_json::from_slice(&list_expired.body)?;
    assert_eq!(
        expired_json
            .get("files")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len),
        0
    );

    let get_expired = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{id}"),
        authorization: Some(expired_auth),
        now_ms: after_expiry,
        ..HttpRequest::default()
    }));
    assert_eq!(get_expired.status, 404);

    block_on(svc.run_scheduled(after_expiry))?;
    assert!(block_on(svc.blobs().head(&key))?.is_none());
    assert!(block_on(svc.store().file_ledger().find(&scope, id))?.is_none());
    Ok(())
}

#[test]
fn file_reservations_cap_commit_once_and_free_what_nobody_finished(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = SqliteSyncStore::open_in_memory()?;
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let ledger = store.file_ledger();
    let caps = FileCaps {
        bytes: 100,
        files: 10,
    };
    let file = |id: &str| LedgerFile {
        app: "ward".to_owned(),
        account: "alice".to_owned(),
        id: id.to_owned(),
        size: 60,
        sha256: Some(id.to_owned()),
        committed: true,
        at: 1_000,
        expires_at: None,
    };
    assert!(block_on(ledger.reserve(&file("a"), caps))?);
    assert!(block_on(ledger.reserve(&file("a"), caps))?);
    assert!(!block_on(ledger.reserve(&file("b"), caps))?);
    assert!(block_on(ledger.page(&scope, "", 2_000, 10))?.is_empty());

    assert_eq!(block_on(ledger.due(2_000, 2_000, 10))?.len(), 1);
    block_on(ledger.remove(&scope, &["a".to_owned()]))?;
    assert!(block_on(ledger.reserve(&file("b"), caps))?);

    let expiring = LedgerFile {
        expires_at: Some(5_000),
        ..file("b")
    };
    assert!(block_on(ledger.commit(&expiring))?);
    assert!(block_on(ledger.commit(&file("b")))?);
    assert_eq!(block_on(ledger.page(&scope, "", 4_000, 10))?.len(), 1);
    assert!(block_on(ledger.page(&scope, "", 5_000, 10))?.is_empty());
    assert_eq!(block_on(ledger.due(0, 5_000, 10))?.len(), 1);
    Ok(())
}

#[test]
fn a_log_of_100_000_records_reopens_and_reads_in_bounded_pages(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    const RECORDS: u64 = 100_000;
    const PAGE: usize = 500;
    let temp = TempDbDir::new("large-log")?;
    let path = temp.db_path();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let keys = DeviceKeys::generate()?;
    {
        let store = SqliteSyncStore::open(path.clone())?;
        store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &keys), 0)?;
        let op = SignedOp::create(
            &keys,
            OpDraft {
                account: "alice",
                counter: 1,
                collection: "c",
                item: "i",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: vec![7; 512],
            },
        )?;
        let mut meta = serde_json::to_value(&op)?;
        if let Some(fields) = meta.as_object_mut() {
            fields.remove("ciphertext");
        }
        let meta = meta.to_string();
        let mut conn = store.lock_conn()?;
        let tx = conn.transaction()?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
                 VALUES ('ward', 'alice', ?1, ?2, ?3, ?3, ?4, 512, ?1 * 512, ?5, ?6, 0)",
            )?;
            for seq in 1..=RECORDS {
                insert.execute(params![
                    i64::try_from(seq)?,
                    format!("op-{seq}"),
                    "0".repeat(64),
                    keys.id().as_str(),
                    meta,
                    op.ciphertext
                ])?;
            }
        }
        tx.commit()?;
    }
    let store = SqliteSyncStore::open(path)?;
    assert_eq!(block_on(store.load_log_head(&scope))?.seq, RECORDS);
    let mut after = 0;
    loop {
        let page = block_on(store.read_log_page(&scope, after, PAGE))?;
        assert!(page.len() <= PAGE);
        let Some(last) = page.last() else { break };
        after = last.seq;
    }
    assert_eq!(after, RECORDS);
    assert_eq!(block_on(store.load_log_head(&scope))?.seq, RECORDS);
    Ok(())
}

#[test]
fn sqlite_refuses_newer_schema_user_version() -> core::result::Result<(), Box<dyn std::error::Error>>
{
    let temp = TempDbDir::new("newer-schema-version")?;
    let db_path = temp.db_path();
    {
        let raw = Connection::open(&db_path)?;
        raw.execute_batch("PRAGMA user_version = 99;")?;
    }
    let bytes_before = std::fs::read(&db_path)?;
    let err = match SqliteSyncStore::open(&db_path) {
        Ok(_) => return Err("expected newer schema version to be refused".into()),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(msg.contains("99"), "expected version 99 in error: {msg}");
    assert!(
        msg.contains(&SQLITE_SCHEMA_VERSION.to_string()),
        "expected supported version in error: {msg}"
    );
    // Opening a newer schema DB MUST leave the file untouched (no WAL mode switch, no sidecars).
    let bytes_after = std::fs::read(&db_path)?;
    assert_eq!(bytes_before, bytes_after);
    assert!(!db_path.with_extension("sqlite-wal").exists());
    assert!(!db_path.with_extension("sqlite-shm").exists());
    Ok(())
}

#[test]
fn simultaneous_first_requests_migrate_once_and_share_one_jwt_secret(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use crate::migrations::{
        is_unique_constraint_error, run_migrations_once, MigrationBatchExecutor,
        CREATE_MIGRATIONS_TABLE_SQL,
    };
    use std::collections::BTreeSet;
    use std::sync::{Arc, Barrier};

    struct SqliteBatchExecutor {
        conn: Mutex<Connection>,
    }

    #[async_trait(?Send)]
    impl MigrationBatchExecutor for SqliteBatchExecutor {
        async fn ensure_tracking_table(&self) -> Result<()> {
            let conn = self
                .conn
                .lock()
                .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
            conn.execute_batch(CREATE_MIGRATIONS_TABLE_SQL)
                .map_err(|e| ServerError::Storage(e.to_string()))
        }

        async fn adopt_wrangler_migrations(&self, now_ms: i64) -> Result<()> {
            let conn = self
                .conn
                .lock()
                .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
            let has_wrangler: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'd1_migrations'",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if has_wrangler > 0 {
                conn.execute(
                    "INSERT OR IGNORE INTO _rk_migrations (id, applied_at)
                     SELECT name, ?1 FROM d1_migrations",
                    params![now_ms],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
            Ok(())
        }

        async fn applied_migrations(&self) -> Result<BTreeSet<String>> {
            let conn = self
                .conn
                .lock()
                .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare("SELECT id FROM _rk_migrations")
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let mut out = BTreeSet::new();
            for r in rows {
                out.insert(r.map_err(|e| ServerError::Storage(e.to_string()))?);
            }
            Ok(out)
        }

        async fn apply_migration_batch(
            &self,
            id: &str,
            statements: &[String],
            now_ms: i64,
        ) -> Result<bool> {
            let mut conn = self
                .conn
                .lock()
                .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if let Err(err) = tx.execute(
                "INSERT INTO _rk_migrations (id, applied_at) VALUES (?1, ?2)",
                params![id, now_ms],
            ) {
                let msg = err.to_string();
                let _ = tx.rollback();
                if is_unique_constraint_error(&msg) {
                    return Ok(false);
                }
                return Err(ServerError::Storage(msg));
            }
            for stmt in statements {
                if let Err(err) = tx.execute_batch(stmt) {
                    let _ = tx.rollback();
                    return Err(ServerError::Storage(format!("migration {id}: {err}")));
                }
            }
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            Ok(true)
        }
    }

    let migrations_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rightkit-vault-sync-worker/migrations");
    let migration_files: Vec<(String, String)> = [
        "0001_init.sql",
        "0002_erase_and_compaction.sql",
        "0003_account_log.sql",
        "0004_pair_and_recovery.sql",
        "0005_single_owner_claim.sql",
        "0006_file_ledger.sql",
        "0007_deployment_secrets.sql",
        "0008_file_tombstones.sql",
    ]
    .iter()
    .map(
        |name| -> core::result::Result<(String, String), Box<dyn std::error::Error>> {
            let sql = std::fs::read_to_string(migrations_dir.join(name))?;
            Ok(((*name).to_owned(), sql))
        },
    )
    .collect::<core::result::Result<_, _>>()?;

    let temp = TempDbDir::new("simultaneous-first-requests")?;
    let db_path = temp.db_path();
    {
        let conn = Connection::open(&db_path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode = WAL;")?;
    }

    let barrier = Arc::new(Barrier::new(2));
    let run_first_request = |candidate: String, now_ms: i64| {
        let path = db_path.clone();
        let migs = migration_files.clone();
        let b = Arc::clone(&barrier);
        std::thread::spawn(move || -> core::result::Result<(usize, String), String> {
            let conn = Connection::open(&path).map_err(|e| e.to_string())?;
            conn.busy_timeout(std::time::Duration::from_secs(5))
                .map_err(|e| e.to_string())?;
            let exec = SqliteBatchExecutor {
                conn: Mutex::new(conn),
            };
            let pairs: Vec<(&str, &str)> =
                migs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

            // Synchronize both threads right before their first-start migration + secret bootstrap.
            b.wait();
            let applied_by_me =
                block_on(run_migrations_once(&exec, &pairs, now_ms)).map_err(|e| e.to_string())?;

            let conn = exec.conn.lock().map_err(|_| "lock poisoned".to_owned())?;
            conn.execute(
                "INSERT INTO v2_deployment_secrets (singleton, jwt_secret, created_at)
                 VALUES (1, ?1, ?2)
                 ON CONFLICT (singleton) DO NOTHING",
                params![candidate, now_ms],
            )
            .map_err(|e| e.to_string())?;
            let secret: String = conn
                .query_row(
                    "SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            Ok((applied_by_me, secret))
        })
    };

    let cand_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
    let cand_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned();
    let t1 = run_first_request(cand_a.clone(), 1_700_000_000_001);
    let t2 = run_first_request(cand_b.clone(), 1_700_000_000_002);

    let (applied_a, sec_a) = t1.join().map_err(|_| "thread 1 panicked")??;
    let (applied_b, sec_b) = t2.join().map_err(|_| "thread 2 panicked")??;

    // Across both simultaneous first requests, each of the 8 migrations ran strictly ONCE.
    assert_eq!(applied_a + applied_b, 8);
    // Both simultaneous first requests converged on the exact same single winning secret.
    assert_eq!(sec_a, sec_b);
    assert!(sec_a == cand_a || sec_a == cand_b);

    let verify_conn = Connection::open(&db_path)?;
    let mig_count: i64 =
        verify_conn.query_row("SELECT COUNT(*) FROM _rk_migrations", [], |r| r.get(0))?;
    assert_eq!(mig_count, 8);
    let secret_count: i64 =
        verify_conn.query_row("SELECT COUNT(*) FROM v2_deployment_secrets", [], |r| {
            r.get(0)
        })?;
    assert_eq!(secret_count, 1);

    // Verify Wrangler `d1_migrations` takeover adopts existing IDs and only runs remaining ones.
    let wrangler_temp = TempDbDir::new("wrangler-takeover")?;
    let wrangler_path = wrangler_temp.db_path();
    {
        let conn = Connection::open(&wrangler_path)?;
        conn.execute_batch(
            "CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE, applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP);",
        )?;
        for (name, sql) in migration_files.iter().take(6) {
            conn.execute_batch(sql)?;
            conn.execute(
                "INSERT INTO d1_migrations (name) VALUES (?1)",
                params![name],
            )?;
        }
        let exec = SqliteBatchExecutor {
            conn: Mutex::new(conn),
        };
        let pairs: Vec<(&str, &str)> = migration_files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let newly_applied = block_on(run_migrations_once(&exec, &pairs, 1_700_000_000_010))?;
        assert_eq!(
            newly_applied, 2,
            "only 0007_deployment_secrets.sql and 0008_file_tombstones.sql should run after wrangler takeover"
        );
    }

    let store = SqliteSyncStore::open(&db_path)?;
    let loaded = block_on(store.load_or_create_jwt_secret(
        "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        1_700_000_000_003,
    ))?;
    assert_eq!(loaded, sec_a);
    Ok(())
}
