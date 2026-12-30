use crate::support::*;
use async_trait::async_trait;
use data_encoding::HEXLOWER;
use rightkit_vault_sync::{
    DeviceId, DeviceKeys, Hash, PushItem, RosterEntry, SignedCheckpoint, ZERO_HASH,
};
use rightkit_vault_sync_server_core::auth::mint_test_jwt;
use rightkit_vault_sync_server_core::service::*;
use rightkit_vault_sync_server_core::*;
use sha2::Digest as _;
use sha2::Sha256;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

#[test]
fn files_cross_account_isolation_and_bad_file_cut_short_and_wrong_hash(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    let store = MemorySyncStore::new();
    let alice_scope = Scope::for_authenticated_principal("ward", "alice")?;
    let bob_scope = Scope::for_authenticated_principal("ward", "bob")?;
    let da = DeviceKeys::generate()?;
    let db = DeviceKeys::generate()?;
    store.seed_roster_entry(&alice_scope, RosterEntry::bootstrap("alice", &da))?;
    store.seed_roster_entry(&bob_scope, RosterEntry::bootstrap("bob", &db))?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::with_verifier_and_blobs(
        store,
        ServiceConfig::new(SECRET, apps),
        DalekVerifier,
        MemoryBlobStore::new(),
    );
    let auth_a = bearer("alice", "ward", Some(da.id()))?;
    let auth_b = bearer("bob", "ward", Some(db.id()))?;
    let shared_id = "0123456789abcdef0123456789abcdef";

    // Alice uploads her sealed file.
    let body_a = b"alice-private-sealed-attachment".to_vec();
    let sha_a = HEXLOWER.encode(Sha256::digest(&body_a).as_slice());
    let up_a = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{shared_id}"),
        authorization: Some(auth_a.clone()),
        content_length: Some(body_a.len().to_string()),
        x_rightkit_sha256: Some(sha_a),
        body: body_a.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(up_a.status, 200);

    // Bob cannot read Alice's file under the identical file_id.
    let bob_get = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{shared_id}"),
        authorization: Some(auth_b.clone()),
        now_ms: NOW_MS + 10,
        ..HttpRequest::default()
    }));
    assert_eq!(bob_get.status, 404);

    // Bob uploads his own bytes under the identical file_id (isolated namespace, never overwrites Alice).
    let body_b = b"bob-independent-blob".to_vec();
    let sha_b = HEXLOWER.encode(Sha256::digest(&body_b).as_slice());
    let up_b = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{shared_id}"),
        authorization: Some(auth_b.clone()),
        content_length: Some(body_b.len().to_string()),
        x_rightkit_sha256: Some(sha_b),
        body: body_b,
        now_ms: NOW_MS + 20,
        ..HttpRequest::default()
    }));
    assert_eq!(up_b.status, 200);

    // Bob deletes the shared_id -> Alice's file is completely unaffected.
    let del_b = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/files/delete".to_owned(),
        authorization: Some(auth_b),
        body: serde_json::to_vec(&serde_json::json!({ "ids": [shared_id] }))?,
        now_ms: NOW_MS + 30,
        ..HttpRequest::default()
    }));
    assert_eq!(del_b.status, 200);
    let alice_get = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: format!("/v2/files/{shared_id}"),
        authorization: Some(auth_a.clone()),
        now_ms: NOW_MS + 40,
        ..HttpRequest::default()
    }));
    assert_eq!(alice_get.status, 200);
    assert_eq!(alice_get.body, body_a);

    // Cut-short body (declared length 20, only 10 bytes delivered) -> 400 bad_file, nothing stored.
    let cut_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let short_body = b"ten-bytes!".to_vec();
    let short_sha = HEXLOWER.encode(Sha256::digest(&short_body).as_slice());
    let cut_resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{cut_id}"),
        authorization: Some(auth_a.clone()),
        content_length: Some("20".to_owned()),
        x_rightkit_sha256: Some(short_sha),
        body: short_body.clone(),
        now_ms: NOW_MS + 50,
        ..HttpRequest::default()
    }));
    assert_eq!(cut_resp.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&cut_resp.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_file"))
    );
    assert_eq!(
        block_on(svc.blobs().head(&format!("ward/alice/v2-files/{cut_id}")))?,
        None
    );

    // Wrong-hash body -> 400 bad_file, nothing stored.
    let bad_hash_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let bad_hash_resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{bad_hash_id}"),
        authorization: Some(auth_a),
        content_length: Some(short_body.len().to_string()),
        x_rightkit_sha256: Some(HEXLOWER.encode([0x33u8; 32].as_slice())),
        body: short_body,
        now_ms: NOW_MS + 60,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_hash_resp.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bad_hash_resp.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_file"))
    );
    assert_eq!(
        block_on(
            svc.blobs()
                .head(&format!("ward/alice/v2-files/{bad_hash_id}"))
        )?,
        None
    );
    Ok(())
}

