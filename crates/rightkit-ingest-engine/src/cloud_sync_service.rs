//! `cloud_sync_service` (#27) — the engine-hosted iCloud sync worker: settings,
//! the single worker thread, and the user-visible state. Moved from the
//! shell's `CloudSyncHandle`; the shell now only forwards the toggle and pumps
//! the CloudKit transport (`cloud_sync_transport`).
//!
//! Sync is OFF by default (`icloud-sync.json`), the worker is a single thread
//! (one pass at a time), and a disabled sync touches no network at all.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rightkit_ingest_protocol::{
    CloudConsentChoice, CloudSyncControlOp, CloudSyncServiceState, CloudSyncServiceStatus,
};
use rightkit_sync::{ConsentChoice, PassOutcome, SyncConfig};

use crate::cloud_sync_bridge::EngineBridge;
use crate::cloud_sync_runtime::{SwitchAuth, SyncRuntime, Transport};
use crate::cloud_sync_settings::SyncSettings;
use crate::cloud_sync_transport::{ipc_transport, shared_mailbox};

#[derive(Debug, Clone, PartialEq)]
pub enum SyncState {
    Off,
    Syncing,
    Ready,
    Unavailable(String),
    /// The signed-in iCloud account changed to `to` (opaque scope) and nothing
    /// syncs until the user answers with [`CloudSyncService::grant_consent`].
    ConsentNeeded {
        to: String,
    },
}

/// The wire form of the user's answer, as the sync engine takes it.
pub fn consent_choice(choice: CloudConsentChoice) -> ConsentChoice {
    match choice {
        CloudConsentChoice::Merge => ConsentChoice::Merge,
        CloudConsentChoice::StartFresh => ConsentChoice::StartFresh,
    }
}

impl SyncState {
    /// The wire form of a state.
    pub fn to_status(&self, enabled: bool) -> CloudSyncServiceStatus {
        let (state, detail) = match self {
            SyncState::Off => (CloudSyncServiceState::Off, None),
            SyncState::Syncing => (CloudSyncServiceState::Syncing, None),
            SyncState::Ready => (CloudSyncServiceState::Ready, None),
            SyncState::Unavailable(message) => {
                (CloudSyncServiceState::Unavailable, Some(message.clone()))
            }
            SyncState::ConsentNeeded { .. } => (
                CloudSyncServiceState::ConsentNeeded,
                Some(
                    rightkit_ingest_protocol::host::host()
                        .text
                        .sync_account_changed
                        .to_string(),
                ),
            ),
        };
        CloudSyncServiceStatus {
            enabled,
            state,
            detail,
        }
    }
}

/// Prompt re-run after a pass that claimed a request or finished a job whose
/// transcript is still reaching the zone.
const FOLLOWUP_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
/// Consecutive follow-up passes allowed before falling back to the idle
/// cadence, so a transcript that never lands cannot spin the worker.
const MAX_FOLLOWUPS: u32 = 5;

/// Spawn state for the engine lifetime. Sync is a single worker thread that
/// only exists while `enabled`; the handle keeps settings + status for the
/// shell's settings toggle.
pub struct CloudSyncService {
    dir: PathBuf,
    bridge: Arc<dyn EngineBridge>,
    transport: Transport,
    inner: Arc<Shared>,
}

