//! A master password reset elsewhere, taken into the vault that still has the forgotten one (`vault.sync.take_header`).
//! The reset is stood in for by a second device that changes the password and publishes the header.

mod driver_support;

use driver_support::*;

use serde_json::{json, Value};

const NEW: &str = "violet anchor pudding 41";
const ACCOUNT: &str = "acct_drivertest";

/// What `GET /v2/auth/header` answers.
fn served(server: &MemServer) -> Value {
    let log = held(&server.0).clone();
    let auth = log.auth.unwrap_or_default();
    json!({ "header": auth.header, "roster": log.roster, "record": auth.record })
}

/// The desktop under test and the device the password is reset on, both on one server with the proof routes.
fn two_devices(server: &MemServer) -> R<(Device, Device)> {
    held(&server.0).auth = Some(Auth::default());
    let first = first_device(server)?;
    let mut vault =
        rightkit_password_vault::Vault::open(&first.file("rkpv")).map_err(|e| e.to_string())?;
    vault.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    let key = vault.master_keys().ok_or("no keys")?.proof_public_key();
    if let Some(auth) = held(&server.0).auth.as_mut() {
        auth.proof_key = key;
    }
    let second = join(&first, server)?;
    first.sync()?;
    Ok((first, second))
}

fn reset(second: &Device) -> R {
    second.run(
        "vault.change_password",
        json!({ "current_password": PASSPHRASE, "new_password": NEW }),
    )?;
    second.sync()?;
    Ok(())
}

fn take(device: &Device, password: &str, state: Value) -> Result<(), String> {
    device
        .try_run(
            "vault.sync.take_header",
            json!({ "account": ACCOUNT, "password": password, "state": state }),
        )
        .map(|_| ())
        .map_err(|e| e.code.to_string())
}

fn bytes(device: &Device) -> R<Vec<u8>> {
    std::fs::read(device.file("rkpv")).map_err(|e| e.to_string())
}

fn opens(device: &Device, password: &str) -> bool {
    let unlocked = device
        .try_run("vault.unlock", json!({ "password": password }))
        .is_ok();
    unlocked && device.try_run("vault.lock", json!({})).is_ok()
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
            vault
                .rotate_root()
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
