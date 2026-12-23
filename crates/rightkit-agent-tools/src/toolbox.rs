//! [`Toolbox`]: the registry and the one gate every call passes.
//!
//! Order: lookup, hard exposure rules, the reviewed exposure table when one is switched on
//! ([`Toolbox::enable_exposure_table`]: door, run profile, refusals), per-caller allowlist,
//! argument schema, the caller's admission hook (typed, content-free, may deny before any side
//! effect; a tool that asks once is refused when no hook can ask), execute, settle, journal.

use crate::exposure::{self, ExposureTable};
use crate::spec::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Content-free description of one intended call (no argument values).
#[derive(Debug, Clone)]
pub struct ToolRequest {
    pub caller: String,
    pub tool: String,
    pub subject: Option<String>,
    pub effect: Effect,
    /// What the call can cost the person.
    pub consequence: Consequence,
    /// Whether the person is asked once before it acts; the admission hook is where it asks.
    pub ask: Ask,
    /// The computer the call runs on.
    pub target: TargetDevice,
    /// The door the call came in by, when the receiving process set one.
    pub surface: Option<Surface>,
    /// The agent the call is made for, when it is a named agent's.
    pub agent: Option<String>,
    /// Top-level argument names, never values.
    pub arg_keys: Vec<String>,
    pub arg_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny(String),
}

/// The caller-supplied pre-effect hook (CodeRight EFF-001: validate, approve,
/// execute, settle). `approve` runs after the toolbox's own validation and
/// before the tool does anything; a denial executes nothing.
pub trait ToolAdmission: Send + Sync {
    fn approve(&self, req: &ToolRequest) -> Verdict;
    fn settle(&self, _req: &ToolRequest, _ok: bool, _error_code: Option<&str>) {}
}

/// Lifecycle events for the caller's journal. Content-free.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolEvent {
    Started {
        caller: String,
        tool: String,
    },
    Denied {
        caller: String,
        tool: String,
        by: DeniedBy,
        reason: String,
    },
    Settled {
        caller: String,
        tool: String,
        ok: bool,
        error_code: Option<String>,
        millis: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeniedBy {
    Exposure,
    Allowlist,
    Arguments,
    Admission,
}

impl ToolEvent {
    pub fn to_value(&self) -> Value {
        match self {
            ToolEvent::Started { caller, tool } => {
                json!({"event": "started", "caller": caller, "tool": tool})
            }
            ToolEvent::Denied {
                caller,
                tool,
                by,
                reason,
            } => {
                json!({"event": "denied", "caller": caller, "tool": tool, "by": format!("{by:?}").to_lowercase(), "reason": reason})
            }
            ToolEvent::Settled {
                caller,
                tool,
                ok,
                error_code,
                millis,
            } => {
                json!({"event": "settled", "caller": caller, "tool": tool, "ok": ok, "error": error_code, "ms": millis})
            }
        }
    }
}

pub trait Journal: Send + Sync {
    fn record(&self, event: &ToolEvent);
}

#[derive(Default)]
pub struct MemoryJournal(Mutex<Vec<ToolEvent>>);
impl MemoryJournal {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn events(&self) -> Vec<ToolEvent> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
impl Journal for MemoryJournal {
    fn record(&self, event: &ToolEvent) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event.clone());
    }
}

/// Content-free counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Metrics {
    pub calls: u64,
    pub ok: u64,
    pub failed: u64,
    pub denied: u64,
}

#[derive(Default)]
struct Counters {
    calls: AtomicU64,
    ok: AtomicU64,
    failed: AtomicU64,
    denied: AtomicU64,
}

/// `*` matches everything, `prefix*` a prefix, anything else exactly. Patterns
/// are matched against `<tool>` and, for tools that carry a subject, against
/// `<tool>:<subject>`; a tool with a subject needs a pattern that matches the
/// full `<tool>:<subject>` form.
fn pattern_matches(pattern: &str, candidate: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => candidate.starts_with(prefix),
        None => pattern == candidate,
    }
}

