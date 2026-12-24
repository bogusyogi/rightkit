//! The `task.*`, `agent.*` and `thread.*` methods an engine serves over its journal. The threads,
//! the paged task list and the running agents are the host's ([`MethodHost`]). A read-only engine
//! is refused here. Which programs may call which method is the rule of the door in front
//! (`rightkit_engine_host::access::may_call`): no program label reaches a method table.

use std::path::PathBuf;

use rightkit_engine_host::gate::{self, Gate};
use rightkit_engine_host::params::{opt, req};
use rightkit_job_queue::{JobError, JobResult};
use serde_json::Value;

use crate::breaker::RunBreaker;
use crate::{suite, AutomationStop, Journal};

pub const TASK_SUBMIT: &str = "task.submit";
pub const TASK_STATUS: &str = "task.status";
pub const TASK_RESULT: &str = "task.result";
pub const TASK_CANCEL: &str = "task.cancel";
pub const TASK_EVENTS: &str = "task.events";
pub const TASK_JOURNAL: &str = "task.journal";
pub const TASK_ADMISSION: &str = "task.admission";
pub const TASK_LIST: &str = "task.list";
pub const AGENT_STOP: &str = "agent.stop";
pub const AGENT_RESUME: &str = "agent.resume";
pub const AGENT_STATE: &str = "agent.state";
pub const THREAD_READ: &str = "thread.read";
pub const THREAD_POST: &str = "thread.post";

/// Every method [`call`] serves.
pub const METHODS: &[&str] = &[
    AGENT_STOP,
    AGENT_RESUME,
    AGENT_STATE,
    TASK_SUBMIT,
    TASK_STATUS,
    TASK_RESULT,
    TASK_CANCEL,
    TASK_EVENTS,
    TASK_JOURNAL,
    TASK_ADMISSION,
    TASK_LIST,
    THREAD_READ,
    THREAD_POST,
];

/// The methods that change things, which have no preview.
const WRITES: [&str; 6] = [
    TASK_SUBMIT,
    TASK_CANCEL,
    TASK_ADMISSION,
    AGENT_STOP,
    AGENT_RESUME,
    THREAD_POST,
];

/// The parts of these methods that are the host's.
pub trait MethodHost {
    /// The breaker on agent runs and the file it is kept in.
    fn breaker(&self) -> (&RunBreaker, PathBuf);
    /// Stops the runs in progress and names their tasks.
    fn stop_runs(&self) -> Vec<String>;
    /// Withdraws the approvals runs are waiting for, and counts them.
    fn withdraw_requests(&self) -> usize;
    fn task_list(&self, journal: &Journal, params: &Value) -> JobResult<Value>;
    fn thread_read(&self, params: &Value) -> JobResult<Value>;
    fn thread_post(&self, params: &Value) -> JobResult<Value>;
}

/// Answers one of [`METHODS`] on the engine `engine` describes, over its journal if it started
/// one.
///
/// # Errors
///
/// In this order: `read_only`, `journal_unavailable`, `dry_run_unsupported` for a preview of a
/// change; then `invalid_params`, `unknown_method`, or the journal's or the host's refusal.
pub fn call(
    engine: &Gate<'_>,
    journal: Option<&Journal>,
    host: &dyn MethodHost,
    method: &str,
    params: &Value,
    dry_run: bool,
) -> JobResult<Value> {
    engine.owned(method)?;
    let journal = journal.ok_or_else(gate::no_task_journal)?;
    if WRITES.contains(&method) {
        gate::no_preview(method, dry_run)?;
    }
    let task_id = || req::<String>(params, "taskId").map_err(JobError::from);
    match method {
        TASK_SUBMIT => journal.submit(params),
        TASK_STATUS => journal.status(&task_id()?),
        TASK_RESULT => journal.result(&task_id()?),
        TASK_CANCEL => journal.cancel(&task_id()?),
        AGENT_STOP => journal.emergency_stop(|| host.stop_runs(), || host.withdraw_requests()),
        AGENT_RESUME => {
            let (breaker, path) = host.breaker();
            suite::resume_agents(journal, breaker, &path).map(AutomationStop::to_json)
        }
        AGENT_STATE => {
            let (breaker, path) = host.breaker();
            suite::agent_state(journal, breaker, &path).map(AutomationStop::to_json)
        }
        TASK_EVENTS => {
            let after = opt::<i64>(params, "after").map_err(JobError::from)?;
            journal.events(&task_id()?, after.unwrap_or(0))
        }
        TASK_JOURNAL => journal.info(),
        TASK_LIST => host.task_list(journal, params),
        THREAD_READ => host.thread_read(params),
        THREAD_POST => host.thread_post(params),
        TASK_ADMISSION => {
            journal.set_admission(req::<bool>(params, "open").map_err(JobError::from)?)
        }
        other => Err(gate::unknown_method(other)),
    }
}
