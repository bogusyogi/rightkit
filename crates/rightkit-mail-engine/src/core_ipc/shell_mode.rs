//! Shell wiring for the process engine, the only engine since engine-split Move 9.
//!
//! `start` runs in the shell's start-up after the shell's own app-lock
//! verification and before any database handle would open: it starts the core,
//! waits until the core's host passes the identity check, hands the child to a
//! supervisor (`supervise.rs`) and keeps everything for the life of the app.
//! `engine` runs in `setup` and returns the `Engine` the commands use, with the
//! event pump feeding the shell's event hub (so the bridge and the frontend are
//! unchanged). `shutdown` runs from `finish_quit` and from the run loop's exit
//! event.
//!
//! The shell opens no database, starts no sync, full-text or agent service, and
//! installs no job context: the core owns all of them. Every command that
//! touches the database is an engine call, and the shell holds no database state.
//!
//! A native-QA build runs the core too, and passes `agent_service: false`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rightkit_daemon::subscription::{Subscription, SubscriptionConfig, SubscriptionUpdate};
use rightkit_daemon::supervisor::{
    supervise_adopted, SupervisorEvent, SupervisorEventFn, SupervisorHandle,
};
use rightkit_daemon::{HostExpectation, ERROR_TIMEOUT};
use serde_json::json;

use super::client::{Endpoint, IpcTransport, Supervision};
use super::spawn;
use super::supervise::{self, CoreStatus, LockMirror};
use super::{wire, SUBSCRIBE};
use crate::engine_api::{Engine, EngineTransport};
use crate::host::host;
use crate::runtime::events::{EventSink, RuntimeEvent};
use rightkit_app_lock::AppLockStatus;

/// The core opens (and may migrate) the database before it hosts the service, or, with the
/// app lock on, when the shell's unlock reaches it. Either way a first start can take a while.
pub const READY_TIMEOUT: Duration = Duration::from_secs(120);
/// The start limit while a moved database is backed up and upgraded behind the progress window.
pub const PREPARE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// How long a core that was asked to exit may take before it is ended.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

struct Running {
    ep: Arc<Endpoint>,
    transport: Arc<IpcTransport>,
    pump: Option<Subscription>,
    mirror: Arc<LockMirror>,
    status: Arc<CoreStatus>,
}

static CORE: OnceLock<Mutex<Option<Running>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Running>> {
    CORE.get_or_init(|| Mutex::new(None))
}

/// Start the core beside this executable and wait until it is reachable and
/// verified, then supervise it. `locked` is the shell's start-up verification
/// outcome. `limit` bounds the start while the core's process is alive (a core that exits fails it
/// at once). With `prepare` the core only opens and upgrades the database, and a database that did
/// not open fails the start.
pub fn start(
    locked: bool,
    limit: Duration,
    prepare: bool,
    agent_service: bool,
) -> Result<(), String> {
    let core = host().identity.core_exe_stem;
    let prefix = host().identity.log_prefix;
    let exe = spawn::core_exe().map_err(|e| format!("locate {core}: {e}"))?;
    let data_dir = crate::db::data_dir();
    // The preparing start serves nothing but the upgrade.
    let agent = !prepare && agent_service;
    let mut process = spawn::spawn(&exe, locked, &data_dir, agent, prepare)?;
    let expect =
        HostExpectation::sibling_executable(format!("{core}{}", std::env::consts::EXE_SUFFIX))
            .map_err(|e| format!("host expectation: {e}"))?;
    let ep = Endpoint::new(process.suite.clone(), process.secret.clone(), expect);
    let mirror = LockMirror::new(locked);
    let status = CoreStatus::new();
    let transport = Arc::new(IpcTransport::new(ep.clone()).with_supervision(Supervision {
        status: status.clone(),
        mirror: mirror.clone(),
    }));

    let begun = Instant::now();
    loop {
        match transport.warm() {
            Ok(()) => break,
            // A host that is not the core binary is never retried.
            Err(e) if e.code == "host_identity" => return Err(format!("core host refused: {e}")),
            Err(e) => {
                if let Some(ended) = process.exited() {
                    return Err(format!("{core} exited at start-up: {ended}"));
                }
                if begun.elapsed() > limit {
                    return Err(format!("{core} not reachable: {e}"));
                }
                // Wait on the core's exit, so a core that dies wakes this at once; a live one
                // is asked again after the interval, up to `limit`.
                if let Err(e) = process
                    .child
                    .child_mut()
                    .wait_timeout(Duration::from_millis(100))
                {
                    return Err(format!("{core} status unreadable: {e}"));
                }
            }
        }
    }
    // A core with the lock on starts locked whatever it was told: pass the verification on.
    if !locked {
        // What is left of the start-up bound: a core stalled in the open is a start-up error.
        let left = limit.saturating_sub(begun.elapsed());
        if let Err(e) = ep.restore_unlock(left.max(Duration::from_secs(10))) {
            if prepare || e.code == ERROR_TIMEOUT {
                return Err(format!("{core} did not open the database: {e}"));
            }
            eprintln!("[{prefix}] {core} was not unlocked: {e}");
        }
    }
    let supervision = supervise::config(READY_TIMEOUT)?;
    let (secret, suite) = (process.secret.clone(), process.suite.clone());
    let (child, stderr) = process.into_supervised();
    let mut relaunch =
        spawn::launcher(exe, data_dir, agent, prepare, secret, suite, stderr.clone());
    // Set for a replacement that was launched unlocked and has not yet been told so.
    let restore = Arc::new(AtomicBool::new(false));
    let pending = restore.clone();
    let launch = move |locked: bool| {
        pending.store(!locked, Ordering::SeqCst);
        relaunch(locked)
    };
    let probe_ep = ep.clone();
    let probe_mirror = mirror.clone();
    let replaced = transport.clone();
    let on_event: SupervisorEventFn = Arc::new(move |event| {
        // A relaunch (launch 2 and later) leaves every pooled connection pointing at the dead core.
        if let SupervisorEvent::Started { launch, .. } = event {
            if *launch > 1 {
                replaced.discard_connections();
            }
        }
        spawn::log_event(event, &stderr);
    });
    // The replacement's unlock in progress, if any. It runs off the supervisor thread, so hang
    // detection and `shutdown` never wait for a database open.
    let mut handoff: Option<Receiver<()>> = None;
    let supervisor = supervise_adopted(
        supervision,
        child,
        launch,
        move |_| {
            if !probe_ep.probe() {
                return false;
            }
            // Before the supervisor reports Ready, so no call or poll sees the locked core.
            // A lock requested during the restart wins.
            if restore.swap(false, Ordering::SeqCst) && !probe_mirror.blocks_db() {
                let ep = probe_ep.clone();
                handoff = start_handoff(move || restore_unlock(&ep));
            }
            handoff_done(&mut handoff)
        },
        Some(supervise::lock_state_fn(mirror.clone())),
        Some(on_event),
    )
    .map_err(|e| format!("supervisor thread: {e}"))?;
    // The published supervisor holds the state and the launch count; `CoreStatus` reads them.
    status.set_handle(supervisor);
    *slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(Running {
        ep,
        transport,
        pump: None,
        mirror,
        status,
    });
    Ok(())
}

