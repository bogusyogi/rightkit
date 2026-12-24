//! The tool-using agent run: seals and checks who submitted it, admits tools by mode, runs one call at
//! a time inside the call and time limits, waits for the owner's approval or answer (or parks on it),
//! writes the audit, kills on stop and assembles the result. The product is behind [`AgentRunHost`]:
//! its words, tool lists, limits, paths, tool dispatch, inbox and logs.

use std::fmt::Display;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rightkit_agent_engine_attention::inbox::HumanWake;
use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_agent_task_contract::act_params::{
    self, ASK_DEFAULT_CALLS, ASK_DEFAULT_SECONDS, ActParams as Params, DEFAULT_CALLS,
    DEFAULT_SECONDS, Mode, ModeTools, StopRegistry, SubmitterKind,
};
use rightkit_agent_task_journal::agent_cli::{self, PreparedRun, RunScratch};
use rightkit_agent_task_journal::answer_run::{AnswerHost, claude_program};
use rightkit_agent_task_journal::broker::{self, BrokerIdentity, CallAnswer, ToolBridge};
use rightkit_agent_task_journal::effect_ledger::EffectLedger;
use rightkit_agent_task_journal::now_ms;
use rightkit_agent_task_journal::parked::{Leftovers, ParkedStore};
use rightkit_agent_task_journal::receipts::{self, shows_no_effect};
use rightkit_agent_task_journal::run_gate::{OwnerWait, Refusal, RunGate, WaitBounds, Watch};
use rightkit_agent_task_journal::tool_result::{cap_text, split_image};
use rightkit_agent_task_journal::{RunCtl, RunState, TaskError, TaskInput, job_error};
use rightkit_agent_tools as rk;
use rightkit_job_queue::{JobError, JobResult};
use serde_json::{Value, json};

use crate::agent_catalog::{self, CATALOG, NEEDS_METHOD, NO_EFFECT_CODES, Row, method_of};
use crate::agent_effects::Rules;
use crate::settings::Settings;
use crate::{Requester, approvals, unlock};

/// The limits of a run, chosen by the host.
#[derive(Clone, Copy)]
pub struct RunLimits {
    /// All waits for the owner of one run, added up.
    pub total_wait: Duration,
    /// One wait for an approval.
    pub approval_wait: Duration,
    /// One wait for an answer to a `needs.request`.
    pub needs_wait: Duration,
    pub poll: Duration,
    pub result_bytes: usize,
    pub image_base64: usize,
    pub audit_bytes: u64,
    /// Added to the active time of a read-only run to make the backstop.
    pub read_grace: Duration,
    pub beat_every: Duration,
    pub beat_grace: Duration,
}

/// The owner's answer to a `needs.request`.
pub struct NeedAnswer {
    pub request_id: String,
    pub wakes_task: Value,
    pub result: Value,
}

impl NeedAnswer {
    /// The answer to `request_id` among the Inbox's ended requests.
    pub fn find(wakes: Vec<HumanWake>, request_id: &str) -> Option<Self> {
        wakes
            .into_iter()
            .find(|wake| wake.request_id == request_id)
            .map(|wake| NeedAnswer {
                wakes_task: Value::Bool(wake.wakes_task),
                result: serde_json::to_value(&wake.result).unwrap_or(Value::Null),
                request_id: wake.request_id,
            })
    }
}

