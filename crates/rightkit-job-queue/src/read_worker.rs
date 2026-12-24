//! A read-only worker over `rightkit-daemon`: one operation at a time, each run in a child of
//! this program that is killed at its deadline, with every response held under a byte cap. The
//! app supplies the operations ([`ReadWorker::new`]) and its names ([`WorkerNames`]).

use crate::{run_cli, CommandSet, Dispatcher, DispatcherHandler, JobError, JobResult, Sink};
use rightkit_child_process::{
    run_streaming, JobAssignmentMode, LeaderTermination, OwnedCommand, RunnerFailure, RunnerPhase,
    StreamOptions,
};
use rightkit_daemon::contract::{MethodPolicy, MethodTable};
use rightkit_daemon::{
    BuildError, Client, ClientConfig, ConnectError, HostError, HostExpectation, HostOptions,
    Service, ServiceConfig, ServiceError, Suite,
};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRAME_SLACK: usize = 64 * 1024;
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024 - FRAME_SLACK;
pub const TRANSPORT_WAIT: Duration = Duration::from_secs(30);
pub const IDLE_EXIT: Duration = Duration::from_secs(60);
pub const OP_DEADLINE: Duration = Duration::from_secs(20);
const DRAIN_BOUND: Duration = Duration::from_secs(5);
const OVERFLOW_CHECK: Duration = Duration::from_millis(50);

/// What the app calls its worker.
#[derive(Clone, Copy, Debug)]
pub struct WorkerNames {
    pub service: &'static str,
    /// The client label allowed to call it.
    pub app: &'static str,
    pub role: &'static str,
    pub rank: u8,
    pub version: &'static str,
    pub methods: &'static [&'static str],
    /// The arguments that make this program run one operation and exit (see [`exec_op`]).
    pub child_args: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub transport_wait: Duration,
    pub idle_exit: Duration,
    pub op_deadline: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_request_bytes: MAX_REQUEST_BYTES,
            max_response_bytes: MAX_RESPONSE_BYTES,
            transport_wait: TRANSPORT_WAIT,
            idle_exit: IDLE_EXIT,
            op_deadline: OP_DEADLINE,
        }
    }
}

/// Why [`serve`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServeExit {
    IdleTimeout,
    ShutdownRequested,
}

pub fn suite(root: Option<&Path>) -> Result<Suite, JobError> {
    match root {
        Some(root) => Suite::at(root),
        None => Suite::per_user_default(),
    }
    .map_err(|e| JobError::new("endpoint_unsafe", e.to_string()))
}

fn from_service(error: ServiceError) -> JobError {
    if error.retryable {
        JobError::retryable(error.code, error.message)
    } else {
        JobError::new(error.code, error.message)
    }
}

fn from_host(error: &HostError) -> JobError {
    match error {
        HostError::Held(_) => {
            JobError::new("endpoint_in_use", "another worker is serving this suite")
        }
        HostError::Suite(_) | HostError::InvalidName(_) | HostError::Endpoint(_) => {
            JobError::new("endpoint_unsafe", error.to_string())
        }
        other => JobError::new("io", other.to_string()),
    }
}

