//! The vault of a device set aside so that it can sign in again (`vault.sync.set_aside`).

use super::driver_support::*;
use super::{provisioned, sign_in_state};

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_credentials::{
    Backend, Config as StoreConfig, Interaction, Namespace, Result as StoreResult, Secret, Store,
};
use rightkit_fs::lock::{FileLock, LockKind, LockOptions};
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
    // The window is locked and the extension is open when the window asks.
    first.run("vault.lock", json!({}))?;
    let popup = first.popup(Some(&session), "vault.status", json!({}))?;
    assert_eq!(popup["unlocked"], true, "{popup}");
    set_aside(&first)?;
    // With a vault here again, the old session must not open it.
    first.run(
        "vault.create",
        json!({ "account_id": ACCOUNT, "password": PASSPHRASE }),
    )?;
    let popup = first.popup(Some(&session), "vault.status", json!({}))?;
    assert_eq!(popup["unlocked"], false, "{popup}");
    Ok(())
}

/// A new item with an attached file.
fn attach(device: &Device) -> R<String> {
    let id = device.save(None, &device.first_collection()?, "passport")?;
    let scan = device.folder.join("scan.pdf");
    std::fs::write(&scan, b"made-up scan").map_err(|e| e.to_string())?;
    let item = device.run("vault.get", json!({ "id": id }))?;
    device.run(
        "vault.attachment.add",
        json!({ "id": id, "expected_revision": item["revision"], "path": scan }),
    )?;
    Ok(id)
}

#[test]
fn a_sent_attachment_is_not_unsent_and_the_folder_brings_it_back() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let id = attach(&first)?;
    first.sync()?;
    let (folder, unsent) = set_aside(&first)?;
    assert!(!unsent);

    let again = Device::new("files-back", &server)?;
    again.run(
        "vault.backup.restore",
        json!({ "path": folder.join("personal.rkbackup"), "password": PASSPHRASE }),
    )?;
    again.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    let listed = again.run("vault.attachments", json!({ "id": id }))?;
    let copy = again.folder.join("copy.pdf");
    again.run(
        "vault.attachment.save",
        json!({ "id": id, "attachment": listed["attachments"][0]["id"], "path": copy }),
    )?;
    let back = std::fs::read(&copy).map_err(|e| e.to_string())?;
    assert_eq!(back, b"made-up scan");
    Ok(())
}

#[test]
fn an_attachment_the_server_never_got_is_unsent() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    held(&server.0).refuse_files = true;
    attach(&first)?;
    // The item goes, its file does not.
    let status = first.run("vault.sync.now", json!({}))?;
    assert_eq!(status["pending_ops"], 0, "{status}");
    assert!(set_aside(&first)?.1);
    Ok(())
}

#[test]
fn a_delete_made_offline_is_unsent_and_a_delete_from_the_server_is_not() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let id = first.save(None, &first.first_collection()?, "gone")?;
    first.sync()?;
    let second = join(&first, &server)?;
    second.sync()?;
    second.run("vault.delete", json!({ "id": id }))?;
    second.sync()?;
    first.sync()?;
    assert!(first.titles()?.is_empty());
    assert!(!set_aside(&first)?.1);

    let other = first_device(&MemServer::default())?;
    let id = other.save(None, &other.first_collection()?, "gone")?;
    other.sync()?;
    other.sync_off()?;
    other.run("vault.delete", json!({ "id": id }))?;
    assert!(set_aside(&other)?.1);

    // Made and deleted before the server heard of it: nothing is missing there.
    let third = first_device(&MemServer::default())?;
    third.sync()?;
    third.sync_off()?;
    let id = third.save(None, &third.first_collection()?, "never known")?;
    third.run("vault.delete", json!({ "id": id }))?;
    assert!(!set_aside(&third)?.1);
    Ok(())
}

#[test]
fn the_old_sync_token_does_not_stay() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    first.run("vault.sync.set_token", json!({ "token": "made-up-token" }))?;
    assert!(kept(&first, "sync-token")?);
    set_aside(&first)?;
    assert!(!kept(&first, "sync-token")?);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn a_vault_file_that_cannot_be_moved_stays_in_use() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let flag = |flag: &str| {
        std::process::Command::new("chflags")
            .arg(flag)
            .arg(first.file("rkpv"))
            .status()
            .map_err(|e| e.to_string())
    };
    flag("uchg")?;
    let answer = refused(&first);
    flag("nouchg")?;
    assert_eq!(answer.as_deref(), Some("state"));
    assert!(first.file("rkpv").exists() && first.file("rkpv.sync").exists());
    let marker = first.folder.join("data").join("personal.rkpv.set-aside");
    assert!(!marker.exists());
    assert!(kept(&first, "device-keys")?);
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    first.sync()?;
    Ok(())
}

type Gate = (Sender<()>, Receiver<()>);

/// A credential store that stops inside the first write of the device keys until it is told to go on.
struct Stops {
    kept: MemKeychain,
    gate: Mutex<Option<Gate>>,
}

