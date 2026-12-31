use super::*;
use crate::identity::DeviceKeys;
use crate::{Config, PairingProof};
use rightkit_password_vault::KdfParams;

const ACCOUNT: &str = "acct_header_1";
const PASSWORD: &str = "correct horse battery staple";
const NEW: &str = "violet anchor pudding 41";

fn vault_err<T>(_: T) -> Error {
    Error::BadKey
}

/// Two member devices of one account, each with its copy of the vault.
fn pair() -> Result<(SyncClient, Vault, SyncClient, Vault)> {
    let mut a = SyncClient::create(ACCOUNT, DeviceKeys::generate()?, Config::default())?;
    let second = DeviceKeys::generate()?;
    let mut roster = a.roster().clone();
    let entry = crate::recovery_device::enrollment(
        &roster,
        a.device_keys(),
        &second,
        (0, crate::ZERO_HASH),
        PairingProof {
            nonce_new: [1; 16],
            nonce_approver: [2; 16],
        },
    );
    a.finish_enrollment(entry.clone(), entry.subject_signature.clone())?;
    roster.apply(&entry)?;
    let mut b = SyncClient::join(ACCOUNT, second, roster.root().clone(), Config::default())?;
    b.replay_for_test(&roster)?;
    let first = Vault::create_in_memory_for_account(
        ACCOUNT,
        PASSWORD,
        "Personal",
        KdfParams::minimum(),
    )
    .map_err(vault_err)?;
    let mut copy =
        Vault::open_from_bytes(&first.to_bytes().map_err(vault_err)?).map_err(vault_err)?;
    copy.unlock(PASSWORD).map_err(vault_err)?;
    Ok((a, first, b, copy))
}

fn opens(vault: &Vault, password: &str) -> bool {
    vault
        .to_bytes()
        .and_then(|bytes| Vault::open_from_bytes(&bytes))
        .is_ok_and(|mut v| v.unlock(password).is_ok())
}

#[test]
fn a_password_change_reaches_the_other_device_and_is_never_rolled_back() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    let one = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut first, &one)?;
    let same = b.sync_header(&mut copy, Some(&one))?;
    assert!(same.current && !same.adopted && same.publish.is_none());

    first.change_password(PASSWORD, NEW).map_err(vault_err)?;
    let two = a
        .sync_header(&mut first, Some(&one))?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut first, &two)?;
    assert_eq!(two.version, 2);
    assert!(b.sync_header(&mut copy, Some(&two))?.adopted);
    assert!(opens(&copy, NEW) && !opens(&copy, PASSWORD));

    // The server offers the old record again: nothing changes, and the current header is published over it.
    copy.unlock(NEW).map_err(vault_err)?;
    let replay = b.sync_header(&mut copy, Some(&one))?;
    assert!(!replay.adopted && opens(&copy, NEW));
    assert!(replay.publish.is_some_and(|r| r.version == 2));
    Ok(())
}

#[test]
fn a_device_the_server_kept_in_the_dark_cannot_be_used_to_roll_others_back() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    let one = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut first, &one)?;
    assert!(b.sync_header(&mut copy, Some(&one))?.current);
    copy.change_password(PASSWORD, NEW).map_err(vault_err)?;
    let two = b
        .sync_header(&mut copy, Some(&one))?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut copy, &two)?;

    // The server tells the first device, again and again, that there is no record at all.
    for _ in 0..3 {
        if let Some(old) = a.sync_header(&mut first, None)?.publish {
            published(&mut first, &old)?;
            assert!(!b.sync_header(&mut copy, Some(&old))?.adopted);
        }
    }
    assert!(opens(&copy, NEW) && !opens(&copy, PASSWORD));
    Ok(())
}

#[test]
fn a_taken_change_survives_a_newer_root_published_on_the_old_password() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    let one = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut first, &one)?;
    assert!(b.sync_header(&mut copy, Some(&one))?.current);

    // The first device records a change and the Worker takes it.
    let change = first
        .prepare_password_change(PASSWORD, NEW)
        .map_err(vault_err)?;
    let salt = change.kdf().1.to_string();
    first
        .record_password_change(&change, 0)
        .map_err(vault_err)?;
    // The other, still on the old password, rotates the root and publishes it.
    copy.rotate_root().map_err(vault_err)?;
    let two = b
        .sync_header(&mut copy, Some(&one))?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut copy, &two)?;
    assert!(!a.sync_header(&mut first, Some(&two))?.adopted);

    first.settle_password_change(&salt, 0).map_err(vault_err)?;
    let found = a.sync_header(&mut first, Some(&two))?;
    let three = found.publish.ok_or(Error::BadKey)?;
    assert!(found.adopted && three.version == 3);
    published(&mut first, &three)?;
    assert!(opens(&first, NEW) && !opens(&first, PASSWORD));
    assert!(b.sync_header(&mut copy, Some(&three))?.adopted);
    assert!(opens(&copy, NEW) && !opens(&copy, PASSWORD));
    let root = |v: &Vault| v.export_root_key().map_err(vault_err);
    assert_eq!(root(&first)?.expose(), root(&copy)?.expose());
    Ok(())
}

#[test]
fn a_member_signature_does_not_carry_another_accounts_header() -> Result<()> {
    let (mut a, mut first, b, _copy) = pair()?;
    let mut record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    assert!(b.check_record(&record).is_ok());
    record.header["vaultId"] = Value::from("acct_header_2");
    let header = Header::from_value(&record.header).ok_or(Error::BadKey)?;
    record.signature = a.device_keys().sign(&signing_bytes(&record, &header));
    assert!(b.check_record(&record).is_err());
    Ok(())
}

#[cfg(feature = "driver")]
#[test]
fn a_device_that_never_recorded_a_header_takes_only_one_that_names_its_own() -> Result<()> {
    let (mut a, mut first, b, mut copy) = pair()?;
    // The other is on a password of its own, which the record says nothing about.
    copy.change_password(PASSWORD, "marble kettle orchid 58")
        .map_err(vault_err)?;
    first.change_password(PASSWORD, NEW).map_err(vault_err)?;
    let record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    let header = b.check_record(&record)?;
    let before = copy.to_bytes().map_err(vault_err)?;
    assert!(!b.take_checked_header(&mut copy, &record, &header)?);
    assert_eq!(copy.to_bytes().map_err(vault_err)?, before);
    Ok(())
}

#[test]
fn a_stale_device_does_not_publish_over_a_newer_header() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    first.change_password(PASSWORD, NEW).map_err(vault_err)?;
    let record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    let found = b.sync_header(&mut copy, Some(&record))?;
    assert!(found.adopted && found.publish.is_none());
    Ok(())
}

#[test]
fn an_altered_record_or_a_revoked_signer_is_refused() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    first.change_password(PASSWORD, NEW).map_err(vault_err)?;
    let record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    let mut altered = record.clone();
    altered.version = 9;
    assert!(b.sync_header(&mut copy, Some(&altered)).is_err());
    let signer = a.id().clone();
    b.revoke(&signer)?;
    assert!(b.sync_header(&mut copy, Some(&record)).is_err());
    assert!(opens(&copy, PASSWORD));
    Ok(())
}
