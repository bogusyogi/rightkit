//! Engine command contract: one dispatcher serves both transports.
//!
//! stdio (`serve`): JSON-lines frames (`rightkit-sidecar`).
//!   out once: `{"type":"hello","engine","version","contract_version"}`
//!   in:  `{"type":"request","id":<u64>,"method":"..","params":{..}}`
//!   out: `{"type":"event","id":<request id>,"event":{..}}` zero or more, then exactly one
//!        `{"type":"response","id","ok":true,"result":{..}}` or
//!        `{"type":"response","id","ok":false,"error":{"code","message"}}`.
//!
//! Errors carry `retryable` (a retryable error means resubmitting can succeed,
//! e.g. `host_handoff`). A request may set `cancel_on_disconnect: true` on
//! `job.submit|run`: if the client connection closes while the job runs, the
//! job is cancelled (`CommandSet::connection_closed`).
//! CLI (`run_cli`): `<words> [--input <json>|-] [--dry-run] [--wait]
//!   [--wait-timeout <s>] [--request-id <id>]`; pretty JSON result on stdout
//!   (exit 0) or `{"error":{"code","message"}}` (exit 1; 2 for usage); progress
//!   events are NDJSON lines on stderr.

use std::io::{self, BufRead, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rightkit_sidecar::wire::{Frame, WireError};
use rightkit_sidecar::{
    encode_json_line, read_json_line_or_oversized, write_json_line, FrameError, Incoming,
    ReadLimits,
};
use serde_json::{json, Value};

use crate::error::{JobError, JobResult};

pub use crate::wire::{finite_frame_limit, CONTRACT_VERSION, DEFAULT_FRAME_LIMIT};

/// Receives event values emitted while a command runs.
pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;

/// A group of commands. Apps implement this for product commands and add
/// `JobCommands` from the `contract` feature for the shared `job.*` surface.
pub trait CommandSet: Send + Sync {
    fn methods(&self) -> Vec<String>;
    /// Long-running requests run on their own thread so others stay live.
    fn is_long(&self, _method: &str, _params: &Value) -> bool {
        false
    }
    /// The write declaration of `method`, asked only under a dry run. `Ok(Some(input))`: the
    /// method writes, so the dispatcher answers
    /// `{"dry_run":true,"would":{"command":method,"input":input}}` and runs neither
    /// [`CommandSet::call`] nor [`CommandSet::call_conn`]. `input` is shown to the caller: leave
    /// secrets and raw bodies out of it. `Err` refuses the request; a check the call makes before
    /// it writes (a role, a data folder) must be repeated here to apply to a dry run.
    /// `Ok(None)` (the default): the call runs and honours `dry_run` itself.
    fn dry_run_input(&self, _method: &str, _params: &Value) -> JobResult<Option<Value>> {
        Ok(None)
    }
    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value>;
    /// Like [`CommandSet::call`] but told which client connection asked (`0` for
    /// stdio and the CLI), so disconnect can be tied to the request.
    fn call_conn(
        &self,
        _conn: u64,
        method: &str,
        params: &Value,
        dry_run: bool,
        emit: &Sink,
    ) -> JobResult<Value> {
        self.call(method, params, dry_run, emit)
    }
    /// A client connection closed (possibly while its request was still running).
    fn connection_closed(&self, _conn: u64) {}
    /// Called once when the engine is shutting down or stdin closed.
    fn shutdown(&self) {}
}

/// Sends unsolicited events (`{"type":"event","event":{..}}`, no `id`) on the connection
/// [`serve`] / [`serve_report`] is serving, from any thread. Get one from
/// [`Dispatcher::event_emitter`] before the dispatcher is moved into `serve`; clones share the
/// binding.
///
/// The frame is the one a request's events use minus the `id`, which
/// `EngineClient` delivers as an unsolicited event (it never counts as
/// progress of a call). Frames and responses are written whole under one lock, so an emitted event
/// never interleaves with another frame. Nothing is queued: an event emitted while no connection
/// is being served is refused, not held. The first frame on a connection is still `hello`: the
/// emitter binds after it is written.
#[derive(Clone, Default)]
pub struct EventEmitter {
    inner: Arc<EmitterInner>,
}

#[derive(Default)]
struct EmitterInner {
    bound: Mutex<Option<Bound>>,
    next: AtomicU64,
}

struct Bound {
    token: u64,
    sink: Sink,
    limit: usize,
}

/// Unbinds its connection when `serve_report` returns, however it returns.
struct BoundGuard {
    inner: Arc<EmitterInner>,
    token: u64,
}

impl Drop for BoundGuard {
    fn drop(&mut self) {
        let mut bound = self.inner.bound.lock().unwrap_or_else(|p| p.into_inner());
        // A later serve may have bound since; leave that one.
        if bound.as_ref().is_some_and(|b| b.token == self.token) {
            *bound = None;
        }
    }
}

impl EventEmitter {
    /// True while a connection is being served.
    pub fn is_connected(&self) -> bool {
        self.inner
            .bound
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// Sends `event` as an unsolicited event frame. Refused with `not_serving` when no connection
    /// is being served, and with `frame_too_large` / `bad_input` when the frame exceeds the
    /// dispatcher's frame limit or cannot be written as one line; nothing is written then.
    /// Delivery to a peer that has already gone is not reported (the connection ends the serve).
    pub fn emit(&self, event: Value) -> JobResult<()> {
        self.send(Frame::event(None, event).to_value(true))
    }

    /// As [`Self::emit`], with the event frame carrying a top-level `session_id` so a client can
    /// route it to one session (subscribers receive the frame whole).
    pub fn emit_for_session(&self, session_id: &str, event: Value) -> JobResult<()> {
        let frame = Frame::Event {
            id: None,
            session_id: Some(session_id.to_string()),
            event,
        };
        self.send(frame.to_value(true))
    }

    fn send(&self, frame: Value) -> JobResult<()> {
        let (sink, limit) = {
            let bound = self.inner.bound.lock().unwrap_or_else(|p| p.into_inner());
            match bound.as_ref() {
                Some(b) => (Arc::clone(&b.sink), b.limit),
                None => {
                    return Err(JobError::new(
                        "not_serving",
                        "no connection is being served; the event was not sent",
                    ))
                }
            }
        };
        match encode_json_line(&frame, limit) {
            Ok(_) => {}
            Err(FrameError::TooLarge { limit }) => {
                return Err(JobError::new(
                    "frame_too_large",
                    format!("event frame exceeds {limit} bytes"),
                ))
            }
            Err(e) => return Err(JobError::new("bad_input", format!("event frame: {e}"))),
        }
        sink(frame);
        Ok(())
    }

    fn bind(&self, sink: Sink, limit: usize) -> BoundGuard {
        let token = self.inner.next.fetch_add(1, Ordering::Relaxed) + 1;
        *self.inner.bound.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(Bound { token, sink, limit });
        BoundGuard {
            inner: Arc::clone(&self.inner),
            token,
        }
    }
}

/// Replaces the built-in `doctor` payload. Gets `dry_run` and the method list.
pub type DoctorFn = Arc<dyn Fn(bool, &[String]) -> Value + Send + Sync>;

pub struct Dispatcher {
    engine: String,
    version: String,
    sets: Vec<Arc<dyn CommandSet>>,
    frame_limit: usize,
    builtins: Vec<&'static str>,
    doctor: Option<DoctorFn>,
    cli_targets: Vec<(String, String)>,
    error_retryable: bool,
    drain_timeout: Option<Duration>,
    aliases: Vec<(String, String)>,
    method_meta: Vec<(String, Value)>,
    request_dry_run: bool,
    doctor_readiness: Option<ReadinessFn>,
    error_redactor: Option<ErrorRedactor>,
    emitter: EventEmitter,
    hello_fields: Vec<(String, Value)>,
    /// Requests being run now, and the most that ran at once ([`Dispatcher::queue_depth`]).
    active: std::sync::atomic::AtomicUsize,
    active_peak: std::sync::atomic::AtomicUsize,
    max_in_flight: Option<usize>,
    init_method: Option<String>,
    initialised: std::sync::atomic::AtomicBool,
}

/// Decrements the dispatcher's active count when a request ends, however it ends.
struct ActiveGuard<'a>(&'a std::sync::atomic::AtomicUsize);

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Judges a `doctor` report: `true` when the app is ready. See [`Dispatcher::with_doctor_readiness`].
pub type ReadinessFn = Arc<dyn Fn(&Value) -> bool + Send + Sync>;

/// Rewrites every error the dispatcher returns, given the method and its params. See
/// [`Dispatcher::with_error_redactor`].
pub type ErrorRedactor = Arc<dyn Fn(&str, &Value, JobError) -> JobError + Send + Sync>;

pub struct Outcome {
    pub response: Value,
    pub shutdown: bool,
}

fn ok(id: u64, result: Value) -> Value {
    Frame::ok(id, result).to_value(true)
}
fn err(id: u64, code: &str, message: &str) -> Value {
    Frame::err(id, WireError::new(code, message)).to_value(true)
}
fn err_job(id: u64, e: &JobError, retryable: bool) -> Value {
    let error = WireError {
        code: e.code.clone(),
        message: e.message.clone(),
        retryable: e.retryable,
        details: e.details().cloned(),
    };
    Frame::err(id, error).to_value(retryable)
}

/// `internal` error for a panic while serving `method`.
fn panic_error(method: &str, p: &(dyn std::any::Any + Send)) -> JobError {
    let msg = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into());
    JobError::new("internal", format!("{method} panicked: {msg}"))
}

const BUILTINS: [&str; 3] = ["ping", "doctor", "shutdown"];