pub struct Toolbox {
    tools: BTreeMap<String, Arc<dyn Tool>>,
    allow: HashMap<String, Vec<String>>,
    admission: Option<Arc<dyn ToolAdmission>>,
    journals: Vec<Arc<dyn Journal>>,
    counters: Counters,
    /// Apps whose `<app>.*` tools also get the dictation exposure layer.
    dictation_apps: std::collections::HashSet<String>,
    /// The reviewed table, once switched on; every registered spec has a row.
    exposure: Option<ExposureTable>,
    episodes: Vec<Arc<dyn EpisodeSink>>,
    episode_seq: AtomicU64,
}

/// What one call did, gathered as it runs, for its episode.
#[derive(Default)]
struct Trace {
    known: bool,
    subject: Option<String>,
    effect: Option<Effect>,
    arg_keys: Vec<String>,
    started: bool,
    cancelled_before_start: bool,
    denied: Option<(DeniedBy, String)>,
    output_keys: Vec<String>,
    output_bytes: usize,
    millis: u64,
}

impl Default for Toolbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Toolbox {
    pub fn new() -> Self {
        Self {
            tools: BTreeMap::new(),
            allow: HashMap::new(),
            admission: None,
            journals: vec![],
            counters: Counters::default(),
            dictation_apps: Default::default(),
            exposure: None,
            episodes: vec![],
            episode_seq: AtomicU64::new(0),
        }
    }

    /// Send a typed episode for every call to `sink` (R11 A24). No sink, no episodes, so a
    /// toolbox built today behaves as before.
    pub fn add_episode_sink(&mut self, sink: Arc<dyn EpisodeSink>) -> &mut Self {
        self.episodes.push(sink);
        self
    }

    /// Switch on the reviewed exposure table ([`ExposureTable`]): from now on every call is also
    /// decided by the tool's door list, run-profile list and refusal, read from its spec fields,
    /// and a tool that asks once is refused unless an admission hook is set to ask. Tools
    /// registered later get their row as they register. Off by default, so a toolbox built
    /// today behaves as before.
    pub fn enable_exposure_table(&mut self) -> &mut Self {
        let apps: Vec<String> = self.dictation_apps.iter().cloned().collect();
        self.exposure = Some(ExposureTable::from_specs(
            self.tools.values().map(|t| t.spec()),
            &apps,
        ));
        self
    }

    /// The reviewed table, when switched on.
    pub fn exposure_table(&self) -> Option<&ExposureTable> {
        self.exposure.as_ref()
    }

    /// Apply the dictation exposure layer ([`exposure::forbidden_with`]) to every `<app>.*`
    /// tool and its subject. Call before registering that app's tools.
    pub fn protect_dictation(&mut self, app: impl Into<String>) {
        self.dictation_apps.insert(app.into());
    }

    /// The hard exposure verdict for `name` (a tool name, or that tool's subject).
    fn exposure_forbidden(&self, tool: &str, name: &str) -> Option<String> {
        let app = tool.split('.').next().unwrap_or_default();
        exposure::forbidden_with(name, self.dictation_apps.contains(app))
    }

    /// Register a tool. Names that the hard exposure rules forbid are refused
    /// here, so they cannot even be listed.
    pub fn register(&mut self, tool: Arc<dyn Tool>) -> Result<(), ToolError> {
        let name = tool.spec().name.clone();
        if let Some(why) = self.exposure_forbidden(&name, &name) {
            return Err(ToolError::new(ERR_NOT_EXPOSED, why));
        }
        if let Some(table) = &mut self.exposure {
            let app = name.split('.').next().unwrap_or_default();
            table.insert(tool.spec(), self.dictation_apps.contains(app));
        }
        self.tools.insert(name, tool);
        Ok(())
    }

    pub fn register_all(&mut self, tools: Vec<Arc<dyn Tool>>) -> Result<(), ToolError> {
        tools.into_iter().try_for_each(|t| self.register(t))
    }

    /// Let `caller` use tools matching `patterns` (`*`, `prefix*`, exact; see `pattern_matches`).
    pub fn allow<I: IntoIterator<Item = S>, S: Into<String>>(
        &mut self,
        caller: &str,
        patterns: I,
    ) -> &mut Self {
        self.allow
            .entry(caller.to_string())
            .or_default()
            .extend(patterns.into_iter().map(Into::into));
        self
    }

