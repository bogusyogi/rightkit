use crate::support::*;
use async_trait::async_trait;
use data_encoding::BASE64;
use rightkit_vault_sync::{DeviceKeys, RosterEntry};
use rightkit_vault_sync_server_core::service::*;
use rightkit_vault_sync_server_core::*;
use sha2::Digest as _;
use sha2::Sha256;
use std::collections::BTreeSet;

#[test]
fn v1_zone_prepare_limit_and_isolation() -> core::result::Result<(), Box<dyn std::error::Error>> {
    let mut apps = BTreeSet::new();
    apps.insert("prana".to_owned());
    apps.insert("ward".to_owned());
    let svc = SyncService::new(MemorySyncStore::new(), ServiceConfig::new(SECRET, apps));
    let alice = bearer("alice", "prana", None)?;
    let bob = bearer("bob", "prana", None)?;
    let alice_ward = bearer("alice", "ward", None)?;

    // Bad zone name -> 400 bad_zone.
    let bad = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/bad%20zone".to_owned(),
        authorization: Some(alice.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad.status, 400);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bad.body)?.pointer("/error/code"),
        Some(&serde_json::json!("bad_zone"))
    );

    // Idempotent prepare: created true then false.
    let first = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/notes".to_owned(),
        authorization: Some(alice.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(first.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&first.body)?,
        serde_json::json!({ "zone": "notes", "created": true })
    );
    let second = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/notes".to_owned(),
        authorization: Some(alice.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(second.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&second.body)?,
        serde_json::json!({ "zone": "notes", "created": false })
    );

    // Cross-account and cross-app isolation: bob and alice/ward do not see alice/prana's zone.
    let bob_changes = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/notes/changes".to_owned(),
        authorization: Some(bob),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bob_changes.status, 404);
    let ward_changes = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/notes/changes".to_owned(),
        authorization: Some(alice_ward),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ward_changes.status, 404);

    // Create remaining 15 zones (total 16), then 17th fails with 403 zone_limit.
    for i in 1..16u64 {
        let r = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v1/sync/zones/z-{i}"),
            authorization: Some(alice.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r.status, 200);
    }
    let over = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/z-overflow".to_owned(),
        authorization: Some(alice),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(over.status, 403);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&over.body)?.pointer("/error/code"),
        Some(&serde_json::json!("zone_limit"))
    );
    Ok(())
}

