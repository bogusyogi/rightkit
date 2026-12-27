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