/// What the product gives a run. A build without an Inbox keeps the defaults of its methods.
pub trait AgentRunHost: Sync {
    /// The app's name as the owner knows it, for refusals.
    fn app(&self) -> &'static str;
    fn broker(&self) -> &'static BrokerIdentity;
    /// The program, scratch folder, words and stop check shared with tools-off answers.
    fn answers(&self) -> &dyn AnswerHost;
    fn mode_tools(&self) -> ModeTools<'static>;
    fn limits(&self) -> RunLimits;
    /// What a tool says to the model. A tool without a sentence is not offered.
    fn description(&self, tool: &str) -> Option<&'static str>;
    fn preamble(&self, mode: Mode) -> String;
    fn remote_methods(&self) -> &'static [&'static str];
    fn remote_tool(&self, method: &str, args: &Value, requester: &Requester) -> JobResult<Value>;
    fn inbox_built(&self) -> bool;
    fn inbox_switch_on(&self) -> bool;
    fn local_read(&self, _method: &str, _params: &Value) -> JobResult<Value> {
        Err(no_inbox(self.app()))
    }
    fn require_ask_switch(&self) -> Result<(), TaskError>;
    fn verify_engine(&self, input: &TaskInput<'_>) -> Result<(), TaskError>;
    fn engine_prompt(&self, input: &TaskInput<'_>) -> Result<String, TaskError>;
    fn verify_ask_origin(&self, envelope: &TaskEnvelope) -> Result<(), TaskError>;
    fn parked(&self) -> ParkedStore;
    fn resume_note(&self, task_id: &str) -> Option<String>;
    /// The task was parked on the question `request_id`.
    fn record_wait(&self, _task_id: &str, _request_id: &str) {}
    fn effects(&self) -> EffectLedger<Rules>;
    fn audit_path(&self) -> PathBuf;
    fn raise_need(&self, _task_id: &str, _args: &Value) -> JobResult<Value> {
        Err(no_inbox(self.app()))
    }
    fn need_waits(&self, _task_id: &str) -> bool {
        false
    }
    fn need_wake(&self, _request_id: &str) -> Option<NeedAnswer> {
        None
    }
    fn acknowledge_need(&self, _request_id: &str) {}
    fn step_failed(&self, step: &str, error: &dyn Display);
    fn info(&self, event: &str, detail: Value);
    fn warn(&self, event: &str, detail: Value);
}

type Host = &'static dyn AgentRunHost;

const LOCAL_READ_METHODS: &[&str] = &["inbox.list", "inbox.get"];
const CALLER: &str = "agent-act";

#[cfg(target_os = "macos")]
fn screen_permissions() -> Option<(bool, bool)> {
    Some(rightkit_sys::darwin::screen_permissions())
}

#[cfg(not(target_os = "macos"))]
fn screen_permissions() -> Option<(bool, bool)> {
    None
}

fn allows(host: Host, mode: Mode, row: &Row) -> bool {
    mode.allows(row.name, row.effect, &host.mode_tools())
}

/// Replaces any submitter fields a caller sent with the engine's own sealed statement of who it is.
pub fn stamp_submitter(body: &Value, caller_pid: Option<u32>, owner_ui: bool) -> JobResult<Value> {
    let mut body = body.clone();
    let Value::Object(map) = &mut body else {
        return Ok(body);
    };
    let mut params = match map.remove("params") {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(params)) => params,
        Some(other) => {
            map.insert("params".into(), other);
            return Ok(body);
        }
    };
    let claim = act_params::strip_caller_fields(&mut params);
    let Ok(envelope) = serde_json::from_value::<TaskEnvelope>(Value::Object(map.clone())) else {
        map.insert("params".into(), Value::Object(params));
        return Ok(body);
    };
    let requester = unlock::submitter(&json!({ "fromChat": claim }), caller_pid, owner_ui)
        .map_err(|r| JobError::new(r.code, r.message))?;
    let word = match requester {
        Requester::Agent => SubmitterKind::Owner,
        Requester::Chat(id) | Requester::AgentFor(id) => SubmitterKind::Chat(id),
        Requester::Unidentified => SubmitterKind::Local,
    }
    .word();
    let seal = unlock::seal(&act_params::submitter_text(&word, &envelope))
        .map_err(|r| JobError::new(r.code, r.message))?;
    params.insert(
        "submitter".into(),
        json!({ "requester": word, "seal": seal }),
    );
    map.insert("params".into(), Value::Object(params));
    Ok(body)
}

fn run_requester(
    params: &Params,
    envelope: &TaskEnvelope,
    sealed: impl Fn(&str, &str) -> bool,
) -> JobResult<Requester> {
    match act_params::verify_submitter(params, envelope, sealed).map_err(job_error)? {
        SubmitterKind::Owner => Ok(Requester::Agent),
        SubmitterKind::Local => Ok(Requester::Unidentified),
        SubmitterKind::Chat(id) => Ok(Requester::AgentFor(id)),
    }
}

fn tool_on(host: Host, settings: &Settings, method: &str) -> bool {
    agent_catalog::tool_on(settings, method, host.inbox_built(), || {
        host.inbox_switch_on()
    })
}

struct RunSlot {
    host: Host,
    requester: Requester,
    approval: Mutex<Option<String>>,
}

struct AgentTool {
    spec: rk::ToolSpec,
    method: String,
    slot: Arc<RunSlot>,
}

impl rk::Tool for AgentTool {
    fn spec(&self) -> &rk::ToolSpec {
        &self.spec
    }

