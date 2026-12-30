//! Rules of the checker that no other test would miss if they were taken out.

use rightkit_circle_key::{
    new_id, Chain, Checker, CloudGrant, Keys, Refused, Removals, Sign, CLOCK_SKEW_SECS, MAX_REMOVED,
};

const NOW: u64 = 1_800_000_000;

fn keys() -> Keys {
    Keys::generate().unwrap()
}

#[test]
fn a_credential_from_the_future_is_not_valid_yet() {
    let (owner, cloud, session) = (keys(), keys(), keys());
    let ahead = NOW + CLOCK_SKEW_SECS + 10;
    let grant = CloudGrant::issue(&owner, &cloud.sign_public(), new_id().unwrap(), ahead, 3600);
    let chain = Chain::issue(&cloud, &grant, session.public(), ahead, 600).unwrap();
    let checker = Checker::new(vec![owner.sign_public()]);
    assert_eq!(checker.check(&chain, NOW), Err(Refused::NotYetValid));
    assert!(checker.check(&chain, ahead).is_ok());
}

#[test]
fn a_removal_list_with_too_many_ids_is_refused_whole() {
    let owner = keys();
    let mut checker = Checker::new(vec![owner.sign_public()]);
    let removed = (0..=MAX_REMOVED).map(|n| format!("{n:032x}")).collect();
    let list = Removals {
        seq: 1,
        issued_at: NOW,
        removed,
    };
    assert_eq!(
        checker.apply_removals(&list.signed(&owner), NOW),
        Err(Refused::BadDocument)
    );
    assert!(checker.removed().is_empty());
}

/// A removal only takes access away, so it stays good after its signer has left the list.
#[test]
fn a_removal_signed_by_a_device_that_has_left_still_counts() {
    let (left, stays, cloud, session) = (keys(), keys(), keys(), keys());
    let grant_id = new_id().unwrap();
    let grant = CloudGrant::issue(&stays, &cloud.sign_public(), grant_id.clone(), NOW, 3600);
    let chain = Chain::issue(&cloud, &grant, session.public(), NOW, 600).unwrap();
    let list = Removals {
        seq: 1,
        issued_at: NOW,
        removed: vec![grant_id],
    }
    .signed(&left);

    let mut checker = Checker::new(vec![stays.sign_public()]);
    assert_eq!(checker.apply_removals(&list, NOW), Err(Refused::NotOwner));
    checker.set_former(vec![left.sign_public()]);
    assert_eq!(checker.apply_removals(&list, NOW), Ok(true));
    assert_eq!(checker.check(&chain, NOW), Err(Refused::Removed));
    // It grants nothing: a key it signs is no owner's.
    let other = CloudGrant::issue(&left, &cloud.sign_public(), new_id().unwrap(), NOW, 3600);
    let chain = Chain::issue(&cloud, &other, session.public(), NOW, 600).unwrap();
    assert_eq!(checker.check(&chain, NOW), Err(Refused::NotOwner));
}

/// A device that has left may still take cloud keys and sessions away, and never a computer that is on the list.
#[test]
fn a_departed_device_removes_no_computer() {
    let (left, stays) = (keys(), keys());
    let computer = "c".repeat(32);
    let grant = new_id().unwrap();
    let list = Removals {
        seq: 1,
        issued_at: NOW,
        removed: vec![computer.clone(), grant.clone()],
    }
    .signed(&left);
    let mut checker = Checker::new(vec![stays.sign_public()]);
    checker.set_former(vec![left.sign_public()]);
    checker.set_computers(vec![computer.clone()]);
    assert_eq!(checker.apply_removals(&list, NOW), Ok(true));
    assert!(checker.is_removed(&grant));
    assert!(!checker.is_removed(&computer));
    // A device still on the list may remove a computer.
    let list = Removals {
        seq: 1,
        issued_at: NOW,
        removed: vec![computer.clone()],
    }
    .signed(&stays);
    assert_eq!(checker.apply_removals(&list, NOW), Ok(true));
    assert!(checker.is_removed(&computer));
}