    /// Let the grant's caller use the grant's tool patterns. A revoked grant adds nothing.
    pub fn allow_grant(&mut self, grant: &crate::grants::Grant) -> &mut Self {
        if grant.is_active() {
            self.allow(&grant.caller, grant.tools.iter().cloned());
        }
        self
    }

    pub fn set_admission(&mut self, hook: Arc<dyn ToolAdmission>) -> &mut Self {
        self.admission = Some(hook);
        self
    }

    pub fn add_journal(&mut self, j: Arc<dyn Journal>) -> &mut Self {
        self.journals.push(j);
        self
    }

    pub fn metrics(&self) -> Metrics {
        Metrics {
            calls: self.counters.calls.load(Ordering::SeqCst),
            ok: self.counters.ok.load(Ordering::SeqCst),
            failed: self.counters.failed.load(Ordering::SeqCst),
            denied: self.counters.denied.load(Ordering::SeqCst),
        }
    }

    fn permitted(&self, caller: &str, tool: &str, subject: Option<&str>) -> bool {
        let Some(patterns) = self.allow.get(caller) else {
            return false;
        };
        match subject {
            Some(s) => {
                let full = format!("{tool}:{s}");
                patterns.iter().any(|p| pattern_matches(p, &full))
            }
            None => patterns.iter().any(|p| pattern_matches(p, tool)),
        }
    }

    /// Specs visible to `caller` on its door and run profile: [`Toolbox::list_for`] narrowed by
    /// the exposure table when it is switched on. A tool the table refuses is never listed.
    pub fn list_for_caller(&self, caller: &Caller) -> Vec<ToolSpec> {
        let listed = self.list_for(&caller.app);
        let Some(table) = &self.exposure else {
            return listed;
        };
        listed
            .into_iter()
            .filter(|spec| table.decide(&spec.name, None, caller).is_ok())
            .collect()
    }

    /// Specs visible to `caller`: only tools it may call at all (subject-carrying
    /// tools are listed when any pattern could match them).
    pub fn list_for(&self, caller: &str) -> Vec<ToolSpec> {
        let Some(patterns) = self.allow.get(caller) else {
            return vec![];
        };
        self.tools
            .values()
            .filter(|t| {
                let n = &t.spec().name;
                patterns.iter().any(|p| {
                    pattern_matches(p, n)
                        || p.starts_with(&format!("{n}:"))
                        || (p.ends_with('*') && n.starts_with(p.trim_end_matches('*')))
                })
            })
            .map(|t| t.spec().clone())
            .collect()
    }

    pub fn list_all(&self) -> Vec<ToolSpec> {
        self.tools.values().map(|t| t.spec().clone()).collect()
    }

    fn emit(&self, ev: ToolEvent) {
        for j in &self.journals {
            j.record(&ev);
        }
    }

    fn deny(
        &self,
        trace: &mut Trace,
        caller: &str,
        tool: &str,
        by: DeniedBy,
        code: &str,
        reason: String,
    ) -> ToolError {
        self.counters.denied.fetch_add(1, Ordering::SeqCst);
        trace.denied = Some((by, code.to_string()));
        self.emit(ToolEvent::Denied {
            caller: caller.into(),
            tool: tool.into(),
            by,
            reason: reason.clone(),
        });
        ToolError::new(code, reason)
    }

    pub fn call(&self, caller: &Caller, name: &str, args: Value) -> Result<Value, ToolError> {
        self.call_cancellable(caller, name, args, &CancelToken::new())
    }

    pub fn call_cancellable(
        &self,
        caller: &Caller,
        name: &str,
        args: Value,
        cancel: &CancelToken,
    ) -> Result<Value, ToolError> {
        self.call_in_episode(caller, name, args, cancel, &EpisodeContext::default())
    }

    /// [`Toolbox::call_cancellable`] with what the caller knows about the step, kept on the
    /// episode each sink receives (R11 A24).
    pub fn call_in_episode(
        &self,
        caller: &Caller,
        name: &str,
        args: Value,
        cancel: &CancelToken,
        context: &EpisodeContext,
    ) -> Result<Value, ToolError> {
        let mut trace = Trace::default();
        let res = self.call_traced(caller, name, args, cancel, &mut trace);
        if !self.episodes.is_empty() {
            let episode = self.episode(caller, name, context, trace, &res);
            for sink in &self.episodes {
                sink.record(&episode);
            }
        }
        res
    }

