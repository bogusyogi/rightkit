//! The native client over its credential store, without a server: failed and interrupted writes,
//! leftover markers, the operation lock, legacy imports, the clock ledger, and the signal that
//! tells live engine verifiers about a change.

use std::marker::PhantomData;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client_support::*;
use crate::common;
use rightkit_license::{
    AccountSessionClient, AntiRollbackClock, ClockState, ClockStore, CredentialTokenSource,
    CrossProcessLock, EngineEntitlementError, EngineEntitlements, EngineEntitlementsConfig,
    EngineSnapshotCell, Entitlement, FileClockStore, LegacySource, LicenseClient, LicenseError,
    LicenseInvalidation, LicenseMode, LicenseSetup, Lifecycle, LifecyclePolicy, MessageCode,
    OwnerLedgerReader, ProcessAnchor, RejectReason, RevisionState, SecretString, SnapshotError,
    ViewStatus,
};

fn key() -> SecretString {
    SecretString::new("KEY-SENTINEL-0001-0002")
}

fn wait_for(within: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

/// A verifier that reads the stored record text itself, as one in the owner's own process may.
fn record_engine(f: &Fixture, cache_secs: i64) -> EngineEntitlements {
    let store = f.store.clone();
    let config = EngineEntitlementsConfig::new(common::pubkey(), APP, f.dir.path(), || {
        Ok(DEVICE.to_string())
    })
    .with_token_source(CredentialTokenSource::new(move || {
        match store.get(ACCOUNT) {
            Ok(Some(secret)) => secret
                .expose_str()
                .map(|text| Some(text.to_owned()))
                .map_err(|_| "the record is not text".to_string()),
            Ok(None) => Ok(None),
            Err(_) => Err("the record could not be read".to_string()),
        }
    }))
    .with_cache_ttl_secs(cache_secs);
    EngineEntitlements::new(config)
}

/// An engine process: it never reads the credential store, only what the owner hands it.
struct Engine {
    cell: EngineSnapshotCell,
    verifier: EngineEntitlements<AntiRollbackClock<OwnerLedgerReader>>,
}

impl Engine {
    /// The owner hands over its snapshot as it stands now, then the engine decides.
    fn require_pro(&self, owner: &LicenseClient) -> Result<Entitlement, EngineEntitlementError> {
        // A failed owner read is reported by the verdict below.
        let _ = self.cell.apply(owner.engine_snapshot());
        self.verifier.require_pro()
    }
}

fn engine(f: &Fixture) -> Engine {
    let cell = EngineSnapshotCell::new();
    let config = EngineEntitlementsConfig::from_snapshot(common::pubkey(), APP, &cell);
    let verifier = EngineEntitlements::from_snapshot(config, f.license_dir()).unwrap();
    Engine { cell, verifier }
}

/// What the engine says when the owner could not read the licence.
fn owner_read_failed() -> String {
    SnapshotError::OwnerReadFailed.to_string()
}

fn unreadable(error: EngineEntitlementError) -> String {
    match error {
        EngineEntitlementError::Unreadable(text) => text,
        other => panic!("expected Unreadable, got {other:?}"),
    }
}

fn legacy(f: &Fixture) -> LegacySource {
    LegacySource {
        store: f.store.clone(),
        account: "legacy-record".to_string(),
    }
}

// ---- writes that fail or do not finish --------------------------------------------------------

#[test]
fn a_failed_clear_is_a_store_error_never_success() {
    let f = fixture();
    let client = f.client();
    f.removable_license(&client);
    f.backend.fail_primary_set.store(true, SeqCst);
    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Store);
    // The licence is still there: a clear failure is not a deactivation.
    f.backend.fail_primary_set.store(false, SeqCst);
    assert_eq!(client.status().status, ViewStatus::Active);
    assert_eq!(
        client.deactivate().unwrap().revision_state,
        RevisionState::Tombstone
    );
}

