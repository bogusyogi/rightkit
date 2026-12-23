//! Device-link codes: asked for with this device's lease, redeemed into a verified lease.

use std::sync::atomic::Ordering::SeqCst;

use serde_json::{json, Value};

use super::support::*;
use crate::{LicenseError, LinkRequestOutcome, RejectReason, SecretString, ViewStatus};

fn key() -> SecretString {
    SecretString::new(KEY)
}

fn rejected(reason: RejectReason) -> LicenseError {
    LicenseError::Rejected { reason }
}

#[test]
fn a_link_code_is_requested_with_the_lease_and_never_without_one() {
    let f = fixture();
    let client = f.client();
    let account = f.account_client();
    let request = || account.request_link();

    assert_eq!(request().unwrap(), LinkRequestOutcome::NotLeased);
    client.activate(key()).unwrap();
    assert_eq!(request().unwrap(), LinkRequestOutcome::NotLeased);
    assert!(f.sent(LINK_REQUEST).is_empty());

    client.deactivate().unwrap();
    client.lease_activate(key(), None).unwrap();
    let before = f.record();
    let outcome = request().unwrap();
    let LinkRequestOutcome::Issued(issued) = &outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(issued.code, LINK_CODE);
    assert!((issued.expires_at - (now() + 600) * 1000).abs() < 10_000);
    assert_eq!(
        f.bodies(LINK_REQUEST),
        vec![json!({
            "activationToken": ACTIVATION,
            "leaseId": "lease-1",
            "deviceIdHash": DEVICE_HASH
        })]
    );
    let text = serde_json::to_string(&outcome).unwrap();
    f.assert_no_secret("the link view", &text);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["outcome"],
        "issued"
    );

    f.service.fail(LINK_REQUEST, 404);
    assert_eq!(request().unwrap(), LinkRequestOutcome::NotActiveLeaseHolder);
    f.service.fail(LINK_REQUEST, 429);
    assert_eq!(request().unwrap_err(), rejected(RejectReason::RateLimited));
    f.service.fail(LINK_REQUEST, 500);
    assert_eq!(request().unwrap_err(), LicenseError::Network);
    assert_eq!(f.record(), before);
}

#[test]
fn a_link_code_is_redeemed_into_a_verified_lease() {
    let f = fixture();
    let view = f
        .account_client()
        .redeem_link("  LINK-1234 ", Some(" Work Mac "))
        .unwrap();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
    assert_eq!(
        f.bodies(LINK_REDEEM),
        vec![json!({
            "code": LINK_CODE,
            "deviceIdHash": DEVICE_HASH,
            "deviceLabel": "Work Mac"
        })]
    );
    let stored = f.envelope();
    assert_eq!(stored["record"]["deviceId"], DEVICE_HASH);
    assert_eq!(stored["record"]["lease"]["leaseId"], "lease-1");
    assert!(!f.record().unwrap().contains(LINK_CODE));
    f.assert_no_secret("the view", &serde_json::to_string(&view).unwrap());
}

#[test]
fn a_refused_redemption_is_typed_and_stores_nothing() {
    let f = fixture();
    let account = f.account_client();
    let redeem = |code: &str, label: Option<&str>| {
        let result = account.redeem_link(code, label);
        assert!(f.record().is_none());
        result.unwrap_err()
    };

    // Unknown, expired or used.
    assert_eq!(
        redeem("OTHER-CODE", None),
        rejected(RejectReason::KeyNotAccepted)
    );
    f.service.fail(LINK_REDEEM, 409);
    assert_eq!(redeem(LINK_CODE, None), rejected(RejectReason::DeviceLimit));
    f.service.restore(LINK_REDEEM);

    let calls = f.sent(LINK_REDEEM).len();
    let long = "x".repeat(200);
    for bad in ["", "   ", "AB CD", "AB\nCD", long.as_str()] {
        assert_eq!(redeem(bad, None), rejected(RejectReason::KeyNotAccepted));
    }
    assert_eq!(
        redeem(LINK_CODE, Some("bad\u{7}label")),
        rejected(RejectReason::Other)
    );
    assert_eq!(f.sent(LINK_REDEEM).len(), calls);

    for knob in [&f.service.wrong_hash, &f.service.bad_signature] {
        knob.store(true, SeqCst);
        assert_eq!(redeem(LINK_CODE, None), LicenseError::Verify);
        knob.store(false, SeqCst);
    }
}
