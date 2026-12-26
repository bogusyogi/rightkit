//! The task kinds of an assistant engine and what each one is allowed: lanes, which are audited,
//! which stay on the computer that accepted them, what a lost run means, what a finished task
//! tells the rest of the app, and the executor in front of the host's runs.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rightkit_agent_task_contract::{act_params, relay_task, TaskEnvelope};
use rightkit_job_queue::JobResult;
use serde_json::{json, Value};

use crate::breaker::RunBreaker;
use crate::{now_ms, AutomationStop, FinishedTask, Journal, KindFacts, Lane, TaskError, TaskInput};

/// The read-only report of the computer's storage.
pub const SNAPSHOT_KIND: &str = "storage.snapshot";
/// A question answered without tools.
pub const REQUEST_KIND: &str = "agent.request";
/// The browser kinds: the task only records what was asked.
pub const BROWSER_KINDS: [&str; 4] = [
    "browser.request",
    "browser.approve",
    "browser.deny",
    "browser.end",
];
/// The only route that may act.
pub const ACT_ROUTE: &str = "claude-code";
/// How long a run may stay without a beat before it counts as stalled.
pub const STALL_AFTER_MS: i64 = 150_000;
/// Questions one device may have queued or running.
pub const MAX_LIVE_ASKS_PER_DEVICE: usize = 3;
/// Agent runs admitted in a burst, and in an hour, before the breaker pauses them.
pub const BURST_RUNS: usize = 20;
pub const HOURLY_RUNS: usize = 200;

/// The breaker on agent runs.
pub const fn run_breaker() -> RunBreaker {
    RunBreaker::new(BURST_RUNS, HOURLY_RUNS)
}

/// One kind's journal facts and who may ask for it.
pub struct KindSpec {
    pub facts: KindFacts,
    pub local_only: bool,
    pub owner_paired_only: bool,
}

const fn browser(name: &'static str) -> KindSpec {
    KindSpec {
        facts: KindFacts {
            effect_free: true,
            ..KindFacts::new(name)
        },
        local_only: true,
        owner_paired_only: false,
    }
}

pub const KINDS: &[KindSpec] = &[
    KindSpec {
        facts: KindFacts {
            read_only: true,
            effect_free: true,
            ..KindFacts::new(SNAPSHOT_KIND)
        },
        local_only: false,
        owner_paired_only: false,
    },
    KindSpec {
        facts: KindFacts {
            effect_free: true,
            lane: Lane::Agent,
            ..KindFacts::new(REQUEST_KIND)
        },
        local_only: true,
        owner_paired_only: false,
    },
    KindSpec {
        facts: KindFacts {
            audited: true,
            beats: true,
            lane: Lane::Act,
            route: Some(ACT_ROUTE),
            ..KindFacts::new(act_params::ACT_KIND)
        },
        local_only: true,
        owner_paired_only: false,
    },
    KindSpec {
        facts: KindFacts {
            effect_free: true,
            beats: true,
            needs_device: true,
            lane: Lane::Relay,
            ..KindFacts::new(relay_task::RELAY_KIND)
        },
        local_only: true,
        owner_paired_only: false,
    },
    KindSpec {
        facts: KindFacts {
            audited: true,
            beats: true,
            lane: Lane::Act,
            route: Some(ACT_ROUTE),
            background_wait_secs: Some(10 * 60),
            ..KindFacts::new(act_params::ENGINE_KIND)
        },
        local_only: true,
        owner_paired_only: false,
    },
    KindSpec {
        facts: KindFacts {
            effect_free: true,
            beats: true,
            lane: Lane::Agent,
            ..KindFacts::new(act_params::ASK_KIND)
        },
        local_only: false,
        owner_paired_only: true,
    },
    browser(BROWSER_KINDS[0]),
    browser(BROWSER_KINDS[1]),
    browser(BROWSER_KINDS[2]),
    browser(BROWSER_KINDS[3]),
];

pub fn facts(name: &str) -> Option<KindFacts> {
    KINDS
        .iter()
        .map(|spec| spec.facts)
        .find(|facts| facts.name == name)
}

pub fn all_facts() -> Vec<KindFacts> {
    KINDS.iter().map(|spec| spec.facts).collect()
}

/// Whether a lost run of `name` is known to have changed nothing; `unsettled` and `no_effect` are
/// the host's effect ledger and receipts.
pub fn lost_run_is_clean(
    name: &str,
    unsettled: impl FnOnce() -> bool,
    no_effect: impl FnOnce() -> bool,
) -> bool {
    facts(name).is_some_and(|facts| facts.lost_run_is_clean(unsettled, no_effect))
}

