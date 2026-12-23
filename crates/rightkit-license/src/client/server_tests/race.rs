//! Real threads: a removal racing a slow request never brings the record back, and a write that
//! outlives its caller keeps the operation lock until it has really finished.

use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

use super::support::*;
use crate::{BridgePlatform, LicenseError, MessageCode, RevisionState, SecretString, ViewStatus};

fn key() -> SecretString {
    SecretString::new(KEY)
}

/// Waits of 150 ms for a mutation and 100 ms for a status.
fn impatient(f: &Fixture) -> crate::LicenseClient {
    f.client_with(|c| c.with_waits(Duration::from_millis(150), Duration::from_millis(100)))
}

fn on_the_wire(f: &Fixture, path: &str) {
    assert!(wait_for(Duration::from_secs(5), || f.sent(path).len() == 1));
}

#[test]
fn a_removal_waits_behind_a_slow_activation_and_wins() {
    let f = fixture();
    f.service.delay(ACTIVATE, 700);
    let (first, second) = (f.client(), f.client());
    let activating = std::thread::spawn(move || first.activate(key()));
    on_the_wire(&f, ACTIVATE);

    let removed = second.deactivate();
    let activated = activating.join().unwrap();
    assert!(activated.is_ok(), "{activated:?}");
    assert!(removed.is_ok(), "{removed:?}");
    assert_eq!(f.envelope()["state"], "tombstone");
    assert!(f.backend.text(MARKER).is_none());
    let status = second.status();
    assert_eq!(status.status, ViewStatus::None);
    assert_eq!(status.revision_state, RevisionState::Tombstone);
    assert_eq!(f.sent(DEACTIVATE).len(), 1);
}

#[test]
fn a_removal_that_cannot_get_the_lock_is_busy_and_changes_nothing() {
    let f = fixture();
    f.service.delay(ACTIVATE, 900);
    let first = f.client();
    let other = impatient(&f);
    let activating = std::thread::spawn(move || first.activate(key()));
    on_the_wire(&f, ACTIVATE);

    let started = Instant::now();
    assert_eq!(other.deactivate().unwrap_err(), LicenseError::Busy);
    assert!(started.elapsed() < Duration::from_secs(3), "bounded");
    let during = other.status();
    assert!(during.busy);
    assert_eq!(during.message, MessageCode::Busy);

    assert!(activating.join().unwrap().is_ok());
    assert_eq!(f.envelope()["state"], "active");
    assert!(f.sent(DEACTIVATE).is_empty());
}

#[test]
fn a_removal_during_a_slow_exchange_is_busy_and_cannot_be_overwritten() {
    let f = fixture();
    f.service.delay(EXCHANGE, 700);
    let exchanging = f.client();
    let other = impatient(&f);
    let handle = std::thread::spawn(move || {
        exchanging.bridge_exchange(SecretString::new(BRIDGE_TOKEN), BridgePlatform::MacOs)
    });
    on_the_wire(&f, EXCHANGE);
    assert_eq!(other.deactivate().unwrap_err(), LicenseError::Busy);
    assert!(handle.join().unwrap().is_ok());
    assert_eq!(f.envelope()["state"], "active");
}

#[test]
fn a_write_that_outlives_its_caller_keeps_the_lock_until_it_has_finished() {
    // The credential store gives up on a call after 300 ms; the first write of the licence item
    // takes 1.4 s. The caller stops waiting after 250 ms.
    let f = fixture_with(Duration::from_millis(300));
    let patient = f.client_with(|c| c.with_persist_wait(Duration::from_millis(250)));
    let other = f.client();
    let hurried = impatient(&f);
    f.backend.primary_set_delay_ms.store(1400, SeqCst);

    assert_eq!(
        patient.activate(key()).unwrap_err(),
        LicenseError::Unresolved
    );
    assert_eq!(hurried.activate(key()).unwrap_err(), LicenseError::Busy);
    assert!(hurried.status().busy);
    assert_eq!(f.sent(ACTIVATE).len(), 1);

    let removed = other.deactivate();
    assert!(removed.is_ok(), "{removed:?}");
    assert_eq!(f.envelope()["state"], "tombstone");
    assert!(f.backend.text(MARKER).is_none());
    // Nothing the abandoned worker did lands afterwards.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(f.envelope()["state"], "tombstone");
    let view = patient.status();
    assert!(!view.unresolved, "{view:?}");
    assert_eq!(view.revision_state, RevisionState::Tombstone);
}

#[test]
fn two_activations_from_two_clients_are_ordered_not_interleaved() {
    let f = fixture();
    f.service.delay(ACTIVATE, 300);
    let (a, b) = (f.client(), f.client());
    let first = std::thread::spawn(move || a.activate(key()));
    on_the_wire(&f, ACTIVATE);
    let second = b.activate(key());
    assert!(first.join().unwrap().is_ok());
    assert!(second.is_ok(), "{second:?}");
    assert_eq!(f.envelope()["state"], "active");
    assert!(f.backend.text(MARKER).is_none());
    assert_eq!(f.sent(ACTIVATE).len(), 2);
}
