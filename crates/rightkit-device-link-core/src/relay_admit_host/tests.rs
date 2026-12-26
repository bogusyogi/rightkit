use std::path::PathBuf;
use std::sync::Arc;

use rightkit_fs::digest::hex;
use serde_json::json;

use super::*;
use crate::LinkError;
use crate::identity::DeviceIdentity;
use crate::link::{ReplayRecord, ReplayStore};
use crate::relay_admit::{bootstrap_key, sign_enrol};
use crate::test_support::{identity, link, parsed, record, temp_dir};

const NOW: u64 = 1_000_000;
const BOUNDS: AdmitBounds = AdmitBounds {
    link_ttl_ms: 1_000,
    skew_ms: 0,
    lease_max_ms: 1_000,
    guest_pending_ms: 1_000,
    per_minter: 2,
    total: 3,
};

struct NoReplay;

impl ReplayStore for NoReplay {
    fn lookup(&self, _: &str) -> Result<Option<ReplayRecord>, LinkError> {
        Ok(None)
    }
}

struct Fixture {
    dir: PathBuf,
    link: DeviceLink,
    io: Mutex<()>,
    minter: PairedDevice,
    other: PairedDevice,
    removed: DeviceIdentity,
}

fn fixture() -> Fixture {
    let dir = temp_dir();
    let removed = identity(4);
    let minter = record(&identity(2), json!({ "admit": true }));
    let other = record(&identity(3), json!({ "admit": true }));
    let gone = record(
        &removed,
        json!({ "state": { "state": "revoked", "at_ms": 2, "by": "local" } }),
    );
    let link = link(
        &dir,
        identity(1),
        &[minter.clone(), other.clone(), gone],
        Arc::new(NoReplay),
    );
    Fixture {
        dir,
        link,
        io: Mutex::new(()),
        minter: parsed(&minter),
        other: parsed(&other),
        removed,
    }
}

fn pairing(n: u8) -> String {
    format!("{n:032x}")
}

fn boot(n: u8) -> String {
    hex(&bootstrap_key(&[n; 32], &[n; 16]).unwrap())
}

fn open(n: u8) -> Value {
    json!({
        "op": "bootstrap",
        "pairingId": pairing(n),
        "bootstrapKey": boot(n),
        "expiresAtMs": NOW + 500,
        "leaseExpiresAtMs": NOW + 900,
    })
}

fn guest(f: &Fixture, n: u8, who: &DeviceIdentity, signed_pairing: u8) -> Value {
    let nonce = pairing(9);
    let signature = sign_enrol(
        who,
        &pairing(signed_pairing),
        &nonce,
        &boot(n),
        &f.minter.public_key,
    );
    let mut params = open(n);
    params["op"] = json!("guest");
    params["guestKey"] = json!(who.public_key_hex());
    params["guestUntilMs"] = json!(NOW + 800);
    params["nonce"] = json!(nonce);
    params["signature"] = json!(signature);
    params
}

impl Fixture {
    fn file(&self) -> AdmitFile<'_> {
        AdmitFile {
            root: &self.dir,
            state_file: "admit.json",
            io: &self.io,
        }
    }

    fn apply(&self, who: &PairedDevice, params: &Value, now: u64) -> Result<(), ApplyError> {
        self.file()
            .apply(&self.link, who, params, &BOUNDS, now)
            .map(|_| ())
    }

    fn state(&self) -> Vec<AdmitPairing> {
        admit_state_read(&self.dir, "admit.json").unwrap()
    }
}

