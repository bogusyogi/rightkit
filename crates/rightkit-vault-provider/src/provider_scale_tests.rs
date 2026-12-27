//! Synthetic scale witness for the real provider entry points. No installed vault, OS credential or mobile UI is used.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_password_vault::{
    ItemDraft, ItemKind, KdfParams, SecretString, Vault, AGENT_COLLECTION,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{ops, password_fill_at, test_support::synthetic, Session, Status};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const NOW: u64 = 1_700_000_000;
const ORIGIN: &str = "https://fill.example.test";
const USER: &str = "fixture@example.test";
const SAMPLES: usize = 5;

struct Scratch(PathBuf);

impl Scratch {
    fn fresh() -> Result<Self, std::io::Error> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "rightkit-provider-fill-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "synthetic provider fixture cleanup failed: {}",
                error.kind()
            );
        }
    }
}

fn draft(collection: &str, i: usize, origin: String, value: &str) -> ItemDraft {
    ItemDraft {
        id: None,
        collection: collection.to_string(),
        kind: ItemKind::Login,
        title: format!("Synthetic login {i}"),
        username: Some(USER.to_string()),
        origins: vec![origin],
        fields: BTreeMap::new(),
        secrets: BTreeMap::from([("password".to_string(), SecretString::new(value.to_string()))]),
        meta: None,
        keep_history: false,
    }
}

fn target(origin: &str) -> String {
    json!({
        "package": "com.example.browser",
        "web_origin": origin,
        "origin_framework_verified": true
    })
    .to_string()
}

fn assert_fill(reply: &[u8], user_field: &str, expected: &str) -> TestResult {
    let value: Value = serde_json::from_slice(reply)?;
    assert_eq!(value.get(user_field).and_then(Value::as_str), Some(USER));
    // Deliberately do not print either value if a read returns the wrong secret.
    assert!(value.get("password").and_then(Value::as_str) == Some(expected));
    Ok(())
}

fn report(items: usize, bytes: u64, path: &str, mut elapsed: Vec<Duration>) {
    elapsed.sort_unstable();
    if let (Some(median), Some(max)) = (elapsed.get(elapsed.len() / 2), elapsed.last()) {
        eprintln!(
            "rightkit-provider-scale items={items} encrypted_file_bytes={bytes} path={path} samples={} p50_us={} max_us={}",
            elapsed.len(),
            median.as_micros(),
            max.as_micros(),
        );
    }
}