#[test]
fn v1_save_changes_get_record_conflicts_and_validation(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let mut apps = BTreeSet::new();
    apps.insert("prana".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.storage_cap_bytes = 64;
    let svc = SyncService::new(MemorySyncStore::new(), cfg);
    let auth = bearer("alice", "prana", None)?;

    // Before prepare -> 404 zone_missing.
    let missing = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/changes".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(missing.status, 404);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&missing.body)?.pointer("/error/code"),
        Some(&serde_json::json!("zone_missing"))
    );

    let prep = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(prep.status, 200);

    // Save with mixed valid, duplicate name, bad base64, and quota_exceeded.
    let enc_a = BASE64.encode(b"hello-world");
    let enc_big = BASE64.encode(&[b'x'; 80]);
    let save1 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "if_server_unchanged",
            "records": [
                { "name": "rec:1", "type": "Note", "updated_at": NOW_MS, "enc": enc_a },
                { "name": "rec:1", "type": "Note", "updated_at": NOW_MS, "enc": enc_a },
                { "name": "rec:bad", "type": "Note", "updated_at": NOW_MS, "enc": "!!!not-base64!!!" },
                { "name": "rec:cap", "type": "Note", "updated_at": NOW_MS, "enc": enc_big }
            ]
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(save1.status, 200);
    let body1: serde_json::Value = serde_json::from_slice(&save1.body)?;
    let out1 = body1
        .get("outcomes")
        .and_then(serde_json::Value::as_array)
        .ok_or("missing outcomes")?;
    assert_eq!(out1.len(), 4);
    assert_eq!(
        out1.first().and_then(|v| v.get("status")),
        Some(&serde_json::json!("ok"))
    );
    assert_eq!(
        out1.first().and_then(|v| v.get("change_tag")),
        Some(&serde_json::json!("1"))
    );
    assert_eq!(
        out1.get(1).and_then(|v| v.get("code")),
        Some(&serde_json::json!("invalid_record"))
    );
    assert_eq!(
        out1.get(2).and_then(|v| v.get("code")),
        Some(&serde_json::json!("invalid_record"))
    );
    assert_eq!(
        out1.get(3).and_then(|v| v.get("code")),
        Some(&serde_json::json!("quota_exceeded"))
    );

    // Stale if_server_unchanged -> conflict returning server_record.
    let save_conflict = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "if_server_unchanged",
            "records": [
                { "name": "rec:1", "type": "Note", "updated_at": NOW_MS + 1, "enc": BASE64.encode(b"conflict") }
            ]
        }))?,
        now_ms: NOW_MS + 1,
        ..HttpRequest::default()
    }));
    assert_eq!(save_conflict.status, 200);
    let conflict_body: serde_json::Value = serde_json::from_slice(&save_conflict.body)?;
    assert_eq!(
        conflict_body.pointer("/outcomes/0/status"),
        Some(&serde_json::json!("conflict"))
    );
    assert_eq!(
        conflict_body.pointer("/outcomes/0/server_record/change_tag"),
        Some(&serde_json::json!("1"))
    );
    assert_eq!(
        conflict_body.pointer("/outcomes/0/server_record/enc"),
        Some(&serde_json::json!(enc_a))
    );

    // Matching change_tag -> succeeds and increments version to "2".
    let enc_v2 = BASE64.encode(b"updated-v2");
    let save2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "if_server_unchanged",
            "records": [
                { "name": "rec:1", "type": "Note", "change_tag": "1", "updated_at": NOW_MS + 2, "enc": enc_v2 },
                { "name": "rec:2", "type": "Note", "updated_at": NOW_MS + 2, "enc": BASE64.encode(b"second") }
            ]
        }))?,
        now_ms: NOW_MS + 2,
        ..HttpRequest::default()
    }));
    assert_eq!(save2.status, 200);
    let body2: serde_json::Value = serde_json::from_slice(&save2.body)?;
    assert_eq!(
        body2.pointer("/outcomes/0/change_tag"),
        Some(&serde_json::json!("2"))
    );
    assert_eq!(
        body2.pointer("/outcomes/1/status"),
        Some(&serde_json::json!("ok"))
    );

    // GET single record (percent-encoded colon) and absent record.
    let got = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/records/rec%3A1".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 3,
        ..HttpRequest::default()
    }));
    assert_eq!(got.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&got.body)?.pointer("/record/enc"),
        Some(&serde_json::json!(enc_v2))
    );
    let absent = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/records/nope".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 3,
        ..HttpRequest::default()
    }));
    assert_eq!(absent.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&absent.body)?,
        serde_json::json!({ "record": null })
    );

    // Changes pagination (limit=1) + 410 token_expired on ahead / malformed cursor.
    let page1 = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/changes".to_owned(),
        query: Some("since=0&limit=1".to_owned()),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 4,
        ..HttpRequest::default()
    }));
    assert_eq!(page1.status, 200);
    let p1_json: serde_json::Value = serde_json::from_slice(&page1.body)?;
    assert_eq!(p1_json.get("more_coming"), Some(&serde_json::json!(true)));
    let tok1 = p1_json
        .get("new_token")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing new_token")?
        .to_owned();

    let page2 = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/changes".to_owned(),
        query: Some(format!("since={tok1}&limit=10")),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 4,
        ..HttpRequest::default()
    }));
    assert_eq!(page2.status, 200);
    let p2_json: serde_json::Value = serde_json::from_slice(&page2.body)?;
    assert_eq!(p2_json.get("more_coming"), Some(&serde_json::json!(false)));

    let expired_ahead = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/changes".to_owned(),
        query: Some("since=9999".to_owned()),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 4,
        ..HttpRequest::default()
    }));
    assert_eq!(expired_ahead.status, 410);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&expired_ahead.body)?.pointer("/error/code"),
        Some(&serde_json::json!("token_expired"))
    );

    let expired_bad = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/changes".to_owned(),
        query: Some("since=not-a-number".to_owned()),
        authorization: Some(auth),
        now_ms: NOW_MS + 4,
        ..HttpRequest::default()
    }));
    assert_eq!(expired_bad.status, 410);
    Ok(())
}

