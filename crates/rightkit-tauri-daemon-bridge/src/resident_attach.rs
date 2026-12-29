//! A shell beside a resident engine: attach to it when it is there, hold calls while it is away,
//! relay its events, and run the application's local fallback when it stays away.
//!
//! The application is a [`ResidentHost`]: it names the engine, proves which program may answer,
//! starts its own services for the fallback and supplies every sentence in [`ResidentOptions`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_daemon::single_instance::Claim;
use rightkit_daemon::{
    pid_alive, Client, ClientConfig, ClientPool, ConnectError, HostExpectation, RetryPolicy,
    ServiceError, ENGINE_SHUTTING_DOWN, ENGINE_STARTING, ERROR_CONNECTION_CLOSED,
    ERROR_HOST_IDENTITY, ERROR_TIMEOUT, ERROR_UNAVAILABLE,
};
use serde::{Serialize, Serializer};
use serde_json::{json, Value};
use tauri::{AppHandle, Runtime};

/// Device and remote-gateway methods that answer within `quick_deadline` in every application.
pub const STANDARD_QUICK: &[&str] = &[
    "device.list",
    "device.guest.list",
    "device.peer_run.grants",
    "device.pair.pending",
    "device.phone.asks",
    "remote.approvals.pending",
    "remote.unlock.pin.status",
    "remote.secure.list",
];

/// The pairing, PIN, recovery and sync error codes every application gets coded.
pub const STANDARD_CODED: &[&str] = &[
    "listen_off",
    "pin_not_set",
    "pin_wrong",
    "pin_locked",
    "pin_invalid",
    "approval_changed",
    "unlock_needs_auth",
    "pin_lost",
    "recovery_needs_proof",
    "recovery_unavailable",
    "recovery_challenge_unknown",
    "sync_key_elsewhere",
];

/// How long before a failed hand-over is tried again.
pub const HANDOVER_RETRY: Duration = Duration::from_secs(10);

/// The argument a launcher passes when it has started an engine for this window process.
pub const ENGINE_EXPECTED_ARG: &str = "--engine-expected";

/// Where an application ships its engine `program`: how many folders above the window program,
/// and the path from there.
fn bundled_engine(program: &str) -> (usize, PathBuf) {
    #[cfg(windows)]
    {
        (1, Path::new("Helpers").join(format!("{program}.exe")))
    }
    #[cfg(target_os = "macos")]
    {
        (4, PathBuf::from(program))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        (1, PathBuf::from(program))
    }
}

/// The program that may answer as the engine: the one at `given`, else the bundled `program`.
///
/// # Errors
///
/// The window program's own path cannot be read.
pub fn engine_expectation(given: Option<&Path>, program: &str) -> std::io::Result<HostExpectation> {
    if let Some(engine) = given {
        return Ok(HostExpectation::executable(engine));
    }
    let (up, path) = bundled_engine(program);
    HostExpectation::relative_to_current_exe(up, path)
}

/// Whether an engine was promised to this process: one was `given`, or `args` say so.
pub fn engine_promised(given: Option<&Path>, mut args: impl Iterator<Item = String>) -> bool {
    given.is_some() || args.any(|arg| arg == ENGINE_EXPECTED_ARG)
}

/// The words, names and limits of one application.
#[derive(Clone, Copy)]
pub struct ResidentOptions {
    /// The engine's record file in [`ResidentHost::state_dir`]: `{ "pid", "updated_ms" }`.
    pub record_file: &'static str,
    /// The lock file in [`ResidentHost::state_dir`] held by the one attached window process.
    pub ui_lock_file: &'static str,
    /// A record older than this is not a running engine.
    pub fresh: Duration,
    /// How long a lost engine stays away before the local fallback runs.
    pub fallback_after: Duration,
    /// How long to look for an engine that took the instance claim first.
    pub claim_race: Duration,
    pub connections: usize,
    pub probe_deadline: Duration,
    pub quick_deadline: Duration,
    /// The application's methods that answer within `quick_deadline`, beside [`STANDARD_QUICK`];
    /// every other call has no deadline.
    pub quick: &'static [&'static str],
    /// The error while the engine is not there yet.
    pub starting: &'static str,
    /// The error of a call whose connection ended under it.
    pub lost: &'static str,
    /// The error when every pooled connection is in use.
    pub busy: &'static str,
    /// The application's error codes returned as `"code: message"`, beside [`STANDARD_CODED`];
    /// every other error returns its message.
    pub coded: &'static [&'static str],
}