    fn call(&self, _ctx: &rk::CallCtx, args: Value) -> Result<Value, rk::ToolError> {
        if LOCAL_READ_METHODS.contains(&self.method.as_str()) {
            return self
                .slot
                .host
                .local_read(&self.method, &args)
                .map_err(|e| rk::ToolError::new(e.code, e.message));
        }
        let mut args = match args {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        args.remove("approval");
        args.remove("ownerQuoted");
        args.insert("client".into(), json!("agent-act"));
        if let Some(id) = lock(&self.slot.approval).take() {
            args.insert("approval".into(), json!(id));
        }
        self.slot
            .host
            .remote_tool(&self.method, &Value::Object(args), &self.slot.requester)
            .map_err(|e| rk::ToolError::new(e.code, e.message))
    }
}

struct Switches(Host);

impl rk::ToolAdmission for Switches {
    fn approve(&self, req: &rk::ToolRequest) -> rk::Verdict {
        if tool_on(self.0, &Settings::load(), &method_of(&req.tool)) {
            rk::Verdict::Allow
        } else {
            rk::Verdict::Deny(format!(
                "the tool is switched off in {} settings",
                self.0.app()
            ))
        }
    }
}

fn no_inbox(app: &str) -> JobError {
    JobError::new("not_built", format!("this build of {app} has no Inbox"))
}

fn build_toolbox(host: Host, mode: Mode, requester: Requester) -> (rk::Toolbox, Arc<RunSlot>) {
    let slot = Arc::new(RunSlot {
        host,
        requester,
        approval: Mutex::new(None),
    });
    let mut toolbox = rk::Toolbox::new();
    let mut names = Vec::new();
    for row in CATALOG {
        if !allows(host, mode, row) {
            continue;
        }
        let method = row.method();
        if !host.remote_methods().contains(&method.as_str())
            && !LOCAL_READ_METHODS.contains(&method.as_str())
            && method != NEEDS_METHOD
        {
            continue;
        }
        let effect = if row.effect {
            rk::Effect::Act
        } else {
            rk::Effect::Observe
        };
        let Some(description) = host.description(row.name) else {
            continue;
        };
        let spec = rk::ToolSpec::new(row.name, description, effect, (row.schema)());
        let tool = AgentTool {
            spec,
            method,
            slot: slot.clone(),
        };
        if toolbox.register(Arc::new(tool)).is_ok() {
            names.push(row.name);
        }
    }
    toolbox.allow(CALLER, names);
    toolbox.set_admission(Arc::new(Switches(host)));
    (toolbox, slot)
}

/// The tools a run of this mode would be given now.
pub fn offered(host: Host, mode: Mode) -> Vec<rk::ToolSpec> {
    let settings = Settings::load();
    build_toolbox(host, mode, Requester::Agent)
        .0
        .list_for(CALLER)
        .into_iter()
        .filter(|t| tool_on(host, &settings, &method_of(&t.name)))
        .collect()
}

/// The acceptance checks of an acting run.
pub fn check_submit(
    host: Host,
    params: &Value,
    envelope: &TaskEnvelope,
    local_device: Option<&str>,
) -> JobResult<()> {
    if !switch_on() {
        return Err(JobError::new("agent_actions_off", actions_off(host)));
    }
    let parsed = act_params::parse_params(params).map_err(job_error)?;
    act_params::check_act_envelope(envelope, local_device).map_err(job_error)?;
    if offered(host, Mode::Act).is_empty() {
        return Err(JobError::new(
            "no_tools_enabled",
            format!(
                "no {} tool is switched on for the agent (remoteTools and a tool family, with an approved folder where one is needed); nothing was accepted",
                host.app()
            ),
        ));
    }
    let requester = run_requester(&parsed, envelope, unlock::sealed)?;
    unlock::require_submitter(&Settings::load(), &requester)
        .map_err(|r| JobError::new(r.code, r.message))
}

fn switch_on() -> bool {
    Settings::load().agent_actions
}

fn actions_off(host: Host) -> String {
    format!(
        "agent actions are switched off in {} settings (agentActions)",
        host.app()
    )
}

struct Shared<'a> {
    host: Host,
    ctl: &'a RunCtl<'a>,
    mode: Mode,
    gate: RunGate,
    one_call: Mutex<()>,
    stop_gen: u64,
    tools: rk::Toolbox,
    slot: Arc<RunSlot>,
}

static STOP: StopRegistry = StopRegistry::new();

/// Stops every running run; returns their task ids.
pub fn stop_all() -> Vec<String> {
    STOP.stop_all(u64::try_from(now_ms()).unwrap_or(0))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared<'_> {
    fn stop_asked(&self) -> bool {
        STOP.generation() != self.stop_gen
    }

    fn wait_bounds(&self, one: Duration, label: &'static str) -> WaitBounds {
        WaitBounds {
            one,
            total: self.host.limits().total_wait,
            poll: self.host.limits().poll,
            label,
        }
    }
}

