//! The native engine source and the client over one stored record: the revision a marker is
//! compared with, the bare record of an older client, the credential clock, and writes that
//! outlive their caller.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client_support::*;
use crate::common;
use rightkit_credentials::{
    handoff::{Entry, Message, Mode, Snapshot},
    Backend, ConditionalDelete, Config, Interaction, Namespace, Result as CredResult, Secret,
    Store,
};
use rightkit_license::{
    ClientClockError, ClockState, ClockStore, EngineEntitlementError, EngineEntitlements,
    EngineEntitlementsConfig, EngineSnapshotCell, LegacySource, LicenseClient, LicenseClientConfig,
    LicenseSetup, Lifecycle, LifecyclePolicy, MessageCode, NativeCredential,
    NativeEngineEntitlements, NativeEntitlementSource, NativeRefusal, NativeSignedCredential,
    NativeSourceError, ProcessAnchor, RevisionState, SecretString, VerifyError, ViewStatus,
    SNAPSHOT_LEASE_END, SNAPSHOT_NAMES,
};
use serde_json::json;

fn signed(source: &impl NativeEntitlementSource) -> NativeSignedCredential {
    match source.read().unwrap() {
        NativeCredential::Signed(value) => value,
        _ => panic!("expected signed native record"),
    }
}

fn stored_revision(f: &Fixture) -> String {
    f.backend.envelope().unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn native_source_uses_native_device_and_rejects_stale_marker_after_deactivation() {
    let f = fixture();
    let client = f.client();
    let source = client.native_entitlement_source().unwrap();
    assert!(matches!(source.read().unwrap(), NativeCredential::Absent));
    f.removable_license(&client);
    let native = signed(&source);
    assert_eq!(native.device_binding, DEVICE);
    client.deactivate().unwrap();
    assert_eq!(
        source.mark_clock_initialized(&native),
        Err(NativeSourceError::Refused)
    );
    assert!(matches!(source.read().unwrap(), NativeCredential::Absent));
    assert_eq!(f.backend.envelope().unwrap()["state"], "tombstone");
}

#[test]
fn native_marker_compares_exact_revision_and_preserves_credentials() {
    let f = fixture();
    let client = f.client();
    f.license(&client);
    let source = client.native_entitlement_source().unwrap();
    let old = signed(&source);
    let before = f.backend.envelope().unwrap();
    // Another cooperating process committed a record with the same token.
    let mut replacement = before.clone();
    replacement["revision"] = json!("different-revision");
    f.backend.put_text(ACCOUNT, &replacement.to_string());
    assert_eq!(
        source.mark_clock_initialized(&old),
        Err(NativeSourceError::Refused)
    );
    let current = signed(&source);
    source.mark_clock_initialized(&current).unwrap();
    let after = f.backend.envelope().unwrap();
    assert_eq!(after["record"]["clockInitialized"], true);
    assert_eq!(
        after["record"]["signedToken"],
        before["record"]["signedToken"]
    );
    assert_eq!(after["record"]["activationToken"], ACTIVATION);
}

#[test]
fn native_denial_or_pending_fence_is_refusal_never_absence() {
    let f = fixture();
    let client = f.client();
    let source = client.native_entitlement_source().unwrap();
    f.backend.deny_get.store(true, SeqCst);
    assert!(matches!(source.read(), Err(NativeSourceError::Refused)));
    f.backend.deny_get.store(false, SeqCst);
    f.leave_marker("unresolved");
    assert!(matches!(source.read(), Err(NativeSourceError::Refused)));
}

#[test]
fn credential_clock_preserves_scalar_codec_and_compares_exact_state() {
    let f = fixture();
    let client =
        f.client_with(|cfg| cfg.with_credential_clock(f.store.clone(), "highest-seen-unix"));
    let clock = client.native_clock_store().unwrap();
    f.backend.put_text("highest-seen-unix", "1234");
    let old = clock.load().unwrap().unwrap();
    assert_eq!(old.highest_seen, 1234);
    let new = ClockState {
        highest_seen: 1235,
        trusted_process: "native".into(),
        last_server_iat: 1000,
    };
    assert!(!clock.compare_and_save(None, &new).unwrap());
    assert!(clock.compare_and_save(Some(&old), &new).unwrap());
    assert_eq!(clock.load().unwrap(), Some(new));
    assert!(!f.clock_path().exists());
    assert!(f
        .backend
        .text("highest-seen-unix")
        .unwrap()
        .starts_with('{'));
}

#[test]
fn timed_out_clock_worker_keeps_guard_until_delayed_backend_finishes() {
    let f = fixture_with(Duration::from_millis(30));
    let client = f.client_with(|cfg| {
        cfg.with_credential_clock(f.store.clone(), "highest-seen-unix")
            .with_persist_wait(Duration::from_millis(20))
    });
    let clock = client.native_clock_store().unwrap();
    f.backend.primary_set_delay_ms.store(300, SeqCst);
    let new = ClockState {
        highest_seen: 100,
        trusted_process: "native".into(),
        last_server_iat: 90,
    };
    assert!(clock.compare_and_save(None, &new).is_err());
    // A second authorizer cannot read a half-written value; it waits for worker settlement.
    assert_eq!(clock.load().unwrap(), Some(new));
}

#[test]
fn legacy_import_binding_mode_is_lease_id_presence_even_without_optional_metadata() {
    let f = fixture();
    let client = f.client();
    let mut claims = good_claims();
    claims.device = DEVICE_HASH;
    let raw =
        json!({ "status": "active", "signedToken": claims.token(), "leaseId": "legacy-lease" });
    client
        .import_legacy_json(SecretString::new(raw.to_string()))
        .unwrap();
    let native = signed(&client.native_entitlement_source().unwrap());
    assert_eq!(native.device_binding, DEVICE_HASH);
    // The same hashed token without a lease id is refused.
    let other = fixture();
    let raw = json!({ "status": "active", "signedToken": claims.token() });
    assert!(other
        .client()
        .import_legacy_json(SecretString::new(raw.to_string()))
        .is_err());
}

#[test]
fn a_pending_release_queue_that_fails_or_panics_preserves_the_record() {
    let f = fixture();
    let client = f.client();
    f.license(&client);
    let before = f.backend.text(ACCOUNT).unwrap();
    assert!(client.deactivate_with_pending_release(|_| Err(())).is_err());
    assert_eq!(f.backend.text(ACCOUNT).unwrap(), before);
    assert!(client
        .deactivate_with_pending_release(|_| panic!("queue failed"))
        .is_err());
    assert_eq!(f.backend.text(ACCOUNT).unwrap(), before);
    assert_eq!(client.status().status, ViewStatus::Active);
}

// ---- a default keychain that changes while work is in flight -----------------------------------

struct SwitchingState {
    targets: [TestBackend; 2],
    selected: AtomicUsize,
    switch_after_read: AtomicBool,
    gate: Mutex<Option<mpsc::Receiver<()>>>,
    entered: mpsc::Sender<()>,
}

/// A mutable default keychain with native, per-target pinning.
struct SwitchingStore {
    shared: Arc<SwitchingState>,
    fixed: Option<usize>,
}

impl SwitchingStore {
    fn target(&self) -> &TestBackend {
        let index = self
            .fixed
            .unwrap_or_else(|| self.shared.selected.load(SeqCst));
        &self.shared.targets[index]
    }

    /// Stops the first call that gets here until the test lets it go.
    fn wait_at_gate(&self) {
        let gate = self.shared.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            self.shared.entered.send(()).unwrap();
            gate.recv().unwrap();
        }
    }
}