#[test]
fn an_interrupted_deactivation_never_reports_success_and_settles_to_the_tombstone() {
    // The credential store gives up on a call after 300 ms; the backend takes 1.4 s for the next
    // write of the licence item (the tombstone). The caller stops waiting after 250 ms.
    let f = fixture_with(Duration::from_millis(300));
    let client = f.client_with(|c| c.with_persist_wait(Duration::from_millis(250)));
    f.removable_license(&client);
    f.backend.primary_set_delay_ms.store(1400, SeqCst);

    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Unresolved);
    // While it is unfinished the answer is display-only busy or unresolved, never an entitlement.
    let during = client.status();
    assert!(during.busy || during.unresolved, "{during:?}");

    // The worker finishes on its own and the store ends at the tombstone.
    assert!(wait_for(Duration::from_secs(10), || {
        let view = client.status();
        !view.busy && !view.unresolved
    }));
    assert_eq!(f.backend.envelope().unwrap()["state"], "tombstone");
    let view = client.status();
    assert_eq!(view.status, ViewStatus::None);
    assert_eq!(view.revision_state, RevisionState::Tombstone);
    assert!(f.backend.text(MARKER).is_none());
}

#[test]
fn a_denied_write_stores_no_licence() {
    let f = fixture();
    let client = f.client();
    f.backend.deny_set.store(true, SeqCst);
    let token = good_claims().token();
    let error = client
        .import_legacy_json(SecretString::new(bare_text(&token)))
        .unwrap_err();
    assert!(
        matches!(error, LicenseError::Store | LicenseError::Unresolved),
        "{error:?}"
    );
    assert_ne!(client.status().status, ViewStatus::Active);
    assert!(f
        .backend
        .envelope()
        .is_none_or(|envelope| envelope["state"] != "active"));
    let shown = format!("{error:?} {error}");
    assert!(!shown.contains(&token) && !shown.contains(ACTIVATION));
}

#[test]
fn a_denied_secret_store_is_unreadable_never_no_licence() {
    let f = fixture();
    let client = f.client();
    f.license(&client);
    f.backend.deny_get.store(true, SeqCst);

    // Every authorizer fails closed with a fixed, non-secret reason.
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Unverifiable, "{view:?}");
    assert_eq!(view.message, MessageCode::StoreFailed);
    assert_eq!(
        unreadable(engine(&f).require_pro(&client).unwrap_err()),
        owner_read_failed()
    );
    // A mutation cannot read what it would replace, so it stops before any request: a request
    // here would answer Network.
    assert_eq!(client.activate(key()).unwrap_err(), LicenseError::Store);
    assert_eq!(client.refresh().unwrap_err(), LicenseError::Store);
    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Store);

    // Reads allowed again: the licence was never touched.
    f.backend.deny_get.store(false, SeqCst);
    assert_eq!(client.status().status, ViewStatus::Active);
}

#[test]
fn a_marker_left_after_the_commit_fails_closed_until_resolved() {
    let f = fixture();
    let client = f.client();
    // The primary write lands but removing the marker keeps failing.
    f.backend.fail_marker_delete.store(true, SeqCst);
    let view = client
        .import_legacy_json(SecretString::new(bare_text(&good_claims().token())))
        .unwrap();
    // The new envelope IS stored, but the state is unresolved and shows no entitlement.
    assert!(view.unresolved);
    assert_eq!(view.status, ViewStatus::Unverifiable);
    assert_eq!(view.message, MessageCode::Unresolved);
    assert_eq!(f.backend.envelope().unwrap()["state"], "active");
    assert!(f.backend.text(MARKER).is_some());
    assert!(client.status().unresolved);
    // A mutation refuses rather than build on an unresolved write.
    assert_eq!(client.refresh().unwrap_err(), LicenseError::Unresolved);
    // The store recovers: the next status reconciles under the lock and the licence is live.
    f.backend.fail_marker_delete.store(false, SeqCst);
    let resolved = client.status();
    assert!(!resolved.unresolved);
    assert_eq!(resolved.status, ViewStatus::Active);
    assert!(f.backend.text(MARKER).is_none());
}

