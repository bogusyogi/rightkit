//! A master password reset elsewhere, taken into the vault that still has the forgotten one (`vault.sync.take_header`).
//! The reset is stood in for by a second device that changes the password and publishes the header.

use super::driver_support::*;

use serde_json::{json, Value};

const ACCOUNT: &str = "acct_drivertest";
fn take(device: &Device, password: &str, state: Value) -> Result<(), String> {
    device
        .try_run(
            "vault.sync.take_header",
            json!({ "account": ACCOUNT, "password": password, "state": state }),
        )
        .map(|_| ())
        .map_err(|e| e.code.to_string())
}

#[test]
fn a_reset_password_is_taken_and_what_was_not_sent_stays() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    first.sync_off()?;
    first.save(None, &first.first_collection()?, "not sent yet")?;
    first.run("vault.lock", json!({}))?;
    let before = served(&server);
    reset(&second)?;

    let kept = bytes(&first)?;
    assert_eq!(
        take(&first, "not the password", served(&server))
            .err()
            .as_deref(),
        Some("header_old")
    );
    assert_eq!(
        take(&first, PASSPHRASE, before).err().as_deref(),
        None,
        "the header the vault already has is the current one"
    );
    assert_eq!(bytes(&first)?, kept);

    take(&first, NEW, served(&server))?;
    assert_eq!(first.run("vault.status", json!({}))?["unlocked"], false);
    assert!(!opens(&first, PASSPHRASE));
    first.run("vault.unlock", json!({ "password": NEW }))?;
    assert_eq!(first.titles()?, ["not sent yet"]);
    first.sync_on()?;
    first.sync()?;
    second.sync()?;
    assert_eq!(second.titles()?, ["not sent yet"]);
    Ok(())
}

#[test]
fn an_older_header_is_not_taken() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    let before = served(&server);
    reset(&second)?;
    first.run("vault.lock", json!({}))?;
    take(&first, NEW, served(&server))?;
    let kept = bytes(&first)?;
    assert_eq!(
        take(&first, PASSPHRASE, before).err().as_deref(),
        Some("header_old")
    );
    assert_eq!(bytes(&first)?, kept);
    assert!(opens(&first, NEW));
    Ok(())
}

#[test]
fn a_header_of_another_root_key_leaves_the_file_as_it_was() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    first.run("vault.lock", json!({}))?;
    let handle = held(&second.handle).clone().ok_or("no vault handle")?;
    handle
        .access()
        .with(|vault| {
            // The rotation needs the password's keys, which a published header leaves the vault without.
            vault
                .confirm_password(PASSPHRASE)
                .and_then(|()| vault.rotate_root())
                .map(|_| ())
                .map_err(|e| rightkit_password_vault::engine::JobError::new("error", e.to_string()))
        })
        .map_err(|e| e.message)?;
    reset(&second)?;
    let kept = bytes(&first)?;
    assert_eq!(
        take(&first, NEW, served(&server)).err().as_deref(),
        Some("other_root")
    );
    assert_eq!(bytes(&first)?, kept);
    assert!(opens(&first, PASSPHRASE));
    Ok(())
}

#[test]
fn an_open_extension_stays_open_and_the_window_stays_locked() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    let session = first.open_extension()?;
    first.run("vault.lock", json!({}))?;
    reset(&second)?;
    take(&first, NEW, served(&server))?;
    assert_eq!(first.run("vault.status", json!({}))?["unlocked"], false);
    let popup = first.popup(Some(&session), "vault.status", json!({}))?;
    assert_eq!(popup["unlocked"], true, "{popup}");
    first.run("vault.unlock", json!({ "password": NEW }))?;
    assert!(!opens(&first, PASSPHRASE));
    Ok(())
}

#[test]
fn another_account_or_an_open_window_is_refused() -> R {
    let server = MemServer::default();
    let (first, _second) = two_devices(&server)?;
    assert_eq!(
        take(&first, PASSPHRASE, served(&server)).err().as_deref(),
        Some("unlocked")
    );
    first.run("vault.lock", json!({}))?;
    let other = first.try_run(
        "vault.sync.take_header",
        json!({ "account": "acct_other", "password": PASSPHRASE, "state": served(&server) }),
    );
    assert_eq!(
        other.err().map(|e| e.code).as_deref(),
        Some("other_account")
    );
    Ok(())
}

#[test]
fn a_record_no_member_signed_is_refused() -> R {
    let server = MemServer::default();
    let (first, second) = two_devices(&server)?;
    first.run("vault.lock", json!({}))?;
    reset(&second)?;
    let mut altered = served(&server);
    altered["record"]["version"] = json!(9);
    let kept = bytes(&first)?;
    assert_eq!(
        take(&first, NEW, altered).err().as_deref(),
        Some("header_untrusted")
    );
    assert_eq!(bytes(&first)?, kept);
    Ok(())
}

#[test]
fn a_vault_that_never_synced_takes_no_header() -> R {
    let server = MemServer::default();
    let (_first, second) = two_devices(&server)?;
    reset(&second)?;
    let alone = Device::new("alone", &server)?;
    alone.run(
        "vault.create",
        json!({ "account_id": ACCOUNT, "password": PASSPHRASE }),
    )?;
    alone.run("vault.lock", json!({}))?;
    let kept = bytes(&alone)?;
    assert_eq!(
        take(&alone, NEW, served(&server)).err().as_deref(),
        Some("not_synced")
    );
    assert_eq!(bytes(&alone)?, kept);
    Ok(())
}