/// Most tasks of `kind` one origin may have queued or running.
pub fn queue_limit(kind: &str) -> Option<usize> {
    (kind == act_params::ASK_KIND).then_some(MAX_LIVE_ASKS_PER_DEVICE)
}

/// What the engine does for each kind. The snapshot's parts are the status and the scan status.
pub trait Runs {
    /// The breaker in front of every run that calls a model.
    fn admit_run(&self) -> Result<(), TaskError>;
    fn storage(&self) -> Result<(Value, Value), String>;
    fn request(&self, input: &TaskInput<'_>) -> Result<Value, TaskError>;
    fn act(&self, input: &TaskInput<'_>) -> Result<Value, TaskError>;
    fn ask(&self, input: &TaskInput<'_>) -> Result<Value, TaskError>;
    fn engine(&self, input: &TaskInput<'_>) -> Result<Value, TaskError>;
    fn relay(&self, input: &TaskInput<'_>) -> Result<Value, TaskError>;
    /// The submit checks of each kind that has its own ([`check_submit`]).
    fn check_request(&self, submit: &Submit<'_>) -> JobResult<()>;
    fn check_act(&self, submit: &Submit<'_>) -> JobResult<()>;
    fn check_ask(&self, submit: &Submit<'_>) -> JobResult<()>;
    fn check_engine(&self, submit: &Submit<'_>) -> JobResult<()>;
    fn check_relay(&self, submit: &Submit<'_>) -> JobResult<()>;
    /// The sentence for an action whose only route is missing.
    fn route_missing(&self, missing: RouteMissing) -> String;
}

/// What a submission says, before the journal accepts it.
pub struct Submit<'a> {
    pub params: &'a Value,
    pub envelope: &'a TaskEnvelope,
    pub local_device: Option<&'a str>,
}

/// Runs the submit check of `kind`. A kind with none passes.
pub fn check_submit(runs: &dyn Runs, kind: &str, submit: &Submit<'_>) -> JobResult<()> {
    match kind {
        REQUEST_KIND => runs.check_request(submit),
        act_params::ACT_KIND => runs.check_act(submit),
        act_params::ASK_KIND => runs.check_ask(submit),
        act_params::ENGINE_KIND => runs.check_engine(submit),
        relay_task::RELAY_KIND => runs.check_relay(submit),
        _ => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteMissing {
    NotInstalled,
    NotSignedIn,
}

/// Actions have no fallback route: a missing route program becomes `route_unavailable`.
pub fn without_fallback(error: TaskError, words: impl FnOnce(RouteMissing) -> String) -> TaskError {
    let missing = match error.code.as_str() {
        "agent_not_installed" => RouteMissing::NotInstalled,
        "agent_not_signed_in" => RouteMissing::NotSignedIn,
        _ => return error,
    };
    TaskError::new("route_unavailable", words(missing))
}

/// The report a snapshot task returns: the scan's local folders are taken out.
pub fn snapshot(status: Value, mut scan: Value) -> Value {
    if let Value::Object(map) = &mut scan {
        map.remove("running_root");
        map.remove("root");
    }
    json!({
        "schema": 1,
        "taken_at_ms": now_ms(),
        "status": status,
        "scan": scan,
    })
}

pub fn execute(runs: &dyn Runs, input: &TaskInput<'_>) -> Result<Value, TaskError> {
    if [
        REQUEST_KIND,
        act_params::ACT_KIND,
        act_params::ASK_KIND,
        act_params::ENGINE_KIND,
    ]
    .contains(&input.kind)
    {
        runs.admit_run()?;
    }
    let action = |done: Result<Value, TaskError>| {
        done.map_err(|error| without_fallback(error, |missing| runs.route_missing(missing)))
    };
    match input.kind {
        SNAPSHOT_KIND => runs
            .storage()
            .map(|(status, scan)| snapshot(status, scan))
            .map_err(|m| TaskError::new("executor_failed", m)),
        REQUEST_KIND => runs.request(input),
        act_params::ACT_KIND => action(runs.act(input)),
        act_params::ASK_KIND => runs.ask(input),
        act_params::ENGINE_KIND => action(runs.engine(input)),
        relay_task::RELAY_KIND => runs.relay(input),
        kind if BROWSER_KINDS.contains(&kind) => Ok(input.params.clone()),
        other => Err(TaskError::new(
            "executor_failed",
            format!("no executor for task kind {other}"),
        )),
    }
}

/// Who hears that a task finished. A part the host does not build keeps the empty default.
pub trait FinishedSinks {
    /// A task of any kind succeeded: the host keeps its answer.
    fn keep_answer(&self, _task: &FinishedTask<'_>) {}
    /// An action taken from an inbox item succeeded.
    fn inbox_act_succeeded(&self, _item: &str, _action: &str, _task_id: &str) {}
    /// A question or an action finished, whoever asked.
    fn ask_finished(&self, _idempotency_key: &str, _task_id: &str, _succeeded: bool) {}
    /// An inbox action a phone asked for finished.
    fn phone_act_finished(&self, _phone: &str, _item: &str, _succeeded: bool) {}
    /// A standing instruction's run finished.
    fn engine_run_finished(&self, _idempotency_key: &str, _succeeded: bool) {}
}

/// Keeps the answer of a task that succeeded, then tells each sink that the finished task
/// concerns, the inbox first.
pub fn finished(sinks: &dyn FinishedSinks, task: &FinishedTask<'_>) {
    if task.succeeded {
        sinks.keep_answer(task);
    }
    let act = task.kind == act_params::ACT_KIND;
    if act && task.succeeded {
        if let Some((item, action)) = act_params::inbox_ref(task.params) {
            sinks.inbox_act_succeeded(&item, &action, task.id);
        }
    }
    if act || task.kind == act_params::ASK_KIND {
        if let Some(envelope) = task.envelope {
            sinks.ask_finished(&envelope.idempotency_key, task.id, task.succeeded);
        }
    }
    if act {
        if let (Some((item, _)), Some(phone)) = (
            act_params::inbox_ref(task.params),
            act_params::inbox_phone(task.params),
        ) {
            sinks.phone_act_finished(&phone, &item, task.succeeded);
        }
    }
    if task.kind == act_params::ENGINE_KIND {
        if let Some(envelope) = task.envelope {
            sinks.engine_run_finished(&envelope.idempotency_key, task.succeeded);
        }
    }
}

/// Lifts an emergency stop: the breaker is reset before the journal's stop is cleared.
///
/// # Errors
///
/// `breaker_unavailable`, or the journal's refusal.
pub fn resume_agents(
    journal: &Journal,
    breaker: &RunBreaker,
    breaker_path: &Path,
) -> JobResult<AutomationStop> {
    breaker
        .reset(breaker_path)
        .map_err(|message| rightkit_job_queue::JobError::new("breaker_unavailable", message))?;
    journal.set_automation_stopped(false)
}

/// The stop state the owner sees: stopped by the owner or by a tripped breaker.
///
/// # Errors
///
/// The journal's refusal.
pub fn agent_state(
    journal: &Journal,
    breaker: &RunBreaker,
    breaker_path: &Path,
) -> JobResult<AutomationStop> {
    journal.automation_stop().map(|mut stop| {
        stop.stopped |= breaker.tripped(breaker_path);
        stop
    })
}

/// The device registry an ask's origin is checked against, once the device link has opened it.
pub struct RegistryPath(Mutex<Option<PathBuf>>);

impl Default for RegistryPath {
    fn default() -> Self {
        Self::new()
    }
}

impl RegistryPath {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn set(&self, path: PathBuf) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    pub fn get(&self) -> Option<PathBuf> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The folder that holds the registry.
    pub fn folder(&self) -> Option<PathBuf> {
        self.get().and_then(|path| path.parent().map(PathBuf::from))
    }
}

/// Answers one question task: the tool run on [`ACT_ROUTE`], else `quoted` with the words asked,
/// with the attempts recorded on the result.
///
/// # Errors
///
/// `unsupported_origin` for a task with no quoted request, or the run's own failure.
#[cfg(feature = "cli-run")]
pub fn ask_over_routes(
    host: &dyn crate::answer_run::AnswerHost,
    input: &TaskInput<'_>,
    mut with_tools: impl FnMut(&TaskInput<'_>) -> Result<Value, TaskError>,
    quoted: impl Fn(&str) -> Result<Value, TaskError>,
) -> Result<Value, TaskError> {
    let (done, routing) = crate::answer_run::over_routes(host, input.ctl, None, |route| {
        if route != ACT_ROUTE {
            let quote = act_params::quote_of(&input.envelope.intent.source).ok_or_else(|| {
                TaskError::new("unsupported_origin", "agent.ask needs a quoted request")
            })?;
            return quoted(quote);
        }
        with_tools(input)
    })?;
    Ok(crate::with_routing(done, &routing))
}