#[test]
fn upload_racing_erase_deletes_blob_and_returns_token_revoked(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::{BlobHead, BlobListPage, MemoryBlobStore};
    use std::sync::Arc;

    /// Simulates an erase completing right during `put_if_absent` (after admission passed).
    struct EraseDuringPutBlobs {
        inner: MemoryBlobStore,
        store: Arc<MemorySyncStore>,
        scope: Scope,
        erase_at_ms: i64,
    }

    #[async_trait(?Send)]
    impl BlobStore for EraseDuringPutBlobs {
        type PutSource = Vec<u8>;
        async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
            self.inner.head(key).await
        }
        async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
            self.inner.get(key).await
        }
        async fn put_if_absent(
            &self,
            key: &str,
            source: Vec<u8>,
            declared_size: u64,
            sha256: &[u8; 32],
            now_ms: i64,
        ) -> Result<PutBlobResult> {
            let res = self
                .inner
                .put_if_absent(key, source, declared_size, sha256, now_ms)
                .await?;
            // Erase races in immediately after the blob lands.
            let _ = self
                .store
                .mark_account_erased(&self.scope, self.erase_at_ms)
                .await?;
            Ok(res)
        }
        async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
            self.inner.delete_keys(keys).await
        }
        async fn list_prefix(
            &self,
            prefix: &str,
            limit: usize,
            cursor: Option<&str>,
        ) -> Result<BlobListPage> {
            self.inner.list_prefix(prefix, limit, cursor).await
        }
    }

    let shared_store = Arc::new(MemorySyncStore::new());
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    shared_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

    let blobs = EraseDuringPutBlobs {
        inner: MemoryBlobStore::new(),
        store: Arc::clone(&shared_store),
        scope: scope.clone(),
        erase_at_ms: NOW_MS + 50,
    };
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::with_verifier_and_blobs(
        SharedMemoryStore(shared_store),
        ServiceConfig::new(SECRET, apps),
        DalekVerifier,
        blobs,
    );
    let auth = bearer("alice", "ward", Some(d1.id()))?;
    let payload = b"racing-upload-payload".to_vec();
    let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());

    let resp = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/files/0123456789abcdef0123456789abcdef".to_owned(),
        authorization: Some(auth),
        content_length: Some(payload.len().to_string()),
        x_rightkit_sha256: Some(sha_hex),
        body: payload,
        now_ms: NOW_MS + 100,
        ..HttpRequest::default()
    }));
    assert_eq!(resp.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&resp.body)?.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );
    // The just-written blob MUST have been deleted so 0 orphan blobs remain.
    let left = block_on(svc.blobs().list_prefix("ward/alice/", 100, None))?;
    assert!(left.objects.is_empty());
    Ok(())
}

#[test]
fn half_done_erase_blocks_new_tokens_until_retry_completes(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc =
        SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());
    let d1_auth = bearer("alice", "ward", Some(d1.id()))?;

    // Upload one blob before erase starts.
    let payload = b"leftover-blob".to_vec();
    let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());
    let up = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/files/0123456789abcdef0123456789abcdef".to_owned(),
        authorization: Some(d1_auth.clone()),
        content_length: Some(payload.len().to_string()),
        x_rightkit_sha256: Some(sha_hex),
        body: payload,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(up.status, 200);

    // Simulate a half-done erase: step 1 marked erased + erase_pending, then worker crashed.
    let _ = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 1_000))?;

    // Brand-new token issued AFTER erased_at is STILL blocked with 409 erase_in_progress!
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
    let fresh_auth = format!("Bearer {fresh_jwt}");
    let blocked = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(fresh_auth),
        now_ms: NOW_MS + 5_500,
        ..HttpRequest::default()
    }));
    assert_eq!(blocked.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&blocked.body)?.pointer("/error/code"),
        Some(&serde_json::json!("erase_in_progress"))
    );

    // Retrying DELETE /v1/sync/account completes the remaining cleanup and clears erase_pending.
    let retry = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(d1_auth),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 6_000,
        ..HttpRequest::default()
    }));
    assert_eq!(retry.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&retry.body)?.pointer("/erased/blobs"),
        Some(&serde_json::json!(1))
    );
    assert!(!block_on(svc.store().load_erase_state(&scope))?.erase_pending);
    assert!(block_on(svc.blobs().list_prefix("ward/alice/", 100, None))?
        .objects
        .is_empty());

    // After completion, a fresh non-device token issued past the 60s skew window after retry_now succeeds.
    let post_iat =
        (NOW_MS + 6_000) / 1000 + rightkit_vault_sync_server_core::auth::CLOCK_SKEW_S + 2;
    let post_jwt = mint_test_jwt(
        SECRET,
        &serde_json::json!({
            "sub": "alice",
            "app": "ward",
            "aud": "rightkit-sync",
            "scp": "sync",
            "iat": post_iat,
            "exp": post_iat + 3600,
        }),
    )?;
    let after = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {post_jwt}")),
        now_ms: post_iat * 1000 + 500,
        ..HttpRequest::default()
    }));
    assert_eq!(after.status, 200);
    Ok(())
}

