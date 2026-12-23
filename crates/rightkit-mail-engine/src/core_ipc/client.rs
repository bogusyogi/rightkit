//! The shell's side: `IpcTransport`, an `EngineTransport` that carries the
//! method table over the UI service.
//!
//! Pool: a `rightkit_daemon::ClientPool` of `POOL_SIZE` read/write connections plus a
//! size-one pool for the control connection (lock, key, shutdown), so a lock transition never
//! queues behind a slow read; the event pump owns a seventh (`shell_mode.rs`). `Client` allows one
//! request in flight per connection, hence the pool. A connection is opened lazily and dropped
//! after a closed pipe or a timeout.
//!
//! Every connection is made with `Client::connect_expecting`: the OS shows
//! that the listener is the expected core process binary before the first
//! byte, and only then does a frame carrying the session secret go out (`ClientConfig::secret`,
//! sent on the hello and on every request by the library).
//!
//! Large messages: the pool calls `Client::call_large` (rightkit#294), so a file hand-over, an
//! attachment preview or a raw message source above one 16 MiB frame is chunked, up to
//! `MAX_PAYLOAD_BYTES`. A failure part-way leaves nothing in the core after the next call.
//!
//! Retries (`RetryPolicy`, see `policy_for`): an idempotent read is resent once on a fresh
//! connection after a closed pipe or a timeout. Any other method is never resent after its
//! request was written; its error goes straight back to the caller.
//!
//! Supervision (`supervise.rs`): with a `Supervision` attached, a call made
//! while the core is restarting or has been given up on fails at once with a
//! plain sentence, and every answer to a lock method updates the shell's
//! record of the lock state, which a replacement core starts from.

use std::sync::Arc;
use std::time::Duration;

use rightkit_daemon::{
    Client, ClientConfig, ClientPool, ConnectError, HostExpectation, RetryPolicy, ServiceError,
    Suite,
};
use serde_json::{json, Value};

use super::supervise::{CoreStatus, LockMirror};
use super::{policy, wire, SHUTDOWN, SUBSCRIBE};
use crate::engine_api::quit::PREPARE_QUIT;
use crate::engine_api::{lock, EngineError, EngineTransport};
use rightkit_app_lock::{AppLockState, AppLockStatus};
use rightkit_daemon::private::PrivateSecret;

/// Read/write connections (plan: 4 read, 1 write; one pool serves both).
pub(crate) const POOL_SIZE: usize = 5;
/// One call may legitimately wait on a browser (OAuth) or a long job.
const CALL_DEADLINE: Duration = Duration::from_secs(600);
/// Bound for establishing a connection and its identity check.
const CONNECT_DEADLINE: Duration = Duration::from_secs(10);
/// Bound for each half of one health probe (connect, then one atomic read). The supervisor
/// thread blocks this long per failed probe, so it sets how fast a hung core is noticed.
pub(crate) const PROBE_DEADLINE: Duration = Duration::from_secs(1);
/// Bound for `ui.shutdown`: quit must reach the grace-then-terminate step even if the core
/// never answers.
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);
/// Bound for `ui.prepare_quit`: quit waits this long for the outbox drain, then goes on to shut
/// the core down. A send cut off here stays claimed and is never sent twice.
const PREPARE_QUIT_DEADLINE: Duration = Duration::from_secs(120);
/// How long one health probe may spend connecting and then calling.
fn probe_deadlines() -> (Option<Duration>, Option<Duration>) {
    (Some(PROBE_DEADLINE), Some(PROBE_DEADLINE))
}

/// Where the core is and what the shell has verified about it.
pub(crate) struct Endpoint {
    suite: Suite,
    secret: PrivateSecret,
    expect: HostExpectation,
}

impl Endpoint {
    pub(crate) fn new(suite: Suite, secret: PrivateSecret, expect: HostExpectation) -> Arc<Self> {
        Arc::new(Self {
            suite,
            secret,
            expect,
        })
    }

