//! The typed tool contract: a [`ToolSpec`] (name, description, JSON schema,
//! effect class) and a [`Tool`] that runs it.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What a tool does to the world, for admission and journaling. Content-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Reads state; no side effect on the target.
    Observe,
    /// Input or a command that changes a target app.
    Act,
    /// Starts or stops a process / session.
    Launch,
    /// Captures pixels (screenshot).
    Capture,
    /// Reaches the network (browser navigation).
    Network,
}

impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Effect::Observe => "observe",
            Effect::Act => "act",
            Effect::Launch => "launch",
            Effect::Capture => "capture",
            Effect::Network => "network",
        }
    }
}

/// What a call can cost the person, apart from how it acts on the target ([`Effect`]).
///
/// The four classes and their kebab-case wire names are `rightkit-agent-task-contract`'s
/// `EffectClass`; [`Consequence::wire`] returns that name so a task record and a tool row agree.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Consequence {
    /// Undoable by a later action (a scan, a reading, a move to the Trash).
    #[default]
    Reversible,
    /// Deletion that cannot be restored. The exposure table never offers it.
    IrreversibleDestruction,
    /// Moves money or a financial asset.
    Spend,
    /// Makes private material public or sends it outside the owner's own accounts.
    Publication,
}

impl Consequence {
    /// The kebab-case name `rightkit-agent-task-contract` uses for this class.
    pub const fn wire(self) -> &'static str {
        match self {
            Consequence::Reversible => "reversible",
            Consequence::IrreversibleDestruction => "irreversible-destruction",
            Consequence::Spend => "spend",
            Consequence::Publication => "publication",
        }
    }

    /// True for every class but [`Consequence::Reversible`].
    pub const fn is_irreversible(self) -> bool {
        !matches!(self, Consequence::Reversible)
    }
}

/// Whether the person is asked before the tool acts.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    /// Acts alone (scans and readings).
    #[default]
    Never,
    /// Asks once, then acts (Trash, uninstall, startup changes).
    Once,
}

/// The door a call comes in by. One exposure table feeds all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Surface {
    /// The engine's child run (an in-app agent).
    EngineRun,
    /// The `pulse` command line, under the caller's own identity.
    Cli,
    /// `pulse-gateway` and the paired outside agents behind it.
    Gateway,
}

impl Surface {
    pub const ALL: [Surface; 3] = [Surface::EngineRun, Surface::Cli, Surface::Gateway];

    pub const fn label(self) -> &'static str {
        match self {
            Surface::EngineRun => "engine-run",
            Surface::Cli => "cli",
            Surface::Gateway => "gateway",
        }
    }
}

fn all_surfaces() -> BTreeSet<Surface> {
    Surface::ALL.into_iter().collect()
}

fn is_all_surfaces(s: &BTreeSet<Surface>) -> bool {
    s.len() == Surface::ALL.len()
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// True for an id of 1 to 128 ASCII letters, digits, `.`, `_`, `-` or `:`.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
}

/// The computer a tool call runs on. Every call has one; the default is this computer.
///
/// The id is the paired device's stable id (`rightkit-agent-task-contract`'s
/// `DeviceRef.device_id`), never a path or a display name. A remote target is hands only: it
/// never starts a model run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TargetDevice {
    #[default]
    Local,
    Device {
        device_id: String,
    },
}

impl TargetDevice {
    /// A named paired computer.
    pub fn device(device_id: impl Into<String>) -> Result<Self, String> {
        let device_id = device_id.into();
        if !valid_id(&device_id) {
            return Err("device id must be 1 to 128 characters of letters, digits, . _ - :".into());
        }
        Ok(TargetDevice::Device { device_id })
    }

    pub fn is_local(&self) -> bool {
        matches!(self, TargetDevice::Local)
    }
}

/// An agent's or a specialist's run profile: its own tool list and private namespaces, under the
/// same hard rules. Not a process and not a separate agent in the circle.
///
/// The namespaces are relative names the host resolves under its own data root, so a profile
/// carries no machine path. They derive from the profile name, so two profiles never share one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunProfile {
    pub name: String,
    /// Exact tool names this profile may use; an empty list allows none.
    pub tools: BTreeSet<String>,
    /// Relative name of this profile's files.
    pub files: String,
    /// Relative name of this profile's processes (the group a spawned child belongs to).
    pub processes: String,
    /// Relative name of this profile's private memory.
    pub memory: String,
}