impl ResidentOptions {
    fn is_quick(&self, method: &str) -> bool {
        STANDARD_QUICK.contains(&method) || self.quick.contains(&method)
    }

    fn is_coded(&self, code: &str) -> bool {
        STANDARD_CODED.contains(&code) || self.coded.contains(&code)
    }
}

/// What happened, for the application's log.
#[derive(Debug)]
pub enum ResidentNote<'a> {
    Attached { first: bool },
    Pending,
    Refused(&'a str),
    Timeout { waited: Duration },
    Detached(&'a str),
    LockDirFailed(String),
}

pub trait ResidentHost: Send + Sync + 'static {
    type Runtime: Runtime;

    /// The directory of the engine's record and of the window lock.
    fn state_dir(&self) -> Option<PathBuf>;
    fn client_config(&self) -> ClientConfig;
    /// The program that may answer as the engine.
    fn expectation(&self) -> std::io::Result<HostExpectation>;
    /// An engine was promised to this process: wait for it and never fall back.
    fn engine_expected(&self) -> bool;
    /// Whether this process must hold the window lock to attach.
    fn single_window(&self) -> bool {
        true
    }
    fn note(&self, note: ResidentNote<'_>);
    /// Claim the right to run the engine's work in this process. `false` refuses the fallback for
    /// the rest of the process.
    fn claim_local(&self) -> bool;
    /// Run the engine's work in this process. Only after [`ResidentHost::claim_local`].
    fn start_local(&self, app: &AppHandle<Self::Runtime>);
    /// One event of the engine, for the renderer.
    fn forward_event(&self, app: &AppHandle<Self::Runtime>, topic: &str, payload: Value);
    fn spawn(&self, name: &str, work: Box<dyn FnOnce() + Send>);
}

/// What the first look for an engine decided.
pub enum Begin {
    Resident,
    Duplicate,
    Local,
}

/// Where a caller's work goes, from [`ResidentAttach::wait_for_handover`].
pub enum Handover {
    InProcess,
    Engine(u64),
}

/// Runs `work` on the blocking pool.
pub async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// A command's answer: this process's own value, or the engine's reply passed through.
pub enum Reply<T> {
    Local(T),
    Remote(Value),
}

impl<T: Serialize> Serialize for Reply<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Reply::Local(value) => value.serialize(serializer),
            Reply::Remote(value) => value.serialize(serializer),
        }
    }
}

/// What came of one try of [`ResidentAttach::hand_over`].
pub enum HandoverNote<'a> {
    Provided { to_engine: bool },
    Failed(&'a str),
}

/// A number no earlier hand-over of this process used, seeded by the clock.
fn handover_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    NEXT.fetch_add(1, Ordering::Relaxed).wrapping_add(seed)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Local,
    Resident,
}

struct Gate {
    mode: Mode,
    connected: bool,
    epoch: u64,
}

enum Probe {
    Ready(Box<Client>),
    Starting,
    Absent,
    Refused(String),
}

fn route_secret(
    frame: &str,
    to_engine: bool,
    engine: impl FnOnce(&[u8]) -> Result<(), String>,
    local: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    if to_engine {
        engine(frame.as_bytes())
    } else {
        local(frame)
    }
}