impl Dispatcher {
    pub fn new(engine: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            engine: engine.into(),
            version: version.into(),
            sets: vec![],
            frame_limit: DEFAULT_FRAME_LIMIT,
            builtins: BUILTINS.to_vec(),
            doctor: None,
            cli_targets: vec![],
            error_retryable: true,
            drain_timeout: None,
            aliases: vec![],
            method_meta: vec![],
            request_dry_run: false,
            doctor_readiness: None,
            error_redactor: None,
            emitter: EventEmitter::default(),
            hello_fields: vec![],
            active: std::sync::atomic::AtomicUsize::new(0),
            active_peak: std::sync::atomic::AtomicUsize::new(0),
            max_in_flight: None,
            init_method: None,
            initialised: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Requests the dispatcher is running right now: the depth of the work it holds. The
    /// dispatcher queues nothing of its own (each request runs on its connection's thread), so
    /// this is the queue a host sees when requests arrive faster than commands finish. Read as a
    /// number; no lock is taken (rightkit#1280).
    pub fn queue_depth(&self) -> usize {
        self.active.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The most requests that were running at once since the dispatcher was built.
    pub fn queue_depth_peak(&self) -> usize {
        self.active_peak.load(std::sync::atomic::Ordering::SeqCst)
    }
    /// A handle for events this engine sends on its own initiative, with no request behind them
    /// (see [`EventEmitter`]). Take it before the dispatcher moves into `serve`; clones share the
    /// connection `serve` binds.
    pub fn event_emitter(&self) -> EventEmitter {
        self.emitter.clone()
    }
    /// Drop a built-in (`ping`, `doctor`, `shutdown`) so an app command set
    /// can own that method name, or so it is not served at all.
    pub fn without_builtin(mut self, name: &str) -> Self {
        self.builtins.retain(|b| *b != name);
        self
    }
    /// Serve the app's own `doctor` payload from the built-in.
    pub fn with_doctor(mut self, f: DoctorFn) -> Self {
        self.doctor = Some(f);
        self
    }
    /// Opt-in (default off): a request whose top-level `params.dry_run` is the JSON boolean
    /// `true` runs as a dry run, in addition to the process-wide flag (`--dry-run`, `serve`'s
    /// argument). Other values are ignored, so one live `serve` session can preview single
    /// requests. Off keeps the 0.5.x behaviour byte-identical.
    pub fn with_request_dry_run(mut self) -> Self {
        self.request_dry_run = true;
        self
    }
    /// Opt-in: `run_cli` runs the canonical `doctor` method, prints its report, and exits 1 when
    /// `f(&report)` is false (0 otherwise). Stdio `serve` and the window `doctor` frame are
    /// unchanged. Without it `run_cli` always exits 0 for an `Ok` report.
    pub fn with_doctor_readiness(mut self, f: ReadinessFn) -> Self {
        self.doctor_readiness = Some(f);
        self
    }
    /// Applies `f` to every error the dispatcher returns (window frames and `run_cli`), so an
    /// app that must not echo secret input values passes its redaction once, here.
    pub fn with_error_redactor(mut self, f: ErrorRedactor) -> Self {
        self.error_redactor = Some(f);
        self
    }
    /// The dry-run flag one request runs under: the process flag, or the request's own
    /// `params.dry_run` when [`Self::with_request_dry_run`] is on.
    fn effective_dry_run(&self, dry_run: bool, params: &Value) -> bool {
        dry_run
            || (self.request_dry_run
                && params.get("dry_run").and_then(Value::as_bool) == Some(true))
    }
    /// CLI: the positional word after a method whose first segment is
    /// `prefix` fills `key` (defaults: `job` -> `job_id`, `artifact` -> `artifact_id`).
    pub fn with_cli_target(mut self, prefix: impl Into<String>, key: impl Into<String>) -> Self {
        self.cli_targets.push((prefix.into(), key.into()));
        self
    }
    /// Whether response `error` objects carry `retryable` (default `true`).
    /// `false` serves `{code, message}` for an app with that wire shape.
    pub fn with_error_retryable(mut self, yes: bool) -> Self {
        self.error_retryable = yes;
        self
    }
    /// Bound how long [`serve`] waits for running long requests after the connection ended (EOF
    /// or `shutdown`): the connection-closed and shutdown hooks run first, then `serve` waits at
    /// most `timeout` for the request threads and returns, leaving any still running detached
    /// ([`serve_report`] says how many). Default: wait for all of them, however long. A detached
    /// request keeps running; cancellation stays cooperative and is not proof it stopped.
    pub fn with_drain_timeout(mut self, timeout: Duration) -> Self {
        self.drain_timeout = Some(timeout);
        self
    }
    /// Opt-in (default: no cap): run at most `max` requests at once. A request past that is not
    /// run and answers a retryable `busy`, so a runaway caller cannot start work without bound.
    /// `shutdown` is never refused: [`serve`] ends the session whatever it answers. Nor is `ping`: a
    /// supervisor's health check must not read a busy engine as a dead one.
    pub fn with_max_in_flight(mut self, max: usize) -> Self {
        self.max_in_flight = Some(max);
        self
    }
    /// Opt-in: `method` initialises the engine and succeeds at most once in this dispatcher's
    /// life. A later call, under its name or an alias, is not run and answers
    /// `already_initialised`, so whoever can send frames cannot replace the settings of a running
    /// engine. A call that returns an error does not count; one that panics does, since it may
    /// have applied part of its work.
    pub fn with_init_method(mut self, method: impl Into<String>) -> Self {
        self.init_method = Some(method.into());
        self
    }
    /// Serve `alias` as another name of `method`, on the window frames and on the CLI alike (the
    /// CLI joins words with `.`, so `alias` is the dotted form). The command table stays one:
    /// the alias is not a second method, `methods()` does not list it, and a name that a command
    /// set or built-in already serves is never shadowed by an alias. CodeRight's registry aliases map here.
    pub fn with_alias(mut self, alias: impl Into<String>, method: impl Into<String>) -> Self {
        self.aliases.push((alias.into(), method.into()));
        self
    }
    /// Attach app-owned metadata (help text, categories, flags) to a method. It is served in the
    /// built-in `doctor` payload under `method_meta` and read with [`Self::method_meta`]; the
    /// dispatcher does not interpret it. Ember's command metadata maps here.
    pub fn with_method_meta(mut self, method: impl Into<String>, meta: Value) -> Self {
        self.method_meta.push((method.into(), meta));
        self
    }
    /// Metadata attached to `method` by [`Self::with_method_meta`] (the latest, when set twice).
    pub fn method_meta(&self, method: &str) -> Option<&Value> {
        self.method_meta
            .iter()
            .rev()
            .find(|(m, _)| m == method)
            .map(|(_, v)| v)
    }
    /// `(alias, method)` pairs, in registration order.
    pub fn aliases(&self) -> &[(String, String)] {
        &self.aliases
    }
    /// The served method `name` stands for: itself when it is served, else the method an alias
    /// names when that is served.
    fn canonical(&self, name: &str) -> Option<String> {
        if self.methods().iter().any(|m| m == name) {
            return Some(name.to_string());
        }
        let (_, target) = self.aliases.iter().find(|(a, _)| a == name)?;
        self.methods()
            .iter()
            .any(|m| m == target)
            .then(|| target.clone())
    }
    fn has_builtin(&self, m: &str) -> bool {
        self.builtins.contains(&m)
    }
    pub fn with(mut self, set: Arc<dyn CommandSet>) -> Self {
        self.sets.push(set);
        self
    }
    /// Largest frame read or written; bounded to `MAX_FRAME_LIMIT` (`usize::MAX` gives the ceiling).
    pub fn with_frame_limit(mut self, limit: usize) -> Self {
        self.frame_limit = finite_frame_limit(limit);
        self
    }
    /// The frame limit this dispatcher serves with.
    pub fn frame_limit(&self) -> usize {
        self.frame_limit
    }
    /// Extra top-level fields for the hello frame (an engine instance id, build info). `type`,
    /// `engine`, `version` and `contract_version` are the dispatcher's own and are not
    /// overridden; a later call with the same key replaces the earlier value.
    pub fn with_hello_fields(
        mut self,
        fields: impl IntoIterator<Item = (impl Into<String>, Value)>,
    ) -> Self {
        for (k, v) in fields {
            let k = k.into();
            if matches!(
                k.as_str(),
                "type" | "engine" | "version" | "contract_version"
            ) {
                continue;
            }
            match self.hello_fields.iter_mut().find(|(have, _)| *have == k) {
                Some(slot) => slot.1 = v,
                None => self.hello_fields.push((k, v)),
            }
        }
        self
    }
    pub fn hello(&self) -> Value {
        let mut hello = Frame::Hello {
            engine: self.engine.clone(),
            version: self.version.clone(),
            contract_version: CONTRACT_VERSION,
        }
        .to_value(true);
        for (k, v) in &self.hello_fields {
            hello[k.as_str()] = v.clone();
        }
        hello
    }
    /// Served method names. A built-in that a command set also registers is
    /// listed once and served by the command set.
    pub fn methods(&self) -> Vec<String> {
        let mut m: Vec<String> = Vec::new();
        for b in &self.builtins {
            if self.set_for(b).is_none() {
                m.push(b.to_string());
            }
        }
        for s in &self.sets {
            m.extend(s.methods());
        }
        m
    }
    fn set_for(&self, method: &str) -> Option<&Arc<dyn CommandSet>> {
        self.sets
            .iter()
            .find(|s| s.methods().iter().any(|m| m == method))
    }
    fn is_long(&self, method: &str, params: &Value) -> bool {
        let canonical = self.canonical(method);
        let method = canonical.as_deref().unwrap_or(method);
        self.set_for(method)
            .is_some_and(|s| s.is_long(method, params))
    }
    fn shutdown_all(&self) {
        for s in &self.sets {
            s.shutdown();
        }
    }

    /// Run one method (shared by both transports).
    pub fn call(
        &self,
        method: &str,
        params: &Value,
        dry_run: bool,
        emit: &Sink,
    ) -> JobResult<Value> {
        self.call_conn(0, method, params, dry_run, emit)
    }

    /// A client connection closed: let command sets cancel what was tied to it.
    pub fn connection_closed(&self, conn: u64) {
        for s in &self.sets {
            s.connection_closed(conn);
        }
    }

    /// Run one method on behalf of connection `conn`.
    ///
    /// A command set that registers a built-in name (`doctor`, `ping`,
    /// `shutdown`) takes precedence over the built-in; the built-in answers
    /// only when no set provides the method. A panic in a command set (or a
    /// `with_doctor` callback) is caught and returned as an `internal` error,
    /// so every request still gets exactly one response.
    pub fn call_conn(
        &self,
        conn: u64,
        method: &str,
        params: &Value,
        dry_run: bool,
        emit: &Sink,
    ) -> JobResult<Value> {
        let dry_run = self.effective_dry_run(dry_run, params);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.call_admitted(conn, method, params, dry_run, emit)
        }))
        .unwrap_or_else(|p| Err(panic_error(method, p.as_ref())));
        match (&self.error_redactor, result) {
            (Some(redact), Err(e)) => Err(redact(method, params, e)),
            (_, result) => result,
        }
    }

    /// [`Self::call_inner`] behind the in-flight cap and the once-only init method.
    fn call_admitted(
        &self,
        conn: u64,
        method: &str,
        params: &Value,
        dry_run: bool,
        emit: &Sink,
    ) -> JobResult<Value> {
        use std::sync::atomic::Ordering::SeqCst;
        let canonical = (self.max_in_flight.is_some() || self.init_method.is_some())
            .then(|| self.canonical(method))
            .flatten();
        let name = canonical.as_deref().unwrap_or(method);
        let max = self
            .max_in_flight
            .filter(|_| !matches!(name, "shutdown" | "ping"))
            .unwrap_or(usize::MAX);
        // Counted only when admitted, so a refused request never crowds out another.
        let before = self
            .active
            .fetch_update(SeqCst, SeqCst, |n| (n < max).then(|| n + 1))
            .map_err(|_| JobError::retryable("busy", "too many requests are running at once"))?;
        let _active = ActiveGuard(&self.active);
        self.active_peak.fetch_max(before + 1, SeqCst);
        // The configured name may be an alias; a dry run changes nothing, so it claims nothing.
        let init = !self.effective_dry_run(dry_run, params)
            && self.init_method.as_deref().is_some_and(|configured| {
                self.canonical(configured).as_deref().unwrap_or(configured) == name
            });
        // Claimed before the call, so two that arrive together cannot both run.
        if init && self.initialised.swap(true, SeqCst) {
            return Err(JobError::new(
                "already_initialised",
                format!("{name} was already accepted by this engine"),
            ));
        }
        let result = self.call_inner(conn, method, params, dry_run, emit);
        if init && result.is_err() {
            self.initialised.store(false, SeqCst);
        }
        result
    }

    fn call_inner(
        &self,
        conn: u64,
        method: &str,
        params: &Value,
        dry_run: bool,
        emit: &Sink,
    ) -> JobResult<Value> {
        let canonical = self.canonical(method);
        let method = canonical.as_deref().unwrap_or(method);
        if let Some(s) = self.set_for(method) {
            if dry_run {
                if let Some(input) = s.dry_run_input(method, params)? {
                    return Ok(
                        json!({"dry_run": true, "would": {"command": method, "input": input}}),
                    );
                }
            }
            return s.call_conn(conn, method, params, dry_run, emit);
        }
        match method {
            "ping" if self.has_builtin("ping") => Ok(json!({"pong": true})),
            "shutdown" if self.has_builtin("shutdown") => Ok(json!({})),
            "doctor" if self.has_builtin("doctor") => Ok(match &self.doctor {
                Some(f) => f(dry_run, &self.methods()),
                None => {
                    let mut doctor = json!({"engine": self.engine, "version": self.version,
                    "contract_version": CONTRACT_VERSION, "methods": self.methods(), "dry_run": dry_run});
                    if !self.method_meta.is_empty() {
                        let meta: serde_json::Map<String, Value> = self
                            .method_meta
                            .iter()
                            .map(|(m, v)| (m.clone(), v.clone()))
                            .collect();
                        doctor["method_meta"] = Value::Object(meta);
                    }
                    doctor
                }
            }),
            m => Err(JobError::new(
                "unknown_method",
                format!("unknown method: {m}"),
            )),
        }
    }

    /// Handle one request line; events go to `emit` as event frames.
    pub fn handle_line(&self, line: &str, dry_run: bool, emit: &Sink) -> Outcome {
        let parsed: Result<Value, _> = serde_json::from_str(line);
        match parsed {
            Ok(v) if v["type"] == "request" && v["id"].is_u64() && v["method"].is_string() => {
                self.handle_request(&v, dry_run, emit)
            }
            _ => Outcome {
                response: err(
                    0,
                    "bad_request",
                    "expected {type:request,id:u64,method:string}",
                ),
                shutdown: false,
            },
        }
    }

    fn handle_request(&self, req: &Value, dry_run: bool, emit: &Sink) -> Outcome {
        let id = req["id"].as_u64().unwrap_or(0);
        let method = req["method"].as_str().unwrap_or("");
        let frames: Sink = {
            let emit = Arc::clone(emit);
            Arc::new(move |ev| emit(Frame::event(Some(id), ev).to_value(true)))
        };
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        let response = match self.call(method, &params, dry_run, &frames) {
            Ok(v) => ok(id, v),
            Err(e) => err_job(id, &e, self.error_retryable),
        };
        Outcome {
            response,
            shutdown: self.canonical(method).as_deref() == Some("shutdown")
                && self.has_builtin("shutdown"),
        }
    }
}