#[test]
fn a_damaged_admit_state_is_kept_and_the_open_is_refused() {
    let f = fixture();
    let path = f.dir.join("admit.json");
    std::fs::write(&path, b"{").unwrap();
    assert!(f.apply(&f.minter, &open(1), NOW).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{");
}

#[test]
fn another_member_cannot_close_or_rekey_a_link() {
    let f = fixture();
    f.apply(&f.minter, &open(1), NOW).unwrap();
    let close = json!({ "op": "close", "pairingId": pairing(1) });
    f.apply(&f.other, &close, NOW).unwrap();
    assert_eq!(f.state().len(), 1);
    let mut rekey = open(1);
    rekey["bootstrapKey"] = json!(boot(2));
    assert!(matches!(
        f.apply(&f.minter, &rekey, NOW),
        Err(ApplyError::Refused(AdmitRefusal::OtherBootstrapKey))
    ));
    f.apply(&f.minter, &close, NOW).unwrap();
    assert!(f.state().is_empty());
}

#[test]
fn a_proof_replayed_from_another_link_is_refused() {
    let f = fixture();
    let params = guest(&f, 1, &identity(5), 2);
    assert!(matches!(
        f.apply(&f.minter, &params, NOW),
        Err(ApplyError::Refused(AdmitRefusal::BadProof))
    ));
    f.apply(&f.minter, &guest(&f, 1, &identity(5), 1), NOW)
        .unwrap();
    assert!(matches!(
        f.apply(&f.minter, &guest(&f, 1, &identity(6), 1), NOW),
        Err(ApplyError::Refused(AdmitRefusal::OtherGuestKey))
    ));
}

#[test]
fn malformed_calls_change_nothing() {
    let f = fixture();
    let mut params = open(1);
    params["pairingId"] = json!("../x");
    assert!(matches!(
        f.apply(&f.minter, &params, NOW),
        Err(ApplyError::BadPairingId)
    ));
    let mut params = open(1);
    params["op"] = json!("drop");
    assert!(matches!(
        f.apply(&f.minter, &params, NOW),
        Err(ApplyError::BadOp)
    ));
    assert!(f.state().is_empty());
}

#[test]
fn an_expired_link_is_refused_and_dropped() {
    let f = fixture();
    assert!(matches!(
        f.apply(&f.minter, &open(1), NOW + 900),
        Err(ApplyError::Refused(AdmitRefusal::OutOfRange))
    ));
    f.apply(&f.minter, &open(1), NOW).unwrap();
    let list = f.dir.join("admit");
    f.file().publish(&f.link, &list, NOW + 500);
    assert!(f.state().is_empty());
    assert!(!std::fs::read_to_string(list).unwrap().contains(&boot(1)));
}

#[test]
fn a_guest_is_refused_while_the_registry_cannot_be_read() {
    let f = fixture();
    std::fs::write(f.dir.join("registry.json"), b"not json").unwrap();
    let params = guest(&f, 1, &f.removed, 1);
    assert!(matches!(
        f.apply(&f.minter, &params, NOW),
        Err(ApplyError::Refused(AdmitRefusal::Revoked))
    ));
}

#[test]
fn a_revoked_key_is_not_admitted_as_a_guest() {
    let f = fixture();
    let params = guest(&f, 1, &f.removed, 1);
    assert!(matches!(
        f.apply(&f.minter, &params, NOW),
        Err(ApplyError::Refused(AdmitRefusal::Revoked))
    ));
    assert!(f.state().is_empty());
}

#[test]
fn the_published_list_holds_live_keys_and_no_revoked_one() {
    let f = fixture();
    f.apply(&f.minter, &open(1), NOW).unwrap();
    let list = f.dir.join("admit");
    let published = f.file().publish(&f.link, &list, NOW);
    assert!(matches!(published.list, Ok(Some((_, 1)))));
    let text = std::fs::read_to_string(&list).unwrap();
    assert!(text.contains(&boot(1)));
    assert!(!text.contains(&f.removed.public_key_hex()));
    assert!(matches!(
        f.file().publish(&f.link, &list, NOW).list,
        Ok(None)
    ));

    f.link
        .revoke_local(&f.minter.device.device_id, NOW)
        .unwrap();
    f.file().publish(&f.link, &list, NOW);
    let text = std::fs::read_to_string(&list).unwrap();
    assert!(!text.contains(&boot(1)));
    assert!(!text.contains(&f.minter.public_key));
}

#[test]
fn an_unreadable_registry_keeps_the_registrations_and_the_list() {
    let f = fixture();
    f.apply(&f.minter, &open(1), NOW).unwrap();
    let list = f.dir.join("admit");
    f.file().publish(&f.link, &list, NOW);
    let before = std::fs::read(&list).unwrap();

    std::fs::write(f.dir.join("registry.json"), b"{\"schema").unwrap();
    let published = f.file().publish(&f.link, &list, NOW);
    assert!(published.state_error.is_none());
    assert!(published.list.is_err());
    assert_eq!(f.state().len(), 1);
    assert_eq!(std::fs::read(&list).unwrap(), before);
}
