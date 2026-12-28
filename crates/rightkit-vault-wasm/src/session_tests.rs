//! Tests of the queue a stored vault keeps (`Core::acknowledge`, and the pending revisions `build_delta` never deletes).
//! They run offline on synthetic data against an in-memory store double, which applies each delta the way the browser's
//! one storage transaction does: put rows, delete rows, enqueue, dequeue.

use std::collections::BTreeMap;
use std::error::Error;

use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::Core;
use crate::error::Code;
use crate::prf::{canary_open, canary_seal, PrfInput};

type TestRes<T = ()> = Result<T, Box<dyn Error>>;

const PASSWORD: &str = "synthetic test password";
const KDF: &str = r#"{"memoryKib":19456,"iterations":2,"lanes":1}"#;

/// The browser's records for one vault: the header, the collections, one row per stored revision, and the queue.
#[derive(Default)]
struct Store {
    meta: Value,
    collections: Vec<Value>,
    revisions: BTreeMap<String, Value>,
    queue: Vec<Value>,
}

impl Store {
    /// Apply one delta, as one transaction would.
    fn apply(&mut self, delta: &Value) -> TestRes {
        for collection in list(delta, "putCollections")? {
            let id = text(&collection, "id")?;
            self.collections
                .retain(|c| c.get("id").and_then(Value::as_str) != Some(id.as_str()));
            self.collections.push(collection);
        }
        for row in list(delta, "putRevisions")? {
            let id = text(&row, "revisionId")?;
            self.revisions.insert(id, row);
        }
        for id in strings(delta, "deleteRevisionIds")? {
            self.revisions.remove(&id);
        }
        for op in list(delta, "enqueue")? {
            self.queue.push(op);
        }
        let dequeue = strings(delta, "dequeue")?;
        self.queue
            .retain(|op| match op.get("opId").and_then(Value::as_str) {
                Some(id) => !dequeue.iter().any(|d| d == id),
                None => true,
            });
        Ok(())
    }

    /// The stored vault as `Core::open` reads it.
    fn persisted(&self) -> Value {
        json!({
            "meta": self.meta.clone(),
            "collections": self.collections.clone(),
            "revisions": self.revisions.values().cloned().collect::<Vec<Value>>(),
            "queue": self.queue.clone(),
        })
    }
}

struct Session {
    core: Core,
    store: Store,
    kit: String,
}

fn ensure(ok: bool, what: &'static str) -> TestRes {
    if ok {
        Ok(())
    } else {
        Err(what.into())
    }
}

fn text(value: &Value, key: &str) -> TestRes<String> {
    Ok(value
        .get(key)
        .and_then(Value::as_str)
        .ok_or("a field is missing or not text")?
        .to_string())
}

fn list(value: &Value, key: &str) -> TestRes<Vec<Value>> {
    Ok(value
        .get(key)
        .and_then(Value::as_array)
        .ok_or("a list is missing")?
        .clone())
}

fn strings(value: &Value, key: &str) -> TestRes<Vec<String>> {
    let mut out = Vec::new();
    for item in list(value, key)? {
        out.push(item.as_str().ok_or("a list entry is not text")?.to_string());
    }
    Ok(out)
}

/// Open a stored vault. The core is never handed the store's rows except as JSON, as in the browser.
fn reopen(store: &Store, kit: &str) -> TestRes<Core> {
    Ok(Core::open(
        &store.persisted().to_string(),
        Zeroizing::new(PASSWORD.to_string()),
        Some(Zeroizing::new(kit.to_string())),
    )?)
}

fn start() -> TestRes<Session> {
    let (core, result) = Core::create(
        Zeroizing::new(PASSWORD.to_string()),
        KDF,
        "device_test",
        1000.0,
    )?;
    let value: Value = serde_json::from_str(&result)?;
    let persisted = value.get("persisted").ok_or("no stored vault")?;
    let mut store = Store {
        meta: persisted.get("meta").ok_or("no header")?.clone(),
        ..Store::default()
    };
    store.collections = list(persisted, "collections")?;
    Ok(Session {
        core,
        store,
        kit: text(&value, "kit")?,
    })
}