pub fn serve(suite: &Suite, worker: ReadWorker) -> Result<ServeExit, JobError> {
    let names = worker.names;
    let limits = worker.limits;
    let activity = worker.activity();
    let dispatcher = Arc::new(Dispatcher::new(names.service, names.version).with(Arc::new(worker)));
    let mut table = MethodTable::new();
    for method in names.methods {
        table = table.method(*method, MethodPolicy::local([names.app]));
    }
    let mut config = ServiceConfig::new(
        names.service,
        names.role,
        names.rank,
        names.version,
        Default::default(),
    );
    config.frame_limit = limits.max_request_bytes.max(limits.max_response_bytes) + FRAME_SLACK;
    let service = Service::builder()
        .methods(table)
        .handler(Arc::new(DispatcherHandler::new(dispatcher)))
        .local(suite, config, HostOptions::new())
        .start()
        .map_err(|e| match e {
            BuildError::Host(host) => from_host(&host),
            other => JobError::new("internal", other.to_string()),
        })?;
    let hosted = service
        .local()
        .ok_or_else(|| JobError::new("internal", "worker host did not start"))?;
    loop {
        let status = hosted.status();
        let busy = status.connections > 0 || status.inflight > 0;
        let idle = activity.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
        if !busy && idle >= limits.idle_exit {
            return Ok(ServeExit::IdleTimeout);
        }
        let wait = if busy {
            Duration::from_secs(1)
        } else {
            limits.idle_exit - idle
        };
        if hosted.wait_released(wait.max(Duration::from_millis(1))) {
            return Ok(ServeExit::ShutdownRequested);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Result(Value),
    Error(JobError),
}

pub fn request(
    names: &WorkerNames,
    suite: &Suite,
    method: &str,
    params: Value,
    limits: &Limits,
) -> Result<Reply, JobError> {
    let size = serde_json::to_vec(&params)
        .map_err(|e| JobError::new("internal", e.to_string()))?
        .len();
    if size > limits.max_request_bytes {
        return Err(JobError::new(
            "oversized_frame",
            format!(
                "request of {size} bytes outside 1..={}",
                limits.max_request_bytes
            ),
        ));
    }
    let exe = std::env::current_exe().map_err(|e| JobError::new("io", e.to_string()))?;
    let config = ClientConfig::new(names.service, names.app)
        .suite(suite.clone())
        .deadline(Some(limits.transport_wait.max(Duration::from_millis(1))));
    let client = Client::connect_expecting(&config, &HostExpectation::executable(exe))
        .map_err(|e: ConnectError| from_service(e.into_service_error()))?;
    Ok(match client.call(method, params) {
        Ok(value) => Reply::Result(value),
        Err(error) => Reply::Error(from_service(error)),
    })
}

/// Holds a response under the worker's byte cap.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    max_response_bytes: usize,
}

impl Fit {
    /// The response for `data`, or `None` when it is over the cap: shorten `data` and ask again.
    pub fn fits(&self, data: Value, truncated: bool) -> Option<Value> {
        let result = json!({"data": data, "truncated": truncated});
        let size = serde_json::to_string_pretty(&result).ok()?.len() + 1;
        (size <= self.max_response_bytes).then_some(result)
    }

    /// The response for `data` that cannot be shortened.
    pub fn plain(&self, data: Value) -> JobResult<Value> {
        self.fits(data, false)
            .ok_or_else(|| internal("response exceeds max_response_bytes".into()))
    }
}

impl Fit {
    /// The response for the first `keep` rows, halving `keep` until it fits under the cap.
    /// `answer` returns the data for that many rows and whether any are left out.
    pub fn halving(
        &self,
        mut keep: usize,
        mut answer: impl FnMut(usize) -> JobResult<(Value, bool)>,
    ) -> JobResult<Value> {
        loop {
            let (data, truncated) = answer(keep)?;
            if let Some(result) = self.fits(data, truncated) {
                return Ok(result);
            }
            if keep == 0 {
                return Err(internal("response exceeds max_response_bytes".into()));
            }
            keep /= 2;
        }
    }
}

/// Runs one operation in this process. It is only called with a method named in [`WorkerNames`].
pub type Operations = Box<dyn Fn(&str, &Value, Fit) -> JobResult<Value> + Send + Sync>;

enum Execution {
    Leaf,
    Subprocess { exe: PathBuf },
}

pub struct ReadWorker {
    names: WorkerNames,
    limits: Limits,
    operations: Operations,
    execution: Execution,
    poisoned: AtomicBool,
    running: Mutex<()>,
    activity: Arc<Mutex<Instant>>,
}

impl ReadWorker {
    /// Runs each operation in this process.
    pub fn new(names: WorkerNames, limits: Limits, operations: Operations) -> Self {
        Self {
            names,
            limits,
            operations,
            execution: Execution::Leaf,
            poisoned: AtomicBool::new(false),
            running: Mutex::new(()),
            activity: Arc::new(Mutex::new(Instant::now())),
        }
    }

    /// Runs each operation in a child of `exe`, killed at the operation deadline.
    pub fn bounded(
        names: WorkerNames,
        limits: Limits,
        operations: Operations,
        exe: PathBuf,
    ) -> Self {
        let mut worker = Self::new(names, limits, operations);
        worker.execution = Execution::Subprocess { exe };
        worker
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn activity(&self) -> Arc<Mutex<Instant>> {
        Arc::clone(&self.activity)
    }

    fn touch(&self) {
        *self.activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    fn execute(&self, method: &str, params: &Value) -> JobResult<Value> {
        if !self.names.methods.contains(&method) {
            return Err(unsupported(method));
        }
        if self.poisoned.load(Ordering::SeqCst) {
            return Err(internal(
                "child termination previously unconfirmed; restart worker before more operations"
                    .into(),
            ));
        }
        let result = match &self.execution {
            Execution::Leaf => (self.operations)(
                method,
                params,
                Fit {
                    max_response_bytes: self.limits.max_response_bytes,
                },
            ),
            Execution::Subprocess { exe } => self.execute_in_child(exe, method, params),
        };
        if result
            .as_ref()
            .is_err_and(|error| error.message.contains("termination unconfirmed"))
        {
            self.poisoned.store(true, Ordering::SeqCst);
        }
        result
    }

    fn execute_in_child(&self, exe: &Path, method: &str, params: &Value) -> JobResult<Value> {
        let body = serde_json::to_vec(&if params.is_null() {
            json!({})
        } else {
            params.clone()
        })
        .map_err(|e| internal(format!("request does not serialize: {e}")))?;
        let mut command = OwnedCommand::new(exe);
        command
            .command_mut()
            .args(self.names.child_args)
            .arg("--max-response-bytes")
            .arg(self.limits.max_response_bytes.to_string())
            .arg(method)
            .args(["--input", "-"]);
        command.job_assignment_mode(JobAssignmentMode::BestEffort);
        let cap = self.limits.max_response_bytes;
        let response = RefCell::new(Vec::new());
        let overflow = Cell::new(false);
        let options = StreamOptions::new()
            .timeout(self.limits.op_deadline)
            .poll(OVERFLOW_CHECK)
            .drain_grace(DRAIN_BOUND)
            .stdout_tail_cap(0)
            .stderr_tail_cap(0)
            .input(body);
        let started = Instant::now();
        let ended = run_streaming(
            command,
            &options,
            &|| overflow.get(),
            &mut |chunk: &[u8]| {
                let mut kept = response.borrow_mut();
                let room = cap.saturating_sub(kept.len());
                if chunk.len() > room {
                    overflow.set(true);
                }
                kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
            },
            &mut |_: &str| {},
        );
        let ended = match ended {
            Ok(ended) => ended,
            Err(e) => {
                let late = started.elapsed() >= self.limits.op_deadline;
                return Err(run_failed(&e, overflow.get(), late));
            }
        };
        if ended.cancelled || overflow.get() {
            return Err(internal(
                "exec-op response exceeded max_response_bytes; child killed and reaped".into(),
            ));
        }
        if ended.timed_out {
            return Err(JobError::new(
                "timeout",
                "operation exceeded exec-op deadline; child killed and reaped",
            ));
        }
        let status = ended.status;
        let code = status.code().filter(|code| (0..=2).contains(code));
        let Some(code) = code else {
            return Err(internal(format!("exec-op child exited {status}")));
        };
        let malformed = || internal("exec-op child returned a malformed response".into());
        let value: Value = serde_json::from_slice(&response.borrow()).map_err(|_| malformed())?;
        if code == 0 {
            if value["data"].is_null() || !value["truncated"].is_boolean() {
                return Err(malformed());
            }
            return Ok(value);
        }
        match (
            value["error"]["code"].as_str(),
            value["error"]["message"].as_str(),
        ) {
            (Some(code), Some(message)) => Err(JobError::new(code, message)),
            _ => Err(malformed()),
        }
    }
}

fn run_failed(error: &std::io::Error, overflow: bool, late: bool) -> JobError {
    let why = if overflow {
        "exec-op response exceeded max_response_bytes".to_string()
    } else {
        format!("exec-op run failed: {error}")
    };
    match RunnerFailure::from_io(error).map(|f| (f.phase(), f.termination())) {
        Some((RunnerPhase::Spawn, _)) | Some((_, LeaderTermination::NotStarted)) => {
            internal(format!("exec-op spawn failed: {error}"))
        }
        Some((_, LeaderTermination::Unconfirmed)) | None => internal(format!(
            "{why}; child termination unconfirmed: kill issued but exit unconfirmed"
        )),
        Some((_, LeaderTermination::Confirmed)) if late && !overflow => JobError::new(
            "timeout",
            "operation exceeded exec-op deadline; child killed and reaped",
        ),
        Some((_, LeaderTermination::Confirmed)) => {
            internal(format!("{why}; child killed and reaped"))
        }
    }
}

/// Runs the one operation `args` names through `worker` and returns the exit code.
pub fn exec_op(worker: ReadWorker, args: Vec<String>) -> u8 {
    let dispatcher =
        Dispatcher::new(worker.names.service, worker.names.version).with(Arc::new(worker));
    let code = run_cli(
        &dispatcher,
        args.into_iter(),
        &mut std::io::stdin().lock(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    u8::try_from(code).unwrap_or(2)
}

pub fn unsupported(method: &str) -> JobError {
    JobError::new(
        "unsupported_operation",
        format!("operation {method:?} is not supported; worker is read-only"),
    )
}

pub fn invalid(message: impl Into<String>) -> JobError {
    JobError::new("invalid_arguments", message)
}

pub fn internal(message: String) -> JobError {
    JobError::new("internal", message)
}

impl CommandSet for ReadWorker {
    fn methods(&self) -> Vec<String> {
        self.names
            .methods
            .iter()
            .map(|m| (*m).to_string())
            .collect()
    }

    fn call(&self, method: &str, params: &Value, _dry_run: bool, emit: &Sink) -> JobResult<Value> {
        let _one_at_a_time = self.running.lock().unwrap_or_else(|e| e.into_inner());
        self.touch();
        emit(json!({"op": method, "phase": "started"}));
        let result = self.execute(method, params);
        self.touch();
        match &result {
            Ok(_) => emit(json!({"op": method, "phase": "completed"})),
            Err(error) => emit(json!({"op": method, "phase": "failed", "error": error.code})),
        }
        result
    }
}