impl Backend for SwitchingStore {
    fn name(&self) -> &'static str {
        "native-switching-keychain"
    }
    fn durable(&self) -> bool {
        true
    }
    fn exclusion_identity(&self) -> Option<String> {
        self.fixed
            .map(|i| format!("native-switch:{:p}:{i}", Arc::as_ptr(&self.shared)))
    }
    fn pinned(&self) -> CredResult<Option<Arc<dyn Backend>>> {
        Ok(if self.fixed.is_some() {
            None
        } else {
            Some(Arc::new(Self {
                shared: self.shared.clone(),
                fixed: Some(self.shared.selected.load(SeqCst)),
            }))
        })
    }
    fn get(&self, ns: &Namespace, account: &str, mode: Interaction) -> CredResult<Option<Secret>> {
        let result = self.target().get(ns, account, mode);
        if account == ACCOUNT && self.shared.switch_after_read.swap(false, SeqCst) {
            self.shared.selected.store(1, SeqCst);
        }
        result
    }
    fn exists(&self, ns: &Namespace, account: &str, mode: Interaction) -> CredResult<bool> {
        self.target().exists(ns, account, mode)
    }
    fn set(
        &self,
        ns: &Namespace,
        account: &str,
        value: &Secret,
        mode: Interaction,
    ) -> CredResult<()> {
        if account == "highest-seen-unix" {
            self.wait_at_gate();
        }
        self.target().set(ns, account, value, mode)
    }
    fn add_if_absent(
        &self,
        ns: &Namespace,
        account: &str,
        value: &Secret,
        mode: Interaction,
    ) -> CredResult<bool> {
        self.target().add_if_absent(ns, account, value, mode)
    }
    fn delete(&self, ns: &Namespace, account: &str, mode: Interaction) -> CredResult<bool> {
        if account == "legacy-record" {
            self.wait_at_gate();
        }
        self.target().delete(ns, account, mode)
    }
    fn delete_if_equals(
        &self,
        ns: &Namespace,
        account: &str,
        value: &Secret,
        mode: Interaction,
    ) -> CredResult<ConditionalDelete> {
        self.target().delete_if_equals(ns, account, value, mode)
    }
}