impl Session {
    /// Save an item (a new one when `id` is `None`). Returns the item id and the new head revision.
    fn save(&mut self, id: Option<&str>, title: &str, now: f64) -> TestRes<(String, String)> {
        let first = self.store.collections.first().ok_or("no collection")?;
        let mut draft = json!({
            "collection": text(first, "id")?,
            "kind": "login",
            "title": title,
            "origins": [],
            "fields": {},
            "secrets": {},
        });
        if let Some(id) = id {
            let fields = draft.as_object_mut().ok_or("not an object")?;
            fields.insert("id".to_string(), json!(id));
        }
        let out = self.core.save(Zeroizing::new(draft.to_string()), now)?;
        let value: Value = serde_json::from_str(&out)?;
        let delta = value.get("delta").ok_or("no delta")?;
        self.store.apply(delta)?;
        let item = text(value.get("item").ok_or("no item")?, "id")?;
        let head = list(delta, "putRevisions")?
            .first()
            .ok_or("no new revision")
            .and_then(|row| text(row, "revisionId").map_err(|_| "no revision id"))?;
        Ok((item, head))
    }

    /// Delete an item. Returns the tombstone revision.
    fn remove(&mut self, item: &str, now: f64) -> TestRes<String> {
        let out = self.core.remove(item, now)?;
        let value: Value = serde_json::from_str(&out)?;
        let delta = value.get("delta").ok_or("no delta")?;
        self.store.apply(delta)?;
        let row = list(delta, "putRevisions")?
            .first()
            .cloned()
            .ok_or("no tombstone")?;
        text(&row, "revisionId")
    }

    /// Acknowledge a queued revision and write the delta the way the browser does.
    fn ack(&mut self, revision: &str) -> TestRes {
        let out = self.core.acknowledge(revision)?;
        let value: Value = serde_json::from_str(&out)?;
        self.store.apply(&value)
    }

    fn head(&self, item: &str) -> TestRes<String> {
        let out = self.core.get(item)?;
        let value: Value = serde_json::from_str(&out)?;
        text(&value, "revision")
    }

    fn reopen(&mut self) -> TestRes {
        self.core = reopen(&self.store, &self.kit)?;
        Ok(())
    }

    /// Every queued operation still has its row with bytes.
    fn check_queued_bytes(&self) -> TestRes {
        for op in &self.store.queue {
            let revision = text(op, "revisionId")?;
            let row = self
                .store
                .revisions
                .get(&revision)
                .ok_or("a queued revision has no row")?;
            let has_bytes = row.get("bytes").is_some_and(|b| !b.is_null());
            ensure(has_bytes, "a queued revision has no bytes")?;
        }
        Ok(())
    }

    fn holds(&self, revision: &str) -> bool {
        self.store.revisions.contains_key(revision)
    }
}

#[test]
fn save_twice_before_send_keeps_the_unsent_revision() -> TestRes {
    let mut s = start()?;
    let (item, r1) = s.save(None, "first", 1001.0)?;
    let (_, r2) = s.save(Some(item.as_str()), "second", 1002.0)?;
    s.check_queued_bytes()?;
    ensure(
        s.holds(&r1) && s.holds(&r2),
        "a queued revision was deleted",
    )?;
    ensure(s.store.queue.len() == 2, "expected two queued operations")?;
    s.ack(&r1)?;
    ensure(!s.holds(&r1), "a replaced, acknowledged revision was kept")?;
    s.check_queued_bytes()?;
    s.ack(&r2)?;
    ensure(s.holds(&r2), "the head was deleted")?;
    ensure(s.store.queue.is_empty(), "the queue is not empty")?;
    ensure(s.head(&item)? == r2, "the head moved")
}

