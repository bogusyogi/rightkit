use super::*;
use crate::Config;

const CODE: &str = "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ";
const ACCOUNT: &str = "acct_kat_1";

/// Computed outside this crate from the construction in the module text.
#[test]
fn the_keys_match_an_independent_computation() -> Result<()> {
    let keys = recovery_device_keys(CODE, &[9; 32], ACCOUNT)?;
    assert_eq!(keys.id().as_str(), "9b909517a2f8998ad44eaa9b65d69258");
    for (code, root, account) in [
        (
            "RPR1-1123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ",
            [9; 32],
            ACCOUNT,
        ),
        (CODE, [8; 32], ACCOUNT),
        (CODE, [9; 32], "acct_kat_2"),
    ] {
        assert_ne!(recovery_device_keys(code, &root, account)?.id(), keys.id());
    }
    Ok(())
}

fn account() -> Result<(SyncClient, DeviceKeys)> {
    let config = Config::default();
    let mut client = SyncClient::create(ACCOUNT, DeviceKeys::generate()?, config)?;
    client.register_collection("c1", &[5; 32])?;
    let recovery = recovery_device_keys(CODE, &[9; 32], ACCOUNT)?;
    client.enroll_recovery(&recovery)?;
    Ok((client, recovery))
}

#[test]
fn a_code_enrolls_one_device_and_hands_it_the_keys() -> Result<()> {
    let (client, recovery) = account()?;
    assert_eq!(client.roster().recovery_devices(), [recovery.id().clone()]);
    let new = DeviceKeys::generate()?;
    let mut roster = client.roster().clone();
    let entry = enroll_with_recovery(&roster, &recovery, &new)?;
    roster.apply(&entry)?;
    assert!(roster.is_active(new.id()));
    assert!(!roster.is_recovery(new.id()));

    let wrap = KeyWrap::issue(
        client.device_keys(),
        &roster,
        "c1",
        1,
        &[5; 32],
        recovery.id(),
    )?;
    assert_eq!(*wrap.open(&recovery, &roster)?, [5; 32]);
    assert!(wrap.open(&new, &roster).is_err());
    Ok(())
}

/// The device that made the code is lost and another device revokes it. The code must still reach every key.
#[test]
fn a_code_outlives_the_device_that_made_it() -> Result<()> {
    let (mut first, recovery) = account()?;
    let second = DeviceKeys::generate()?;
    let mut roster = first.roster().clone();
    let pairing = PairingProof {
        nonce_new: [1; 16],
        nonce_approver: [2; 16],
    };
    let entry = enrollment(
        &roster,
        first.device_keys(),
        &second,
        (0, ZERO_HASH),
        pairing,
    );
    first.finish_enrollment(entry.clone(), entry.subject_signature.clone())?;
    roster.apply(&entry)?;
    let old = KeyWrap::issue(
        first.device_keys(),
        &roster,
        "c1",
        1,
        &[5; 32],
        recovery.id(),
    )?;

    let joined = |keys: DeviceKeys, roster: &Roster| -> Result<SyncClient> {
        let mut client = SyncClient::join(ACCOUNT, keys, roster.root().clone(), Config::default())?;
        client.replay_for_test(roster)?;
        Ok(client)
    };
    let lost = first.id().clone();
    let mut second = joined(second, &roster)?;
    second.load_collection_key("c1", 1, &[5; 32])?;
    let revoked = second.revoke(&lost)?;
    roster.apply(&revoked)?;
    let again: Vec<KeyWrap> = second.pending_wraps_for_test().to_vec();
    assert!(again.iter().all(|w| w.recipient == *recovery.id()));

    let new = DeviceKeys::generate()?;
    roster.apply(&enroll_with_recovery(&roster, &recovery, &new)?)?;
    let mut rescued = joined(new, &roster)?;
    // The old wrap alone is a key that is missing, and is said to be.
    let missing = rescued.adopt_recovery_wraps(&recovery, std::slice::from_ref(&old))?;
    assert_eq!(missing, BTreeSet::from([("c1".to_string(), 1)]));
    let all: Vec<KeyWrap> = std::iter::once(old).chain(again).collect();
    assert!(rescued.adopt_recovery_wraps(&recovery, &all)?.is_empty());
    assert_eq!(rescued.key_book().key("c1", 1), Some(&[5; 32]));
    // The revoked device knew that key: the rescued one sees it is due for replacement.
    assert_eq!(rescued.rotation_demands().len(), 1);
    Ok(())
}

#[test]
fn another_code_or_a_replaced_one_enrolls_nothing() -> Result<()> {
    let (mut client, recovery) = account()?;
    let new = DeviceKeys::generate()?;
    let other = recovery_device_keys(CODE, &[8; 32], ACCOUNT)?;
    assert!(enroll_with_recovery(client.roster(), &other, &new).is_err());
    // An ordinary device is not a recovery device.
    assert!(enroll_with_recovery(client.roster(), client.device_keys(), &new).is_err());

    let next = recovery_device_keys(&crate::generate_recovery_code()?, &[9; 32], ACCOUNT)?;
    client.enroll_recovery(&next)?;
    assert_eq!(client.roster().recovery_devices(), [next.id().clone()]);
    assert!(enroll_with_recovery(client.roster(), &recovery, &new).is_err());
    assert_eq!(client.rotation_demands().len(), 1);
    assert!(client
        .roster()
        .device(recovery.id())
        .is_some_and(|d| d.revoked.is_some()));
    Ok(())
}
