//! The vault as the browser holds it: format 3, one sealed file per write. Offline, synthetic data.

use std::error::Error;

use rightkit_password_vault::KdfParams;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::Core;
use crate::error::Code;
use crate::keys::CoreKeys;
use crate::signup::KeyCeremony;

type TestRes<T = ()> = Result<T, Box<dyn Error>>;

const ACCOUNT: &str = "acct_1";
const PASSWORD: &str = "correct horse battery staple";
const OTHER: &str = "violet anchor pudding 41";

fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

fn made() -> TestRes<Core> {
    Ok(Core::create_for_account(
        ACCOUNT,
        PASSWORD,
        KdfParams::recommended(),
        "dev_1",
    )?)
}

fn add(core: &mut Core, title: &str) -> TestRes<Value> {
    let collections: Value = serde_json::from_str(&core.collections()?)?;
    let collection = collections.pointer("/0/id").ok_or("no collection")?;
    let draft = json!({
        "collection": collection, "kind": "login", "title": title,
        "secrets": { "password": "made up" },
    });
    Ok(serde_json::from_str(
        &core.save(secret(&draft.to_string()), 10.0)?,
    )?)
}

/// The stored record a write hands back, as the store would read it.
fn stored_after(saved: &Value) -> TestRes<String> {
    let meta = saved.pointer("/delta/meta").ok_or("no header")?;
    Ok(json!({ "meta": meta }).to_string())
}

fn code_of<T>(result: crate::error::Result<T>) -> Option<Code> {
    result.err().map(|e| e.code())
}

#[test]
fn a_write_hands_back_the_whole_vault_and_it_reopens_with_the_master_password() -> TestRes {
    let mut core = made()?;
    let saved = add(&mut core, "Acme")?;
    let stored = stored_after(&saved)?;
    assert!(!stored.contains("Acme") && !stored.contains("made up"));
    for field in [
        "rightkit-password-vault/3",
        r#""suite":1"#,
        r#""vaultId":"acct_1""#,
    ] {
        assert!(stored.contains(field), "{field}");
    }
    let reopened = Core::open(&stored, secret(PASSWORD))?;
    assert!(reopened.list()?.contains("Acme"));
    assert_eq!(
        code_of(Core::open(&stored, secret(OTHER))),
        Some(Code::UnlockFailed)
    );
    Ok(())
}

#[test]
fn a_changed_header_or_file_does_not_open() -> TestRes {
    let mut core = made()?;
    let saved = add(&mut core, "Acme")?;
    let stored: Value = serde_json::from_str(&stored_after(&saved)?)?;
    let change = |pointer: &str, value: Value| -> TestRes<String> {
        let mut copy = stored.clone();
        *copy.pointer_mut(pointer).ok_or("no field")? = value;
        Ok(copy.to_string())
    };
    for (pointer, value) in [
        ("/meta/vaultId", json!("acct_2")),
        ("/meta/saltHex", json!("00".repeat(16))),
        ("/meta/suite", json!(2)),
        ("/meta/format", json!("rightkit-password-vault/2")),
    ] {
        let changed = change(pointer, value)?;
        assert_eq!(
            code_of(Core::open(&changed, secret(PASSWORD))),
            Some(Code::Format),
            "{pointer}"
        );
    }
    // An item dropped from the sealed file fails the manifest, on the password unlock.
    let bytes = stored
        .pointer("/meta/file")
        .and_then(Value::as_str)
        .and_then(|t| data_encoding::BASE64.decode(t.as_bytes()).ok())
        .ok_or("no file")?;
    let mut file: Value = serde_json::from_slice(&bytes)?;
    *file.get_mut("items").ok_or("no items")? = json!([]);
    let changed = change(
        "/meta/file",
        json!(data_encoding::BASE64.encode(file.to_string().as_bytes())),
    )?;
    assert_eq!(
        code_of(Core::open(&changed, secret(PASSWORD))),
        Some(Code::Format)
    );
    // Only somebody with the password learns that the file is damaged.
    assert_eq!(
        code_of(Core::open(&changed, secret(OTHER))),
        Some(Code::UnlockFailed)
    );
    Ok(())
}

