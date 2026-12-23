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
                    .unwrap_or_else(|| "iCloud sync is unavailable".to_string()),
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
        LocalTransport::unavailable(format!(
            "iCloud sync runs on {} for Mac — this build has no CloudKit",
            rightkit_ingest_protocol::host::host().product
        ))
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
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shared {
    fn apply(&self, status: CloudSyncServiceStatus) {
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
                        result: Err(WireError::from_sync_error(&SyncError::Transient(format!(
                            "the iCloud answer could not be relayed: {message}"
                        )))),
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
