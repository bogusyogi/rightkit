//! Offline proof for `rightkit-vault-wasm` 0.1.0 (RightPass W3-06), native build of the exported API.
//!
//! Every value is synthetic. Expected one-time codes are RFC 6238 appendix B (SHA-1, seed "12345678901234567890").
//! Each check prints `ok:` or `FAIL:`; any FAIL exits 1.

use std::cell::Cell;
use std::fmt::Debug;
use std::process::ExitCode;

use rightkit_vault_wasm::{generate_password, kdf_capacity_kib, Code, Core, CoreError};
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

fn main() -> ExitCode {
    let t = T {
        failed: Cell::new(0),
    };
    if run(&t).is_none() {
        println!("FAIL: the run stopped before its last check");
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
