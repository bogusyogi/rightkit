//! Offline proof for `rightkit-vault-wasm` 0.1.0 (RightPass W3-06 and W3-07), native build of the exported API.
//!
//! Every value is synthetic. Expected one-time codes are RFC 6238 appendix B (SHA-1, seed "12345678901234567890").
//! Each check prints `ok:` or `FAIL:`; any FAIL exits 1.

use std::cell::Cell;
use std::fmt::Debug;
use std::process::ExitCode;

use rightkit_vault_sync::{
    Action, ApproverSession, DeviceId, DeviceKeys, PairingOffer, PairingRequest, PairingReveal,
    RosterEntry, ZERO_HASH,
};
use rightkit_vault_wasm::{
    canary_open, canary_seal, generate_password, kdf_capacity_kib, roster_verify, BundleSeal, Code,
    Core, CoreError, PairingSession, PrfInput, RecoveryKeys, Transcript,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

const PASSWORD: &str = "synthetic password for the proof only";
const WRONG_PASSWORD: &str = "synthetic wrong password for the proof";
const SECRET_1: &str = "synthetic-secret-value-0001";
const SECRET_2: &str = "synthetic-secret-value-0002";
const SECRET_3: &str = "synthetic-secret-value-0003";
const SECRET_A: &str = "synthetic-secret-value-from-device-a";
const SECRET_B: &str = "synthetic-secret-value-from-device-b";
const KDF: &str = r#"{"memoryKib":19456,"iterations":2,"lanes":1}"#;
// RFC 6238: ASCII "12345678901234567890" in base32.
const RFC_SEED: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
const T0: f64 = 1_700_000_000.0;

/// The tally. Methods take `&self` (a `Cell`) so a check can wrap a call that also reports through the tally.
struct T {
    failed: Cell<u32>,
}

impl T {
    fn fail(&self) {
        self.failed.set(self.failed.get() + 1);
    }

    fn check(&self, name: &str, cond: bool) {
        if cond {
            println!("ok: {name}");
        } else {
            println!("FAIL: {name}");
            self.fail();
        }
    }

    fn ok<V, E: Debug>(&self, name: &str, result: Result<V, E>) -> Option<V> {
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                println!("FAIL: {name}: {e:?}");
                self.fail();
                None
            }
        }
    }

    /// The call must be refused with exactly this code.
    fn refused<V>(&self, name: &str, result: Result<V, CoreError>, code: Code) {
        match result {
            Ok(_) => {
                println!("FAIL: {name}: accepted");
                self.fail();
            }
            Err(e) => self.check(&format!("{name} ({})", e.code().as_str()), e.code() == code),
        }
    }
}