/// What [`serve_report`] saw when the connection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServeReport {
    /// Long requests still running when the bounded drain ([`Dispatcher::with_drain_timeout`])
    /// passed; they were detached, not stopped. Always 0 without a drain timeout.
    pub detached: usize,
}

/// Serve frames until `shutdown` or EOF. Long requests run on threads; all are
/// joined before returning, unless the dispatcher has a drain timeout.
pub fn serve<R, W>(d: Arc<Dispatcher>, reader: R, writer: W, dry_run: bool) -> io::Result<()>
where
    R: BufRead,
    W: Write + Send + 'static,
{
    serve_report(d, reader, writer, dry_run).map(|_| ())
}

/// As [`serve`], reporting how many long requests were left running by a bounded drain.
///
/// Finished long-request threads are joined as the loop admits frames: after each frame is read,
/// every handle whose thread [`JoinHandle::is_finished`] is joined and the rest are kept, without
/// ever waiting on a running one. A resident connection therefore does not accumulate one handle
/// per completed request. The bound is not zero: the loop reaps only when a frame arrives, so
/// while it is blocked on the reader the handles retained are at most the long requests still
/// running plus those admitted since the last reap (a finished one stays until the next frame is
/// read, or until the connection ends).
pub fn serve_report<R, W>(
    d: Arc<Dispatcher>,
    mut reader: R,
    writer: W,
    dry_run: bool,
) -> io::Result<ServeReport>
where
    R: BufRead,
    W: Write + Send + 'static,
{
    let out = Arc::new(Mutex::new(writer));
    let limit = d.frame_limit;
    let emit: Sink = {
        let out = Arc::clone(&out);
        Arc::new(move |v: Value| {
            let mut w = out.lock().unwrap_or_else(|p| p.into_inner());
            let r = write_json_line(&mut *w, &v, limit).map_err(|e| e.to_string());
            if let Err(msg) = r {
                // An oversized response must still answer its request.
                if let Some(id) = v["id"].as_u64().filter(|_| v["type"] == "response") {
                    let _ = write_json_line(&mut *w, &err(id, "response_too_large", &msg), limit);
                }
            }
            let _ = w.flush();
        })
    };
    emit(d.hello());
    // After hello, so an unsolicited event never precedes it; released when this returns.
    let _emitter = d.emitter.bind(Arc::clone(&emit), limit);
    let mut buf = Vec::new();
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    let running = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
    loop {
        let frame = read_json_line_or_oversized::<_, Value>(
            &mut reader,
            &mut buf,
            limit,
            ReadLimits::default(),
        );
        // Bound retained handles by active work: join what already finished, never a running one.
        reap_finished(&mut threads);
        note_retained(threads.len());
        match frame {
            Ok(None) => break,
            // An oversized request is answered under its own id (read from the frame head) so the
            // caller fails fast instead of waiting out its timeout; the reader is back on a line
            // boundary and the loop carries on.
            Ok(Some(Incoming::Oversized(over))) => emit(err(
                over.id().unwrap_or(0),
                "frame_too_large",
                &format!(
                    "frame of {} bytes exceeded {} bytes",
                    over.bytes, over.limit
                ),
            )),
            Ok(Some(Incoming::Frame(req))) => {
                let long = req["type"] == "request"
                    && req["method"]
                        .as_str()
                        .is_some_and(|m| d.is_long(m, &req["params"]));
                if long {
                    let (d, emit) = (Arc::clone(&d), Arc::clone(&emit));
                    *running.0.lock().unwrap_or_else(|p| p.into_inner()) += 1;
                    let done = RunningGuard(Arc::clone(&running));
                    threads.push(std::thread::spawn(move || {
                        let _done = done;
                        // call_conn already converts handler panics; this also
                        // covers anything else on the thread so the request is answered.
                        let id = req["id"].as_u64().unwrap_or(0);
                        let method = req["method"].as_str().unwrap_or("").to_string();
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            d.handle_request_value(&req, dry_run, &emit).response
                        }))
                        .unwrap_or_else(|p| {
                            err_job(id, &panic_error(&method, p.as_ref()), d.error_retryable)
                        });
                        emit(r)
                    }));
                    note_retained(threads.len());
                    continue;
                }
                let o = d.handle_request_value(&req, dry_run, &emit);
                emit(o.response);
                if o.shutdown {
                    break;
                }
            }
            Err(FrameError::Io(_)) => break,
            Err(FrameError::TooLarge { limit }) => emit(err(
                0,
                "frame_too_large",
                &format!("frame exceeded {limit} bytes"),
            )),
            Err(FrameError::Json(e)) => {
                // The rejected line may hold secrets; wipe it before the buffer is reused.
                buf.iter_mut().for_each(|b| *b = 0);
                emit(err(0, "bad_request", &format!("bad frame: {e}")))
            }
            Err(FrameError::InvalidUtf8 { len }) => {
                buf.iter_mut().for_each(|b| *b = 0);
                emit(err(
                    0,
                    "bad_request",
                    &format!("bad frame: {len} bytes are not valid UTF-8"),
                ))
            }
            // The blocking reader never times out; a deadline reader ends the session.
            Err(FrameError::TimedOut { .. }) => break,
            // Only produced when a reader opts out of skipping empty lines; this loop does not.
            Err(FrameError::EmptyLine) => emit(err(0, "bad_request", "bad frame: empty line")),
            // Write-side errors; the reader never produces them, but a frame error is a bad frame.
            Err(e @ (FrameError::EmbeddedNewline | FrameError::MissingTerminator)) => {
                emit(err(0, "bad_request", &format!("bad frame: {e}")))
            }
        }
    }
    // The client is gone (EOF) or asked to shut down: cancel jobs tied to this connection first.
    d.connection_closed(0);
    d.shutdown_all();
    let Some(limit) = d.drain_timeout else {
        for t in threads {
            let _ = t.join();
        }
        return Ok(ServeReport::default());
    };
    let deadline = Instant::now() + limit;
    let (count, cv) = &*running;
    let mut n = count.lock().unwrap_or_else(|p| p.into_inner());
    while *n > 0 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        n = cv
            .wait_timeout(n, left)
            .unwrap_or_else(|p| p.into_inner())
            .0;
    }
    let detached = *n;
    drop(n);
    // A count of 0 means every `RunningGuard` dropped, not that every thread has exited, and a
    // running request never finishes by the deadline. Join only handles that report finished
    // (re-polled with a short sleep, never past the deadline); the rest drop here, detached.
    loop {
        reap_finished(&mut threads);
        let left = deadline.saturating_duration_since(Instant::now());
        if threads.is_empty() || left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(2)));
    }
    Ok(ServeReport { detached })
}

/// Join every long-request thread that has finished and keep the rest. Never waits on a thread
/// that is still running, so it is safe to call while admitting frames.
fn reap_finished(threads: &mut Vec<JoinHandle<()>>) {
    let mut i = 0;
    while i < threads.len() {
        if threads[i].is_finished() {
            let _ = threads.swap_remove(i).join();
        } else {
            i += 1;
        }
    }
}

#[inline(always)]
fn note_retained(_: usize) {}

