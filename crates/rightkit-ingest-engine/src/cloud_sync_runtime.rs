//! `cloud_sync_runtime` — wires the app's mapper, local store and hooks
//! into one `rightkit-sync` engine, and defines the [`Transport`] seam (zone
//! backend + account auth) that is the only thing that differs between the
//! CloudKit helper and an unavailable build.
//!
//! In production the [`Transport`] is the engine's IPC transport
//! (`cloud_sync_transport`), whose CloudKit calls the shell's `cloudkit.rs`
//! makes in the app process.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rightkit_sync::{
    AuthProvider, Backend, ChangePage, Clock, ConsentChoice, ConsentRequest, FileStorage, Ledger,
    PassReport, RawRecord, RecordOutcome, SavePolicy, SyncConfig, SyncEngine, SyncEngineBuilder,
    SyncError, SyncObserver, SyncResult, SystemClock,
};

use crate::cloud_sync_bridge::EngineBridge;
use crate::cloud_sync_hooks::RequestHooks;
use crate::cloud_sync_mapper::{EngineLocalStore, ImportedIds, PublishedView, TranscriptMapper};
use crate::cloud_sync_settings::{SyncSettings, ENGINE_LEDGER_FILE_NAME};

/// The user's consent gate in front of the account auth. Sync "off" must mean
/// no worker and no network: flipping this to `false` makes the engine report
/// `Cancelled` at its next checkpoint (it re-checks `enabled()` before every
/// I/O step), and the worker is joined right after.
pub struct SwitchAuth {
    inner: Arc<dyn AuthProvider>,
    on: AtomicBool,
}

impl SwitchAuth {
    pub fn new(inner: Arc<dyn AuthProvider>) -> Self {
        Self {
            inner,
            on: AtomicBool::new(true),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.on.store(enabled, Ordering::SeqCst);
    }
}

impl AuthProvider for SwitchAuth {
    fn enabled(&self) -> bool {
        self.on.load(Ordering::SeqCst) && self.inner.enabled()
    }

    fn availability(&self) -> SyncResult<()> {
        self.inner.availability()
    }

    fn generation(&self) -> u64 {
        self.inner.generation()
    }

    fn account_scope(&self) -> Option<String> {
        self.inner.account_scope()
    }
}

/// Zone backend + account auth + a hook that releases the transport
/// (kills the helper process) when the worker stops.
#[derive(Clone)]
pub struct Transport {
    pub backend: Arc<dyn Backend>,
    pub auth: Arc<SwitchAuth>,
    pub stop: Arc<dyn Fn() + Send + Sync>,
}

impl Transport {
    pub fn new(
        backend: Arc<dyn Backend>,
        auth: Arc<dyn AuthProvider>,
        stop: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            backend,
            auth: Arc::new(SwitchAuth::new(auth)),
            stop,
        }
    }

    /// A transport that never reaches iCloud and reports `reason` as the
    /// user-facing unavailability message.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self::new(
            Arc::new(UnavailableBackend {
                reason: reason.clone(),
            }),
            Arc::new(UnavailableAuth { reason }),
            Arc::new(|| {}),
        )
    }
}

struct UnavailableAuth {
    reason: String,
}

impl AuthProvider for UnavailableAuth {
    fn availability(&self) -> SyncResult<()> {
        Err(SyncError::Unavailable(self.reason.clone()))
    }
}

struct UnavailableBackend {
    reason: String,
}

impl UnavailableBackend {
    fn err<T>(&self) -> SyncResult<T> {
        Err(SyncError::Unavailable(self.reason.clone()))
    }
}

impl Backend for UnavailableBackend {
    fn prepare(&self) -> SyncResult<()> {
        self.err()
    }

    fn fetch_changes(&self, _since: Option<&[u8]>) -> SyncResult<ChangePage> {
        self.err()
    }

    fn fetch_record(&self, _record_name: &str) -> SyncResult<Option<RawRecord>> {
        self.err()
    }

    fn save_records(
        &self,
        _records: &[RawRecord],
        _policy: SavePolicy,
    ) -> SyncResult<Vec<RecordOutcome>> {
        self.err()
    }
}

/// Engine diagnostics -> `tracing`. When bound to a [`PublishedView`] it also
/// drops that view on the events where the engine forgets what the zone holds
/// (zone loss, account switch or consent to one, unscoped/recovered ledger), so a stale "already
/// published" belief can never skip reading a body that must be published.
pub struct TracingObserver {
    published: Option<Arc<PublishedView>>,
}

