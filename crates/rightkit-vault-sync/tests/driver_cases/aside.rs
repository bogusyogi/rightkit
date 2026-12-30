//! The vault of a device set aside so that it can sign in again (`vault.sync.set_aside`).

use super::driver_support::*;
use super::{provisioned, sign_in_state};

use std::path::{Path, PathBuf};

use rightkit_vault_sync::{RosterEntry, SyncServer};
use serde_json::{json, Value};

const ACCOUNT: &str = "acct_drivertest";

fn set_aside(device: &Device) -> R<(PathBuf, bool)> {
    let done = device.run("vault.sync.set_aside", json!({}))?;
    Ok((
        PathBuf::from(text(&done, "folder")?),
        done["unsent"].as_bool().ok_or("no unsent")?,
    ))
}

fn refused(device: &Device) -> Option<String> {
    device
        .try_run("vault.sync.set_aside", json!({}))
        .err()
        .map(|e| e.code.to_string())
}

fn sign_in(device: &Device, server: &MemServer) -> R {
    let signed = device.run(
        "vault.sync.sign_in",
        json!({ "account": ACCOUNT, "password": PASSPHRASE, "state": sign_in_state(server) }),
    )?;
    let entry: RosterEntry =
        serde_json::from_value(signed["enroll"]["entry"].clone()).map_err(|e| e.to_string())?;
    server.roster_append(&entry).map_err(|e| format!("{e:?}"))?;
    device.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    device.sync_on()?;
    device.sync()?;
    Ok(())
}

fn kept(device: &Device, account: &str) -> R<bool> {
    device.store.exists(account).map_err(|e| e.to_string())
}

/// The titles in the vault file the folder keeps, opened with the password.
fn folder_titles(folder: &Path) -> R<Vec<String>> {
    let mut vault = rightkit_password_vault::Vault::open(&folder.join("personal.rkpv"))
        .map_err(|e| e.to_string())?;
    vault.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    let mut titles: Vec<String> = vault
        .list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|item| item.title)
        .collect();
    titles.sort();
    Ok(titles)
}

#[test]
fn a_removed_device_sets_its_vault_aside_and_signs_in_again() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let second = join(&first, &server)?;
    first.save(None, &first.first_collection()?, "shared")?;
    first.sync()?;
    second.sync()?;
    let listed = first.run("vault.sync.devices", json!({}))?;
    let other = listed["devices"]
        .as_array()
        .and_then(|devices| devices.iter().find(|d| d["this_device"] == false))
        .ok_or("no other device")?;
    first.run("vault.sync.revoke", json!({ "device": other["id"] }))?;
    first.sync()?;
    first.sync()?;
    second.save(None, &second.first_collection()?, "never sent")?;
    let removed = second.run("vault.sync.now", json!({}))?;
    assert_eq!(removed["code"], "self_revoked", "{removed}");
    second.run("vault.lock", json!({}))?;
    second
        .store
        .set_str("vault-device-key", "made-up")
        .map_err(|e| e.to_string())?;

    let (folder, unsent) = set_aside(&second)?;
    assert!(unsent);
    assert!(!second.file("rkpv").exists());
    assert!(!second.file("rkpv.sync").exists());
    assert!(folder.join("personal.rkpv.sync").exists());
    assert!(!kept(&second, "device-keys")?);
    assert!(!kept(&second, "vault-device-key")?);
    assert_eq!(second.run("vault.status", json!({}))?["exists"], false);
    let status = second.run("vault.sync.status", json!({}))?;
    assert_eq!(status["configured"], false, "{status}");
    assert_eq!(folder_titles(&folder)?, ["never sent", "shared"]);

    sign_in(&second, &server)?;
    assert_eq!(second.titles()?, ["shared"]);
    Ok(())
}

#[test]
fn a_restored_vault_signs_in_once_set_aside_and_the_folder_restores() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    first.save(None, &first.first_collection()?, "shared")?;
    first.sync()?;
    let backup = first.folder.join("away").join("one.rkbackup");
    first.run("vault.backup.export", json!({ "path": backup }))?;
    let restored = Device::new("restored", &server)?;
    let open = |path: &Path| json!({ "path": path, "password": PASSPHRASE });
    restored.run("vault.backup.restore", open(&backup))?;

    let (folder, _) = set_aside(&restored)?;
    sign_in(&restored, &server)?;
    assert_eq!(restored.titles()?, ["shared"]);

    let again = Device::new("from-folder", &server)?;
    again.run(
        "vault.backup.restore",
        open(&folder.join("personal.rkbackup")),
    )?;
    again.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    assert_eq!(again.titles()?, ["shared"]);
    Ok(())
}