/// Counts a running long request; decrements (and wakes the drain) when the thread ends, however
/// it ends.
struct RunningGuard(Arc<(Mutex<usize>, std::sync::Condvar)>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let mut n = self.0 .0.lock().unwrap_or_else(|p| p.into_inner());
        *n = n.saturating_sub(1);
        drop(n);
        self.0 .1.notify_all();
    }
}

impl Dispatcher {
    fn handle_request_value(&self, v: &Value, dry_run: bool, emit: &Sink) -> Outcome {
        if v["type"] == "request" && v["id"].is_u64() && v["method"].is_string() {
            self.handle_request(v, dry_run, emit)
        } else {
            Outcome {
                response: err(
                    0,
                    "bad_request",
                    "expected {type:request,id:u64,method:string}",
                ),
                shutdown: false,
            }
        }
    }
}

// ---------------------------------------------------------------- CLI ----

/// Maximum byte length accepted by [`expand_input_file`].
#[cfg(feature = "input-file")]
pub const INPUT_FILE_MAX: u64 = 1024 * 1024;

/// Expand an optional `--input-file <path>` into in-memory `--input <text>` arguments.
/// Call after application mode selection and before both `parse_flags` and `run_cli`.
/// Returns `(code, message)`, with `usage` for option conflicts and `bad_input` for file errors.
/// The returned arguments must not be placed in a subprocess argument vector or diagnostic.
#[cfg(feature = "input-file")]
pub fn expand_input_file(args: Vec<String>) -> Result<Vec<String>, (&'static str, String)> {
    let mut file_index = None;
    let mut has_input = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" | "--request-id" | "--wait-timeout" => {
                has_input |= args[i] == "--input";
                i += 1;
                if i < args.len() {
                    i += 1;
                }
            }
            "--input-file" => {
                if i + 1 >= args.len() {
                    return Err(("usage", "--input-file needs a path".into()));
                }
                if file_index.is_some() {
                    return Err(("usage", "give one of --input or --input-file, once".into()));
                }
                file_index = Some(i);
                i += 2;
            }
            _ => i += 1,
        }
    }
    let Some(index) = file_index else {
        return Ok(args);
    };
    if has_input {
        return Err(("usage", "give one of --input or --input-file, once".into()));
    }
    let path = &args[index + 1];
    let too_large = || {
        (
            "bad_input",
            format!("--input-file {path} must be a file of at most {INPUT_FILE_MAX} bytes"),
        )
    };
    let meta =
        std::fs::metadata(path).map_err(|e| ("bad_input", format!("--input-file {path}: {e}")))?;
    if !meta.is_file() || meta.len() > INPUT_FILE_MAX {
        return Err(too_large());
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|e| ("bad_input", format!("--input-file {path}: {e}")))?;
    let file = rightkit_fs::handle::open_read_nofollow(
        &canonical,
        &rightkit_fs::handle::ReadOptions::new(),
    )
    .map_err(|e| match e {
        rightkit_fs::FsError::NotAFile(_) => too_large(),
        _ => ("bad_input", format!("--input-file {path}: {e}")),
    })?;
    let meta = file
        .metadata()
        .map_err(|e| ("bad_input", format!("--input-file {path}: {e}")))?;
    if !meta.is_file() || meta.len() > INPUT_FILE_MAX {
        return Err(too_large());
    }
    let unreadable = || {
        (
            "bad_input",
            format!("--input-file {path} cannot be read as text"),
        )
    };
    let mut bytes = Vec::new();
    file.take(INPUT_FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > INPUT_FILE_MAX {
        return Err(too_large());
    }
    let text = String::from_utf8(bytes).map_err(|_| unreadable())?;
    if text == "-" {
        return Err(("bad_input", "input is not JSON".into()));
    }
    let mut out = args;
    out[index] = "--input".into();
    out[index + 1] = text;
    Ok(out)
}

#[cfg(all(test, feature = "input-file"))]
mod input_file_tests {

    use super::expand_input_file;

    #[test]
    fn option_values_are_not_expanded() {
        for option in ["--input", "--request-id", "--wait-timeout"] {
            let args = vec![option.into(), "--input-file".into()];
            assert_eq!(expand_input_file(args.clone()).unwrap(), args);
        }
    }

    #[test]
    fn file_stdin_sentinel_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        std::fs::write(&path, "-").unwrap();
        let args = vec!["--input-file".into(), path.to_string_lossy().into_owned()];
        assert_eq!(expand_input_file(args).unwrap_err().0, "bad_input");
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Flags {
    pub dry_run: bool,
    pub input: Option<String>,
    pub wait: bool,
    pub request_id: Option<String>,
    pub wait_timeout: Option<String>,
    pub words: Vec<String>,
}

pub fn parse_flags(args: impl Iterator<Item = String>) -> Flags {
    let mut f = Flags::default();
    let mut args = args;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--dry-run" => f.dry_run = true,
            "--input" => f.input = args.next(),
            "--wait" => f.wait = true,
            "--request-id" => f.request_id = args.next(),
            "--wait-timeout" => f.wait_timeout = args.next(),
            _ => f.words.push(a),
        }
    }
    f
}

fn envelope(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message}})
}