#[test]
fn pair_open_and_recovery_register_atomic_guards_refuse_erased_and_revoked_caller(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let d2 = DeviceKeys::generate()?;
    let rec_key = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
    store.seed_roster_entry(&scope, root)?;
    store.seed_roster_entry(&scope, enr_d2.clone())?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc = SyncService::new(store, cfg);
    let d1_auth = bearer("alice", "ward", Some(d1.id()))?;
    let d2_auth = bearer("alice", "ward", Some(d2.id()))?;

    // 1. Admit BOTH routes for d2 while d2 is active, then revoke d2 before execute_route.
    let admitted_pair_rev = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/pair/0123456789abcdef0123456789abcdef",
        RouteHeaders {
            authorization: Some(&d2_auth),
            client_ip: Some("198.51.100.70"),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;
    let admitted_rec_rev = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/recovery/register",
        RouteHeaders {
            authorization: Some(&d2_auth),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;
    let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
    svc.store().seed_roster_entry(&scope, rev_d2)?;

    let pair_body = serde_json::to_vec(&serde_json::json!({
        "secretHash": HEXLOWER.encode([0x44u8; 32].as_slice()),
    }))?;
    let rec_body = serde_json::to_vec(&serde_json::json!({
        "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
        "meta": { "v": 1 },
        "generation": 1,
    }))?;
    let pair_rev_res = block_on(svc.execute_route(
        admitted_pair_rev,
        None,
        "https://api.example.com",
        &pair_body,
        NOW_MS + 10,
    ));
    assert!(matches!(
        pair_rev_res,
        Err(ServerError::Refused {
            status: 401,
            code: "device_revoked",
            ..
        })
    ));
    let rec_rev_res = block_on(svc.execute_route(
        admitted_rec_rev,
        None,
        "https://api.example.com",
        &rec_body,
        NOW_MS + 10,
    ));
    assert!(matches!(
        rec_rev_res,
        Err(ServerError::Refused {
            status: 401,
            code: "device_revoked",
            ..
        })
    ));
    assert_eq!(svc.store().pending_pair_slot_count()?, 0);
    assert_eq!(block_on(svc.store().load_recovery_row(&scope))?, None);

    // 2. Admit BOTH routes for active d1, then erase account before execute_route -> 401 token_revoked, 0 rows written.
    let admitted_pair_er = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/pair/abcdef0123456789abcdef0123456789",
        RouteHeaders {
            authorization: Some(&d1_auth),
            client_ip: Some("198.51.100.71"),
            ..RouteHeaders::default()
        },
        NOW_MS + 20,
    ))?;
    let admitted_rec_er = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/recovery/register",
        RouteHeaders {
            authorization: Some(&d1_auth),
            ..RouteHeaders::default()
        },
        NOW_MS + 20,
    ))?;
    let _ = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 30))?;

    let pair_er_res = block_on(svc.execute_route(
        admitted_pair_er,
        None,
        "https://api.example.com",
        &pair_body,
        NOW_MS + 40,
    ));
    assert!(matches!(
        pair_er_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    let rec_er_res = block_on(svc.execute_route(
        admitted_rec_er,
        None,
        "https://api.example.com",
        &rec_body,
        NOW_MS + 40,
    ));
    assert!(matches!(
        rec_er_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    assert_eq!(svc.store().pending_pair_slot_count()?, 0);
    assert_eq!(block_on(svc.store().load_recovery_row(&scope))?, None);
    Ok(())
}

#[test]
fn roster_bootstrap_and_account_writes_admitted_before_erase_refuse_atomically(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    // 1. Bootstrap (`seq == 1`) with deviceless token admitted BEFORE erase, then erased -> 401 token_revoked, 0 roster/device rows!
    let deviceless_auth = bearer("alice", "ward", None)?;
    let admitted_boot = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/sync/roster",
        RouteHeaders {
            authorization: Some(&deviceless_auth),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;
    let erase_gen = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 10))?;
    block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;

    let boot_body = serde_json::to_vec(&serde_json::json!({ "entry": root }))?;
    let boot_res = block_on(svc.execute_route(
        admitted_boot,
        None,
        "https://api.example.com",
        &boot_body,
        NOW_MS + 20,
    ));
    assert!(matches!(
        boot_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    assert!(block_on(svc.store().load_roster(&scope))?.is_none());
    assert!(!block_on(svc.store().has_any_device(&scope))?);

    // 2. Push log, put checkpoint, and approver post pair message admitted before erase -> 401 token_revoked!
    let store2 = MemorySyncStore::new();
    let scope2 = Scope::for_authenticated_principal("ward", "bob")?;
    let db = DeviceKeys::generate()?;
    let root_b = RosterEntry::bootstrap("bob", &db);
    store2.seed_roster_entry(&scope2, root_b.clone())?;
    let svc2 = test_service(store2, DEFAULT_STORAGE_CAP_BYTES);
    let bob_auth = bearer("bob", "ward", Some(db.id()))?;

    // Open a pair slot while bob is active so we can admit an approver message before erase.
    let slot = "0123456789abcdef0123456789abcdef";
    let open_resp = block_on(svc2.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/pair/{slot}"),
        authorization: Some(bob_auth.clone()),
        client_ip: Some("198.51.100.80".to_owned()),
        body: serde_json::to_vec(&serde_json::json!({
            "secretHash": HEXLOWER.encode([0x55u8; 32].as_slice()),
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(open_resp.status, 201);

    let admitted_push = block_on(svc2.admit_route_with_headers(
        "POST",
        "/v2/sync/log/push",
        RouteHeaders {
            authorization: Some(&bob_auth),
            ..RouteHeaders::default()
        },
        NOW_MS + 10,
    ))?;
    let admitted_cp = block_on(svc2.admit_route_with_headers(
        "POST",
        "/v2/sync/checkpoints",
        RouteHeaders {
            authorization: Some(&bob_auth),
            ..RouteHeaders::default()
        },
        NOW_MS + 10,
    ))?;
    let admitted_msg = block_on(svc2.admit_route_with_headers(
        "POST",
        &format!("/v2/pair/{slot}/messages"),
        RouteHeaders {
            authorization: Some(&bob_auth),
            client_ip: Some("198.51.100.80"),
            ..RouteHeaders::default()
        },
        NOW_MS + 10,
    ))?;

    let _ = block_on(svc2.store().mark_account_erased(&scope2, NOW_MS + 20))?;

    let op = make_op(&db, "bob", 1, "i1", b"hello")?;
    let push_body = serde_json::to_vec(&serde_json::json!({
        "ops": [PushItem { seq: 1, prev_link: ZERO_HASH, op }],
    }))?;
    let push_res = block_on(svc2.execute_route(
        admitted_push,
        None,
        "https://api.example.com",
        &push_body,
        NOW_MS + 30,
    ));
    assert!(matches!(
        push_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    assert_eq!(block_on(svc2.store().load_log_head(&scope2))?.seq, 0);

    let cp = make_signed_checkpoint(&db, "bob", 1, (0, ZERO_HASH), (1, root_b.hash()), ZERO_HASH);
    let cp_body = serde_json::to_vec(&serde_json::json!({ "checkpoint": cp }))?;
    let cp_res = block_on(svc2.execute_route(
        admitted_cp,
        None,
        "https://api.example.com",
        &cp_body,
        NOW_MS + 30,
    ));
    assert!(matches!(
        cp_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));

    let msg_body = serde_json::to_vec(&serde_json::json!({
        "from": "approver",
        "kind": "offer",
        "body": "encrypted",
    }))?;
    let msg_res = block_on(svc2.execute_route(
        admitted_msg,
        None,
        "https://api.example.com",
        &msg_body,
        NOW_MS + 30,
    ));
    assert!(matches!(
        msg_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    Ok(())
}

#[test]
fn external_deviceless_token_enforces_clock_skew_margin_across_all_erase_guards(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.recovery_app = Some("ward".to_owned());
    let svc =
        SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());

    // Backend token minted with +45s clock skew (within CLOCK_SKEW_S = 60s), BEFORE erase at NOW_MS!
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

    // Admit routes BEFORE erase happens at NOW_MS (succeeds because iat <= NOW_S + 60).
    let payload = b"skewed-file-bytes".to_vec();
    let payload_len = payload.len().to_string();
    let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());
    let admitted_file = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/files/0123456789abcdef0123456789abcdef",
        RouteHeaders {
            authorization: Some(&skewed_auth),
            content_length: Some(payload_len.as_str()),
            x_rightkit_sha256: Some(&sha_hex),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;
    let admitted_pair = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/pair/0123456789abcdef0123456789abcdef",
        RouteHeaders {
            authorization: Some(&skewed_auth),
            client_ip: Some("198.51.100.81"),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;
    let admitted_rec = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/recovery/register",
        RouteHeaders {
            authorization: Some(&skewed_auth),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;
    let admitted_roster = block_on(svc.admit_route_with_headers(
        "POST",
        "/v2/sync/roster",
        RouteHeaders {
            authorization: Some(&skewed_auth),
            ..RouteHeaders::default()
        },
        NOW_MS,
    ))?;

    // Account erase completes at NOW_MS (erased_at = NOW_MS < skewed_iat * 1000, but >= skewed_iat * 1000 - 60_000!).
    let erase_gen = block_on(svc.store().mark_account_erased(&scope, NOW_MS))?;
    block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;

    // 1. Admission guard refuses the skewed backend token -> 401 token_revoked.
    let adm_refused = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(skewed_auth),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(adm_refused.status, 401);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&adm_refused.body)?.pointer("/error/code"),
        Some(&serde_json::json!("token_revoked"))
    );

    // 2. Post-put file guard refuses AND deletes the uploaded blob -> 401 token_revoked.
    let file_res = block_on(svc.execute_route(
        admitted_file,
        None,
        "https://api.example.com",
        &payload,
        NOW_MS + 1_000,
    ));
    assert!(matches!(
        file_res,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    assert!(block_on(svc.blobs().list_prefix("ward/alice/", 100, None))?
        .objects
        .is_empty());

    // 3. CallerGuard SQL writes (open_pair_slot, register_recovery, append_roster_entry) ALL refuse!
    let pair_body = serde_json::to_vec(&serde_json::json!({
        "secretHash": HEXLOWER.encode([0x11u8; 32].as_slice()),
    }))?;
    assert!(matches!(
        block_on(svc.execute_route(
            admitted_pair,
            None,
            "https://api.example.com",
            &pair_body,
            NOW_MS + 1_000,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));

    let rec_key = DeviceKeys::generate()?;
    let rec_body = serde_json::to_vec(&serde_json::json!({
        "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
        "meta": { "v": 1 },
        "generation": 1,
    }))?;
    assert!(matches!(
        block_on(svc.execute_route(
            admitted_rec,
            None,
            "https://api.example.com",
            &rec_body,
            NOW_MS + 1_000,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));

    let d1 = DeviceKeys::generate()?;
    let root_body = serde_json::to_vec(&serde_json::json!({
        "entry": RosterEntry::bootstrap("alice", &d1),
    }))?;
    assert!(matches!(
        block_on(svc.execute_route(
            admitted_roster,
            None,
            "https://api.example.com",
            &root_body,
            NOW_MS + 1_000,
        )),
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));

    // 4. Server-minted device token (device: Some) needs NO 60s skew margin: iat = NOW_S + 1 succeeds!
    svc.store()
        .seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let dev_jwt = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_S + 1)?;
    let dev_ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {dev_jwt}")),
        now_ms: NOW_MS + 1_000,
        ..HttpRequest::default()
    }));
    assert_eq!(dev_ok.status, 200);
    Ok(())
}

#[test]
fn concurrent_erases_generation_token_prevents_early_clear_of_pending_guard(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let store = MemorySyncStore::new();
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

    // Erase 1 starts -> gen 1. Erase 2 starts concurrently -> gen 2.
    let gen1 = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 100))?;
    let gen2 = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 200))?;
    assert!(gen2 > gen1);

    // Erase 1 finishes first and attempts to clear with gen 1 -> MUST NOT clear Erase 2's guard!
    block_on(svc.store().clear_erase_pending(&scope, gen1))?;
    assert!(block_on(svc.store().load_erase_state(&scope))?.erase_pending);

    // A freshly minted device token issued after gen2 is STILL blocked with 409 erase_in_progress.
    let fresh_jwt = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_S + 5)?;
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

    // Erase 2 finishes and clears with gen 2 -> erase_pending is now cleared.
    block_on(svc.store().clear_erase_pending(&scope, gen2))?;
    assert!(!block_on(svc.store().load_erase_state(&scope))?.erase_pending);
    let ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/log".to_owned(),
        authorization: Some(format!("Bearer {fresh_jwt}")),
        now_ms: NOW_MS + 6_000,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);
    Ok(())
}

#[test]
fn post_put_storage_error_keeps_blob_and_retry_answers_accurately(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::{BlobHead, BlobListPage, MemoryBlobStore};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct SharedBlobs(Arc<MemoryBlobStore>);

    #[async_trait(?Send)]
    impl BlobStore for SharedBlobs {
        type PutSource = Vec<u8>;
        async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
            self.0.head(key).await
        }
        async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
            self.0.get(key).await
        }
        async fn put_if_absent(
            &self,
            key: &str,
            source: Vec<u8>,
            declared_size: u64,
            sha256: &[u8; 32],
            now_ms: i64,
        ) -> Result<PutBlobResult> {
            self.0
                .put_if_absent(key, source, declared_size, sha256, now_ms)
                .await
        }
        async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
            self.0.delete_keys(keys).await
        }
        async fn list_prefix(
            &self,
            prefix: &str,
            limit: usize,
            cursor: Option<&str>,
        ) -> Result<BlobListPage> {
            self.0.list_prefix(prefix, limit, cursor).await
        }
    }

    struct FailOnceEraseStateStore {
        inner: Arc<MemorySyncStore>,
        fail_erase_read: AtomicBool,
    }

    crate::support::delegate_auth_and_compaction!(FailOnceEraseStateStore, inner);

    #[async_trait(?Send)]
    impl SyncStore for FailOnceEraseStateStore {
        fn file_ledger(&self) -> &dyn rightkit_vault_sync_server_core::ledger::FileLedger {
            self.inner.file_ledger()
        }
        async fn load_roster(&self, scope: &Scope) -> Result<Option<rightkit_vault_sync::Roster>> {
            self.inner.load_roster(scope).await
        }
        async fn load_admission_snapshot(
            &self,
            scope: &Scope,
            caller_device: Option<&DeviceId>,
            check_owner: bool,
            rate_window_start: i64,
            rate_cost: u64,
        ) -> Result<rightkit_vault_sync_server_core::store::AdmissionSnapshot> {
            self.inner
                .load_admission_snapshot(
                    scope,
                    caller_device,
                    check_owner,
                    rate_window_start,
                    rate_cost,
                )
                .await
        }
        async fn bump_throttle(&self, s: &str, k: &str, w: i64) -> Result<u64> {
            self.inner.bump_throttle(s, k, w).await
        }
        async fn claim_owner(
            &self,
            scope: &Scope,
            entry: &RosterEntry,
            hash: &Hash,
            entry_json: &str,
            now_ms: i64,
        ) -> Result<ClaimOwnerResult> {
            self.inner
                .claim_owner(scope, entry, hash, entry_json, now_ms)
                .await
        }
        async fn list_roster_page(
            &self,
            scope: &Scope,
            after: u64,
            limit: usize,
        ) -> Result<rightkit_vault_sync_server_core::store::RosterPage> {
            self.inner.list_roster_page(scope, after, limit).await
        }
        async fn load_roster_append_snapshot(
            &self,
            scope: &Scope,
            entry: &RosterEntry,
        ) -> Result<rightkit_vault_sync_server_core::store::RosterAppendSnapshot> {
            self.inner.load_roster_append_snapshot(scope, entry).await
        }
        async fn append_roster_entry(
            &self,
            scope: &Scope,
            guard: RosterWriteGuard<'_>,
            entry: &RosterEntry,
            hash: &Hash,
            entry_json: &str,
            now_ms: i64,
        ) -> Result<AppendRosterResult> {
            self.inner
                .append_roster_entry(scope, guard, entry, hash, entry_json, now_ms)
                .await
        }
        async fn store_device_challenge(
            &self,
            scope: &Scope,
            challenge_hex: &str,
            device: &DeviceId,
            created_at: i64,
            expires_at: i64,
        ) -> Result<()> {
            self.inner
                .store_device_challenge(scope, challenge_hex, device, created_at, expires_at)
                .await
        }
        async fn consume_device_challenge(
            &self,
            scope: &Scope,
            challenge_hex: &str,
            device: &DeviceId,
            now_ms: i64,
            check_owner: bool,
        ) -> Result<rightkit_vault_sync_server_core::store::DeviceSessionLookup> {
            self.inner
                .consume_device_challenge(scope, challenge_hex, device, now_ms, check_owner)
                .await
        }
        async fn load_log_snapshot(
            &self,
            scope: &Scope,
            candidate_op_ids: &[String],
        ) -> Result<LogSnapshot> {
            self.inner.load_log_snapshot(scope, candidate_op_ids).await
        }
        async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
            self.inner.load_log_head(scope).await
        }
        async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
            self.inner.load_floors(scope).await
        }
        async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
            self.inner.load_link_at(scope, seq).await
        }
        async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>> {
            self.inner.find_op_by_id(scope, op_id).await
        }
        async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult> {
            self.inner.append_log_row(scope, row).await
        }
        async fn read_log_page(
            &self,
            scope: &Scope,
            after: u64,
            limit: usize,
        ) -> Result<Vec<rightkit_vault_sync_server_core::store::StoredLogRow>> {
            self.inner.read_log_page(scope, after, limit).await
        }
        async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
            self.inner.load_erased_at(scope).await
        }
        async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
            self.inner.has_any_device(scope).await
        }
        async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
            self.inner.load_deployment_owner().await
        }
        async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String> {
            self.inner
                .load_or_create_jwt_secret(candidate, now_ms)
                .await
        }
        async fn load_checkpoint_prefetch(
            &self,
            scope: &Scope,
            cp: &SignedCheckpoint,
        ) -> Result<rightkit_vault_sync_server_core::store::CheckpointPrefetch> {
            self.inner.load_checkpoint_prefetch(scope, cp).await
        }
        async fn put_checkpoint(
            &self,
            scope: &Scope,
            cp: &SignedCheckpoint,
            body_json: &str,
            erase_cutoff_ms: i64,
            now_ms: i64,
        ) -> Result<PutCheckpointResult> {
            self.inner
                .put_checkpoint(scope, cp, body_json, erase_cutoff_ms, now_ms)
                .await
        }
        async fn list_checkpoints(
            &self,
            scope: &Scope,
        ) -> Result<Vec<rightkit_vault_sync_server_core::store::StoredCheckpointRow>> {
            self.inner.list_checkpoints(scope).await
        }
        async fn open_pair_slot(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            slot: &str,
            secret_hash: &Hash,
            now_ms: i64,
            expires_at: i64,
        ) -> Result<OpenPairSlotResult> {
            self.inner
                .open_pair_slot(scope, caller, slot, secret_hash, now_ms, expires_at)
                .await
        }
        async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
            self.inner.get_pair_slot(slot).await
        }
        async fn post_pair_message(
            &self,
            input: PostPairMessageInput<'_>,
        ) -> Result<PostPairMessageResult> {
            self.inner.post_pair_message(input).await
        }
        async fn get_pair_slot_and_messages(
            &self,
            slot: &str,
            after: u64,
            limit: u64,
        ) -> Result<(
            Option<PairSlotRow>,
            Vec<rightkit_vault_sync_server_core::store::PairMessageRow>,
        )> {
            self.inner
                .get_pair_slot_and_messages(slot, after, limit)
                .await
        }
        async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()> {
            self.inner
                .shorten_pair_slot_expiry(slot, new_expires_at)
                .await
        }
        async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
            self.inner.delete_pair_slot(slot).await
        }
        async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
            self.inner.record_recovery_failure(scope, now_ms).await
        }
        async fn store_recovery_challenge(
            &self,
            scope: &Scope,
            kind: &str,
            challenge_hex: &str,
            lookup: &str,
            created_at: i64,
            expires_at: i64,
        ) -> Result<Option<String>> {
            self.inner
                .store_recovery_challenge(
                    scope,
                    kind,
                    challenge_hex,
                    lookup,
                    created_at,
                    expires_at,
                )
                .await
        }
        async fn consume_recovery_challenge(
            &self,
            scope: &Scope,
            kind: &str,
            challenge_hex: &str,
            lookup: &str,
            now_ms: i64,
        ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoveryChallengeConsumed>>
        {
            self.inner
                .consume_recovery_challenge(scope, kind, challenge_hex, lookup, now_ms)
                .await
        }
        async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()> {
            self.inner
                .update_recovery_webauthn(scope, webauthn_json)
                .await
        }
        async fn store_recovery_session(
            &self,
            scope: &Scope,
            token_hash_hex: &str,
            generation: u64,
            now_ms: i64,
            expires_at: i64,
        ) -> Result<bool> {
            self.inner
                .store_recovery_session(scope, token_hash_hex, generation, now_ms, expires_at)
                .await
        }
        async fn lookup_recovery_session(
            &self,
            app: &str,
            token_hash_hex: &str,
            now_ms: i64,
        ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoverySessionRow>> {
            self.inner
                .lookup_recovery_session(app, token_hash_hex, now_ms)
                .await
        }
        async fn load_recovery_bundle(
            &self,
            scope: &Scope,
        ) -> Result<rightkit_vault_sync_server_core::store::RecoveryBundleData> {
            self.inner.load_recovery_bundle(scope).await
        }
        async fn load_recovery_row(
            &self,
            scope: &Scope,
        ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoveryRow>> {
            self.inner.load_recovery_row(scope).await
        }
        async fn claim_recovery_enroll(
            &self,
            scope: &Scope,
            generation: u64,
            now_ms: i64,
        ) -> Result<bool> {
            self.inner
                .claim_recovery_enroll(scope, generation, now_ms)
                .await
        }
        async fn release_recovery_enroll(
            &self,
            scope: &Scope,
            generation: u64,
            claimed_at: i64,
        ) -> Result<()> {
            self.inner
                .release_recovery_enroll(scope, generation, claimed_at)
                .await
        }
        async fn complete_recovery_enroll(
            &self,
            scope: &Scope,
            input: CompleteRecoveryEnrollInput<'_>,
        ) -> Result<u64> {
            self.inner.complete_recovery_enroll(scope, input).await
        }
        async fn register_recovery(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            input: RegisterRecoveryInput<'_>,
        ) -> Result<RegisterRecoveryResult> {
            self.inner.register_recovery(scope, caller, input).await
        }
        async fn load_erase_state(
            &self,
            scope: &Scope,
        ) -> Result<rightkit_vault_sync_server_core::store::EraseState> {
            if self.fail_erase_read.swap(false, Ordering::SeqCst) {
                return Err(ServerError::Storage(
                    "transient post-put erase-state error".to_owned(),
                ));
            }
            self.inner.load_erase_state(scope).await
        }
        async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
            self.inner.mark_account_erased(scope, now_ms).await
        }
        async fn delete_account_rows(
            &self,
            scope: &Scope,
        ) -> Result<rightkit_vault_sync_server_core::store::EraseDbCounts> {
            self.inner.delete_account_rows(scope).await
        }
        async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
            self.inner.clear_erase_pending(scope, erase_gen).await
        }
        async fn prune_housekeeping(
            &self,
            now_ms: i64,
            erase_marker_ttl_ms: i64,
        ) -> Result<PruneReport> {
            self.inner
                .prune_housekeeping(now_ms, erase_marker_ttl_ms)
                .await
        }
        async fn charge_rate_limit(
            &self,
            scope: &Scope,
            window_start: i64,
            cost: u64,
        ) -> Result<u64> {
            self.inner
                .charge_rate_limit(scope, window_start, cost)
                .await
        }
        async fn prepare_zone(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            zone: &str,
            max_zones: u64,
            now_ms: i64,
        ) -> Result<PrepareZoneResult> {
            self.inner
                .prepare_zone(scope, caller, zone, max_zones, now_ms)
                .await
        }
        async fn fetch_zone_changes(
            &self,
            scope: &Scope,
            zone: &str,
            since: u64,
            limit: usize,
        ) -> Result<
            Option<(
                rightkit_vault_sync_server_core::store::ZoneInfo,
                Vec<StoredV1Record>,
            )>,
        > {
            self.inner
                .fetch_zone_changes(scope, zone, since, limit)
                .await
        }
        async fn fetch_zone_record(
            &self,
            scope: &Scope,
            zone: &str,
            name: &str,
        ) -> Result<
            Option<(
                rightkit_vault_sync_server_core::store::ZoneInfo,
                Option<StoredV1Record>,
            )>,
        > {
            self.inner.fetch_zone_record(scope, zone, name).await
        }
        async fn load_zone_save_prefetch(
            &self,
            scope: &Scope,
            zone: &str,
            names: &[String],
        ) -> Result<rightkit_vault_sync_server_core::store::ZoneSavePrefetch> {
            self.inner.load_zone_save_prefetch(scope, zone, names).await
        }
        async fn commit_zone_writes(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            zone: &str,
            writes: &[PendingZoneWrite],
            now_ms: i64,
        ) -> Result<ZoneCommitResult> {
            self.inner
                .commit_zone_writes(scope, caller, zone, writes, now_ms)
                .await
        }
        async fn load_zone_records_by_names(
            &self,
            scope: &Scope,
            zone: &str,
            names: &[String],
        ) -> Result<BTreeMap<String, StoredV1Record>> {
            self.inner
                .load_zone_records_by_names(scope, zone, names)
                .await
        }
    }

    let shared_store = Arc::new(MemorySyncStore::new());
    let shared_blobs = Arc::new(MemoryBlobStore::new());
    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    shared_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // 2. One-shot post-put `load_erase_state` error -> 500 with blob kept -> erase happens -> retry returns 401 and deletes blob!
    let mut apps2 = BTreeSet::new();
    apps2.insert("ward".to_owned());
    let svc_erase_err = SyncService::with_verifier_and_blobs(
        FailOnceEraseStateStore {
            inner: Arc::clone(&shared_store),
            fail_erase_read: AtomicBool::new(true),
        },
        ServiceConfig::new(SECRET, apps2),
        DalekVerifier,
        SharedBlobs(Arc::clone(&shared_blobs)),
    );
    let id2 = "22222222222222222222222222222222";
    let body2 = b"keep-on-erase-500".to_vec();
    let sha2 = HEXLOWER.encode(Sha256::digest(&body2).as_slice());
    let first2 = block_on(svc_erase_err.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id2}"),
        authorization: Some(auth.clone()),
        content_length: Some(body2.len().to_string()),
        x_rightkit_sha256: Some(sha2.clone()),
        body: body2.clone(),
        now_ms: NOW_MS + 20,
        ..HttpRequest::default()
    }));
    assert_eq!(first2.status, 500);
    assert!(block_on(shared_blobs.head(&format!("ward/alice/v2-files/{id2}")))?.is_some());

    // Admit retry right before erase, then erase, then execute -> 401 token_revoked AND blob deleted!
    let body2_len = body2.len().to_string();
    let admitted_retry2 = block_on(svc_erase_err.admit_route_with_headers(
        "POST",
        &format!("/v2/files/{id2}"),
        RouteHeaders {
            authorization: Some(&auth),
            content_length: Some(body2_len.as_str()),
            x_rightkit_sha256: Some(&sha2),
            ..RouteHeaders::default()
        },
        NOW_MS + 30,
    ))?;
    let _ = block_on(shared_store.mark_account_erased(&scope, NOW_MS + 40))?;
    let retry2 = block_on(svc_erase_err.execute_route(
        admitted_retry2,
        None,
        "https://api.example.com",
        &body2,
        NOW_MS + 50,
    ));
    assert!(matches!(
        retry2,
        Err(ServerError::Refused {
            status: 401,
            code: "token_revoked",
            ..
        })
    ));
    assert!(block_on(shared_blobs.head(&format!("ward/alice/v2-files/{id2}")))?.is_none());
    Ok(())
}

