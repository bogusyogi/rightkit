//! Each rule of the list, with a test that attacks it. Real rosters: real keys, real signatures.

use rightkit_circle_list::{Circle, EndpointStatement, Error};
use rightkit_vault_sync::{
    recovery_device_keys, sign_in_device_keys, Action, Config, DeviceKeys, SyncClient,
};

#[path = "support/roster.rs"]
mod support;
use support::{append, keys, owner, Owner, ACCOUNT};

const HOUR: i64 = 3_600_000;
const NOW: i64 = 1_800_000_000_000;

fn circle(owner: &Owner) -> Circle {
    let mut circle = Circle::new(ACCOUNT, owner.first.id().clone(), HOUR, None);
    circle.update(&owner.list, NOW).unwrap();
    circle
}

/// An endpoint key that is not a signing key, and the device's statement for it.
fn statement(device: &DeviceKeys, endpoint: u8, number: u64) -> EndpointStatement {
    EndpointStatement::sign(ACCOUNT, device, &[endpoint; 32], number)
}

#[test]
fn an_active_device_is_admitted_until_the_list_is_too_old() {
    let owner = owner();
    let mut circle = circle(&owner);
    circle.bind(&statement(&owner.second, 9, 1)).unwrap();
    assert_eq!(circle.admit(&[9; 32], NOW + 1), Some(NOW + HOUR));
    assert_eq!(circle.admit(&[8; 32], NOW + 1), None, "an unbound endpoint");
    assert_eq!(circle.admit(&[9; 32], NOW + HOUR + 1), None, "an old list");
}

#[test]
fn a_list_that_skips_or_alters_an_entry_or_another_first_device_is_refused() {
    let (owner, stranger) = (support::owner(), support::owner());
    let mut circle = circle(&owner);
    let mut altered = owner.list.clone();
    altered[1].log_seq = 9;
    assert!(matches!(circle.update(&altered, NOW), Err(Error::Chain(_))));
    assert!(matches!(
        circle.update(&stranger.list, NOW),
        Err(Error::Chain(_))
    ));
}

#[test]
fn a_shorter_or_different_list_is_refused_and_the_newest_one_stays() {
    let mut owner = owner();
    let third = keys();
    append(&mut owner.list, Action::Enroll, &owner.first, &third);
    let mut circle = circle(&owner);
    let pin = circle.update(&owner.list, NOW).unwrap();
    circle.bind(&statement(&third, 9, 1)).unwrap();

    let shorter = &owner.list[..2];
    assert!(matches!(circle.update(shorter, NOW), Err(Error::Shorter)));
    let mut different = owner.list[..2].to_vec();
    append(&mut different, Action::Enroll, &owner.first, &keys());
    assert!(matches!(
        circle.update(&different, NOW),
        Err(Error::Different)
    ));
    assert!(circle.admit(&[9; 32], NOW).is_some());

    // A restart keeps the pin, so the shorter list is still refused.
    let mut restarted = Circle::new(ACCOUNT, owner.first.id().clone(), HOUR, Some(pin));
    assert!(matches!(
        restarted.update(shorter, NOW),
        Err(Error::Shorter)
    ));
    assert!(matches!(
        restarted.update(&different, NOW),
        Err(Error::Different)
    ));
    assert!(
        restarted.admit(&[9; 32], NOW).is_none(),
        "no list, no entry"
    );
}

#[test]
fn a_removed_device_is_no_longer_admitted_and_cannot_bind() {
    let mut owner = owner();
    let mut circle = circle(&owner);
    circle.bind(&statement(&owner.second, 9, 1)).unwrap();
    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    circle.update(&owner.list, NOW).unwrap();
    assert_eq!(circle.admit(&[9; 32], NOW), None);
    assert!(matches!(
        circle.bind(&statement(&owner.second, 7, 2)),
        Err(Error::NotADevice)
    ));
}

#[test]
fn the_recovery_code_and_sign_in_entries_are_never_admitted() {
    let mut member =
        SyncClient::create(ACCOUNT, DeviceKeys::generate().unwrap(), Config::default()).unwrap();
    member.register_collection("c1", &[5; 32]).unwrap();
    let recovery = recovery_device_keys(
        "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ",
        &[9; 32],
        ACCOUNT,
    )
    .unwrap();
    let sign_in = sign_in_device_keys(&[9; 32], ACCOUNT).unwrap();
    member.enroll_recovery(&recovery).unwrap();
    member.enroll_sign_in_device(&sign_in).unwrap();
    let roster = member.roster();
    let mut circle = Circle::new(ACCOUNT, roster.root().clone(), HOUR, None);
    circle.update(roster.entries(), NOW).unwrap();
    for device in [&recovery, &sign_in] {
        assert!(matches!(
            circle.bind(&statement(device, 9, 1)),
            Err(Error::NotADevice)
        ));
        assert_eq!(circle.admit(&[9; 32], NOW), None);
    }
}