fn print(out: &mut dyn Write, v: &Value) {
    let text = serde_json::to_string_pretty(v)
        .unwrap_or_else(|_| r#"{"error":{"code":"encode","message":"json encode failed"}}"#.into());
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

/// The exit code of a finished CLI call whose runner answered `runner`. The runner answers 1 for
/// every refusal; a contract may separate a refusal the caller can fix (2) from a result nobody
/// knows (3). `printed` is the JSON the call wrote, and its `error.code` picks the class. A runner
/// code other than 1 is returned unchanged, and a code in neither list stays 1.
pub fn exit_code_for(
    runner: i32,
    printed: &[u8],
    refusal_codes: &[&str],
    unknown_codes: &[&str],
) -> i32 {
    if runner != 1 {
        return runner;
    }
    let code = serde_json::from_slice::<Value>(printed)
        .ok()
        .and_then(|value| value["error"]["code"].as_str().map(str::to_string));
    match code.as_deref() {
        Some(code) if refusal_codes.contains(&code) => 2,
        Some(code) if unknown_codes.contains(&code) => 3,
        _ => 1,
    }
}

/// Run one CLI invocation. `stdin` is read only for `--input -` (an unclosed
/// pipe attached by a caller must never block a plain command). Returns the exit code.
pub fn run_cli(
    d: &Dispatcher,
    args: impl Iterator<Item = String>,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err_out: &mut (dyn Write + Send),
) -> i32 {
    let f = parse_flags(args);
    if matches!(
        f.words.first().map(String::as_str),
        Some("--version" | "-V")
    ) {
        print(out, &json!({"version": d.version}));
        return 0;
    }
    if matches!(
        f.words.first().map(String::as_str),
        Some("--help" | "-h" | "help")
    ) {
        write_usage(d, out);
        return 0;
    }
    if let (true, Some(last)) = (f.words.len() > 1, f.words.last()) {
        if matches!(last.as_str(), "--help" | "-h") {
            let words = &f.words[..f.words.len() - 1];
            let found = (1..=words.len())
                .rev()
                .find_map(|k| d.canonical(&words[..k].join(".")));
            if let Some(method) = found {
                write_method_help(d, &method, out);
                return 0;
            }
        }
    }
    let Some((method, rest)) = (1..=f.words.len()).rev().find_map(|k| {
        let m = f.words[..k].join(".");
        d.canonical(&m).map(|m| (m, f.words[k..].to_vec()))
    }) else {
        print(
            out,
            &envelope(
                "unknown_command",
                &format!("unknown command: {}", f.words.join(" ")),
            ),
        );
        return 2;
    };
    let raw = match f.input.as_deref() {
        Some("-") => {
            let mut s = String::new();
            if let Err(e) = stdin.read_to_string(&mut s) {
                print(out, &envelope("bad_input", &format!("read stdin: {e}")));
                return 2;
            }
            Some(s)
        }
        _ => f.input.clone(),
    };
    let mut input: Value = match raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => json!({}),
        Some(t) => match serde_json::from_str(t) {
            Ok(v) => v,
            Err(e) => {
                print(
                    out,
                    &envelope("bad_input", &format!("input is not JSON: {e}")),
                );
                return 2;
            }
        },
    };
    if !input.is_object() {
        print(out, &envelope("bad_input", "input must be a JSON object"));
        return 2;
    }
    if let Some(target) = rest.first() {
        let prefix = method.split('.').next().unwrap_or("");
        let key = d
            .cli_targets
            .iter()
            .find(|(p, _)| p == prefix)
            .map(|(_, k)| k.as_str())
            .unwrap_or(match prefix {
                "job" => "job_id",
                "artifact" => "artifact_id",
                _ => "target",
            });
        input[key] = json!(target);
    }
    if f.wait {
        input["wait"] = json!(true);
    }
    if let Some(id) = &f.request_id {
        input["request_id"] = json!(id);
    }
    if let Some(raw) = &f.wait_timeout {
        match raw.trim().parse::<f64>() {
            Ok(s) if s.is_finite() && s >= 0.0 => input["wait_timeout_s"] = json!(s),
            _ => {
                print(
                    out,
                    &envelope(
                        "bad_input",
                        "--wait-timeout takes a non-negative number of seconds",
                    ),
                );
                return 2;
            }
        }
    }
    // Events print to stderr as NDJSON (live, via a scoped drain thread), never
    // into the stdout result.
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    let tx = Mutex::new(tx);
    let emit: Sink = Arc::new(move |v| {
        let _ = tx.lock().unwrap_or_else(|p| p.into_inner()).send(v);
    });
    let result = std::thread::scope(|s| {
        s.spawn(move || {
            for v in rx {
                let _ = writeln!(err_out, "{v}");
            }
        });
        let r = d.call(&method, &input, f.dry_run, &emit);
        drop(emit); // closes the channel so the drain thread ends
        r
    });
    d.shutdown_all();
    match result {
        Ok(v) => {
            print(out, &v);
            let not_ready =
                method == "doctor" && d.doctor_readiness.as_ref().is_some_and(|ready| !ready(&v));
            i32::from(not_ready)
        }
        Err(e) => {
            print(out, &envelope(&e.code, &e.message));
            1
        }
    }
}

/// [`run_cli`] with its result delivered to `out`. A result that cannot be written is a result the caller never
/// saw, so the exit code is then 3 (no result known), whatever the command did.
pub fn run_cli_delivered(
    d: &Dispatcher,
    args: impl Iterator<Item = String>,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err_out: &mut (dyn Write + Send),
) -> i32 {
    let mut result = Vec::new();
    let code = run_cli(d, args, stdin, &mut result, err_out);
    match out.write_all(&result).and_then(|()| out.flush()) {
        Ok(()) => code,
        Err(_) => 3,
    }
}

/// The answers that open no store, for a host whose `run_cli` needs one opened first: `--version` / `-V` writes
/// `{"version": ...}` to `out`, and `--help` / `-h` / `help` writes the host's `usage` to `usage_out`. `None` for
/// any other invocation; else the exit code (0, or 3 when the answer could not be written).
pub fn read_only_reply(
    args: &[String],
    version: &str,
    usage: &str,
    out: &mut dyn Write,
    usage_out: &mut dyn Write,
) -> Option<i32> {
    let written = match args.first().map(String::as_str) {
        Some("--version" | "-V") => writeln!(out, "{}", json!({ "version": version })),
        Some("--help" | "-h" | "help") => writeln!(usage_out, "{usage}"),
        _ => return None,
    };
    Some(if written.is_ok() { 0 } else { 3 })
}

/// Writes the error envelope `{"error":{"code","message"}}` to stdout and ends the process with `exit`: how a host
/// reports a failure that happens before its dispatcher can.
pub fn exit_with_error(code: &str, message: &str, exit: i32) -> ! {
    let _ = writeln!(io::stdout(), "{}", envelope(code, message));
    std::process::exit(exit)
}

/// Plain-text usage for `run_cli --help`: the engine, its version, and the canonical methods.
fn write_usage(d: &Dispatcher, out: &mut dyn Write) {
    let _ = writeln!(out, "{} {}", d.engine, d.version);
    let _ = writeln!(out, "usage: {} <method words> [--input <json>|-] [--dry-run] [--wait] [--wait-timeout <s>] [--request-id <id>]", d.engine);
    let _ = writeln!(
        out,
        "       {} <method words> --help   (method help)",
        d.engine
    );
    let _ = writeln!(out, "methods:");
    for m in d.methods() {
        match d.method_meta(&m).and_then(method_help_line) {
            Some(line) => {
                let _ = writeln!(out, "  {m}  {line}");
            }
            None => {
                let _ = writeln!(out, "  {m}");
            }
        }
    }
}

/// `run_cli <method> --help`: the method's meta, or its name when none is set.
fn write_method_help(d: &Dispatcher, method: &str, out: &mut dyn Write) {
    let _ = writeln!(out, "{method}");
    if let Some(meta) = d.method_meta(method) {
        match method_help_line(meta) {
            Some(line) => {
                let _ = writeln!(out, "{line}");
            }
            None => print(out, meta),
        }
    }
}

/// The one-line help of a method's meta: a JSON string, or its `help` string field.
fn method_help_line(meta: &Value) -> Option<String> {
    meta.as_str()
        .or_else(|| meta.get("help").and_then(Value::as_str))
        .map(str::to_string)
}

#[cfg(test)]
mod host_entry_tests {
    use super::*;

    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_result_that_cannot_be_written_exits_3() {
        let d = Dispatcher::new("sample-engine", "1.2.3");
        let run = |out: &mut dyn Write| {
            let mut err = Vec::new();
            run_cli_delivered(
                &d,
                words("ping").into_iter(),
                &mut io::empty(),
                out,
                &mut err,
            )
        };
        let mut out = Vec::new();
        assert_eq!(run(&mut out), 0);
        assert!(!out.is_empty());
        assert_eq!(run(&mut Closed), 3);
    }

    #[test]
    fn version_and_help_are_answered_on_their_streams_and_nothing_else_is() {
        let mut out = Vec::new();
        let mut usage = Vec::new();
        let ask = |text: &str, out: &mut Vec<u8>, usage: &mut Vec<u8>| {
            read_only_reply(&words(text), "1.2.3", "usage: sample", out, usage)
        };
        assert_eq!(ask("--version", &mut out, &mut usage), Some(0));
        assert_eq!(String::from_utf8_lossy(&out), "{\"version\":\"1.2.3\"}\n");
        assert!(usage.is_empty());
        assert_eq!(ask("help", &mut out, &mut usage), Some(0));
        assert_eq!(String::from_utf8_lossy(&usage), "usage: sample\n");
        assert_eq!(ask("doctor --version", &mut out, &mut usage), None);
        assert_eq!(ask("", &mut out, &mut usage), None);
    }
}

/// `serve_report` admits and answers later frames while a long request is still running.
#[cfg(test)]
mod serve_reap_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Buf {
        fn responses(&self) -> Vec<Value> {
            let bytes = self.0.lock().unwrap().clone();
            String::from_utf8(bytes)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap())
                .filter(|v| v["type"] == "response")
                .collect()
        }
        fn response_count(&self) -> usize {
            self.responses().len()
        }
        fn answered(&self, id: u64) -> bool {
            self.responses().iter().any(|v| v["id"] == id)
        }
    }

    /// `fast`, `block` and `boom` are long; `quick` is answered inline. `block` waits for
    /// `release`; `boom` panics.
    struct Cmds {
        release: Arc<AtomicBool>,
    }
    impl CommandSet for Cmds {
        fn methods(&self) -> Vec<String> {
            ["fast", "block", "boom", "quick"]
                .map(String::from)
                .to_vec()
        }
        fn is_long(&self, method: &str, _: &Value) -> bool {
            method != "quick"
        }
        fn call(&self, method: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            match method {
                "block" => {
                    let until = Instant::now() + Duration::from_secs(10);
                    while !self.release.load(Ordering::SeqCst) {
                        if Instant::now() >= until {
                            return Err(JobError::new("timeout", "block was never released"));
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Ok(json!({"released": true}))
                }
                "boom" => panic!("handler exploded"),
                _ => Ok(json!({})),
            }
        }
    }

    fn dispatcher() -> (Dispatcher, Arc<AtomicBool>) {
        let release = Arc::new(AtomicBool::new(false));
        let d = Dispatcher::new("t", "1").with(Arc::new(Cmds {
            release: Arc::clone(&release),
        }));
        (d, release)
    }

    /// A reader whose next line comes from a closure run on the serving thread each time the
    /// loop needs input, so the closure can wait for answers, and end the stream (`None`).
    struct FnReader {
        next: Box<dyn FnMut() -> Option<String>>,
        buf: Vec<u8>,
        pos: usize,
        eof: bool,
    }
    impl FnReader {
        fn new(next: impl FnMut() -> Option<String> + 'static) -> Self {
            Self {
                next: Box::new(next),
                buf: Vec::new(),
                pos: 0,
                eof: false,
            }
        }
    }
    impl Read for FnReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let chunk = self.fill_buf()?;
            let n = chunk.len().min(out.len());
            out[..n].copy_from_slice(&chunk[..n]);
            self.consume(n);
            Ok(n)
        }
    }
    impl BufRead for FnReader {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if self.pos >= self.buf.len() && !self.eof {
                match (self.next)() {
                    Some(mut line) => {
                        line.push('\n');
                        self.buf = line.into_bytes();
                    }
                    None => {
                        self.eof = true;
                        self.buf.clear();
                    }
                }
                self.pos = 0;
            }
            Ok(&self.buf[self.pos..])
        }
        fn consume(&mut self, n: usize) {
            self.pos += n;
        }
    }

    fn req(id: u64, method: &str) -> String {
        json!({"type": "request", "id": id, "method": method}).to_string()
    }

    fn wait_until(what: &str, cond: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn an_unfinished_request_does_not_block_admission_of_later_frames() {
        const FAST: u64 = 20;
        let (d, release) = dispatcher();
        let out = Buf::default();
        let probe = out.clone();
        let blocked_unanswered = Arc::new(AtomicBool::new(false));
        let unanswered_w = Arc::clone(&blocked_unanswered);
        let release_w = Arc::clone(&release);
        let mut step = 0u64;
        let reader = FnReader::new(move || {
            step += 1;
            match step {
                1 => Some(req(1, "block")),
                // Later frames are admitted and answered while id 1 is still running.
                s if s <= FAST + 1 => {
                    wait_until("fast answers", || probe.response_count() as u64 >= s - 2);
                    Some(req(s, "fast"))
                }
                s if s == FAST + 2 => {
                    wait_until("last fast answer", || probe.response_count() as u64 >= FAST);
                    unanswered_w.store(!probe.answered(1), Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(150));
                    Some(req(200, "quick"))
                }
                s if s == FAST + 3 => Some(req(201, "quick")),
                _ => {
                    release_w.store(true, Ordering::SeqCst);
                    None
                }
            }
        });
        let report = serve_report(Arc::new(d), reader, out.clone(), false).unwrap();
        assert_eq!(report, ServeReport { detached: 0 });
        assert!(blocked_unanswered.load(Ordering::SeqCst));
        assert!(out.answered(200) && out.answered(201));
        // Default drain: serve joined the released request and its answer is there.
        let r1 = out.responses().into_iter().find(|v| v["id"] == 1).unwrap();
        assert_eq!(r1["ok"], true);
        assert_eq!(out.response_count() as u64, FAST + 3);
    }
}

#[cfg(all(test, feature = "contract"))]
mod dispatcher_tests {
    // Dispatcher robustness: handler panics always answer, and an app's own
    // `doctor` takes precedence over the built-in.

    use std::io::{BufReader, Cursor};
    use std::sync::{Arc, Barrier, Mutex};