impl RunProfile {
    pub fn new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        if !valid_id(&name) {
            return Err(
                "profile name must be 1 to 128 characters of letters, digits, . _ - :".into(),
            );
        }
        Ok(Self {
            files: format!("profiles/{name}/files"),
            processes: format!("profiles/{name}/processes"),
            memory: format!("profiles/{name}/memory"),
            tools: BTreeSet::new(),
            name,
        })
    }

    /// Set the tool list.
    pub fn with_tools<I: IntoIterator<Item = S>, S: Into<String>>(mut self, tools: I) -> Self {
        self.tools = tools.into_iter().map(Into::into).collect();
        self
    }

    pub fn allows(&self, tool: &str) -> bool {
        self.tools.contains(tool)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    /// `<family>.<verb>`, e.g. `genright.click`, `desktop.snapshot`, `browser.open`.
    pub name: String,
    /// Untrusted text. It is shown to a model and a person and grants nothing: no policy field
    /// below and no exposure decision is read from it. Show [`ToolSpec::sanitized_description`].
    pub description: String,
    /// JSON Schema (subset: object, properties, required, type, enum).
    pub input_schema: Value,
    pub effect: Effect,
    /// What the call can cost the person. Default: reversible.
    #[serde(skip_serializing_if = "is_default")]
    pub consequence: Consequence,
    /// Whether the person is asked once before it acts. Default: never.
    #[serde(skip_serializing_if = "is_default")]
    pub ask: Ask,
    /// Where it runs. Default: this computer.
    #[serde(skip_serializing_if = "TargetDevice::is_local")]
    pub target: TargetDevice,
    /// The doors it is offered on. Default: all three.
    #[serde(skip_serializing_if = "is_all_surfaces")]
    pub callers: BTreeSet<Surface>,
    /// The run profiles it is offered to; empty means every profile.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub profiles: BTreeSet<String>,
}

impl ToolSpec {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        effect: Effect,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
            effect,
            consequence: Consequence::default(),
            ask: Ask::default(),
            target: TargetDevice::default(),
            callers: all_surfaces(),
            profiles: BTreeSet::new(),
        }
    }

    /// A tool that takes a JSON object with exactly these `properties`, of which `required` must
    /// be given. What it does is [`Consequence::Reversible`].
    pub fn object(
        name: impl Into<String>,
        description: impl Into<String>,
        effect: Effect,
        ask: Ask,
        properties: Value,
        required: &[&str],
    ) -> Self {
        let input_schema = serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        });
        Self::new(name, description, effect, input_schema)
            .with_consequence(Consequence::Reversible, ask)
    }

    /// Set the consequence class and whether the person is asked.
    pub fn with_consequence(mut self, consequence: Consequence, ask: Ask) -> Self {
        self.consequence = consequence;
        self.ask = ask;
        self
    }

    /// Run it on a named computer instead of this one.
    pub fn with_target(mut self, target: TargetDevice) -> Self {
        self.target = target;
        self
    }

    /// Offer it on these doors only.
    pub fn for_callers<I: IntoIterator<Item = Surface>>(mut self, callers: I) -> Self {
        self.callers = callers.into_iter().collect();
        self
    }

    /// Offer it to these run profiles only.
    pub fn for_profiles<I: IntoIterator<Item = S>, S: Into<String>>(mut self, profiles: I) -> Self {
        self.profiles = profiles.into_iter().map(Into::into).collect();
        self
    }

    /// The description with control and invisible characters removed and its length capped, for
    /// showing to a model or a person. Still untrusted.
    pub fn sanitized_description(&self) -> String {
        self.description
            .chars()
            .filter(|c| !c.is_control() && !is_invisible(*c))
            .take(MAX_DESCRIPTION_CHARS)
            .collect()
    }
}