#[test]
fn provider_fill_refuses_reserved_trashed_deleted_and_missing_items() -> TestResult {
    let scratch = Scratch::fresh()?;
    let layout = synthetic();
    let path = scratch.0.join("snapshot.rkpv");
    let secret = format!("fixture-only-{NOW}");
    let (mut vault, _) = Vault::create_in_memory(&secret, "Personal", KdfParams::minimum())?;
    let personal = vault
        .collections()?
        .into_iter()
        .next()
        .ok_or("no collection")?;
    let reserved = vault.add_collection(AGENT_COLLECTION)?;
    let duplicate =
        vault.adopt_collection("col_agent_replica", AGENT_COLLECTION, 1, &[17u8; 32])?;
    let duplicate_hidden = vault
        .save(draft(&duplicate.id, 5, ORIGIN.to_string(), &secret), NOW)?
        .id;
    let live = vault
        .save(draft(&personal.id, 1, ORIGIN.to_string(), &secret), NOW)?
        .id;
    let hidden = vault
        .save(draft(&reserved.id, 2, ORIGIN.to_string(), &secret), NOW)?
        .id;
    let trashed = vault
        .save(draft(&personal.id, 3, ORIGIN.to_string(), &secret), NOW)?
        .id;
    vault.trash(&trashed, NOW + 1)?;
    let deleted = vault
        .save(draft(&personal.id, 4, ORIGIN.to_string(), &secret), NOW)?
        .id;
    vault.delete_at(&deleted, NOW + 1)?;
    let root = Zeroizing::new(*vault.export_root_key()?.expose());
    let bytes = vault.to_bytes()?;
    drop(vault);
    fs::write(&path, &bytes)?;

    let session = Session::open_from_bytes(&bytes, &layout, root.as_ref())?;
    let allowed = target(ORIGIN);
    let apple = session.password_fill_json(&live, ORIGIN, Some(USER))?;
    assert_fill(&apple, "user", &secret)?;
    let selected = password_fill_at(&path, &layout, root.as_ref(), &live, ORIGIN, Some(USER))?;
    assert_fill(&selected, "user", &secret)?;
    let android = ops::reveal_login(&path, &layout, root.as_ref(), &live, &allowed)?;
    assert_fill(&android, "username", &secret)?;
    for id in [
        &hidden,
        &duplicate_hidden,
        &trashed,
        &deleted,
        &String::from("item_missing"),
    ] {
        assert_eq!(
            session
                .password_fill_json(id, ORIGIN, Some(USER))
                .err()
                .map(|error| error.status),
            Some(Status::NoRecord)
        );
        assert_eq!(
            password_fill_at(&path, &layout, root.as_ref(), id, ORIGIN, Some(USER))
                .err()
                .map(|error| error.status),
            Some(Status::NoRecord)
        );
        assert_eq!(
            ops::reveal_login(&path, &layout, root.as_ref(), id, &allowed)
                .err()
                .map(|error| error.status),
            Some(Status::NoRecord)
        );
    }
    let other = "https://other.example.test";
    assert_eq!(
        session
            .password_fill_json(&live, other, Some(USER))
            .err()
            .map(|error| error.status),
        Some(Status::OriginMismatch)
    );
    assert_eq!(
        password_fill_at(&path, &layout, root.as_ref(), &live, other, Some(USER))
            .err()
            .map(|error| error.status),
        Some(Status::OriginMismatch)
    );
    assert_eq!(
        password_fill_at(
            &path,
            &layout,
            root.as_ref(),
            &live,
            ORIGIN,
            Some("wrong@example.test")
        )
        .err()
        .map(|error| error.status),
        Some(Status::UserMismatch)
    );
    assert_eq!(
        ops::reveal_login(&path, &layout, root.as_ref(), &live, &target(other))
            .err()
            .map(|error| error.code),
        Some("caller_refused")
    );
    Ok(())
}