#[test]
fn v1_save_rate_limit_charges_by_record_count(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let mut apps = BTreeSet::new();
    apps.insert("prana".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.rate_limit_per_minute = 5;
    let svc = SyncService::new(MemorySyncStore::new(), cfg);
    let auth = bearer("alice", "prana", None)?;

    // Prepare costs 1 (total 1/5).
    let prep = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main".to_owned(),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(prep.status, 200);

    // Save 5 records costs 5 (total 6/5 -> 429 rate_limited).
    let enc = BASE64.encode(b"x");
    let records: Vec<serde_json::Value> = (0..5)
        .map(|i| {
            serde_json::json!({
                "name": format!("r{i}"),
                "type": "Note",
                "updated_at": NOW_MS,
                "enc": enc,
            })
        })
        .collect();
    let save = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "overwrite",
            "records": records,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(save.status, 429);
    assert!(save
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
    Ok(())
}

#[test]
fn v1_blob_spill_tombstone_preservation_and_erase_counts(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let mut apps = BTreeSet::new();
    apps.insert("prana".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps.clone());
    cfg.blob_spill_bytes = 32;

    // Without blob store, large record returns per-record `blob_store_unavailable`.
    let svc_no_blobs = SyncService::new(MemorySyncStore::new(), cfg.clone());
    let auth = bearer("alice", "prana", None)?;
    assert_eq!(
        block_on(svc_no_blobs.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }))
        .status,
        200
    );
    let big_payload = vec![b'B'; 64];
    let no_blob_res = block_on(svc_no_blobs.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "overwrite",
            "records": [
                { "name": "big", "type": "Blob", "updated_at": NOW_MS, "enc": BASE64.encode(&big_payload) }
            ]
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(no_blob_res.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&no_blob_res.body)?.pointer("/outcomes/0/code"),
        Some(&serde_json::json!("blob_store_unavailable"))
    );

    // With MemoryBlobStore: spill, fetch, overwrite cleans old blob, and run_scheduled far in
    // the future preserves both inline and spilled tombstone `enc` payloads.
    let svc = SyncService::with_verifier_and_blobs(
        MemorySyncStore::new(),
        cfg,
        DalekVerifier,
        MemoryBlobStore::new(),
    );
    assert_eq!(
        block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }))
        .status,
        200
    );
    let inline_tomb = BASE64.encode(b"tiny-tomb");
    let big_tomb = vec![b'T'; 80];
    let save = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "overwrite",
            "records": [
                { "name": "live-big", "type": "Blob", "updated_at": NOW_MS, "enc": BASE64.encode(&big_payload) },
                { "name": "tomb-inline", "type": "Note", "updated_at": NOW_MS, "deleted_at": NOW_MS, "enc": inline_tomb },
                { "name": "tomb-spilled", "type": "Blob", "updated_at": NOW_MS, "deleted_at": NOW_MS, "enc": BASE64.encode(&big_tomb) }
            ]
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(save.status, 200);
    assert_eq!(
        block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
            .objects
            .len(),
        2
    );

    // Overwrite live-big with new bytes -> old spilled blob is cleaned up and new random key is used.
    let big_payload_v2 = vec![b'C'; 70];
    let save_v2 = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sync/zones/main/save".to_owned(),
        authorization: Some(auth.clone()),
        body: serde_json::to_vec(&serde_json::json!({
            "policy": "overwrite",
            "records": [
                { "name": "live-big", "type": "Blob", "updated_at": NOW_MS + 1, "enc": BASE64.encode(&big_payload_v2) }
            ]
        }))?,
        now_ms: NOW_MS + 1,
        ..HttpRequest::default()
    }));
    assert_eq!(save_v2.status, 200);
    assert_eq!(
        block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
            .objects
            .len(),
        2
    );

    // Run scheduled housekeeping 365 days later: spilled tombstone MUST keep its blob and `enc`!
    let later_ms = NOW_MS + 365 * DAY_MS;
    let _pruned = block_on(svc.run_scheduled(later_ms))?;
    assert_eq!(
        block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
            .objects
            .len(),
        2
    );

    let replay = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v1/sync/zones/main/changes".to_owned(),
        query: Some("since=0".to_owned()),
        authorization: Some(auth.clone()),
        now_ms: NOW_MS + 2,
        ..HttpRequest::default()
    }));
    assert_eq!(replay.status, 200);
    let replay_json: serde_json::Value = serde_json::from_slice(&replay.body)?;
    let recs = replay_json
        .get("records")
        .and_then(serde_json::Value::as_array)
        .ok_or("missing records")?;
    let tomb_inline_rec = recs
        .iter()
        .find(|r| r.get("name") == Some(&serde_json::json!("tomb-inline")))
        .ok_or("missing tomb-inline")?;
    assert_eq!(
        tomb_inline_rec.get("enc"),
        Some(&serde_json::json!(inline_tomb))
    );
    let tomb_spilled_rec = recs
        .iter()
        .find(|r| r.get("name") == Some(&serde_json::json!("tomb-spilled")))
        .ok_or("missing tomb-spilled")?;
    assert_eq!(
        tomb_spilled_rec.get("enc"),
        Some(&serde_json::json!(BASE64.encode(&big_tomb)))
    );
    let live_rec = recs
        .iter()
        .find(|r| r.get("name") == Some(&serde_json::json!("live-big")))
        .ok_or("missing live-big")?;
    assert_eq!(
        live_rec.get("enc"),
        Some(&serde_json::json!(BASE64.encode(&big_payload_v2)))
    );

    // DELETE /v1/sync/account reports exact v1 records/zones/blobs counts and leaves 0 blobs.
    let erase = block_on(svc.handle_request(HttpRequest {
        method: "DELETE".to_owned(),
        path: "/v1/sync/account".to_owned(),
        authorization: Some(auth),
        x_rightkit_confirm: Some("erase-account".to_owned()),
        now_ms: NOW_MS + 3,
        ..HttpRequest::default()
    }));
    assert_eq!(erase.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&erase.body)?,
        serde_json::json!({
            "erased": {
                "records": 3,
                "zones": 1,
                "blobs": 2,
                "log_ops": 0,
            }
        })
    );
    assert!(
        block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
            .objects
            .is_empty()
    );
    Ok(())
}