struct Shared {
    settings: Mutex<SyncSettings>,
    state: Mutex<SyncState>,
    /// Tells the worker to exit (set -> join).
    stop: AtomicBool,
    /// Wakes the worker early (enable, "sync now"). Replaced per worker
    /// generation: the receiver is created alongside it in `start_worker`.
    wake: Mutex<crossbeam_channel::Sender<()>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The running worker's consent gate, so turning sync off cancels an
    /// in-flight pass at its next checkpoint instead of waiting it out.
    switch: Mutex<Option<Arc<SwitchAuth>>>,
    /// The user's answer to the pending account change, with the account (`to`)
    /// the request named when the user saw it; the worker applies it before its
    /// next pass and the engine refuses it if the request has moved on.
    consent_answer: Mutex<Option<(ConsentChoice, String)>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl CloudSyncService {
    /// Read settings in `dir`; start the worker only when enabled. With a
    /// transport that cannot reach iCloud the state just reports the reason.
    pub fn start_at(dir: PathBuf, bridge: Arc<dyn EngineBridge>, transport: Transport) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let settings = SyncSettings::load(&dir);
        let (wake_tx, _) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared {
            state: Mutex::new(if settings.enabled {
                SyncState::Ready
            } else {
                SyncState::Off
            }),
            settings: Mutex::new(settings),
            stop: AtomicBool::new(false),
            wake: Mutex::new(wake_tx),
            worker: Mutex::new(None),
            switch: Mutex::new(None),
            consent_answer: Mutex::new(None),
        });
        let service = Self {
            dir,
            bridge,
            transport,
            inner: shared,
        };
        if service.is_enabled() {
            service.start_worker();
        }
        service
    }

    pub fn is_enabled(&self) -> bool {
        lock(&self.inner.settings).enabled
    }

    pub fn state(&self) -> SyncState {
        lock(&self.inner.state).clone()
    }

    pub fn status(&self) -> CloudSyncServiceStatus {
        self.state().to_status(self.is_enabled())
    }

    /// Flip the toggle: persist, then start/stop the worker. Off is a hard
    /// fence: the thread exits and nothing touches iCloud.
    pub fn set_enabled(&self, enabled: bool) {
        {
            let mut settings = lock(&self.inner.settings);
            if settings.enabled == enabled {
                return;
            }
            settings.enabled = enabled;
            settings.save(&self.dir);
        }
        if enabled {
            self.start_worker();
        } else {
            self.shutdown_worker();
            *lock(&self.inner.state) = SyncState::Off;
        }
    }

    /// Nudge the worker out of its poll sleep ("sync now").
    pub fn sync_now(&self) {
        let _ = lock(&self.inner.wake).try_send(());
    }

    /// Answer the pending account change (state `ConsentNeeded`): `Merge`
    /// publishes this Mac's transcripts into the new account, `StartFresh` keeps
    /// every transcript that exists now on this Mac only (the engine withholds
    /// each local id at consent time). Ignored when no change is pending. The
    /// worker applies it on its own thread and runs a pass right away.
    pub fn grant_consent(&self, choice: CloudConsentChoice) {
        let SyncState::ConsentNeeded { to } = self.state() else {
            return;
        };
        *lock(&self.inner.consent_answer) = Some((consent_choice(choice), to));
        // Answered: the prompt must not show again while the worker applies it.
        *lock(&self.inner.state) = SyncState::Syncing;
        let _ = lock(&self.inner.wake).try_send(());
    }

    fn start_worker(&self) {
        let mut worker_slot = lock(&self.inner.worker);
        if worker_slot.is_some() {
            return;
        }
        // A transport that served an earlier worker had its consent gate
        // closed when that worker stopped.
        self.transport.auth.set_enabled(true);
        // An answer given to an earlier worker is not this worker's to apply.
        *lock(&self.inner.consent_answer) = None;
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        *lock(&self.inner.wake) = wake_tx;
        *lock(&self.inner.switch) = Some(self.transport.auth.clone());
        let shared = self.inner.clone();
        let dir = self.dir.clone();
        let bridge = self.bridge.clone();
        let transport = self.transport.clone();
        let join = std::thread::Builder::new()
            .name("ingest-cloud-sync".into())
            .spawn(move || worker_loop(shared, dir, bridge, transport, wake_rx));
        match join {
            Ok(join) => *worker_slot = Some(join),
            Err(e) => {
                tracing::warn!(target: "rightkit_ingest_engine::cloud_sync", error = %e, "sync worker failed to spawn");
            }
        }
    }

    fn shutdown_worker(&self) {
        let switch = lock(&self.inner.switch).take();
        if let Some(switch) = switch {
            switch.set_enabled(false);
        }
        self.inner.stop.store(true, Ordering::SeqCst);
        let _ = lock(&self.inner.wake).try_send(());
        // Join with no lock held: the worker (and a status read) take them.
        let join = lock(&self.inner.worker).take();
        if let Some(join) = join {
            let _ = join.join();
        }
        self.inner.stop.store(false, Ordering::SeqCst);
    }
}

