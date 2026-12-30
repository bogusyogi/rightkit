//! What the vault pages ask for: backup, field checks, record types, the import preview, check-up and folder names.

use rightkit_password_vault::{ItemDraft, ItemKind, KdfParams, Vault, AGENT_COLLECTION};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::error::{Code, CoreError, Result};
use crate::session::Core;

const MASTER: &str = "correct horse battery staple";
const NORDPASS: &str = "name,url,username,password,note,cardholdername,cardnumber,cvc,expirydate,zipcode,folder,full_name,phone_number,email,address1,address2,city,country,state\n\
Acme,https://acme.example,ward-dev,made-up-pw-1,,,,,,,Work,,,,,,,,\n\
Beta,https://beta.example,ward-dev,made-up-pw-2,,,,,,,,,,,,,,,\n";

fn text(value: &str) -> Zeroizing<String> {
    Zeroizing::new(value.to_string())
}

fn vault() -> Result<(Core, String)> {
    let k = KdfParams::minimum();
    let kdf = format!(
        r#"{{"memoryKib":{},"iterations":{},"lanes":{}}}"#,
        k.memory_kib, k.iterations, k.lanes
    );
    let core = Core::create(text(MASTER), &kdf, "dev_1", 1.0)?.0;
    let folder = read(&core.collections()?)?;
    let folder = string(&folder, "/0/id");
    Ok((core, folder))
}

fn read(json: &str) -> Result<Value> {
    serde_json::from_str(json).map_err(|_| CoreError::internal())
}

/// The value at a JSON pointer; `null` when there is none.
fn at<'v>(value: &'v Value, pointer: &str) -> &'v Value {
    static NONE: Value = Value::Null;
    value.pointer(pointer).unwrap_or(&NONE)
}

fn string(value: &Value, pointer: &str) -> String {
    at(value, pointer).as_str().unwrap_or_default().to_string()
}

fn save(core: &mut Core, draft: &Value) -> Result<Value> {
    read(&core.save(text(&draft.to_string()), 10.0)?)
}

fn login(core: &mut Core, folder: &str, title: &str, password: &str) -> Result<String> {
    let draft = json!({"collection": folder, "kind": "login", "title": title, "username": "ward-dev",
        "secrets": {"password": password}});
    Ok(string(&save(core, &draft)?, "/item/id"))
}

#[test]
fn a_backup_opens_as_a_new_vault_and_never_replaces_one() -> Result<()> {
    let (mut core, folder) = vault()?;
    let id = login(&mut core, &folder, "Acme", "made-up-pw")?;
    let wrong = core.export_backup(text("not the password at all"), 20.0);
    assert_eq!(
        wrong.map(|_| ()).map_err(|e| e.code()),
        Err(Code::UnlockFailed)
    );
    let file = core.export_backup(text(MASTER), 20.0)?;
    assert_eq!(file.name, "ward-backup-20.rkbackup");
    // What a desktop reads: the same format, and a header that names the vault inside.
    let found = rightkit_vault_sync::backup::parse(&file.bytes, "ward-backup/1")
        .ok_or_else(CoreError::internal)?;
    let mut held = Vault::open_from_bytes(&found.file).map_err(crate::error::from_vault)?;
    held.unlock(MASTER).map_err(crate::error::from_vault)?;
    let bytes = held.to_bytes().map_err(crate::error::from_vault)?;
    assert!(found.header_matches(&bytes));
    let refused = |bytes: &[u8], password: &str, present: bool| {
        Core::restore_backup(bytes, text(password), "dev_2", present)
            .map(|_| ())
            .map_err(|e| e.code())
    };
    assert_eq!(refused(&file.bytes, MASTER, true), Err(Code::VaultExists));
    assert_eq!(
        refused(b"not a backup", MASTER, false),
        Err(Code::BackupInvalid)
    );
    assert_eq!(
        refused(&file.bytes, "not the password at all", false),
        Err(Code::UnlockFailed)
    );
    let (restored, report) = Core::restore_backup(&file.bytes, text(MASTER), "dev_2", false)?;
    assert_eq!(*at(&read(&report)?, "/items"), 1);
    assert_eq!(restored.reveal(&id, "password")?.as_str(), "made-up-pw");
    let reopened = Core::open(&restored.persisted_json()?, text(MASTER))?;
    assert!(reopened.list()?.contains("Acme"));
    Ok(())
}