#[test]
fn an_upload_replaces_a_committed_row_whose_blob_is_gone(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let store = MemorySyncStore::new();
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let id = "00000000000000000000000000000001";
    let left_over = LedgerFile {
        app: "ward".to_owned(),
        account: "alice".to_owned(),
        id: id.to_owned(),
        size: 5,
        sha256: Some("old".to_owned()),
        committed: true,
        at: NOW_MS - 10,
        expires_at: Some(NOW_MS - 1),
    };
    block_on(
        store
            .file_ledger()
            .backfill(&scope, std::slice::from_ref(&left_over), false),
    )?;
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::with_verifier_and_blobs(
        store,
        ServiceConfig::new(SECRET, apps),
        DalekVerifier,
        MemoryBlobStore::new(),
    );
    let body = b"new-sealed-bytes".to_vec();
    let answer = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: format!("/v2/files/{id}"),
        authorization: Some(bearer("alice", "ward", Some(d1.id()))?),
        content_length: Some(body.len().to_string()),
        x_rightkit_sha256: Some(HEXLOWER.encode(Sha256::digest(&body).as_slice())),
        body: body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(answer.status, 200);
    let row = block_on(svc.store().file_ledger().find(&scope, id))?.ok_or("no row")?;
    assert_eq!(
        (row.size, row.at, row.expires_at, row.committed),
        (u64::try_from(body.len())?, NOW_MS, None, true)
    );
    Ok(())
}