    use crate::*;
    use serde_json::{json, Value};

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for SharedBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn run(d: Dispatcher, lines: &[&str]) -> Vec<Value> {
        let out = SharedBuf::default();
        serve(
            Arc::new(d),
            BufReader::new(Cursor::new(lines.join("\n"))),
            out.clone(),
            false,
        )
        .unwrap();
        let bytes = out.0.lock().unwrap().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn response(frames: &[Value], id: u64) -> Value {
        frames
            .iter()
            .find(|f| f["type"] == "response" && f["id"] == id)
            .unwrap_or_else(|| panic!("no response for request {id}: {frames:?}"))
            .clone()
    }

    /// `hold` runs until released; `engine.init` fails when `params.bad` is set.
    struct Guarded {
        entered: Barrier,
        release: Barrier,
    }
    impl CommandSet for Guarded {
        fn methods(&self) -> Vec<String> {
            vec!["hold".into(), "engine.init".into()]
        }
        fn call(&self, method: &str, p: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            if method == "hold" {
                self.entered.wait();
                self.release.wait();
            } else if p["bad"] == true {
                return Err(JobError::new("invalid_input", "bad payload"));
            }
            Ok(json!({}))
        }
    }

    fn guarded() -> Arc<Guarded> {
        Arc::new(Guarded {
            entered: Barrier::new(2),
            release: Barrier::new(2),
        })
    }

    #[test]
    fn a_request_past_the_in_flight_cap_is_busy_and_shutdown_is_never_refused() {
        let set = guarded();
        let d = Arc::new(
            Dispatcher::new("engine", "1")
                .with_max_in_flight(1)
                .with(set.clone()),
        );
        let sink: Sink = Arc::new(|_| {});
        let held = {
            let (d, sink) = (d.clone(), sink.clone());
            std::thread::spawn(move || d.call("hold", &json!({}), false, &sink).is_ok())
        };
        set.entered.wait();
        let refused = d.call("ping", &json!({}), false, &sink).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.retryable), ("busy", true));
        assert!(d.call("shutdown", &json!({}), false, &sink).is_ok());
        set.release.wait();
        assert!(held.join().unwrap());
        assert!(d.call("ping", &json!({}), false, &sink).is_ok());
        assert_eq!(d.queue_depth(), 0);
    }

    #[test]
    fn the_init_method_succeeds_once_and_a_failed_one_does_not_count() {
        let d = Dispatcher::new("engine", "1")
            .with_init_method("engine.init")
            .with_alias("init", "engine.init")
            .with(guarded());
        let sink: Sink = Arc::new(|_| {});
        let init = |method: &str, params: Value| {
            d.call(method, &params, false, &sink)
                .map(|_| ())
                .map_err(|e| e.code)
        };
        assert_eq!(
            init("engine.init", json!({"bad": true})),
            Err("invalid_input".into())
        );
        assert_eq!(init("engine.init", json!({})), Ok(()));
        for method in ["engine.init", "init"] {
            assert_eq!(init(method, json!({})), Err("already_initialised".into()));
        }
        assert_eq!(init("ping", json!({})), Ok(()));
    }

    #[test]
    fn a_dry_run_init_does_not_claim_it_and_an_alias_names_it() {
        let d = Dispatcher::new("engine", "1")
            .with_alias("init", "engine.init")
            .with_init_method("init")
            .with(guarded());
        let sink: Sink = Arc::new(|_| {});
        let init = |dry_run: bool| {
            d.call("engine.init", &json!({}), dry_run, &sink)
                .map(|_| ())
                .map_err(|e| e.code)
        };
        assert_eq!(init(true), Ok(()));
        assert_eq!(init(false), Ok(()));
        assert_eq!(init(false), Err("already_initialised".into()));
    }

    /// `boom` panics inline; `render` panics on a long-request thread.
    struct Panicky;
    impl CommandSet for Panicky {
        fn methods(&self) -> Vec<String> {
            vec!["boom".into(), "render".into(), "echo".into()]
        }
        fn is_long(&self, method: &str, _: &Value) -> bool {
            method == "render"
        }
        fn call(&self, method: &str, p: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            match method {
                "boom" => panic!("inline handler exploded"),
                "render" => panic!("{}", format!("render thread exploded for {}", p["what"])),
                _ => Ok(p.clone()),
            }
        }
    }

    #[test]
    fn handler_panics_always_get_an_internal_error_and_serving_continues() {
        let frames = run(
            Dispatcher::new("t", "1").with(Arc::new(Panicky)),
            &[
                r#"{"type":"request","id":1,"method":"boom"}"#,
                r#"{"type":"request","id":2,"method":"render","params":{"what":"clip"}}"#,
                r#"{"type":"request","id":3,"method":"echo","params":{"x":1}}"#,
                r#"{"type":"request","id":4,"method":"ping"}"#,
                r#"{"type":"request","id":5,"method":"render","params":{"what":"again"}}"#,
                r#"{"type":"request","id":6,"method":"shutdown"}"#,
            ],
        );
        let inline = response(&frames, 1);
        assert_eq!(
            (inline["ok"].as_bool(), inline["error"]["code"].as_str()),
            (Some(false), Some("internal"))
        );
        assert!(inline["error"]["message"]
            .as_str()
            .unwrap()
            .contains("inline handler exploded"));
        for id in [2, 5] {
            let long = response(&frames, id);
            assert_eq!(long["error"]["code"], "internal", "{long}");
            assert!(long["error"]["message"]
                .as_str()
                .unwrap()
                .contains("render thread exploded"));
        }
        assert_eq!(response(&frames, 3)["result"], json!({"x": 1}));
        assert_eq!(response(&frames, 4)["result"]["pong"], true);
        assert_eq!(response(&frames, 6)["ok"], true);
        // Exactly one response per request.
        assert_eq!(frames.iter().filter(|f| f["type"] == "response").count(), 6);

        // The same holds for direct calls (CLI and rightkit-daemon transports).
        let d = Dispatcher::new("t", "1").with(Arc::new(Panicky));
        let sink: Sink = Arc::new(|_| {});
        assert_eq!(
            d.call("boom", &json!({}), false, &sink).unwrap_err().code,
            "internal"
        );
        assert_eq!(
            d.call("echo", &json!({"y": 2}), false, &sink).unwrap()["y"],
            2
        );
    }

    struct AppDoctor;
    impl CommandSet for AppDoctor {
        fn methods(&self) -> Vec<String> {
            vec!["doctor".into(), "spend.status".into()]
        }
        fn call(&self, method: &str, _: &Value, dry_run: bool, _: &Sink) -> JobResult<Value> {
            Ok(match method {
                "doctor" => {
                    json!({"app_doctor": true, "capabilities": ["spend"], "dry_run": dry_run})
                }
                _ => json!({"cap_usd": 5.0}),
            })
        }
    }

    #[test]
    fn an_app_doctor_takes_precedence_over_the_builtin() {
        let sink: Sink = Arc::new(|_| {});
        let app = Dispatcher::new("t", "1").with(Arc::new(AppDoctor));
        let v = app.call("doctor", &json!({}), true, &sink).unwrap();
        assert_eq!(
            v,
            json!({"app_doctor": true, "capabilities": ["spend"], "dry_run": true})
        );
        let methods = app.methods();
        assert_eq!(
            methods.iter().filter(|m| *m == "doctor").count(),
            1,
            "{methods:?}"
        );
        assert!(
            methods.contains(&"ping".to_string()) && methods.contains(&"spend.status".to_string())
        );
        let frames = run(app, &[r#"{"type":"request","id":1,"method":"doctor"}"#]);
        assert_eq!(response(&frames, 1)["result"]["app_doctor"], true);

        // Without an app doctor the built-in still answers.
        let plain = Dispatcher::new("t", "1").with(Arc::new(Panicky));
        let v = plain.call("doctor", &json!({}), false, &sink).unwrap();
        assert_eq!(
            (v["engine"].as_str(), v["contract_version"].as_u64()),
            (Some("t"), Some(CONTRACT_VERSION as u64))
        );
        assert!(v["methods"].as_array().unwrap().contains(&json!("doctor")));
    }
}

#[cfg(all(test, feature = "contract"))]
mod event_emitter_tests {
    // `EventEmitter`: unsolicited event frames on the connection `serve` is serving.

    use std::io::{BufReader, Write};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::*;
    use serde_json::{json, Value};

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn frames(out: &SharedBuf) -> Vec<Value> {
        let bytes = out.0.lock().unwrap().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).expect("every line is one whole JSON frame"))
            .collect()
    }

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A served connection whose input the test controls: dropping `input` is EOF.
    struct Served {
        input: std::io::PipeWriter,
        out: SharedBuf,
        done: std::thread::JoinHandle<()>,
    }

    fn serve_in_background(d: Dispatcher) -> Served {
        let (reader, input) = std::io::pipe().unwrap();
        let out = SharedBuf::default();
        let done = {
            let out = out.clone();
            std::thread::spawn(move || {
                serve(Arc::new(d), BufReader::new(reader), out, false).unwrap();
            })
        };
        Served { input, out, done }
    }

    impl Served {
        fn finish(self) -> Vec<Value> {
            drop(self.input);
            self.done.join().unwrap();
            frames(&self.out)
        }
    }

    #[test]
    fn unbound_emitter_refuses_and_does_not_queue() {
        let d = Dispatcher::new("t", "1");
        let emitter = d.event_emitter();
        assert!(!emitter.is_connected());
        let err = emitter.emit(json!({"n": 1})).unwrap_err();
        assert_eq!(err.code, "not_serving");
    }

    #[test]
    fn event_follows_hello_has_no_id_and_ends_with_the_connection() {
        let d = Dispatcher::new("t", "1");
        let emitter = d.event_emitter();
        let served = serve_in_background(d);
        wait_until("the connection to bind", || emitter.is_connected());
        emitter
            .emit(json!({"event": "model.ready", "n": 1}))
            .unwrap();
        wait_until("the event frame", || frames(&served.out).len() >= 2);
        let all = served.finish();
        assert_eq!(all[0]["type"], "hello", "hello stays the first frame");
        let event = &all[1];
        assert_eq!(event["type"], "event");
        assert!(
            event.get("id").is_none(),
            "an unsolicited event carries no id"
        );
        assert_eq!(event["event"], json!({"event": "model.ready", "n": 1}));
        assert!(!emitter.is_connected());
        assert_eq!(
            emitter.emit(json!({"late": true})).unwrap_err().code,
            "not_serving"
        );
    }

    #[test]
    fn events_and_responses_interleave_as_whole_frames() {
        let d = Dispatcher::new("t", "1");
        let emitter = d.event_emitter();
        let mut served = serve_in_background(d);
        wait_until("the connection to bind", || emitter.is_connected());
        let mut senders = Vec::new();
        for t in 0..4 {
            let emitter = emitter.clone();
            senders.push(std::thread::spawn(move || {
                for n in 0..50 {
                    emitter.emit(json!({"t": t, "n": n})).unwrap();
                }
            }));
        }
        for id in 1..=20u64 {
            writeln!(
                served.input,
                "{}",
                json!({"type": "request", "id": id, "method": "ping"})
            )
            .unwrap();
        }
        for s in senders {
            s.join().unwrap();
        }
        wait_until("every response", || {
            frames(&served.out)
                .iter()
                .filter(|f| f["type"] == "response")
                .count()
                == 20
        });
        let all = served.finish();
        assert_eq!(all[0]["type"], "hello");
        let events: Vec<&Value> = all.iter().filter(|f| f["type"] == "event").collect();
        assert_eq!(events.len(), 200);
        for t in 0..4 {
            let seen: Vec<i64> = events
                .iter()
                .filter(|f| f["event"]["t"] == t)
                .map(|f| f["event"]["n"].as_i64().unwrap())
                .collect();
            assert_eq!(seen, (0..50).collect::<Vec<_>>(), "per-thread order kept");
        }
    }

    #[test]
    fn an_oversized_event_is_refused_and_writes_nothing() {
        let d = Dispatcher::new("t", "1").with_frame_limit(1024);
        let emitter = d.event_emitter();
        let served = serve_in_background(d);
        wait_until("the connection to bind", || emitter.is_connected());
        let err = emitter.emit(json!({"blob": "x".repeat(4096)})).unwrap_err();
        assert_eq!(err.code, "frame_too_large");
        emitter.emit(json!({"ok": true})).unwrap();
        wait_until("the small event", || frames(&served.out).len() >= 2);
        let all = served.finish();
        let events: Vec<&Value> = all.iter().filter(|f| f["type"] == "event").collect();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], json!({"ok": true}));
    }

    #[test]
    fn the_same_emitter_serves_the_next_connection() {
        let d = Arc::new(Dispatcher::new("t", "1"));
        let emitter = d.event_emitter();
        for round in 0..2 {
            let (reader, input) = std::io::pipe().unwrap();
            let out = SharedBuf::default();
            let done = {
                let (d, out) = (Arc::clone(&d), out.clone());
                std::thread::spawn(move || {
                    serve(d, BufReader::new(reader), out, false).unwrap();
                })
            };
            wait_until("the connection to bind", || emitter.is_connected());
            emitter.emit(json!({"round": round})).unwrap();
            wait_until("the event frame", || frames(&out).len() >= 2);
            drop(input);
            done.join().unwrap();
            assert!(!emitter.is_connected(), "round {round}: unbound at the end");
            let all = frames(&out);
            assert_eq!(all[1]["event"], json!({"round": round}));
        }
    }
}

