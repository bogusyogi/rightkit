//! A real roster for tests: real keys, real signatures. Shared with the two Workers' tests.

use rightkit_vault_sync::{Action, DeviceKeys, PairingProof, RosterEntry, SUITE_HYBRID, ZERO_HASH};

pub const ACCOUNT: &str = "acct_kat_1";
#[allow(dead_code)] // the attack tests need no store
pub const APP: &str = "app_test";

pub fn keys() -> DeviceKeys {
    DeviceKeys::generate().unwrap()
}

/// `signer` enrolls (or revokes) `subject` on top of `list`.
pub fn append(
    list: &mut Vec<RosterEntry>,
    action: Action,
    signer: &DeviceKeys,
    subject: &DeviceKeys,
) {
    let last = list.last().unwrap();
    let mut entry = RosterEntry {
        suite: SUITE_HYBRID,
        account: ACCOUNT.to_owned(),
        seq: last.seq + 1,
        prev_hash: last.hash(),
        action,
        device: subject.id().clone(),
        sign_key: subject.sign_public(),
        enc_key: subject.enc_public(),
        signer: signer.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: None,
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    if action == Action::Enroll {
        entry.pairing = Some(PairingProof {
            nonce_new: [1; 16],
            nonce_approver: [2; 16],
        });
        entry.countersign(subject);
    }
    entry.sign(signer);
    list.push(entry);
}

/// The owner's first two devices and the list that holds them.
pub struct Owner {
    pub first: DeviceKeys,
    pub second: DeviceKeys,
    pub list: Vec<RosterEntry>,
}

pub fn owner() -> Owner {
    let (first, second) = (keys(), keys());
    let mut list = vec![RosterEntry::bootstrap(ACCOUNT, &first)];
    append(&mut list, Action::Enroll, &first, &second);
    Owner {
        first,
        second,
        list,
    }
}