#[test]
fn missing_recovery_app_fails_closed_with_no_rightpass_default(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    // Even if "rightpass" is in ALLOWED_APPS, omitting RECOVERY_APP (or passing blank) must
    // NEVER silently default to "rightpass".
    for raw_recovery in [None, Some(""), Some("   ")] {
        let cfg = ServiceConfig::from_env_lookup(|key| match key {
            "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
            "ALLOWED_APPS" => Some("rightpass,ward".to_owned()),
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            "ENROLMENT_CLAIM_SECRET" => Some(CLAIM_SECRET.to_owned()),
            "RECOVERY_APP" => raw_recovery.map(str::to_owned),
            _ => None,
        })?;
        assert_eq!(cfg.recovery_app, None);

        let svc = SyncService::new(MemorySyncStore::new(), cfg);

        // Health endpoints still answer 200 (v1-only deployments do not require RECOVERY_APP).
        let h1 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/health".to_owned(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(h1.status, 200);

        // /v2/recovery/* fails closed with 403 app_not_allowed.
        let rec_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            body: br#"{"account":"alice","lookup":"0000000000000000000000000000000000000000000000000000000000000000"}"#.to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(rec_res.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&rec_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("app_not_allowed"))
        );

        // /v2/device/challenge fails closed with 403 app_not_allowed.
        let dev_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/challenge".to_owned(),
            body: br#"{"account":"alice","device":"00000000000000000000000000000000"}"#.to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(dev_res.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&dev_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("app_not_allowed"))
        );

        // /v2/owner/claim without explicit "app" fails closed with 403 app_not_allowed.
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let claim_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: serde_json::to_vec(&serde_json::json!({ "entry": root }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim_res.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&claim_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("app_not_allowed"))
        );
    }
    Ok(())
}

#[test]
fn an_app_with_accounts_and_no_ticket_key_refuses_legacy_recovery_with_503(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    for app in [
        &rightkit_account_client::WARD,
        &rightkit_account_client::PRANA,
    ] {
        let mut cfg = ServiceConfig::new(SECRET, BTreeSet::from([app.id.to_owned()]));
        cfg.app = app;
        cfg.single_owner = true;
        cfg.recovery_app = Some(app.id.to_owned());
        let svc = SyncService::new(MemorySyncStore::new(), cfg);

        let res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/recovery/challenge".to_owned(),
        body: br#"{"account":"alice","lookup":"0000000000000000000000000000000000000000000000000000000000000000"}"#.to_vec(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
        assert_eq!(res.status, 503);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("auth_not_configured"))
        );
    }
    Ok(())
}

