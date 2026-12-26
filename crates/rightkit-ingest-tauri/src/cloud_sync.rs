//! `cloud_sync` — the shell side of WS-12 "CloudKit phone-to-Mac queue" (#27).
//!
//! The iPhone writes `QueueRequest` records into the user's private CloudKit
//! zone (the app's sync zone); the Mac claims them into the desktop queue,
//! reports status back onto the same record, and publishes the finished
//! `Transcript`. All of that runs in the ENGINE now, on `rightkit-sync`:
//! `rightkit_ingest_engine::{cloud_sync_schema, cloud_sync_mapper, cloud_sync_hooks,
//! cloud_sync_runtime, cloud_sync_service, cloud_sync_settings}`.
//!
//! What stays here is what needs the app process:
//!
//! * `cloudkit` — the macOS CloudKit transport: `CloudKitHelper` over the signed
//!   `rightkit-cloudkit-helper`; `Unavailable` when it is not shipped.
//! * [`transport`] — runs the CloudKit calls the engine's worker asks for.
//! * [`engine`] — [`EngineLink`]: the engine IPC (`CloudSyncControl`,
//!   `CloudSyncTransportPoll`/`Reply`) and its supervisor
//!   binding.
//! * [`CloudSyncHandle`] — the settings toggle and status for the UI, plus the
//!   pump thread that long-polls the engine for transport calls.
//!
//! Sync is OFF by default (`icloud-sync.json`, engine-owned). The pump only
//! polls while sync is enabled, so a disabled sync touches no network at all.

pub mod engine;
pub mod transport;

#[cfg(target_os = "macos")]
mod cloudkit;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_ingest_protocol::{
    CloudConsentChoice, CloudSyncControlOp, CloudSyncServiceState, CloudSyncServiceStatus,
    CloudTransportCall, CloudTransportReply,
};
use rightkit_sync::wire::WireError;
use rightkit_sync::SyncError;

pub use engine::{EngineLink, SupervisorEngine};
use transport::LocalTransport;

#[derive(Debug, Clone, PartialEq)]
pub enum SyncState {
    Off,
    Syncing,
    Ready,
    Unavailable(String),
    /// The signed-in iCloud account changed; nothing syncs until the user
    /// answers ([`CloudSyncHandle::grant_consent`]).
    ConsentNeeded,
}

impl From<&CloudSyncServiceStatus> for SyncState {
    fn from(status: &CloudSyncServiceStatus) -> Self {
        match status.state {
            CloudSyncServiceState::Off => SyncState::Off,
            CloudSyncServiceState::Syncing => SyncState::Syncing,
            CloudSyncServiceState::Ready => SyncState::Ready,
            CloudSyncServiceState::Unavailable => SyncState::Unavailable(
                status
                    .detail
                    .clone()
                    .unwrap_or_else(|| crate::text().sync.unavailable.to_string()),
            ),
            CloudSyncServiceState::ConsentNeeded => SyncState::ConsentNeeded,
        }
    }
}

/// How long one transport poll holds in the engine. Bounds how long dropping
/// the handle can wait on the pump.
const POLL_WAIT_MS: u32 = 5_000;
/// How often the pump re-reads the service status while it is working.
const STATUS_REFRESH: Duration = Duration::from_secs(1);
/// How long the idle (sync off) pump sleeps between wake checks.
const IDLE_WAIT: Duration = Duration::from_secs(30);
/// Pause before the pump retries a failed engine call (engine not up, restarted).
const RETRY_DELAY: Duration = Duration::from_secs(2);

/// The CloudKit transport for this build. macOS uses the CloudKit helper
/// (`Unavailable` while it is not shipped); every other platform reports the
/// honest reason.
fn default_transport() -> LocalTransport {
    #[cfg(target_os = "macos")]
    {
        cloudkit::helper_transport()
    }
    #[cfg(not(target_os = "macos"))]
    {
        LocalTransport::unavailable(crate::text().sync.mac_only)
    }
}