#[test]
fn synthetic_cold_and_warm_provider_fill_at_scale() -> TestResult {
    for items in [1_000, 10_000] {
        let scratch = Scratch::fresh()?;
        let layout = synthetic();
        let path = scratch.0.join("snapshot.rkpv");
        let secret = format!("scale-qualification-only-{items}");
        let (mut vault, _) = Vault::create_in_memory(&secret, "Personal", KdfParams::minimum())?;
        let collection = vault
            .collections()?
            .into_iter()
            .next()
            .ok_or("no collection")?;
        let mut chosen = String::new();
        for i in 0..items {
            let origin = if i == items - 1 {
                ORIGIN.to_string()
            } else {
                format!("https://site-{i}.example.test")
            };
            let value = if i == items - 1 {
                secret.clone()
            } else {
                format!("unselected-qualification-credential-{i}")
            };
            chosen = vault
                .save(draft(&collection.id, i, origin, &value), NOW)?
                .id;
        }
        let root = Zeroizing::new(*vault.export_root_key()?.expose());
        fs::write(&path, vault.to_bytes()?)?;
        #[cfg(feature = "record-store")]
        let records = {
            let records = scratch.0.join("records.sqlite3");
            vault.stage_record_store(&records)?;
            records
        };
        drop(vault);
        let bytes = fs::metadata(&path)?.len();
        let allowed = target(ORIGIN);
        let mut apple_cold = Vec::with_capacity(SAMPLES);
        let mut apple_warm = Vec::with_capacity(SAMPLES);
        let mut android_cold = Vec::with_capacity(SAMPLES);
        let mut apple_selected = Vec::with_capacity(SAMPLES);
        #[cfg(feature = "record-store")]
        let mut apple_records = Vec::with_capacity(SAMPLES);
        #[cfg(feature = "record-store")]
        let mut android_records = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            // Fresh session includes snapshot read, parse, unlock and fill; the OS filesystem cache is not flushed.
            let start = Instant::now();
            let snapshot = fs::read(&path)?;
            let session = Session::open_from_bytes(&snapshot, &layout, root.as_ref())?;
            let reply = session.password_fill_json(&chosen, ORIGIN, Some(USER))?;
            apple_cold.push(start.elapsed());
            assert_fill(&reply, "user", &secret)?;
            drop(reply);

            let start = Instant::now();
            let reply = session.password_fill_json(&chosen, ORIGIN, Some(USER))?;
            apple_warm.push(start.elapsed());
            assert_fill(&reply, "user", &secret)?;
            drop(reply);
            drop(session);
            drop(snapshot);

            let start = Instant::now();
            let reply =
                password_fill_at(&path, &layout, root.as_ref(), &chosen, ORIGIN, Some(USER))?;
            apple_selected.push(start.elapsed());
            assert_fill(&reply, "user", &secret)?;
            drop(reply);

            let start = Instant::now();
            let reply = ops::reveal_login(&path, &layout, root.as_ref(), &chosen, &allowed)?;
            android_cold.push(start.elapsed());
            assert_fill(&reply, "username", &secret)?;

            #[cfg(feature = "record-store")]
            {
                let start = Instant::now();
                let reply = password_fill_at(
                    &records,
                    &layout,
                    root.as_ref(),
                    &chosen,
                    ORIGIN,
                    Some(USER),
                )?;
                apple_records.push(start.elapsed());
                assert_fill(&reply, "user", &secret)?;
                drop(reply);

                let start = Instant::now();
                let reply = ops::reveal_login(&records, &layout, root.as_ref(), &chosen, &allowed)?;
                android_records.push(start.elapsed());
                assert_fill(&reply, "username", &secret)?;
            }
        }
        report(items, bytes, "apple-fresh-session", apple_cold);
        report(items, bytes, "apple-open-session", apple_warm);
        report(items, bytes, "apple-selected-json", apple_selected);
        report(items, bytes, "android-selected-json", android_cold);
        #[cfg(feature = "record-store")]
        {
            let file_bytes = fs::metadata(&records)?.len();
            report(
                items,
                file_bytes,
                "apple-selected-record-store",
                apple_records,
            );
            report(
                items,
                file_bytes,
                "android-selected-record-store",
                android_records,
            );
        }
    }
    Ok(())
}

#[cfg(feature = "record-store")]
fn write_hot_rollback_journal(
    db_path: &std::path::Path,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let db = fs::read(db_path)?;
    let page_size: usize = if db.get(..16) == Some(b"SQLite format 3\0") {
        let ps_bytes = db.get(16..18).ok_or("sqlite header too short")?;
        let raw_ps = u16::from_be_bytes([
            *ps_bytes.first().ok_or("missing page size byte 0")?,
            *ps_bytes.get(1).ok_or("missing page size byte 1")?,
        ]);
        if raw_ps == 1 {
            65_536
        } else {
            usize::from(raw_ps)
        }
    } else {
        // SQLCipher encrypts page 1 in full; its default page size is 4096 bytes.
        4_096
    };
    if page_size < 512 || db.len() < page_size {
        return Err("invalid sqlite page size".into());
    }
    let page_count = u32::try_from(db.len() / page_size)?;
    let page1 = db.get(..page_size).ok_or("missing page 1")?;
    let nonce: u32 = 0x1122_3344;
    let mut cksum: u32 = nonce;
    let mut x = page_size.saturating_sub(200);
    while x > 0 {
        let byte = *page1.get(x).ok_or("page checksum offset out of range")?;
        cksum = cksum.wrapping_add(u32::from(byte));
        x = x.saturating_sub(200);
    }
    let mut journal = Vec::with_capacity(512 + 4 + page_size + 4);
    journal.extend_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
    journal.extend_from_slice(&1u32.to_be_bytes());
    journal.extend_from_slice(&nonce.to_be_bytes());
    journal.extend_from_slice(&page_count.to_be_bytes());
    journal.extend_from_slice(&512u32.to_be_bytes());
    journal.extend_from_slice(&u32::try_from(page_size)?.to_be_bytes());
    journal.resize(512, 0u8);
    journal.extend_from_slice(&1u32.to_be_bytes());
    journal.extend_from_slice(page1);
    journal.extend_from_slice(&cksum.to_be_bytes());
    let mut os = db_path.as_os_str().to_os_string();
    os.push("-journal");
    let journal_path = PathBuf::from(os);
    fs::write(&journal_path, &journal)?;
    Ok(journal_path)
}

