use super::*;
use rightkit_password_vault::{ItemDraft, ItemKind, KdfParams};

type TestRes = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_deleted_moved_item_is_deleted_first_where_it_last_was() -> TestRes {
    let kdf = KdfParams::minimum();
    let mut vault = Vault::create_in_memory("made up words for a test", "Personal", kdf)?;
    vault.add_collection("Work")?;
    let mut ids: Vec<String> = vault.collections()?.into_iter().map(|c| c.id).collect();
    // Deletes are found in id order: the item moves to the later id, so the old place is found first.
    ids.sort();
    let (Some(from), Some(to)) = (ids.first(), ids.last()) else {
        return Err("no collection".into());
    };
    let draft = |id: Option<String>, collection: &str| ItemDraft {
        id,
        collection: collection.into(),
        kind: ItemKind::Note,
        title: "synthetic".into(),
        username: None,
        origins: Vec::new(),
        fields: Default::default(),
        secrets: Default::default(),
        meta: None,
        keep_history: true,
    };
    let saved = vault.save(draft(None, from), 1)?;
    let client = SyncClient::create(
        vault.account(),
        DeviceKeys::generate()?,
        SyncConfig::default(),
    )?;
    let mut mirror = Mirror::new(client, None);
    mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
    vault.save(draft(Some(saved.id.clone()), to), 2)?;
    mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
    vault.delete_at(&saved.id, 3)?;
    let facts = gather(&mut vault, &mirror.client, None).map_err(|_| "gather")?;
    assert_eq!(
        facts.deleted,
        [(to.clone(), saved.id.clone()), (from.clone(), saved.id)]
    );
    Ok(())
}

#[test]
fn a_revision_a_reconcile_already_queued_is_not_held_back() -> TestRes {
    let keys = DeviceKeys::generate()?;
    let kdf = KdfParams::minimum();
    let mut vault = Vault::create_in_memory("made up words for a test", "Personal", kdf)?;
    let collection = vault
        .collections()?
        .first()
        .ok_or("no collection")?
        .id
        .clone();
    let draft = |id: Option<String>, title: &str| ItemDraft {
        id,
        collection: collection.clone(),
        kind: ItemKind::Note,
        title: title.into(),
        username: None,
        origins: Vec::new(),
        fields: Default::default(),
        secrets: Default::default(),
        meta: None,
        keep_history: true,
    };
    let saved = vault.save(draft(None, "synthetic"), 1)?;
    let client = SyncClient::create(vault.account(), keys, SyncConfig::default())?;
    let facts = gather(&mut vault, &client, None).map_err(|_| "gather")?;
    let mut mirror = Mirror::new(client, None);
    mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
    assert_eq!(mirror.client.pending_ops().len(), 1);
    // The write that made it reports it too, late.
    for export in facts.exports {
        mirror.enqueue(&mut vault, export);
    }
    assert!(mirror.deferred.is_empty() && mirror.problem.is_none());
    assert_eq!(mirror.client.pending_ops().len(), 1);

    // Saved twice before a full check queues the newest: the write in between is reported last.
    vault.save(draft(Some(saved.id.clone()), "between"), 2)?;
    let between = gather(&mut vault, &mirror.client, None).map_err(|_| "gather")?;
    vault.save(draft(Some(saved.id), "newest"), 3)?;
    mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
    assert_eq!(mirror.client.pending_ops().len(), 2);
    assert_eq!(between.exports.len(), 1);
    for export in between.exports {
        mirror.enqueue(&mut vault, export);
    }
    assert!(mirror.deferred.is_empty() && mirror.problem.is_none());
    assert_eq!(mirror.client.pending_ops().len(), 2);
    Ok(())
}

#[test]
fn a_rotation_is_owed_from_before_the_revocation_and_only_if_it_happens() -> TestRes {
    let account = "acct_owed_2";
    let mut client = SyncClient::create(account, DeviceKeys::generate()?, SyncConfig::default())?;
    let second = DeviceKeys::generate()?;
    let entry = crate::recovery_device::enrollment(
        client.roster(),
        client.device_keys(),
        &second,
        (0, crate::ZERO_HASH),
        crate::PairingProof {
            nonce_new: [1; 16],
            nonce_approver: [2; 16],
        },
    );
    client.finish_enrollment(entry.clone(), entry.subject_signature.clone())?;
    let mut vault = Vault::create_in_memory_for_account(
        account,
        "made up words for a test",
        "Personal",
        KdfParams::minimum(),
    )?;
    let mut mirror = Mirror::new(client, None);
    mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
    let before = *vault.export_root_key()?.expose();

    // Recorded, and then the revocation never happened.
    mirror
        .owe_root_rotation(&mut vault, second.id())
        .map_err(|_| "owe")?;
    mirror.rotations(&mut vault).map_err(|_| "rotations")?;
    assert_eq!(mirror.status()["root_rotation_owed"], false);
    assert_eq!(*vault.export_root_key()?.expose(), before);

    // Recorded, revoked, and the vault locked before the rotation: it is still owed at the next unlock.
    mirror
        .owe_root_rotation(&mut vault, second.id())
        .map_err(|_| "owe")?;
    mirror.client.revoke(second.id())?;
    vault.lock();
    assert!(mirror.rotations(&mut vault).is_err());
    vault.unlock("made up words for a test")?;
    mirror.rotations(&mut vault).map_err(|_| "rotations")?;
    assert_eq!(mirror.status()["root_rotation_owed"], false);
    assert_ne!(*vault.export_root_key()?.expose(), before);
    Ok(())
}

/// A revocation on a vault opened without the password: the root key cannot rotate yet, the status says so, and
/// the next password unlock does it.
#[test]
fn a_root_rotation_that_waits_for_the_password_is_reported() -> TestRes {
    let account = "acct_owed_1";
    let mut client = SyncClient::create(account, DeviceKeys::generate()?, SyncConfig::default())?;
    let second = DeviceKeys::generate()?;
    let entry = crate::recovery_device::enrollment(
        client.roster(),
        client.device_keys(),
        &second,
        (0, crate::ZERO_HASH),
        crate::PairingProof {
            nonce_new: [1; 16],
            nonce_approver: [2; 16],
        },
    );
    client.finish_enrollment(entry.clone(), entry.subject_signature.clone())?;
    let mut vault = Vault::create_in_memory_for_account(
        account,
        "made up words for a test",
        "Personal",
        KdfParams::minimum(),
    )?;
    let mut mirror = Mirror::new(client, None);
    mirror.reconcile(&mut vault).map_err(|_| "reconcile")?;
    let root = vault.export_root_key()?;
    let before = *root.expose();
    vault.lock();
    vault.unlock_with_root_key(root)?;

    mirror.client.revoke(second.id())?;
    mirror.rotations(&mut vault).map_err(|_| "rotations")?;
    assert_eq!(mirror.status()["root_rotation_owed"], true);
    assert_eq!(*vault.export_root_key()?.expose(), before);

    vault.confirm_password("made up words for a test")?;
    mirror.rotations(&mut vault).map_err(|_| "rotations")?;
    assert_eq!(mirror.status()["root_rotation_owed"], false);
    assert_ne!(*vault.export_root_key()?.expose(), before);
    Ok(())
}
