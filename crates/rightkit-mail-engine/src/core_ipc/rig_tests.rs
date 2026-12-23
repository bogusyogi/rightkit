//! A real UI service on a private suite, hosted in this test process over a given engine.
//! Nothing starts a process, reads the OS credential store or opens real app data.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_app_lock::{AppLockState, AppLockStatus};
use rightkit_daemon::private::PrivateSecret;
use rightkit_daemon::stop::StopSource;
use rightkit_daemon::subscription::EventHub;
use rightkit_daemon::{HostExpectation, Hosted, Suite};
use serde_json::{json, Value};

use super::client::{Endpoint, IpcTransport};
use super::host::{self, CoreHandler};
use crate::engine_api::{approvals, lock, EngineError, EngineTransport};
use crate::runtime::events::{event_hub, EventSink, RuntimeEvent};
use crate::test_support::install_host;

/// A stand-in engine for the pipe: it records every call that reaches it and answers the lock
/// methods and the approval queue.
pub(super) struct Core {
    calls: Mutex<Vec<String>>,
    locked: Mutex<bool>,
    pending: Vec<&'static str>,
}

impl Core {
    pub(super) fn new(locked: bool, pending: &[&'static str]) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            locked: Mutex::new(locked),
            pending: pending.to_vec(),
        })
    }

    pub(super) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

pub(super) fn lock_answer(enabled: bool, state: AppLockState) -> Value {
    serde_json::to_value(AppLockStatus {
        enabled,
        state,
        available: true,
        reason: None,
    })
    .unwrap()
}

impl EngineTransport for Core {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.calls.lock().unwrap().push(method.to_string());
        let mut locked = self.locked.lock().unwrap();
        match method {
            approvals::PENDING => Ok(self
                .pending
                .iter()
                .map(|id| json!({"id": id, "kind": "send"}))
                .collect()),
            lock::LOCK_GENERATION => Ok(json!(0)),
            lock::SET_LOCK_ENABLED => Ok(lock_answer(false, AppLockState::Disabled)),
            lock::SET_LOCK | lock::LOCK_STATUS => {
                if method == lock::SET_LOCK {
                    *locked = params["state"] == "locked";
                }
                let state = if *locked {
                    AppLockState::Locked
                } else {
                    AppLockState::Unlocked
                };
                Ok(lock_answer(true, state))
            }
            _ => Ok(Value::Null),
        }
    }
}

pub(super) struct Rig {
    pub(super) suite: Suite,
    pub(super) secret: PrivateSecret,
    pub(super) hub: Arc<EventHub<RuntimeEvent>>,
    pub(super) stop: StopSource,
    _hosted: Hosted,
}

pub(super) fn rig(engine: Arc<dyn EngineTransport>) -> Rig {
    install_host();
    let suite = Suite::per_run_temp("rkmail-ipc").expect("private suite");
    rig_on(suite, PrivateSecret::generate().unwrap(), engine, None)
}

/// Host on a suite and secret the caller holds (a replacement core takes over its launch's
/// pair); with `shell`, the core also requires the caller to run that executable.
pub(super) fn rig_on(
    suite: Suite,
    secret: PrivateSecret,
    engine: Arc<dyn EngineTransport>,
    shell: Option<HostExpectation>,
) -> Rig {
    install_host();
    let hub = Arc::new(event_hub());
    let stop = StopSource::new();
    let mut handler = CoreHandler::new(engine, hub.clone(), &stop);
    if let Some(expect) = shell {
        handler = handler.with_shell_check(expect);
    }
    let hosted = host::start(&suite, handler, secret.clone()).expect("host the UI service");
    Rig {
        suite,
        secret,
        hub,
        stop,
        _hosted: hosted,
    }
}

/// This test binary is the host: a shell that expects it connects.
pub(super) fn expecting_this_binary() -> HostExpectation {
    HostExpectation::executable(std::env::current_exe().unwrap())
}

pub(super) fn endpoint(rig: &Rig) -> Arc<Endpoint> {
    Endpoint::new(
        rig.suite.clone(),
        rig.secret.clone(),
        expecting_this_binary(),
    )
}

pub(super) fn ipc(rig: &Rig) -> IpcTransport {
    IpcTransport::new(endpoint(rig))
}

#[derive(Default)]
pub(super) struct Recorder(pub(super) Mutex<Vec<RuntimeEvent>>);

impl EventSink for Recorder {
    fn emit(&self, event: RuntimeEvent) {
        self.0.lock().unwrap().push(event);
    }
}

pub(super) fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