#[cfg(feature = "record-store")]
#[test]
fn record_store_chooser_index_updates_incrementally_and_fails_closed_on_hot_journal() -> TestResult
{
    let scratch = Scratch::fresh()?;
    let layout = synthetic();
    let vault_path = scratch.0.join("vault.rkpv");
    let index_path = scratch.0.join("chooser.sqlite");
    let index_key = Zeroizing::new([0x5au8; 32]);
    let secret = format!("provider-record-store-{NOW}");
    let alpha_origin = "https://alpha.example.test";
    let beta_origin = "https://beta.example.test";
    let gamma_origin = "https://gamma.example.test";

    let (mut vault, _kit) =
        Vault::create_record_store(&vault_path, &secret, "Personal", KdfParams::minimum())?;
    let collection = vault
        .collections()?
        .into_iter()
        .next()
        .ok_or("no collection")?
        .id;
    vault.attach_web_chooser_index(index_path.clone(), Zeroizing::new(*index_key));
    vault.rebuild_web_chooser_index()?;

    // Incremental saves update the encrypted chooser index automatically without rebuilding.
    let alpha_id = vault
        .save(
            draft(&collection, 1, alpha_origin.to_string(), &secret),
            NOW,
        )?
        .id;
    let beta_id = vault
        .save(
            draft(&collection, 2, beta_origin.to_string(), &secret),
            NOW + 1,
        )?
        .id;
    let root = Zeroizing::new(*vault.export_root_key()?.expose());

    // Edit beta's origin to gamma; alpha stays untouched and beta leaves the index.
    let mut edited = draft(&collection, 2, gamma_origin.to_string(), &secret);
    edited.id = Some(beta_id.clone());
    let _saved_edit = vault.save(edited, NOW + 2)?;
    drop(vault);

    let alpha_candidates: Value = serde_json::from_slice(&crate::password_candidates_at(
        &vault_path,
        &index_path,
        &index_key,
        &layout,
        root.as_ref(),
        alpha_origin,
    )?)?;
    assert_eq!(
        alpha_candidates
            .pointer("/passwords/0/record_id")
            .and_then(Value::as_str),
        Some(alpha_id.as_str())
    );
    let beta_candidates: Value = serde_json::from_slice(&crate::password_candidates_at(
        &vault_path,
        &index_path,
        &index_key,
        &layout,
        root.as_ref(),
        beta_origin,
    )?)?;
    assert_eq!(
        beta_candidates
            .get("passwords")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0)
    );
    let gamma_candidates: Value = serde_json::from_slice(&crate::password_candidates_at(
        &vault_path,
        &index_path,
        &index_key,
        &layout,
        root.as_ref(),
        gamma_origin,
    )?)?;
    assert_eq!(
        gamma_candidates
            .pointer("/passwords/0/record_id")
            .and_then(Value::as_str),
        Some(beta_id.as_str())
    );
    let android_gamma = ops::list_indexed_web_logins(
        &vault_path,
        &index_path,
        &index_key,
        &layout,
        root.as_ref(),
        &target(gamma_origin),
    )?;
    assert_eq!(
        android_gamma
            .pointer("/logins/0/id")
            .and_then(Value::as_str),
        Some(beta_id.as_str())
    );
    let filled = password_fill_at(
        &vault_path,
        &layout,
        root.as_ref(),
        &beta_id,
        gamma_origin,
        Some(USER),
    )?;
    assert_fill(&filled, "user", &secret)?;

    // Missing vault fails closed with NotFound and never creates a file.
    let missing_path = scratch.0.join("missing.rkpv");
    let missing_err = Session::open_read_only(&missing_path, &layout, root.as_ref())
        .err()
        .ok_or("missing vault must fail")?;
    assert_eq!(missing_err.status, Status::NotFound);
    assert!(!missing_path.exists());

    // Hot DELETE rollback journal on the vault forces every read-only provider entrypoint to fail closed
    // without touching either the database or its journal.
    let db_before = fs::read(&vault_path)?;
    let journal_path = write_hot_rollback_journal(&vault_path)?;
    let journal_before = fs::read(&journal_path)?;
    for failure in [
        crate::password_candidates_at(
            &vault_path,
            &index_path,
            &index_key,
            &layout,
            root.as_ref(),
            alpha_origin,
        )
        .err()
        .ok_or("password_candidates_at must refuse hot journal")?,
        password_fill_at(
            &vault_path,
            &layout,
            root.as_ref(),
            &alpha_id,
            alpha_origin,
            Some(USER),
        )
        .err()
        .ok_or("password_fill_at must refuse hot journal")?,
        ops::reveal_login(
            &vault_path,
            &layout,
            root.as_ref(),
            &alpha_id,
            &target(alpha_origin),
        )
        .err()
        .ok_or("reveal_login must refuse hot journal")?,
        ops::list_indexed_web_logins(
            &vault_path,
            &index_path,
            &index_key,
            &layout,
            root.as_ref(),
            &target(alpha_origin),
        )
        .err()
        .ok_or("list_indexed_web_logins must refuse hot journal")?,
        ops::list_nominated_logins(
            &vault_path,
            &layout,
            root.as_ref(),
            &target(alpha_origin),
            &[alpha_id.as_str()],
        )
        .err()
        .ok_or("list_nominated_logins must refuse hot journal")?,
        Session::open_read_only(&vault_path, &layout, root.as_ref())
            .err()
            .ok_or("open_read_only must refuse hot journal")?,
    ] {
        assert_eq!(failure.status, Status::RecoveryRequired);
        assert_eq!(failure.code, "recovery_required");
        assert_eq!(
            failure.detail,
            rightkit_password_vault::RECOVERY_REQUIRED_REASON
        );
    }
    assert_eq!(fs::read(&vault_path)?, db_before);
    assert_eq!(fs::read(&journal_path)?, journal_before);

    // Owner open recovers the hot journal and deletes the journal file; providers succeed again.
    let recovered = Vault::open_owner(&vault_path)?;
    drop(recovered);
    assert!(!journal_path.exists());
    let after_recovery = password_fill_at(
        &vault_path,
        &layout,
        root.as_ref(),
        &alpha_id,
        alpha_origin,
        Some(USER),
    )?;
    assert_fill(&after_recovery, "user", &secret)?;

    // Hot rollback journal on the chooser index itself also fails closed without touching files.
    let idx_before = fs::read(&index_path)?;
    let idx_journal = write_hot_rollback_journal(&index_path)?;
    let idx_journal_before = fs::read(&idx_journal)?;
    let idx_failure = crate::password_candidates_at(
        &vault_path,
        &index_path,
        &index_key,
        &layout,
        root.as_ref(),
        alpha_origin,
    )
    .err()
    .ok_or("chooser index hot journal must fail closed")?;
    assert_eq!(idx_failure.status, Status::RecoveryRequired);
    assert_eq!(
        idx_failure.detail,
        rightkit_password_vault::RECOVERY_REQUIRED_REASON
    );
    assert_eq!(fs::read(&index_path)?, idx_before);
    assert_eq!(fs::read(&idx_journal)?, idx_journal_before);
    Ok(())
}