impl TracingObserver {
    pub fn plain() -> Self {
        Self { published: None }
    }

    pub fn tracking(published: Arc<PublishedView>) -> Self {
        Self {
            published: Some(published),
        }
    }
}

impl SyncObserver for TracingObserver {
    fn event(&self, name: &'static str, detail: &str) {
        if matches!(
            name,
            "zone_recreated" | "account_switched" | "consent_granted" | "ledger_recovered"
        ) {
            if let Some(published) = &self.published {
                published.clear();
            }
        }
        tracing::info!(target: "rightkit_ingest_engine::cloud_sync", event = name, detail = detail, "sync event");
    }
}

/// One engine, bound to the desktop engine bridge and a transport. Only ever
/// driven from the single worker thread.
pub struct SyncRuntime {
    engine: SyncEngine<TranscriptMapper>,
    published: Arc<PublishedView>,
    followup: Arc<AtomicBool>,
}

impl SyncRuntime {
    pub fn new(
        dir: &Path,
        bridge: Arc<dyn EngineBridge>,
        transport: &Transport,
        settings: &SyncSettings,
    ) -> Result<Self, String> {
        Self::with_clock(dir, bridge, transport, settings, Arc::new(SystemClock))
    }

    /// As [`SyncRuntime::new`] with an injected clock, so tests can step through
    /// the engine's backoff and pending-work windows deterministically.
    pub fn with_clock(
        dir: &Path,
        bridge: Arc<dyn EngineBridge>,
        transport: &Transport,
        settings: &SyncSettings,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, String> {
        let published = Arc::new(PublishedView::default());
        let imported = Arc::new(ImportedIds::open(dir));
        let local = Arc::new(EngineLocalStore::new(
            bridge.clone(),
            imported,
            published.clone(),
            transport.auth.clone(),
            settings.device_id.clone(),
        ));
        let followup = Arc::new(AtomicBool::new(false));
        let hooks = Arc::new(RequestHooks::new(
            bridge.clone(),
            transport.backend.clone(),
            settings.device_id.clone(),
            settings.device_name.clone(),
            followup.clone(),
        ));
        let config = SyncConfig {
            // A published row that vanished from desktop history was deleted
            // here: write its tombstone (the iPhone passes explicit deletes).
            infer_local_deletions: true,
            // A different signed-in iCloud account pauses sync until the user
            // answers (`SyncRuntime::grant_consent`); nothing of this Mac's
            // history reaches the new account on a guess.
            require_consent_on_scope_change: true,
            ..SyncConfig::default()
        };
        let engine = SyncEngineBuilder::new(
            Arc::new(TranscriptMapper),
            transport.backend.clone(),
            local,
            Box::new(FileStorage::new(dir.join(ENGINE_LEDGER_FILE_NAME))),
        )
        .auth(transport.auth.clone())
        .clock(clock)
        .observer(Arc::new(TracingObserver::tracking(published.clone())))
        .hooks(hooks)
        .config(config)
        .build()
        .map_err(|e| format!("sync ledger could not be opened: {e}"))?;
        published.replace(engine.ledger().remote_versions.keys().cloned());
        Ok(Self {
            engine,
            published,
            followup,
        })
    }

    pub fn run_pass(&mut self) -> PassReport {
        let report = self.engine.run_pass();
        self.published
            .replace(self.engine.ledger().remote_versions.keys().cloned());
        report
    }

    /// The account change awaiting the user's answer, if any. Durable: it is
    /// raised again after a restart until answered.
    pub fn consent_request(&self) -> Option<ConsentRequest> {
        self.engine.consent_request()
    }

    /// Record the user's answer for the pending account change `to`. The engine
    /// refuses an answer that names another account than the pending one or
    /// that the signed-in account has since moved past.
    ///
    /// `StartFresh` withholds every local id the engine lists at this moment
    /// from the new account for good (`Ledger::withheld`): only rows made or
    /// received afterwards sync. A row the history could not read at that
    /// moment is not listed, so it is not withheld.
    pub fn grant_consent(&mut self, to: &str, choice: ConsentChoice) -> Result<(), String> {
        self.engine
            .grant_consent(to, choice)
            .map_err(|e| format!("sync consent could not be recorded: {e}"))?;
        // The ledger was reset: nothing is known to be in the new account's zone.
        self.published
            .replace(self.engine.ledger().remote_versions.keys().cloned());
        Ok(())
    }

    pub fn ledger(&self) -> &Ledger {
        self.engine.ledger()
    }

    /// True once when a finished phone-queued job is waiting for its
    /// transcript to reach the zone (see `hooks` module docs).
    pub fn take_followup(&self) -> bool {
        self.followup.swap(false, Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_sync_schema::{record_type, TranscriptPayload};
    use crate::test_bridge::FakeBridge;
    use crate::test_host::install_test_host;
    use crate::test_zone::TestZone;
    use rightkit_sync::{read_tombstone, AlwaysAvailable, PassOutcome};

    fn settings() -> SyncSettings {
        SyncSettings {
            enabled: true,
            device_id: "mac1".into(),
            device_name: "Studio".into(),
        }
    }

    /// The transport of a zone that answers every call, as iCloud would.
    fn zone_transport(zone: &TestZone) -> Transport {
        Transport::new(
            Arc::new(zone.clone()),
            Arc::new(AlwaysAvailable),
            Arc::new(|| {}),
        )
    }

    fn phone_transcript(id: &str) -> RawRecord {
        let payload = TranscriptPayload {
            id: id.to_string(),
            title: Some("From the phone".into()),
            text: "spoken words".into(),
            markdown: None,
            timed_json: None,
            source: "https://example.com".into(),
            kind: Some("article".into()),
            duration_s: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            origin_device_id: "phone".into(),
            request_id: None,
        };
        let mut record = RawRecord::new(record_type::TRANSCRIPT, id);
        payload.apply_to(&mut record);
        record
    }

    #[test]
    fn the_consent_gate_switches_the_inner_auth_off_without_touching_it() {
        let gate = SwitchAuth::new(Arc::new(AlwaysAvailable));
        assert!(gate.enabled());
        assert_eq!(gate.availability(), Ok(()));
        gate.set_enabled(false);
        assert!(!gate.enabled());
        assert_eq!(
            gate.availability(),
            Ok(()),
            "availability is the inner auth's"
        );
        gate.set_enabled(true);
        assert!(gate.enabled());
    }

    #[test]
    fn an_unavailable_transport_fails_every_call_with_the_reason() {
        let transport = Transport::unavailable("no CloudKit here");
        let reason = SyncError::Unavailable("no CloudKit here".to_string());
        assert_eq!(transport.auth.availability(), Err(reason.clone()));
        assert_eq!(transport.backend.prepare(), Err(reason.clone()));
        assert!(matches!(transport.backend.fetch_changes(None), Err(e) if e == reason));
        assert!(matches!(transport.backend.fetch_record("x"), Err(e) if e == reason));
        assert!(matches!(
            transport.backend.save_records(&[], SavePolicy::Overwrite),
            Err(e) if e == reason
        ));
    }

    #[test]
    fn the_observer_forgets_published_ids_only_when_the_engine_forgets_the_zone() {
        let view = Arc::new(PublishedView::default());
        let observer = TracingObserver::tracking(view.clone());
        for forgetting in [
            "zone_recreated",
            "account_switched",
            "consent_granted",
            "ledger_recovered",
        ] {
            view.replace(["a".to_string()]);
            observer.event(forgetting, "");
            assert!(!view.contains("a"), "{forgetting} must clear the view");
        }
        view.replace(["a".to_string()]);
        observer.event("pass_started", "");
        assert!(view.contains("a"), "other events leave it alone");
        TracingObserver::plain().event("zone_recreated", "no view bound");
    }

    #[test]
    fn a_pass_publishes_mac_history_announces_the_device_and_imports_the_phones_transcripts() {
        let dir = tempfile::tempdir().unwrap();
        install_test_host();
        let zone = TestZone::default();
        zone.seed(phone_transcript("phone-1"));
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "mac words");
        let transport = zone_transport(&zone);
        let mut runtime =
            SyncRuntime::new(dir.path(), bridge.clone(), &transport, &settings()).unwrap();

        let report = runtime.run_pass();
        assert_eq!(report.outcome, PassOutcome::Synced, "{report:?}");
        assert!(zone.record("mac-r1").is_some(), "the Mac row is published");
        assert!(
            zone.record("device-mac1").is_some(),
            "the device is announced"
        );
        let imported = bridge.imported();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].item_id, "phone-1");
        assert_eq!(imported[0].text, "spoken words");
        assert!(runtime.ledger().remote_versions.contains_key("mac-r1"));
    }