/// Runs one task in `mode`; `route` is the result's route word.
pub fn run(host: Host, input: &TaskInput<'_>, mode: Mode, route: &str) -> Result<Value, TaskError> {
    let started = Instant::now();
    let mut leftovers = Leftovers {
        store: host.parked(),
        task: input.ctl.task_id(),
        keep: false,
    };
    match mode {
        Mode::Act if !switch_on() => {
            return Err(TaskError::new("agent_actions_off", actions_off(host)));
        }
        Mode::Ask | Mode::Brief | Mode::Prepared => {
            host.require_ask_switch()?;
        }
        Mode::Act => {}
    }
    let answers = host.answers();
    answers.require_not_stopped()?;
    let (params, requester) = match mode {
        Mode::Act => {
            let params = act_params::parse_params(input.params)?;
            let store = host.parked();
            let task = input.ctl.task_id();
            let sealed = |text: &str, mac: &str| store.seal_holds(task, text, mac, unlock::sealed);
            let requester =
                run_requester(&params, input.envelope, sealed).and_then(|requester| {
                    unlock::require_submitter(&Settings::load(), &requester)
                        .map(|()| requester)
                        .map_err(|r| JobError::new(r.code, r.message))
                })?;
            (params, requester)
        }
        Mode::Brief | Mode::Prepared => {
            host.verify_engine(input)?;
            let params = act_params::parse_params(&json!({ "schema_version": 1 }))?;
            (params, Requester::Agent)
        }
        Mode::Ask => {
            let params = act_params::parse_ask_params(input.params)?;
            host.verify_ask_origin(input.envelope)?;
            (params, Requester::Agent)
        }
    };
    let engine_request;
    let quote: &str = match mode {
        Mode::Brief | Mode::Prepared => {
            engine_request = host.engine_prompt(input)?;
            &engine_request
        }
        _ => match act_params::quote_of(&input.envelope.intent.source) {
            Some(quote) => quote,
            None => {
                return Err(TaskError::new(
                    "unsupported_origin",
                    format!("{} needs a quoted request", mode.kind()),
                ));
            }
        },
    };
    let tools = offered(host, mode);
    if tools.is_empty() {
        return Err(TaskError::new(
            "no_tools_enabled",
            format!(
                "no {} tool is switched on for this run; nothing was run",
                host.app()
            ),
        ));
    }
    let (default_seconds, default_calls) = match mode {
        Mode::Act => (DEFAULT_SECONDS, DEFAULT_CALLS),
        Mode::Ask | Mode::Brief | Mode::Prepared => (ASK_DEFAULT_SECONDS, ASK_DEFAULT_CALLS),
    };
    let max_active = Duration::from_secs(params.max_seconds.unwrap_or(default_seconds));
    let max_calls = u32::try_from(params.max_calls.unwrap_or(default_calls)).unwrap_or(1);

    let program = claude_program(answers)?;
    let limits = host.limits();
    let identity = host.broker();
    let words = answers.rules().cli;
    let scratch = RunScratch::create(&answers.scratch_root(), answers.scratch_removed())?;
    let config_path = scratch.path().join("mcp.json");
    let (hosted, queue) = broker::start(identity, &config_path)
        .map_err(|message| TaskError::new("agent_failed", message))?;

    let backstop = max_active
        + match mode {
            Mode::Act => limits.total_wait,
            Mode::Ask | Mode::Brief | Mode::Prepared => limits.read_grace,
        };
    let spec = agent_cli::tool_server_spec(
        program,
        &config_path,
        identity.server,
        tools.iter().map(|t| &t.name[..]),
        backstop,
    )
    .ok_or_else(|| {
        TaskError::new(
            "agent_failed",
            "the Claude Code arguments do not keep built-in tools off and MCP strict; the request was not run",
        )
    })?;

    let model = params.model.clone().unwrap_or_default();
    let preamble = host.preamble(mode);
    let resumed = host
        .resume_note(input.ctl.task_id())
        .map(|note| format!("{quote}\n\n{note}"));
    let prepared = PreparedRun::new(
        spec,
        scratch.path(),
        words,
        &preamble,
        resumed.as_deref().unwrap_or(quote),
        &model,
    )?;

    let (gate, slot) = build_toolbox(host, mode, requester);
    let shared = Shared {
        host,
        ctl: input.ctl,
        mode,
        gate: RunGate::new(started, max_active, max_calls),
        one_call: Mutex::new(()),
        stop_gen: STOP.generation(),
        tools: gate,
        slot,
    };
    let permissions = match mode {
        Mode::Act => screen_permissions(),
        Mode::Ask | Mode::Brief | Mode::Prepared => None,
    };
    audit(
        host,
        &json!({
            "task": input.ctl.task_id(), "phase": "start", "tools": tools.len(), "mode": mode.kind(),
            "accessibility": permissions.map(|p| p.0), "screen_recording": permissions.map(|p| p.1),
        }),
    );
    host.info(
        "agent.act.permissions",
        json!({
            "accessibility": permissions.map(|p| p.0),
            "screen_recording": permissions.map(|p| p.1),
        }),
    );
    let _registered = STOP.register(input.ctl.task_id(), scratch.path().to_path_buf());
    let mark = scratch.path().to_string_lossy().into_owned();

    let outcome = std::thread::scope(|scope| {
        let shared = &shared;
        scope.spawn(move || queue.serve(shared.gate.done(), shared));
        let mark = mark.as_str();
        scope.spawn(move || watch_and_kill(shared, backstop, mark));
        let outcome = prepared.complete(words);
        shared.gate.finish();
        outcome
    });
    hosted.shutdown();
    let calls = shared.gate.calls();
    let refused = shared.gate.refused();
    audit(
        host,
        &json!({"task": input.ctl.task_id(), "phase": "stop", "calls": calls, "refused": refused}),
    );
    let ended = shared.gate.ended();
    if shared.gate.parked() {
        leftovers.keep = true;
        if let Ok(done) = &outcome {
            host.parked().keep_said(input.ctl.task_id(), &done.text);
        }
    }

    let done = outcome.map_err(|mapped| {
        TaskError::new(
            &mapped.code,
            format!(
                "{} ({calls} tool call(s) were made; the audit lists them)",
                mapped.message
            ),
        )
    })?;
    Ok(json!({
        "schema_version": 1,
        "kind": mode.kind(),
        "route": route,
        "model": params.model,
        "text": done.text,
        "usage": done.usage,
        "cost_usd": done.cost_usd,
        "duration_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "tool_calls": calls,
        "tool_calls_refused": refused,
        "waited_ms": u64::try_from(shared.gate.waited().as_millis()).unwrap_or(u64::MAX),
        "limit": ended,
    }))
}