    fn episode(
        &self,
        caller: &Caller,
        name: &str,
        context: &EpisodeContext,
        trace: Trace,
        res: &Result<Value, ToolError>,
    ) -> ToolEpisode {
        let (status, failure) = match res {
            Ok(_) => (EffectStatus::Done, None),
            Err(_) if !trace.known => (EffectStatus::Intended, Some(FailureClass::UnknownTool)),
            Err(_) if trace.denied.is_some() => {
                let (by, code) = trace
                    .denied
                    .clone()
                    .unwrap_or((DeniedBy::Admission, String::new()));
                (
                    EffectStatus::Intended,
                    Some(FailureClass::Denied {
                        by: format!("{by:?}").to_lowercase(),
                        code,
                    }),
                )
            }
            Err(_) if trace.cancelled_before_start => {
                (EffectStatus::Intended, Some(FailureClass::Cancelled))
            }
            Err(e) => {
                let status = if trace.effect == Some(Effect::Observe) {
                    EffectStatus::Intended
                } else {
                    EffectStatus::Uncertain
                };
                let failure = if e.code == ERR_CANCELLED {
                    FailureClass::Cancelled
                } else {
                    FailureClass::Failed {
                        code: e.code.clone(),
                    }
                };
                (status, Some(failure))
            }
        };
        let episode_id = context.episode_id.clone().unwrap_or_else(|| {
            format!("ep-{}", self.episode_seq.fetch_add(1, Ordering::SeqCst) + 1)
        });
        ToolEpisode {
            episode_id,
            task_ref: context.task_ref.clone(),
            objective: context.objective.clone(),
            expected_state: context.expected_state.clone(),
            inputs: context.inputs.clone(),
            caller: caller.app.clone(),
            agent: caller.agent.clone(),
            tool: name.to_string(),
            subject: trace.subject,
            effect: trace.effect.map(|e| format!("{e:?}").to_lowercase()),
            status,
            arg_keys: trace.arg_keys,
            output_keys: trace.output_keys,
            output_bytes: trace.output_bytes,
            versions: context.versions.clone(),
            verified_postcondition: None,
            failure,
            predecessors: context.predecessors.clone(),
            predecessors_verified: context.predecessors_verified
                && !context.predecessors.is_empty(),
            millis: trace.millis,
        }
    }