#[test]
fn a_weak_password_makes_no_vault() {
    let made = Core::create_for_account(ACCOUNT, "password1234", KdfParams::recommended(), "dev_1");
    assert_eq!(code_of(made), Some(Code::Invalid));
}

#[test]
fn the_recovery_code_sets_a_new_password_and_is_replaced() -> TestRes {
    let mut core = made()?;
    add(&mut core, "Acme")?;
    let code = core.new_recovery_code()?;
    let stored = core.persisted_json()?;
    let other_code = rightkit_vault_sync::recovery::generate_code()?;
    assert_eq!(
        code_of(Core::recover(&stored, other_code, secret(OTHER))),
        Some(Code::RecoveryInvalid)
    );
    // A slip of the pen reads as a code that opens nothing, as it always did.
    assert_eq!(
        Core::recover(&stored, secret("RPR1-0123"), secret(OTHER))
            .err()
            .map(|e| e.message()),
        Some("That recovery code does not open this vault.")
    );
    let (recovered, next) = Core::recover(&stored, code.clone(), secret(OTHER))?;
    assert_ne!(*next, *code);
    assert!(recovered.list()?.contains("Acme"));
    let after = recovered.persisted_json()?;
    assert!(Core::open(&after, secret(OTHER)).is_ok());
    assert_eq!(
        code_of(Core::open(&after, secret(PASSWORD))),
        Some(Code::UnlockFailed)
    );
    assert_eq!(
        code_of(Core::recover(&after, code, secret(PASSWORD))),
        Some(Code::RecoveryInvalid),
        "the used code is dead"
    );
    assert!(Core::recover(&after, next, secret(PASSWORD)).is_ok());
    Ok(())
}

/// Another device counted its codes higher before this one made a newer code: the newer one is still the one kept.
#[test]
fn a_newer_code_beats_one_another_device_numbered_higher_by_counting() -> TestRes {
    let mut here = made()?;
    let root = here.vault.export_root_key()?;
    let elsewhere = serde_json::to_value(here.vault.recovery_wrap(
        rightkit_password_vault::RecoveryMethod::Code,
        b"made up secret of another device",
    )?)?;
    let served =
        rightkit_vault_sync::recovery_wraps::stamp(root.expose(), here.account(), &elsewhere, 7)
            .ok_or("no wrap")?;
    let code = here.new_recovery_code()?;
    here.adopt_served_wraps(std::slice::from_ref(&served));
    // A recovery's new code too, whatever the server shows: it is numbered by its time.
    here.supersede_served_codes(&[]);
    let number = here.recovery_wrap_value().and_then(|w| here.number_of(&w));
    assert!(number.is_some_and(|n| n > 1_700_000_000));
    here.adopt_served_wraps(&[served]);
    assert!(Core::recover(&here.persisted_json()?, code, secret(OTHER)).is_ok());
    Ok(())
}

#[test]
fn a_replaced_recovery_code_does_not_come_back_from_another_browser() -> TestRes {
    let mut here = made()?;
    let old = here.new_recovery_code()?;
    let mut there = Core::open(&here.persisted_json()?, secret(PASSWORD))?;
    let old_wrap = there.recovery_wrap_value().ok_or("no wrap")?;

    let new = here.new_recovery_code()?;
    let new_wrap = here.recovery_wrap_value().ok_or("no wrap")?;
    // The other browser takes the new code, and this one refuses the old one.
    there.adopt_served_wraps(std::slice::from_ref(&new_wrap));
    here.adopt_served_wraps(&[old_wrap]);
    for core in [&here, &there] {
        let stored = core.persisted_json()?;
        assert!(Core::recover(&stored, new.clone(), secret(OTHER)).is_ok());
        assert_eq!(
            code_of(Core::recover(&stored, old.clone(), secret(OTHER))),
            Some(Code::RecoveryInvalid)
        );
    }
    // Recovering makes a code newer than the one it used.
    let (recovered, _) = Core::recover(&here.persisted_json()?, new, secret(OTHER))?;
    let after = recovered.recovery_wrap_value().ok_or("no wrap")?;
    there.adopt_served_wraps(std::slice::from_ref(&after));
    assert_eq!(there.recovery_wrap_value(), Some(after));
    Ok(())
}