impl Backend for Stops {
    fn name(&self) -> &'static str {
        "memory that stops"
    }
    fn get(&self, n: &Namespace, a: &str, m: Interaction) -> StoreResult<Option<Secret>> {
        self.kept.get(n, a, m)
    }
    fn exists(&self, n: &Namespace, a: &str, m: Interaction) -> StoreResult<bool> {
        self.kept.exists(n, a, m)
    }
    fn set(&self, n: &Namespace, a: &str, v: &Secret, m: Interaction) -> StoreResult<()> {
        let gate = held(&self.gate).take_if(|_| a == "device-keys");
        if let Some((entered, release)) = gate {
            let _told = entered.send(());
            let _waited = release.recv_timeout(Duration::from_secs(60));
        }
        self.kept.set(n, a, v, m)
    }
    fn add_if_absent(
        &self,
        n: &Namespace,
        a: &str,
        v: &Secret,
        m: Interaction,
    ) -> StoreResult<bool> {
        self.kept.add_if_absent(n, a, v, m)
    }
    fn delete(&self, n: &Namespace, a: &str, m: Interaction) -> StoreResult<bool> {
        self.kept.delete(n, a, m)
    }
}

#[test]
fn a_join_being_finished_answers_join_open_and_is_not_waited_for() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    let (entered_tx, entered) = channel();
    let (release, released) = channel();
    let folder = first.folder.join("joiner");
    std::fs::create_dir_all(folder.join("data")).map_err(|e| e.to_string())?;
    let namespace = Namespace::new("app.example.sync-test").map_err(|e| e.to_string())?;
    let keychain = Arc::new(Stops {
        kept: MemKeychain::default(),
        gate: Mutex::new(Some((entered_tx, released))),
    });
    let store = Store::open(StoreConfig::new(namespace).backend(keychain));
    let new = Device::open(folder, store, server.clone())?;

    let (answered_tx, answered) = channel();
    let code = std::thread::scope(|scope| {
        let (approver, joiner) = (&first, &new);
        // It cannot finish: a vault is made here while it is stopped.
        scope.spawn(move || join_as(approver, joiner));
        let code = entered
            .recv_timeout(Duration::from_secs(60))
            .map_err(|e| e.to_string())
            .and_then(|()| {
                joiner.run(
                    "vault.create",
                    json!({ "account_id": ACCOUNT, "password": PASSPHRASE }),
                )
            })
            .and_then(|_| {
                scope.spawn(move || answered_tx.send(refused(joiner)));
                answered
                    .recv_timeout(Duration::from_secs(20))
                    .map_err(|e| format!("set_aside did not answer: {e}"))
            });
        let _released = release.send(());
        code
    })?;
    assert_eq!(code.as_deref(), Some("join_open"));
    assert!(new.file("rkpv").exists());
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

/// Locks, and gives the sync run time to write its state: the tests then move files under it.
fn lock_and_settle(device: &Device) -> R {
    device.run("vault.lock", json!({}))?;
    std::thread::sleep(Duration::from_secs(1));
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
    lock_and_settle(&first)?;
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

#[test]
fn a_move_that_another_process_holds_is_not_touched() -> R {
    let server = MemServer::default();
    let first = first_device(&server)?;
    lock_and_settle(&first)?;
    let folder = marked(&first)?;
    let data = first.folder.join("data");
    let marker = data.join("personal.rkpv.set-aside");
    let lock = data.join("personal.rkpv.set-aside.lock");
    let theirs = FileLock::acquire_kind(&lock, LockKind::Flock, &LockOptions::default())
        .map_err(|e| e.to_string())?;
    let start = || Device::open(first.folder.clone(), first.store.clone(), server.clone());
    let meanwhile = start()?;
    assert!(marker.exists() && folder.exists());
    drop(theirs);
    let after = start()?;
    assert!(!marker.exists() && !folder.exists());
    // They share the first device's folder, which only the first removes.
    std::mem::forget(meanwhile);
    std::mem::forget(after);
    Ok(())
}

#[test]
fn a_crash_part_way_through_the_rest_is_finished_at_the_next_start() -> R {
    let io = |e: std::io::Error| e.to_string();
    let server = MemServer::default();
    let first = first_device(&server)?;
    attach(&first)?;
    first.sync()?;
    first.run("vault.sync.set_token", json!({ "token": "made-up-token" }))?;
    lock_and_settle(&first)?;
    let folder = marked(&first)?;
    // The vault and its sync state are across; the attached files and the keys are not.
    std::fs::rename(first.file("rkpv"), folder.join("personal.rkpv")).map_err(io)?;
    std::fs::rename(first.file("rkpv.sync"), folder.join("personal.rkpv.sync")).map_err(io)?;
    let data = first.folder.join("data");
    let attachments = data.join("personal.rkpv.attachments");
    assert!(attachments.exists());

    let finished = Device::open(first.folder.clone(), first.store.clone(), server.clone())?;
    assert!(!data.join("personal.rkpv.set-aside").exists());
    assert!(!attachments.exists() && !first.file("rkpv.files").exists());
    assert!(folder.join("personal.rkpv.files").exists());
    assert!(!kept(&first, "device-keys")? && !kept(&first, "sync-token")?);
    std::mem::forget(finished);
    Ok(())
}