/// Whether this build can reach iCloud: macOS, with the signed CloudKit helper inside the app.
pub(crate) fn supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        cloudkit::helper_path().is_some()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Data directory for `icloud-sync.json` and the engine's ledger files.
fn sync_dir() -> PathBuf {
    rightkit_ingest_protocol::app_data_root().join("cloud-sync")
}

type TransportFactory = Arc<dyn Fn() -> LocalTransport + Send + Sync>;

/// App-lifetime state: the engine's last reported status and the pump thread
/// that serves its CloudKit calls. Stored in Tauri state.
pub struct CloudSyncHandle {
    dir: PathBuf,
    link: Arc<dyn EngineLink>,
    inner: Arc<Shared>,
    pump: Mutex<Option<std::thread::JoinHandle<()>>>,
}

struct Shared {
    status: Mutex<CloudSyncServiceStatus>,
    /// True while the engine's worker may be waiting on this process.
    pumping: AtomicBool,
    /// Tells the pump to exit.
    stop: AtomicBool,
    /// Bumped around every toggle so a status read that raced one is dropped.
    epoch: AtomicU64,
    wake: crossbeam_channel::Sender<()>,
    /// Set when the pump thread could not start; sync can then never answer.
    no_pump: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn no_pump_status() -> CloudSyncServiceStatus {
    CloudSyncServiceStatus {
        enabled: false,
        state: CloudSyncServiceState::Unavailable,
        detail: Some("the sync thread could not start".into()),
    }
}

impl Shared {
    fn apply(&self, status: CloudSyncServiceStatus) {
        let status = if self.no_pump.load(Ordering::SeqCst) {
            no_pump_status()
        } else {
            status
        };
        self.pumping.store(status.enabled, Ordering::SeqCst);
        *lock(&self.status) = status;
    }

    /// Re-read the service status, unless a toggle ran meanwhile.
    fn refresh(&self, link: &dyn EngineLink, dir: &std::path::Path) {
        let epoch = self.epoch.load(Ordering::SeqCst);
        if let Ok(status) = link.control(dir, CloudSyncControlOp::Status) {
            if self.epoch.load(Ordering::SeqCst) == epoch {
                self.apply(status);
            }
        }
    }
}

impl CloudSyncHandle {
    /// Start the pump for the app lifetime. Safe on every platform: with no
    /// usable transport the engine's state just reports the reason, and the
    /// pump polls nothing while sync is off.
    pub fn start(link: Arc<dyn EngineLink>) -> Self {
        Self::start_at(sync_dir(), link, Arc::new(default_transport))
    }

    /// Injectable variant — tests point it at a fake link and a memory transport.
    pub fn start_at(
        dir: PathBuf,
        link: Arc<dyn EngineLink>,
        make_transport: TransportFactory,
    ) -> Self {
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared {
            status: Mutex::new(CloudSyncServiceStatus {
                enabled: false,
                state: CloudSyncServiceState::Off,
                detail: None,
            }),
            pumping: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            wake: wake_tx,
            no_pump: AtomicBool::new(false),
        });
        let join = {
            let (shared, dir, link) = (shared.clone(), dir.clone(), link.clone());
            std::thread::Builder::new()
                .name("ingest-cloud-sync-pump".into())
                .spawn(move || pump_loop(shared, dir, link, make_transport, wake_rx))
        };
        let pump = match join {
            Ok(join) => Some(join),
            Err(e) => {
                tracing::warn!(target: "rightkit_ingest_tauri::cloud_sync", error = %e, "sync pump failed to spawn");
                shared.no_pump.store(true, Ordering::SeqCst);
                shared.apply(no_pump_status());
                None
            }
        };
        Self {
            dir,
            link,
            inner: shared,
            pump: Mutex::new(pump),
        }
    }

    pub fn is_enabled(&self) -> bool {
        lock(&self.inner.status).enabled
    }

    /// For the settings/status UI.
    pub fn state(&self) -> SyncState {
        SyncState::from(&*lock(&self.inner.status))
    }