    /// A verified connection. A refusal of the host's identity is returned as
    /// code `host_identity`, never retried. The errors here are boxed: `ServiceError` and
    /// `ConnectError` are large (clippy result_large_err).
    pub(crate) fn connect(&self) -> Result<Client, Box<ServiceError>> {
        self.open(Some(CALL_DEADLINE))
            .map_err(|e| Box::new(e.into_service_error()))
    }

    /// A verified connection for a call that runs until it is stopped (the event pump's
    /// subscription): no call deadline. The error stays a `ConnectError`, which
    /// `Subscription::spawn` takes from its connection source (unboxed there).
    pub(crate) fn open_unbounded(&self) -> Result<Client, Box<ConnectError>> {
        self.open(None)
    }

    fn open(&self, call_deadline: Option<Duration>) -> Result<Client, Box<ConnectError>> {
        self.open_within(Some(CONNECT_DEADLINE), call_deadline)
    }

    /// A pooled connection: the pool hands over the time left for the attempt, which never
    /// exceeds `CONNECT_DEADLINE` for the connect and identity check itself.
    fn open_pooled(&self, left: Option<Duration>) -> Result<Client, Box<ConnectError>> {
        let connect = left.map_or(CONNECT_DEADLINE, |d| d.min(CONNECT_DEADLINE));
        self.open_within(Some(connect), Some(CALL_DEADLINE))
    }

    fn open_within(
        &self,
        connect_deadline: Option<Duration>,
        call_deadline: Option<Duration>,
    ) -> Result<Client, Box<ConnectError>> {
        let services = &crate::host::host().services;
        let config = ClientConfig::new(services.ui_service, services.shell_label)
            .suite(self.suite.clone())
            .deadline(connect_deadline)
            .secret(self.secret.clone())
            .ignore_env_overrides(true);
        let client = Client::connect_expecting(&config, &self.expect)?;
        client.set_deadline(call_deadline);
        Ok(client)
    }

    /// One health probe on a fresh connection: `ui.lock_generation` is a single atomic read in the
    /// core that never waits on the transition gate, so a long unlock is not read as a hang.
    pub(crate) fn probe(&self) -> bool {
        let (connect, call) = probe_deadlines();
        let Ok(client) = self.open_within(connect, call) else {
            return false;
        };
        client.call(lock::LOCK_GENERATION, json!({})).is_ok()
    }

    /// A core starts locked whenever the lock is on, whatever it was launched with. When this
    /// shell holds a verification for it, hand that over on a verified connection. The unlock
    /// opens (and may migrate) the database, so each call is bounded by `deadline`.
    pub(crate) fn restore_unlock(&self, deadline: Duration) -> Result<(), Box<ServiceError>> {
        let client = self
            .open(Some(deadline))
            .map_err(|e| e.into_service_error())?;
        let status = client.call(lock::LOCK_STATUS, json!({}))?;
        if !awaits_unlock(&status) {
            return Ok(());
        }
        let generation = client.call(lock::LOCK_GENERATION, json!({}))?;
        client.call(
            lock::SET_LOCK,
            json!({ "state": "unlocked", "generation": generation }),
        )?;
        Ok(())
    }
}

/// `ClientPool::new` takes a connection source with a plain error; the ones here are boxed.
fn unboxed_pooled<A, T, E>(open: impl Fn(A) -> Result<T, Box<E>>) -> impl Fn(A) -> Result<T, E> {
    move |left| open(left).map_err(|e| *e)
}

/// The same for `Subscription::spawn`, whose source takes no argument.
pub(super) fn unboxed<T, E>(
    mut open: impl FnMut() -> Result<T, Box<E>>,
) -> impl FnMut() -> Result<T, E> {
    move || open().map_err(|e| *e)
}

/// Whether a `ui.lock_status` answer says an enabled lock is still closed.
fn awaits_unlock(status: &Value) -> bool {
    serde_json::from_value::<AppLockStatus>(status.clone())
        .is_ok_and(|s| s.enabled && s.state != AppLockState::Unlocked)
}

/// What the supervisor shares with the transport.
#[derive(Clone)]
pub(crate) struct Supervision {
    pub(crate) status: Arc<CoreStatus>,
    pub(crate) mirror: Arc<LockMirror>,
}