impl ToolBridge for Shared<'_> {
    fn list(&self) -> Vec<Value> {
        list_tools(self.host, self.mode)
    }

    fn call(&self, name: &str, arguments: &Value) -> CallAnswer {
        let mut image = None;
        let (text, is_error) = handle_call(self, name, arguments, &mut image);
        CallAnswer {
            text,
            is_error,
            image,
        }
    }

    fn reply_dropped(&self) {
        self.host
            .info("receiver.gone", json!({ "step": "agent_reply" }));
    }
}

fn watch_and_kill(shared: &Shared<'_>, backstop: Duration, mark: &str) {
    let watch = Watch {
        beat_every: shared.host.limits().beat_every,
        beat_grace: shared.host.limits().beat_grace,
        label: "journal::agent_act watch_and_kill pause",
    };
    shared.gate.watch(
        shared.ctl,
        backstop,
        watch,
        || shared.stop_asked(),
        |stopped| {
            let killed = broker::kill_marked(mark, |error| {
                shared.host.step_failed("agent_act.sweep_failed", &error)
            });
            audit(
                shared.host,
                &json!({
                    "task": shared.ctl.task_id(), "phase": "killed",
                    "by": if stopped { "agent.stop" } else { "cancel" }, "processes": killed,
                }),
            );
        },
    );
}

fn list_tools(host: Host, mode: Mode) -> Vec<Value> {
    offered(host, mode)
        .into_iter()
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": t.input_schema}))
        .collect()
}

fn refusal(code: &str, message: &str) -> (String, bool) {
    (json!({"error": message, "code": code}).to_string(), true)
}

fn handle_call(
    shared: &Shared<'_>,
    name: &str,
    arguments: &Value,
    image: &mut Option<(String, String)>,
) -> (String, bool) {
    let _one = lock(&shared.one_call);
    let refuse = |code: &'static str, message: &str| {
        shared.gate.count_refused();
        audit(
            shared.host,
            &json!({"task": shared.ctl.task_id(), "phase": "refused", "tool": name, "code": code}),
        );
        shared.host.warn(
            "agent.act.refused",
            json!({"task": shared.ctl.task_id(), "tool": name, "code": code}),
        );
        let listed = CATALOG.iter().find(|t| t.name == name);
        tool_event(
            shared,
            json!({
                "tool": listed.map(|t| t.method()),
                "effect": listed.map(|t| t.effect),
                "code": code,
                "approved": false,
            }),
        );
        refusal(code, message)
    };
    let admitted = shared.gate.admit(|| {
        shared.ctl.state() == RunState::Stopped
            || shared.stop_asked()
            || shared.host.answers().require_not_stopped().is_err()
    });
    if let Err(refusal) = admitted {
        return refuse(refusal.code(), &refusal_words(shared.host, refusal));
    }
    let Some(tool) = CATALOG.iter().find(|t| t.name == name) else {
        return refuse("unknown_tool", "no such tool");
    };
    if !allows(shared.host, shared.mode, tool) {
        return refuse("unknown_tool", "no such tool");
    }
    if !tool_on(shared.host, &Settings::load(), &tool.method()) {
        return refuse("tool_off", &tool_off(shared.host));
    }
    let Value::Object(args) = arguments.clone() else {
        if arguments.is_null() {
            return call_with_args(shared, tool, serde_json::Map::new(), image);
        }
        return refuse("invalid_request", "arguments must be an object");
    };
    call_with_args(shared, tool, args, image)
}

fn tool_off(host: Host) -> String {
    format!(
        "this tool is switched off in {} settings right now; do not retry it",
        host.app()
    )
}

fn cancelled(host: Host) -> JobError {
    JobError::new(
        "cancelled",
        format!(
            "this task was cancelled or {} is stopping; do not continue",
            host.app()
        ),
    )
}

fn refusal_words(host: Host, refusal: Refusal) -> String {
    match refusal {
        Refusal::Finished => "the run has ended; stop".into(),
        Refusal::Parked => "this task is waiting for the owner's answer; stop now".into(),
        Refusal::Cancelled => format!(
            "this task was cancelled or {} is stopping; do not continue, say what was done",
            host.app()
        ),
        Refusal::TimeLimit => {
            "the time allowed for this task is used up; stop and say what was done and what was not"
                .into()
        }
        Refusal::CallLimit => {
            "the tool calls allowed for this task are used up; stop and say what was done and what was not"
                .into()
        }
    }
}

fn tool_event(shared: &Shared<'_>, detail: Value) {
    if !shared.ctl.tool_event(&detail) {
        shared.host.step_failed(
            "agent_act.journal_event_failed",
            &"the event was not recorded",
        );
    }
}