    #[test]
    fn a_row_deleted_on_the_mac_becomes_a_tombstone_in_the_zone() {
        let dir = tempfile::tempdir().unwrap();
        install_test_host();
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "mac words");
        bridge.add_row("r2", "a row that stays");
        let transport = zone_transport(&zone);
        let mut runtime =
            SyncRuntime::new(dir.path(), bridge.clone(), &transport, &settings()).unwrap();
        assert_eq!(runtime.run_pass().outcome, PassOutcome::Synced);

        bridge.remove_row("r1");
        let report = runtime.run_pass();
        assert_eq!(report.outcome, PassOutcome::Synced, "{report:?}");
        let record = zone.record("mac-r1").expect("tombstone record");
        assert_eq!(
            read_tombstone(&record).map(|(id, _)| id),
            Some("mac-r1".to_string())
        );
    }

    #[test]
    fn a_published_row_is_not_rewritten_on_the_next_pass() {
        let dir = tempfile::tempdir().unwrap();
        install_test_host();
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "mac words");
        let transport = zone_transport(&zone);
        let mut runtime = SyncRuntime::new(dir.path(), bridge, &transport, &settings()).unwrap();
        assert_eq!(runtime.run_pass().outcome, PassOutcome::Synced);
        // A rewrite can keep the same fields and still change the zone's version tag, so both
        // are compared: an identical rewrite must fail this test.
        let stored = |zone: &TestZone| {
            zone.record("mac-r1")
                .map(|r| (r.fields.clone(), r.change_tag.clone()))
        };
        let after_first = stored(&zone);
        assert!(after_first.is_some(), "the row was published");
        assert_eq!(runtime.run_pass().outcome, PassOutcome::Synced);
        assert_eq!(stored(&zone), after_first);
    }

    #[test]
    fn a_switched_off_consent_gate_stops_the_pass_and_the_zone_gets_nothing() {
        let dir = tempfile::tempdir().unwrap();
        install_test_host();
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "mac words");
        let transport = zone_transport(&zone);
        transport.auth.set_enabled(false);
        let mut runtime = SyncRuntime::new(dir.path(), bridge, &transport, &settings()).unwrap();
        let report = runtime.run_pass();
        assert_eq!(report.outcome, PassOutcome::Disabled);
        assert_eq!(zone.record_count(), 0);
    }

    #[test]
    fn a_failed_history_read_fails_the_pass_and_infers_no_deletions() {
        let dir = tempfile::tempdir().unwrap();
        install_test_host();
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "mac words");
        let transport = zone_transport(&zone);
        let mut runtime =
            SyncRuntime::new(dir.path(), bridge.clone(), &transport, &settings()).unwrap();
        assert_eq!(runtime.run_pass().outcome, PassOutcome::Synced);

        bridge.fail_history_with("db busy");
        let report = runtime.run_pass();
        assert!(!matches!(report.outcome, PassOutcome::Synced), "{report:?}");
        let record = zone.record("mac-r1").expect("record still there");
        assert!(
            read_tombstone(&record).is_none(),
            "a short history read must not delete anything"
        );
    }

    #[test]
    fn the_engine_ledger_survives_a_relaunch() {
        let dir = tempfile::tempdir().unwrap();
        install_test_host();
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("r1", "mac words");
        let transport = zone_transport(&zone);
        {
            let mut runtime =
                SyncRuntime::new(dir.path(), bridge.clone(), &transport, &settings()).unwrap();
            assert_eq!(runtime.run_pass().outcome, PassOutcome::Synced);
        }
        assert!(dir.path().join(ENGINE_LEDGER_FILE_NAME).is_file());
        let relaunched = SyncRuntime::new(dir.path(), bridge, &transport, &settings()).unwrap();
        assert!(relaunched.ledger().remote_versions.contains_key("mac-r1"));
    }

    fn quiet_runtime(dir: &Path) -> Result<SyncRuntime, String> {
        install_test_host();
        let transport = zone_transport(&TestZone::default());
        SyncRuntime::new(
            dir,
            Arc::new(FakeBridge::default()),
            &transport,
            &settings(),
        )
    }

    #[test]
    fn answering_with_nothing_pending_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut runtime = quiet_runtime(dir.path()).unwrap();
        assert!(runtime.consent_request().is_none());
        assert!(runtime.grant_consent("B", ConsentChoice::Merge).is_err());
    }
}
