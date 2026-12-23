//! The Pro bridge: the bodies the apps send, a returned lease going through every check, and no
//! bridge token anywhere but in the value handed to the caller.

use std::sync::atomic::Ordering::SeqCst;

use serde_json::json;

use super::support::*;
use crate::{
    BridgePlatform, ClockRefusal, ClockStore, FileClockStore, LicenseError, RejectReason,
    SecretString, ViewStatus,
};

fn key() -> SecretString {
    SecretString::new(KEY)
}

fn bridge() -> SecretString {
    SecretString::new(BRIDGE_TOKEN)
}

#[test]
fn a_bridge_token_is_minted_from_the_activation_and_nothing_is_written() {
    let f = fixture();
    let client = f.client();
    assert!(client.bridge_publish().unwrap().is_none());
    assert!(f.sent(BRIDGE_FROM).is_empty());

    client.activate(key()).unwrap();
    let before = f.record();
    let token = client.bridge_publish().unwrap().expect("a bridge");
    assert_eq!(token.expose(), BRIDGE_TOKEN);
    assert_eq!(
        f.bodies(BRIDGE_FROM),
        vec![json!({
            "app": APP,
            "activationToken": ACTIVATION,
            "deviceId": DEVICE,
            "version": "1.0.0"
        })]
    );
    assert_eq!(f.record(), before);
    assert!(!format!("{token:?}").contains("SENTINEL"));
}

#[test]
fn nothing_is_published_from_a_licence_that_grants_nothing() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    f.service
        .answer(REFRESH, 200, json!({"ok": false, "status": "revoked"}));
    client.refresh().unwrap();
    assert!(client.bridge_publish().unwrap().is_none());
    client.deactivate().unwrap();
    assert!(client.bridge_publish().unwrap().is_none());
    assert!(f.sent(BRIDGE_FROM).is_empty());
}

#[test]
fn an_exchange_stores_a_verified_lease_and_never_replaces_a_working_one() {
    let f = fixture();
    let client = f.client();
    let view = client
        .bridge_exchange(bridge(), BridgePlatform::MacOs)
        .unwrap();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
    assert_eq!(
        f.bodies(EXCHANGE),
        vec![json!({
            "app": APP,
            "bridgeToken": BRIDGE_TOKEN,
            "deviceId": DEVICE,
            "version": "1.0.0",
            "platform": "macos",
            "deviceClass": "mac"
        })]
    );
    let stored = f.envelope();
    assert_eq!(stored["record"]["deviceId"], DEVICE_HASH);
    assert_eq!(stored["record"]["lease"]["leaseId"], "lease-1");
    let before = f.record();
    assert!(!before.as_ref().unwrap().contains(BRIDGE_TOKEN));
    f.assert_no_secret("the view", &serde_json::to_string(&view).unwrap());

    let again = client
        .bridge_exchange(bridge(), BridgePlatform::MacOs)
        .unwrap();
    assert_eq!(again.status, ViewStatus::Active);
    assert_eq!(f.sent(EXCHANGE).len(), 1);
    assert_eq!(f.record(), before);
}

#[test]
fn a_refused_or_unverified_exchange_stores_nothing() {
    let f = fixture();
    let client = f.client();
    let rejected = |reason| LicenseError::Rejected { reason };
    let exchange = |token: &str| {
        let result = client.bridge_exchange(SecretString::new(token), BridgePlatform::MacOs);
        assert!(f.record().is_none());
        result.unwrap_err()
    };

    f.service
        .answer(EXCHANGE, 200, json!({"ok": false, "status": "revoked"}));
    assert_eq!(exchange(BRIDGE_TOKEN), rejected(RejectReason::Revoked));
    f.service.fail(EXCHANGE, 500);
    assert_eq!(exchange(BRIDGE_TOKEN), LicenseError::Network);
    f.service.restore(EXCHANGE);
    assert_eq!(
        exchange("OTHER-BRIDGE"),
        rejected(RejectReason::KeyNotAccepted)
    );
    for knob in [
        &f.service.wrong_hash,
        &f.service.bad_signature,
        &f.service.wrong_app,
    ] {
        knob.store(true, SeqCst);
        assert_eq!(exchange(BRIDGE_TOKEN), LicenseError::Verify);
        knob.store(false, SeqCst);
    }
    // A token the service could not have issued is refused unsent.
    let calls = f.sent(EXCHANGE).len();
    for bad in [String::new(), "   ".to_string(), "x".repeat(16 * 1024 + 1)] {
        assert_eq!(exchange(&bad), rejected(RejectReason::KeyNotAccepted));
    }
    assert_eq!(f.sent(EXCHANGE).len(), calls);

    let view = client
        .bridge_exchange(bridge(), BridgePlatform::MacOs)
        .unwrap();
    assert_eq!(view.status, ViewStatus::Active);
}

#[test]
fn an_exchange_with_a_replayed_server_time_does_not_overwrite_the_tombstone() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    let ledger = FileClockStore::new(f.clock_path());
    let mut state = ledger.load().unwrap().unwrap();
    state.last_server_iat = f.service.next_iat.load(SeqCst) + 1_000;
    ledger.save(&state).unwrap();
    client.deactivate().unwrap();
    let before = f.record();

    let error = client
        .bridge_exchange(bridge(), BridgePlatform::MacOs)
        .unwrap_err();
    assert!(
        matches!(error, LicenseError::Clock(ClockRefusal::Rollback { .. })),
        "{error:?}"
    );
    assert_eq!(f.record(), before);
}
