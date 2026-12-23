use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::test_support::{identity, parsed, record};

const HOUR: u64 = 3_600_000;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn guest(seed: u8, approved: Option<u64>, lease: u64, revoked: bool) -> PairedDevice {
    let mut extra = json!({
        "guest": {
            "minted_by": "host",
            "approved_ms": approved,
            "lease_expires_ms": lease,
            "idle_ms": 0,
            "check_code": "1-2-3",
        }
    });
    if revoked {
        extra["state"] = json!({ "state": "revoked", "at_ms": 2, "by": "local" });
    }
    parsed(&record(&identity(seed), extra))
}

#[test]
fn revoked_and_expired_guests_are_cut_once() {
    let now = now();
    let devices = [
        guest(1, Some(now), now + HOUR, true),
        guest(2, Some(now - HOUR), now - 1, false),
        guest(3, None, now + HOUR, false),
        guest(4, Some(now), now + HOUR, false),
    ];
    let mut cut = HashSet::new();
    let due = guests_to_cut(&devices, now, &mut cut);
    let ids: Vec<&str> = due.iter().map(|c| c.device_id.as_str()).collect();
    assert_eq!(
        ids,
        [&devices[0].device.device_id, &devices[1].device.device_id]
    );
    assert!(due.iter().all(|c| !c.idle));
    assert!(guests_to_cut(&devices, now, &mut cut).is_empty());
}

#[test]
fn a_guest_that_only_went_quiet_is_idle() {
    let now = now();
    let quiet = guest(1, Some(now - 3 * HOUR), now + HOUR, false);
    let due = guests_to_cut(&[quiet], now, &mut HashSet::new());
    assert!(due[0].idle);
}

#[test]
fn rows_say_who_is_approved_pending_or_lapsed() {
    let now = now();
    let rows = guest_rows(
        &[
            guest(1, Some(now), now + HOUR, false),
            guest(2, None, now + HOUR, false),
            guest(3, None, now - 1, false),
        ],
        now,
    );
    let status: Vec<&str> = rows.iter().filter_map(|r| r["status"].as_str()).collect();
    assert_eq!(status, ["approved", "pending", "lapsed"]);
}

#[test]
fn only_an_active_device_is_found_and_a_shared_name_is_not_one() {
    let named = |seed: u8, revoked: bool| {
        let peer = identity(seed);
        let mut device = peer.device().clone();
        device.display_name = Some("Box.local".into());
        let mut extra = json!({ "device": device });
        if revoked {
            extra["state"] = json!({ "state": "revoked", "at_ms": 2, "by": "local" });
        }
        parsed(&record(&peer, extra))
    };
    let gone = named(1, true);
    let id = gone.device.device_id.clone();
    assert!(matches!(
        find_named(std::slice::from_ref(&gone), "box"),
        Named::None
    ));
    assert!(matches!(
        find_named(std::slice::from_ref(&gone), &id),
        Named::None
    ));
    assert!(matches!(
        find_named(&[gone, named(2, false)], "BOX"),
        Named::One(_)
    ));
    assert!(matches!(
        find_named(&[named(2, false), named(3, false)], "box"),
        Named::Several
    ));
}