/// The window/CLI protocol: a bounded drain after end of input, the frame limit, and one command
/// table for window frames and the CLI (aliases, method metadata, error details).
#[cfg(test)]
mod restored_m4_contract_tests {
    use std::io::{BufReader, Cursor};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::{run_cli, serve, serve_report, CommandSet, Dispatcher, ServeReport, Sink};
    use crate::{JobError, JobResult, DEFAULT_FRAME_LIMIT, MAX_FRAME_LIMIT};
    use serde_json::{json, Value};

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for SharedBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn frames(out: &SharedBuf) -> Vec<Value> {
        let bytes = out.0.lock().unwrap().clone();
        String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// `hold` is a long request that runs until released; it sees disconnect cooperatively. `fast`
    /// is a long request that answers at once.
    struct Hold {
        release: Arc<AtomicBool>,
        closed: Arc<AtomicUsize>,
        finished: Arc<AtomicBool>,
    }
    impl CommandSet for Hold {
        fn methods(&self) -> Vec<String> {
            vec!["hold".into(), "fast".into(), "quick".into()]
        }
        fn is_long(&self, method: &str, _: &Value) -> bool {
            method == "hold" || method == "fast"
        }
        fn call(&self, method: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            if method == "hold" {
                while !self.release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                self.finished.store(true, Ordering::SeqCst);
            }
            Ok(json!({"done": method}))
        }
        fn connection_closed(&self, _conn: u64) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Rig {
        d: Dispatcher,
        release: Arc<AtomicBool>,
        closed: Arc<AtomicUsize>,
        finished: Arc<AtomicBool>,
    }
    fn rig(d: Dispatcher) -> Rig {
        let release = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicUsize::new(0));
        let finished = Arc::new(AtomicBool::new(false));
        let set = Hold {
            release: Arc::clone(&release),
            closed: Arc::clone(&closed),
            finished: Arc::clone(&finished),
        };
        Rig {
            d: d.with(Arc::new(set)),
            release,
            closed,
            finished,
        }
    }

    const HOLD_THEN_EOF: &str = r#"{"type":"request","id":1,"method":"hold"}"#;

    #[test]
    fn eof_with_no_drain_timeout_still_waits_for_every_running_request() {
        let r = rig(Dispatcher::new("t", "1"));
        let release = Arc::clone(&r.release);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            release.store(true, Ordering::SeqCst);
        });
        let out = SharedBuf::default();
        let started = Instant::now();
        let report = serve_report(
            Arc::new(r.d),
            BufReader::new(Cursor::new(HOLD_THEN_EOF)),
            out.clone(),
            false,
        )
        .unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(450),
            "default is unchanged: it waits"
        );
        assert_eq!(report, ServeReport { detached: 0 });
        assert!(r.finished.load(Ordering::SeqCst));
        assert!(frames(&out)
            .iter()
            .any(|f| f["type"] == "response" && f["id"] == 1 && f["ok"] == true));
    }

    #[test]
    fn a_drain_timeout_bounds_the_wait_after_eof_and_detaches_what_is_still_running() {
        let r = rig(Dispatcher::new("t", "1").with_drain_timeout(Duration::from_millis(200)));
        let out = SharedBuf::default();
        let started = Instant::now();
        let report = serve_report(
            Arc::new(r.d),
            BufReader::new(Cursor::new(HOLD_THEN_EOF)),
            out.clone(),
            false,
        )
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "serve must return while the request is still running: {:?}",
            started.elapsed()
        );
        assert_eq!(report.detached, 1);
        // The close hook ran (cancellation is requested) but the work was not stopped by serve.
        assert_eq!(r.closed.load(Ordering::SeqCst), 1);
        assert!(!r.finished.load(Ordering::SeqCst));
        // Let it finish; the detached thread must end cleanly.
        r.release.store(true, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(3);
        while !r.finished.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(r.finished.load(Ordering::SeqCst));
    }

    #[test]
    fn a_drain_timeout_does_not_detach_requests_that_finish_in_time() {
        let r = rig(Dispatcher::new("t", "1").with_drain_timeout(Duration::from_secs(5)));
        let release = Arc::clone(&r.release);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            release.store(true, Ordering::SeqCst);
        });
        let out = SharedBuf::default();
        let report = serve_report(
            Arc::new(r.d),
            BufReader::new(Cursor::new(HOLD_THEN_EOF)),
            out.clone(),
            false,
        )
        .unwrap();
        assert_eq!(report.detached, 0);
        assert!(frames(&out)
            .iter()
            .any(|f| f["type"] == "response" && f["id"] == 1 && f["ok"] == true));
    }

    fn input(lines: &[String]) -> BufReader<Cursor<String>> {
        BufReader::new(Cursor::new(lines.join("\n")))
    }

    fn long_req(id: u64, method: &str) -> String {
        json!({"type": "request", "id": id, "method": method}).to_string()
    }

    fn answered(out: &SharedBuf, id: u64) -> bool {
        frames(out)
            .iter()
            .any(|f| f["type"] == "response" && f["id"] == id && f["ok"] == true)
    }

    #[test]
    fn eof_with_no_drain_timeout_joins_many_long_requests_and_loses_no_answer() {
        // Reaping finished threads while admitting must not change the default: EOF waits for all.
        let r = rig(Dispatcher::new("t", "1"));
        let release = Arc::clone(&r.release);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            release.store(true, Ordering::SeqCst);
        });
        let mut lines: Vec<String> = (1..=100).map(|i| long_req(i, "fast")).collect();
        lines.push(long_req(1000, "hold"));
        lines.extend((101..=150).map(|i| long_req(i, "fast")));
        let out = SharedBuf::default();
        let started = Instant::now();
        let report = serve_report(Arc::new(r.d), input(&lines), out.clone(), false).unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(350),
            "waits for hold"
        );
        assert_eq!(report, ServeReport { detached: 0 });
        assert!(r.finished.load(Ordering::SeqCst));
        assert_eq!(r.closed.load(Ordering::SeqCst), 1);
        for id in (1..=150).chain([1000]) {
            assert!(answered(&out, id), "no answer for {id}");
        }
    }

    #[test]
    fn shutdown_with_no_drain_timeout_joins_running_and_finished_long_requests() {
        let r = rig(Dispatcher::new("t", "1"));
        let release = Arc::clone(&r.release);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            release.store(true, Ordering::SeqCst);
        });
        let mut lines: Vec<String> = (1..=40).map(|i| long_req(i, "fast")).collect();
        lines.push(long_req(1000, "hold"));
        lines.push(long_req(2000, "shutdown"));
        // Never read: the loop stopped at shutdown.
        lines.push(long_req(3000, "fast"));
        let out = SharedBuf::default();
        let started = Instant::now();
        let report = serve_report(Arc::new(r.d), input(&lines), out.clone(), false).unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(350),
            "waits for hold"
        );
        assert_eq!(report, ServeReport { detached: 0 });
        assert!(r.finished.load(Ordering::SeqCst));
        assert_eq!(r.closed.load(Ordering::SeqCst), 1);
        for id in (1..=40).chain([1000, 2000]) {
            assert!(answered(&out, id), "no answer for {id}");
        }
        assert!(!frames(&out).iter().any(|f| f["id"] == 3000));
    }

    #[test]
    fn a_bounded_drain_counts_only_running_requests_among_many_finished_ones() {
        // The drain is long enough for 120 cold thread spawns on a loaded host to finish, so only
        // the stuck request can still be running when it passes.
        let r = rig(Dispatcher::new("t", "1").with_drain_timeout(Duration::from_secs(3)));
        let mut lines: Vec<String> = (1..=60).map(|i| long_req(i, "fast")).collect();
        lines.push(long_req(1000, "hold"));
        lines.extend((61..=120).map(|i| long_req(i, "fast")));
        let out = SharedBuf::default();
        let started = Instant::now();
        let report = serve_report(Arc::new(r.d), input(&lines), out.clone(), false).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "serve must return by the deadline with a stuck request: {:?}",
            started.elapsed()
        );
        assert_eq!(report.detached, 1);
        assert_eq!(r.closed.load(Ordering::SeqCst), 1);
        assert!(!r.finished.load(Ordering::SeqCst));
        assert!(!answered(&out, 1000));
        for id in 1..=120 {
            assert!(answered(&out, id), "no answer for {id}");
        }
        // The detached request is only detached: released, it finishes and answers cleanly.
        r.release.store(true, Ordering::SeqCst);
        let until = Instant::now() + Duration::from_secs(3);
        while !r.finished.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(r.finished.load(Ordering::SeqCst));
    }

    #[test]
    fn the_dispatcher_frame_limit_is_bounded_and_a_finite_one_is_kept() {
        assert_eq!(Dispatcher::new("t", "1").frame_limit(), DEFAULT_FRAME_LIMIT);
        assert_eq!(
            Dispatcher::new("t", "1")
                .with_frame_limit(usize::MAX)
                .frame_limit(),
            MAX_FRAME_LIMIT
        );
        assert_eq!(
            Dispatcher::new("t", "1")
                .with_frame_limit(4096)
                .frame_limit(),
            4096
        );
    }

    /// One command table: `search.files` is the method; `find` is an alias; `meta.doc` is metadata.
    struct Table;
    impl CommandSet for Table {
        fn methods(&self) -> Vec<String> {
            vec!["search.files".into(), "slow.thing".into()]
        }
        fn is_long(&self, method: &str, _: &Value) -> bool {
            method == "slow.thing"
        }
        fn call(&self, method: &str, p: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            Ok(json!({"method": method, "params": p}))
        }
    }

    fn table() -> Dispatcher {
        Dispatcher::new("t", "1")
            .with(Arc::new(Table))
            .with_alias("find", "search.files")
            .with_alias("slow", "slow.thing")
            .with_alias("exit", "shutdown")
            .with_alias("ping", "search.files")
            .with_alias("ghost", "no.such.method")
            .with_method_meta(
                "search.files",
                json!({"help": "find files", "group": "search"}),
            )
    }

    fn window(d: Dispatcher, lines: &[&str]) -> Vec<Value> {
        let out = SharedBuf::default();
        serve(
            Arc::new(d),
            BufReader::new(Cursor::new(lines.join("\n"))),
            out.clone(),
            false,
        )
        .unwrap();
        frames(&out)
    }

    fn cli(d: &Dispatcher, words: &[&str]) -> (i32, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_cli(
            d,
            words.iter().map(|w| w.to_string()),
            &mut std::io::empty(),
            &mut out,
            &mut err,
        );
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn an_alias_reaches_the_same_handler_from_window_frames_and_the_cli() {
        let frames = window(
            table(),
            &[
                r#"{"type":"request","id":1,"method":"find","params":{"q":"a"}}"#,
                r#"{"type":"request","id":2,"method":"search.files","params":{"q":"a"}}"#,
            ],
        );
        let by_alias = &frames.iter().find(|f| f["id"] == 1).unwrap()["result"];
        let direct = &frames.iter().find(|f| f["id"] == 2).unwrap()["result"];
        assert_eq!(
            by_alias["method"], "search.files",
            "the handler sees the canonical name"
        );
        assert_eq!(by_alias, direct);
        let (code, text) = cli(&table(), &["find", "--input", r#"{"q":"a"}"#]);
        assert_eq!(code, 0, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["method"], "search.files");
        assert_eq!(v["params"]["q"], "a");
    }

    #[test]
    fn an_alias_keeps_the_target_methods_long_and_shutdown_semantics() {
        // `exit` is `shutdown`: the loop stops, so the request after it is never read.
        let frames = window(
            table(),
            &[
                r#"{"type":"request","id":1,"method":"exit"}"#,
                r#"{"type":"request","id":2,"method":"search.files"}"#,
            ],
        );
        assert!(frames.iter().any(|f| f["id"] == 1 && f["ok"] == true));
        assert!(!frames.iter().any(|f| f["id"] == 2), "{frames:?}");
        // `slow` is a long request: answered from its own thread, still exactly once.
        let frames = window(
            table(),
            &[
                r#"{"type":"request","id":1,"method":"slow"}"#,
                r#"{"type":"request","id":2,"method":"shutdown"}"#,
            ],
        );
        assert_eq!(
            frames
                .iter()
                .filter(|f| f["type"] == "response" && f["id"] == 1)
                .count(),
            1
        );
    }

    #[test]
    fn an_alias_never_shadows_a_served_name_and_a_dangling_alias_is_unknown() {
        // `ping` is a built-in: the alias to `search.files` does not take it over.
        let frames = window(table(), &[r#"{"type":"request","id":1,"method":"ping"}"#]);
        assert_eq!(
            frames.iter().find(|f| f["id"] == 1).unwrap()["result"]["pong"],
            true
        );
        // An alias whose target is not served answers like any unknown method, on both transports.
        let frames = window(table(), &[r#"{"type":"request","id":1,"method":"ghost"}"#]);
        assert_eq!(
            frames.iter().find(|f| f["id"] == 1).unwrap()["error"]["code"],
            "unknown_method"
        );
        assert_eq!(cli(&table(), &["ghost"]).0, 2);
        // Aliases are not methods.
        assert!(!table().methods().iter().any(|m| m == "find"));
    }

    struct Failing;
    impl CommandSet for Failing {
        fn methods(&self) -> Vec<String> {
            vec!["auth".into(), "plain".into()]
        }
        fn call(&self, method: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            if method == "auth" {
                Err(JobError::new("needs_auth", "sign in")
                    .with_details(json!({"platform": "x", "nested": {"a": [1, 2]}})))
            } else {
                Err(JobError::new("plain_err", "nope"))
            }
        }
    }

    #[test]
    fn error_details_travel_through_dispatcher_frames_and_job_error_json() {
        let plain = JobError::new("needs_auth", "sign in");
        assert!(plain.details().is_none());
        assert!(plain.to_json().get("details").is_none());
        let e = plain.clone().with_details(json!({"platform": "x"}));
        assert_eq!(e.to_json()["details"]["platform"], "x");
        assert_eq!(e.to_json_with(false)["details"]["platform"], "x");
        assert_ne!(e.details(), plain.details());
        assert!(e.clone().with_details(Value::Null).details().is_none());

        let d = Dispatcher::new("t", "1").with(Arc::new(Failing));
        let frames = window(
            d,
            &[
                r#"{"type":"request","id":1,"method":"auth"}"#,
                r#"{"type":"request","id":2,"method":"plain"}"#,
            ],
        );
        let auth = &frames.iter().find(|f| f["id"] == 1).unwrap()["error"];
        assert_eq!(auth["details"]["platform"], "x");
        assert_eq!(auth["details"]["nested"]["a"], json!([1, 2]));
        let plain = &frames.iter().find(|f| f["id"] == 2).unwrap()["error"];
        assert!(plain.get("details").is_none(), "{plain}");
    }

    #[test]
    fn method_metadata_is_served_in_doctor_and_readable_and_absent_when_unset() {
        let sink: Sink = Arc::new(|_| {});
        let doctor = table().call("doctor", &json!({}), false, &sink).unwrap();
        assert_eq!(doctor["method_meta"]["search.files"]["group"], "search");
        assert_eq!(
            table().method_meta("search.files").unwrap()["help"],
            "find files"
        );
        assert!(table().method_meta("slow.thing").is_none());
        let plain = Dispatcher::new("t", "1")
            .call("doctor", &json!({}), false, &sink)
            .unwrap();
        assert!(plain.get("method_meta").is_none());
    }
}

/// 0.2.1: the dispatcher's error frame carries `retryable` only when it is configured to.
#[cfg(test)]
mod restored_dispatcher_retryable_tests {
    use std::io::{BufReader, Cursor};
    use std::sync::{Arc, Mutex};

    use crate::{serve, CommandSet, Dispatcher, JobError, JobResult, Sink};
    use serde_json::Value;

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for SharedBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Fails;
    impl CommandSet for Fails {
        fn methods(&self) -> Vec<String> {
            vec!["fail".into()]
        }
        fn call(&self, _: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
            Err(JobError::retryable("later", "try again"))
        }
    }

    #[test]
    fn dispatcher_error_retryable_is_optional() {
        for include in [true, false] {
            let d = Dispatcher::new("t", "1")
                .with(Arc::new(Fails))
                .with_error_retryable(include);
            let out = SharedBuf::default();
            serve(
                Arc::new(d),
                BufReader::new(Cursor::new(
                    r#"{"type":"request","id":1,"method":"fail","params":{}}"#,
                )),
                out.clone(),
                false,
            )
            .unwrap();
            let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
            let resp: Value = text
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap())
                .find(|f| f["type"] == "response")
                .unwrap();
            assert_eq!(resp["error"].get("retryable").is_some(), include, "{resp}");
            assert_eq!(resp["error"]["code"], "later");
        }
    }
}

#[cfg(test)]
mod exit_code_tests {
    use super::exit_code_for;

    const REFUSALS: &[&str] = &["bad_input", "not_found", "unsupported", "locked"];
    const UNKNOWN: &[&str] = &["unreachable", "unknown"];

    fn exit(runner: i32, printed: &str) -> i32 {
        exit_code_for(runner, printed.as_bytes(), REFUSALS, UNKNOWN)
    }

    #[test]
    fn refusal_codes_exit_2() {
        for code in REFUSALS {
            let printed = format!(r#"{{"error":{{"code":"{code}","message":"m"}}}}"#);
            assert_eq!(exit(1, &printed), 2, "code {code}");
        }
    }

    #[test]
    fn unknown_codes_exit_3() {
        assert_eq!(
            exit(1, r#"{"error":{"code":"unreachable","message":"m"}}"#),
            3
        );
        assert_eq!(exit(1, r#"{"error":{"code":"unknown","message":"m"}}"#), 3);
    }

    #[test]
    fn other_or_missing_codes_stay_1() {
        assert_eq!(exit(1, r#"{"error":{"code":"internal","message":"m"}}"#), 1);
        assert_eq!(exit(1, r#"{"error":{"message":"no code"}}"#), 1);
        assert_eq!(exit(1, "not json"), 1);
        assert_eq!(exit(1, ""), 1);
    }

    #[test]
    fn other_runner_codes_pass_through() {
        assert_eq!(
            exit(0, r#"{"error":{"code":"bad_input","message":"m"}}"#),
            0
        );
        assert_eq!(exit(2, "not json"), 2);
        assert_eq!(exit(3, "not json"), 3);
    }
}

#[cfg(test)]
mod dry_run_declaration_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Notes {
        ran: AtomicUsize,
    }

    impl CommandSet for Notes {
        fn methods(&self) -> Vec<String> {
            ["note.put", "note.guarded", "note.list"]
                .map(String::from)
                .to_vec()
        }
        fn dry_run_input(&self, method: &str, params: &Value) -> JobResult<Option<Value>> {
            match method {
                "note.put" => Ok(Some(json!({"title": params["title"]}))),
                "note.guarded" => Err(JobError::new("not_allowed", "wrong role")),
                _ => Ok(None),
            }
        }
        fn call(&self, _: &str, _: &Value, dry_run: bool, _: &Sink) -> JobResult<Value> {
            self.ran.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"ran": true, "dry_run": dry_run}))
        }
    }

    #[test]
    fn a_declared_write_never_runs_under_a_dry_run() {
        let notes = Arc::new(Notes::default());
        let d = Dispatcher::new("sample-engine", "1.2.3")
            .with_request_dry_run()
            .with_alias("put", "note.put")
            .with(notes.clone());
        let emit: Sink = Arc::new(|_| {});
        let report = json!({"dry_run": true,
            "would": {"command": "note.put", "input": {"title": "a"}}});
        let params = json!({"title": "a", "token": "S1"});

        // The process-wide flag, under an alias.
        assert_eq!(d.call("put", &params, true, &emit).unwrap(), report);
        // The request's own flag.
        let asked = json!({"title": "a", "dry_run": true});
        assert_eq!(d.call("note.put", &asked, false, &emit).unwrap(), report);
        let refused = d.call("note.guarded", &params, true, &emit).unwrap_err();
        assert_eq!(refused.code, "not_allowed");
        assert_eq!(notes.ran.load(Ordering::SeqCst), 0);

        // Not declared: the call runs and is told about the dry run.
        let listed = d.call("note.list", &params, true, &emit).unwrap();
        assert_eq!(listed, json!({"ran": true, "dry_run": true}));
        // Without a dry run the declared write runs.
        let put = d.call("note.put", &params, false, &emit).unwrap();
        assert_eq!(put, json!({"ran": true, "dry_run": false}));
        assert_eq!(notes.ran.load(Ordering::SeqCst), 2);
    }
}