pub(crate) struct IpcTransport {
    ep: Arc<Endpoint>,
    /// Read/write connections.
    pool: ClientPool,
    /// The dedicated control connection (`policy::is_control`).
    control: ClientPool,
    supervision: Option<Supervision>,
}

/// One call's retry rules. An idempotent read gets a second attempt; anything else exactly one.
/// `give_up_after` is set explicitly so a call that legitimately runs for `CALL_DEADLINE` (an
/// OAuth browser wait) is not cut by the library's 120 s default.
fn policy_for(method: &str) -> RetryPolicy {
    let idempotent = policy::is_idempotent(method);
    let max_attempts = if idempotent { 2 } else { 1 };
    let (deadline, connect) = if method == SHUTDOWN {
        (SHUTDOWN_DEADLINE, Duration::ZERO)
    } else if method == PREPARE_QUIT {
        (PREPARE_QUIT_DEADLINE, CONNECT_DEADLINE)
    } else {
        (CALL_DEADLINE, CONNECT_DEADLINE)
    };
    RetryPolicy {
        max_attempts,
        give_up_after: deadline
            .saturating_mul(max_attempts)
            .saturating_add(connect),
        request_deadline: Some(deadline),
        idempotent,
        ..RetryPolicy::default()
    }
}

impl IpcTransport {
    pub(crate) fn new(ep: Arc<Endpoint>) -> Self {
        let pooled = |ep: &Arc<Endpoint>| {
            let ep = ep.clone();
            unboxed_pooled(move |left| ep.open_pooled(left))
        };
        Self {
            pool: ClientPool::new(POOL_SIZE, pooled(&ep)),
            control: ClientPool::new(1, pooled(&ep)),
            ep,
            supervision: None,
        }
    }

    /// Attach the supervisor's shared state (the shell does; the unit tests of the bare
    /// transport do not).
    pub(crate) fn with_supervision(mut self, supervision: Supervision) -> Self {
        self.supervision = Some(supervision);
        self
    }

    /// After the supervisor replaced the core, every pooled connection (and the control one)
    /// points at the dead process. The shell calls this from the supervisor's `Started` event
    /// (`shell_mode`), so a method that is never resent (a lock change) does not spend its one
    /// attempt on a closed pipe. `ClientPool::discard_all` is the owner's hook for it.
    pub(crate) fn discard_connections(&self) {
        self.pool.discard_all();
        self.control.discard_all();
    }

    /// Connect now, so a wrong host or a missing core shows at start-up. The verified
    /// connection is not kept: the pools open their own on the first call.
    pub(crate) fn warm(&self) -> Result<(), Box<ServiceError>> {
        self.ep.connect().map(drop)
    }
}

impl IpcTransport {
    fn dispatch(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        if let Some(text) = self
            .supervision
            .as_ref()
            .and_then(|s| s.status.unavailable_message())
        {
            return Err(EngineError::Failed(text.to_string()));
        }
        let pool = if policy::is_control(method) {
            &self.control
        } else {
            &self.pool
        };
        // `ClientPool` sends through `Client::call_large`: a request over one frame goes in
        // pieces, and a message that fits one frame travels as the ordinary single request.
        pool.call_with_policy(method, params, policy_for(method), &mut |_| {})
            .map_err(wire::from_service_error)
    }
}

impl EngineTransport for IpcTransport {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        if method == SUBSCRIBE {
            return Err(EngineError::Failed(
                "ui.subscribe is the event pump's call, not a request".into(),
            ));
        }
        // The ticket is taken before anything is sent: a locking request marks the mirror locked
        // now, and an answer older than a later request can never clear it.
        let ticket = self
            .supervision
            .as_ref()
            .map(|s| s.mirror.begin(method, &params));
        let result = self.dispatch(method, params);
        if let (Some(s), Some(t)) = (&self.supervision, &ticket) {
            match &result {
                Ok(answer) => s.mirror.observe(t, answer),
                Err(_) => s.mirror.failed(t),
            }
        }
        result
    }
}

#[cfg(test)]
mod client_tests;
