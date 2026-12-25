//! Device leases: issue, renew, removal, and the checks that run before anything is stored.

use std::sync::atomic::Ordering::SeqCst;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::support::*;
use crate::{
    LicenseError, MessageCode, PendingLicenseRelease, PendingReleaseEntry, PendingReleaseId,
    PendingReleaseQueue, RefreshViewOutcome, RejectReason, RevisionState, SecretString, ViewStatus,
};

fn key() -> SecretString {
    SecretString::new(KEY)
}

#[test]
fn a_lease_is_issued_renewed_and_removed() {
    let f = fixture();
    let client = f.client();

    let view = client.lease_activate(key(), Some("Work Mac")).unwrap();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
    let issued = &f.bodies(LEASE)[0];
    assert_eq!(issued["licenseKey"], KEY);
    assert_eq!(issued["deviceIdHash"], DEVICE_HASH);
    assert_eq!(issued["platform"], std::env::consts::OS);
    assert_eq!(issued["deviceLabel"], "Work Mac");
    assert!(issued.get("deviceId").is_none(), "never the raw device id");
    let stored = f.envelope();
    assert_eq!(stored["record"]["deviceId"], DEVICE_HASH);
    assert_eq!(stored["record"]["lease"]["leaseId"], "lease-1");
    assert_eq!(stored["record"]["lease"]["generation"], 1);
    assert!(!f.record().unwrap().contains(KEY));

    // `refresh` of a lease record renews the lease, not the activation route.
    let refreshed = client.refresh().unwrap();
    assert_eq!(refreshed.outcome, RefreshViewOutcome::Refreshed);
    let renewed = &f.bodies(RENEW)[0];
    assert_eq!(renewed["leaseId"], "lease-1");
    assert_eq!(renewed["deviceIdHash"], DEVICE_HASH);
    assert!(f.sent(REFRESH).is_empty());
    assert_eq!(f.envelope()["record"]["lease"]["generation"], 2);

    let gone = client.lease_deactivate().unwrap();
    assert_eq!(gone.revision_state, RevisionState::Tombstone);
    assert_eq!(f.bodies(REMOVE)[0]["leaseId"], "lease-1");
    assert!(f.sent(DEACTIVATE).is_empty());
    assert_eq!(f.envelope()["state"], "tombstone");

    for view in [&view, &refreshed.view, &gone] {
        f.assert_no_secret("a lease view", &serde_json::to_string(view).unwrap());
    }
}

#[test]
fn a_refused_lease_is_a_typed_reason_and_the_record_stands() {
    let f = fixture();
    let client = f.client();
    let wrong = client
        .lease_activate(SecretString::new("WRONG"), None)
        .unwrap_err();
    assert_eq!(wrong.to_string(), MessageCode::KeyNotAccepted.english());
    assert!(f.record().is_none());

    client.lease_activate(key(), None).unwrap();
    let before = f.record();
    let rejected = |reason| LicenseError::Rejected { reason };
    for (status, expected) in [
        (400, rejected(RejectReason::Other)),
        (404, rejected(RejectReason::KeyNotAccepted)),
        (409, rejected(RejectReason::DeviceLimit)),
        (410, rejected(RejectReason::Revoked)),
        (429, rejected(RejectReason::RateLimited)),
        (500, LicenseError::Network),
    ] {
        f.service.fail(LEASE, status);
        assert_eq!(
            client.lease_activate(key(), None).unwrap_err(),
            expected,
            "{status}"
        );
        assert_eq!(f.record(), before, "{status}");
    }
}

#[test]
fn a_lease_that_does_not_verify_is_never_stored() {
    let f = fixture();
    let client = f.client();
    // A wrong signature, and a well-signed lease for another device.
    for knob in [&f.service.bad_signature, &f.service.wrong_hash] {
        knob.store(true, SeqCst);
        assert_eq!(
            client.lease_activate(key(), None).unwrap_err(),
            LicenseError::Verify
        );
        assert!(f.record().is_none());
        knob.store(false, SeqCst);
    }
    client.lease_activate(key(), None).unwrap();
}

#[test]
fn another_key_over_a_held_lease_starts_its_own_generation_count() {
    let f = fixture();
    let client = f.client();
    client.lease_activate(key(), None).unwrap();
    client.refresh().unwrap();
    assert_eq!(f.envelope()["record"]["lease"]["generation"], 2);
    let other = f.service.lease_of("another-licence", "lease-2", 0);
    f.service
        .answer(LEASE, 200, json!({"ok": true, "lease": other}));
    client.lease_activate(key(), None).unwrap();
    assert_eq!(f.envelope()["record"]["lease"]["leaseId"], "lease-2");
}