/// One per process: keep it in a `static`.
pub struct ResidentAttach<H: ResidentHost> {
    options: ResidentOptions,
    host: H,
    gate: Mutex<Gate>,
    changed: Condvar,
    pool: OnceLock<ClientPool>,
    fallback_blocked: AtomicBool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The caller's error for a failed call, and whether the connection is to be treated as lost.
fn classify(options: &ResidentOptions, error: ServiceError) -> (String, bool) {
    let starting = error.code == ENGINE_STARTING
        || error.code == ENGINE_SHUTTING_DOWN
        || error.code == ERROR_UNAVAILABLE
        || error.code == ERROR_HOST_IDENTITY
        || error.code == "host_unknown";
    if error.code == ERROR_TIMEOUT && error.message.starts_with("pool slot wait") {
        return (options.busy.to_string(), false);
    }
    let closed = error.code == ERROR_CONNECTION_CLOSED || error.code == ERROR_TIMEOUT;
    if starting || closed {
        let message = if starting {
            options.starting
        } else {
            options.lost
        };
        return (message.to_string(), true);
    }
    if options.is_coded(&error.code) {
        return (format!("{}: {}", error.code, error.message), false);
    }
    (error.message, false)
}

fn is_ready(client: &Client) -> bool {
    match client.call("doctor", json!({})) {
        Ok(value) => value["ready"] == true,
        Err(_) => client.call("engine.init", json!({})).is_ok(),
    }
}

impl<H: ResidentHost> ResidentAttach<H> {
    pub fn new(options: ResidentOptions, host: H) -> Self {
        Self {
            options,
            host,
            gate: Mutex::new(Gate {
                mode: Mode::Local,
                connected: false,
                epoch: 0,
            }),
            changed: Condvar::new(),
            pool: OnceLock::new(),
            fallback_blocked: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, gate: MutexGuard<'a, Gate>) -> MutexGuard<'a, Gate> {
        self.changed.wait(gate).unwrap_or_else(|e| e.into_inner())
    }

    fn pool(&'static self) -> &'static ClientPool {
        self.pool.get_or_init(|| {
            ClientPool::new(self.options.connections, move |_deadline| {
                self.connect(None)
            })
        })
    }

    fn call_policy(&self, method: &str) -> RetryPolicy {
        RetryPolicy {
            max_attempts: 1,
            give_up_after: Duration::MAX,
            request_deadline: self
                .options
                .is_quick(method)
                .then_some(self.options.quick_deadline),
            ..RetryPolicy::default()
        }
    }

    pub fn resident(&self) -> bool {
        self.lock().mode == Mode::Resident
    }

    /// `refusal` unless an engine does this process's work.
    ///
    /// # Errors
    ///
    /// This process runs the work itself.
    pub fn require_resident(&self, refusal: &str) -> Result<(), String> {
        if self.resident() {
            Ok(())
        } else {
            Err(refusal.to_string())
        }
    }

    /// Block until the work of this process is local, or an engine connection other than `served`
    /// is up.
    pub fn wait_for_handover(&self, served: Option<u64>) -> Handover {
        let mut gate = self.lock();
        loop {
            match gate.mode {
                Mode::Local => return Handover::InProcess,
                Mode::Resident if gate.connected && Some(gate.epoch) != served => {
                    return Handover::Engine(gate.epoch);
                }
                Mode::Resident => {}
            }
            gate = self.wait(gate);
        }
    }

    pub fn connected_epoch(&self) -> Option<u64> {
        let gate = self.lock();
        (gate.mode == Mode::Resident && gate.connected).then_some(gate.epoch)
    }

    fn record_is_live(&self) -> bool {
        let record = || -> Option<(u32, u64)> {
            let path = self.host.state_dir()?.join(self.options.record_file);
            let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
            Some((
                u32::try_from(value["pid"].as_u64()?).ok()?,
                value["updated_ms"].as_u64()?,
            ))
        };
        record().is_some_and(|(pid, updated_ms)| {
            now_ms().saturating_sub(updated_ms)
                < u64::try_from(self.options.fresh.as_millis()).unwrap_or(0)
                && pid_alive(pid)
        })
    }

    fn connect(&self, deadline: Option<Duration>) -> Result<Client, ConnectError> {
        let config = self.host.client_config();
        let expect = self
            .host
            .expectation()
            .map_err(|e| ConnectError::Service(ServiceError::new("host_unknown", e.to_string())))?;
        let client = Client::connect_expecting(&config, &expect)?;
        client.set_deadline(deadline);
        Ok(client)
    }

    fn probe(&self) -> Probe {
        if !self.record_is_live() {
            return Probe::Absent;
        }
        match self.connect(Some(self.options.probe_deadline)) {
            Ok(client) if is_ready(&client) => {
                client.set_deadline(None);
                Probe::Ready(Box::new(client))
            }
            Ok(_) => Probe::Starting,
            Err(ConnectError::HostIdentity(error)) => Probe::Refused(error.to_string()),
            Err(other) => {
                let error = other.into_service_error();
                if error.retryable {
                    Probe::Starting
                } else {
                    Probe::Refused(error.code)
                }
            }
        }
    }

    fn take_ui_lock(&self) -> bool {
        if !self.host.single_window() {
            return true;
        }
        let Some(directory) = self.host.state_dir() else {
            return true;
        };
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.host
                .note(ResidentNote::LockDirFailed(error.to_string()));
        }
        match rightkit_fs::FileLock::acquire_kind(
            &directory.join(self.options.ui_lock_file),
            rightkit_fs::LockKind::Flock,
            &rightkit_fs::LockOptions::default(),
        ) {
            Ok(lock) => {
                std::mem::forget(lock);
                true
            }
            Err(rightkit_fs::FsError::Locked { .. } | rightkit_fs::FsError::LockTimeout { .. }) => {
                false
            }
            Err(_) => true,
        }
    }

    fn enter(&self, client: Option<Client>) -> Begin {
        if !self.take_ui_lock() {
            return Begin::Duplicate;
        }
        let attached = client.is_some();
        {
            let mut gate = self.lock();
            gate.mode = Mode::Resident;
            if attached {
                gate.connected = true;
            }
        }
        drop(client);
        if attached {
            self.host.note(ResidentNote::Attached { first: true });
        } else {
            self.host.note(ResidentNote::Pending);
        }
        Begin::Resident
    }

    fn begin_with(&self, found: Probe) -> Begin {
        match found {
            Probe::Ready(client) => self.enter(Some(*client)),
            Probe::Starting => self.enter(None),
            Probe::Refused(reason) => {
                self.host.note(ResidentNote::Refused(&reason));
                if self.host.engine_expected() {
                    self.enter(None)
                } else {
                    Begin::Local
                }
            }
            Probe::Absent if self.host.engine_expected() => self.enter(None),
            Probe::Absent => Begin::Local,
        }
    }

    /// Look for an engine once.
    pub fn begin(&self) -> Begin {
        self.begin_with(self.probe())
    }

    /// Look for the engine that holds the instance claim while it publishes its endpoint.
    pub fn begin_after_claim_taken(&self) -> Begin {
        let window = self.options.claim_race;
        let found = rightkit_wait::named("the engine to publish its endpoint").poll_until(
            Instant::now() + window,
            Duration::from_millis(100),
            || match self.probe() {
                Probe::Absent => None,
                other => Some(self.begin_with(other)),
            },
        );
        found.unwrap_or_else(|| {
            self.host.note(ResidentNote::Timeout {
                waited: Duration::from_millis(millis(window)),
            });
            Begin::Local
        })
    }

    /// [`ResidentAttach::begin`] for a process that may also run the work itself: when `claim_taken`
    /// says another process holds the instance claim, look for that engine, and without one be its
    /// duplicate.
    pub fn begin_unless_claimed(&self, claim_taken: impl FnOnce() -> bool) -> Begin {
        match self.begin() {
            Begin::Local if claim_taken() => match self.begin_after_claim_taken() {
                Begin::Local => Begin::Duplicate,
                found => found,
            },
            found => found,
        }
    }

    /// Hands something over with `send(id, to_engine)`: to every new engine connection, or once to
    /// this process's own work, after which it returns. A failed try is repeated after `retry`.
    pub fn hand_over(
        &self,
        retry: Duration,
        send: impl Fn(u64, bool) -> Result<(), String>,
        note: impl Fn(HandoverNote<'_>),
    ) {
        let mut served: Option<u64> = None;
        let attempt = |to_engine: bool| {
            let sent = send(handover_id(), to_engine);
            if let Err(reason) = &sent {
                note(HandoverNote::Failed(reason));
                rightkit_wait::named("the hand-over to retry").settle(retry);
            }
            sent.is_ok()
        };
        loop {
            match self.wait_for_handover(served) {
                Handover::InProcess => {
                    // The mode is not read again: the retries of this process's own work stay here.
                    while !attempt(false) {}
                    note(HandoverNote::Provided { to_engine: false });
                    return;
                }
                Handover::Engine(epoch) => {
                    if attempt(true) && self.connected_epoch() == Some(epoch) {
                        served = Some(epoch);
                        note(HandoverNote::Provided { to_engine: true });
                    }
                }
            }
        }
    }

    /// [`ResidentAttach::hand_over`] of a secret frame, retried every [`HANDOVER_RETRY`]:
    /// `frame(id)` goes to an engine as the secret body of `method`, else to `local`. The frame is
    /// kept in the host's own type, so one that wipes itself on drop still does.
    pub fn hand_over_secret<F: std::ops::Deref<Target = String>>(
        &'static self,
        method: &str,
        frame: impl Fn(u64) -> Result<F, String>,
        local: impl Fn(&str) -> Result<(), String>,
        note: impl Fn(HandoverNote<'_>),
    ) {
        self.hand_over(
            HANDOVER_RETRY,
            |id, to_engine| {
                route_secret(
                    &frame(id)?,
                    to_engine,
                    |frame| self.call_secret(method, frame),
                    &local,
                )
            },
            note,
        );
    }

    fn note_lost(&'static self, epoch: u64, reason: &str) {
        let mut gate = self.lock();
        if gate.connected && gate.epoch == epoch {
            gate.connected = false;
            gate.epoch += 1;
            drop(gate);
            self.pool().discard_all();
            self.host.note(ResidentNote::Detached(reason));
        } else {
            drop(gate);
        }
        self.changed.notify_all();
    }

    fn attached(&self, _probed: Client) {
        {
            let mut gate = self.lock();
            if gate.mode != Mode::Resident {
                return;
            }
            gate.connected = true;
        }
        self.changed.notify_all();
        self.host.note(ResidentNote::Attached { first: false });
    }

    fn fallback(&self, app: &AppHandle<H::Runtime>) -> bool {
        if self.fallback_blocked.load(Ordering::SeqCst) {
            return false;
        }
        if !self.host.claim_local() {
            self.fallback_blocked.store(true, Ordering::SeqCst);
            return false;
        }
        self.lock().mode = Mode::Local;
        self.changed.notify_all();
        self.host.start_local(app);
        true
    }

    fn supervise(&self, app: AppHandle<H::Runtime>) {
        let mut lost_at: Option<Instant> = None;
        loop {
            {
                let mut gate = self.lock();
                loop {
                    if gate.mode != Mode::Resident {
                        return;
                    }
                    if !gate.connected {
                        break;
                    }
                    lost_at = None;
                    gate = self.wait(gate);
                }
            }
            let since = *lost_at.get_or_insert_with(Instant::now);
            match self.probe() {
                Probe::Ready(client) => {
                    self.attached(*client);
                    lost_at = None;
                    continue;
                }
                Probe::Starting => {}
                Probe::Absent | Probe::Refused(_) => {
                    if since.elapsed() >= self.options.fallback_after
                        && !self.host.engine_expected()
                        && self.fallback(&app)
                    {
                        return;
                    }
                }
            }
            let step = if since.elapsed() < Duration::from_secs(60) {
                1
            } else {
                3
            };
            rightkit_wait::named("the next engine look").settle(Duration::from_secs(step));
        }
    }

    fn pump(&'static self, app: AppHandle<H::Runtime>) {
        let mut after = 0u64;
        loop {
            let epoch = {
                let mut gate = self.lock();
                loop {
                    if gate.mode != Mode::Resident {
                        return;
                    }
                    if gate.connected {
                        break gate.epoch;
                    }
                    gate = self.wait(gate);
                }
            };
            let client = match self.connect(None) {
                Ok(client) => client,
                Err(_) => {
                    self.note_lost(epoch, "events connect");
                    rightkit_wait::named("the engine events connection to retry")
                        .settle(Duration::from_secs(1));
                    continue;
                }
            };
            let ended = client.call_large(
                "events.subscribe",
                json!({ "after": after }),
                &mut |frame| {
                    if let Some(next) = frame["next"].as_u64() {
                        after = next;
                    }
                    if let Some(topic) = frame["topic"].as_str() {
                        self.host
                            .forward_event(&app, topic, frame["payload"].clone());
                    }
                },
            );
            if let Err(error) = ended {
                self.note_lost(epoch, &error.code);
            }
            rightkit_wait::named("the events pump to reconnect").settle(Duration::from_secs(1));
        }
    }

    /// Start the supervisor and the event relay.
    pub fn start(&'static self, app: AppHandle<H::Runtime>) {
        let events = app.clone();
        self.host
            .spawn("hub-attach", Box::new(move || self.supervise(app)));
        self.host
            .spawn("hub-attach-events", Box::new(move || self.pump(events)));
    }

    fn current_epoch(&self) -> Result<u64, String> {
        let gate = self.lock();
        if gate.mode != Mode::Resident || !gate.connected {
            return Err(self.options.starting.to_string());
        }
        Ok(gate.epoch)
    }

    fn failed(&'static self, epoch: u64, error: ServiceError) -> String {
        let code = error.code.clone();
        let (message, lost) = classify(&self.options, error);
        if lost {
            self.note_lost(epoch, &code);
        }
        message
    }

    /// Call the engine.
    pub fn call(&'static self, method: &str, params: Value) -> Result<Value, String> {
        let epoch = self.current_epoch()?;
        match self
            .pool()
            .call_with_policy(method, params, self.call_policy(method), &mut |_| {})
        {
            Ok(value) => Ok(value),
            Err(error) => Err(self.failed(epoch, error)),
        }
    }

    /// Call the engine with a secret body that never becomes JSON.
    pub fn call_secret(&'static self, method: &str, secret: &[u8]) -> Result<(), String> {
        let epoch = self.current_epoch()?;
        match self
            .pool()
            .call_secret(method, secret, self.call_policy(method).request_deadline)
        {
            Ok(_) => Ok(()),
            Err(error) => Err(self.failed(epoch, error)),
        }
    }

    /// [`ResidentAttach::remote`] for a command only an engine can answer: `refusal` without one.
    pub async fn remote_only<T: Send + 'static>(
        &'static self,
        method: &'static str,
        params: Value,
        refusal: &str,
    ) -> Result<Reply<T>, String> {
        self.require_resident(refusal)?;
        self.remote(method, params).await
    }

    /// Call the engine for a command, on the blocking pool.
    pub async fn remote<T: Send + 'static>(
        &'static self,
        method: &'static str,
        params: Value,
    ) -> Result<Reply<T>, String> {
        blocking(move || self.call(method, params).map(Reply::Remote)).await
    }

    /// Answer a command from the engine while there is one, else with `local`.
    pub async fn route<T, F>(
        &'static self,
        method: &'static str,
        params: Value,
        local: F,
    ) -> Result<Reply<T>, String>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, String> + Send + 'static,
    {
        if self.resident() {
            return self.remote(method, params).await;
        }
        blocking(local).await.map(Reply::Local)
    }

    /// [`ResidentAttach::route`] for local work that must hold a ticket before it is queued:
    /// `begin` runs on the calling task, only without an engine, and `run` takes its ticket to
    /// the blocking pool.
    pub async fn route_ticketed<K, T, B, F>(
        &'static self,
        method: &'static str,
        params: Value,
        begin: B,
        run: F,
    ) -> Result<Reply<T>, String>
    where
        K: Send + 'static,
        T: Send + 'static,
        B: FnOnce() -> Result<K, String> + Send,
        F: FnOnce(K) -> Result<T, String> + Send + 'static,
    {
        ticketed(self.resident(), self.remote(method, params), begin, run).await
    }
}

/// `remote` does nothing until it is awaited, so local work never calls the engine.
async fn ticketed<K, T>(
    resident: bool,
    remote: impl std::future::Future<Output = Result<Reply<T>, String>>,
    begin: impl FnOnce() -> Result<K, String>,
    run: impl FnOnce(K) -> Result<T, String> + Send + 'static,
) -> Result<Reply<T>, String>
where
    K: Send + 'static,
    T: Send + 'static,
{
    if resident {
        return remote.await;
    }
    let ticket = begin()?;
    blocking(move || run(ticket)).await.map(Reply::Local)
}

/// A child this process runs itself while no engine does. Keep it in a `static`.
pub struct LocalChild<T>(Mutex<Option<T>>);

impl<T> Default for LocalChild<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> LocalChild<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn slot(&self) -> MutexGuard<'_, Option<T>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `start` and keeps what it returns, unless a child is already held.
    pub fn start(&self, start: impl FnOnce() -> Option<T>) {
        let mut slot = self.slot();
        if slot.is_none() {
            *slot = start();
        }
    }

    /// Runs `work` while the child cannot be taken; `false` when there is none.
    pub fn with_held(&self, work: impl FnOnce(&T)) -> bool {
        self.slot().as_ref().map(work).is_some()
    }

    pub fn take(&self) -> Option<T> {
        self.slot().take()
    }
}

impl<T> LocalChild<T> {
    /// [`LocalChild::start`] only in the process that owns the instance claim.
    pub fn start_if_owner(&self, claim: Claim, start: impl FnOnce() -> Option<T>) {
        if claim == Claim::Owned {
            self.start(start);
        }
    }
}

/// What restarting a child came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildRestart {
    /// This process held it and restarted it.
    Local,
    /// The engine took the request.
    Engine,
    /// Neither: the engine call failed.
    Failed,
}

impl<H: ResidentHost> ResidentAttach<H> {
    /// Restarts the child this process holds, else asks the engine to with `method`.
    pub fn restart_child<T>(
        &'static self,
        child: &LocalChild<T>,
        restart: impl FnOnce(&T),
        method: &str,
    ) -> ChildRestart {
        if child.with_held(restart) {
            return ChildRestart::Local;
        }
        match self.call(method, serde_json::json!({})) {
            Ok(_) => ChildRestart::Engine,
            Err(_) => ChildRestart::Failed,
        }
    }
}

/// Whether this process may run the local fallback: no other process holds the instance claim.
pub fn may_fall_back(claim: Claim) -> bool {
    claim != Claim::Taken
}

/// An engine topic as a webview event name: what Tauri refuses in a name becomes `:`.
pub fn webview_event(topic: &str) -> String {
    topic
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '/' | ':' | '_') {
                c
            } else {
                ':'
            }
        })
        .collect()
}