#[test]
fn save_three_times_keeps_every_queued_revision_until_acknowledged() -> TestRes {
    let mut s = start()?;
    let (item, r1) = s.save(None, "first", 1001.0)?;
    let (_, r2) = s.save(Some(item.as_str()), "second", 1002.0)?;
    let (_, r3) = s.save(Some(item.as_str()), "third", 1003.0)?;
    ensure(
        s.holds(&r1) && s.holds(&r2) && s.holds(&r3),
        "a queued revision was deleted",
    )?;
    ensure(s.store.queue.len() == 3, "expected three queued operations")?;
    s.check_queued_bytes()?;
    // The middle revision is acknowledged first: it is no longer a head, so its row goes.
    s.ack(&r2)?;
    ensure(!s.holds(&r2), "an acknowledged, replaced revision was kept")?;
    ensure(
        s.holds(&r1) && s.holds(&r3),
        "a still-queued revision was deleted",
    )?;
    s.check_queued_bytes()?;
    s.ack(&r1)?;
    ensure(!s.holds(&r1), "an acknowledged, replaced revision was kept")?;
    s.check_queued_bytes()?;
    s.ack(&r3)?;
    ensure(s.holds(&r3), "the head was deleted")?;
    ensure(s.store.queue.is_empty(), "the queue is not empty")?;
    ensure(s.head(&item)? == r3, "the head moved")
}

#[test]
fn acknowledging_the_head_first_keeps_it_until_the_replaced_revision_is_acknowledged() -> TestRes {
    let mut s = start()?;
    let (item, r1) = s.save(None, "first", 1001.0)?;
    let (_, r2) = s.save(Some(item.as_str()), "second", 1002.0)?;
    s.ack(&r2)?;
    ensure(s.holds(&r2), "the acknowledged head was deleted")?;
    ensure(
        s.holds(&r1),
        "a queued revision was deleted before its acknowledgement",
    )?;
    s.check_queued_bytes()?;
    s.ack(&r1)?;
    ensure(!s.holds(&r1), "an acknowledged, replaced revision was kept")?;
    ensure(s.head(&item)? == r2, "the head moved")
}

#[test]
fn delete_after_save_keeps_the_queued_revision() -> TestRes {
    let mut s = start()?;
    let (item, r1) = s.save(None, "first", 1001.0)?;
    let tombstone = s.remove(&item, 1002.0)?;
    ensure(s.holds(&r1), "a queued revision was deleted by the delete")?;
    ensure(s.holds(&tombstone), "the tombstone was not stored")?;
    s.check_queued_bytes()?;
    s.ack(&r1)?;
    ensure(!s.holds(&r1), "an acknowledged, replaced revision was kept")?;
    s.ack(&tombstone)?;
    ensure(s.holds(&tombstone), "the tombstone head was deleted")?;
    ensure(s.store.queue.is_empty(), "the queue is not empty")
}

#[test]
fn reopen_between_steps_keeps_the_queue() -> TestRes {
    let mut s = start()?;
    let (item, r1) = s.save(None, "first", 1001.0)?;
    s.reopen()?;
    let (_, r2) = s.save(Some(item.as_str()), "second", 1002.0)?;
    s.reopen()?;
    ensure(
        s.holds(&r1) && s.holds(&r2),
        "a queued revision was lost on reopen",
    )?;
    s.check_queued_bytes()?;
    // The reopened core still knows r1 is queued, so it deletes nothing else and acknowledges r1.
    s.ack(&r1)?;
    ensure(!s.holds(&r1), "an acknowledged, replaced revision was kept")?;
    s.reopen()?;
    ensure(s.store.queue.len() == 1, "the queue did not survive reopen")?;
    s.check_queued_bytes()?;
    s.ack(&r2)?;
    s.reopen()?;
    ensure(s.store.queue.is_empty(), "the queue is not empty")?;
    ensure(s.head(&item)? == r2, "the head moved across reopen")
}

#[test]
fn a_replaced_head_is_deleted_once_it_was_acknowledged() -> TestRes {
    let mut s = start()?;
    let (item, r1) = s.save(None, "first", 1001.0)?;
    s.ack(&r1)?;
    ensure(s.holds(&r1), "the acknowledged head was deleted")?;
    let (_, r2) = s.save(Some(item.as_str()), "second", 1002.0)?;
    ensure(!s.holds(&r1), "a replaced, acknowledged head was kept")?;
    ensure(s.holds(&r2), "the new head was not stored")
}