#[test]
fn file_listing_pages_past_a_thousand_files_stored_before_the_ledger(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use rightkit_vault_sync_server_core::blobs::MemoryBlobStore;

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let store = MemorySyncStore::new();
    store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
    let blobs = MemoryBlobStore::new();
    let sha: [u8; 32] = Sha256::digest(b"x").into();
    for i in 0..1500 {
        let key = format!("ward/alice/v2-files/{i:032x}");
        block_on(blobs.put_if_absent(&key, b"x".to_vec(), 1, &sha, NOW_MS))?;
    }
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::with_verifier_and_blobs(
        store,
        ServiceConfig::new(SECRET, apps),
        DalekVerifier,
        blobs,
    );
    let auth = bearer("alice", "ward", Some(d1.id()))?;
    let list =
        |query: Option<String>| -> core::result::Result<serde_json::Value, serde_json::Error> {
            let answer = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path: "/v2/files".to_owned(),
                query,
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            serde_json::from_slice(&answer.body)
        };
    let count = |v: &serde_json::Value| {
        v.get("files")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len)
    };

    let whole = list(None)?;
    assert_eq!(count(&whole), 1500);
    assert!(whole.get("cursor").is_none());

    let first = list(Some("limit=1000".to_owned()))?;
    assert_eq!(count(&first), 1000);
    let cursor = first
        .get("cursor")
        .and_then(serde_json::Value::as_str)
        .ok_or("no cursor")?;
    let rest = list(Some(format!("cursor={cursor}")))?;
    assert_eq!(count(&rest), 500);
    assert!(rest.get("cursor").is_none());
    Ok(())
}