    /// Flip the toggle in the engine. Enabling opens the pump BEFORE the engine
    /// is told, because the engine's first pass needs an answer; disabling
    /// closes it only AFTER the engine has stopped, because stopping the worker
    /// releases the transport through the pump. Off is a hard fence: the engine
    /// joins its worker and nothing touches iCloud.
    ///
    /// The second argument is the link the command surface holds; the handle
    /// already owns the link it started with.
    pub fn set_enabled(&self, enabled: bool, _link: Arc<dyn EngineLink>) {
        if enabled && self.inner.no_pump.load(Ordering::SeqCst) {
            self.inner.apply(no_pump_status());
            return;
        }
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        if enabled {
            self.inner.pumping.store(true, Ordering::SeqCst);
            let _ = self.inner.wake.try_send(());
        }
        let result = self
            .link
            .control(&self.dir, CloudSyncControlOp::SetEnabled { enabled });
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        match result {
            Ok(status) => self.inner.apply(status),
            Err(message) => {
                tracing::warn!(target: "rightkit_ingest_tauri::cloud_sync", error = %message, enabled, "sync toggle was not applied");
                self.inner.apply(CloudSyncServiceStatus {
                    enabled: false,
                    state: CloudSyncServiceState::Unavailable,
                    detail: Some(message),
                });
            }
        }
    }

    /// Nudge the engine's worker out of its poll sleep ("sync now").
    pub fn sync_now(&self) {
        if let Err(message) = self.link.control(&self.dir, CloudSyncControlOp::SyncNow) {
            tracing::warn!(target: "rightkit_ingest_tauri::cloud_sync", error = %message, "sync now was not delivered");
        }
    }

    /// Answer the pending iCloud account change (state `ConsentNeeded`).
    /// `merge = true` publishes this Mac's transcripts into the new account;
    /// `false` ("start fresh") keeps every transcript that exists now on this
    /// Mac only. Nothing is deleted locally or tombstoned remotely either way.
    /// The engine ignores the answer when nothing is pending.
    pub fn grant_consent(&self, merge: bool) -> Result<(), String> {
        let choice = if merge {
            CloudConsentChoice::Merge
        } else {
            CloudConsentChoice::StartFresh
        };
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        let result = self
            .link
            .control(&self.dir, CloudSyncControlOp::GrantConsent { choice });
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        self.inner.apply(result?);
        Ok(())
    }
}

impl Drop for CloudSyncHandle {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        let _ = self.inner.wake.try_send(());
        if let Some(join) = lock(&self.pump).take() {
            let _ = join.join();
        }
    }
}

fn release(transport: &mut Option<LocalTransport>) {
    if let Some(transport) = transport.take() {
        transport.stop();
    }
}

/// The pump: start the engine's service, then while sync is enabled long-poll
/// it for CloudKit calls, run them against the local transport and answer.
/// An engine that is down or restarting is retried (`Start` again), because a
/// restarted engine has lost its service.
fn pump_loop(
    shared: Arc<Shared>,
    dir: PathBuf,
    link: Arc<dyn EngineLink>,
    make_transport: TransportFactory,
    wake_rx: crossbeam_channel::Receiver<()>,
) {
    let mut transport: Option<LocalTransport> = None;
    let mut started = false;
    let mut last_refresh = Instant::now();
    while !shared.stop.load(Ordering::SeqCst) {
        if !started {
            match link.control(&dir, CloudSyncControlOp::Start) {
                Ok(status) => {
                    shared.apply(status);
                    started = true;
                    last_refresh = Instant::now();
                }
                Err(message) => {
                    tracing::warn!(target: "rightkit_ingest_tauri::cloud_sync", error = %message, "sync service could not be started; retrying");
                    let _ = wake_rx.recv_timeout(RETRY_DELAY);
                    continue;
                }
            }
        }
        if !shared.pumping.load(Ordering::SeqCst) {
            release(&mut transport);
            let _ = wake_rx.recv_timeout(IDLE_WAIT);
            continue;
        }
        match link.poll(POLL_WAIT_MS) {
            Ok(Some(envelope)) => {
                let releasing = matches!(envelope.call, CloudTransportCall::Stop);
                let reply = transport
                    .get_or_insert_with(|| make_transport())
                    .execute(envelope.call);
                if releasing {
                    // The transport was just stopped by the call itself; the
                    // next call builds a fresh one (a new helper process).
                    transport = None;
                }
                let generation = reply.generation;
                if let Err(message) = link.reply(envelope.call_id, reply) {
                    tracing::warn!(target: "rightkit_ingest_tauri::cloud_sync", error = %message, "transport reply was not accepted");
                    // The engine would otherwise wait out its call timeout for an
                    // answer that can never arrive (a frame over the IPC cap, say).
                    let refusal = CloudTransportReply {
                        generation,
                        result: Err(WireError::from_sync_error(&SyncError::Transient(
                            crate::text()
                                .sync
                                .answer_not_relayed
                                .replace("{error}", &message),
                        ))),
                    };
                    let _ = link.reply(envelope.call_id, refusal);
                }
            }
            Ok(None) => {}
            Err(message) => {
                tracing::warn!(target: "rightkit_ingest_tauri::cloud_sync", error = %message, "engine transport poll failed; restarting the service link");
                release(&mut transport);
                started = false;
                let _ = wake_rx.recv_timeout(RETRY_DELAY);
                continue;
            }
        }
        if last_refresh.elapsed() >= STATUS_REFRESH {
            last_refresh = Instant::now();
            shared.refresh(link.as_ref(), &dir);
        }
    }
    release(&mut transport);
}