#[test]
fn acknowledge_refuses_an_unqueued_or_repeated_revision() -> TestRes {
    let mut s = start()?;
    let (_, r1) = s.save(None, "first", 1001.0)?;
    s.ack(&r1)?;
    ensure(
        s.core.acknowledge(&r1).is_err(),
        "a repeated acknowledgement was accepted",
    )?;
    ensure(
        s.core.acknowledge("rev_never_queued").is_err(),
        "an unqueued revision was accepted",
    )?;
    ensure(
        s.store.queue.is_empty(),
        "a refused acknowledgement changed the queue",
    )?;
    ensure(s.holds(&r1), "a refused acknowledgement deleted a row")
}

#[test]
fn open_refuses_a_queued_revision_without_its_bytes() -> TestRes {
    let mut s = start()?;
    s.save(None, "first", 1001.0)?;
    let queued = text(s.store.queue.first().ok_or("nothing queued")?, "revisionId")?;
    s.store.revisions.remove(&queued);
    let refused = Core::open(
        &s.store.persisted().to_string(),
        Zeroizing::new(PASSWORD.to_string()),
        Some(Zeroizing::new(s.kit.clone())),
    );
    match refused {
        Ok(_) => Err("a vault with a queued revision missing its row was opened".into()),
        Err(error) => ensure(
            error.code() == Code::Format,
            "the refusal was not the missing-row format refusal",
        ),
    }
}

#[test]
fn seeds_are_never_revealed_make_a_code_under_either_name_and_survive_an_edit() -> TestRes {
    const SEED: &str = "JBSWY3DPEHPK3PXP";
    let mut s = start()?;
    let collection = text(s.store.collections.first().ok_or("no collection")?, "id")?;
    for name in ["totp_seed", "totp"] {
        let mut secrets = BTreeMap::from([(name, SEED), ("password", "made up")]);
        secrets.insert("hotp_seed", SEED);
        let draft = json!({
            "collection": collection, "kind": "login", "title": name,
            "origins": [], "fields": {}, "secrets": secrets,
        });
        let made = s.core.save(Zeroizing::new(draft.to_string()), 1001.0)?;
        let out: Value = serde_json::from_str(&made)?;
        let item = out.get("item").ok_or("no item")?;
        let id = text(item, "id")?;
        ensure(
            item.get("hasCode") == Some(&json!(true)),
            "the item has a code",
        )?;
        for hidden in [name, "hotp_seed", "passkey_record", "attachment.a1"] {
            let code = s.core.reveal(&id, hidden).err().map(|e| e.code());
            ensure(code == Some(Code::Invalid), "a hidden secret was answered")?;
        }
        s.core.totp(&id, 1002.0)?;

        let edit = json!({
            "id": id, "collection": collection, "kind": "login", "title": "edited",
            "origins": [], "fields": {}, "secrets": {},
            "keepSecrets": [name, "hotp_seed", "password"],
        });
        s.core.save(Zeroizing::new(edit.to_string()), 1003.0)?;
        ensure(
            s.core.reveal(&id, "password")?.as_str() == "made up",
            "the kept password",
        )?;
        s.core.totp(&id, 1004.0)?;
    }
    Ok(())
}

