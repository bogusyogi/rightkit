//! Activation, trial and removal: what is sent, what is stored, and that a refused or failed step
//! leaves the stored record as it was.

use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

use super::support::*;
use crate::{
    EngineEntitlementError, EngineEntitlements, EngineEntitlementsConfig, LicenseError,
    MessageCode, PendingLicenseRelease, RejectReason, RevisionState, SecretString, ViewKind,
    ViewStatus,
};

fn key() -> SecretString {
    SecretString::new(KEY)
}

fn rejected(reason: RejectReason) -> LicenseError {
    LicenseError::Rejected { reason }
}

#[test]
fn an_activation_stores_the_tokens_and_a_removal_frees_the_seat() {
    let f = fixture();
    let client = f.client();

    let active = client.activate(key()).unwrap();
    assert_eq!(active.status, ViewStatus::Active, "{active:?}");
    assert_eq!(active.tier.as_deref(), Some("pro"));
    assert_eq!(active.kind, Some(ViewKind::Term));
    assert_eq!(active.license_id_suffix.as_deref(), Some("7d6c"));
    assert!(active.valid_until.unwrap() > now() * 1000, "Unix ms");
    let sent = f.sent(ACTIVATE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, "POST");
    let body = sent[0].json();
    assert_eq!(body["app"], APP);
    assert_eq!(body["deviceId"], DEVICE);
    assert_eq!(body["licenseKey"], KEY);
    assert_eq!(body["version"], "1.0.0");
    let stored = f.envelope();
    assert_eq!(stored["rkv"], 1);
    assert_eq!(stored["state"], "active");
    assert_eq!(stored["record"]["activationToken"], ACTIVATION);
    assert!(
        !f.record().unwrap().contains(KEY),
        "the key is never stored"
    );
    assert!(f.backend.text(MARKER).is_none());

    let gone = client.deactivate().unwrap();
    assert_eq!(gone.status, ViewStatus::None);
    assert_eq!(gone.revision_state, RevisionState::Tombstone);
    assert_eq!(f.bodies(DEACTIVATE)[0]["activationToken"], ACTIVATION);
    let tombstone = f.envelope();
    assert_eq!(tombstone["state"], "tombstone");
    assert!(tombstone.get("record").is_none());
    // Removing again succeeds and frees nothing twice.
    client.deactivate().unwrap();
    assert_eq!(f.sent(DEACTIVATE).len(), 1);

    for view in [&active, &gone] {
        f.assert_no_secret("a view", &serde_json::to_string(view).unwrap());
        f.assert_no_secret("a view", &format!("{view:?}"));
    }
}

#[test]
fn a_refused_or_failed_activation_leaves_the_record_as_it_was() {
    let f = fixture();
    let client = f.client();
    let signals = client.invalidation();

    let check = |error: LicenseError, expected: LicenseError| {
        assert_eq!(error, expected);
        let shown = format!("{error:?} {error}");
        f.assert_no_secret("an error", &shown);
        assert!(!shown.contains("SERVER TEXT") && !shown.contains("WRONG-KEY"));
    };
    let attempts = |before: &Option<String>| {
        let wrong = client.activate(SecretString::new("WRONG-KEY")).unwrap_err();
        assert_eq!(wrong.to_string(), MessageCode::KeyNotAccepted.english());
        check(wrong, rejected(RejectReason::KeyNotAccepted));
        for (status, expected) in [
            (429, rejected(RejectReason::RateLimited)),
            (500, LicenseError::Network),
        ] {
            f.service.fail(ACTIVATE, status);
            check(client.activate(key()).unwrap_err(), expected);
            f.service.restore(ACTIVATE);
        }
        // Nothing listens on port 1.
        let down = f.client_at("http://127.0.0.1:1", |c| {
            c.with_request_timeout(Duration::from_millis(500))
        });
        check(down.activate(key()).unwrap_err(), LicenseError::Network);
        // A token for another app or another device is not stored.
        for knob in [&f.service.wrong_app, &f.service.wrong_device] {
            knob.store(true, SeqCst);
            check(client.activate(key()).unwrap_err(), LicenseError::Verify);
            knob.store(false, SeqCst);
        }
        assert_eq!(&f.record(), before);
    };

    // With nothing stored.
    attempts(&None);
    assert_eq!(signals.generation(), 0, "a refusal signals nothing");
    // And over a working licence.
    client.activate(key()).unwrap();
    assert_eq!(signals.generation(), 1);
    attempts(&f.record());
    assert_eq!(signals.generation(), 1);
    assert_eq!(client.status().status, ViewStatus::Active);
}