impl Drop for CloudSyncService {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

/// Seconds to wait after a pass that left nothing scheduled: the engine's own
/// pending-work floor, used as the idle cadence (the phone's status text
/// updates per pass, so this is the visible "QUEUED ON MAC" freshness).
fn idle_poll_secs() -> f64 {
    SyncConfig::default().backoff.pending_floor_secs
}

fn bounded_delay(secs: Option<f64>) -> std::time::Duration {
    let secs = secs
        .filter(|s| s.is_finite())
        .map(|s| s.max(1.0))
        .unwrap_or_else(idle_poll_secs);
    std::time::Duration::from_secs_f64(secs)
}

/// One worker, one pass at a time. Retry timing after failures is the
/// engine's (`BackoffPolicy`: 15 s base, 900 s cap, server hints honoured);
/// the engine ledger persists it, so a relaunch cannot hammer a throttled zone.
fn worker_loop(
    shared: Arc<Shared>,
    dir: PathBuf,
    bridge: Arc<dyn EngineBridge>,
    transport: Transport,
    wake_rx: crossbeam_channel::Receiver<()>,
) {
    let settings = lock(&shared.settings).clone();
    let backoff = SyncConfig::default().backoff;
    let mut runtime: Option<SyncRuntime> = None;
    let mut build_failures: u32 = 0;
    let mut followups: u32 = 0;

    while !shared.stop.load(Ordering::SeqCst) {
        if runtime.is_none() {
            match SyncRuntime::new(&dir, bridge.clone(), &transport, &settings) {
                Ok(built) => {
                    runtime = Some(built);
                    build_failures = 0;
                }
                Err(message) => {
                    build_failures = build_failures.saturating_add(1);
                    tracing::warn!(target: "rightkit_ingest_engine::cloud_sync", error = %message, "sync engine could not start");
                    *lock(&shared.state) = SyncState::Unavailable(message);
                    let delay = bounded_delay(Some(backoff.delay_secs(build_failures, None)));
                    let _ = wake_rx.recv_timeout(delay);
                    continue;
                }
            }
        }
        let Some(rt) = runtime.as_mut() else { continue };

        let answer = lock(&shared.consent_answer).take();
        if let Some((choice, to)) = answer {
            match rt.grant_consent(&to, choice) {
                Ok(()) => {
                    tracing::info!(target: "rightkit_ingest_engine::cloud_sync", ?choice, "account change answered")
                }
                // Stale or refused: the pass below raises the current request again.
                Err(message) => {
                    tracing::warn!(target: "rightkit_ingest_engine::cloud_sync", error = %message, "account change answer not applied")
                }
            }
        }

        let previous = lock(&shared.state).clone();
        // A pause waiting on the user stays shown as such between idle passes.
        if !matches!(previous, SyncState::ConsentNeeded { .. }) {
            *lock(&shared.state) = SyncState::Syncing;
        }
        let report = rt.run_pass();
        let mut ready = false;
        let state = match &report.outcome {
            PassOutcome::Synced => {
                ready = true;
                SyncState::Ready
            }
            PassOutcome::Pending(why) => {
                tracing::info!(target: "rightkit_ingest_engine::cloud_sync", pending = %why, "sync pass left queued work");
                ready = true;
                SyncState::Ready
            }
            // Inside a backoff window nothing was attempted: keep what the
            // failed pass reported.
            PassOutcome::Deferred { .. } => match previous {
                SyncState::Syncing | SyncState::Off => SyncState::Ready,
                other => other,
            },
            PassOutcome::Unavailable(message) => SyncState::Unavailable(message.clone()),
            PassOutcome::Failed(message) => {
                tracing::warn!(target: "rightkit_ingest_engine::cloud_sync", error = %message, "sync pass failed");
                SyncState::Unavailable(message.clone())
            }
            PassOutcome::Disabled => SyncState::Off,
            PassOutcome::Cancelled => SyncState::Ready,
            // The account scope changed: nothing syncs until the user chooses merge or start fresh.
            PassOutcome::ConsentRequired(request) => SyncState::ConsentNeeded {
                to: request.to.clone(),
            },
        };
        *lock(&shared.state) = state;

        let mut delay = match report.outcome {
            PassOutcome::Cancelled => bounded_delay(Some(1.0)),
            _ => bounded_delay(report.retry_after_secs),
        };
        if ready && rt.take_followup() && followups < MAX_FOLLOWUPS {
            followups += 1;
            delay = FOLLOWUP_DELAY;
        } else {
            followups = 0;
        }
        // Sleep until the next pass, a wake nudge, or shutdown.
        let _ = wake_rx.recv_timeout(delay);
    }
    drop(runtime);
    (transport.stop)();
}

/// The one service of this engine process.
static SERVICE: Mutex<Option<Arc<CloudSyncService>>> = Mutex::new(None);

/// Serve one `CloudSyncControl` request against the engine's service, creating
/// it from `dir` on first use. `make` builds the bridge and transport and runs
/// only then. The service handle is cloned out of the slot before it is used,
/// so a slow toggle (joining the worker, which may be waiting on the shell's
/// transport pump) never blocks another control request.
pub fn control(
    dir: &Path,
    op: CloudSyncControlOp,
    make: impl FnOnce() -> Arc<dyn EngineBridge>,
) -> CloudSyncServiceStatus {
    control_in(&SERVICE, dir, op, || {
        (make(), ipc_transport(shared_mailbox().clone()))
    })
}

fn control_in(
    slot: &Mutex<Option<Arc<CloudSyncService>>>,
    dir: &Path,
    op: CloudSyncControlOp,
    make: impl FnOnce() -> (Arc<dyn EngineBridge>, Transport),
) -> CloudSyncServiceStatus {
    let service = {
        let mut slot = lock(slot);
        match slot.as_ref() {
            Some(service) => service.clone(),
            None => {
                let (bridge, transport) = make();
                let service = Arc::new(CloudSyncService::start_at(
                    dir.to_path_buf(),
                    bridge,
                    transport,
                ));
                *slot = Some(service.clone());
                service
            }
        }
    };
    match op {
        CloudSyncControlOp::Start | CloudSyncControlOp::Status => {}
        CloudSyncControlOp::SetEnabled { enabled } => service.set_enabled(enabled),
        CloudSyncControlOp::SyncNow => service.sync_now(),
        CloudSyncControlOp::GrantConsent { choice } => service.grant_consent(choice),
    }
    service.status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_bridge::FakeBridge;
    use crate::test_host::install_test_host;
    use crate::test_zone::TestZone;
    use rightkit_sync::{AuthProvider, SyncResult};
    use std::time::{Duration, Instant};

    /// An auth whose signed-in account is switched by the test.
    struct Account(Arc<AtomicBool>);

    impl AuthProvider for Account {
        fn availability(&self) -> SyncResult<()> {
            Ok(())
        }

        fn account_scope(&self) -> Option<String> {
            Some(
                if self.0.load(Ordering::SeqCst) {
                    "scope-B"
                } else {
                    "scope-A"
                }
                .to_string(),
            )
        }
    }

    /// The transport of a zone that answers every call, as iCloud would.
    fn zone_transport(zone: &TestZone) -> Transport {
        Transport::new(
            Arc::new(zone.clone()),
            Arc::new(rightkit_sync::AlwaysAvailable),
            Arc::new(|| {}),
        )
    }

    /// A service signed in to account A with one Mac row already published,
    /// then switched to account B: returns once it is waiting for the answer.
    /// The folder comes first so that a caller's bindings drop the service before the folder:
    /// a running pass would otherwise recreate the folder after it was removed.
    fn service_waiting_on_consent() -> (
        tempfile::TempDir,
        CloudSyncService,
        TestZone,
        Arc<FakeBridge>,
    ) {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        enabled_settings(dir.path());
        let zone = TestZone::default();
        let on_b = Arc::new(AtomicBool::new(false));
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("row-1", "made under A");
        let transport = Transport::new(
            Arc::new(zone.clone()),
            Arc::new(Account(on_b.clone())),
            Arc::new(|| {}),
        );
        let service =
            CloudSyncService::start_at(dir.path().to_path_buf(), bridge.clone(), transport);
        wait_until("row 1 published under A", || {
            zone.record("mac-row-1").is_some()
        });
        wait_until("a ready state", || service.state() == SyncState::Ready);
        on_b.store(true, Ordering::SeqCst);
        bridge.add_row("row-2", "made before the switch was noticed");
        service.sync_now();
        wait_until("the consent pause", || {
            matches!(service.state(), SyncState::ConsentNeeded { .. })
        });
        (dir, service, zone, bridge)
    }

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn enabled_settings(dir: &Path) {
        install_test_host();
        let mut settings = SyncSettings::load(dir);
        settings.enabled = true;
        settings.save(dir);
    }

    #[test]
    fn states_map_to_the_wire_status() {
        assert_eq!(
            SyncState::Off.to_status(false),
            CloudSyncServiceStatus {
                enabled: false,
                state: CloudSyncServiceState::Off,
                detail: None
            }
        );
        assert_eq!(
            SyncState::Syncing.to_status(true).state,
            CloudSyncServiceState::Syncing
        );
        assert_eq!(
            SyncState::Ready.to_status(true).state,
            CloudSyncServiceState::Ready
        );
        let unavailable = SyncState::Unavailable("sign in".into()).to_status(true);
        assert_eq!(unavailable.state, CloudSyncServiceState::Unavailable);
        assert_eq!(unavailable.detail.as_deref(), Some("sign in"));
    }

    #[test]
    fn the_consent_pause_maps_to_its_own_wire_state() {
        install_test_host();
        let status = SyncState::ConsentNeeded {
            to: "scope-B".into(),
        }
        .to_status(true);
        assert_eq!(status.state, CloudSyncServiceState::ConsentNeeded);
        assert!(status.enabled);
        assert!(
            !status.detail.unwrap_or_default().contains("scope-B"),
            "the opaque scope is not shown"
        );
        assert_eq!(
            consent_choice(CloudConsentChoice::Merge),
            ConsentChoice::Merge
        );
        assert_eq!(
            consent_choice(CloudConsentChoice::StartFresh),
            ConsentChoice::StartFresh
        );
    }

    #[test]
    fn a_new_account_uploads_nothing_until_the_user_answers() {
        let (_dir, service, zone, bridge) = service_waiting_on_consent();
        let records_before = zone.record_count();
        assert!(zone.record("mac-row-2").is_none());
        service.sync_now();
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            matches!(service.state(), SyncState::ConsentNeeded { .. }),
            "still waiting"
        );
        assert_eq!(
            zone.record_count(),
            records_before,
            "nothing was written while waiting"
        );
        assert!(zone.record("mac-row-2").is_none());
        assert!(
            bridge.row_ids().contains(&"row-2".to_string()),
            "nothing local is touched"
        );
        assert_eq!(service.status().state, CloudSyncServiceState::ConsentNeeded);
    }

