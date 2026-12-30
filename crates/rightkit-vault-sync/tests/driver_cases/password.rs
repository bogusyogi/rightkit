use std::path::Path;

use rightkit_password_vault::Vault;
use rightkit_vault_sync::sign_in_device_keys;

use super::*;

const NEW: &str = "violet anchor pudding 41";

/// Whether the vault file, as a restarted app would read it, opens with `password`.
fn opens(file: &Path, password: &str) -> bool {
    Vault::open(file).is_ok_and(|mut v| v.unlock(password).is_ok())
}

fn pending(file: &Path) -> bool {
    Vault::open(file).is_ok_and(|v| v.password_change_pending())
}

fn worker(server: &MemServer, set: impl FnOnce(&mut Auth)) {
    if let Some(auth) = held(&server.0).auth.as_mut() {
        set(auth);
    }
}

fn change(device: &Device) -> Option<String> {
    let params = json!({ "current_password": PASSPHRASE, "new_password": NEW });
    device
        .try_run("vault.change_password", params)
        .err()
        .map(|e| e.code)
}

fn unlock(device: &Device, password: &str) -> R {
    device.run("vault.lock", json!({}))?;
    device.run("vault.unlock", json!({ "password": password }))?;
    Ok(())
}

#[test]
fn a_lost_answer_after_the_worker_rotated_leaves_both_passwords_until_the_change_completes() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let file = first.file("rkpv");
    worker(&server, |a| a.lose_rotate_answer = true);
    assert_eq!(change(&first).as_deref(), Some("offline"));

    // Restarted while the Worker cannot be asked: either password opens it, and neither settles it.
    worker(&server, |a| a.offline = true);
    first.run("vault.lock", json!({}))?;
    assert!(opens(&file, PASSPHRASE) && opens(&file, NEW));
    unlock(&first, NEW)?;
    unlock(&first, PASSPHRASE)?;
    first.run("vault.lock", json!({}))?;
    assert!(pending(&file));

    worker(&server, |a| a.offline = false);
    first.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    first.sync()?;
    first.run("vault.lock", json!({}))?;
    assert!(!pending(&file));
    assert!(opens(&file, NEW) && !opens(&file, PASSPHRASE));
    // The new header was published, so a new device signs in with the new password.
    let new = Device::new("after-lost-answer", &server)?;
    new.sync_on()?;
    new.run(
        "vault.sync.sign_in",
        json!({ "account": "acct_drivertest", "password": NEW, "state": sign_in_state(&server) }),
    )?;
    Ok(())
}

#[test]
fn a_change_the_worker_never_got_stays_pending_and_does_not_block_with_sync_off() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let file = first.file("rkpv");
    worker(&server, |a| a.drop_rotate = true);
    assert_eq!(change(&first).as_deref(), Some("offline"));
    worker(&server, |a| a.drop_rotate = false);

    // The request could still arrive: kept.
    first.sync()?;
    assert!(pending(&file));
    first.sync_off()?;
    assert_eq!(change(&first), None);
    first.run("vault.lock", json!({}))?;
    assert!(!pending(&file));
    assert!(opens(&file, NEW) && !opens(&file, PASSPHRASE));
    Ok(())
}

#[test]
fn a_refusal_of_a_change_the_worker_took_commits_it() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    worker(&server, |a| a.refuse_after_apply = true);
    assert_eq!(change(&first), None);
    first.run("vault.lock", json!({}))?;
    let file = first.file("rkpv");
    assert!(!pending(&file));
    assert!(opens(&file, NEW) && !opens(&file, PASSPHRASE));
    Ok(())
}

/// Only this device's clock says how long an unanswered request can still arrive: the salt is all it takes from the
/// Worker.
#[test]
fn an_undelivered_change_is_given_up_on_this_devices_clock() -> R {
    let fail = |e: rightkit_password_vault::Error| e.to_string();
    let mut vault =
        Vault::create_in_memory(PASSPHRASE, "Personal", KdfParams::minimum()).map_err(fail)?;
    let change = vault
        .prepare_password_change(PASSPHRASE, NEW)
        .map_err(fail)?;
    vault.record_password_change(&change, 100).map_err(fail)?;
    let old = vault.kdf().1.to_string();
    assert_eq!(vault.settle_password_change(&old, 130).map_err(fail)?, None);
    assert_eq!(
        vault.settle_password_change(&old, 161).map_err(fail)?,
        Some(false)
    );
    assert!(!vault.password_change_pending());
    Ok(())
}

#[test]
fn a_refused_change_is_dropped_at_once() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    worker(&server, |a| a.refuse_rotate = true);
    assert_eq!(change(&first).as_deref(), Some("server_refused"));
    first.run("vault.lock", json!({}))?;
    assert!(!pending(&first.file("rkpv")));
    assert!(!opens(&first.file("rkpv"), NEW));
    Ok(())
}