struct Switching {
    shared: Arc<SwitchingState>,
    /// A message once the gated call has begun.
    started: mpsc::Receiver<()>,
    /// Lets the gated call finish.
    release: mpsc::Sender<()>,
}

fn switching(gated: bool) -> Switching {
    let (release, gate) = mpsc::channel();
    let (entered, started) = mpsc::channel();
    Switching {
        shared: Arc::new(SwitchingState {
            targets: [TestBackend::default(), TestBackend::default()],
            selected: AtomicUsize::new(0),
            switch_after_read: AtomicBool::new(false),
            gate: Mutex::new(gated.then_some(gate)),
            entered,
        }),
        started,
        release,
    }
}

impl Switching {
    fn store(&self, namespace: &str, timeout: Duration) -> Store {
        Store::open(
            Config::new(Namespace::new(namespace).unwrap())
                .backend(Arc::new(SwitchingStore {
                    shared: self.shared.clone(),
                    fixed: None,
                }))
                .timeout(timeout),
        )
    }
}

/// Runs `read` on another thread until it stops answering `is_busy`, and proves that it was
/// refused at least once before `release` let the gated call finish.
fn assert_refused_until_released<T: Send + 'static, E: std::fmt::Debug + Send + 'static>(
    read: impl Fn() -> Result<T, E> + Send + 'static,
    is_busy: fn(&E) -> bool,
    release: &mpsc::Sender<()>,
) {
    let (finished, result) = mpsc::channel();
    let refused = Arc::new(AtomicUsize::new(0));
    let refused_in_reader = refused.clone();
    let reader = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match read() {
                Err(error) if is_busy(&error) && Instant::now() < deadline => {
                    refused_in_reader.fetch_add(1, SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                }
                outcome => {
                    finished.send(outcome.map(|_| ())).unwrap();
                    break;
                }
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while refused.load(SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the reader was never refused");
        std::thread::sleep(Duration::from_millis(5));
    }
    if let Ok(early) = result.try_recv() {
        panic!("the reader ended before the gate opened: {early:?}");
    }
    release.send(()).unwrap();
    let outcome = result.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(outcome.is_ok(), "no read after the release: {outcome:?}");
    reader.join().unwrap();
}

#[test]
fn switched_default_cannot_release_clock_guard_before_old_target_worker_finishes() {
    let f = fixture();
    let keychain = switching(true);
    let store = keychain.store("native-switching", Duration::from_millis(30));
    let client = f.client_with(|cfg| {
        cfg.with_credential_clock(store.clone(), "highest-seen-unix")
            .with_persist_wait(Duration::from_millis(20))
    });
    // The reader has a generous wait of its own: only the retained guard may refuse it.
    let reader_client = f.client_with(|cfg| {
        cfg.with_credential_clock(store, "highest-seen-unix")
            .with_persist_wait(Duration::from_secs(5))
    });
    let new = ClockState {
        highest_seen: 100,
        trusted_process: "native".into(),
        last_server_iat: 90,
    };
    let clock = client.native_clock_store().unwrap();
    assert!(clock.compare_and_save(None, &new).is_err());
    keychain
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    keychain.shared.selected.store(1, SeqCst);
    let other = reader_client.native_clock_store().unwrap();
    // The new default holds no rotation, but the abandoned write on the old one owns the guard.
    assert_refused_until_released(
        move || other.load(),
        |error| matches!(error, ClientClockError::Busy),
        &keychain.release,
    );
    let targets = &keychain.shared.targets;
    assert!(targets[0].text("highest-seen-unix").is_some());
    assert!(targets[1].text("highest-seen-unix").is_none());
}

#[test]
fn legacy_cleanup_timeout_retains_operation_guard_until_native_delete_settles() {
    let f = fixture();
    let keychain = switching(true);
    keychain.shared.targets[0].put_text(
        "legacy-record",
        &json!({"status": "active", "signedToken": good_claims().token()}).to_string(),
    );
    let client = f.client_with(|cfg| cfg.with_persist_wait(Duration::from_millis(20)));
    client
        .import_legacy(&LegacySource {
            store: keychain.store("legacy-delete", Duration::from_millis(30)),
            account: "legacy-record".into(),
        })
        .unwrap();
    keychain
        .started
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    keychain.shared.selected.store(1, SeqCst);
    // A mutation needs the operation lock, which the delete still running owns. (A native read
    // of a committed active record is served without it.)
    let other = f.client_with(|cfg| {
        cfg.with_persist_wait(Duration::from_secs(5))
            .with_waits(Duration::from_millis(100), Duration::from_millis(100))
    });
    assert_refused_until_released(
        move || {
            let view = other.status();
            if view.busy {
                Err("busy")
            } else {
                Ok(view)
            }
        },
        |error| *error == "busy",
        &keychain.release,
    );
    assert!(keychain.shared.targets[0].text("legacy-record").is_none());
}

#[test]
fn marker_compare_commit_and_confirm_stay_on_one_native_target() {
    let f = fixture();
    let keychain = switching(false);
    let targets = &keychain.shared.targets;
    targets[0].put_text(
        ACCOUNT,
        &json!({"rkv": 1, "revision": "active-A", "state": "active",
            "record": {"status": "active", "signedToken": good_claims().token(),
                "clockInitialized": false}})
        .to_string(),
    );
    targets[1].put_text(
        ACCOUNT,
        &json!({"rkv": 1, "revision": "removed-B", "state": "tombstone"}).to_string(),
    );
    let config = LicenseClientConfig::new(
        APP,
        HOST,
        "test",
        common::pubkey(),
        keychain.store("marker-switching", Duration::from_secs(5)),
        f.license_dir(),
    )
    .unwrap();
    let client =
        LicenseClient::new(LicenseSetup::configured(config), Arc::new(FixedDevice)).unwrap();
    let source = client.native_entitlement_source().unwrap();
    let before = signed(&source);
    keychain.shared.switch_after_read.store(true, SeqCst);
    source.mark_clock_initialized(&before).unwrap();
    let item = |index: usize| -> serde_json::Value {
        serde_json::from_str(&targets[index].text(ACCOUNT).unwrap()).unwrap()
    };
    assert_eq!(item(0)["record"]["clockInitialized"], true);
    assert_eq!(item(1)["state"], "tombstone");
    assert_eq!(item(1)["revision"], "removed-B");
}

// ---- bare record upgrade (rightkit#1286) --------------------------------------------------

#[test]
fn bare_same_item_signed_record_upgrades_on_first_native_read() {
    let f = fixture();
    let client = f.client();
    let token = good_claims().token();
    f.backend.put_text(ACCOUNT, &bare_text(&token));
    let source = client.native_entitlement_source().unwrap();
    let native = signed(&source);
    assert_eq!(native.token, token);
    assert_eq!(native.device_binding, DEVICE);
    let stored = f.backend.envelope().unwrap();
    assert_eq!(stored["rkv"], 1);
    assert_eq!(stored["state"], "active");
    assert_eq!(stored["revision"].as_str().unwrap(), native.revision);
    assert_eq!(stored["record"]["signedToken"], token.as_str());
    assert_eq!(f.backend.primary_sets.load(SeqCst), 1);
    assert_eq!(client.last_native_refusal(), None);
    // A second read finds the envelope: same revision, no further write.
    let again = signed(&source);
    assert_eq!(again.revision, native.revision);
    assert_eq!(f.backend.primary_sets.load(SeqCst), 1);
    assert!(f.backend.text(MARKER).is_none());
}

#[test]
fn bare_record_upgrades_on_status_and_native_reads_the_same_revision() {
    let f = fixture();
    let client = f.client();
    f.backend
        .put_text(ACCOUNT, &bare_text(&good_claims().token()));
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
    assert_eq!(view.revision_state, RevisionState::Active);
    let revision = stored_revision(&f);
    let native = signed(&client.native_entitlement_source().unwrap());
    assert_eq!(native.revision, revision);
    assert_eq!(f.backend.primary_sets.load(SeqCst), 1);
}

#[test]
fn bare_snake_case_lease_record_upgrades_with_hashed_binding() {
    let f = fixture();
    let client = f.client();
    let mut claims = good_claims();
    claims.device = DEVICE_HASH;
    let raw = json!({
        "status": "active",
        "signed_token": claims.token(),
        "lease_id": "lease-1",
        "lease_generation": 1,
        "lease_expires_at_unix": now() + 3600,
        "lease_grace_seconds": 0,
    });
    f.backend.put_text(ACCOUNT, &raw.to_string());
    let native = signed(&client.native_entitlement_source().unwrap());
    assert_eq!(native.device_binding, DEVICE_HASH);
    let stored = f.backend.envelope().unwrap();
    assert_eq!(stored["rkv"], 1);
    assert_eq!(stored["record"]["deviceId"], DEVICE_HASH);
    assert_eq!(stored["record"]["lease"]["leaseId"], "lease-1");
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
}

#[test]
fn status_and_native_agree_on_every_record_shape() {
    let wrong_app = {
        let mut claims = good_claims();
        claims.app = "someone-else";
        claims.token()
    };
    let wrong_key = good_claims().token_signed_by(&common::other_signing_key());
    let wrong_device = {
        let mut claims = good_claims();
        claims.device = "another-device";
        claims.token()
    };
    // (name, item text or None for absent, grants)
    let shapes: Vec<(&str, Option<String>, bool)> = vec![
        ("absent", None, false),
        ("corrupt", Some("{not json".to_string()), false),
        ("bare good", Some(bare_text(&good_claims().token())), true),
        ("bare wrong app", Some(bare_text(&wrong_app)), false),
        ("bare wrong key", Some(bare_text(&wrong_key)), false),
        ("bare wrong device", Some(bare_text(&wrong_device)), false),
        (
            "bare revoked",
            Some(r#"{"status":"revoked","deviceId":"dev-1","signedToken":"x"}"#.to_string()),
            false,
        ),
        (
            "bare activation only",
            Some(format!(
                r#"{{"status":"active","deviceId":"{DEVICE}","activationToken":"{ACTIVATION}"}}"#
            )),
            false,
        ),
        (
            "bare invalid status",
            Some(format!(
                r#"{{"status":"nonsense","deviceId":"{DEVICE}","signedToken":"{}"}}"#,
                good_claims().token()
            )),
            false,
        ),
        (
            "tombstone",
            Some(r#"{"rkv":1,"revision":"r1","state":"tombstone"}"#.to_string()),
            false,
        ),
    ];
    for (name, text, grants) in shapes {
        let f = fixture();
        let client = f.client();
        if let Some(text) = &text {
            f.backend.put_text(ACCOUNT, text);
        }
        let view = client.status();
        let status_grants = matches!(view.status, ViewStatus::Active | ViewStatus::Grace);
        let native = client.native_entitlement_source().unwrap().read();
        let native_grants = matches!(native, Ok(NativeCredential::Signed(_)));
        assert_eq!(status_grants, grants, "{name}: status {view:?}");
        assert_eq!(native_grants, grants, "{name}: native");
    }
    // A malformed marker is recoverable unless its conditional cleanup fails.
    let f = fixture();
    let client = f.client();
    f.license(&client);
    let primary = f.backend.text(ACCOUNT).unwrap();
    f.backend.fail_marker_delete.store(true, SeqCst);
    f.leave_marker("unresolved");
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Unverifiable);
    assert_eq!(view.message, MessageCode::Unresolved);
    assert!(view.unresolved);
    assert!(view.tier.is_none() && view.features.is_empty());
    assert_eq!(f.backend.text(MARKER).as_deref(), Some("unresolved"));
    assert_eq!(f.backend.text(ACCOUNT).as_deref(), Some(primary.as_str()));
    assert!(matches!(
        client.native_entitlement_source().unwrap().read(),
        Err(NativeSourceError::Refused)
    ));
}

#[test]
fn malformed_marker_refuses_native_until_status_discards_it_without_changing_primary() {
    let f = fixture();
    let client = f.client();
    f.license(&client);
    let source = client.native_entitlement_source().unwrap();
    let before = signed(&source);
    let primary = f.backend.text(ACCOUNT).unwrap();
    let writes = f.backend.primary_sets.load(SeqCst);
    f.leave_marker("unresolved");

    // Native reads never authorize while a marker remains, even one status can recover.
    assert!(matches!(source.read(), Err(NativeSourceError::Refused)));
    assert_eq!(
        client.last_native_refusal(),
        Some(NativeRefusal::Unresolved)
    );
    assert_eq!(f.backend.text(MARKER).as_deref(), Some("unresolved"));

    // Status reconciles under the operation lock: malformed markers are discarded, never
    // promoted to credentials. Only the unchanged, verified primary can become active again.
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Active);
    assert!(!view.unresolved);
    assert!(f.backend.text(MARKER).is_none());
    assert_eq!(f.backend.text(ACCOUNT).as_deref(), Some(primary.as_str()));
    assert_eq!(f.backend.primary_sets.load(SeqCst), writes);
    let after = signed(&source);
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.token, before.token);
    assert_eq!(client.last_native_refusal(), None);
}

#[test]
fn bare_record_failing_authentication_is_never_written_and_refuses_both_paths() {
    let f = fixture();
    let client = f.client();
    let mut claims = good_claims();
    claims.app = "someone-else";
    let bare = bare_text(&claims.token());
    f.backend.put_text(ACCOUNT, &bare);
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Unverifiable, "{view:?}");
    assert_eq!(view.lifecycle, Lifecycle::MigrationRequired);
    assert_eq!(view.message, MessageCode::MigrationRequired);
    assert_eq!(view.revision_state, RevisionState::None);
    assert!(view.tier.is_none() && view.features.is_empty());
    let source = client.native_entitlement_source().unwrap();
    assert!(matches!(source.read(), Err(NativeSourceError::Refused)));
    assert_eq!(
        client.last_native_refusal(),
        Some(NativeRefusal::Unauthenticated)
    );
    // Repeated reads stay refused; nothing is written or deleted.
    assert!(source.read().is_err());
    assert_eq!(client.status().lifecycle, Lifecycle::MigrationRequired);
    assert_eq!(f.backend.text(ACCOUNT).as_deref(), Some(bare.as_str()));
    assert_eq!(f.backend.primary_sets.load(SeqCst), 0);
    assert!(f.backend.text(MARKER).is_none());
}