#[test]
fn an_older_lease_generation_is_refused_and_the_record_stands() {
    let f = fixture();
    let client = f.client();
    client.lease_activate(key(), None).unwrap();
    let before = f.record();
    f.service.renew_generation.store(0, SeqCst);
    assert_eq!(client.lease_renew().unwrap_err(), LicenseError::Verify);
    assert_eq!(f.record(), before);
}

#[test]
fn an_older_generation_is_refused_under_a_new_lease_id_too() {
    // The server gives every renewal a new lease id, so the id cannot tell a replay from a renewal.
    let f = fixture();
    let client = f.client();
    client.lease_activate(key(), None).unwrap();
    client.refresh().unwrap();
    let before = f.record();
    let older = f.service.lease_of(LICENSE_ID, "lease-2", 0);
    f.service
        .answer(RENEW, 200, json!({"ok": true, "lease": older}));
    assert_eq!(client.lease_renew().unwrap_err(), LicenseError::Verify);
    assert_eq!(f.record(), before);
}

#[test]
fn only_a_410_on_renew_revokes() {
    // 404 means "unknown device or stale lease": a restored keychain produces it for a live seat.
    for status in [404, 500] {
        let f = fixture();
        let client = f.client();
        client.lease_activate(key(), None).unwrap();
        let mut before: Value = f.envelope()["record"].clone();
        f.service.fail(RENEW, status);
        let stale = client.lease_renew().unwrap();
        assert_eq!(stale.outcome, RefreshViewOutcome::Stale, "{status}");
        assert_eq!(stale.view.status, ViewStatus::Active, "{status}");
        assert!(stale.view.stale_since.is_some());
        let mut after = f.envelope()["record"].clone();
        before.as_object_mut().unwrap().remove("staleSince");
        after.as_object_mut().unwrap().remove("staleSince");
        assert_eq!(after, before, "{status}: the lease and tokens are kept");
    }

    let f = fixture();
    let client = f.client();
    client.lease_activate(key(), None).unwrap();
    f.service.fail(RENEW, 410);
    let revoked = client.lease_renew().unwrap();
    assert_eq!(revoked.outcome, RefreshViewOutcome::Revoked);
    assert_eq!(revoked.view.status, ViewStatus::Revoked);
    assert!(!f.record().unwrap().contains(ACTIVATION));
}

#[test]
fn a_lease_past_its_expiry_and_grace_is_expired_whatever_the_token_says() {
    let f = fixture();
    f.service.lease_ttl.store(-1000, SeqCst);
    let view = f.client().lease_activate(key(), None).unwrap();
    assert_eq!(view.status, ViewStatus::Expired, "{view:?}");
    assert_eq!(view.message, MessageCode::Expired);
}

#[test]
fn a_record_with_no_lease_has_nothing_to_renew() {
    let f = fixture();
    let client = f.client();
    let renew = || client.lease_renew().unwrap().outcome;
    assert_eq!(renew(), RefreshViewOutcome::NoCredential);
    client.activate(key()).unwrap();
    let before = f.record();
    assert_eq!(renew(), RefreshViewOutcome::NoCredential);
    assert!(f.sent(RENEW).is_empty());
    assert_eq!(f.record(), before);
}

/// An older record that kept only the lease id of its seat.
fn import_binding_only(f: &Fixture, activation: bool) {
    let token = term_token(APP, DEVICE_HASH, now() - 100, now() + 3600);
    let mut raw = json!({
        "status": "active", "signedToken": token, "leaseId": "legacy-incomplete-lease",
    });
    if activation {
        raw["activationToken"] = json!(ACTIVATION);
    }
    f.client()
        .import_legacy_json(SecretString::new(raw.to_string()))
        .unwrap();
    assert!(f.envelope()["record"].get("lease").is_none());
}

/// An app's queue that holds one lease row at most.
#[derive(Default)]
struct OneRow(Mutex<Option<(String, String)>>);

impl PendingReleaseQueue for OneRow {
    fn enqueue(&self, release: &PendingLicenseRelease) -> Result<PendingReleaseId, ()> {
        let PendingLicenseRelease::Lease {
            lease_id,
            device_id_hash,
        } = release
        else {
            return Err(());
        };
        let before = self
            .0
            .lock()
            .unwrap()
            .replace((lease_id.clone(), device_id_hash.clone()));
        assert!(before.is_none(), "one removal queues one row");
        Ok(PendingReleaseId::new("row"))
    }

    fn pending(&self) -> Result<Vec<PendingReleaseEntry>, ()> {
        let row = self.0.lock().unwrap().clone();
        Ok(row
            .into_iter()
            .map(|(lease_id, device_id_hash)| PendingReleaseEntry {
                id: PendingReleaseId::new("row"),
                release: PendingLicenseRelease::Lease {
                    lease_id,
                    device_id_hash,
                },
            })
            .collect())
    }