/// Longest description [`ToolSpec::sanitized_description`] returns.
pub const MAX_DESCRIPTION_CHARS: usize = 1024;

/// Zero-width, bidi-override, soft-hyphen and line or paragraph separator characters.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{00AD}'
            | '\u{061C}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Stable machine-readable failure.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl ToolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }
    pub fn retryable(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: true,
        }
    }
    pub fn to_value(&self) -> Value {
        json!({"code": self.code, "message": self.message, "retryable": self.retryable})
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ToolError {}

pub const ERR_UNKNOWN_TOOL: &str = "unknown_tool";
pub const ERR_NOT_EXPOSED: &str = "not_exposed";
pub const ERR_NOT_ALLOWED: &str = "tool_not_allowed";
pub const ERR_DENIED: &str = "denied_by_admission";
pub const ERR_INVALID_ARGS: &str = "invalid_arguments";
pub const ERR_CANCELLED: &str = "cancelled";

/// Who is calling (the allowlist key), and under which identity.
#[derive(Debug, Clone)]
pub struct Caller {
    pub app: String,
    /// The agent's id when the call is made for a named agent (a paired outside agent, a
    /// specialist). Its files, processes and tools are that agent's own.
    pub agent: Option<String>,
    /// The door the call came in by, set by the process that received it, never by the request.
    pub surface: Option<Surface>,
    /// The run profile the call runs under.
    pub profile: Option<RunProfile>,
}

impl Caller {
    pub fn new(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            agent: None,
            surface: None,
            profile: None,
        }
    }

    pub fn with_agent(mut self, agent: impl Into<String>) -> Self {
        self.agent = Some(agent.into());
        self
    }

    pub fn with_surface(mut self, surface: Surface) -> Self {
        self.surface = Some(surface);
        self
    }

    pub fn with_profile(mut self, profile: RunProfile) -> Self {
        self.profile = Some(profile);
        self
    }
}

/// Cooperative cancellation a tool may poll.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);
impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

pub struct CallCtx<'a> {
    pub caller: &'a Caller,
    pub cancel: &'a CancelToken,
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    /// The inner verb for tools that carry one (e.g. the app command name of
    /// `<app>.command`). The exposure rules and allowlist see it as
    /// `<tool>:<subject>`.
    fn subject(&self, _args: &Value) -> Option<String> {
        None
    }
    fn call(&self, ctx: &CallCtx, args: Value) -> Result<Value, ToolError>;
}

/// Strict schema check: everything [`validate_args`] checks, plus unknown-field rejection.
///
/// An argument is unknown when the schema does not list it under `properties`. The check is
/// skipped only when the schema explicitly sets `additionalProperties` to `true` or to a schema
/// object. A missing `additionalProperties` is treated as `false` (strict), so a typo such as
/// `{"nmae": ..}` fails closed instead of being silently ignored.
pub fn validate_args_strict(schema: &Value, args: &Value) -> Result<(), String> {
    validate_args(schema, args)?;
    let open = match &schema["additionalProperties"] {
        Value::Bool(b) => *b,
        Value::Object(_) => true,
        _ => false,
    };
    if open {
        return Ok(());
    }
    if let Value::Object(obj) = args {
        let props = schema["properties"].as_object();
        let mut unknown: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|k| !props.is_some_and(|p| p.contains_key(*k)))
            .collect();
        unknown.sort_unstable();
        if let Some(first) = unknown.first() {
            return Err(format!("unknown argument `{first}`"));
        }
    }
    Ok(())
}