#[test]
fn expired_bare_record_upgrades_as_expired() {
    let f = fixture();
    let client = f.client();
    let mut claims = common::Claims::term(now() - 7200, now() - 3600);
    claims.id = LICENSE_ID;
    f.backend.put_text(ACCOUNT, &bare_text(&claims.token()));
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Expired, "{view:?}");
    assert_eq!(view.revision_state, RevisionState::Active);
    assert_eq!(f.backend.envelope().unwrap()["rkv"], 1);
    // The native source hands the expired token on; the engine judges its time.
    let native = signed(&client.native_entitlement_source().unwrap());
    assert_eq!(native.revision, stored_revision(&f));
}

#[test]
fn bare_record_in_a_different_item_is_not_auto_imported() {
    let f = fixture();
    let client = f.client();
    let bare = bare_text(&good_claims().token());
    f.backend.put_text("legacy-record", &bare);
    assert_eq!(client.status().status, ViewStatus::None);
    assert!(matches!(
        client.native_entitlement_source().unwrap().read(),
        Ok(NativeCredential::Absent)
    ));
    assert!(f.backend.text(ACCOUNT).is_none());
    assert_eq!(
        f.backend.text("legacy-record").as_deref(),
        Some(bare.as_str())
    );
    assert_eq!(f.backend.primary_sets.load(SeqCst), 0);
}