fn call_with_args(
    shared: &Shared<'_>,
    tool: &Row,
    args: serde_json::Map<String, Value>,
    image: &mut Option<(String, String)>,
) -> (String, bool) {
    let seq = shared.gate.next_call();
    let task = shared.ctl.task_id();
    audit(
        shared.host,
        &json!({"task": task, "seq": seq, "phase": "begin", "tool": tool.method(), "effect": tool.effect}),
    );
    let args = Value::Object(args);
    let (result, approved) = dispatch(shared, tool, &args, seq);
    let code = match &result {
        Ok(_) => "ok".to_string(),
        Err(e) => e.code.clone(),
    };
    audit(
        shared.host,
        &json!({
            "task": task, "seq": seq, "phase": "end", "tool": tool.method(), "effect": tool.effect,
            "code": code, "approved": approved,
        }),
    );
    shared.host.info(
        "agent.act.call",
        json!({"task": task, "seq": seq, "tool": tool.method(), "effect": tool.effect, "code": code, "approved": approved}),
    );
    tool_event(
        shared,
        json!({"seq": seq, "tool": tool.method(), "effect": tool.effect, "code": code, "approved": approved}),
    );
    match result {
        Ok(mut value) => {
            *image = split_image(&mut value, shared.host.limits().image_base64);
            (
                cap_text(value.to_string(), shared.host.limits().result_bytes),
                false,
            )
        }
        Err(error) => (
            cap_text(
                json!({"error": error.message, "code": error.code}).to_string(),
                shared.host.limits().result_bytes,
            ),
            true,
        ),
    }
}

fn gated(
    shared: &Shared<'_>,
    tool: &Row,
    args: &Value,
    approval: Option<&str>,
) -> JobResult<Value> {
    *lock(&shared.slot.approval) = approval.map(str::to_string);
    let result = shared
        .tools
        .call(&rk::Caller::new(CALLER), tool.name, args.clone());
    let _ = lock(&shared.slot.approval).take();
    result.map_err(|e| {
        if e.code == rk::ERR_DENIED {
            JobError::new("tool_off", tool_off(shared.host))
        } else {
            JobError::new(e.code, e.message)
        }
    })
}

fn dispatch(shared: &Shared<'_>, tool: &Row, args: &Value, seq: u32) -> (JobResult<Value>, bool) {
    if tool.name == "needs_request" {
        return (needs_wait(shared, args, seq), false);
    }
    if let Some(found) = read_back(shared, tool, args) {
        return (found, false);
    }
    let read = |name: &str, query: Value| peek(shared, name, query);
    let before =
        match shared
            .host
            .effects()
            .begin(shared.ctl.task_id(), &tool.method(), args, &read)
        {
            Ok(pending) => pending,
            Err(error) => return (Err(error), false),
        };
    let first = gated(shared, tool, args, None);
    shared.host.effects().finish(before, &first);
    let asked = first
        .as_ref()
        .err()
        .filter(|e| e.code == "approval_required")
        .map(|e| e.message.clone());
    let Some(message) = asked else {
        return (first, false);
    };
    if shared.mode != Mode::Act {
        return (
            Err(JobError::new(
                "approval_unavailable",
                "this tool needs the owner's approval, which a read-only question cannot ask for; do not retry it, say what you could not look at",
            )),
            false,
        );
    }
    let Some(id) = request_id(&message) else {
        return (
            Err(JobError::new(
                "approval_unreadable",
                "the approval request could not be identified; nothing was done",
            )),
            false,
        );
    };
    match await_owner(shared, &id, tool, seq) {
        Awaited::Approved { act } => {
            let pending =
                match shared
                    .host
                    .effects()
                    .begin(shared.ctl.task_id(), &tool.method(), args, &read)
                {
                    Ok(pending) => pending,
                    Err(error) => return (Err(error), false),
                };
            let second = gated(shared, tool, args, act.then_some(id.as_str()));
            shared.host.effects().finish(pending, &second);
            if second
                .as_ref()
                .err()
                .is_some_and(|e| e.code == "approval_required")
            {
                return (
                    Err(JobError::new(
                        "approval_expired",
                        "the approval was not accepted for this call; ask again only if the task still needs it",
                    )),
                    false,
                );
            }
            (second, true)
        }
        Awaited::Denied => (
            Err(JobError::new(
                "approval_denied",
                "the owner refused this action. Do not retry it or look for another way; say what you could not do",
            )),
            false,
        ),
        Awaited::Expired => (
            Err(JobError::new(
                "approval_expired",
                "no answer came in time, so nothing was done; do not retry it unless the task still needs it",
            )),
            false,
        ),
        Awaited::Stopped => {
            shared.gate.end("cancelled");
            (Err(cancelled(shared.host)), false)
        }
    }
}

fn peek(shared: &Shared<'_>, name: &str, query: Value) -> Option<Value> {
    CATALOG
        .iter()
        .find(|row| row.name == name && allows(shared.host, shared.mode, row))
        .and_then(|row| gated(shared, row, &query, None).ok())
}