#[test]
fn a_leftover_active_marker_never_replaces_a_tombstone_but_a_tombstone_marker_is_finished() {
    let f = fixture();
    let client = f.client();
    f.removable_license(&client);
    client.deactivate().unwrap();
    let tombstone = f.backend.text(ACCOUNT).unwrap();

    // An activation began after the deactivation and crashed before its commit: the active
    // marker must not bring the licence back.
    f.leave_marker(&format!(
        r#"{{"rkv":1,"revision":"stale-active-marker","state":"active","record":{{"status":"active","deviceId":"{DEVICE}","signedToken":"{}"}}}}"#,
        good_claims().token()
    ));
    let view = client.status();
    assert_eq!(view.status, ViewStatus::None);
    assert_eq!(view.revision_state, RevisionState::Tombstone);
    assert!(f.backend.text(MARKER).is_none(), "the marker is discarded");
    assert_eq!(f.backend.text(ACCOUNT).unwrap(), tombstone);

    // A tombstone marker rolls forward: finishing a deactivation grants nothing.
    f.backend.remove(ACCOUNT);
    f.removable_license(&client);
    f.leave_marker(r#"{"rkv":1,"revision":"tombstone-marker","state":"tombstone"}"#);
    let view = client.status();
    assert_eq!(view.status, ViewStatus::None);
    assert_eq!(view.revision_state, RevisionState::Tombstone);
    assert_eq!(
        f.backend.envelope().unwrap()["revision"],
        "tombstone-marker"
    );
    assert!(f.backend.text(MARKER).is_none());
}

// ---- the operation lock -----------------------------------------------------------------------

#[test]
fn a_held_operation_lock_makes_status_and_mutations_busy_but_not_the_engine() {
    let f = fixture();
    let client =
        f.client_with(|c| c.with_waits(Duration::from_millis(200), Duration::from_millis(100)));
    f.removable_license(&client);
    let engine = engine(&f);
    // Another process holds the licence operation lock.
    let held = CrossProcessLock::try_acquire(f.license_dir().join(".lock"))
        .unwrap()
        .unwrap();
    let started = Instant::now();
    let busy = client.status();
    assert!(busy.busy, "the last committed view, marked busy");
    assert_eq!(busy.status, ViewStatus::Active);
    assert_eq!(busy.message, MessageCode::Busy);
    assert_eq!(client.refresh().unwrap_err(), LicenseError::Busy);
    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Busy);
    // The holder has written nothing: the owner still hands the engine the committed licence.
    engine.require_pro(&client).expect("the committed licence");
    assert!(started.elapsed() < Duration::from_secs(5), "bounded waits");
    drop(held);
    assert!(!client.status().busy);
    assert!(engine.require_pro(&client).is_ok());
}

// ---- the engine's own reader ------------------------------------------------------------------

#[test]
fn the_engine_reads_the_envelope_and_a_tombstone_is_no_licence() {
    let f = fixture();
    let client = f.client();
    let engine = record_engine(&f, 0);
    assert_eq!(
        engine.require_pro().unwrap_err(),
        EngineEntitlementError::NoLicense
    );
    f.removable_license(&client);
    assert_eq!(engine.require_pro().unwrap().id, LICENSE_ID);
    client.deactivate().unwrap();
    assert_eq!(
        engine.require_pro().unwrap_err(),
        EngineEntitlementError::NoLicense
    );
}