#[test]
fn existing_envelope_and_tombstone_are_never_rewritten_by_reads() {
    let f = fixture();
    let client = f.client();
    let source = client.native_entitlement_source().unwrap();
    f.removable_license(&client);
    let active = f.backend.text(ACCOUNT).unwrap();
    let writes = f.backend.primary_sets.load(SeqCst);
    for _ in 0..2 {
        assert_eq!(client.status().status, ViewStatus::Active);
        let _ = signed(&source);
    }
    assert_eq!(f.backend.text(ACCOUNT).unwrap(), active);
    assert_eq!(f.backend.primary_sets.load(SeqCst), writes);
    client.deactivate().unwrap();
    let tombstone = f.backend.text(ACCOUNT).unwrap();
    let writes = f.backend.primary_sets.load(SeqCst);
    for _ in 0..2 {
        assert_eq!(client.status().status, ViewStatus::None);
        assert!(matches!(source.read(), Ok(NativeCredential::Absent)));
    }
    assert_eq!(f.backend.text(ACCOUNT).unwrap(), tombstone);
    assert_eq!(f.backend.primary_sets.load(SeqCst), writes);
}

#[test]
fn upgrade_commit_failure_refuses_then_recovers() {
    let f = fixture();
    let client = f.client();
    let bare = bare_text(&good_claims().token());
    f.backend.put_text(ACCOUNT, &bare);
    f.backend.fail_primary_set.store(true, SeqCst);
    let source = client.native_entitlement_source().unwrap();
    assert!(matches!(source.read(), Err(NativeSourceError::Refused)));
    assert!(matches!(
        client.last_native_refusal(),
        Some(NativeRefusal::Unresolved | NativeRefusal::Store)
    ));
    assert_ne!(client.status().status, ViewStatus::Active);
    // Nothing granted, and the stored record is still the bare one.
    assert_eq!(f.backend.text(ACCOUNT).as_deref(), Some(bare.as_str()));
    f.backend.fail_primary_set.store(false, SeqCst);
    let recovered = (0..3).any(|_| client.status().status == ViewStatus::Active);
    assert!(recovered, "status never recovered");
    let native = signed(&source);
    assert_eq!(native.revision, stored_revision(&f));
    assert_eq!(client.last_native_refusal(), None);
}