#[test]
fn v1_health_returns_protocol_and_rejects_non_get(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
    let ok = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/health".to_owned(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ok.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&ok.body)?;
    assert_eq!(
        body,
        serde_json::json!({
            "ok": true,
            "protocol": "rightkit-sync-http/1",
            "max_save_records": 35,
        })
    );

    let bad_method = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/health".to_owned(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_method.status, 405);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bad_method.body)?.pointer("/error/code"),
        Some(&serde_json::json!("method_not_allowed"))
    );
    Ok(())
}

#[test]
fn max_push_ops_defaults_follow_deployment_mode_and_plan(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let single_free = ServiceConfig::from_env_lookup(|k| match k {
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        _ => None,
    })?;
    assert_eq!(single_free.effective_max_push_ops(), 35);

    let multi_free = ServiceConfig::from_env_lookup(|_| None)?;
    assert_eq!(multi_free.effective_max_push_ops(), 40);

    let single_paid = ServiceConfig::from_env_lookup(|k| match k {
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        "CF_PLAN" => Some("paid".to_owned()),
        _ => None,
    })?;
    assert_eq!(single_paid.effective_max_push_ops(), 100);

    let explicit = ServiceConfig::from_env_lookup(|k| match k {
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        "MAX_SAVE_RECORDS" => Some("22".to_owned()),
        _ => None,
    })?;
    assert_eq!(explicit.effective_max_push_ops(), 22);

    let v1_cfg = ServiceConfig::from_env_lookup(|k| match k {
        "BLOB_SPILL_BYTES" => Some("1024".to_owned()),
        "CF_PLAN" => Some("paid".to_owned()),
        _ => None,
    })?;
    assert_eq!(v1_cfg.blob_spill_bytes, 1024);
    assert_eq!(v1_cfg.effective_max_push_ops(), 100);
    Ok(())
}