#[test]
fn the_engine_reads_an_older_bare_record_and_refuses_an_invalid_or_broken_one() {
    let f = fixture();
    let token = good_claims().token();
    f.backend
        .put_text(ACCOUNT, &bare_text_without_activation(&token));
    assert!(record_engine(&f, 0).require_pro().is_ok());
    // A record the server marked invalid grants nothing, token or not.
    f.backend.put_text(
        ACCOUNT,
        &format!(r#"{{"status":"invalid","deviceId":"{DEVICE}","signedToken":"{token}"}}"#),
    );
    assert_eq!(
        record_engine(&f, 0).require_pro().unwrap_err(),
        EngineEntitlementError::NoLicense
    );
    // A record-shaped text that does not parse is unreadable, never "no licence".
    f.backend.put_text(ACCOUNT, "{not json");
    assert!(unreadable(record_engine(&f, 0).require_pro().unwrap_err())
        .starts_with("stored licence record"));
    // Text that is not a record is the older contract, a bare token, and this one is malformed.
    f.backend.put_text(ACCOUNT, "not json");
    assert!(matches!(
        record_engine(&f, 0).require_pro().unwrap_err(),
        EngineEntitlementError::Invalid(_)
    ));
}

#[test]
fn a_rotation_marker_makes_the_engine_unresolved_and_never_entitled() {
    let f = fixture();
    let client = f.client();
    f.license(&client);
    let engine = engine(&f);
    assert!(engine.require_pro(&client).is_ok());
    // A write began and never finished: the marker is visible.
    f.leave_marker("a-marker-no-client-wrote");
    assert_eq!(
        unreadable(engine.require_pro(&client).unwrap_err()),
        owner_read_failed()
    );
    f.backend.remove(MARKER);
    assert!(engine.require_pro(&client).is_ok());
}

#[test]
fn the_engine_is_refused_while_a_slow_write_is_in_flight_and_sees_the_licence_after() {
    // The credential store gives up on a call after 300 ms; the next write of the licence item
    // takes 1.2 s. The writer stops waiting after 250 ms, but its worker keeps the lock.
    let f = fixture_with(Duration::from_millis(300));
    f.backend.primary_set_delay_ms.store(1200, SeqCst);
    let slow = f.client_with(|c| c.with_persist_wait(Duration::from_millis(250)));
    let record = SecretString::new(bare_text(&good_claims().token()));
    let writer = std::thread::spawn(move || slow.import_legacy_json(record));
    assert!(wait_for(Duration::from_secs(5), || {
        f.backend.primary_sets.load(SeqCst) == 1
    }));
    let owner = f.client();
    let engine = engine(&f);
    assert_eq!(
        unreadable(engine.require_pro(&owner).unwrap_err()),
        owner_read_failed()
    );
    // The caller gave up; the worker finishes the write and reconciles on its own.
    assert!(writer.join().unwrap().is_err());
    assert!(wait_for(Duration::from_secs(10), || engine
        .require_pro(&owner)
        .is_ok()));
}

// ---- imports, policy and clock ----------------------------------------------------------------

#[test]
fn a_legacy_record_imports_as_found_and_removes_the_legacy_item_after_the_commit() {
    let f = fixture();
    let client = f.client();
    // An EXPIRED legacy token: it imports as expired and grants nothing.
    let expired = common::Claims::term(now() - 7200, now() - 3600).token();
    f.backend
        .put_text("legacy-record", &bare_text_without_activation(&expired));
    let view = client.import_legacy(&legacy(&f)).unwrap();
    assert_eq!(view.status, ViewStatus::Expired, "{view:?}");
    assert!(f.backend.text("legacy-record").is_none());
    assert_eq!(f.backend.envelope().unwrap()["state"], "active");

    // A token for another app does not verify and imports nothing.
    f.backend.remove(ACCOUNT);
    let mut other = good_claims();
    other.app = "someone-else";
    f.backend
        .put_text("legacy-record", &bare_text(&other.token()));
    assert_eq!(
        client.import_legacy(&legacy(&f)).unwrap_err(),
        LicenseError::Verify
    );
    assert!(
        f.backend.text("legacy-record").is_some(),
        "an import that did not commit keeps the legacy item"
    );
}

#[test]
fn a_legacy_copy_never_brings_a_deactivated_licence_back() {
    let f = fixture();
    let client = f.client();
    let token = f.removable_license(&client);
    client.deactivate().unwrap();
    f.backend.put_text("legacy-record", &bare_text(&token));
    let after = client.import_legacy(&legacy(&f)).unwrap();
    assert_eq!(after.status, ViewStatus::None);
    assert_eq!(after.revision_state, RevisionState::Tombstone);
    assert!(
        f.backend.text("legacy-record").is_none(),
        "the legacy copy is cleaned up"
    );
}

#[test]
fn offline_policy_decides_whether_an_expired_licence_has_grace() {
    // The licence expired 100 s ago.
    let view = |grace_secs: Option<i64>| {
        let f = fixture();
        let client = f.client_with(|c| match grace_secs {
            Some(grace_secs) => c.with_policy(LifecyclePolicy {
                grace_secs,
                ..LifecyclePolicy::default()
            }),
            None => c,
        });
        let token = common::Claims::term(now() - 5_000, now() - 100).token();
        client
            .import_legacy_json(SecretString::new(bare_text(&token)))
            .unwrap()
    };
    // The default is hard expiry, as in every shipping app.
    let hard = view(None);
    assert_eq!(hard.status, ViewStatus::Expired, "{hard:?}");
    assert_eq!(hard.message, MessageCode::Expired);
    // An app that opts into grace keeps it working inside the window, and not past it.
    assert_eq!(view(Some(3_600)).status, ViewStatus::Grace);
    assert_eq!(view(Some(10)).status, ViewStatus::Expired);
}

#[test]
fn a_clock_rolled_back_below_the_ledger_is_refused() {
    let f = fixture();
    let client = f.client();
    let claims = good_claims();
    f.backend.put_text(
        ACCOUNT,
        &format!(
            r#"{{"rkv":1,"revision":"r1","state":"active","record":{{"status":"active","deviceId":"{DEVICE}","signedToken":"{}","clockInitialized":true}}}}"#,
            claims.token()
        ),
    );
    // The ledger saw a time far ahead of the computer's clock.
    FileClockStore::new(f.clock_path())
        .save(&ClockState {
            highest_seen: now() + 10_000,
            trusted_process: "an-earlier-process".to_string(),
            last_server_iat: claims.iat,
        })
        .unwrap();
    let view = client.status();
    assert_eq!(view.lifecycle, Lifecycle::ClockRepairRequired);
    assert_eq!(view.status, ViewStatus::Unverifiable);
    assert_eq!(view.message, MessageCode::ClockRepairRequired);
}

/// Another process of the app stamped the ledger a second ahead of this one.
fn stamped_by_another_process(f: &Fixture, client: &LicenseClient) {
    f.removable_license(client);
    client.status();
    let ledger = FileClockStore::new(f.clock_path());
    let mark = ledger.load().unwrap().unwrap();
    ledger
        .save(&ClockState {
            highest_seen: now() + 1,
            trusted_process: "another-process".to_string(),
            ..mark
        })
        .unwrap();
}

#[test]
fn a_mark_another_process_made_in_this_moment_is_waited_out() {
    let f = fixture();
    let client = f.client();
    stamped_by_another_process(&f, &client);
    let started = Instant::now();
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// The wait holds no lock: another process reads its status within its own short wait meanwhile.
#[test]
fn the_operation_lock_is_free_while_a_moment_is_waited_out() {
    let f = fixture();
    let client = f.client();
    stamped_by_another_process(&f, &client);
    std::thread::scope(|scope| {
        let status = scope.spawn(|| client.status());
        std::thread::sleep(Duration::from_millis(300));
        assert!(!status.is_finished(), "the reader did not have to wait");
        let free = CrossProcessLock::try_acquire(f.license_dir().join(".lock")).unwrap();
        assert!(free.is_some(), "the reader kept the lock over its wait");
        drop(free);
        assert_eq!(status.join().unwrap().status, ViewStatus::Active);
    });
}

/// Four processes of one app start in the same second, each with a clock of its own on the one ledger.
#[test]
fn processes_that_start_together_all_get_their_verdict() {
    let f = fixture();
    let client = f.client();
    f.removable_license(&client);
    client.status();
    let verdicts: Vec<_> = std::thread::scope(|scope| {
        let starts: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let store = f.store.clone();
                    let config =
                        EngineEntitlementsConfig::new(common::pubkey(), APP, f.dir.path(), || {
                            Ok(DEVICE.to_string())
                        })
                        .with_token_source(CredentialTokenSource::new(
                            move || {
                                let secret =
                                    store.get(ACCOUNT).map_err(|_| "unreadable".to_string())?;
                                Ok(secret.and_then(|s| s.expose_str().ok().map(str::to_owned)))
                            },
                        ));
                    let clock = AntiRollbackClock::new(
                        FileClockStore::new(f.clock_path()),
                        ProcessAnchor::new(now()),
                    );
                    EngineEntitlements::with_clock(config, clock).require_pro()
                })
            })
            .collect();
        starts
            .into_iter()
            .map(|start| start.join().unwrap())
            .collect()
    });
    for verdict in verdicts {
        verdict.unwrap();
    }
}

