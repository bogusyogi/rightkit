use super::*;
use crate::identity::DeviceKeys;
use crate::memory_vault::MemoryVault;
use crate::{Config, PairingProof};

const ACCOUNT: &str = "acct_header_1";
const PASSWORD: &str = "correct horse battery staple";
const NEW: &str = "violet anchor pudding 41";

/// Two member devices of one account, each with its copy of the vault.
fn pair() -> Result<(SyncClient, MemoryVault, SyncClient, MemoryVault)> {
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
    let first = MemoryVault::new(ACCOUNT, PASSWORD, [6; 32])?;
    let copy = first.clone();
    Ok((a, first, b, copy))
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

    first.change_password(NEW)?;
    let two = a
        .sync_header(&mut first, Some(&one))?
        .publish
        .ok_or(Error::BadKey)?;
    published(&mut first, &two)?;
    assert_eq!(two.version, 2);
    assert!(b.sync_header(&mut copy, Some(&two))?.adopted);
    assert!(copy.opens(NEW) && !copy.opens(PASSWORD));

    // The server offers the old record again: nothing changes, and the current header is published over it.
    let replay = b.sync_header(&mut copy, Some(&one))?;
    assert!(!replay.adopted && copy.opens(NEW));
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
    copy.change_password(NEW)?;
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
    assert!(copy.opens(NEW) && !copy.opens(PASSWORD));
    Ok(())
}

#[test]
fn nothing_is_taken_or_published_while_a_password_change_is_unanswered() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    first.change_password(NEW)?;
    let record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    copy.pending = true;
    let before = copy.bytes();
    let found = b.sync_header(&mut copy, Some(&record))?;
    assert!(!found.adopted && !found.current && found.publish.is_none());
    assert_eq!(copy.bytes(), before);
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

#[test]
fn a_device_that_never_recorded_a_header_takes_only_one_that_names_its_own() -> Result<()> {
    let (mut a, mut first, b, mut copy) = pair()?;
    // The other is on a password of its own, which the record says nothing about.
    copy.change_password("marble kettle orchid 58")?;
    first.change_password(NEW)?;
    let record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    let checked = b.check_record(&record)?;
    let before = copy.bytes();
    assert!(!b.take_checked_header(&mut copy, &checked)?);
    assert_eq!(copy.bytes(), before);
    Ok(())
}

#[test]
fn a_checked_header_is_taken_whole_or_not_at_all() -> Result<()> {
    let (mut a, mut first, b, mut copy) = pair()?;
    first.change_password(NEW)?;
    let record = a
        .sync_header(&mut first, None)?
        .publish
        .ok_or(Error::BadKey)?;
    let checked = b.check_record(&record)?;
    let before = copy.bytes();
    copy.fail_writes_of = Some(SEEN);
    assert!(b.take_checked_header(&mut copy, &checked).is_err());
    assert_eq!(copy.bytes(), before);
    copy.fail_writes_of = None;
    assert!(b.take_checked_header(&mut copy, &checked)?);
    assert!(copy.opens(NEW) && !copy.opens(PASSWORD));
    Ok(())
}

#[test]
fn a_stale_device_does_not_publish_over_a_newer_header() -> Result<()> {
    let (mut a, mut first, mut b, mut copy) = pair()?;
    first.change_password(NEW)?;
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
    first.change_password(NEW)?;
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
    assert!(copy.opens(PASSWORD));
    Ok(())
}

/// The bytes devices already sign, seal under and remember, against vectors computed outside this crate.
#[test]
fn the_signed_header_bytes_are_the_fixed_ones() {
    let v: Value = serde_json::from_str(include_str!("boundary_vectors.json")).unwrap();
    let record: SignedHeader = serde_json::from_value(v["record"].clone()).unwrap();
    let header = Header::from_value(&record.header).unwrap();
    assert!(header.check(ACCOUNT_OF_VECTORS));
    let signed = signing_bytes(&record, &header);
    assert_eq!(v["signing_bytes_len"], signed.len());
    assert_eq!(v["signing_bytes_sha256"], hex_encode(&sha256(&signed)));
    let recipient = &record.roots[0].recipient;
    assert_eq!(
        v["root_aad_hex"],
        hex_encode(&root_aad(&record.account, record.version, recipient))
    );
    assert_eq!(v["header_digest_hex"], hex_encode(&digest(&header)));
}

const ACCOUNT_OF_VECTORS: &str = "acct_vectors_1";