/// Blocks, looking every `every`, until no window has been visible for `after`; returns how long
/// they have been hidden.
pub fn wait_until_hidden<R: Runtime>(
    app: &AppHandle<R>,
    every: Duration,
    after: Duration,
) -> Duration {
    let mut hidden_since: Option<Instant> = None;
    loop {
        rightkit_wait::named("every window to stay hidden").settle(every);
        let visible = tauri::Manager::webview_windows(app)
            .values()
            .any(|window| window.is_visible().unwrap_or(true));
        if visible {
            hidden_since = None;
            continue;
        }
        let hidden = hidden_since.get_or_insert_with(Instant::now).elapsed();
        if hidden >= after {
            return hidden;
        }
    }
}

/// Ends the application once no window has been visible for `after`, looking every `every`.
/// `before_exit` hears how long they were hidden.
pub fn exit_when_hidden<R: Runtime>(
    app: AppHandle<R>,
    every: Duration,
    after: Duration,
    before_exit: impl FnOnce(Duration) + Send + 'static,
) {
    std::thread::spawn(move || {
        before_exit(wait_until_hidden(&app, every, after));
        app.exit(0);
    });
}

/// [`exit_when_hidden`] for a window process that stands in for the engine: it stays while the
/// application `held` it resident for another reason, and unless it owns the instance claim.
pub fn exit_when_hidden_if_owner<R: Runtime>(
    app: AppHandle<R>,
    held: bool,
    claim: impl FnOnce() -> Claim,
    every: Duration,
    after: Duration,
    before_exit: impl FnOnce(Duration) + Send + 'static,
) {
    if held || claim() != Claim::Owned {
        return;
    }
    exit_when_hidden(app, every, after, before_exit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_child_starts_once_until_it_is_taken() {
        let child = LocalChild::new();
        assert!(!child.with_held(|_: &u8| {}));
        child.start(|| Some(1));
        child.start(|| Some(2));
        assert!(child.with_held(|held| assert_eq!(*held, 1)));
        assert_eq!(child.take(), Some(1));
        assert_eq!(child.take(), None);
    }

    #[test]
    fn ticketed_work_takes_its_ticket_only_without_an_engine_and_before_it_runs() {
        fn outcome(
            resident: bool,
            begun: Result<u8, String>,
        ) -> (Result<Value, String>, Vec<&'static str>) {
            static STEPS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
            let step =
                |name: &'static str| STEPS.lock().unwrap_or_else(|e| e.into_inner()).push(name);
            let reply = tauri::async_runtime::block_on(ticketed(
                resident,
                async move {
                    step("remote");
                    Ok(Reply::Remote(json!("engine")))
                },
                move || {
                    step("begin");
                    begun
                },
                move |ticket: u8| {
                    step("run");
                    Ok(ticket)
                },
            ));
            let value = reply.map(|reply| serde_json::to_value(reply).unwrap_or_default());
            let steps = std::mem::take(&mut *STEPS.lock().unwrap_or_else(|e| e.into_inner()));
            (value, steps)
        }

        assert_eq!(outcome(true, Ok(7)), (Ok(json!("engine")), vec!["remote"]));
        assert_eq!(outcome(false, Ok(7)), (Ok(json!(7)), vec!["begin", "run"]));
        assert_eq!(
            outcome(false, Err("refused".to_string())),
            (Err("refused".to_string()), vec!["begin"])
        );
    }

    #[test]
    fn a_reply_is_the_bare_value_either_way() {
        let local: Reply<u8> = Reply::Local(3);
        let remote: Reply<u8> = Reply::Remote(json!({ "a": 1 }));
        assert_eq!(serde_json::to_value(local).ok(), Some(json!(3)));
        assert_eq!(serde_json::to_value(remote).ok(), Some(json!({ "a": 1 })));
    }

    const OPTIONS: ResidentOptions = ResidentOptions {
        record_file: "resident.json",
        ui_lock_file: "ui.lock",
        fresh: Duration::from_secs(30),
        fallback_after: Duration::from_secs(45),
        claim_race: Duration::from_millis(1500),
        connections: 2,
        probe_deadline: Duration::from_secs(10),
        quick_deadline: Duration::from_secs(30),
        quick: &["status"],
        starting: "starting",
        lost: "lost",
        busy: "busy",
        coded: &["pin_wrong"],
    };

    fn seen(code: &str, message: &str) -> (String, bool) {
        classify(&OPTIONS, ServiceError::new(code, message.to_string()))
    }

    #[test]
    fn a_missing_engine_and_a_cut_connection_drop_the_link() {
        assert_eq!(seen("engine_starting", "x"), ("starting".to_string(), true));
        assert_eq!(
            seen(ERROR_HOST_IDENTITY, "x"),
            ("starting".to_string(), true)
        );
        assert_eq!(
            seen(ERROR_CONNECTION_CLOSED, "x"),
            ("lost".to_string(), true)
        );
        assert_eq!(seen(ERROR_TIMEOUT, "request"), ("lost".to_string(), true));
    }

    #[test]
    fn the_standard_methods_and_codes_need_no_entry_of_their_own() {
        assert!(OPTIONS.is_quick("status"));
        assert!(OPTIONS.is_quick("remote.unlock.pin.status"));
        assert!(!OPTIONS.is_quick("scan"));
        assert_eq!(
            seen("unlock_needs_auth", "no"),
            ("unlock_needs_auth: no".to_string(), false)
        );
    }

    #[test]
    fn a_secret_frame_goes_to_one_side_only() {
        let engine = route_secret(
            "f",
            true,
            |frame| Err(format!("engine {}", frame.len())),
            |_| panic!("not local"),
        );
        assert_eq!(engine, Err("engine 1".to_string()));
        let local = route_secret(
            "f",
            false,
            |_| panic!("not the engine"),
            |frame| Err(format!("local {frame}")),
        );
        assert_eq!(local, Err("local f".to_string()));
    }

    #[test]
    fn an_engine_is_promised_by_its_path_or_the_argument() {
        let args = |list: &[&str]| {
            list.iter()
                .map(|arg| arg.to_string())
                .collect::<Vec<_>>()
                .into_iter()
        };
        assert!(engine_promised(Some(Path::new("engine")), args(&[])));
        assert!(engine_promised(None, args(&["app", ENGINE_EXPECTED_ARG])));
        assert!(!engine_promised(None, args(&["app"])));
        let (_, path) = bundled_engine("engine");
        assert_eq!(path.file_stem().and_then(|s| s.to_str()), Some("engine"));
    }

    #[test]
    fn a_full_pool_and_the_engines_own_errors_keep_the_link() {
        assert_eq!(
            seen(ERROR_TIMEOUT, "pool slot wait expired"),
            ("busy".to_string(), false)
        );
        assert_eq!(
            seen("pin_wrong", "no"),
            ("pin_wrong: no".to_string(), false)
        );
        assert_eq!(seen("other", "plain"), ("plain".to_string(), false));
    }
}
