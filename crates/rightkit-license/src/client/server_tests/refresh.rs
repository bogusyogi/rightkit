//! Refresh of an activation record: new token, stale, revoked, clock repair and refusal.

use std::sync::atomic::Ordering::SeqCst;

use serde_json::{json, Value};

use super::support::*;
use crate::{
    ClockState, ClockStore, FileClockStore, LicenseError, Lifecycle, RefreshViewOutcome,
    SecretString, ViewStatus,
};

fn key() -> SecretString {
    SecretString::new(KEY)
}

/// The stored record without the offline episode's mark.
fn without_stale(f: &Fixture) -> Value {
    let mut record = f.envelope()["record"].clone();
    record.as_object_mut().unwrap().remove("staleSince");
    record
}

#[test]
fn a_refresh_replaces_keeps_goes_stale_and_is_revoked() {
    let f = fixture();
    let client = f.client();
    let signals = client.invalidation();
    client.activate(key()).unwrap();
    let first = f.envelope();

    let refreshed = client.refresh().unwrap();
    assert_eq!(refreshed.outcome, RefreshViewOutcome::Refreshed);
    assert_eq!(refreshed.view.status, ViewStatus::Active);
    assert_eq!(signals.generation(), 2);
    let body = &f.bodies(REFRESH)[0];
    assert_eq!(body["activationToken"], ACTIVATION);
    assert_eq!(body["deviceId"], DEVICE);
    let second = f.envelope();
    assert_ne!(second["revision"], first["revision"]);
    assert_ne!(
        second["record"]["signedToken"],
        first["record"]["signedToken"]
    );
    let shown = serde_json::to_string(&refreshed).unwrap();
    f.assert_no_secret("a refresh view", &shown);
    assert_eq!(
        serde_json::from_str::<Value>(&shown).unwrap()["outcome"],
        "refreshed"
    );

    // Active with no token: the held one is kept.
    f.service
        .answer(REFRESH, 200, json!({"ok": true, "status": "active"}));
    let kept = client.refresh().unwrap();
    assert_eq!(kept.outcome, RefreshViewOutcome::Refreshed);
    assert_eq!(kept.view.status, ViewStatus::Active);
    assert_eq!(
        f.envelope()["record"]["signedToken"],
        second["record"]["signedToken"]
    );

    // No usable answer: stale, nothing but the episode's start is noted, and only once.
    let before = without_stale(&f);
    f.service.fail(REFRESH, 500);
    let stale = client.refresh().unwrap();
    assert_eq!(stale.outcome, RefreshViewOutcome::Stale);
    assert_eq!(stale.view.status, ViewStatus::Active);
    let since = stale.view.stale_since.expect("staleSince is set");
    assert_eq!(without_stale(&f), before);
    let stored = f.record();
    let again = client.refresh().unwrap();
    assert_eq!(again.view.stale_since, Some(since));
    assert_eq!(f.record(), stored);
    f.service.restore(REFRESH);
    assert_eq!(client.refresh().unwrap().view.stale_since, None);

    // No longer active: revoked, with no token of any kind left.
    f.service
        .answer(REFRESH, 200, json!({"ok": false, "status": "revoked"}));
    let revoked = client.refresh().unwrap();
    assert_eq!(revoked.outcome, RefreshViewOutcome::Revoked);
    assert_eq!(revoked.view.status, ViewStatus::Revoked);
    let stored = f.record().unwrap();
    assert!(!stored.contains(ACTIVATION));
    for token in f.service.issued.lock().unwrap().iter() {
        assert!(!stored.contains(token.as_str()));
    }
    let calls = f.sent(REFRESH).len();
    assert_eq!(
        client.refresh().unwrap().outcome,
        RefreshViewOutcome::NoCredential
    );
    assert_eq!(f.sent(REFRESH).len(), calls);
}

#[test]
fn a_refresh_that_cannot_be_saved_keeps_the_previous_record() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    let before = f.record();
    f.backend.fail_primary_set.store(true, SeqCst);
    assert_eq!(client.refresh().unwrap_err(), LicenseError::Store);
    assert_eq!(f.record(), before);
    assert!(f.backend.text(MARKER).is_none());
    f.backend.fail_primary_set.store(false, SeqCst);
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Active);
    assert!(!view.unresolved);
}

#[test]
fn a_newer_server_time_repairs_a_clock_mark_that_ran_ahead() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    let ledger = FileClockStore::new(f.clock_path());
    let state = ledger
        .load()
        .unwrap()
        .expect("activation starts the ledger");
    ledger
        .save(&ClockState {
            highest_seen: now() + 10_000,
            trusted_process: state.trusted_process.clone(),
            last_server_iat: state.last_server_iat,
        })
        .unwrap();
    assert_eq!(client.status().lifecycle, Lifecycle::ClockRepairRequired);
    let repaired = client.refresh().unwrap();
    assert_eq!(repaired.outcome, RefreshViewOutcome::Reanchored);
    assert_eq!(repaired.view.status, ViewStatus::Active);
    assert_eq!(client.status().status, ViewStatus::Active);
}

#[test]
fn a_replayed_server_time_is_refused_and_the_record_stands() {
    let f = fixture();
    let client = f.client();
    client.activate(key()).unwrap();
    let ledger = FileClockStore::new(f.clock_path());
    let mut state = ledger.load().unwrap().unwrap();
    state.last_server_iat = f.service.next_iat.load(SeqCst) + 1_000;
    ledger.save(&state).unwrap();
    let before = f.record();
    assert_eq!(
        client.refresh().unwrap().outcome,
        RefreshViewOutcome::ClockRefused
    );
    assert_eq!(f.record(), before);
}