#[test]
fn a_statement_needs_that_devices_signature_for_this_account() {
    let owner = owner();
    let mut circle = circle(&owner);
    let mut forged = statement(&owner.first, 9, 1);
    forged.device = owner.second.id().clone();
    assert!(matches!(circle.bind(&forged), Err(Error::Signature)));
    let mut moved = statement(&owner.second, 9, 1);
    moved.endpoint = hex::encode([8; 32]);
    assert!(matches!(circle.bind(&moved), Err(Error::Signature)));
    let other = EndpointStatement::sign("acct_kat_2", &owner.second, &[9; 32], 1);
    assert!(matches!(circle.bind(&other), Err(Error::Signature)));
    assert_eq!(circle.admit(&[9; 32], NOW), None);
}

#[test]
fn a_signing_key_is_never_an_endpoint() {
    let owner = owner();
    let mut circle = circle(&owner);
    for key in [owner.second.sign_public(), owner.first.sign_public()] {
        let statement = EndpointStatement::sign(ACCOUNT, &owner.second, &key, 1);
        assert!(matches!(
            circle.bind(&statement),
            Err(Error::SigningKeyAsEndpoint)
        ));
        assert_eq!(circle.admit(&key, NOW), None);
    }
}

#[test]
fn a_newer_statement_replaces_an_older_one_and_not_the_reverse() {
    let owner = owner();
    let mut circle = circle(&owner);
    circle.bind(&statement(&owner.second, 7, 5)).unwrap();
    circle.bind(&statement(&owner.second, 9, 6)).unwrap();
    assert_eq!(circle.admit(&[7; 32], NOW), None, "the replaced endpoint");
    assert!(circle.admit(&[9; 32], NOW).is_some());
    for old in [
        statement(&owner.second, 7, 5),
        statement(&owner.second, 8, 6),
    ] {
        assert!(matches!(circle.bind(&old), Err(Error::Stale)));
    }
    circle.bind(&statement(&owner.second, 9, 6)).unwrap();
    assert!(circle.admit(&[9; 32], NOW).is_some());
}

#[test]
fn the_devices_are_the_admitted_ones_with_their_keys_while_the_list_is_fresh() {
    let mut owner = owner();
    let third = keys();
    append(&mut owner.list, Action::Enroll, &owner.first, &third);
    append(&mut owner.list, Action::Revoke, &owner.first, &third);
    let circle = circle(&owner);
    let devices = circle.devices(NOW + 1).unwrap();
    let ids: Vec<_> = devices.iter().map(|d| d.id.clone()).collect();
    let mut expected = vec![owner.first.id().clone(), owner.second.id().clone()];
    expected.sort();
    assert_eq!(ids, expected);
    let second = devices.iter().find(|d| d.id == *owner.second.id()).unwrap();
    assert_eq!(second.sign_key, owner.second.sign_public());
    assert_eq!(second.enc_key, owner.second.enc_public());
    assert_eq!(circle.devices(NOW + HOUR + 1), None, "an old list");
    let unread = Circle::new(ACCOUNT, owner.first.id().clone(), HOUR, None);
    assert_eq!(unread.devices(NOW), None);
}

#[test]
fn the_recovery_code_and_sign_in_entries_are_not_among_the_devices() {
    let mut member =
        SyncClient::create(ACCOUNT, DeviceKeys::generate().unwrap(), Config::default()).unwrap();
    member.register_collection("c1", &[5; 32]).unwrap();
    let recovery = recovery_device_keys(
        "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ",
        &[9; 32],
        ACCOUNT,
    )
    .unwrap();
    let sign_in = sign_in_device_keys(&[9; 32], ACCOUNT).unwrap();
    member.enroll_recovery(&recovery).unwrap();
    member.enroll_sign_in_device(&sign_in).unwrap();
    let roster = member.roster();
    let mut circle = Circle::new(ACCOUNT, roster.root().clone(), HOUR, None);
    circle.update(roster.entries(), NOW).unwrap();
    let devices = circle.devices(NOW).unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, *roster.root());
}

#[test]
fn a_removed_device_is_still_named_among_those_that_were_ever_on_the_list() {
    let mut owner = owner();
    let second = owner.second.sign_public();
    append(&mut owner.list, Action::Revoke, &owner.first, &owner.second);
    let mut list = circle(&owner);
    list.update(&owner.list, 0).unwrap();
    assert!(list.ever_sign_keys().contains(&second));
    assert!(list
        .devices(0)
        .unwrap()
        .iter()
        .all(|d| d.sign_key != second));
}

/// A device that has been removed is no longer whose an endpoint is: what an active device grants is not filed under
/// a stolen one that named its endpoint.
#[test]
fn a_removed_device_is_no_endpoints_device() {
    // Either of the two may be first in the list's order, so both are tried.
    for stolen_is_second in [true, false] {
        let mut owner = owner();
        let third = keys();
        append(&mut owner.list, Action::Enroll, &owner.first, &third);
        let (stolen, admin) = if stolen_is_second {
            (&owner.second, &third)
        } else {
            (&third, &owner.second)
        };
        let mut circle = circle(&owner);
        circle.bind(&statement(stolen, 9, 1)).unwrap();
        circle.bind(&statement(admin, 9, 1)).unwrap();
        append(&mut owner.list, Action::Revoke, &owner.first, stolen);
        circle.update(&owner.list, NOW).unwrap();
        let holder = circle.device_of(&hex::encode([9; 32]));
        assert_eq!(holder.as_ref(), Some(admin.id()), "{stolen_is_second}");
    }
}