/// Convenience for the single allowed `main.rs` line:
/// `app.manage(cloud_sync::spawn(SupervisorEngine::new(supervisor.clone())))`.
pub fn spawn(engine: SupervisorEngine) -> CloudSyncHandle {
    CloudSyncHandle::start(Arc::new(engine))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;

    use rightkit_ingest_protocol::{CloudTransportEnvelope, CloudTransportOk};
    use rightkit_sync::{AlwaysAvailable, Backend, ChangePage, RawRecord, RecordOutcome};
    use rightkit_sync::{SavePolicy, SyncResult};

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn status(enabled: bool) -> CloudSyncServiceStatus {
        CloudSyncServiceStatus {
            enabled,
            state: if enabled {
                CloudSyncServiceState::Ready
            } else {
                CloudSyncServiceState::Off
            },
            detail: None,
        }
    }

    /// A zone stand-in that holds no records: these tests drive the pump and
    /// the engine link, not the zone.
    struct IdleZone;

    impl Backend for IdleZone {
        fn prepare(&self) -> SyncResult<()> {
            Ok(())
        }

        fn fetch_changes(&self, _since: Option<&[u8]>) -> SyncResult<ChangePage> {
            Ok(ChangePage::default())
        }

        fn fetch_record(&self, _record_name: &str) -> SyncResult<Option<RawRecord>> {
            Ok(None)
        }

        fn save_records(
            &self,
            _records: &[RawRecord],
            _policy: SavePolicy,
        ) -> SyncResult<Vec<RecordOutcome>> {
            Ok(Vec::new())
        }
    }

    /// A scripted engine: records every call and answers from queues.
    struct FakeLink {
        status: Mutex<CloudSyncServiceStatus>,
        controls: Mutex<Vec<CloudSyncControlOp>>,
        queue: Mutex<VecDeque<CloudTransportEnvelope>>,
        replies: Mutex<Vec<(u64, CloudTransportReply)>>,
        polls: AtomicUsize,
        fail_control: AtomicBool,
        fail_next_poll: AtomicBool,
        reject_next_reply: AtomicBool,
        /// When set, `SetEnabled` behaves like the engine's worker: it posts this
        /// call and does not return until the pump has answered it.
        call_during_toggle: Mutex<Option<CloudTransportCall>>,
    }

    impl FakeLink {
        fn new(enabled: bool) -> Arc<Self> {
            Arc::new(Self {
                status: Mutex::new(status(enabled)),
                controls: Mutex::new(Vec::new()),
                queue: Mutex::new(VecDeque::new()),
                replies: Mutex::new(Vec::new()),
                polls: AtomicUsize::new(0),
                fail_control: AtomicBool::new(false),
                fail_next_poll: AtomicBool::new(false),
                reject_next_reply: AtomicBool::new(false),
                call_during_toggle: Mutex::new(None),
            })
        }

        fn post(&self, call_id: u64, call: CloudTransportCall) {
            lock(&self.queue).push_back(CloudTransportEnvelope { call_id, call });
        }

        fn answered(&self, call_id: u64) -> Option<CloudTransportReply> {
            lock(&self.replies)
                .iter()
                .find(|(id, _)| *id == call_id)
                .map(|(_, reply)| reply.clone())
        }

        fn started(&self) -> usize {
            lock(&self.controls)
                .iter()
                .filter(|op| **op == CloudSyncControlOp::Start)
                .count()
        }
    }

    impl EngineLink for FakeLink {
        fn control(
            &self,
            _dir: &Path,
            op: CloudSyncControlOp,
        ) -> Result<CloudSyncServiceStatus, String> {
            lock(&self.controls).push(op.clone());
            if self.fail_control.load(Ordering::SeqCst) {
                return Err("engine down".into());
            }
            if let CloudSyncControlOp::GrantConsent { .. } = op {
                *lock(&self.status) = status(true);
            }
            if let CloudSyncControlOp::SetEnabled { enabled } = op {
                if let Some(call) = lock(&self.call_during_toggle).take() {
                    self.post(900, call);
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while self.answered(900).is_none() {
                        if Instant::now() > deadline {
                            return Err("the pump never answered the engine's call".into());
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                *lock(&self.status) = status(enabled);
            }
            Ok(lock(&self.status).clone())
        }

        fn poll(&self, _wait_ms: u32) -> Result<Option<CloudTransportEnvelope>, String> {
            self.polls.fetch_add(1, Ordering::SeqCst);
            if self.fail_next_poll.swap(false, Ordering::SeqCst) {
                return Err("engine restarted".into());
            }
            let next = lock(&self.queue).pop_front();
            if next.is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(next)
        }

        fn reply(&self, call_id: u64, reply: CloudTransportReply) -> Result<(), String> {
            if self.reject_next_reply.swap(false, Ordering::SeqCst) {
                return Err("request is too large to send to the engine".into());
            }
            lock(&self.replies).push((call_id, reply));
            Ok(())
        }
    }

    /// A transport factory that counts how often the pump builds a transport and
    /// how often the pump released one.
    fn counting_factory() -> (TransportFactory, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let builds = Arc::new(AtomicUsize::new(0));
        let stops = Arc::new(AtomicUsize::new(0));
        let (b, s) = (builds.clone(), stops.clone());
        let factory: TransportFactory = Arc::new(move || {
            b.fetch_add(1, Ordering::SeqCst);
            let s = s.clone();
            LocalTransport::live(
                Arc::new(IdleZone),
                Arc::new(AlwaysAvailable),
                Arc::new(move || {
                    s.fetch_add(1, Ordering::SeqCst);
                }),
            )
        });
        (factory, builds, stops)
    }

    fn handle(link: &Arc<FakeLink>) -> (CloudSyncHandle, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let (factory, builds, stops) = counting_factory();
        let handle = CloudSyncHandle::start_at(PathBuf::from("sync"), link.clone(), factory);
        (handle, builds, stops)
    }

    #[test]
    fn a_missing_pump_never_reports_sync_on() {
        let (wake, _wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Shared {
            status: Mutex::new(status(false)),
            pumping: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            wake,
            no_pump: AtomicBool::new(true),
        };
        shared.apply(status(true));
        assert!(!shared.pumping.load(Ordering::SeqCst));
        let reported = lock(&shared.status).clone();
        assert!(!reported.enabled);
        assert_eq!(reported.state, CloudSyncServiceState::Unavailable);
    }

    #[test]
    fn the_status_wire_maps_to_the_ui_state() {
        crate::test_support::install_for_tests();
        let unavailable = CloudSyncServiceStatus {
            enabled: true,
            state: CloudSyncServiceState::Unavailable,
            detail: Some("Sign in".into()),
        };
        assert_eq!(
            SyncState::from(&unavailable),
            SyncState::Unavailable("Sign in".into())
        );
        let no_detail = CloudSyncServiceStatus {
            detail: None,
            ..unavailable
        };
        assert!(matches!(SyncState::from(&no_detail), SyncState::Unavailable(m) if !m.is_empty()));
        assert_eq!(SyncState::from(&status(false)), SyncState::Off);
        assert_eq!(SyncState::from(&status(true)), SyncState::Ready);
        let syncing = CloudSyncServiceStatus {
            state: CloudSyncServiceState::Syncing,
            ..status(true)
        };
        assert_eq!(SyncState::from(&syncing), SyncState::Syncing);
        let waiting = CloudSyncServiceStatus {
            state: CloudSyncServiceState::ConsentNeeded,
            ..status(true)
        };
        assert_eq!(SyncState::from(&waiting), SyncState::ConsentNeeded);
    }

    #[test]
    fn boot_starts_the_engine_service_and_adopts_its_status() {
        let link = FakeLink::new(true);
        let (handle, _, _) = handle(&link);
        wait_until("the engine's status", || handle.is_enabled());
        assert_eq!(handle.state(), SyncState::Ready);
        assert!(link.started() >= 1);
    }

    #[test]
    fn a_disabled_service_is_never_polled() {
        let link = FakeLink::new(false);
        let (handle, builds, _) = handle(&link);
        wait_until("the start call", || link.started() == 1);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            link.polls.load(Ordering::SeqCst),
            0,
            "sync off means no polling"
        );
        assert_eq!(
            builds.load(Ordering::SeqCst),
            0,
            "and no transport is even built"
        );
        assert!(!handle.is_enabled());
        assert_eq!(handle.state(), SyncState::Off);
    }

    #[test]
    fn an_enabled_service_has_its_calls_run_locally_and_answered() {
        let link = FakeLink::new(true);
        link.post(7, CloudTransportCall::Prepare);
        link.post(8, CloudTransportCall::Availability);
        let (_handle, builds, _) = handle(&link);
        wait_until("both answers", || {
            link.answered(7).is_some() && link.answered(8).is_some()
        });
        assert!(matches!(
            link.answered(7).unwrap().result,
            Ok(CloudTransportOk::Done)
        ));
        assert!(matches!(
            link.answered(8).unwrap().result,
            Ok(CloudTransportOk::Available { .. })
        ));
        assert_eq!(
            builds.load(Ordering::SeqCst),
            1,
            "one transport serves the calls"
        );
    }

    #[test]
    fn an_answer_the_engine_refuses_is_replaced_by_an_error_so_the_worker_does_not_hang() {
        let link = FakeLink::new(true);
        link.reject_next_reply.store(true, Ordering::SeqCst);
        link.post(7, CloudTransportCall::Prepare);
        let (_handle, _, _) = handle(&link);
        wait_until("the fallback answer", || link.answered(7).is_some());
        match link.answered(7).unwrap().result {
            Err(error) => {
                assert_eq!(error.kind, "transient");
                assert!(error.message.contains("too large"), "{}", error.message);
            }
            Ok(other) => panic!("expected a transient refusal, got {other:?}"),
        }
    }

    #[test]
    fn enabling_opens_the_pump_before_the_engine_is_told() {
        let link = FakeLink::new(false);
        *lock(&link.call_during_toggle) = Some(CloudTransportCall::Prepare);
        let (handle, _, _) = handle(&link);
        wait_until("the start call", || link.started() == 1);
        handle.set_enabled(true, link.clone());
        assert!(
            link.answered(900).is_some(),
            "the engine's first call was answered while it was still enabling"
        );
        assert!(handle.is_enabled());
        assert_eq!(handle.state(), SyncState::Ready);
    }

    #[test]
    fn disabling_keeps_answering_until_the_engine_has_released_the_transport() {
        let link = FakeLink::new(true);
        let (handle, builds, stops) = handle(&link);
        wait_until("the start call", || handle.is_enabled());
        *lock(&link.call_during_toggle) = Some(CloudTransportCall::Stop);
        handle.set_enabled(false, link.clone());
        assert!(
            link.answered(900).is_some(),
            "the engine's stop call was answered during the toggle"
        );
        assert_eq!(
            stops.load(Ordering::SeqCst),
            1,
            "the transport was released"
        );
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert!(!handle.is_enabled());
        assert_eq!(handle.state(), SyncState::Off);

        wait_until("the pump to go idle", || {
            let before = link.polls.load(Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
            link.polls.load(Ordering::SeqCst) == before
        });
    }

    #[test]
    fn a_toggle_the_engine_refuses_is_reported_unavailable_and_not_enabled() {
        let link = FakeLink::new(false);
        let (handle, _, _) = handle(&link);
        wait_until("the start call", || link.started() == 1);
        link.fail_control.store(true, Ordering::SeqCst);
        handle.set_enabled(true, link.clone());
        assert!(!handle.is_enabled());
        assert_eq!(handle.state(), SyncState::Unavailable("engine down".into()));
    }

    #[test]
    fn a_restarted_engine_gets_its_service_started_again() {
        let link = FakeLink::new(true);
        let (_handle, _, _) = handle(&link);
        wait_until("the first start", || link.started() == 1);
        link.fail_next_poll.store(true, Ordering::SeqCst);
        wait_until("the second start", || link.started() == 2);
    }

    #[test]
    fn an_engine_that_is_down_is_retried_until_it_answers() {
        let link = FakeLink::new(true);
        link.fail_control.store(true, Ordering::SeqCst);
        let (handle, _, _) = handle(&link);
        wait_until("a few retries", || link.started() >= 3);
        assert!(!handle.is_enabled());
        link.fail_control.store(false, Ordering::SeqCst);
        wait_until("the service to come up", || handle.is_enabled());
    }

    #[test]
    fn the_consent_answer_reaches_the_engine_and_the_new_status_is_adopted() {
        let link = FakeLink::new(true);
        let (handle, _, _) = handle(&link);
        wait_until("the start call", || handle.is_enabled());
        *lock(&link.status) = CloudSyncServiceStatus {
            state: CloudSyncServiceState::ConsentNeeded,
            ..status(true)
        };
        wait_until("the consent pause", || {
            handle.state() == SyncState::ConsentNeeded
        });

        handle.grant_consent(true).unwrap();
        assert_eq!(
            handle.state(),
            SyncState::Ready,
            "the engine's reply is adopted"
        );
        handle.grant_consent(false).unwrap();
        let answers: Vec<CloudSyncControlOp> = lock(&link.controls)
            .iter()
            .filter(|op| matches!(op, CloudSyncControlOp::GrantConsent { .. }))
            .cloned()
            .collect();
        assert_eq!(
            answers,
            vec![
                CloudSyncControlOp::GrantConsent {
                    choice: CloudConsentChoice::Merge
                },
                CloudSyncControlOp::GrantConsent {
                    choice: CloudConsentChoice::StartFresh
                },
            ],
            "upload maps to merge, keep on this Mac to start fresh"
        );
    }

    #[test]
    fn a_consent_answer_the_engine_cannot_take_is_an_error() {
        let link = FakeLink::new(true);
        let (handle, _, _) = handle(&link);
        wait_until("the start call", || handle.is_enabled());
        link.fail_control.store(true, Ordering::SeqCst);
        assert_eq!(handle.grant_consent(true), Err("engine down".to_string()));
    }

    #[test]
    fn dropping_the_handle_stops_the_pump_and_releases_the_transport() {
        let link = FakeLink::new(true);
        link.post(7, CloudTransportCall::Prepare);
        let (handle, builds, stops) = handle(&link);
        wait_until("the first answer", || link.answered(7).is_some());
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        drop(handle);
        assert_eq!(
            stops.load(Ordering::SeqCst),
            1,
            "the helper is not left running"
        );
        let polls = link.polls.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(
            link.polls.load(Ordering::SeqCst),
            polls,
            "no polling after the drop"
        );
    }
}