#[test]
fn what_was_saved_with_sync_off_is_unsent_and_what_was_sent_is_not() -> R {
    let first = first_device(&MemServer::default())?;
    first.save(None, &first.first_collection()?, "sent")?;
    first.sync()?;
    assert!(!set_aside(&first)?.1);

    let second = first_device(&MemServer::default())?;
    second.sync_off()?;
    second.save(None, &second.first_collection()?, "never sent")?;
    let (folder, unsent) = set_aside(&second)?;
    assert!(unsent);
    assert_eq!(folder_titles(&folder)?, ["never sent"]);
    Ok(())
}

#[test]
fn two_moves_on_one_day_make_two_folders() -> R {
    let server = MemServer::default();
    let device = Device::new("twice", &server)?;
    let create = json!({ "account_id": ACCOUNT, "password": PASSPHRASE });
    device.run("vault.create", create.clone())?;
    let (one, _) = set_aside(&device)?;
    device.run("vault.create", create)?;
    let (two, _) = set_aside(&device)?;
    assert_ne!(one, two);
    assert!(one.join("personal.rkpv").exists() && two.join("personal.rkpv").exists());
    Ok(())
}

#[test]
fn an_open_extension_is_locked_and_may_not_ask() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let session = first.open_extension()?;
    let asked = first.popup(Some(&session), "vault.sync.set_aside", json!({}));
    assert!(asked.is_err_and(|e| e.contains("forbidden")));
    assert!(first.file("rkpv").exists());
    first.run("vault.lock", json!({}))?;
    set_aside(&first)?;
    let popup = first.popup(Some(&session), "vault.status", json!({}))?;
    assert_eq!(popup["unlocked"], false, "{popup}");
    Ok(())
}

#[test]
fn each_refusal_leaves_the_vault_where_it_is() -> R {
    let server = MemServer::default();
    let empty = Device::new("empty", &server)?;
    assert_eq!(refused(&empty).as_deref(), Some("no_vault"));

    let first = provisioned(&server)?;
    std::fs::write(first.file("rkpv.away"), b"{}").map_err(|e| e.to_string())?;
    assert_eq!(refused(&first).as_deref(), Some("travel_away"));
    std::fs::remove_file(first.file("rkpv.away")).map_err(|e| e.to_string())?;

    // A join begun while there was no vault, then a vault made beside it.
    let joining = Device::new("joining", &server)?;
    joining.run("vault.sync.join_begin", json!({ "account": ACCOUNT }))?;
    joining.run(
        "vault.create",
        json!({ "account_id": ACCOUNT, "password": PASSPHRASE }),
    )?;
    assert_eq!(refused(&joining).as_deref(), Some("join_open"));
    assert!(joining.file("rkpv").exists());

    if let Some(auth) = held(&server.0).auth.as_mut() {
        auth.lose_rotate_answer = true;
    }
    let changed = first.try_run(
        "vault.change_password",
        json!({ "current_password": PASSPHRASE, "new_password": NEW }),
    );
    assert!(changed.is_err());
    assert_eq!(refused(&first).as_deref(), Some("password_change_pending"));
    assert!(first.file("rkpv").exists());
    assert!(kept(&first, "device-keys")?);
    Ok(())
}

/// What a crash leaves: the record of the move and the folder it names.
fn marked(device: &Device) -> R<PathBuf> {
    let folder = device.folder.join("data").join("set-aside-2000-01-01");
    std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
    let marker = json!({
        "format": "rightkit-set-aside/1", "folder": "set-aside-2000-01-01",
        "account": ACCOUNT, "unsent": false,
    });
    std::fs::write(
        device.folder.join("data").join("personal.rkpv.set-aside"),
        marker.to_string(),
    )
    .map_err(|e| e.to_string())?;
    Ok(folder)
}

#[test]
fn an_interrupted_move_is_undone_or_finished_at_the_next_start() -> R {
    let io = |e: std::io::Error| e.to_string();
    let server = MemServer::default();
    let first = first_device(&server)?;
    first.run("vault.lock", json!({}))?;
    let marker = first.folder.join("data").join("personal.rkpv.set-aside");
    let start = || Device::open(first.folder.clone(), first.store.clone(), server.clone());

    // Cut short before the vault file moved.
    let folder = marked(&first)?;
    std::fs::write(folder.join("personal.rkbackup"), b"half").map_err(io)?;
    let undone = start()?;
    assert!(!marker.exists() && !folder.exists());
    assert!(first.file("rkpv").exists() && first.file("rkpv.sync").exists());
    assert!(kept(&first, "device-keys")?);

    // Cut short right after it.
    let folder = marked(&first)?;
    std::fs::rename(first.file("rkpv"), folder.join("personal.rkpv")).map_err(io)?;
    let finished = start()?;
    assert!(!marker.exists() && !first.file("rkpv.sync").exists());
    assert!(folder.join("personal.rkpv.sync").exists());
    assert!(!kept(&first, "device-keys")?);
    let status: Value = finished.run("vault.sync.status", json!({}))?;
    assert_eq!(status["configured"], false, "{status}");
    // They share the first device's folder, which only the first removes.
    std::mem::forget(undone);
    std::mem::forget(finished);
    Ok(())
}