/// A failure leaves the core locked: the user unlocks from the lock screen.
fn restore_unlock(ep: &Endpoint) {
    if let Err(e) = ep.restore_unlock(READY_TIMEOUT) {
        let identity = &host().identity;
        eprintln!(
            "[{}] {} was not unlocked: {e}",
            identity.log_prefix, identity.core_exe_stem
        );
    }
}

/// Run `work` on its own thread. `None` when no thread could be started: the core then stays
/// locked and the user unlocks from the lock screen.
fn start_handoff(work: impl FnOnce() + Send + 'static) -> Option<Receiver<()>> {
    let (done, finished) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("core-unlock-handoff".into())
        .spawn(move || {
            work();
            if done.send(()).is_err() {
                eprintln!("core unlock hand-off finished after the shell stopped waiting");
            }
        });
    match spawned {
        Ok(_) => Some(finished),
        Err(e) => {
            let prefix = host().identity.log_prefix;
            eprintln!("[{prefix}] unlock hand-off thread spawn failed: {e}");
            None
        }
    }
}

/// Whether no hand-off is still running. Never blocks.
fn handoff_done(handoff: &mut Option<Receiver<()>>) -> bool {
    if let Some(finished) = handoff {
        if matches!(finished.try_recv(), Err(TryRecvError::Empty)) {
            return false;
        }
        *handoff = None;
    }
    true
}

/// The event pump: `ui.subscribe` on its own connection, resubscribed until stopped; a refused
/// host identity ends it for good. The core's first event on every subscribe is the
/// `ThreadsInvalidated` snapshot, which heals what was missed; a frame this build cannot decode
/// becomes that event too. `None` when the thread could not be started.
fn subscribe(ep: Arc<Endpoint>, sink: Arc<dyn EventSink>) -> Option<Subscription> {
    let prefix = host().identity.log_prefix;
    let config = SubscriptionConfig::new(SUBSCRIBE).thread_name("core-event-pump");
    Subscription::spawn(
        config,
        // Each attempt opens a verified connection, so a replaced core is picked up.
        move || ep.open_unbounded(),
        move |update| match update {
            SubscriptionUpdate::Event(frame) => {
                sink.emit(wire::event_from_value(frame).unwrap_or(RuntimeEvent::ThreadsInvalidated))
            }
            SubscriptionUpdate::Refused(e) => {
                eprintln!("[{prefix}] event pump refused the core host: {e}");
            }
        },
    )
    .map_err(|e| eprintln!("[{prefix}] event pump thread spawn failed: {e}"))
    .ok()
}

/// The engine over IPC, with the event pump started into `sink`. `None` when
/// `start` did not run or the event pump could not start.
pub fn engine(sink: Arc<dyn EventSink>) -> Option<Engine> {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    let running = guard.as_mut()?;
    if running.pump.is_none() {
        running.pump = Some(subscribe(running.ep.clone(), sink)?);
    }
    let transport: Arc<dyn EngineTransport> = running.transport.clone();
    Some(Engine::new(transport))
}

/// The lock status the shell last heard from the core, for when the core cannot be asked.
pub fn last_known_lock_status() -> Option<AppLockStatus> {
    let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|r| r.mirror.fallback_status())
}

/// Stop supervising (so the exit is not read as a crash), ask the core to exit
/// (`ui.shutdown`), stop the pump and wait for the child, ending it after the
/// grace period. Safe to call twice: the second call finds nothing.
pub fn shutdown() {
    let running = slot().lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(running) = running else {
        return;
    };
    let child = running
        .status
        .take_handle()
        .and_then(SupervisorHandle::stop_returning_child);
    if let Some(pump) = &running.pump {
        pump.stop();
    }
    let prefix = host().identity.log_prefix;
    // A refused request is not the end: the core is waited for and then ended below.
    if let Err(e) = running.transport.call(super::SHUTDOWN, json!({})) {
        eprintln!("[{prefix}] core shutdown request failed: {e}");
    }
    if let Some(mut child) = child {
        if !matches!(child.child_mut().wait_timeout(SHUTDOWN_GRACE), Ok(Some(_))) {
            if let Err(e) = child.child_mut().terminate_tree() {
                eprintln!("[{prefix}] core could not be ended: {e}");
            }
        }
    }
}