#[cfg(feature = "record-store")]
#[test]
fn restored_record_store_supports_exact_first_passkey_assertion_after_restore() -> TestResult {
    use rightkit_passkeys as pk;

    let scratch = Scratch::fresh()?;
    let layout = synthetic();
    let restored_path = scratch.0.join("restored.rkpv");
    let secret = format!("provider-passkey-restore-{NOW}");
    let (mut vault, _kit) = Vault::create_in_memory(&secret, "Personal", KdfParams::minimum())?;
    let collection = vault
        .collections()?
        .into_iter()
        .next()
        .ok_or("no collection")?
        .id;
    let create_ctx = pk::ClientContext {
        caller: pk::Caller::Web {
            origin: "https://example.com".to_string(),
        },
        psl: &crate::caller::SUFFIXES,
        policy: pk::MatchPolicy::default(),
        client_data: pk::ClientData::Hash([0x42u8; 32]),
        user: pk::UserProof::Verification,
        now_unix: NOW,
    };
    let created = pk::create(
        &pk::CreationOptions {
            rp_id: Some("example.com".to_string()),
            user_handle: vec![0x10, 0x20, 0x30, 0x40],
            user_name: USER.to_string(),
            user_display_name: "Fixture User".to_string(),
            algorithms: vec![pk::ALG_ES256],
            exclude_credentials: Vec::new(),
            user_verification: pk::UserVerification::Required,
            backup: pk::Backup::Synced { backed_up: true },
            extensions: pk::CreationExtensions::default(),
        },
        &create_ctx,
        &[],
    )?;
    let credential_id = created.credential.credential_id().to_vec();
    let record_json = String::from_utf8(created.credential.to_json_bytes()?.to_vec())?;
    let mut passkey_secrets = BTreeMap::new();
    let _prev = passkey_secrets.insert(
        layout.passkey_record_field.clone(),
        SecretString::new(record_json),
    );
    let _saved = vault.save(
        ItemDraft {
            id: None,
            collection,
            kind: ItemKind::Passkey,
            title: "Restored Passkey".to_string(),
            username: Some(USER.to_string()),
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secrets: passkey_secrets,
            meta: None,
            keep_history: true,
        },
        NOW,
    )?;
    let root = Zeroizing::new(*vault.export_root_key()?.expose());
    vault.stage_record_store(&restored_path)?;
    drop(vault);

    let session = Session::open_read_only(&restored_path, &layout, root.as_ref())?;
    let identities: Value = serde_json::from_slice(&session.identities_json()?)?;
    assert_eq!(
        identities
            .pointer("/passkeys/0/fillable")
            .and_then(Value::as_bool),
        Some(true)
    );
    let unverified = session
        .passkey_assert_json("example.com", &[0x99u8; 32], &credential_id, false)
        .err()
        .ok_or("unverified passkey assertion must fail")?;
    assert_eq!(unverified.status, Status::NotVerified);
    let wrong_rp = session
        .passkey_assert_json("evil.example.org", &[0x99u8; 32], &credential_id, true)
        .err()
        .ok_or("wrong rp passkey assertion must fail")?;
    assert_eq!(wrong_rp.status, Status::NoCredential);

    let assertion: Value = serde_json::from_slice(&session.passkey_assert_json(
        "example.com",
        &[0x99u8; 32],
        &credential_id,
        true,
    )?)?;
    assert!(assertion
        .get("signature")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty()));
    assert!(assertion
        .get("authenticator_data")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty()));
    Ok(())
}