#[test]
fn prf_seal_open_round_trip_and_refusals() -> TestRes {
    let mut s = start()?;
    let (item_id, _rev) = s.save(None, "prf item", 1001.0)?;
    let account = text(&s.store.meta, "vaultId")?;
    let device_id = text(&s.store.meta, "deviceId")?;
    let salt_hex = "ab".repeat(32);
    let prf_out = [0x42u8; 32];
    let wrong_out = [0x43u8; 32];
    let vault_ctx = json!({
        "version": 1,
        "account": account,
        "deviceId": device_id,
        "credentialId": "cred_test_1",
        "purpose": "vault",
    })
    .to_string();
    let canary_ctx = json!({
        "version": 1,
        "account": account,
        "deviceId": device_id,
        "credentialId": "cred_test_1",
        "purpose": "canary",
    })
    .to_string();

    // A freshly created core does not keep the root key for PRF sealing; password + Secret Key open is required.
    let create_refused = s.core.seal_for_prf(
        Zeroizing::new(prf_out.to_vec()),
        &vault_ctx,
        &salt_hex,
        None,
    );
    ensure(
        create_refused.err().map(|e| e.code()) == Some(Code::PairOrder),
        "a created core sealed for PRF without a password open",
    )?;

    // Open with password + Secret Key, seal PRF envelope and canary, then open with PRF.
    let opened = reopen(&s.store, &s.kit)?;
    let envelope = opened.seal_for_prf(
        Zeroizing::new(prf_out.to_vec()),
        &vault_ctx,
        &salt_hex,
        None,
    )?;
    let canary = canary_seal(&PrfInput {
        output: &prf_out,
        context_json: &canary_ctx,
        kdf_salt_hex: &salt_hex,
    })?;
    ensure(
        canary_open(
            &PrfInput {
                output: &prf_out,
                context_json: &canary_ctx,
                kdf_salt_hex: &salt_hex,
            },
            &canary,
        )?,
        "canary did not open under matching PRF output",
    )?;
    ensure(
        !canary_open(
            &PrfInput {
                output: &wrong_out,
                context_json: &canary_ctx,
                kdf_salt_hex: &salt_hex,
            },
            &canary,
        )?,
        "canary opened under wrong PRF output",
    )?;
    // Purpose separation: a vault envelope never opens as a canary.
    ensure(
        !canary_open(
            &PrfInput {
                output: &prf_out,
                context_json: &canary_ctx,
                kdf_salt_hex: &salt_hex,
            },
            &envelope,
        )?,
        "vault envelope opened as canary",
    )?;

    let persisted_json = s.store.persisted().to_string();
    let mut prf_core = Core::open_with_prf(
        &persisted_json,
        &PrfInput {
            output: &prf_out,
            context_json: &vault_ctx,
            kdf_salt_hex: &salt_hex,
        },
        &envelope,
    )?;
    let fetched: Value = serde_json::from_str(&prf_core.get(&item_id)?)?;
    ensure(
        text(&fetched, "title")? == "prf item",
        "PRF-opened core did not read stored item",
    )?;
    // A PRF-opened core keeps no root key and cannot seal another PRF record.
    let reseal = prf_core.seal_for_prf(
        Zeroizing::new(prf_out.to_vec()),
        &vault_ctx,
        &salt_hex,
        None,
    );
    ensure(
        reseal.err().map(|e| e.code()) == Some(Code::PairOrder),
        "a PRF-opened core was allowed to seal another PRF record",
    )?;
    // A PRF-opened core can still save items and produce deltas.
    let collection = text(s.store.collections.first().ok_or("no collection")?, "id")?;
    let draft = json!({
        "collection": collection,
        "kind": "login",
        "title": "saved after prf",
        "origins": [],
        "fields": {},
        "secrets": {},
    });
    let saved = prf_core.save(Zeroizing::new(draft.to_string()), 1002.0)?;
    let saved_val: Value = serde_json::from_str(&saved)?;
    ensure(
        text(saved_val.get("item").ok_or("no item")?, "title")? == "saved after prf",
        "PRF-opened core did not save item",
    )?;

    // Wrong PRF output and wrong credential context both answer UnlockFailed.
    let wrong_prf = Core::open_with_prf(
        &persisted_json,
        &PrfInput {
            output: &wrong_out,
            context_json: &vault_ctx,
            kdf_salt_hex: &salt_hex,
        },
        &envelope,
    );
    ensure(
        wrong_prf.err().map(|e| e.code()) == Some(Code::UnlockFailed),
        "wrong PRF output was not refused with UnlockFailed",
    )?;
    let wrong_ctx = json!({
        "version": 1,
        "account": account,
        "deviceId": device_id,
        "credentialId": "cred_other",
        "purpose": "vault",
    })
    .to_string();
    let wrong_cred = Core::open_with_prf(
        &persisted_json,
        &PrfInput {
            output: &prf_out,
            context_json: &wrong_ctx,
            kdf_salt_hex: &salt_hex,
        },
        &envelope,
    );
    ensure(
        wrong_cred.err().map(|e| e.code()) == Some(Code::UnlockFailed),
        "wrong credential context was not refused with UnlockFailed",
    )?;

    // Stale PRF: envelope opens to a root key that cannot unwrap the stored collection key -> StalePrf.
    let mut stale_persisted = s.store.persisted();
    let first_col = stale_persisted
        .get_mut("collections")
        .and_then(Value::as_array_mut)
        .and_then(|arr| arr.first_mut())
        .and_then(Value::as_object_mut)
        .ok_or("no collection in persisted")?;
    let key_obj = first_col
        .get_mut("key")
        .and_then(Value::as_object_mut)
        .ok_or("no key object")?;
    key_obj.insert("c".to_string(), json!("00".repeat(48)));
    let stale_res = Core::open_with_prf(
        &stale_persisted.to_string(),
        &PrfInput {
            output: &prf_out,
            context_json: &vault_ctx,
            kdf_salt_hex: &salt_hex,
        },
        &envelope,
    );
    ensure(
        stale_res.err().map(|e| e.code()) == Some(Code::StalePrf),
        "stale PRF root key was not refused with StalePrf",
    )
}