// ---- the signal to live engine verifiers ------------------------------------------------------

#[test]
fn a_deactivation_reaches_a_cached_engine_verdict_at_once() {
    let f = fixture();
    let client = f.client();
    let attached = record_engine(&f, 300).with_invalidation(&client.invalidation());
    let detached = record_engine(&f, 300);
    f.removable_license(&client);
    attached.require_pro().expect("an active licence");
    detached.require_pro().expect("an active licence");

    client.deactivate().unwrap();
    assert_eq!(
        attached.require_pro().unwrap_err(),
        EngineEntitlementError::NoLicense
    );
    // Without the handle the cached verdict stands until its TTL: the gap the handle closes.
    detached.require_pro().expect("the cache has not been told");
}

#[test]
fn every_change_signals_once_and_reads_signal_nothing() {
    let f = fixture();
    let handle = LicenseInvalidation::new();
    let client = f.client_with(|c| c.with_invalidation(handle.clone()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    {
        let (seen, client) = (seen.clone(), client.clone());
        // A listener may call back into the client: no lock is held when it runs.
        handle.subscribe(move |generation| {
            let status = client.status().status;
            seen.lock().unwrap().push((generation, status));
        });
    }
    client.status();
    assert_eq!(handle.generation(), 0);
    f.removable_license(&client);
    assert_eq!(handle.generation(), 1);
    client.status();
    assert_eq!(handle.generation(), 1);
    // An attempt that fails to write still signals: the stored record may not be the one the
    // verifiers last read, and a re-read only ever makes a check stricter.
    f.backend.fail_primary_set.store(true, SeqCst);
    assert!(client.deactivate().is_err());
    f.backend.fail_primary_set.store(false, SeqCst);
    assert_eq!(handle.generation(), 2);
    client.deactivate().unwrap();
    // The listener saw the committed states, not half-written ones.
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (1, ViewStatus::Active),
            (2, ViewStatus::Active),
            (3, ViewStatus::None)
        ]
    );
}