/// Minimal schema check: `required` present, declared primitive types and enums match.
///
/// Undeclared arguments are accepted, except when the schema explicitly sets
/// `additionalProperties: false`: then an argument the schema does not list under
/// `properties` is rejected. An omitted, `true` or schema-object
/// `additionalProperties` keeps the open acceptance, and the values of extras allowed
/// by a schema object are not themselves validated (full recursive validation is a
/// separate extension). `Null` arguments read as `{}`.
pub fn validate_args(schema: &Value, args: &Value) -> Result<(), String> {
    let obj = match args {
        Value::Object(o) => o,
        Value::Null => return validate_args(schema, &json!({})),
        _ => return Err("arguments must be a JSON object".into()),
    };
    if let Some(req) = schema["required"].as_array() {
        for r in req.iter().filter_map(Value::as_str) {
            if !obj.contains_key(r) {
                return Err(format!("missing required argument `{r}`"));
            }
        }
    }
    if let Some(props) = schema["properties"].as_object() {
        for (k, v) in obj {
            let Some(p) = props.get(k) else { continue };
            if let Some(t) = p["type"].as_str() {
                let ok = match t {
                    "string" => v.is_string(),
                    "number" => v.is_number(),
                    "integer" => v.is_i64() || v.is_u64(),
                    "boolean" => v.is_boolean(),
                    "object" => v.is_object(),
                    "array" => v.is_array(),
                    _ => true,
                };
                if !ok {
                    return Err(format!("argument `{k}` must be {t}"));
                }
            }
            if let Some(e) = p["enum"].as_array() {
                if !e.contains(v) {
                    return Err(format!("argument `{k}` is not one of the allowed values"));
                }
            }
        }
    }
    if let Value::Bool(false) = &schema["additionalProperties"] {
        let props = schema["properties"].as_object();
        let mut unknown: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|k| !props.is_some_and(|p| p.contains_key(*k)))
            .collect();
        unknown.sort_unstable();
        if let Some(first) = unknown.first() {
            return Err(format!("unknown argument `{first}`"));
        }
    }
    Ok(())
}

/// What happened to a call's effect, as far as the tool boundary knows (R11 A24). An outcome is
/// never inferred: a call that failed after it started on a tool that changes something is
/// `Uncertain` until a reconciler checks the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectStatus {
    /// Asked for and not carried out: refused, unknown, or cancelled before it started.
    Intended,
    /// The tool returned success.
    Done,
    /// The tool started and did not return success; whether the target changed is not known.
    Uncertain,
    /// A later check settled an uncertain call. Only a reconciler sets this.
    Reconciled,
}

/// How a call failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "class", rename_all = "snake_case")]
pub enum FailureClass {
    UnknownTool,
    /// Refused before any effect, by the named layer (exposure, allowlist, arguments, admission).
    Denied {
        by: String,
        code: String,
    },
    Cancelled,
    /// The tool returned this error code.
    Failed {
        code: String,
    },
}

/// An input the step read, by reference and revision; never its content.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputRef {
    pub reference: String,
    #[serde(default)]
    pub revision: Option<String>,
}

/// The versions in force for the call.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeVersions {
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub model_route: Option<String>,
    #[serde(default)]
    pub policy: Option<String>,
}

/// What the caller knows about a step before it calls the tool. Everything is optional; an empty
/// context still yields an episode.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeContext {
    /// Set by the caller to tie the episode to its own record; otherwise the toolbox numbers it.
    #[serde(default)]
    pub episode_id: Option<String>,
    /// The task or assignment, by reference; never the task list.
    #[serde(default)]
    pub task_ref: Option<String>,
    #[serde(default)]
    pub objective: Option<String>,
    #[serde(default)]
    pub expected_state: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputRef>,
    #[serde(default)]
    pub versions: EpisodeVersions,
    /// Episodes this step depended on. A link the caller has not verified is labelled a guess.
    #[serde(default)]
    pub predecessors: Vec<String>,
    #[serde(default)]
    pub predecessors_verified: bool,
}

/// One tool call kept as a typed record for Ledger (R11 A24; Membrane memory/03 section 4).
/// Content-free: argument and output key names and sizes, never values. No reasoning trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolEpisode {
    pub episode_id: String,
    #[serde(default)]
    pub task_ref: Option<String>,
    #[serde(default)]
    pub objective: Option<String>,
    #[serde(default)]
    pub expected_state: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputRef>,
    pub caller: String,
    #[serde(default)]
    pub agent: Option<String>,
    pub tool: String,
    #[serde(default)]
    pub subject: Option<String>,
    /// `None` when the tool was unknown.
    #[serde(default)]
    pub effect: Option<String>,
    pub status: EffectStatus,
    #[serde(default)]
    pub arg_keys: Vec<String>,
    #[serde(default)]
    pub output_keys: Vec<String>,
    #[serde(default)]
    pub output_bytes: usize,
    #[serde(default)]
    pub versions: EpisodeVersions,
    /// The check that passed, on which target. The tool boundary verifies nothing, so it leaves
    /// this empty; a verifier fills it.
    #[serde(default)]
    pub verified_postcondition: Option<String>,
    #[serde(default)]
    pub failure: Option<FailureClass>,
    #[serde(default)]
    pub predecessors: Vec<String>,
    #[serde(default)]
    pub predecessors_verified: bool,
    #[serde(default)]
    pub millis: u64,
}