    fn call_traced(
        &self,
        caller: &Caller,
        name: &str,
        args: Value,
        cancel: &CancelToken,
        trace: &mut Trace,
    ) -> Result<Value, ToolError> {
        self.counters.calls.fetch_add(1, Ordering::SeqCst);
        let tool = self
            .tools
            .get(name)
            .cloned()
            .ok_or_else(|| ToolError::new(ERR_UNKNOWN_TOOL, format!("no tool `{name}`")))?;
        let subject = tool.subject(&args);
        trace.known = true;
        trace.subject = subject.clone();
        trace.effect = Some(tool.spec().effect);
        trace.arg_keys = args
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();

        if let Some(why) = self.exposure_forbidden(name, name).or_else(|| {
            subject
                .as_deref()
                .and_then(|s| self.exposure_forbidden(name, s))
        }) {
            return Err(self.deny(
                trace,
                &caller.app,
                name,
                DeniedBy::Exposure,
                ERR_NOT_EXPOSED,
                why,
            ));
        }
        let mut asks_once = false;
        if let Some(table) = &self.exposure {
            match table.decide(name, subject.as_deref(), caller) {
                Ok(row) => asks_once = row.ask == Ask::Once,
                Err(e) => {
                    let by = if e.code == ERR_NOT_EXPOSED {
                        DeniedBy::Exposure
                    } else {
                        DeniedBy::Allowlist
                    };
                    return Err(self.deny(trace, &caller.app, name, by, &e.code, e.message));
                }
            }
        }
        if !self.permitted(&caller.app, name, subject.as_deref()) {
            let what = subject
                .as_deref()
                .map(|s| format!("{name}:{s}"))
                .unwrap_or_else(|| name.to_string());
            return Err(self.deny(
                trace,
                &caller.app,
                name,
                DeniedBy::Allowlist,
                ERR_NOT_ALLOWED,
                format!("`{}` may not call `{what}`", caller.app),
            ));
        }
        if let Err(e) = validate_args(&tool.spec().input_schema, &args) {
            return Err(self.deny(
                trace,
                &caller.app,
                name,
                DeniedBy::Arguments,
                ERR_INVALID_ARGS,
                e,
            ));
        }

        let req = ToolRequest {
            caller: caller.app.clone(),
            tool: name.to_string(),
            subject,
            effect: tool.spec().effect,
            consequence: tool.spec().consequence,
            ask: tool.spec().ask,
            target: tool.spec().target.clone(),
            surface: caller.surface,
            agent: caller.agent.clone(),
            arg_keys: args
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default(),
            arg_bytes: args.to_string().len(),
        };
        match &self.admission {
            Some(h) => {
                if let Verdict::Deny(reason) = h.approve(&req) {
                    return Err(self.deny(
                        trace,
                        &caller.app,
                        name,
                        DeniedBy::Admission,
                        ERR_DENIED,
                        reason,
                    ));
                }
            }
            None if asks_once => {
                return Err(self.deny(
                    trace,
                    &caller.app,
                    name,
                    DeniedBy::Admission,
                    ERR_DENIED,
                    format!("`{name}` asks once before it acts and nothing is set to ask"),
                ));
            }
            None => {}
        }

        self.emit(ToolEvent::Started {
            caller: caller.app.clone(),
            tool: name.into(),
        });
        let started = Instant::now();
        let ctx = CallCtx { caller, cancel };
        let res = if cancel.is_cancelled() {
            trace.cancelled_before_start = true;
            Err(ToolError::new(ERR_CANCELLED, "cancelled before start"))
        } else {
            trace.started = true;
            tool.call(&ctx, args)
        };
        if let Ok(value) = &res {
            trace.output_keys = value
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            trace.output_bytes = value.to_string().len();
        }
        trace.millis = started.elapsed().as_millis() as u64;
        let (ok, code) = match &res {
            Ok(_) => (true, None),
            Err(e) => (false, Some(e.code.clone())),
        };
        if ok {
            self.counters.ok.fetch_add(1, Ordering::SeqCst);
        } else {
            self.counters.failed.fetch_add(1, Ordering::SeqCst);
        }
        if let Some(h) = &self.admission {
            h.settle(&req, ok, code.as_deref());
        }
        self.emit(ToolEvent::Settled {
            caller: caller.app.clone(),
            tool: name.into(),
            ok,
            error_code: code,
            millis: started.elapsed().as_millis() as u64,
        });
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::control::{control_tools, AppProfile, CONTROL_METHODS};
    use crate::{add_app, control_toolbox, CTL_CALLER};
    use rightkit_daemon::Suite;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;

    // The hard exposure rules, refused at the gate before any connection (the negative gate).

    struct Probe {
        spec: ToolSpec,
        calls: Arc<AtomicUsize>,
    }

    impl Tool for Probe {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        /// The inner verb, as `<app>.command` carries one: the `name` argument.
        fn subject(&self, args: &Value) -> Option<String> {
            args["name"].as_str().map(str::to_string)
        }
        fn call(&self, _ctx: &CallCtx, args: Value) -> Result<Value, ToolError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(args)
        }
    }

    fn probe(name: &str, calls: &Arc<AtomicUsize>) -> Arc<dyn Tool> {
        Arc::new(Probe {
            spec: ToolSpec::new(
                name,
                "probe",
                Effect::Act,
                json!({"type": "object", "properties": {"name": {"type": "string"}}}),
            ),
            calls: calls.clone(),
        })
    }