#[test]
fn a_note_opens_only_for_its_purpose_and_its_vault() -> TestRes {
    let (mut a, b) = (made()?, made()?);
    let sealed = a.seal_note("sheet", b"made up")?;
    assert_eq!(&*a.open_note("sheet", &sealed)?, b"made up");
    assert!(a.open_note("other", &sealed).is_err());
    assert!(b.open_note("sheet", &sealed).is_err());
    a.lock();
    assert!(a.open_note("sheet", &sealed).is_err());
    Ok(())
}

#[test]
fn sign_up_makes_a_vault_the_worker_can_be_claimed_with() -> TestRes {
    let mut keys = CoreKeys::new(None);
    keys.check_strength(PASSWORD)?;
    assert!(keys.check_strength("aaaaaaaaaaaaaaaa").is_err());
    let created = keys.create_vault(ACCOUNT, PASSWORD)?;
    let sheet = keys.seal(created.recovery_code.as_bytes())?;
    assert_eq!(&*keys.open(&sheet)?, created.recovery_code.as_bytes());
    let made = keys.made.ok_or("no vault")?;

    assert_eq!(
        created.owner_claim.pointer("/entry/account"),
        Some(&json!(ACCOUNT))
    );
    assert_eq!(created.salt.len(), 32);
    assert_eq!(created.kdf.pointer("/memory_kib"), Some(&json!(65536)));
    // The registered key is the one the password derives with this salt.
    let master = rightkit_password_vault::MasterKeys::derive_hex(
        PASSWORD,
        &created.salt,
        KdfParams::recommended(),
        ACCOUNT,
    )?;
    let registered: String = master
        .proof_public_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(registered, created.public_key);

    let reopened = Core::open(&made.persisted, secret(PASSWORD))?;
    let pin: Value = serde_json::from_str(&made.pin)?;
    assert_eq!(pin.get("rootDevice"), Some(&json!(reopened.device_id())));
    assert_eq!(pin.get("rosterSeq"), Some(&json!(1)));
    let (recovered, _) = Core::recover(&made.persisted, created.recovery_code, secret(OTHER))?;
    assert_eq!(recovered.account(), ACCOUNT);
    Ok(())
}

#[test]
fn a_local_copy_is_recovered_from_a_pasted_sheet_and_the_text_is_not_echoed() -> TestRes {
    let mut core = made()?;
    let code = core.new_recovery_code()?;
    let stored = core.persisted_json()?;
    let another = rightkit_vault_sync::recovery::generate_code()?;
    let none = zeroize::Zeroizing::new("A recovery sheet with no code. ".repeat(5));
    assert_eq!(
        code_of(Core::recover(&stored, none, secret(OTHER))),
        Some(Code::RecoveryCodeMissing)
    );
    let two = zeroize::Zeroizing::new(format!("{}\n{}", *code, *another));
    let refused = Core::recover(&stored, two, secret(OTHER)).err();
    assert!(refused.is_some_and(|e| {
        e.code() == Code::RecoveryCodesDiffer && !e.to_string().contains("RPR1")
    }));
    let sheet = zeroize::Zeroizing::new(format!(
        "Recovery sheet\nRecovery code\n{}\nThis code is only for a forgotten master password.",
        code.to_lowercase()
    ));
    assert!(Core::recover(&stored, sheet, secret(OTHER)).is_ok());
    Ok(())
}