#[test]
fn owner_claim_returns_503_when_jwt_secret_empty_before_checking_claim_secret(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let d1 = DeviceKeys::generate()?;
    let root = RosterEntry::bootstrap("alice", &d1);
    let claim_body = serde_json::to_vec(&serde_json::json!({
        "app": "ward",
        "entry": root,
    }))?;

    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new("", apps);
    cfg.single_owner = true;
    cfg.recovery_app = Some("ward".to_owned());
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    let svc = SyncService::new(MemorySyncStore::new(), cfg);

    // Both a valid Claim header and a missing/wrong Claim header must fail closed with
    // 503 auth_not_configured BEFORE looking at ENROLMENT_CLAIM_SECRET, and claim nothing.
    for auth in [
        Some(format!("Claim {CLAIM_SECRET}")),
        Some("Claim wrong-secret-0123456789abcdef".to_owned()),
        None,
    ] {
        let res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: auth,
            body: claim_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(res.status, 503);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("auth_not_configured"))
        );
    }

    assert!(block_on(svc.store().load_deployment_owner())?.is_none());
    Ok(())
}

#[test]
fn owner_claim_with_owner_root_sign_key_and_health_claimed_conformance(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let owner = DeviceKeys::generate()?;
    let stranger = DeviceKeys::generate()?;
    let owner_key_hex =
        rightkit_vault_sync_server_core::store::encode_hash_hex(&owner.sign_public());

    // Malformed OWNER_ROOT_SIGN_KEY fails closed during config parsing.
    assert!(ServiceConfig::from_env_lookup(|k| match k {
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        "ALLOWED_APPS" => Some("ward".to_owned()),
        "OWNER_ROOT_SIGN_KEY" => Some("not-hex".to_owned()),
        _ => None,
    })
    .is_err());

    let cfg = ServiceConfig::from_env_lookup(|k| match k {
        "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
        "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
        "ALLOWED_APPS" => Some("ward".to_owned()),
        "RECOVERY_APP" => Some("ward".to_owned()),
        "OWNER_ROOT_SIGN_KEY" => Some(owner_key_hex.clone()),
        _ => None,
    })?;
    let svc = SyncService::new(MemorySyncStore::new(), cfg);

    // 1. Before claim, GET /v2/sync/health reports claimed: false.
    let h_before = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(h_before.status, 200);
    let h_before_json: serde_json::Value = serde_json::from_slice(&h_before.body)?;
    assert_eq!(
        h_before_json.get("claimed"),
        Some(&serde_json::json!(false))
    );

    // 2. Stranger with valid Ed25519 self-signed root entry is refused with 403 owner_key_mismatch.
    let stranger_root = RosterEntry::bootstrap("mallory", &stranger);
    let bad_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        body: serde_json::to_vec(&serde_json::json!({
            "app": "ward",
            "entry": stranger_root,
        }))?,
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(bad_res.status, 403);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bad_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("owner_key_mismatch"))
    );
    assert!(block_on(svc.store().load_deployment_owner())?.is_none());

    // 3. Matching owner root key succeeds WITHOUT Authorization: Claim header.
    let owner_root = RosterEntry::bootstrap("alice", &owner);
    let claim_body = serde_json::to_vec(&serde_json::json!({
        "app": "ward",
        "entry": owner_root,
    }))?;
    let ok_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        body: claim_body.clone(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(ok_res.status, 201);
    let ok_json: serde_json::Value = serde_json::from_slice(&ok_res.body)?;
    assert_eq!(ok_json.get("outcome"), Some(&serde_json::json!("claimed")));
    assert!(ok_json
        .get("token")
        .and_then(|v| v.as_str())
        .is_some_and(|t| !t.is_empty()));

    // 4. After claim, GET /v2/sync/health reports claimed: true.
    let h_after = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        now_ms: NOW_MS + 1000,
        ..HttpRequest::default()
    }));
    assert_eq!(h_after.status, 200);
    let h_after_json: serde_json::Value = serde_json::from_slice(&h_after.body)?;
    assert_eq!(h_after_json.get("claimed"), Some(&serde_json::json!(true)));

    // 5. Repeat claim fails closed with 409 deployment_already_claimed.
    let dup_res = block_on(svc.handle_request(HttpRequest {
        method: "POST".to_owned(),
        path: "/v2/owner/claim".to_owned(),
        body: claim_body,
        now_ms: NOW_MS + 2000,
        ..HttpRequest::default()
    }));
    assert_eq!(dup_res.status, 409);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&dup_res.body)?.pointer("/error/code"),
        Some(&serde_json::json!("deployment_already_claimed"))
    );

    // 6. Multi-tenant health omits `claimed`.
    let mt_cfg = ServiceConfig::new(SECRET, BTreeSet::from(["ward".to_owned()]));
    let mt_svc = SyncService::new(MemorySyncStore::new(), mt_cfg);
    let mt_health = block_on(mt_svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/sync/health".to_owned(),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(mt_health.status, 200);
    let mt_json: serde_json::Value = serde_json::from_slice(&mt_health.body)?;
    assert!(mt_json.get("claimed").is_none());
    Ok(())
}