#[test]
fn a_removal_that_does_not_commit_frees_no_seat() {
    // The credential store gives up on a call after 300 ms; the slow write takes 1.4 s.
    let f = fixture_with(Duration::from_millis(300));
    let client = f.client_with(|c| c.with_persist_wait(Duration::from_millis(250)));
    client.activate(key()).unwrap();
    let before = f.record();

    f.backend.fail_primary_set.store(true, SeqCst);
    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Store);
    f.backend.fail_primary_set.store(false, SeqCst);
    assert_eq!(f.record(), before);
    assert!(f.sent(DEACTIVATE).is_empty());

    // An unfinished clear is not a clear either.
    f.backend.primary_set_delay_ms.store(1400, SeqCst);
    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Unresolved);
    assert!(wait_for(Duration::from_secs(10), || {
        let view = client.status();
        !view.busy && !view.unresolved
    }));
    assert!(f.sent(DEACTIVATE).is_empty());
}

#[test]
fn a_release_is_queued_while_the_record_still_stands_and_then_sent() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    let mut queued = false;
    client
        .deactivate_with_pending_release(|release| {
            assert_eq!(f.envelope()["state"], "active");
            assert!(f.sent(DEACTIVATE).is_empty());
            match release {
                PendingLicenseRelease::Activation(token) => assert_eq!(token.expose(), ACTIVATION),
                PendingLicenseRelease::Lease { .. } => panic!("expected an activation release"),
            }
            queued = true;
            Ok(())
        })
        .unwrap();
    assert!(queued);
    assert_eq!(f.envelope()["state"], "tombstone");
    assert_eq!(f.sent(DEACTIVATE).len(), 1);
}

#[test]
fn a_trial_request_issues_no_credential() {
    let f = fixture();
    let client = f.client();
    let accepted = client.request_trial("someone@example.com").unwrap();
    assert!(accepted.accepted);
    assert_eq!(accepted.message, MessageCode::TrialRequested);
    let body = &f.bodies(TRIAL)[0];
    assert_eq!(body["app"], APP);
    assert_eq!(body["email"], "someone@example.com");

    f.service
        .answer(TRIAL, 200, serde_json::json!({"ok": false}));
    let refused = client.request_trial("someone@example.com").unwrap();
    assert!(!refused.accepted);
    assert_eq!(refused.message, MessageCode::TrialRefused);
    f.service.fail(TRIAL, 429);
    assert_eq!(
        client.request_trial("someone@example.com").unwrap_err(),
        rejected(RejectReason::RateLimited)
    );
    assert!(f.record().is_none(), "a trial request stores nothing");
    assert_eq!(client.invalidation().generation(), 0);
}

#[test]
fn a_host_reader_closure_returning_the_record_text_is_understood_by_the_engine() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    let backend = f.backend.clone();
    let pubkey = signing_key().verifying_key().to_bytes();
    let config =
        EngineEntitlementsConfig::new(pubkey, APP, f.dir.path(), || Ok(DEVICE.to_string()))
            .with_credential_reader(move || Ok(backend.text(ACCOUNT)))
            .with_cache_ttl_secs(0);
    let engine = EngineEntitlements::new(config);
    assert!(engine.require_pro().is_ok());
    client.deactivate().unwrap();
    assert_eq!(
        engine.require_pro().unwrap_err(),
        EngineEntitlementError::NoLicense
    );
}

#[test]
fn the_trial_body_carries_the_platform_only_when_the_host_names_one() {
    let f = fixture();
    let client = f.client();
    client
        .request_trial_for("someone@example.com", Some("windows"))
        .unwrap();
    client.request_trial("someone@example.com").unwrap();
    let bodies = f.bodies(TRIAL);
    assert_eq!(bodies[0]["platform"], "windows");
    assert!(bodies[1].get("platform").is_none());
}