    fn acknowledge(&self, _: &PendingReleaseId) -> Result<(), ()> {
        self.0.lock().unwrap().take();
        Ok(())
    }
}

/// The lease ids the server was asked to free, in order. Every request names this device.
fn freed(f: &Fixture) -> Vec<String> {
    f.bodies(REMOVE)
        .iter()
        .map(|body| {
            assert_eq!(body["deviceIdHash"], DEVICE_HASH);
            body["leaseId"].as_str().unwrap().to_string()
        })
        .collect()
}

#[test]
fn removing_an_imported_lease_id_frees_its_seat_once() {
    // With an activation token too, the lease still names the seat, as in the queued removal.
    for activation in [false, true] {
        let f = fixture();
        import_binding_only(&f, activation);
        let client = f.client();
        for _ in 0..2 {
            let gone = client.deactivate().unwrap();
            assert_eq!(gone.revision_state, RevisionState::Tombstone);
        }
        assert_eq!(freed(&f), ["legacy-incomplete-lease"], "{activation}");
        assert!(f.sent(DEACTIVATE).is_empty(), "{activation}");
    }
}

#[test]
fn an_imported_lease_id_removed_offline_is_freed_once_by_the_queue() {
    let f = fixture();
    import_binding_only(&f, false);
    let client = f.client();
    let queue = OneRow::default();
    f.service.fail(REMOVE, 503);
    let gone = client.deactivate_with_queue(&queue).unwrap();
    assert_eq!(gone.revision_state, RevisionState::Tombstone);
    assert_eq!(client.drain_pending_releases(&queue).unwrap().kept, 1);

    f.service.restore(REMOVE);
    let refused = freed(&f).len();
    assert_eq!(client.drain_pending_releases(&queue).unwrap().settled, 1);
    // Later drains and a second removal of the same licence ask for nothing more.
    assert_eq!(client.drain_pending_releases(&queue).unwrap().attempted, 0);
    client.deactivate_with_queue(&queue).unwrap();
    client.deactivate().unwrap();
    assert_eq!(freed(&f)[refused..], ["legacy-incomplete-lease"]);
}

#[test]
fn an_imported_lease_id_renews_and_is_saved_only_with_a_credential() {
    let f = fixture();
    import_binding_only(&f, true);
    let outcome = f.client().refresh().unwrap().outcome;
    assert_eq!(outcome, RefreshViewOutcome::Refreshed);
    assert_eq!(f.envelope()["record"]["lease"]["generation"], 2);
    let sent = &f.bodies(RENEW)[0];
    assert_eq!(sent["leaseId"], "legacy-incomplete-lease");
    assert_eq!(sent["deviceIdHash"], DEVICE_HASH);
    assert!(sent.get("activationToken").is_none());
    assert!(f.sent(REFRESH).is_empty());

    let f = fixture();
    import_binding_only(&f, false);
    let before = f.record();
    let client = f.client();
    assert_eq!(client.refresh().unwrap_err(), LicenseError::Verify);
    assert_eq!(client.lease_renew().unwrap_err(), LicenseError::Verify);
    assert_eq!(f.sent(RENEW).len(), 2);
    assert!(f.sent(REFRESH).is_empty());
    assert_eq!(f.record(), before);
}

#[test]
fn an_imported_lease_id_still_needs_a_lease_that_verifies() {
    let f = fixture();
    import_binding_only(&f, true);
    let before = f.record();
    f.service.bad_signature.store(true, SeqCst);
    assert_eq!(f.client().refresh().unwrap_err(), LicenseError::Verify);
    assert_eq!(f.record(), before);
}

#[test]
fn a_revoked_or_invalid_record_renews_nothing() {
    for status in ["revoked", "invalid"] {
        let f = fixture();
        import_binding_only(&f, true);
        let mut stored = f.envelope();
        stored["record"]["status"] = json!(status);
        f.backend.put_text(ACCOUNT, &stored.to_string());
        let before = f.record();
        let client = f.client();
        for result in [client.refresh(), client.lease_renew()] {
            assert_eq!(result.unwrap().outcome, RefreshViewOutcome::NoCredential);
        }
        assert_eq!(f.request_count(), 0, "{status}");
        assert_eq!(f.record(), before, "{status}");
    }
}

#[test]
fn a_full_lease_id_takes_precedence_over_the_imported_one() {
    let f = fixture();
    let client = f.client();
    client.lease_activate(key(), None).unwrap();
    let mut stored = f.envelope();
    stored["record"]["leaseId"] = json!("obsolete-import-binding");
    f.backend.put_text(ACCOUNT, &stored.to_string());
    client.refresh().unwrap();
    assert_eq!(f.bodies(RENEW)[0]["leaseId"], "lease-1");
}