/// Where the toolbox sends each episode. Added with `Toolbox::add_episode_sink`.
pub trait EpisodeSink: Send + Sync {
    fn record(&self, episode: &ToolEpisode);
}

#[cfg(test)]
mod strict_tests {
    use super::*;

    fn schema() -> Value {
        json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "string"}}})
    }

    #[test]
    fn strict_rejects_unknown_field() {
        assert!(validate_args_strict(&schema(), &json!({"a": "x"})).is_ok());
        let err = validate_args_strict(&schema(), &json!({"a": "x", "b": 1})).unwrap_err();
        assert!(err.contains("`b`"));
        // The lenient check still accepts it.
        assert!(validate_args(&schema(), &json!({"a": "x", "b": 1})).is_ok());
    }

    #[test]
    fn strict_still_enforces_base_rules() {
        assert!(validate_args_strict(&schema(), &json!({})).is_err());
        assert!(validate_args_strict(&schema(), &json!({"a": 1})).is_err());
        assert!(validate_args_strict(&schema(), &json!("x")).is_err());
    }

    #[test]
    fn strict_honors_explicit_additional_properties() {
        let mut open = schema();
        open["additionalProperties"] = json!(true);
        assert!(validate_args_strict(&open, &json!({"a": "x", "b": 1})).is_ok());
        let mut closed = schema();
        closed["additionalProperties"] = json!(false);
        assert!(validate_args_strict(&closed, &json!({"a": "x", "b": 1})).is_err());
    }

    #[test]
    fn lenient_rejects_extras_only_on_explicit_false() {
        let args = json!({"a": "x", "b": 1});
        // Omitted, true and schema-object keep the open acceptance; the schema
        // object's own rules are not applied to the extra's value (`b` is not a string).
        assert!(validate_args(&schema(), &args).is_ok());
        let mut open = schema();
        open["additionalProperties"] = json!(true);
        assert!(validate_args(&open, &args).is_ok());
        let mut typed = schema();
        typed["additionalProperties"] = json!({"type": "string"});
        assert!(validate_args(&typed, &args).is_ok());
        // Explicit false closes the object, in the lenient check too.
        let mut closed = schema();
        closed["additionalProperties"] = json!(false);
        let err = validate_args(&closed, &args).unwrap_err();
        assert!(err.contains("`b`"), "{err}");
        assert!(validate_args(&closed, &json!({"a": "x"})).is_ok());
        // Null still reads as `{}` (and so has no extras to reject).
        assert!(validate_args(
            &json!({"type": "object", "additionalProperties": false}),
            &Value::Null
        )
        .is_ok());
    }

    #[test]
    fn strict_with_no_properties_rejects_any_field() {
        assert!(validate_args_strict(&json!({"type": "object"}), &json!({"z": 1})).is_err());
        assert!(validate_args_strict(&json!({"type": "object"}), &Value::Null).is_ok());
    }
}

#[cfg(test)]
mod object_tests {
    use super::*;

    #[test]
    fn an_object_tool_refuses_extra_properties_and_names_the_required_ones() {
        let tool = ToolSpec::object(
            "apps_detail",
            "One app.",
            Effect::Observe,
            Ask::Never,
            serde_json::json!({"app": {"type": "string"}}),
            &["app"],
        );
        assert_eq!(tool.input_schema["additionalProperties"], false);
        assert_eq!(tool.input_schema["required"], serde_json::json!(["app"]));
        assert_eq!(tool.consequence, Consequence::Reversible);
    }
}