/// The process ends after the change is recorded and before it is committed.
#[test]
fn a_crash_between_telling_the_worker_and_committing_is_finished_after_the_restart() -> R {
    let fail = |e: rightkit_password_vault::Error| e.to_string();
    let mut vault =
        Vault::create_in_memory(PASSPHRASE, "Personal", KdfParams::minimum()).map_err(fail)?;
    let change = vault
        .prepare_password_change(PASSPHRASE, NEW)
        .map_err(fail)?;
    let salt = change.kdf().1.to_string();
    vault.record_password_change(&change, 100).map_err(fail)?;
    let stored = vault.to_bytes().map_err(fail)?;
    drop(vault);

    let mut restarted = Vault::open_from_bytes(&stored).map_err(fail)?;
    restarted.unlock(NEW).map_err(fail)?;
    assert!(restarted.master_keys().is_none());
    assert_eq!(
        restarted.settle_password_change(&salt, 500).map_err(fail)?,
        Some(true)
    );
    assert!(restarted.master_keys().is_some());
    restarted.lock();
    assert!(restarted.unlock(PASSPHRASE).is_err());
    restarted.unlock(NEW).map_err(fail)?;
    Ok(())
}

// ---- removing a device ------------------------------------------------------------------------------------------

#[derive(Default)]
struct Keep(Arc<Mutex<Option<VaultHandle>>>);

impl AgentHook for Keep {
    fn call(
        &self,
        _: &Caller<'_>,
        method: &str,
        _: &Value,
        _: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        Err(JobError::new("unknown_method", method))
    }
    fn on_lock(&self) {}
    fn connection_closed(&self, _: u64) {}
    fn attach_vault(&self, handle: VaultHandle) {
        *held(&self.0) = Some(handle);
    }
}

/// The same device with its commands rebuilt over a hook that keeps the vault handle.
fn keeping_handle(
    mut device: Device,
    server: &MemServer,
) -> R<(Device, Arc<Mutex<Option<VaultHandle>>>)> {
    device.run("vault.lock", json!({}))?;
    let vault_file = device.file("rkpv");
    let server = server.clone();
    let host = SyncHost::new(DriverConfig {
        vault_file: vault_file.clone(),
        settings_dir: device.folder.join("data").join("sync"),
        store: device.store.clone(),
        device_key: Arc::new(StoreKey(device.store.clone())),
        format_prefix: "example".into(),
        notice: |_| {},
        connect: Arc::new(move |_, _, _, _| Ok(Box::new(server.clone()))),
    });
    let keep = Keep::default();
    let handle = keep.0.clone();
    let vault = VaultCommands::new(
        vault_file,
        KdfParams::minimum(),
        Box::new(StoreKey(device.store.clone())),
    )
    .with_agent(host.hook(Arc::new(keep)));
    device.commands = host.commands(Arc::new(vault));
    device.run("vault.unlock", json!({ "password": PASSPHRASE }))?;
    Ok((device, handle))
}

/// What a biometric unlock leaves: the root key open, the password's keys not held.
fn as_after_biometrics(handle: &Mutex<Option<VaultHandle>>) -> R {
    let handle = held(handle).clone().ok_or("no vault handle")?;
    handle
        .access()
        .with(|v| {
            let root = v
                .export_root_key()
                .map_err(|e| JobError::new("vault", e.to_string()))?;
            v.lock();
            v.unlock_with_root_key(root)
                .map_err(|e| JobError::new("vault", e.to_string()))
        })
        .map_err(|e| e.message)
}

fn replay(server: &MemServer) -> R<Roster> {
    let entries = held(&server.0).roster.clone();
    let root = entries.first().ok_or("empty list")?.device.clone();
    let mut roster = Roster::new("acct_drivertest", root);
    for entry in &entries {
        roster.apply(entry).map_err(|e| e.to_string())?;
    }
    Ok(roster)
}

fn sign_in_active(server: &MemServer, root: &[u8; 32]) -> R<bool> {
    let keys = sign_in_device_keys(root, "acct_drivertest").map_err(|e| e.to_string())?;
    Ok(replay(server)?.is_active(keys.id()))
}

fn root_of(file: &Path) -> R<rightkit_password_vault::RootKey> {
    let mut vault = Vault::open(file).map_err(|e| e.to_string())?;
    vault.unlock(PASSPHRASE).map_err(|e| e.to_string())?;
    vault.export_root_key().map_err(|e| e.to_string())
}

#[test]
fn removing_a_device_after_a_biometric_unlock_needs_the_password_and_then_ends_its_access() -> R {
    let server = MemServer::default();
    let first = provisioned(&server)?;
    let _second = join(&first, &server)?;
    first.sync()?;
    first.sync()?;
    let old_root = root_of(&first.file("rkpv"))?;
    assert!(sign_in_active(&server, old_root.expose())?);
    let (first, handle) = keeping_handle(first, &server)?;
    first.sync()?;
    let listed = first.run("vault.sync.devices", json!({}))?;
    let other = listed["devices"]
        .as_array()
        .and_then(|devices| devices.iter().find(|d| d["this_device"] == false))
        .ok_or("no other device")?["id"]
        .clone();

    as_after_biometrics(&handle)?;
    let before = held(&server.0).roster.len();
    let refused = first.try_run("vault.sync.revoke", json!({ "device": other }));
    assert_eq!(
        refused.err().map(|e| e.code).as_deref(),
        Some("password_required")
    );
    assert_eq!(held(&server.0).roster.len(), before);

    first.run(
        "vault.sync.revoke",
        json!({ "device": other, "password": PASSPHRASE }),
    )?;
    let new_root = root_of(&first.file("rkpv"))?;
    assert_ne!(new_root.expose(), old_root.expose());
    assert!(!sign_in_active(&server, old_root.expose())?);
    assert!(sign_in_active(&server, new_root.expose())?);
    Ok(())
}