#[test]
fn a_value_that_does_not_fit_is_refused_by_name_and_only_when_it_changes() -> Result<()> {
    let (mut core, folder) = vault()?;
    let code = |result: Result<Value>| result.map(|_| ()).map_err(|e| e.code());
    for (kind, fields, secrets, name) in [
        ("card", json!({"expiry": "banana"}), json!({}), "expiry"),
        (
            "login",
            json!({}),
            json!({"totp_seed": "not a key!"}),
            "totp_seed",
        ),
    ] {
        let draft = json!({"collection": folder, "kind": kind, "title": "x",
            "fields": fields, "secrets": secrets});
        assert_eq!(code(save(&mut core, &draft)), Err(Code::FieldInvalid));
        assert_eq!(core.refused_field(), Some(name));
    }
    assert_eq!(core.list()?, "[]");
    // Stored as an import would store it.
    let stored = core
        .vault_mut()
        .save(
            ItemDraft {
                id: None,
                collection: folder.clone(),
                kind: ItemKind::Card,
                title: "Old card".into(),
                username: None,
                origins: Vec::new(),
                fields: [("expiry".to_string(), "banana".to_string())].into(),
                secrets: Default::default(),
                meta: None,
                keep_history: true,
            },
            2,
        )
        .map_err(crate::error::from_vault)?;
    let edit = |title: &str, expiry: &str| {
        json!({"id": stored.id, "collection": folder, "kind": "card", "title": title,
            "fields": {"expiry": expiry}})
    };
    save(&mut core, &edit("New name", "banana"))?;
    assert_eq!(core.refused_field(), None);
    assert_eq!(
        code(save(&mut core, &edit("New name", "apple"))),
        Err(Code::FieldInvalid)
    );
    save(&mut core, &edit("New name", "12/30"))?;
    Ok(())
}

#[test]
fn a_record_keeps_its_type_over_a_save_and_a_reopen() -> Result<()> {
    let (mut core, folder) = vault()?;
    let draft =
        json!({"collection": folder, "kind": "record", "template": "wifi", "title": "Home"});
    let made = save(&mut core, &draft)?;
    assert_eq!(*at(&made, "/item/template"), "wifi");
    let id = string(&made, "/item/id");
    let edit = json!({"id": id, "collection": folder, "kind": "record", "title": "Flat"});
    assert_eq!(*at(&save(&mut core, &edit)?, "/item/template"), "wifi");
    let reopened = Core::open(&core.persisted_json()?, text(MASTER))?;
    assert_eq!(*at(&read(&reopened.get(&id)?)?, "/template"), "wifi");
    let retyped = json!({"id": id, "collection": folder, "kind": "record", "template": "passport", "title": "Flat"});
    assert!(save(&mut core, &retyped).is_err());
    let wrong = json!({"collection": folder, "kind": "login", "template": "wifi", "title": "x"});
    assert!(save(&mut core, &wrong).is_err());
    Ok(())
}

#[test]
fn a_preview_writes_nothing_and_names_rows_without_values() -> Result<()> {
    let (mut core, _) = vault()?;
    let preview = |core: &Core, folders: Option<&str>| -> Result<Value> {
        let out = core.import_preview("nordpass", NORDPASS.as_bytes(), None, folders)?;
        assert!(
            !out.contains("made-up-pw") && !out.contains("Acme"),
            "{out}"
        );
        read(&out)
    };
    let first = preview(&core, None)?;
    assert_eq!(
        *at(&first, "/counts"),
        json!([{"kind": "login", "count": 2}])
    );
    assert_eq!(*at(&first, "/already_present"), 0);
    assert_eq!(core.list()?, "[]");
    core.import_file_with("nordpass", NORDPASS.as_bytes(), None, Some("flatten"), 3.0)?;
    let again = preview(&core, Some("flatten"))?;
    assert_eq!(*at(&again, "/already_present"), 2);
    assert_eq!(at(&again, "/duplicates").as_array().map(Vec::len), Some(2));
    assert!(core
        .import_preview("nordpass", NORDPASS.as_bytes(), None, Some("other"))
        .is_err());
    Ok(())
}

#[test]
fn check_up_names_items_and_no_password() -> Result<()> {
    let (mut core, folder) = vault()?;
    login(&mut core, &folder, "One", "password")?;
    login(&mut core, &folder, "Two", "password")?;
    let out = core.check_up(20.0)?;
    assert!(!out.contains("\"password\""), "{out}");
    let found = read(&out)?;
    assert_eq!(found.as_array().map(Vec::len), Some(2));
    assert_eq!(*at(&found, "/0/issues"), json!(["weak", "reused"]));
    Ok(())
}

#[test]
fn a_folder_is_renamed_and_the_agent_one_is_not() -> Result<()> {
    let (mut core, first) = vault()?;
    let added = read(&core.manage(r#"{"do":"add_folder","name":"Work"}"#, 2.0)?)?;
    let folder = string(&added, "/folder");
    let rename = |core: &mut Core, id: &str, name: &str| {
        core.manage(
            &json!({"do": "rename_folder", "id": id, "name": name}).to_string(),
            3.0,
        )
    };
    assert!(rename(&mut core, &folder, "personal").is_err());
    let done = read(&rename(&mut core, &folder, "Office")?)?;
    assert_ne!(*at(&done, "/delta"), Value::Null);
    let reopened = Core::open(&core.persisted_json()?, text(MASTER))?;
    let folders = reopened.collections()?;
    assert!(folders.contains("Office") && !folders.contains("Work"));
    let agent = core
        .vault_mut()
        .add_collection(AGENT_COLLECTION)
        .map_err(crate::error::from_vault)?;
    let synced = json!({"do": "rename_folder", "id": first, "name": "Elsewhere", "server": true});
    assert_eq!(
        core.manage(&synced.to_string(), 1.0).map_err(|e| e.code()),
        Err(Code::FolderSynced)
    );
    assert!(rename(&mut core, &agent.id, "Mine").is_err());
    assert!(rename(&mut core, &first, AGENT_COLLECTION).is_err());
    Ok(())
}