    #[test]
    fn a_paste_or_pasteboard_tool_cannot_register_for_any_app() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut tb = Toolbox::new();
        for name in [
            "paste",
            "desktop.paste",
            "genright.paste",
            "genright.pasteText",
            "genright.paste_text",
            "desktop.clipboard",
            "desktop.getClipboard",
            "browser.read-pasteboard",
            "app.readpasteboard",
            "app.pasting",
        ] {
            let err = tb.register(probe(name, &calls)).unwrap_err();
            assert_eq!(err.code, ERR_NOT_EXPOSED, "{name}");
        }
        assert!(
            tb.list_all().is_empty(),
            "a refused tool is not even listed"
        );
        // A dictation app refuses the dictation names as well, but only that app.
        tb.protect_dictation("heardright");
        for name in [
            "heardright.start_dictation",
            "heardright.history",
            "heardright.pushToTalk",
        ] {
            assert_eq!(
                tb.register(probe(name, &calls)).unwrap_err().code,
                ERR_NOT_EXPOSED,
                "{name}"
            );
        }
        tb.register(probe("genright.history", &calls)).unwrap();
    }

    #[test]
    fn a_paste_command_is_refused_even_for_a_caller_allowed_everything() {
        let calls = Arc::new(AtomicUsize::new(0));
        let journal = MemoryJournal::new();
        let mut tb = Toolbox::new();
        tb.register(probe("genright.command", &calls)).unwrap();
        tb.allow("tester", ["*"]);
        tb.add_journal(journal.clone());
        for name in [
            "paste",
            "paste_text",
            "pasteText",
            "readPasteboard",
            "getclipboardtext",
        ] {
            let err = tb
                .call(
                    &Caller::new("tester"),
                    "genright.command",
                    json!({"name": name}),
                )
                .unwrap_err();
            assert_eq!(err.code, ERR_NOT_EXPOSED, "{name}");
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a refused command never runs"
        );
        assert_eq!(
            journal
                .events()
                .iter()
                .filter(|e| matches!(
                    e,
                    ToolEvent::Denied {
                        by: DeniedBy::Exposure,
                        ..
                    }
                ))
                .count(),
            5
        );
        // An ordinary command passes the same gate.
        assert!(tb
            .call(
                &Caller::new("tester"),
                "genright.command",
                json!({"name": "list_models"})
            )
            .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    const GENERIC_READS: [&str; 6] = ["eval", "dom", "ax", "screenshot", "wait", "batch"];

    fn suite() -> (tempfile::TempDir, Suite) {
        let dir = tempfile::tempdir().unwrap();
        let suite = Suite::at(dir.path().join("suite")).unwrap();
        (dir, suite)
    }

    fn assert_no_generic_reads(tb: &Toolbox) {
        let names: Vec<String> = tb.list_all().into_iter().map(|s| s.name).collect();
        for m in GENERIC_READS {
            let tool = format!("heardright.{m}");
            assert!(!names.contains(&tool), "{tool} must not exist: {names:?}");
            // Called by name, as the sole caller allowed everything, it is simply unknown.
            let err = tb
                .call(
                    &Caller::new(CTL_CALLER),
                    &tool,
                    json!({"js": "1", "selector": "x"}),
                )
                .unwrap_err();
            assert_eq!(err.code, ERR_UNKNOWN_TOOL, "{tool}");
        }
    }

    /// A sensitive profile's only app command channel is its listed read-only commands; `eval` is not
    /// one of them, and `heardright.command` refuses it at the allowlist, before any connection.
    fn assert_commands_are_listed_only(tb: &Toolbox) {
        for command in [
            "eval",
            "dom",
            "screenshot",
            "transcribe_all",
            "start_dictation",
            "pasteText",
        ] {
            let err = tb
                .call(
                    &Caller::new(CTL_CALLER),
                    "heardright.command",
                    json!({"name": command}),
                )
                .unwrap_err();
            assert!(
                err.code == ERR_NOT_ALLOWED || err.code == ERR_NOT_EXPOSED,
                "{command}: {err}"
            );
        }
    }

    #[test]
    fn heardright_eval_and_every_generic_read_is_refused() {
        let (_dir, suite) = suite();
        // The built-in profile.
        let tb = control_toolbox(&suite, &["heardright"]).unwrap();
        assert_no_generic_reads(&tb);
        assert_commands_are_listed_only(&tb);
        // A sensitive profile that asks for the generic reads by name still gets none of them.
        let mut tb = Toolbox::new();
        let asks_for_reads = AppProfile::sensitive("heardright", &["health"])
            .with_dictation_rules()
            .with_methods(&[
                "health",
                "command",
                "eval",
                "dom",
                "ax",
                "screenshot",
                "wait",
                "batch",
            ]);
        add_app(&mut tb, &suite, asks_for_reads).unwrap();
        assert_no_generic_reads(&tb);
        assert_commands_are_listed_only(&tb);
    }

    #[test]
    fn a_standard_profile_registered_as_heardright_is_as_closed_as_the_built_in_one() {
        let (_dir, suite) = suite();
        let mut tb = Toolbox::new();
        add_app(&mut tb, &suite, AppProfile::standard("heardright")).unwrap();
        assert_no_generic_reads(&tb);
        // The dictation layer applies although the profile did not ask for it.
        for command in ["start_dictation", "chatHistory", "delivery_status"] {
            let err = tb
                .call(
                    &Caller::new(CTL_CALLER),
                    "heardright.command",
                    json!({"name": command}),
                )
                .unwrap_err();
            assert_eq!(err.code, ERR_NOT_EXPOSED, "{command}");
        }
        // Another app keeps the standard profile's methods and its own history command.
        let mut tb = Toolbox::new();
        add_app(&mut tb, &suite, AppProfile::standard("genright")).unwrap();
        let names: Vec<String> = tb.list_all().into_iter().map(|s| s.name).collect();
        for m in GENERIC_READS {
            assert!(names.contains(&format!("genright.{m}")), "{m}");
        }
    }

    // M22 conformance through the gate: explicit `additionalProperties: false` rejection
    // (exposure, allowlist, schema, admission; invalid input never executes), and the control
    // method list against the QA crate's dispatch table so the seven newer methods cannot drift.

    struct Echo {
        spec: ToolSpec,
        calls: Arc<AtomicUsize>,
    }

    impl Tool for Echo {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        fn call(&self, _ctx: &CallCtx, args: Value) -> Result<Value, ToolError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(args)
        }
    }

    struct DenyAll(Arc<AtomicUsize>);

    impl ToolAdmission for DenyAll {
        fn approve(&self, _req: &ToolRequest) -> Verdict {
            self.0.fetch_add(1, Ordering::SeqCst);
            Verdict::Deny("no".into())
        }
    }

    fn schema_toolbox(schema: Value) -> (Toolbox, Arc<AtomicUsize>, Arc<MemoryJournal>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let journal = MemoryJournal::new();
        let mut tb = Toolbox::new();
        tb.register(Arc::new(Echo {
            spec: ToolSpec::new("echo.run", "echo", Effect::Observe, schema),
            calls: calls.clone(),
        }))
        .unwrap();
        tb.allow("tester", ["echo.run"]);
        tb.add_journal(journal.clone());
        (tb, calls, journal)
    }

    fn closed_schema() -> Value {
        json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "string"}}, "additionalProperties": false})
    }

    #[test]
    fn explicit_false_extra_is_denied_by_arguments_and_never_executes() {
        let (tb, calls, journal) = schema_toolbox(closed_schema());
        let err = tb
            .call(
                &Caller::new("tester"),
                "echo.run",
                json!({"a": "x", "b": 1}),
            )
            .unwrap_err();
        assert_eq!(err.code, ERR_INVALID_ARGS);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(journal.events().iter().any(|e| matches!(
            e,
            ToolEvent::Denied {
                by: DeniedBy::Arguments,
                ..
            }
        )));
        assert_eq!(tb.metrics().denied, 1);
        // Declared arguments still run.
        assert!(tb
            .call(&Caller::new("tester"), "echo.run", json!({"a": "x"}))
            .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn open_schemas_keep_current_acceptance() {
        for schema in [
            json!({"type": "object", "properties": {"a": {"type": "string"}}}),
            json!({"type": "object", "properties": {"a": {"type": "string"}}, "additionalProperties": true}),
            // Schema-object extras are accepted and their values stay unvalidated.
            json!({"type": "object", "properties": {"a": {"type": "string"}}, "additionalProperties": {"type": "string"}}),
        ] {
            let (tb, calls, _) = schema_toolbox(schema);
            assert!(tb
                .call(
                    &Caller::new("tester"),
                    "echo.run",
                    json!({"a": "x", "b": 1})
                )
                .is_ok());
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        // Null arguments read as {}.
        let (tb, calls, _) =
            schema_toolbox(json!({"type": "object", "additionalProperties": false}));
        assert!(tb
            .call(&Caller::new("tester"), "echo.run", Value::Null)
            .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn gate_order_allowlist_then_schema_then_admission() {
        // Allowlist beats schema: an unlisted caller is refused before arguments are read.
        let (tb, calls, _) = schema_toolbox(closed_schema());
        let err = tb
            .call(&Caller::new("stranger"), "echo.run", json!({"b": 1}))
            .unwrap_err();
        assert_eq!(err.code, ERR_NOT_ALLOWED);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // Schema beats admission: invalid arguments never reach the admission hook.
        let (mut tb, calls, _) = schema_toolbox(closed_schema());
        let approvals = Arc::new(AtomicUsize::new(0));
        tb.set_admission(Arc::new(DenyAll(approvals.clone())));
        let err = tb
            .call(
                &Caller::new("tester"),
                "echo.run",
                json!({"a": "x", "b": 1}),
            )
            .unwrap_err();
        assert_eq!(err.code, ERR_INVALID_ARGS);
        assert_eq!(approvals.load(Ordering::SeqCst), 0);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // Valid arguments reach admission, whose denial still executes nothing.
        let err = tb
            .call(&Caller::new("tester"), "echo.run", json!({"a": "x"}))
            .unwrap_err();
        assert_eq!(err.code, ERR_DENIED);
        assert_eq!(approvals.load(Ordering::SeqCst), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    const SEVEN: [&str; 7] = [
        "pointer",
        "set_viewport",
        "focus",
        "lease_acquire",
        "lease_release",
        "lease_reconcile",
        "lease_status",
    ];

    /// `"name",` rows of the QA server's `METHODS` array, in order.
    fn qa_methods(source: &str) -> Vec<String> {
        let start = source
            .find("pub const METHODS")
            .expect("QA METHODS table not found");
        let rest = &source[start..];
        let open = rest.find('[').unwrap();
        let close = rest.find("];").unwrap();
        rest[open..close]
            .lines()
            .filter_map(|line| {
                let t = line.trim().strip_prefix('"')?;
                t.strip_suffix("\",").map(str::to_string)
            })
            .collect()
    }

    #[test]
    fn control_methods_match_the_qa_dispatch_table() {
        for m in SEVEN {
            assert!(CONTROL_METHODS.contains(&m), "{m}");
        }
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rightkit-qa/src/embedded/mod.rs");
        let Ok(source) = std::fs::read_to_string(&path) else {
            eprintln!("rightkit-qa source not found at {path:?}; skipping the drift check");
            return;
        };
        let qa = qa_methods(&source);
        assert!(qa.len() >= 21, "parsed only {} QA methods", qa.len());
        assert_eq!(
            qa.iter().map(String::as_str).collect::<Vec<_>>(),
            CONTROL_METHODS.to_vec(),
            "control methods drifted from QA METHODS"
        );
    }

    #[test]
    fn the_seven_methods_register_as_tools_with_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let suite = Suite::at(dir.path().join("suite")).unwrap();
        let profile = AppProfile::standard("demo");
        let tools = control_tools(&suite, &profile);
        let spec = |name: &str| {
            tools
                .iter()
                .map(|t| t.spec())
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("no tool {name}"))
        };
        for m in SEVEN {
            let s = spec(&format!("demo.{m}"));
            assert!(!s.description.is_empty(), "{m}");
            assert_eq!(s.input_schema["type"], "object", "{m}");
        }
        let required = |name: &str| -> Vec<String> {
            spec(name).input_schema["required"]
                .as_array()
                .map(|r| {
                    r.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        assert_eq!(required("demo.pointer"), ["phase", "x", "y"]);
        assert_eq!(required("demo.set_viewport"), ["width", "height"]);
        assert_eq!(required("demo.lease_release"), ["leaseEpoch"]);
        assert_eq!(required("demo.lease_reconcile"), ["leaseEpoch", "decision"]);
        assert_eq!(spec("demo.lease_status").effect, Effect::Observe);
        // The standard profile's allowlist grants exactly the registered tools.
        let mut tb = Toolbox::new();
        tb.register_all(tools).unwrap();
        tb.allow("tester", profile.allow_patterns());
        let listed: Vec<String> = tb.list_for("tester").into_iter().map(|s| s.name).collect();
        for m in SEVEN {
            assert!(listed.contains(&format!("demo.{m}")), "{m}");
        }
    }
}