    #[test]
    fn merge_publishes_the_mac_history_into_the_new_account() {
        let (_dir, service, zone, _bridge) = service_waiting_on_consent();
        service.grant_consent(CloudConsentChoice::Merge);
        wait_until("row 2 published after merging", || {
            zone.record("mac-row-2").is_some()
        });
        wait_until("a ready state", || service.state() == SyncState::Ready);
    }

    #[test]
    fn start_fresh_withholds_every_row_that_exists_at_consent_time() {
        let (_dir, service, zone, bridge) = service_waiting_on_consent();
        service.grant_consent(CloudConsentChoice::StartFresh);
        wait_until("a ready state", || service.state() == SyncState::Ready);
        service.sync_now();
        bridge.add_row("row-3", "made after consent");
        service.sync_now();
        wait_until("the row made after consent", || {
            zone.record("mac-row-3").is_some()
        });
        assert!(
            zone.record("mac-row-2").is_none(),
            "a row from before consent never uploads"
        );
        assert!(
            bridge.row_ids().contains(&"row-2".to_string()),
            "and stays on this Mac"
        );
    }

    #[test]
    fn an_answer_with_nothing_pending_is_ignored() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let service = CloudSyncService::start_at(
            dir.path().to_path_buf(),
            Arc::new(FakeBridge::default()),
            zone_transport(&TestZone::default()),
        );
        service.grant_consent(CloudConsentChoice::Merge);
        assert_eq!(service.state(), SyncState::Off);
        assert!(lock(&service.inner.consent_answer).is_none());
    }

    #[test]
    fn idle_cadence_is_bounded_and_never_spins() {
        assert!(bounded_delay(None) >= Duration::from_secs(1));
        assert_eq!(bounded_delay(Some(0.0)), Duration::from_secs(1));
        assert_eq!(bounded_delay(Some(f64::NAN)), bounded_delay(None));
        assert_eq!(bounded_delay(Some(30.0)), Duration::from_secs(30));
    }

    #[test]
    fn a_fresh_service_is_off_and_starts_no_worker() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let zone = TestZone::default();
        let service = CloudSyncService::start_at(
            dir.path().to_path_buf(),
            Arc::new(FakeBridge::default()),
            zone_transport(&zone),
        );
        assert!(!service.is_enabled());
        assert_eq!(service.state(), SyncState::Off);
        assert!(lock(&service.inner.worker).is_none());
        assert_eq!(zone.record_count(), 0, "a disabled sync writes nothing");
    }

    #[test]
    fn enabling_publishes_the_mac_history_and_disabling_stops_the_worker() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("row-1", "hello");
        let service = CloudSyncService::start_at(
            dir.path().to_path_buf(),
            bridge.clone(),
            zone_transport(&zone),
        );
        service.set_enabled(true);
        assert!(service.is_enabled());
        wait_until("the Mac row to be published", || {
            zone.record("mac-row-1").is_some()
        });
        wait_until("a ready state", || service.state() == SyncState::Ready);
        assert!(
            SyncSettings::load(dir.path()).enabled,
            "the toggle is persisted"
        );

        service.set_enabled(false);
        assert_eq!(service.state(), SyncState::Off);
        assert!(
            lock(&service.inner.worker).is_none(),
            "off joins the worker"
        );

        // Turning it back on reuses the transport, whose consent gate was
        // closed by the stop.
        bridge.add_row("row-2", "again");
        service.set_enabled(true);
        wait_until("the second row after re-enabling", || {
            zone.record("mac-row-2").is_some()
        });
    }

    #[test]
    fn an_enabled_setting_starts_the_worker_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        enabled_settings(dir.path());
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("row-1", "hello");
        let _service =
            CloudSyncService::start_at(dir.path().to_path_buf(), bridge, zone_transport(&zone));
        wait_until("the Mac row to be published", || {
            zone.record("mac-row-1").is_some()
        });
    }

    #[test]
    fn an_unavailable_transport_reports_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        enabled_settings(dir.path());
        let service = CloudSyncService::start_at(
            dir.path().to_path_buf(),
            Arc::new(FakeBridge::default()),
            Transport::unavailable("iCloud sync needs a CloudKit-enabled build"),
        );
        wait_until("the unavailable state", || {
            matches!(service.state(), SyncState::Unavailable(_))
        });
        assert_eq!(
            service.status().detail.as_deref(),
            Some("iCloud sync needs a CloudKit-enabled build")
        );
    }

    #[test]
    fn control_creates_the_service_once_and_drives_it() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let slot: Mutex<Option<Arc<CloudSyncService>>> = Mutex::new(None);
        let zone = TestZone::default();
        let bridge = Arc::new(FakeBridge::default());
        bridge.add_row("row-1", "hello");
        let mut built = 0;
        let mut run = |op| {
            control_in(&slot, dir.path(), op, || {
                built += 1;
                (
                    bridge.clone() as Arc<dyn EngineBridge>,
                    zone_transport(&zone),
                )
            })
        };

        let status = run(CloudSyncControlOp::Start);
        assert_eq!(
            status,
            CloudSyncServiceStatus {
                enabled: false,
                state: CloudSyncServiceState::Off,
                detail: None
            }
        );

        let status = run(CloudSyncControlOp::SetEnabled { enabled: true });
        assert!(status.enabled);
        wait_until("the Mac row to be published", || {
            zone.record("mac-row-1").is_some()
        });
        run(CloudSyncControlOp::SyncNow);
        assert!(run(CloudSyncControlOp::Status).enabled);

        let status = run(CloudSyncControlOp::SetEnabled { enabled: false });
        assert_eq!(status.state, CloudSyncServiceState::Off);
        assert!(!status.enabled);
        assert_eq!(built, 1, "the bridge and transport are built once");
    }
}