fn z(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

fn parse(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn array_len(value: &Value, key: &str) -> usize {
    value.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    !n.is_empty() && haystack.windows(n.len()).any(|w| w == n)
}

fn draft(collection: &str, title: &str, secrets: Value) -> Zeroizing<String> {
    Zeroizing::new(
        json!({
            "collection": collection,
            "kind": "login",
            "title": title,
            "username": "alice@example.test",
            "origins": ["https://example.test"],
            "fields": { "note": "synthetic" },
            "secrets": secrets,
        })
        .to_string(),
    )
}

fn edit(id: &str, collection: &str, title: &str, secrets: Value) -> Zeroizing<String> {
    Zeroizing::new(
        json!({
            "id": id,
            "collection": collection,
            "kind": "login",
            "title": title,
            "origins": ["https://example.test"],
            "secrets": secrets,
        })
        .to_string(),
    )
}

/// The browser's store, kept only by applying what the core returns: puts, then deletes, as `CiphertextStore.apply` does.
fn apply(persisted: &mut Value, delta: &Value) {
    let puts: Vec<Value> = delta
        .get("putRevisions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let deletes: Vec<String> = delta
        .get("deleteRevisionIds")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let Some(revisions) = persisted.get_mut("revisions").and_then(Value::as_array_mut) else {
        return;
    };
    for put in puts {
        let id = str_of(&put, "revisionId").map(str::to_string);
        revisions.retain(|r| str_of(r, "revisionId").map(str::to_string) != id);
        revisions.push(put);
    }
    revisions.retain(|r| str_of(r, "revisionId").is_none_or(|id| !deletes.iter().any(|d| d == id)));
}

fn revision_ids(persisted: &Value) -> Vec<String> {
    let mut ids: Vec<String> = persisted
        .get("revisions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|r| str_of(r, "revisionId").map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

fn kit_is_well_formed(kit: &str) -> bool {
    // "RK1" then 52 Crockford base32 symbols, a hyphen before each group of five.
    let body: Vec<char> = kit.chars().collect();
    body.len() == 66
        && kit.starts_with("RK1-")
        && kit
            .chars()
            .skip(3)
            .all(|c| c == '-' || "0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(c))
}

fn run(t: &T) -> Option<()> {
    // ---- create ---------------------------------------------------------------------------------------------
    t.check("kdf capacity is 212992 KiB", kdf_capacity_kib() == 212_992);
    t.refused(
        "short password refused",
        Core::create(z("short"), KDF, "dev_aaaa", T0),
        Code::Invalid,
    );
    t.refused(
        "cost below the minimum refused",
        Core::create(
            z(PASSWORD),
            r#"{"memoryKib":100,"iterations":2,"lanes":1}"#,
            "dev_aaaa",
            T0,
        ),
        Code::KdfOutOfRange,
    );
    t.refused(
        "cost above this build's capacity refused, not lowered",
        Core::create(
            z(PASSWORD),
            r#"{"memoryKib":1048576,"iterations":3,"lanes":4}"#,
            "dev_aaaa",
            T0,
        ),
        Code::KdfUnsupported,
    );
    t.refused(
        "negative time refused",
        Core::create(z(PASSWORD), KDF, "dev_aaaa", -1.0),
        Code::Invalid,
    );
    t.refused(
        "password over the bound refused",
        Core::create(Zeroizing::new("p".repeat(5000)), KDF, "dev_aaaa", T0),
        Code::Invalid,
    );

    let (mut a, result) = t.ok("create", Core::create(z(PASSWORD), KDF, "dev_aaaa", T0))?;
    let result = parse(&result)?;
    let kit = str_of(&result, "kit")?.to_string();
    let mut store = result.get("persisted")?.clone();
    t.check("kit has the Emergency Kit form", kit_is_well_formed(&kit));
    t.check(
        "persisted header is format 2, one collection, no revisions",
        str_of(store.get("meta")?, "format") == Some("rightkit-password-vault/2")
            && array_len(&store, "collections") == 1
            && array_len(&store, "revisions") == 0
            && str_of(store.get("meta")?, "deviceId") == Some("dev_aaaa"),
    );
    let persisted_text = store.to_string();
    t.check(
        "persisted text holds neither the password nor the kit",
        !persisted_text.contains(PASSWORD) && !persisted_text.contains(&kit),
    );
    t.check(
        "stored collection has oldKeys (the store requires the array)",
        store
            .get("collections")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .is_some_and(|c| c.get("oldKeys").is_some_and(Value::is_array)),
    );

    let collections = parse(&t.ok("collections", a.collections())?)?;
    let collection = str_of(collections.as_array()?.first()?, "id")?.to_string();
    t.check("a new vault is unlocked", a.is_unlocked());

    // ---- save, reveal -----------------------------------------------------------------------------------------
    let saved = parse(&t.ok(
        "save item 1",
        a.save(
            draft(
                &collection,
                "Example login",
                json!({ "password": SECRET_1, "totp_seed": RFC_SEED }),
            ),
            T0 + 10.0,
        ),
    )?)?;
    let item1 = str_of(saved.get("item")?, "id")?.to_string();
    let delta1 = saved.get("delta")?.clone();
    t.check(
        "save returns one new head, one queued operation, nothing to delete",
        array_len(&delta1, "putRevisions") == 1
            && array_len(&delta1, "enqueue") == 1
            && array_len(&delta1, "deleteRevisionIds") == 0
            && array_len(&delta1, "putCollections") == 0
            && delta1.get("meta").is_none(),
    );
    t.check(
        "the item names its secret fields but not their values",
        saved
            .get("item")
            .and_then(|i| i.get("secretFields"))
            .and_then(Value::as_array)
            .is_some_and(|f| f.len() == 2),
    );
    apply(&mut store, &delta1);

    let revealed = t.ok("reveal", a.reveal(&item1, "password"))?;
    t.check(
        "reveal returns what was saved",
        revealed.as_str() == SECRET_1,
    );
    drop(revealed);
    let list_text = t.ok("list", a.list())?;
    let get_text = t.ok("get", a.get(&item1))?;
    t.check(
        "list, get and the save result never hold a secret value",
        !list_text.contains(SECRET_1)
            && !get_text.contains(SECRET_1)
            && !saved.to_string().contains(SECRET_1),
    );
    t.check(
        "list rows carry the head revision id as a string",
        parse(&list_text)?
            .as_array()
            .and_then(|r| r.first())
            .and_then(|r| str_of(r, "revision"))
            .is_some_and(|r| r.starts_with("rev_")),
    );
    t.refused(
        "unknown secret field",
        a.reveal(&item1, "no_such_field"),
        Code::Unknown,
    );
    t.refused(
        "unknown item",
        a.reveal("item_nope", "password"),
        Code::Unknown,
    );
    t.refused("malformed id", a.get("bad id!"), Code::Invalid);
    let found = parse(&t.ok("search", a.search_titles("example"))?)?;
    t.check(
        "search returns ids and titles only",
        found.as_array().is_some_and(|h| h.len() == 1)
            && found.as_array()?.first().is_some_and(|h| {
                str_of(h, "title") == Some("Example login")
                    && h.as_object().is_some_and(|o| o.len() == 2)
            }),
    );

    // An edit: the old head goes, the new one comes.
    let old_head = str_of(saved.get("item")?, "revision")?.to_string();
    let edited = parse(&t.ok(
        "edit item 1",
        a.save(
            edit(
                &item1,
                &collection,
                "Example login",
                json!({ "password": SECRET_2, "totp_seed": RFC_SEED }),
            ),
            T0 + 20.0,
        ),
    )?)?;
    let edit_delta = edited.get("delta")?.clone();
    t.check(
        "an edit puts the new head and deletes the replaced one",
        array_len(&edit_delta, "putRevisions") == 1
            && edit_delta
                .get("deleteRevisionIds")
                .and_then(Value::as_array)
                .is_some_and(|d| {
                    d.len() == 1 && d.first().and_then(Value::as_str) == Some(old_head.as_str())
                }),
    );
    apply(&mut store, &edit_delta);
    t.check(
        "the edit replaced the secret",
        t.ok("reveal 2", a.reveal(&item1, "password"))?.as_str() == SECRET_2,
    );

    // ---- one-time codes (RFC 6238) --------------------------------------------------------------------------
    let code = parse(&t.ok("totp at 59", a.totp(&item1, 59.0))?)?;
    t.check(
        "base32 seed, 6 digits, T=59 -> 287082, valid for 1 s",
        str_of(&code, "code") == Some("287082")
            && code.get("validForSeconds").and_then(Value::as_u64) == Some(1),
    );
    let uri = format!(
        "otpauth://totp/Synthetic:alice?secret={RFC_SEED}&issuer=Synthetic&digits=8&period=30"
    );
    let totp_item = parse(&t.ok(
        "save totp item",
        a.save(
            draft(&collection, "Totp login", json!({ "totp_seed": uri })),
            T0 + 30.0,
        ),
    )?)?;
    apply(&mut store, totp_item.get("delta")?);
    let totp_id = str_of(totp_item.get("item")?, "id")?.to_string();
    for (time, expected) in [
        (59.0, "94287082"),
        (1_111_111_109.0, "07081804"),
        (1_234_567_890.0, "89005924"),
        (2_000_000_000.0, "69279037"),
    ] {
        let c = parse(&t.ok("totp", a.totp(&totp_id, time))?)?;
        t.check(
            &format!("otpauth seed, 8 digits, T={time} -> {expected}"),
            str_of(&c, "code") == Some(expected),
        );
    }
    t.refused(
        "an item with no seed has no code",
        a.totp("item_nope", 59.0),
        Code::Unknown,
    );
    t.refused(
        "an unsafe time is refused",
        a.totp(&totp_id, f64::NAN),
        Code::Invalid,
    );

    // ---- unlock from the stored records -----------------------------------------------------------------------
    let stored_text = store.to_string();
    t.check(
        "the store holds one envelope per head",
        array_len(&store, "revisions") == 2,
    );
    t.refused(
        "wrong password refused",
        Core::open(&stored_text, z(WRONG_PASSWORD), Some(z(&kit))),
        Code::UnlockFailed,
    );
    let other_kit = {
        let (other, other_result) = t.ok(
            "create a second vault",
            Core::create(z(PASSWORD), KDF, "dev_cccc", T0),
        )?;
        drop(other);
        str_of(&parse(&other_result)?, "kit")?.to_string()
    };
    t.refused(
        "wrong Secret Key refused",
        Core::open(&stored_text, z(PASSWORD), Some(z(&other_kit))),
        Code::UnlockFailed,
    );
    t.refused(
        "missing Secret Key asks for it",
        Core::open(&stored_text, z(PASSWORD), None),
        Code::SecretKeyNeeded,
    );
    t.refused(
        "malformed Secret Key refused",
        Core::open(&stored_text, z(PASSWORD), Some(z("RK1-NOT-A-KEY"))),
        Code::Invalid,
    );
    t.refused(
        "password over the bound refused on open",
        Core::open(
            &stored_text,
            Zeroizing::new("p".repeat(5000)),
            Some(z(&kit)),
        ),
        Code::Invalid,
    );
    let mut renamed = store.clone();
    if let Some(first) = renamed
        .get_mut("revisions")
        .and_then(Value::as_array_mut)
        .and_then(|r| r.first_mut())
    {
        first["itemId"] = json!("item_another");
    }
    t.refused(
        "a stored record that names another item refuses the open",
        Core::open(&renamed.to_string(), z(PASSWORD), Some(z(&kit))),
        Code::Format,
    );
    t.refused(
        "stored text that is not a vault refused",
        Core::open("{\"meta\":1}", z(PASSWORD), Some(z(&kit))),
        Code::Format,
    );
    let mut b = t.ok(
        "open from the stored records",
        Core::open(&stored_text, z(PASSWORD), Some(z(&kit))),
    )?;
    t.check(
        "the reopened vault reveals the stored secret",
        t.ok("reveal on b", b.reveal(&item1, "password"))?.as_str() == SECRET_2,
    );
    t.check("heap bytes is reported", b.heap_bytes() > 0);

    // ---- to_bytes / from_bytes --------------------------------------------------------------------------------
    let bytes = t.ok("to_bytes", a.to_bytes())?;
    t.check(
        "the file form holds no password and no secret value",
        !contains(&bytes, PASSWORD)
            && !contains(&bytes, SECRET_1)
            && !contains(&bytes, SECRET_2)
            && !contains(&bytes, &kit),
    );
    let c = t.ok(
        "from_bytes",
        Core::from_bytes(&bytes, z(PASSWORD), Some(z(&kit))),
    )?;
    t.check(
        "from_bytes opens the same vault",
        t.ok("reveal on c", c.reveal(&item1, "password"))?.as_str() == SECRET_2
            && c.list().ok() == a.list().ok(),
    );
    t.refused(
        "from_bytes with a wrong password refused",
        Core::from_bytes(&bytes, z(WRONG_PASSWORD), Some(z(&kit))),
        Code::UnlockFailed,
    );
    drop(c);

    // ---- envelope export and import ---------------------------------------------------------------------------
    // A second core opened from the same stored records stands in for a second device.
    let item3_saved = parse(&t.ok(
        "a saves item 3",
        a.save(
            draft(&collection, "Third item", json!({ "password": SECRET_3 })),
            T0 + 40.0,
        ),
    )?)?;
    let item3 = str_of(item3_saved.get("item")?, "id")?.to_string();
    let item3_rev = str_of(item3_saved.get("item")?, "revision")?.to_string();
    let env3 = t.ok("export item 3", a.export_revision(&item3, &item3_rev))?;
    t.check(
        "the envelope holds no secret value",
        !contains(&env3, SECRET_3),
    );
    let imported = parse(&t.ok("b imports item 3", b.import_revision(&env3, T0 + 41.0))?)?;
    let imported_delta = imported.get("delta")?;
    t.check(
        "a new item imports as attached with its head to store and no queued operation",
        str_of(&imported, "outcome") == Some("attached")
            && array_len(imported_delta, "putRevisions") == 1
            && array_len(imported_delta, "enqueue") == 0
            && array_len(imported_delta, "deleteRevisionIds") == 0,
    );
    t.check(
        "b reveals it",
        t.ok("reveal item 3 on b", b.reveal(&item3, "password"))?
            .as_str()
            == SECRET_3,
    );
    let again = parse(&t.ok("b imports it again", b.import_revision(&env3, T0 + 42.0))?)?;
    t.check(
        "a repeat is already_known with an empty delta",
        str_of(&again, "outcome") == Some("already_known")
            && array_len(again.get("delta")?, "putRevisions") == 0
            && array_len(again.get("delta")?, "deleteRevisionIds") == 0,
    );

    // An edit on a: b replaces its head.
    let b_head_before = str_of(&parse(&t.ok("get on b", b.get(&item1))?)?, "revision")?.to_string();
    let a_edit = parse(&t.ok(
        "a edits item 1",
        a.save(
            edit(
                &item1,
                &collection,
                "Example login",
                json!({ "password": SECRET_A }),
            ),
            T0 + 50.0,
        ),
    )?)?;
    let a_head = str_of(a_edit.get("item")?, "revision")?.to_string();
    let env_edit = t.ok("export the edit", a.export_revision(&item1, &a_head))?;
    let b_edit = parse(&t.ok(
        "b imports the edit",
        b.import_revision(&env_edit, T0 + 51.0),
    )?)?;
    t.check(
        "an edit imports as attached and replaces the old head in the delta",
        str_of(&b_edit, "outcome") == Some("attached")
            && b_edit
                .get("delta")
                .and_then(|d| d.get("deleteRevisionIds"))
                .and_then(Value::as_array)
                .is_some_and(|d| {
                    d.len() == 1
                        && d.first().and_then(Value::as_str) == Some(b_head_before.as_str())
                }),
    );
    t.check(
        "b reveals the imported edit",
        t.ok("reveal edit on b", b.reveal(&item1, "password"))?
            .as_str()
            == SECRET_A,
    );

    // Two edits from one parent: a conflict.
    let item1_now =
        str_of(&parse(&t.ok("get on b again", b.get(&item1))?)?, "revision")?.to_string();
    t.check("b and a agree on the head", item1_now == a_head);
    let b_own = parse(&t.ok(
        "b edits item 1 itself",
        b.save(
            edit(
                &item1,
                &collection,
                "Example login",
                json!({ "password": SECRET_B }),
            ),
            T0 + 60.0,
        ),
    )?)?;
    let a_second = parse(&t.ok(
        "a edits item 1 again",
        a.save(
            edit(
                &item1,
                &collection,
                "Example login",
                json!({ "password": SECRET_A }),
            ),
            T0 + 61.0,
        ),
    )?)?;
    let a_second_head = str_of(a_second.get("item")?, "revision")?.to_string();
    let env_second = t.ok(
        "export the second edit",
        a.export_revision(&item1, &a_second_head),
    )?;
    let b_conflict = parse(&t.ok(
        "b imports a concurrent edit",
        b.import_revision(&env_second, T0 + 62.0),
    )?)?;
    t.check(
        "a concurrent edit keeps both heads (nothing is deleted from the store)",
        array_len(b_conflict.get("delta")?, "putRevisions") == 1
            && array_len(b_conflict.get("delta")?, "deleteRevisionIds") == 0
            && b_own.get("delta").is_some(),
    );
    t.refused(
        "saving over a conflicted item answers conflict",
        b.save(
            edit(
                &item1,
                &collection,
                "Example login",
                json!({ "password": SECRET_B }),
            ),
            T0 + 63.0,
        ),
        Code::Conflict,
    );
    t.check("the conflicted item still reads", b.get(&item1).is_ok());

    // An altered envelope is refused; the real one then imports.
    let item4_saved = parse(&t.ok(
        "a saves item 4",
        a.save(
            draft(&collection, "Fourth item", json!({ "password": SECRET_1 })),
            T0 + 70.0,
        ),
    )?)?;
    let item4 = str_of(item4_saved.get("item")?, "id")?.to_string();
    let item4_rev = str_of(item4_saved.get("item")?, "revision")?.to_string();
    let env4 = t.ok("export item 4", a.export_revision(&item4, &item4_rev))?;
    let mut tampered = parse(&String::from_utf8(env4.clone()).ok()?)?;
    if let Some(body) = tampered.get_mut("body").and_then(|b| b.get_mut("c")) {
        if let Some(text) = body.as_str() {
            let mut chars: Vec<char> = text.chars().collect();
            if let Some(first) = chars.first_mut() {
                *first = if *first == '0' { '1' } else { '0' };
            }
            *body = Value::String(chars.into_iter().collect());
        }
    }
    t.refused(
        "an envelope with one altered hex digit is refused",
        b.import_revision(tampered.to_string().as_bytes(), T0 + 71.0),
        Code::Invalid,
    );
    t.check(
        "the refused envelope left nothing behind",
        b.get(&item4).is_err(),
    );
    t.check(
        "the unaltered envelope imports",
        parse(&t.ok("b imports item 4", b.import_revision(&env4, T0 + 72.0))?)
            .is_some_and(|r| str_of(&r, "outcome") == Some("attached")),
    );
    t.refused(
        "an envelope that is not an envelope is refused",
        b.import_revision(b"{\"nope\":true}", T0 + 73.0),
        Code::Format,
    );
    let (mut foreign, _) = t.ok(
        "create a foreign vault",
        Core::create(z(PASSWORD), KDF, "dev_dddd", T0),
    )?;
    t.refused(
        "another vault's envelope is refused",
        foreign.import_revision(&env4, T0 + 74.0),
        Code::Invalid,
    );

    // A delete travels as a tombstone.
    let removed = parse(&t.ok("a removes item 3", a.remove(&item3, T0 + 80.0))?)?;
    let tomb_delta = removed.get("delta")?;
    let tomb_rev = tomb_delta
        .get("putRevisions")
        .and_then(Value::as_array)
        .and_then(|r| r.first())
        .and_then(|r| str_of(r, "revisionId"))?
        .to_string();
    t.check(
        "a remove puts one tombstone, deletes the old head and queues one operation",
        array_len(tomb_delta, "putRevisions") == 1
            && array_len(tomb_delta, "deleteRevisionIds") == 1
            && array_len(tomb_delta, "enqueue") == 1
            && tomb_delta
                .get("putRevisions")
                .and_then(Value::as_array)
                .and_then(|r| r.first())
                .and_then(|r| r.get("tombstone"))
                .and_then(Value::as_bool)
                == Some(true),
    );
    t.refused(
        "a removed item reads as absent",
        a.get(&item3),
        Code::Unknown,
    );
    let env_tomb = t.ok("export the tombstone", a.export_revision(&item3, &tomb_rev))?;
    let b_tomb = parse(&t.ok(
        "b imports the tombstone",
        b.import_revision(&env_tomb, T0 + 81.0),
    )?)?;
    t.check(
        "the tombstone imports as attached",
        str_of(&b_tomb, "outcome") == Some("attached"),
    );
    t.refused(
        "b reads the item as absent too",
        b.get(&item3),
        Code::Unknown,
    );
    t.check(
        "b no longer lists it",
        !t.ok("list on b", b.list())?.contains(&item3),
    );

    // ---- lock clears --------------------------------------------------------------------------------------------
    a.lock();
    t.check("after lock the core is not unlocked", !a.is_unlocked());
    t.refused(
        "reveal after lock",
        a.reveal(&item1, "password"),
        Code::Locked,
    );
    t.refused("list after lock", a.list(), Code::Locked);
    t.refused(
        "save after lock",
        a.save(draft(&collection, "Late", json!({})), T0 + 90.0),
        Code::Locked,
    );
    t.refused(
        "export after lock",
        a.export_revision(&item1, &a_head),
        Code::Locked,
    );
    drop(a);
    drop(b);
    drop(foreign);

    // ---- generator --------------------------------------------------------------------------------------------
    let default_password = t.ok("generate", generate_password("{}"))?;
    t.check(
        "default password is 20 characters",
        default_password.chars().count() == 20,
    );
    let lower = t.ok(
        "generate lower only",
        generate_password(
            r#"{"length":16,"lower":true,"upper":false,"digits":false,"symbols":false}"#,
        ),
    )?;
    t.check(
        "a lower-case-only request gives only lower case",
        lower.chars().count() == 16 && lower.chars().all(|c| c.is_ascii_lowercase()),
    );
    t.refused(
        "a length below 8 refused",
        generate_password(r#"{"length":4}"#),
        Code::Invalid,
    );
    t.refused(
        "no character class refused",
        generate_password(r#"{"lower":false,"upper":false,"digits":false,"symbols":false}"#),
        Code::Invalid,
    );
    t.refused(
        "an unknown option refused",
        generate_password(r#"{"emoji":true}"#),
        Code::Invalid,
    );

    // ---- bounds -------------------------------------------------------------------------------------------------
    let (mut d, _) = t.ok(
        "create for the bounds",
        Core::create(z(PASSWORD), KDF, "dev_eeee", T0),
    )?;
    let d_cols = parse(&t.ok("collections on d", d.collections())?)?;
    let d_col = str_of(d_cols.as_array()?.first()?, "id")?.to_string();
    t.refused(
        "an item whose sealed envelope would exceed 1 MiB refused before the vault is touched",
        d.save(
            draft(&d_col, "Huge", json!({ "a": "x".repeat(60_000), "b": "x".repeat(60_000), "c": "x".repeat(60_000), "d": "x".repeat(60_000), "e": "x".repeat(60_000), "f": "x".repeat(60_000), "g": "x".repeat(60_000), "h": "x".repeat(60_000), "i": "x".repeat(60_000) })),
            T0,
        ),
        Code::Invalid,
    );
    t.refused(
        "a draft over 4 MiB refused",
        d.save(Zeroizing::new(" ".repeat(5 * 1024 * 1024)), T0),
        Code::Invalid,
    );
    t.refused(
        "an unknown draft key refused",
        d.save(
            z(r#"{"collection":"c","kind":"login","title":"t","extra":1}"#),
            T0,
        ),
        Code::Invalid,
    );
    t.check(
        "the refused saves left the vault empty",
        parse(&t.ok("list on d", d.list())?)?
            .as_array()
            .is_some_and(Vec::is_empty),
    );
    Some(())
}

// ==== W3-07 enrollment ===========================================================================================

const SLOT: &str = "00112233445566778899aabbccddeeff";
const OTHER_SLOT: &str = "ffeeddccbbaa99887766554433221100";
/// The recovery generation the approver seals into the bundle.
const GENERATION: u64 = 3;
/// 64 hex characters: the HKDF salt of a passkey record.
const PRF_SALT: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const PRF_OUTPUT: [u8; 32] = [0x42; 32];
const OTHER_PRF_OUTPUT: [u8; 32] = [0x43; 32];
const RECOVERY_CODE: &str = "RPR1-ABCDE-FGHJK-MNPQR-STVWX-YZ012-3";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn zb(bytes: &[u8]) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(bytes.to_vec())
}

fn u64_of(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

/// Change one hex digit of a text: the smallest alteration that still parses.
fn flip_hex(text: &str, at: usize) -> Option<String> {
    let mut chars: Vec<char> = text.chars().collect();
    let c = chars.get_mut(at)?;
    *c = if *c == '0' { '1' } else { '0' };
    Some(chars.into_iter().collect())
}

/// A vault, its Emergency Kit, one item, and the first device of its roster (the approver).
struct Scene {
    account: String,
    kit: String,
    store: Value,
    core: Core,
    keys: DeviceKeys,
    first: RosterEntry,
    item: String,
}

fn make_scene(t: &T) -> Option<Scene> {
    let (_created, result) = t.ok(
        "enroll: create the vault",
        Core::create(z(PASSWORD), KDF, "dev_root", T0),
    )?;
    let result = parse(&result)?;
    let kit = str_of(&result, "kit")?.to_string();
    let mut store = result.get("persisted")?.clone();
    let account = str_of(store.get("meta")?, "vaultId")?.to_string();
    let mut core = t.ok(
        "enroll: open it with the password and the Secret Key",
        Core::open(&store.to_string(), z(PASSWORD), Some(z(&kit))),
    )?;
    let collections = parse(&t.ok("enroll: collections", core.collections())?)?;
    let collection = str_of(collections.as_array()?.first()?, "id")?.to_string();
    let saved = parse(&t.ok(
        "enroll: save an item",
        core.save(
            draft(
                &collection,
                "Enrolled item",
                json!({ "password": SECRET_1 }),
            ),
            T0 + 1.0,
        ),
    )?)?;
    apply(&mut store, saved.get("delta")?);
    let item = str_of(saved.get("item")?, "id")?.to_string();
    let keys = t.ok("enroll: approver keys", DeviceKeys::generate())?;
    let first = RosterEntry::bootstrap(&account, &keys);
    Some(Scene {
        account,
        kit,
        store,
        core,
        keys,
        first,
        item,
    })
}

/// A pairing as far as the two six-digit codes.
struct Begun {
    session: PairingSession,
    approver: ApproverSession,
    request: PairingRequest,
    offer: PairingOffer,
    code: String,
    nonce_new: [u8; 16],
}

fn begin(t: &T, scene: &Scene) -> Option<Begun> {
    let (mut session, request_json) =
        t.ok("pairing: start", PairingSession::start(&scene.account))?;
    let wire = parse(&request_json)?;
    let request = PairingRequest {
        account: str_of(&wire, "account")?.to_string(),
        sign_key: unhex::<32>(str_of(&wire, "signKey")?)?,
        enc_key: unhex::<32>(str_of(&wire, "encKey")?)?,
        commit: str_of(&wire, "commit")?.to_string(),
    };
    let (mut approver, offer) = t.ok(
        "pairing: the approver begins",
        ApproverSession::begin(scene.keys.id(), scene.keys.id(), &request),
    )?;
    let offer_json = json!({
        "approver": offer.approver.as_str(),
        "root": offer.root.as_str(),
        "nonceApprover": hex(&offer.nonce_approver),
    })
    .to_string();
    let reply = parse(&t.ok(
        "pairing: the new device takes the offer",
        session.receive_offer(&offer_json),
    )?)?;
    let reveal = parse(str_of(&reply, "revealJson")?)?;
    let nonce_new = unhex::<16>(str_of(&reveal, "nonceNew")?)?;
    let code = str_of(&reply, "code")?.to_string();
    let approver_code = t.ok(
        "pairing: the approver takes the reveal",
        approver.receive_reveal(&PairingReveal { nonce_new }),
    )?;
    t.check(
        "pairing: both sides show the same six digits",
        approver_code == code && code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
    );
    Some(Begun {
        session,
        approver,
        request,
        offer,
        code,
        nonce_new,
    })
}

/// A finished pairing as the approver would deliver it, before the new device has accepted it.
struct Artifacts {
    session: PairingSession,
    roster_json: String,
    bundle: Vec<u8>,
    slot: String,
    draft: RosterEntry,
    new_id: DeviceId,
    nonce_new: [u8; 16],
    nonce_approver: [u8; 16],
    enc_key: [u8; 32],
}

/// The approver seals its vault's root key, header and the generation to the new device for `slot`, against the head of
/// the roster it sends.
fn seal(scene: &Scene, a: &Artifacts, slot: &str) -> Option<Vec<u8>> {
    scene
        .core
        .enrollment_bundle(&BundleSeal {
            transcript: Transcript {
                slot,
                account: &scene.account,
                approver: scene.keys.id().as_str(),
                new_device: a.new_id.as_str(),
                root_device: scene.keys.id().as_str(),
                nonce_new: a.nonce_new,
                nonce_approver: a.nonce_approver,
                roster_seq: 2,
                roster_head: a.draft.hash(),
            },
            new_enc_key: a.enc_key,
            generation: GENERATION,
        })
        .ok()
}

fn artifacts(t: &T, scene: &Scene, slot: &str) -> Option<Artifacts> {
    let Begun {
        mut session,
        mut approver,
        request,
        offer,
        code,
        nonce_new,
    } = begin(t, scene)?;
    t.ok(
        "pairing: the approver confirms",
        approver.confirm_code(&code),
    )?;
    t.ok(
        "pairing: the new device confirms",
        session.confirm_code(&code),
    )?;
    let proof = t.ok("pairing: the approver's proof", approver.proof())?;
    let new_id = DeviceId::derive(&request.sign_key, &request.enc_key);
    t.check(
        "pairing: the device id is derived from both public keys",
        session.device_id() == new_id.as_str(),
    );
    let mut draft = RosterEntry {
        account: scene.account.clone(),
        seq: 2,
        prev_hash: scene.first.hash(),
        action: Action::Enroll,
        device: new_id.clone(),
        sign_key: request.sign_key,
        enc_key: request.enc_key,
        signer: scene.keys.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(proof),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    let draft_json = serde_json::to_string(&draft).ok()?;
    draft.subject_signature = t.ok(
        "pairing: the new device countersigns the draft",
        session.countersign(&draft_json),
    )?;
    draft.sign(&scene.keys);
    let roster_json = serde_json::to_string(&[scene.first.clone(), draft.clone()]).ok()?;
    let mut a = Artifacts {
        session,
        roster_json,
        bundle: Vec::new(),
        slot: slot.to_string(),
        draft,
        new_id,
        nonce_new,
        nonce_approver: offer.nonce_approver,
        enc_key: request.enc_key,
    };
    a.bundle = t.ok(
        "pairing: the approver seals the bundle",
        seal(scene, &a, slot).ok_or("sealing failed"),
    )?;
    Some(a)
}

fn run_enroll(t: &T) -> Option<()> {
    let scene = make_scene(t)?;

    // ---- a full pairing -------------------------------------------------------------------------------------------
    let mut a = artifacts(t, &scene, SLOT)?;
    t.check(
        "bundle: it shows neither the account id nor the vault format in the clear",
        !contains(&a.bundle, &scene.account) && !contains(&a.bundle, "rightkit-password-vault"),
    );
    // The sync worker spells the action `Enroll`; the crate writes `enroll`. Both are read.
    let worker_roster = a
        .roster_json
        .replace("\"action\":\"enroll\"", "\"action\":\"Enroll\"");
    t.check(
        "roster: the worker's spelling of the action is in the text",
        worker_roster != a.roster_json,
    );
    let enrolled = parse(
        &t.ok(
            "pairing: accept the enrollment",
            a.session
                .accept_enrollment(&worker_roster, &a.bundle, &a.slot),
        )?,
    )?;
    t.check(
        "pairing: the enrollment names the roster head, the root device, the generation and the cost",
        u64_of(&enrolled, "rosterSeq") == Some(2)
            && str_of(&enrolled, "rosterHash") == Some(hex(&a.draft.hash()).as_str())
            && str_of(&enrolled, "rootDevice") == Some(scene.keys.id().as_str())
            && u64_of(&enrolled, "generation") == Some(GENERATION)
            && enrolled
                .get("kdf")
                .and_then(|k| k.get("memoryKib"))
                .and_then(Value::as_u64)
                == Some(19_456),
    );
    t.refused(
        "pairing: a second accept is refused",
        a.session
            .accept_enrollment(&worker_roster, &a.bundle, &a.slot),
        Code::PairOrder,
    );
    t.refused(
        "pairing: finish_join with a wrong password refused",
        a.session.finish_join(z(WRONG_PASSWORD), z(&scene.kit)),
        Code::UnlockFailed,
    );
    t.refused(
        "pairing: finish_join with no Secret Key refused",
        a.session.finish_join(z(PASSWORD), z("  ")),
        Code::SecretKeyNeeded,
    );
    let join_text = t.ok(
        "pairing: finish_join after a wrong try",
        a.session.finish_join(z(PASSWORD), z(&scene.kit)),
    )?;
    let join = parse(&join_text)?;
    let joined_id = a.session.device_id();
    let meta = join.get("meta")?;
    let pin = join.get("pin")?;
    t.check(
        "pairing: the header is this account's with this device's id, and the pin is the roster head",
        str_of(meta, "vaultId") == Some(scene.account.as_str())
            && str_of(meta, "deviceId") == Some(joined_id.as_str())
            && str_of(meta, "format") == Some("rightkit-password-vault/2")
            && str_of(pin, "rootDevice") == Some(scene.keys.id().as_str())
            && u64_of(pin, "rosterSeq") == Some(2)
            && str_of(pin, "rosterHash") == Some(hex(&a.draft.hash()).as_str())
            && u64_of(pin, "generation") == Some(GENERATION),
    );
    let device_keys = join.get("deviceKeys")?;
    t.check(
        "pairing: the device key set is an envelope, and no key, password or Secret Key is in the result",
        str_of(device_keys, "n").is_some_and(|n| n.len() == 48)
            && str_of(device_keys, "c").is_some_and(|c| c.len() == 160)
            && !join_text.contains(PASSWORD)
            && !join_text.contains(&scene.kit)
            && !join_text.contains(&hex(&a.enc_key))
            && !join_text.contains(SECRET_1),
    );
    let mut joined_store = scene.store.clone();
    *joined_store.get_mut("meta")? = meta.clone();
    let joined_text = joined_store.to_string();
    let joined = t.ok(
        "pairing: the joined device's header opens the vault with the same password and Secret Key",
        Core::open(&joined_text, z(PASSWORD), Some(z(&scene.kit))),
    )?;
    t.check(
        "pairing: and reads what the approver stored",
        t.ok(
            "reveal on the joined device",
            joined.reveal(&scene.item, "password"),
        )?
        .as_str()
            == SECRET_1,
    );
    t.refused(
        "pairing: finish_join before accept_enrollment is refused",
        {
            let fresh = begin(t, &scene)?;
            fresh.session.finish_join(z(PASSWORD), z(&scene.kit))
        },
        Code::PairOrder,
    );

    // ---- order, and the wrong-code burn -----------------------------------------------------------------------------
    {
        let mut early = begin(t, &scene)?;
        t.refused(
            "order: a second offer is refused",
            early.session.receive_offer(
                &json!({
                    "approver": early.offer.approver.as_str(),
                    "root": early.offer.root.as_str(),
                    "nonceApprover": hex(&early.offer.nonce_approver),
                })
                .to_string(),
            ),
            Code::PairOrder,
        );
        t.refused(
            "order: countersign before the code is confirmed is refused",
            early.session.countersign("{}"),
            Code::PairOrder,
        );
        t.refused(
            "order: accept before the code is confirmed is refused",
            early
                .session
                .accept_enrollment(&a.roster_json, &a.bundle, SLOT),
            Code::PairOrder,
        );
        let wrong: String = early
            .code
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i == 0 {
                    char::from_digit((c.to_digit(10).unwrap_or(0) + 1) % 10, 10).unwrap_or('0')
                } else {
                    c
                }
            })
            .collect();
        t.check("burn: the wrong code differs", wrong != early.code);
        t.refused(
            "burn: first wrong code",
            early.session.confirm_code(&wrong),
            Code::PairMismatch,
        );
        t.refused(
            "burn: letters among the digits count as wrong, not as digits",
            early.session.confirm_code(&format!("{}x", early.code)),
            Code::PairMismatch,
        );
        t.refused(
            "burn: third wrong code burns the session",
            early.session.confirm_code(&wrong),
            Code::PairBurned,
        );
        t.refused(
            "burn: the right code afterwards is refused",
            early.session.confirm_code(&early.code),
            Code::PairBurned,
        );
        t.refused(
            "burn: a burned session countersigns nothing",
            early.session.countersign("{}"),
            Code::PairOrder,
        );
    }
    {
        let mut spaced = begin(t, &scene)?;
        t.check(
            "burn: the right digits, with surrounding spaces, confirm after two wrong tries",
            spaced.session.confirm_code("000000x").is_err()
                && spaced.session.confirm_code("12").is_err()
                && spaced
                    .session
                    .confirm_code(&format!(" {} ", spaced.code))
                    .is_ok(),
        );
    }

    // ---- a tampered or misdirected bundle ---------------------------------------------------------------------------
    let mut b = artifacts(t, &scene, SLOT)?;
    for (name, at) in [
        ("the ephemeral key", 3usize),
        ("the nonce", 40),
        ("the ciphertext", 60),
        ("the tag", b.bundle.len().saturating_sub(2)),
    ] {
        let mut bad = b.bundle.clone();
        if let Some(byte) = bad.get_mut(at) {
            *byte ^= 0x01;
        }
        t.refused(
            &format!("tamper: a bundle with {name} altered is refused"),
            b.session.accept_enrollment(&b.roster_json, &bad, SLOT),
            Code::BundleInvalid,
        );
    }
    t.refused(
        "tamper: a truncated bundle is refused",
        b.session
            .accept_enrollment(&b.roster_json, b.bundle.get(..40).unwrap_or_default(), SLOT),
        Code::BundleInvalid,
    );
    let for_other_slot = seal(&scene, &b, OTHER_SLOT)?;
    t.refused(
        "tamper: a bundle sealed for another slot does not open (the slot is in the transcript)",
        b.session
            .accept_enrollment(&b.roster_json, &for_other_slot, SLOT),
        Code::BundleInvalid,
    );
    t.refused(
        "tamper: a good bundle presented for another slot does not open",
        b.session
            .accept_enrollment(&b.roster_json, &b.bundle, OTHER_SLOT),
        Code::BundleInvalid,
    );
    let first_signature = b.roster_json.find("\"signature\":\"").map(|i| i + 13)?;
    // The second entry's signature is the last one in the text.
    let second = b.roster_json.rfind("\"signature\":\"").map(|i| i + 13)?;
    t.check(
        "tamper: two signatures were found",
        second > first_signature,
    );
    let bad_roster = flip_hex(&b.roster_json, second)?;
    t.refused(
        "tamper: a roster with one signature digit altered is refused",
        b.session.accept_enrollment(&bad_roster, &b.bundle, SLOT),
        Code::RosterInvalid,
    );
    t.refused(
        "tamper: a roster without the first entry is refused",
        b.session.accept_enrollment(
            &serde_json::to_string(&[b.draft.clone()]).ok()?,
            &b.bundle,
            SLOT,
        ),
        Code::RosterInvalid,
    );
    let stranger = t.ok("tamper: a stranger's keys", DeviceKeys::generate())?;
    let strangers_roster =
        serde_json::to_string(&[RosterEntry::bootstrap(&scene.account, &stranger)]).ok()?;
    t.refused(
        "tamper: a roster that starts at another root than the confirmed offer named is refused",
        b.session
            .accept_enrollment(&strangers_roster, &b.bundle, SLOT),
        Code::RosterInvalid,
    );
    let mut longer = serde_json::from_str::<Vec<RosterEntry>>(&b.roster_json).ok()?;
    let mut extra = longer.last()?.clone();
    extra.seq = 3;
    extra.prev_hash = b.draft.hash();
    extra.action = Action::Revoke;
    extra.pairing = None;
    extra.subject_signature = Vec::new();
    extra.sign(&scene.keys);
    // The extra entry revokes the new device itself: the roster verifies, but this device is no longer active in it.
    longer.push(extra);
    t.refused(
        "tamper: a roster that revokes this device is refused",
        b.session
            .accept_enrollment(&serde_json::to_string(&longer).ok()?, &b.bundle, SLOT),
        Code::RosterInvalid,
    );
    t.check(
        "tamper: the unaltered pairing is still accepted after every refusal",
        b.session
            .accept_enrollment(&b.roster_json, &b.bundle, SLOT)
            .is_ok(),
    );

    // ---- roster verification --------------------------------------------------------------------------------------
    let pin_json = json!({
        "rootDevice": scene.keys.id().as_str(),
        "rosterSeq": 2,
        "rosterHash": hex(&b.draft.hash()),
        "generation": GENERATION,
    })
    .to_string();
    let verdict = parse(&t.ok(
        "roster: verify for the new device",
        roster_verify(&pin_json, &b.roster_json, b.new_id.as_str()),
    )?)?;
    t.check(
        "roster: the new device is active at the pinned head and the generation is the pin's",
        str_of(&verdict, "state") == Some("active")
            && u64_of(&verdict, "rosterSeq") == Some(2)
            && str_of(&verdict, "rosterHash") == Some(hex(&b.draft.hash()).as_str())
            && u64_of(&verdict, "generation") == Some(GENERATION),
    );
    let unknown = "0123456789abcdef0123456789abcdef";
    t.check(
        "roster: an unknown device is absent",
        str_of(
            &parse(&t.ok(
                "roster: verify for an unknown device",
                roster_verify(&pin_json, &b.roster_json, unknown),
            )?)?,
            "state",
        ) == Some("absent"),
    );
    let mut revoke = RosterEntry {
        account: scene.account.clone(),
        seq: 3,
        prev_hash: b.draft.hash(),
        action: Action::Revoke,
        device: b.new_id.clone(),
        sign_key: b.draft.sign_key,
        enc_key: b.draft.enc_key,
        signer: scene.keys.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: None,
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    revoke.sign(&scene.keys);
    let revoked_roster =
        serde_json::to_string(&[scene.first.clone(), b.draft.clone(), revoke.clone()]).ok()?;
    let revoked = parse(&t.ok(
        "roster: verify after a revocation",
        roster_verify(&pin_json, &revoked_roster, b.new_id.as_str()),
    )?)?;
    t.check(
        "roster: a signed revocation reads as revoked at the new head",
        str_of(&revoked, "state") == Some("revoked")
            && u64_of(&revoked, "rosterSeq") == Some(3)
            && str_of(&revoked, "rosterHash") == Some(hex(&revoke.hash()).as_str()),
    );
    let newer_pin = json!({
        "rootDevice": scene.keys.id().as_str(),
        "rosterSeq": 3,
        "rosterHash": hex(&revoke.hash()),
        "generation": GENERATION,
    })
    .to_string();
    t.refused(
        "roster: a head below the pin is a rollback",
        roster_verify(&newer_pin, &b.roster_json, b.new_id.as_str()),
        Code::Rollback,
    );
    let forked_pin = json!({
        "rootDevice": scene.keys.id().as_str(),
        "rosterSeq": 2,
        "rosterHash": hex(&scene.first.hash()),
        "generation": GENERATION,
    })
    .to_string();
    t.refused(
        "roster: another hash at the pinned sequence is a rollback",
        roster_verify(&forked_pin, &b.roster_json, b.new_id.as_str()),
        Code::Rollback,
    );
    t.refused(
        "roster: a signature altered breaks the chain",
        roster_verify(&pin_json, &bad_roster, b.new_id.as_str()),
        Code::RosterInvalid,
    );
    let stranger_pin = json!({
        "rootDevice": stranger.id().as_str(),
        "rosterSeq": 2,
        "rosterHash": hex(&b.draft.hash()),
        "generation": GENERATION,
    })
    .to_string();
    t.refused(
        "roster: a pin whose root is not the roster's first device is refused",
        roster_verify(&stranger_pin, &b.roster_json, b.new_id.as_str()),
        Code::RosterInvalid,
    );
    t.refused(
        "roster: a roster that does not start at its first entry is refused",
        roster_verify(
            &pin_json,
            &serde_json::to_string(&[b.draft.clone()]).ok()?,
            b.new_id.as_str(),
        ),
        Code::RosterInvalid,
    );
    t.refused(
        "roster: a pin that is not JSON is refused",
        roster_verify("nope", &b.roster_json, b.new_id.as_str()),
        Code::Invalid,
    );

    // ---- recovery proof -------------------------------------------------------------------------------------------
    let proof_a = t.ok(
        "recovery: derive",
        RecoveryKeys::derive(z(RECOVERY_CODE), &scene.account),
    )?;
    let proof_b = t.ok(
        "recovery: derive again",
        RecoveryKeys::derive(z(RECOVERY_CODE), &scene.account),
    )?;
    t.check(
        "recovery: derivation is deterministic (lookup id, verifier and signature)",
        proof_a.lookup_id() == proof_b.lookup_id()
            && proof_a.verifier() == proof_b.verifier()
            && proof_a.sign("challenge").ok() == proof_b.sign("challenge").ok()
            && proof_a.lookup_id().len() == 64
            && unhex::<32>(proof_a.lookup_id()).is_some()
            && unhex::<32>(&proof_a.verifier()).is_some(),
    );
    t.check(
        "recovery: the lookup id is not the verifier",
        proof_a.lookup_id() != proof_a.verifier(),
    );
    let signature = t.ok("recovery: sign", proof_a.sign("challenge"))?;
    t.check(
        "recovery: a signature is 64 bytes and depends on the message",
        signature.len() == 64 && proof_a.sign("challenge 2").ok().as_ref() != Some(&signature),
    );
    let spelled = t.ok(
        "recovery: derive from another spelling of the same code",
        RecoveryKeys::derive(z("rpr1 abcde fghjk mnpqr stvwx yzo12 3"), &scene.account),
    )?;
    t.check(
        "recovery: case, spaces, hyphens and O for 0 do not change the result",
        spelled.lookup_id() == proof_a.lookup_id() && spelled.verifier() == proof_a.verifier(),
    );
    let other_account = t.ok(
        "recovery: derive for another account",
        RecoveryKeys::derive(z(RECOVERY_CODE), "acct_other"),
    )?;
    let other_code = t.ok(
        "recovery: derive from another code",
        RecoveryKeys::derive(z("RPR1-ABCDE-FGHJK-MNPQR-STVWX-YZ012-4"), &scene.account),
    )?;
    t.check(
        "recovery: another account or another code gives another lookup id and verifier",
        other_account.lookup_id() != proof_a.lookup_id()
            && other_account.verifier() != proof_a.verifier()
            && other_code.lookup_id() != proof_a.lookup_id()
            && other_code.verifier() != proof_a.verifier(),
    );
    for (name, code) in [
        ("empty", String::new()),
        ("too short", "RPR1-ABCDE-FGHJK".to_string()),
        (
            "another prefix",
            "RK1-ABCDE-FGHJK-MNPQR-STVWX-YZ012-3".to_string(),
        ),
        (
            "a letter outside the alphabet",
            "RPR1-ABCDE-FGHJK-MNPQR-STVWX-YZ012-U".to_string(),
        ),
        ("over the bound", format!("RPR1{}", "A".repeat(200))),
    ] {
        t.refused(
            &format!("recovery: a code that is {name} is refused"),
            RecoveryKeys::derive(Zeroizing::new(code), &scene.account),
            Code::RecoveryInvalid,
        );
    }
    t.refused(
        "recovery: an account that is not a valid name is refused",
        RecoveryKeys::derive(z(RECOVERY_CODE), "not valid"),
        Code::Invalid,
    );

    // ---- passkey (PRF) --------------------------------------------------------------------------------------------
    let persisted_text = scene.store.to_string();
    let context = |device: &str, credential: &str| {
        json!({
            "version": 1,
            "account": scene.account,
            "deviceId": device,
            "credentialId": credential,
            "purpose": "vault",
        })
        .to_string()
    };
    let ctx = context("dev_root", "cred_A-1");
    let envelope = t.ok(
        "prf: seal the root key (no device keys yet)",
        scene
            .core
            .seal_for_prf(zb(&PRF_OUTPUT), &ctx, PRF_SALT, None),
    )?;
    t.check(
        "prf: the envelope is { n, c } and holds neither the root key nor the output",
        parse(&envelope).is_some_and(|e| {
            str_of(&e, "n").is_some_and(|n| n.len() == 48) && str_of(&e, "c").is_some()
        }) && !envelope.contains(&hex(&PRF_OUTPUT)),
    );
    let prf_core = t.ok(
        "prf: open the vault with the passkey record",
        Core::open_with_prf(
            &persisted_text,
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &ctx,
                kdf_salt_hex: PRF_SALT,
            },
            &envelope,
        ),
    )?;
    t.check(
        "prf: it reads the stored secret and reports the account",
        t.ok(
            "reveal on the passkey core",
            prf_core.reveal(&scene.item, "password"),
        )?
        .as_str()
            == SECRET_1
            && prf_core.account() == scene.account,
    );
    t.refused(
        "prf: a wrong output does not open the record",
        Core::open_with_prf(
            &persisted_text,
            &PrfInput {
                output: &OTHER_PRF_OUTPUT,
                context_json: &ctx,
                kdf_salt_hex: PRF_SALT,
            },
            &envelope,
        ),
        Code::UnlockFailed,
    );
    t.refused(
        "prf: another credential does not open the record (the credential is bound)",
        Core::open_with_prf(
            &persisted_text,
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &context("dev_root", "cred_B-2"),
                kdf_salt_hex: PRF_SALT,
            },
            &envelope,
        ),
        Code::UnlockFailed,
    );
    t.refused(
        "prf: another salt does not open the record",
        Core::open_with_prf(
            &persisted_text,
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &ctx,
                kdf_salt_hex: &"b2".repeat(32),
            },
            &envelope,
        ),
        Code::UnlockFailed,
    );
    t.refused(
        "prf: a context naming another device is refused",
        Core::open_with_prf(
            &persisted_text,
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &context("dev_elsewhere", "cred_A-1"),
                kdf_salt_hex: PRF_SALT,
            },
            &envelope,
        ),
        Code::UnlockFailed,
    );
    let altered = parse(&envelope).and_then(|e| {
        let c = str_of(&e, "c")?;
        Some(json!({ "n": str_of(&e, "n")?, "c": flip_hex(c, 5)? }).to_string())
    })?;
    t.refused(
        "prf: an altered envelope does not open",
        Core::open_with_prf(
            &persisted_text,
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &ctx,
                kdf_salt_hex: PRF_SALT,
            },
            &altered,
        ),
        Code::UnlockFailed,
    );
    t.refused(
        "prf: a passkey core cannot seal another record",
        prf_core.seal_for_prf(zb(&PRF_OUTPUT), &ctx, PRF_SALT, None),
        Code::PairOrder,
    );
    let (created_only, _) = t.ok(
        "prf: a created core",
        Core::create(z(PASSWORD), KDF, "dev_root", T0),
    )?;
    t.refused(
        "prf: a core that was not opened with the password and Secret Key cannot seal",
        created_only.seal_for_prf(zb(&PRF_OUTPUT), &ctx, PRF_SALT, None),
        Code::PairOrder,
    );
    t.refused(
        "prf: a context for another account is refused when sealing",
        scene.core.seal_for_prf(
            zb(&PRF_OUTPUT),
            &json!({"version":1,"account":"acct_other","deviceId":"dev_root","credentialId":"cred_A-1"}).to_string(),
            PRF_SALT,
            None,
        ),
        Code::Invalid,
    );
    t.refused(
        "prf: an output that is not 32 bytes is refused",
        scene
            .core
            .seal_for_prf(zb(&[1, 2, 3]), &ctx, PRF_SALT, None),
        Code::Invalid,
    );
    // The root key of another vault opens none of this vault's collections: stale.
    let (_other_core, other_result) = t.ok(
        "prf: create a second vault",
        Core::create(z(PASSWORD), KDF, "dev_root", T0),
    )?;
    let other_store = parse(&other_result)?.get("persisted")?.clone();
    let mut stale_store = scene.store.clone();
    *stale_store.get_mut("collections")? = other_store.get("collections")?.clone();
    *stale_store.get_mut("revisions")? = json!([]);
    t.refused(
        "prf: a record that opens to a root key the stored collections do not open is stale",
        Core::open_with_prf(
            &stale_store.to_string(),
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &ctx,
                kdf_salt_hex: PRF_SALT,
            },
            &envelope,
        ),
        Code::StalePrf,
    );

    // Device keys: the joined device seals them with its root key inside the record.
    let joined_ctx = context(&joined_id, "cred_A-1");
    let device_keys_json = device_keys.to_string();
    let garbage = json!({ "n": "00".repeat(24), "c": "00".repeat(80) }).to_string();
    t.refused(
        "prf: device keys that do not open under this vault are refused",
        joined.seal_for_prf(
            zb(&PRF_OUTPUT),
            &joined_ctx,
            PRF_SALT,
            Some(garbage.as_str()),
        ),
        Code::Invalid,
    );
    t.refused(
        "prf: device keys sealed for another device are refused",
        scene.core.seal_for_prf(
            zb(&PRF_OUTPUT),
            &ctx,
            PRF_SALT,
            Some(device_keys_json.as_str()),
        ),
        Code::Invalid,
    );
    let with_keys = t.ok(
        "prf: seal the root key and the device key set",
        joined.seal_for_prf(
            zb(&PRF_OUTPUT),
            &joined_ctx,
            PRF_SALT,
            Some(device_keys_json.as_str()),
        ),
    )?;
    let joined_prf = t.ok(
        "prf: open the joined device's vault from that record",
        Core::open_with_prf(
            &joined_text,
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &joined_ctx,
                kdf_salt_hex: PRF_SALT,
            },
            &with_keys,
        ),
    )?;
    t.check(
        "prf: the joined device reads the same secret through the passkey",
        t.ok(
            "reveal on the joined passkey core",
            joined_prf.reveal(&scene.item, "password"),
        )?
        .as_str()
            == SECRET_1,
    );

    // Canary.
    let canary_ctx = |credential: &str| {
        json!({"version":1,"account":scene.account,"deviceId":"dev_root","credentialId":credential,"purpose":"canary"}).to_string()
    };
    let canary = t.ok(
        "prf: seal the canary",
        canary_seal(&PrfInput {
            output: &PRF_OUTPUT,
            context_json: &canary_ctx("cred_A-1"),
            kdf_salt_hex: PRF_SALT,
        }),
    )?;
    let canary_input = |output: &[u8; 32], credential: &str| {
        canary_open(
            &PrfInput {
                output,
                context_json: &canary_ctx(credential),
                kdf_salt_hex: PRF_SALT,
            },
            &canary,
        )
    };
    t.check(
        "prf: the canary opens under the same output and context",
        canary_input(&PRF_OUTPUT, "cred_A-1").ok() == Some(true),
    );
    t.check(
        "prf: the canary does not open under another output or credential, and never throws for a bad tag",
        canary_input(&OTHER_PRF_OUTPUT, "cred_A-1").ok() == Some(false)
            && canary_input(&PRF_OUTPUT, "cred_B-2").ok() == Some(false),
    );
    t.check(
        "prf: the vault envelope does not open as a canary (purposes are separate)",
        canary_open(
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &canary_ctx("cred_A-1"),
                kdf_salt_hex: PRF_SALT,
            },
            &envelope,
        )
        .ok()
            == Some(false),
    );
    t.check(
        "prf: an envelope that is not JSON is false, not an error",
        canary_open(
            &PrfInput {
                output: &PRF_OUTPUT,
                context_json: &canary_ctx("cred_A-1"),
                kdf_salt_hex: PRF_SALT,
            },
            "garbage",
        )
        .ok()
            == Some(false),
    );
    Some(())
}

fn main() -> ExitCode {
    let t = T {
        failed: Cell::new(0),
    };
    if run(&t).is_none() {
        println!("FAIL: the run stopped before its last check");
        t.fail();
    }
    if run_enroll(&t).is_none() {
        println!("FAIL: the enrollment run stopped before its last check");
        t.fail();
    }
    if t.failed.get() == 0 {
        println!("all checks passed");
        ExitCode::SUCCESS
    } else {
        println!("{} check(s) failed", t.failed.get());
        ExitCode::FAILURE
    }
}