#[test]
fn concurrent_first_reads_upgrade_exactly_once() {
    let f = fixture();
    let client = f.client();
    f.backend
        .put_text(ACCOUNT, &bare_text(&good_claims().token()));
    let source = client.native_entitlement_source().unwrap();
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| {
                    let _ = client.status();
                    source.read()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    // A read may lose the 250 ms lock race (refused, never granted); every grant agrees.
    let revision = stored_revision(&f);
    let mut granted = 0;
    for result in results {
        match result {
            Ok(NativeCredential::Signed(value)) => {
                assert_eq!(value.revision, revision);
                granted += 1;
            }
            Err(NativeSourceError::Refused) => {}
            _ => panic!("unexpected native result"),
        }
    }
    assert!(granted >= 1, "no read upgraded the record");
    assert_eq!(signed(&source).revision, revision);
    assert_eq!(f.backend.primary_sets.load(SeqCst), 1, "exactly one write");
}

#[test]
fn import_legacy_same_item_after_auto_upgrade_is_noop() {
    let f = fixture();
    let client = f.client();
    f.backend
        .put_text(ACCOUNT, &bare_text(&good_claims().token()));
    let native = signed(&client.native_entitlement_source().unwrap());
    let stored = f.backend.text(ACCOUNT).unwrap();
    let source = LegacySource {
        store: f.store.clone(),
        account: ACCOUNT.to_string(),
    };
    let view = client.import_legacy(&source).unwrap();
    assert_eq!(view.status, ViewStatus::Active, "{view:?}");
    assert_eq!(f.backend.text(ACCOUNT).unwrap(), stored);
    assert_eq!(stored_revision(&f), native.revision);
    assert_eq!(f.backend.primary_sets.load(SeqCst), 1);
}

#[test]
fn a_native_refusal_names_its_cause_and_carries_no_secret() {
    let f = fixture();
    let client = f.client();
    let source = client.native_entitlement_source().unwrap();
    assert_eq!(client.last_native_refusal(), None);
    let mut claims = good_claims();
    claims.app = "someone-else";
    let token = claims.token();
    f.backend.put_text(ACCOUNT, "{not json");
    assert!(source.read().is_err());
    assert_eq!(client.last_native_refusal(), Some(NativeRefusal::Corrupt));
    f.backend.deny_get.store(true, SeqCst);
    assert!(source.read().is_err());
    assert_eq!(client.last_native_refusal(), Some(NativeRefusal::Store));
    f.backend.deny_get.store(false, SeqCst);
    f.leave_marker("unresolved");
    assert!(source.read().is_err());
    assert_eq!(
        client.last_native_refusal(),
        Some(NativeRefusal::Unresolved)
    );
    f.backend.remove(MARKER);
    f.backend.put_text(ACCOUNT, &bare_text(&token));
    assert!(source.read().is_err());
    let last = client.last_native_refusal().unwrap();
    let shown = format!("{last:?} {last} {}", last.as_str());
    let dir = f.dir.path().to_string_lossy().to_string();
    for secret in [
        token.as_str(),
        DEVICE,
        DEVICE_HASH,
        ACTIVATION,
        LICENSE_ID,
        dir.as_str(),
    ] {
        assert!(!shown.contains(secret), "refusal text leaks {secret}");
    }
    // A read that is not refused clears it.
    f.backend.remove(ACCOUNT);
    assert!(matches!(source.read(), Ok(NativeCredential::Absent)));
    assert_eq!(client.last_native_refusal(), None);
}

/// A leased record whose lease ended an hour ago, holding a token that still runs.
fn lapsed_lease_text() -> String {
    let mut claims = good_claims();
    claims.device = DEVICE_HASH;
    json!({
        "status": "active",
        "signed_token": claims.token(),
        "lease_id": "lease-1",
        "lease_generation": 1,
        "lease_expires_at_unix": now() - 3600,
        "lease_grace_seconds": 0,
    })
    .to_string()
}

#[test]
fn a_lapsed_lease_grants_no_engine_although_the_token_still_runs() {
    let f = fixture();
    let client = f.client();
    f.backend.put_text(ACCOUNT, &lapsed_lease_text());
    let source = client.native_entitlement_source().unwrap();
    assert!(signed(&source).lease_end.is_some_and(|end| end < now()));
    let engine = NativeEngineEntitlements::new(
        source,
        client.native_clock_store().unwrap(),
        ProcessAnchor::process(now()),
        crate::common::pubkey(),
        APP,
        LifecyclePolicy::default(),
    );
    let report = engine.current_at(now()).unwrap();
    assert_eq!(report.lifecycle, Lifecycle::Expired);
    assert!(!report.grants_access());
    assert_eq!(client.status().lifecycle, Lifecycle::Expired);
    // An engine of another version gets no token at all.
    assert!(matches!(
        client.engine_snapshot().get("licence.token"),
        Some(Entry::Absent)
    ));
}

#[test]
fn a_record_handed_to_a_token_engine_is_limited_by_its_lease() {
    let text = lapsed_lease_text();
    let cfg = EngineEntitlementsConfig::new(
        crate::common::pubkey(),
        APP,
        std::path::PathBuf::new(),
        || Ok(DEVICE_HASH.to_string()),
    )
    .with_credential_reader(move || Ok(Some(text.clone())));
    assert!(matches!(
        EngineEntitlements::new(cfg).require_pro(),
        Err(EngineEntitlementError::Invalid(VerifyError::Expired { .. }))
    ));
}

#[test]
fn a_delivered_lease_end_limits_the_snapshot_engine() {
    let mut claims = good_claims();
    claims.device = DEVICE_HASH;
    for (lease_end, grants) in [(now() + 3600, true), (now() - 1, false)] {
        let mut snapshot = Snapshot::new();
        for (name, value) in [
            ("licence.token", claims.token()),
            ("licence.device", DEVICE_HASH.to_string()),
            ("licence.clock", "fresh".to_string()),
            ("licence.lease-end", lease_end.to_string()),
        ] {
            snapshot
                .insert_present(name, Secret::from_string(value))
                .unwrap();
        }
        let cell = EngineSnapshotCell::new();
        cell.apply(snapshot).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cfg = EngineEntitlementsConfig::from_snapshot(crate::common::pubkey(), APP, &cell);
        let engine = EngineEntitlements::from_snapshot(cfg, dir.path()).unwrap();
        assert_eq!(engine.require_pro().is_ok(), grants, "{lease_end}");
    }
}

#[test]
fn an_engine_that_asks_for_the_lease_end_gets_it_and_an_older_one_does_not() {
    let f = fixture();
    let client = f.client();
    let mut claims = good_claims();
    claims.device = DEVICE_HASH;
    let end = now() + 3600;
    let mut record = json!({
        "status": "active",
        "signed_token": claims.token(),
        "lease_id": "lease-1",
        "lease_generation": 1,
        "lease_expires_at_unix": end,
        "lease_grace_seconds": 0,
    });
    let ask = |names: &[&str]| {
        let request = Message::request(7, Mode::Snapshot, names).unwrap();
        match client.answer_engine_request(&request) {
            Message::Reply { snapshot, .. } => snapshot,
            other => panic!("refused: {other:?}"),
        }
    };
    let mut with_lease = SNAPSHOT_NAMES.to_vec();
    with_lease.push(SNAPSHOT_LEASE_END);

    f.backend.put_text(ACCOUNT, &record.to_string());
    let snapshot = ask(&with_lease);
    let Some(Entry::Present(sent)) = snapshot.get(SNAPSHOT_LEASE_END) else {
        panic!("no lease end: {snapshot:?}");
    };
    assert_eq!(sent.expose_str().unwrap(), end.to_string());
    assert_eq!(snapshot.len(), 4);
    // An engine that does not know the name gets exactly the names it asked for.
    let older = ask(&SNAPSHOT_NAMES);
    assert_eq!(older.len(), 3);
    assert!(older.get(SNAPSHOT_LEASE_END).is_none());

    // A record without a lease (its token is bound to the plain device id): the licence is sent,
    // and the name is answered as absent.
    for name in [
        "lease_id",
        "lease_generation",
        "lease_expires_at_unix",
        "lease_grace_seconds",
    ] {
        record.as_object_mut().unwrap().remove(name);
    }
    claims.device = DEVICE;
    record["signed_token"] = json!(claims.token());
    f.backend.put_text(ACCOUNT, &record.to_string());
    let snapshot = ask(&with_lease);
    assert!(matches!(
        snapshot.get("licence.token"),
        Some(Entry::Present(_))
    ));
    assert!(matches!(
        snapshot.get(SNAPSHOT_LEASE_END),
        Some(Entry::Absent)
    ));
}

#[test]
fn a_record_bound_to_another_machine_does_not_show_as_licensed() {
    let f = fixture();
    let client = f.client();
    let mut claims = good_claims();
    claims.device = "another-machine";
    f.backend.put_text(
        ACCOUNT,
        &json!({
            "rkv": 1, "revision": "r1", "state": "active",
            "record": {
                "status": "active", "deviceId": "another-machine",
                "signedToken": claims.token(),
            },
        })
        .to_string(),
    );
    let view = client.status();
    assert_eq!(view.status, ViewStatus::Invalid, "{view:?}");
}

#[cfg(unix)]
#[test]
fn the_client_tightens_an_existing_licence_directory() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    std::fs::create_dir_all(f.license_dir()).unwrap();
    std::fs::set_permissions(f.license_dir(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let _client = f.client();
    let mode = std::fs::metadata(f.license_dir())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}