fn read_back(shared: &Shared<'_>, tool: &Row, args: &Value) -> Option<JobResult<Value>> {
    let read = |name: &str, query: Value| peek(shared, name, query);
    let task = shared.ctl.task_id();
    shared
        .host
        .effects()
        .reconcile(
            task,
            &tool.method(),
            args,
            || shared.host.parked().resumed(task),
            &read,
        )
        .map(|happened| {
            happened.map(|outside| {
                json!({
                    "alreadyDone": true,
                    "outsideId": outside,
                    "note": "a read-back shows an earlier attempt of this exact action already took effect, so it was not repeated",
                })
            })
        })
        .transpose()
}

fn needs_wait(shared: &Shared<'_>, args: &Value, seq: u32) -> JobResult<Value> {
    let task = shared.ctl.task_id().to_string();
    let raised = shared.host.raise_need(&task, args)?;
    let id = raised["requestId"].as_str().unwrap_or_default().to_string();
    if id.is_empty() {
        return Err(JobError::new(
            "needs_unreadable",
            "the request could not be identified; nothing was asked",
        ));
    }
    if !shared.ctl.wait_for_user("waiting for the owner's answer") {
        shared.gate.end("cancelled");
        return Err(cancelled(shared.host));
    }
    audit(
        shared.host,
        &json!({"task": task, "seq": seq, "phase": "waiting", "tool": NEEDS_METHOD}),
    );
    let waited = shared.gate.wait_for_owner(
        shared.ctl,
        shared.wait_bounds(
            shared.host.limits().needs_wait,
            "journal::agent_act needs_wait pause",
        ),
        || shared.stop_asked(),
        || {
            if shared.host.need_waits(&task) {
                return None;
            }
            shared.host.need_wake(&id)
        },
    );
    let mut stopped = matches!(waited, OwnerWait::Stopped);
    let answer = match waited {
        OwnerWait::Answered(wake) => Some(wake),
        OwnerWait::Stopped | OwnerWait::TimedOut => None,
    };
    audit(
        shared.host,
        &json!({
            "task": task, "seq": seq, "phase": "answered", "tool": NEEDS_METHOD,
            "code": if answer.is_some() { "answered" } else if stopped { "stopped" } else { "pending" },
        }),
    );
    if !stopped {
        stopped = !match answer {
            Some(_) => shared.ctl.resume(),
            None => {
                shared.host.parked().write(
                    &task,
                    "asked",
                    &json!({"requestId": id, "asked": args}),
                );
                shared.ctl.park()
            }
        };
    }
    if stopped {
        shared.gate.end("cancelled");
        return Err(cancelled(shared.host));
    }
    match answer {
        Some(wake) => {
            shared.host.acknowledge_need(&wake.request_id);
            Ok(json!({
                "requestId": wake.request_id,
                "answered": wake.wakes_task,
                "result": wake.result,
            }))
        }
        None => {
            shared.gate.park();
            shared.host.record_wait(&task, &id);
            Ok(json!({
                "requestId": id,
                "answered": false,
                "state": "pending",
                "note": format!(
                    "the owner has not answered yet; {} keeps the request and continues this task when they do. Stop now and say you are waiting. Do not ask again.",
                    shared.host.app()
                ),
            }))
        }
    }
}

fn request_id(message: &str) -> Option<String> {
    let start = message.find("(request ")? + "(request ".len();
    let id: String = message[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    (!id.is_empty() && id.len() <= 32 && message[start + id.len()..].starts_with(')')).then_some(id)
}

enum Awaited {
    Approved { act: bool },
    Denied,
    Expired,
    Stopped,
}

fn await_owner(shared: &Shared<'_>, id: &str, tool: &Row, seq: u32) -> Awaited {
    let task = shared.ctl.task_id();
    if !shared.ctl.wait_for_user("waiting for the owner's approval") {
        return Awaited::Stopped;
    }
    audit(
        shared.host,
        &json!({"task": task, "seq": seq, "phase": "waiting", "tool": tool.method()}),
    );
    let waited = shared.gate.wait_for_owner(
        shared.ctl,
        shared.wait_bounds(
            shared.host.limits().approval_wait,
            "journal::agent_act await_owner pause",
        ),
        || shared.stop_asked(),
        || match approvals::serve_outcome(id) {
            Ok(outcome) => match outcome.state.as_str() {
                "approved" => Some(Awaited::Approved {
                    act: outcome.kind == "act",
                }),
                "denied" => Some(Awaited::Denied),
                "pending" => None,
                _ => Some(Awaited::Expired),
            },
            Err(_) => Some(Awaited::Expired),
        },
    );
    let mut verdict = match waited {
        OwnerWait::Answered(found) => found,
        OwnerWait::Stopped => Awaited::Stopped,
        OwnerWait::TimedOut => Awaited::Expired,
    };
    let code = match &verdict {
        Awaited::Approved { .. } => "approved",
        Awaited::Denied => "denied",
        Awaited::Expired => "expired",
        Awaited::Stopped => "stopped",
    };
    audit(
        shared.host,
        &json!({"task": task, "seq": seq, "phase": "answered", "tool": tool.method(), "code": code}),
    );
    if !matches!(verdict, Awaited::Stopped) && !shared.ctl.resume() {
        verdict = Awaited::Stopped;
    }
    verdict
}

fn audit(host: Host, record: &Value) {
    let appended = receipts::append_audit(host.audit_path(), host.limits().audit_bytes, record);
    if let Err(error) = appended {
        host.step_failed("agent_act.audit_append_failed", &error);
    }
}

/// Reads back the effects a lost run left held.
pub fn reconcile_lost_effects(host: Host) {
    let read = |name: &str, query: Value| {
        host.remote_tool(&method_of(name), &query, &Requester::Agent)
            .ok()
    };
    if let Err(error) = host.effects().reconcile_held(&read) {
        host.warn("agent.act.reconcile_failed", json!({ "code": error.code }));
    }
}

/// Whether the audit proves that none of this task's calls changed anything.
pub fn receipt_shows_no_effect(host: Host, task_id: &str) -> bool {
    shows_no_effect(
        &receipts::audit_files(&host.audit_path())
            .each_ref()
            .map(PathBuf::as_path),
        task_id,
        NO_EFFECT_CODES,
    )
}

/// [`stamp_submitter`] for a `task.submit` body whose kind is one of `kinds`; `None` for any
/// other body, which the host passes on as it is. `owner_ui` is asked only for a matching kind.
///
/// # Errors
///
/// A refusal of the submitter.
pub fn stamp_submitter_for(
    body: &Value,
    kinds: &[&str],
    caller_pid: Option<u32>,
    owner_ui: impl FnOnce() -> bool,
) -> JobResult<Option<Value>> {
    let listed = body
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| kinds.contains(&kind));
    if !listed {
        return Ok(None);
    }
    stamp_submitter(body, caller_pid, owner_ui()).map(Some)
}