#[test]
fn concurrent_delete_during_first_listing_backfill_is_not_resurrected(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use rightkit_vault_sync_server_core::blobs::{
        BlobHead, BlobListPage, BlobStore, MemoryBlobStore, PutBlobResult,
    };

    struct DeleteDuringBackfillBlobs {
        inner: MemoryBlobStore,
        store: Arc<MemorySyncStore>,
        scope: Scope,
        deleted_id: String,
        fired: AtomicBool,
    }

    #[async_trait(?Send)]
    impl BlobStore for DeleteDuringBackfillBlobs {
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
            self.inner
                .put_if_absent(key, source, declared_size, sha256, now_ms)
                .await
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
            let page = self.inner.list_prefix(prefix, limit, cursor).await?;
            if !self.fired.swap(true, Ordering::SeqCst) {
                let deleted_key = format!(
                    "{}/{}/v2-files/{}",
                    self.scope.app(),
                    self.scope.account(),
                    self.deleted_id
                );
                let _ = self.inner.delete_keys(&[deleted_key]).await?;
                self.store
                    .file_ledger()
                    .remove(&self.scope, std::slice::from_ref(&self.deleted_id))
                    .await?;
            }
            Ok(page)
        }
    }

    let scope = Scope::for_authenticated_principal("ward", "alice")?;
    let d1 = DeviceKeys::generate()?;
    let shared_store = Arc::new(MemorySyncStore::new());
    shared_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

    let id_deleted = "00000000000000000000000000000001";
    let id_kept = "00000000000000000000000000000002";
    let payload = b"pre-ledger-file".to_vec();
    let sha: [u8; 32] = Sha256::digest(&payload).into();
    let inner_blobs = MemoryBlobStore::new();
    for id in [id_deleted, id_kept] {
        let key = format!("ward/alice/v2-files/{id}");
        block_on(inner_blobs.put_if_absent(
            &key,
            payload.clone(),
            u64::try_from(payload.len())?,
            &sha,
            NOW_MS,
        ))?;
    }

    let blobs = DeleteDuringBackfillBlobs {
        inner: inner_blobs,
        store: Arc::clone(&shared_store),
        scope: scope.clone(),
        deleted_id: id_deleted.to_owned(),
        fired: AtomicBool::new(false),
    };
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let svc = SyncService::with_verifier_and_blobs(
        SharedMemoryStore(Arc::clone(&shared_store)),
        ServiceConfig::new(SECRET, apps),
        DalekVerifier,
        blobs,
    );
    let auth = bearer("alice", "ward", Some(d1.id()))?;

    // First listing triggers backfill while `id_deleted` is deleted between `list_prefix` and
    // `ledger.backfill`. The deleted ID must NOT be resurrected into the ledger or listing.
    let list_res = block_on(svc.handle_request(HttpRequest {
        method: "GET".to_owned(),
        path: "/v2/files".to_owned(),
        authorization: Some(auth),
        now_ms: NOW_MS,
        ..HttpRequest::default()
    }));
    assert_eq!(list_res.status, 200);
    let list_json: serde_json::Value = serde_json::from_slice(&list_res.body)?;
    let ids: Vec<&str> = list_json
        .get("files")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str))
        .collect();
    assert_eq!(ids, vec![id_kept]);
    assert!(block_on(shared_store.file_ledger().find(&scope, id_deleted))?.is_none());
    assert!(block_on(shared_store.file_ledger().is_backfilled(&scope))?);
    Ok(())
}