#[test]
fn prepare_owner_claim_uses_rust_root_key_and_is_idempotent_across_retries() -> TestRes {
    let s = Session::create("correct-horse-battery-staple", "dev_initial")?;
    let first_json = s.core.prepare_owner_claim(None, None)?;
    let first: Value = serde_json::from_str(&first_json)?;

    let account = first
        .get("account")
        .and_then(Value::as_str)
        .ok_or("missing account")?;
    let device_id = first
        .get("deviceId")
        .and_then(Value::as_str)
        .ok_or("missing deviceId")?;
    let sign_key = first
        .get("ownerRootSignKey")
        .and_then(Value::as_str)
        .ok_or("missing ownerRootSignKey")?;
    let entry_json = first
        .get("entryJson")
        .and_then(Value::as_str)
        .ok_or("missing entryJson")?;
    let device_keys_json = first
        .get("deviceKeys")
        .ok_or("missing deviceKeys")?
        .to_string();

    ensure(
        sign_key.len() == 64,
        "ownerRootSignKey must be 64 hex chars",
    )?;
    let entry: Value = serde_json::from_str(entry_json)?;
    ensure(
        entry.get("seq") == Some(&json!(1)),
        "root entry seq must be 1",
    )?;
    ensure(
        entry.get("account") == Some(&json!(account)),
        "entry account mismatch",
    )?;
    ensure(
        entry.get("device") == Some(&json!(device_id)),
        "entry device mismatch",
    )?;
    ensure(
        entry.get("sign_key") == Some(&json!(sign_key)),
        "entry sign_key mismatch",
    )?;

    // Re-running with the stored sealed deviceKeys MUST reuse the exact same root signing key.
    let second_json = s
        .core
        .prepare_owner_claim(Some(device_id), Some(&device_keys_json))?;
    let second: Value = serde_json::from_str(&second_json)?;
    ensure(
        second.get("deviceId") == Some(&json!(device_id)),
        "retry deviceId changed",
    )?;
    ensure(
        second.get("ownerRootSignKey") == Some(&json!(sign_key)),
        "retry ownerRootSignKey changed",
    )?;
    ensure(
        second.get("entryJson") == Some(&json!(entry_json)),
        "retry entryJson changed",
    )?;

    // Half-pair arguments MUST be refused rather than silently minting fresh keys.
    ensure(
        s.core
            .prepare_owner_claim(Some(device_id), None)
            .err()
            .map(|e| e.code())
            == Some(Code::Invalid),
        "deviceId without deviceKeys was not refused",
    )?;
    ensure(
        s.core
            .prepare_owner_claim(None, Some(&device_keys_json))
            .err()
            .map(|e| e.code())
            == Some(Code::Invalid),
        "deviceKeys without deviceId was not refused",
    )?;
    ensure(
        s.core
            .prepare_owner_claim(Some(""), Some(""))
            .err()
            .map(|e| e.code())
            == Some(Code::Invalid),
        "empty strings were not refused",
    )
}