/// Refuses a caller whose submitter is not accepted: an engine asks this before it serves the
/// owner's Inbox. Only the `fromChat` field of `params` is read.
///
/// # Errors
///
/// The submitter rule's refusal.
pub fn require_identified_submitter(
    params: &Value,
    caller_pid: Option<u32>,
    owner_ui: bool,
) -> JobResult<()> {
    let claim = json!({ "fromChat": params.get("fromChat").cloned().unwrap_or(Value::Null) });
    let requester = unlock::submitter(&claim, caller_pid, owner_ui)
        .map_err(|r| JobError::new(r.code, r.message))?;
    unlock::require_submitter(&Settings::load(), &requester)
        .map_err(|r| JobError::new(r.code, r.message))
}

/// The tools each mode of an assistant run may use: an ask reads, a brief reads mail and calendar,
/// a prepared action may also draft, label and archive mail. Acting is not limited by this list.
pub const ASSISTANT_MODE_TOOLS: ModeTools<'static> = ModeTools {
    ask_only: &["inbox_list", "inbox_get"],
    ask: &[
        "google_mail_list",
        "google_mail_read",
        "google_calendar_list",
        "inbox_list",
        "inbox_get",
    ],
    brief: &[
        "google_mail_list",
        "google_mail_read",
        "google_calendar_list",
        "inbox_list",
        "inbox_get",
    ],
    prepared: &[
        "google_mail_list",
        "google_mail_read",
        "google_calendar_list",
        "inbox_list",
        "inbox_get",
        "google_mail_draft",
        "google_mail_label",
        "google_mail_archive",
    ],
};

/// The limits of an assistant run on the owner's computer.
pub const ASSISTANT_RUN_LIMITS: RunLimits = RunLimits {
    total_wait: Duration::from_secs(30 * 60),
    approval_wait: Duration::from_secs(10 * 60 + 15),
    needs_wait: Duration::from_secs(10 * 60),
    poll: Duration::from_millis(500),
    result_bytes: 48 * 1024,
    image_base64: 5 * 1024 * 1024,
    audit_bytes: 4 * 1024 * 1024,
    read_grace: Duration::from_secs(30),
    beat_every: Duration::from_secs(20),
    beat_grace: Duration::from_secs(60),
};

/// Which profile card a run of `mode` is told about; empty: the general card.
pub fn profile_card_kind(mode: Mode) -> &'static str {
    match mode {
        Mode::Prepared => "reply",
        Mode::Brief => "mail",
        Mode::Act | Mode::Ask => "",
    }
}

#[cfg(test)]
mod need_answer_tests {
    use super::*;

    fn wake(request_id: &str) -> HumanWake {
        HumanWake {
            request_id: request_id.to_string(),
            revision: 1,
            task_id: "task-1".to_string(),
            agent_id: "agent".to_string(),
            step_id: "step".to_string(),
            state: rightkit_agent_task_contract::human_request::RequestState::Denied,
            wakes_task: false,
            result: rightkit_agent_task_contract::human_request::ModelVisibleResult::Denied,
        }
    }

    #[test]
    fn the_answer_is_found_by_its_request_id() {
        let found = NeedAnswer::find(vec![wake("a"), wake("b")], "b").expect("found");
        assert_eq!(found.request_id, "b");
        assert_eq!(found.wakes_task, Value::Bool(false));
        assert_eq!(found.result, serde_json::json!({ "status": "denied" }));
        assert!(NeedAnswer::find(vec![wake("a")], "b").is_none());
    }
}