#[test]
fn a_leftover_write_resolved_by_a_status_read_signals_too() {
    let f = fixture();
    let client = f.client();
    // A crashed deactivation left its tombstone marker behind.
    f.leave_marker(r#"{"rkv":1,"revision":"r1","state":"tombstone"}"#);
    let view = client.status();
    assert!(!view.unresolved, "{view:?}");
    assert_eq!(client.invalidation().generation(), 1);
    assert!(f.backend.text(MARKER).is_none());
}

// ---- refused before any request ---------------------------------------------------------------

#[test]
fn a_disabled_client_refuses_every_mutation_and_never_signals() {
    let client = LicenseClient::new(LicenseSetup::Disabled, Arc::new(FixedDevice)).unwrap();
    assert!(client.is_disabled());
    let view = client.status();
    assert_eq!(view.mode, LicenseMode::Disabled);
    assert_eq!(view.status, ViewStatus::None);
    assert_eq!(
        client.activate(key()).unwrap_err(),
        LicenseError::Unconfigured
    );
    assert_eq!(client.refresh().unwrap_err(), LicenseError::Unconfigured);
    assert_eq!(client.deactivate().unwrap_err(), LicenseError::Unconfigured);
    assert_eq!(
        client.request_trial("a@b.co").unwrap_err(),
        LicenseError::Unconfigured
    );
    assert_eq!(client.invalidation().generation(), 0);
}

#[test]
fn a_blank_key_and_a_malformed_trial_address_are_refused_without_a_request() {
    // A request would answer Network: the test host resolves nowhere.
    let client = fixture().client();
    assert_eq!(
        client.activate(SecretString::new("   ")).unwrap_err(),
        LicenseError::Rejected {
            reason: RejectReason::KeyNotAccepted
        }
    );
    let refused = client.request_trial("not an email").unwrap();
    assert!(!refused.accepted);
    assert_eq!(refused.message, MessageCode::TrialRefused);
}

/// Whether `T` implements `Serialize`, decided at compile time (an inherent constant that exists
/// only when the bound holds takes precedence over the trait's default).
struct Probe<T>(PhantomData<T>);

trait NotSerialize {
    const SERIALIZE: bool = false;
}

impl<T> NotSerialize for Probe<T> {}

impl<T: serde::Serialize> Probe<T> {
    const SERIALIZE: bool = true;
}

#[test]
fn nothing_that_holds_a_credential_can_be_serialised() {
    const {
        assert!(!Probe::<SecretString>::SERIALIZE);
        assert!(!Probe::<LicenseClient>::SERIALIZE);
        assert!(!Probe::<AccountSessionClient>::SERIALIZE);
        assert!(!Probe::<LicenseInvalidation>::SERIALIZE);
        // The views a renderer receives are serialisable, so the probe itself works.
        assert!(Probe::<rightkit_license::LicenseView>::SERIALIZE);
        assert!(Probe::<rightkit_license::AccountStatusView>::SERIALIZE);
        assert!(Probe::<rightkit_license::AccountDeviceView>::SERIALIZE);
    }
}
