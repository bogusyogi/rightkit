//! Identity and trust from a real signed list.

use rightkit_chat_mailbox::circle::{identity, trust};
use rightkit_chat_mailbox::client::Identity;
use rightkit_chat_mailbox::protocol::Route;
use rightkit_chat_mailbox::seal;
use rightkit_circle_key::Sign;
use rightkit_circle_list::Circle;
use rightkit_vault_sync::DeviceKeys;

#[path = "../../rightkit-circle-list/tests/support/roster.rs"]
mod roster;
use roster::{append, owner, Owner, ACCOUNT};

const HOUR: i64 = 3_600_000;

#[test]
fn what_is_sealed_to_the_list_opens_with_the_computers_own_seeds() {
    let (sign, enc) = ([3; 32], [4; 32]);
    let second = DeviceKeys::from_seeds(&sign, &enc).unwrap();
    let Owner {
        first,
        second: other,
        list: mut entries,
    } = owner();
    append(
        &mut entries,
        rightkit_vault_sync::Action::Enroll,
        &first,
        &second,
    );
    let mut list = Circle::new(ACCOUNT, first.id().clone(), HOUR, None);
    list.update(&entries, 0).unwrap();

    let trusted = trust(&list, 1, Default::default()).unwrap();
    assert_eq!(trusted.computers.len(), 3);
    assert!(trusted
        .computers
        .iter()
        .any(|c| c.address == other.id().to_string()));
    assert_eq!(trusted.owners.len(), 3);
    let Identity::Device { address, keys } = identity(&sign, &enc).unwrap() else {
        panic!("a computer");
    };
    assert_eq!(address, second.id().to_string());
    let listed = trusted
        .computers
        .iter()
        .find(|c| c.address == address)
        .unwrap();
    assert_eq!(listed.sign_key, keys.sign_public());
    let (key, sealed) = seal::seal(
        &Route {
            mailbox: "box",
            id: "i",
            from: "a",
            to: &address,
        },
        &listed.enc_key,
        b"hi",
    )
    .unwrap();
    assert_eq!(
        seal::open(
            &Route {
                mailbox: "box",
                id: "i",
                from: "a",
                to: &address
            },
            keys.enc_seed(),
            &key,
            &sealed
        )
        .unwrap(),
        b"hi"
    );
    assert!(
        trust(&list, HOUR + 1, Default::default()).is_none(),
        "an old list"
    );
}
