use crate::control::token;
use crate::process::is_alive;
use crate::util::{base64_decode, err, Error, Result};
use rightkit_daemon::{Client, ServiceError};
use rightkit_roots::Suite;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CLIENT_APP: &str = "right-qa";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_WAIT_MS: u64 = 600_000;

pub fn owner_service(app: &str) -> String {
    format!("control-{app}-owner")
}

pub fn app_name_ok(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 48
        && app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Locator {
    Css(String),
    Role { role: String, name: Option<String> },
    Text(String),
}

impl Locator {
    pub fn css(selector: impl Into<String>) -> Self {
        Locator::Css(selector.into())
    }

    pub fn role(role: impl Into<String>, name: Option<&str>) -> Self {
        Locator::Role {
            role: role.into(),
            name: name.map(str::to_string),
        }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Locator::Text(text.into())
    }

    pub fn to_json(&self) -> Value {
        match self {
            Locator::Css(selector) => json!({ "selector": selector }),
            Locator::Role { role, name: None } => json!({ "role": { "role": role } }),
            Locator::Role {
                role,
                name: Some(name),
            } => json!({ "role": { "role": role, "name": name } }),
            Locator::Text(text) => json!({ "text": text }),
        }
    }

    fn merge_into(&self, params: &mut Value) {
        if let (Value::Object(target), Value::Object(own)) = (params, self.to_json()) {
            target.extend(own);
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Locator::Css(s) => format!("css `{s}`"),
            Locator::Role {
                role,
                name: Some(n),
            } => format!("role {role} named `{n}`"),
            Locator::Role { role, name: None } => format!("role {role}"),
            Locator::Text(t) => format!("text `{t}`"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Button {
    #[default]
    Left,
    Right,
}

impl Button {
    fn as_str(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Shift,
    Cmd,
    Alt,
    Ctrl,
}

impl Modifier {
    fn as_str(self) -> &'static str {
        match self {
            Modifier::Shift => "shift",
            Modifier::Cmd => "cmd",
            Modifier::Alt => "alt",
            Modifier::Ctrl => "ctrl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    Down,
    Drag,
    Up,
    Move,
}

impl PointerPhase {
    fn as_str(self) -> &'static str {
        match self {
            PointerPhase::Down => "down",
            PointerPhase::Drag => "drag",
            PointerPhase::Up => "up",
            PointerPhase::Move => "move",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClickOpts {
    pub button: Button,
    pub count: u32,
    pub modifiers: Vec<Modifier>,
}

impl Default for ClickOpts {
    fn default() -> Self {
        ClickOpts {
            button: Button::Left,
            count: 1,
            modifiers: Vec::new(),
        }
    }
}

impl ClickOpts {
    pub fn double() -> Self {
        ClickOpts {
            count: 2,
            ..ClickOpts::default()
        }
    }

    pub fn right() -> Self {
        ClickOpts {
            button: Button::Right,
            ..ClickOpts::default()
        }
    }

    fn apply(&self, params: &mut Value) {
        params["button"] = json!(self.button.as_str());
        params["count"] = json!(self.count);
        if !self.modifiers.is_empty() {
            params["modifiers"] = json!(self
                .modifiers
                .iter()
                .map(|m| m.as_str())
                .collect::<Vec<_>>());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitState {
    Present,
    Absent,
    Visible,
    Hidden,
    Checked,
    Enabled,
    Open,
    Value,
    Text,
    Attribute,
}

impl WaitState {
    fn as_str(self) -> &'static str {
        match self {
            WaitState::Present => "present",
            WaitState::Absent => "absent",
            WaitState::Visible => "visible",
            WaitState::Hidden => "hidden",
            WaitState::Checked => "checked",
            WaitState::Enabled => "enabled",
            WaitState::Open => "open",
            WaitState::Value => "value",
            WaitState::Text => "text",
            WaitState::Attribute => "attribute",
        }
    }
}

#[derive(Debug, Clone)]
pub enum WaitTarget {
    One(Locator),
    AnyOf(Vec<Locator>),
}

#[derive(Debug, Clone)]
pub struct WaitSpec {
    pub target: WaitTarget,
    pub state: WaitState,
    pub equals: Option<Value>,
    pub name: Option<String>,
    pub non_empty: bool,
    pub timeout: Duration,
    pub interval: Option<Duration>,
    pub finish_hidden_animations: bool,
}

impl WaitSpec {
    pub fn new(target: WaitTarget, state: WaitState) -> Self {
        WaitSpec {
            target,
            state,
            equals: None,
            name: None,
            non_empty: false,
            timeout: Duration::from_secs(10),
            interval: None,
            finish_hidden_animations: false,
        }
    }

    pub fn present(locator: Locator) -> Self {
        Self::new(WaitTarget::One(locator), WaitState::Present)
    }

    pub fn absent(locator: Locator) -> Self {
        Self::new(WaitTarget::One(locator), WaitState::Absent)
    }

    pub fn visible(locator: Locator) -> Self {
        Self::new(WaitTarget::One(locator), WaitState::Visible)
    }

    pub fn hidden(locator: Locator) -> Self {
        Self::new(WaitTarget::One(locator), WaitState::Hidden)
    }

    pub fn any_of(locators: Vec<Locator>, state: WaitState) -> Self {
        Self::new(WaitTarget::AnyOf(locators), state)
    }

    pub fn attribute(locator: Locator, name: &str, equals: &str) -> Self {
        let mut spec = Self::new(WaitTarget::One(locator), WaitState::Attribute);
        spec.name = Some(name.to_string());
        spec.equals = Some(json!(equals));
        spec
    }

    pub fn text_equals(locator: Locator, equals: &str) -> Self {
        let mut spec = Self::new(WaitTarget::One(locator), WaitState::Text);
        spec.equals = Some(json!(equals));
        spec
    }

    pub fn text_non_empty(locator: Locator) -> Self {
        let mut spec = Self::new(WaitTarget::One(locator), WaitState::Text);
        spec.non_empty = true;
        spec
    }

    pub fn equals(mut self, value: Value) -> Self {
        self.equals = Some(value);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn interval(mut self, interval: Duration) -> Self {
        self.interval = Some(interval);
        self
    }

    pub fn finishing_hidden_animations(mut self) -> Self {
        self.finish_hidden_animations = true;
        self
    }

    pub fn describe(&self) -> String {
        let what = match &self.target {
            WaitTarget::One(l) => l.describe(),
            WaitTarget::AnyOf(list) => list
                .iter()
                .map(Locator::describe)
                .collect::<Vec<_>>()
                .join(" or "),
        };
        format!("{what} to be {}", self.state.as_str())
    }

    fn timeout_ms(&self) -> u64 {
        (self.timeout.as_millis() as u64).clamp(1, MAX_WAIT_MS)
    }

    fn to_params(&self, window: Option<&str>) -> Value {
        let mut p = base(window);
        p["state"] = json!(self.state.as_str());
        p["timeoutMs"] = json!(self.timeout_ms());
        if let Some(i) = self.interval {
            p["intervalMs"] = json!((i.as_millis() as u64).clamp(1, 5_000));
        }
        if self.finish_hidden_animations {
            p["finishHiddenAnimations"] = json!(true);
        }
        if let Some(v) = &self.equals {
            p["equals"] = v.clone();
        }
        if let Some(n) = &self.name {
            p["name"] = json!(n);
        }
        if self.non_empty {
            p["nonEmpty"] = json!(true);
        }
        match &self.target {
            WaitTarget::One(locator) => locator.merge_into(&mut p),
            WaitTarget::AnyOf(list) => {
                p["anyOf"] = Value::Array(list.iter().map(Locator::to_json).collect());
            }
        }
        p
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WaitReply {
    #[serde(default)]
    pub matched: bool,
    #[serde(default)]
    pub which: i64,
    #[serde(default, rename = "elapsedMs")]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub error: Value,
}

impl WaitReply {
    pub fn require(self, what: &str) -> Result<WaitReply> {
        if self.matched {
            Ok(self)
        } else {
            err(format!(
                "timeout after {}ms waiting for {what} (last: {})",
                self.elapsed_ms, self.error
            ))
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ElementState {
    pub checked: Option<bool>,
    pub disabled: Option<bool>,
    pub value: Option<Value>,
    pub open: Option<bool>,
    pub focused: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DomMatch {
    pub text: String,
    pub attrs: Value,
    pub visible: bool,
    #[serde(rename = "box")]
    pub bounds: Value,
    pub state: ElementState,
    pub truncated: bool,
    pub style: Value,
}

impl DomMatch {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).and_then(Value::as_str)
    }

    pub fn center(&self) -> Option<(f64, f64)> {
        let (x, y, w, h) = self.rect()?;
        (w > 0.0 && h > 0.0).then_some((x + w / 2.0, y + h / 2.0))
    }

    /// The box as `(x, y, width, height)` in the page's CSS pixels.
    pub fn rect(&self) -> Option<(f64, f64, f64, f64)> {
        let b = &self.bounds;
        let (x, y, w, h) = if let Some(a) = b.as_array() {
            let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            if n.len() < 4 {
                return None;
            }
            (n[0], n[1], n[2], n[3])
        } else {
            let f = |keys: &[&str]| keys.iter().find_map(|k| b.get(*k).and_then(Value::as_f64));
            (
                f(&["x", "left"])?,
                f(&["y", "top"])?,
                f(&["width", "w"])?,
                f(&["height", "h"])?,
            )
        };
        Some((x, y, w, h))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DomReply {
    pub count: u64,
    pub matches: Vec<DomMatch>,
}

/// The reply of `ax`. A webview answers with `nodes` (role, name, `rect`, `disabled`, `checked`);
/// a native window (`target` a `native_window` label) answers with `tree`, the UI Automation
/// tree: `id`, `role`, `name`, `description` (the HelpText), `identifier` (the AutomationId),
/// `enabled`, `value`, `frame` and `children`. [`crate::owner_steps`] turns both into one list of
/// elements.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AxReply {
    pub target: Option<String>,
    pub nodes: Vec<Value>,
    pub tree: Value,
    pub truncated: bool,
    pub visible: Option<bool>,
    pub frame: Value,
}

/// What a `native_input` order points at: the AutomationId of an element of the native window,
/// or a point.
#[derive(Debug, Clone, PartialEq)]
pub enum NativePoint {
    Id(String),
    At(f64, f64),
}

impl NativePoint {
    fn to_json(&self) -> Value {
        match self {
            NativePoint::Id(id) => json!(id),
            NativePoint::At(x, y) => json!({"x": x, "y": y}),
        }
    }
}

/// The button of a click on a native window. The webview takes [`Button`], which has no middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeButton {
    Left,
    Middle,
    Right,
}

impl NativeButton {
    pub fn as_str(self) -> &'static str {
        match self {
            NativeButton::Left => "left",
            NativeButton::Middle => "middle",
            NativeButton::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAction {
    Click,
    Move,
    Key,
    Type,
    Chord,
}

/// The reply to a native chord or a system-input click: it was sent, or the control refused it
/// because the user is at the machine. A refusal is not a pass and not an error: nothing was sent.
#[derive(Debug, Clone, PartialEq)]
pub enum ChordReply {
    Sent(Value),
    UserActive { idle_ms: u64, reason: String },
}

/// Prefix of the error a step returns for a chord the control did not send because the user is
/// active. [`user_active_reason`] reads it back; it is the step's "skipped" state.
pub const USER_ACTIVE_PREFIX: &str = "skipped: user active";

/// The reason after [`USER_ACTIVE_PREFIX`] when `message` is a skipped-user-active error.
pub fn user_active_reason(message: &str) -> Option<&str> {
    message.strip_prefix(USER_ACTIVE_PREFIX)
}

impl NativeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            NativeAction::Click => "click",
            NativeAction::Move => "move",
            NativeAction::Key => "key",
            NativeAction::Type => "type",
            NativeAction::Chord => "chord",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, rename = "ownerSession")]
    pub owner_session: bool,
    #[serde(default)]
    pub protocol: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseDecision {
    Delivered,
    Lost,
}

impl LeaseDecision {
    fn as_str(self) -> &'static str {
        match self {
            LeaseDecision::Delivered => "delivered",
            LeaseDecision::Lost => "lost",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LeaseGrant {
    #[serde(rename = "leaseEpoch")]
    pub epoch: u64,
    #[serde(rename = "nextInputSequence")]
    pub next_input_sequence: u64,
    #[serde(default, rename = "fencedEpoch")]
    pub fenced_epoch: Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LeaseStatus {
    #[serde(rename = "leaseEpoch")]
    pub epoch: u64,
    pub attached: bool,
    #[serde(default, rename = "nextInputSequence")]
    pub next_input_sequence: u64,
    #[serde(default, rename = "ackedInputSequence")]
    pub acked_input_sequence: u64,
    #[serde(default, rename = "unacknowledgedInput")]
    pub unacknowledged_input: Value,
}

type Job = Box<dyn FnOnce() + Send>;

struct Worker {
    jobs: std::sync::mpsc::Sender<Job>,
}

impl Worker {
    fn spawn() -> Self {
        let (jobs, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for job in rx {
                job();
            }
        });
        Worker { jobs }
    }
}

// ServiceError is boxed: clippy's result_large_err counts it as large when a sibling enables a larger serde_json::Value.
enum CallError {
    TimedOut,
    Service(Box<ServiceError>),
}

fn svc_err(e: ServiceError) -> Error {
    Error(e.to_string())
}

fn bounded<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(timeout).ok()
}

fn call_bounded(
    client: &Arc<Client>,
    slot: &Mutex<Option<Worker>>,
    method: &str,
    params: Value,
    timeout: Duration,
) -> std::result::Result<Value, CallError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (c, m) = (client.clone(), method.to_string());
    let mut job: Option<Job> = Some(Box::new(move || {
        let _ = tx.send(c.call(&m, params));
    }));
    {
        let mut w = slot.lock().unwrap();
        for _ in 0..2 {
            let worker = w.get_or_insert_with(Worker::spawn);
            match worker.jobs.send(job.take().unwrap()) {
                Ok(()) => break,
                Err(e) => {
                    job = Some(e.0);
                    *w = None;
                }
            }
        }
        if job.is_some() {
            return Err(CallError::TimedOut);
        }
    }
    match rx.recv_timeout(timeout) {
        Ok(r) => r.map_err(|e| CallError::Service(Box::new(e))),
        Err(_) => {
            client.abort();
            *slot.lock().unwrap() = None;
            Err(CallError::TimedOut)
        }
    }
}

fn base(window: Option<&str>) -> Value {
    let mut p = json!({});
    if let Some(w) = window.map(str::trim).filter(|w| !w.is_empty()) {
        p["window"] = json!(w);
    }
    p
}

fn with(window: Option<&str>, extra: Value) -> Value {
    let mut p = base(window);
    if let (Value::Object(target), Value::Object(more)) = (&mut p, extra) {
        target.extend(more);
    }
    p
}

fn is_input(method: &str) -> bool {
    matches!(
        method,
        "click" | "move" | "drag" | "pointer" | "wheel" | "key" | "type" | "native_input"
    )
}

fn settled_viewport_size(v: &Value) -> Result<(u32, u32)> {
    if v.get("settled").and_then(Value::as_bool) != Some(true)
        || v.get("placementTimedOut").and_then(Value::as_bool) != Some(false)
    {
        return err(format!("set_viewport did not settle after placement: {v}"));
    }
    let dimension = |key: &str| {
        v.get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| Error(format!("set_viewport returned invalid {key}")))
    };
    Ok((dimension("innerWidth")?, dimension("innerHeight")?))
}

pub struct OwnerApp {
    app: String,
    service: String,
    suite: Suite,
    token: String,
    client: Mutex<Option<Arc<Client>>>,
    worker: Mutex<Option<Worker>>,
    endpoint: Mutex<String>,
    timeout: Duration,
    pace_ms: u64,
    pid: AtomicU32,
    lease: Mutex<Option<(u64, u64)>>,
}

impl OwnerApp {
    pub fn with_token(app: &str, token: String) -> Result<OwnerApp> {
        if !app_name_ok(app) {
            return err(format!(
                "app name `{app}` must be lowercase letters, digits and dashes"
            ));
        }
        let suite = Suite::per_user_default().map_err(|e| Error(e.to_string()))?;
        Ok(OwnerApp {
            app: app.to_string(),
            service: owner_service(app),
            suite,
            token,
            client: Mutex::new(None),
            worker: Mutex::new(None),
            endpoint: Mutex::new(String::new()),
            timeout: DEFAULT_TIMEOUT,
            pace_ms: std::env::var("RIGHTKIT_QA_PACE_MS")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0),
            pid: AtomicU32::new(0),
            lease: Mutex::new(None),
        })
    }

    pub fn connect(app: &str, token_file: &Path) -> Result<OwnerApp> {
        let token = token::read_file(token_file)?;
        let owner = Self::with_token(app, token)?;
        owner.attach(Duration::from_secs(5))?;
        Ok(owner)
    }

    pub fn try_connect(
        app: &str,
        token: &str,
        timeout: Duration,
    ) -> std::result::Result<OwnerApp, String> {
        let owner = Self::with_token(app, token.to_string()).map_err(|e| e.0)?;
        owner.attach(timeout).map_err(|e| e.0)?;
        Ok(owner)
    }

    fn attach(&self, timeout: Duration) -> Result<()> {
        let (suite, service, token) =
            (self.suite.clone(), self.service.clone(), self.token.clone());
        let reply = bounded(timeout, move || {
            let c = Client::connect(&suite, &service, CLIENT_APP)
                .map_err(|e| format!("connect: {e}"))?;
            let h = c
                .call("health", token::with_token(json!({}), Some(token.as_str())))
                .map_err(|e| format!("health: {e}"))?;
            Ok::<_, String>((Arc::new(c), h))
        });
        let (client, health) = match reply {
            Some(Ok(pair)) => pair,
            Some(Err(e)) => return err(e),
            None => {
                return err(format!(
                    "connect/health did not finish within {}ms",
                    timeout.as_millis()
                ))
            }
        };
        let health: Health = serde_json::from_value(health)?;
        if !health.owner_session {
            return err(format!(
                "{} answers health with ownerSession false",
                self.service
            ));
        }
        *self.endpoint.lock().unwrap() = client.record().endpoint.clone();
        *self.client.lock().unwrap() = Some(client);
        Ok(())
    }

    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn endpoint(&self) -> String {
        self.endpoint.lock().unwrap().clone()
    }

    pub fn set_pid(&self, pid: u32) {
        self.pid.store(pid, Ordering::SeqCst);
    }

    pub fn set_request_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn set_pace_ms(&mut self, ms: u64) {
        self.pace_ms = ms;
    }

    fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        self.rpc_within(method, params, self.timeout)
    }

    fn rpc_within(
        &self,
        method: &str,
        mut params: Value,
        request_timeout: Duration,
    ) -> Result<Value> {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 && !is_alive(pid) {
            return err(format!(
                "{method}: the app (pid {pid}) has exited; the order was not sent"
            ));
        }
        let replayable = matches!(
            method,
            "health" | "dom" | "timing" | "storage" | "ax" | "screenshot" | "move" | "lease_status"
        );
        if is_input(method) {
            if let Some((epoch, sequence)) = *self.lease.lock().unwrap() {
                params["leaseEpoch"] = json!(epoch);
                params["inputSequence"] = json!(sequence);
            }
        }
        let wired = token::with_token(params, Some(self.token.as_str()));
        let mut g = self.client.lock().unwrap();
        for attempt in 0..2 {
            let client = match g.as_ref() {
                Some(c) => c.clone(),
                None => {
                    let (suite, service) = (self.suite.clone(), self.service.clone());
                    let connected = bounded(request_timeout, move || {
                        Client::connect(&suite, &service, CLIENT_APP).map_err(Box::new)
                    });
                    let c = match connected {
                        Some(r) => Arc::new(r.map_err(|e| svc_err(*e))?),
                        None => {
                            return err(format!(
                                "connecting to {} did not finish within {}ms",
                                self.service,
                                request_timeout.as_millis()
                            ))
                        }
                    };
                    *g = Some(c.clone());
                    c
                }
            };
            match call_bounded(
                &client,
                &self.worker,
                method,
                wired.clone(),
                request_timeout,
            ) {
                Ok(v) => {
                    if is_input(method) {
                        if let Some(cursor) = self.lease.lock().unwrap().as_mut() {
                            cursor.1 += 1;
                        }
                    }
                    return Ok(v);
                }
                Err(CallError::TimedOut) => {
                    *g = None;
                    return err(format!(
                        "{method}: no reply within {}ms; connection aborted{}",
                        request_timeout.as_millis(),
                        if pid == 0 || is_alive(pid) {
                            ""
                        } else {
                            "; the app has exited"
                        }
                    ));
                }
                Err(CallError::Service(e)) if e.retryable && replayable && attempt == 0 => {
                    *g = None
                }
                Err(CallError::Service(e)) => {
                    if e.retryable {
                        *g = None;
                    }
                    let mut m = svc_err(*e);
                    if !replayable {
                        m = Error(format!(
                            "{} (not replayed: {method} has effects and the first attempt may have been applied)",
                            m.0
                        ));
                    }
                    return Err(m);
                }
            }
        }
        err("owner rpc failed")
    }

    fn json(&self, method: &str, params: Value) -> Result<Value> {
        let v = self.rpc(method, params)?;
        Self::ok_or_error(method, v)
    }

    fn ok_or_error(method: &str, v: Value) -> Result<Value> {
        if v.get("ok") == Some(&Value::Bool(false)) {
            return err(format!(
                "{method}: {}",
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
            ));
        }
        Ok(v)
    }

    fn paced(&self, mut p: Value) -> Value {
        if self.pace_ms > 0 {
            p["paceMs"] = json!(self.pace_ms);
        }
        p
    }

    pub fn health(&self, window: Option<&str>) -> Result<Health> {
        let v = self.json("health", base(window))?;
        let health: Health = serde_json::from_value(v)?;
        if health.protocol != Some(rightkit_control::PROTOCOL) {
            return Err(Error(format!(
                "the app's control service speaks protocol {}, this runner speaks {}: pin the same rightkit-control release in the app and the runner",
                health
                    .protocol
                    .map_or_else(|| "none (older than 0.6.2)".to_owned(), |p| p.to_string()),
                rightkit_control::PROTOCOL
            )));
        }
        Ok(health)
    }

    pub fn dom(&self, locator: &Locator, all: bool, window: Option<&str>) -> Result<DomReply> {
        self.dom_styled(locator, all, &[], window)
    }

    pub fn dom_styled(
        &self,
        locator: &Locator,
        all: bool,
        styles: &[&str],
        window: Option<&str>,
    ) -> Result<DomReply> {
        let mut p = base(window);
        locator.merge_into(&mut p);
        p["all"] = json!(all);
        if !styles.is_empty() {
            p["styles"] = json!(styles);
        }
        let v = self.json("dom", p)?;
        Ok(serde_json::from_value(v)?)
    }

    /// The page `localStorage` value of `key`, or `None` when it is unset. The app must name the
    /// key readable (`rightkit_control::Control::readable_storage_keys`); any other key is refused
    /// with `not_allowed`.
    pub fn storage(&self, key: &str, window: Option<&str>) -> Result<Option<String>> {
        let mut p = base(window);
        p["key"] = json!(key);
        let v = self.json("storage", p)?;
        Ok(v.get("value").and_then(Value::as_str).map(str::to_owned))
    }

    pub fn timing(&self, window: Option<&str>) -> Result<Value> {
        self.json("timing", base(window))
    }

    pub fn dom_one(&self, locator: &Locator, window: Option<&str>) -> Result<DomMatch> {
        let reply = self.dom(locator, false, window)?;
        match reply.count {
            0 => err(format!("{} matched no element", locator.describe())),
            1 => reply
                .matches
                .into_iter()
                .next()
                .ok_or_else(|| Error("dom reported one match and returned none".into())),
            n => err(format!(
                "{} matched {n} elements, not one",
                locator.describe()
            )),
        }
    }

    pub fn wait(&self, spec: &WaitSpec, window: Option<&str>) -> Result<WaitReply> {
        let budget = spec.timeout + self.timeout;
        let v = self.rpc_within("wait", spec.to_params(window), budget)?;
        let v = Self::ok_or_error("wait", v)?;
        Ok(serde_json::from_value(v)?)
    }

    pub fn wait_for(&self, spec: &WaitSpec, window: Option<&str>) -> Result<WaitReply> {
        self.wait(spec, window)?.require(&spec.describe())
    }

    pub fn click_at(&self, x: f64, y: f64, opts: &ClickOpts, window: Option<&str>) -> Result<()> {
        let mut p = with(window, json!({"x": x, "y": y}));
        opts.apply(&mut p);
        self.json("click", self.paced(p)).map(|_| ())
    }

    pub fn click(&self, locator: &Locator, opts: &ClickOpts, window: Option<&str>) -> Result<()> {
        let mut p = base(window);
        locator.merge_into(&mut p);
        opts.apply(&mut p);
        self.json("click", self.paced(p)).map(|_| ())
    }

    pub fn key(&self, spec: &str, window: Option<&str>) -> Result<()> {
        self.json("key", self.paced(with(window, json!({"key": spec}))))
            .map(|_| ())
    }

    /// True when an element matching `css` holds keyboard focus, read through `:focus` (no page script).
    pub fn is_focused(&self, css: &str, window: Option<&str>) -> Result<bool> {
        let probe = Locator::css(format!("{css}:focus"));
        Ok(self.dom(&probe, false, window)?.count > 0)
    }

    /// Presses Tab until `css` holds keyboard focus, within `stops` presses.
    pub fn tab_to(&self, css: &str, stops: usize, window: Option<&str>) -> Result<()> {
        walk_focus(
            stops,
            || self.is_focused(css, window),
            || self.key("Tab", window),
        )?
        .then_some(())
        .ok_or_else(|| {
            Error(format!(
                "keyboard focus never reached {css} in {stops} Tab presses"
            ))
        })
    }

    pub fn type_text(&self, text: &str, window: Option<&str>) -> Result<()> {
        self.json("type", self.paced(with(window, json!({"text": text}))))
            .map(|_| ())
    }

    pub fn move_to(&self, x: f64, y: f64, window: Option<&str>) -> Result<()> {
        self.json("move", with(window, json!({"x": x, "y": y})))
            .map(|_| ())
    }

    pub fn drag(
        &self,
        from: (f64, f64),
        to: (f64, f64),
        steps: u32,
        window: Option<&str>,
    ) -> Result<()> {
        let p = with(
            window,
            json!({"x1": from.0, "y1": from.1, "x2": to.0, "y2": to.1, "steps": steps}),
        );
        self.json("drag", self.paced(p)).map(|_| ())
    }

    /// Drops fixture files on `target` with a real system drag started outside the app
    /// ([`crate::os_drop`]): the pointer is pressed in a window of this process, moved onto the
    /// target's centre and released. Returns what the system's drag protocol answered; whether the
    /// app staged the files is the journey's to read from the page. Needs the app's pid
    /// ([`OwnerApp::set_pid`]). Linux only; elsewhere it errors and drags nothing.
    pub fn drop_files(
        &self,
        paths: &[std::path::PathBuf],
        target: &Locator,
        window: Option<&str>,
    ) -> Result<crate::os_drop::DropReport> {
        self.os_drop(
            &crate::os_drop::DragPayload::Files(paths.to_vec()),
            target,
            window,
        )
    }

    /// Drags plain text, and no files, onto `target` the same way as [`OwnerApp::drop_files`].
    pub fn drop_text(
        &self,
        text: &str,
        target: &Locator,
        window: Option<&str>,
    ) -> Result<crate::os_drop::DropReport> {
        self.os_drop(
            &crate::os_drop::DragPayload::Text(text.to_string()),
            target,
            window,
        )
    }

    fn os_drop(
        &self,
        payload: &crate::os_drop::DragPayload,
        target: &Locator,
        window: Option<&str>,
    ) -> Result<crate::os_drop::DropReport> {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid == 0 {
            return err("a system drop needs the app's pid; call set_pid first");
        }
        let (page_x, page_y) = self
            .dom_one(target, window)?
            .center()
            .ok_or_else(|| Error(format!("{} has no box to drop on", target.describe())))?;
        let page = self.dom_one(&Locator::css("html"), window)?;
        let (_, _, viewport_w, viewport_h) = page
            .rect()
            .ok_or_else(|| Error("the page's root element has no box".into()))?;
        let at = crate::os_drop::DropPoint {
            page_x,
            page_y,
            viewport_w,
            viewport_h,
            app_pid: pid,
        };
        #[cfg(target_os = "linux")]
        let display = crate::linux_session::Session::get()?.display().to_string();
        #[cfg(not(target_os = "linux"))]
        let display = String::new();
        crate::os_drop::drop_on(&display, payload, at)
    }

    pub fn pointer(
        &self,
        phase: PointerPhase,
        x: f64,
        y: f64,
        button: Button,
        modifiers: &[Modifier],
        window: Option<&str>,
    ) -> Result<()> {
        let p = with(
            window,
            json!({
                "phase": phase.as_str(),
                "x": x,
                "y": y,
                "button": button.as_str(),
                "modifiers": modifiers.iter().map(|m| m.as_str()).collect::<Vec<_>>(),
            }),
        );
        self.json("pointer", p).map(|_| ())
    }

    pub fn wheel(&self, x: f64, y: f64, dx: f64, dy: f64, window: Option<&str>) -> Result<()> {
        self.json(
            "wheel",
            with(window, json!({"x": x, "y": y, "dx": dx, "dy": dy})),
        )
        .map(|_| ())
    }

    /// Input to a native window of the app (`native_window` and `native_window_in` labels of
    /// `rightkit-control`), the `native_input` order: `action` is click, move, key or type.
    /// `target` is the AutomationId of an element or a point; key and type may leave it out.
    /// `key` is a key spec as for [`OwnerApp::key`], `text` the text of a type.
    pub fn native_input(
        &self,
        label: &str,
        action: NativeAction,
        target: Option<&NativePoint>,
        text: Option<&str>,
        key: Option<&str>,
    ) -> Result<Value> {
        let mut p = json!({"label": label, "action": action.as_str()});
        if let Some(t) = target {
            p["target"] = t.to_json();
        }
        if let Some(t) = text {
            p["text"] = json!(t);
        }
        if let Some(k) = key {
            p["key"] = json!(k);
        }
        self.json("native_input", self.paced(p))
    }

    /// A key chord (`alt+space`) to the app as real system input, the `native_input` order with
    /// `action: "chord"` and `requires_idle: true`. The control sends it only when the user has
    /// been idle and no full-screen app is in front; otherwise it answers `user_active` and sends
    /// nothing, which is [`ChordReply::UserActive`], not an error.
    pub fn native_chord(&self, label: &str, key: &str) -> Result<ChordReply> {
        let p = json!({
            "label": label,
            "action": NativeAction::Chord.as_str(),
            "key": key,
            "requires_idle": true,
        });
        let v = self.rpc("native_input", self.paced(p))?;
        Self::sent_or_user_active(v)
    }

    /// A click with a button on a native window, the `native_input` order with `action: "click"`
    /// and `button`. Posted as window messages by default. With `system` the order carries
    /// `requires_idle: true` and the control sends real system input (for a target behind a
    /// low-level mouse hook, which a posted message never reaches) only while the user is idle;
    /// otherwise it answers `user_active` and sends nothing, which is [`ChordReply::UserActive`].
    pub fn native_click(
        &self,
        label: &str,
        target: &NativePoint,
        button: NativeButton,
        system: bool,
    ) -> Result<ChordReply> {
        let mut p = json!({
            "label": label,
            "action": NativeAction::Click.as_str(),
            "target": target.to_json(),
            "button": button.as_str(),
        });
        if system {
            p["requires_idle"] = json!(true);
        }
        let v = self.rpc("native_input", self.paced(p))?;
        Self::sent_or_user_active(v)
    }

    fn sent_or_user_active(v: Value) -> Result<ChordReply> {
        if v.get("code").and_then(Value::as_str) == Some("user_active") {
            return Ok(ChordReply::UserActive {
                idle_ms: v.get("idle_ms").and_then(Value::as_u64).unwrap_or(0),
                reason: v
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("idle")
                    .to_string(),
            });
        }
        Self::ok_or_error("native_input", v).map(ChordReply::Sent)
    }

    /// Prove the door enforces the run token: a `health` order without one must be refused with
    /// `unauthorized`. Returns the refusal code. An answer, or any other error, is an error.
    pub fn probe_token_required(&self) -> Result<String> {
        let (suite, service, timeout) = (self.suite.clone(), self.service.clone(), self.timeout);
        let reply = bounded(timeout, move || {
            let client = Client::connect(&suite, &service, CLIENT_APP).map_err(Box::new)?;
            client.call("health", json!({})).map_err(Box::new)
        });
        match reply {
            None => err(format!(
                "token-less probe: no reply within {}ms",
                timeout.as_millis()
            )),
            Some(Ok(v)) => err(format!(
                "the owner door answered a token-less order ({v}): the run token is not enforced"
            )),
            Some(Err(e)) if e.code == token::REFUSED_CODE => Ok(e.code),
            Some(Err(e)) => err(format!(
                "token-less probe failed for a reason other than refusal: {e}"
            )),
        }
    }

    pub fn set_viewport(
        &self,
        width: u32,
        height: u32,
        window: Option<&str>,
    ) -> Result<(u32, u32)> {
        let v = self.json(
            "set_viewport",
            with(window, json!({"width": width, "height": height})),
        )?;
        settled_viewport_size(&v)
    }

    pub fn focus(&self, window: Option<&str>) -> Result<Value> {
        self.json("focus", base(window))
    }

    pub fn ax(&self, target: Option<&str>, window: Option<&str>) -> Result<AxReply> {
        let mut p = base(window);
        if let Some(t) = target {
            p["target"] = json!(t);
        }
        let v = self.json("ax", p)?;
        Ok(serde_json::from_value(v)?)
    }

    pub fn screenshot(
        &self,
        target: Option<&str>,
        mask: &[&str],
        window: Option<&str>,
    ) -> Result<Vec<u8>> {
        let mut p = with(window, json!({"inline": true}));
        if let Some(t) = target {
            p["target"] = json!(t);
        }
        if !mask.is_empty() {
            p["mask"] = json!(mask);
        }
        let v = self.json("screenshot", p)?;
        if v.get("masked").and_then(Value::as_u64).is_none() {
            return err("owner door does not redact screenshots; capture refused");
        }
        let data = v
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| Error("screenshot returned no inline data".into()))?;
        let body = base64_decode(data)
            .ok_or_else(|| Error("screenshot data is not valid base64".into()))?;
        if body.len() < 8 || &body[1..4] != b"PNG" {
            return err("screenshot order did not return a PNG");
        }
        Ok(body)
    }

    pub fn screenshot_to(
        &self,
        path: &Path,
        target: Option<&str>,
        window: Option<&str>,
    ) -> Result<PathBuf> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.screenshot(target, &[], window)?)?;
        Ok(path.to_path_buf())
    }

    pub fn lease_acquire(
        &self,
        reconcile: Option<LeaseDecision>,
        window: Option<&str>,
    ) -> Result<LeaseGrant> {
        let mut p = base(window);
        if let Some(d) = reconcile {
            p["reconcile"] = json!(d.as_str());
        }
        let grant: LeaseGrant = serde_json::from_value(self.json("lease_acquire", p)?)?;
        *self.lease.lock().unwrap() = Some((grant.epoch, grant.next_input_sequence));
        Ok(grant)
    }

    pub fn lease_release(&self, epoch: u64, window: Option<&str>) -> Result<LeaseStatus> {
        let v = self.json("lease_release", with(window, json!({"leaseEpoch": epoch})))?;
        *self.lease.lock().unwrap() = None;
        Ok(serde_json::from_value(v)?)
    }

    pub fn lease_reconcile(
        &self,
        epoch: u64,
        decision: LeaseDecision,
        window: Option<&str>,
    ) -> Result<LeaseStatus> {
        let v = self.json(
            "lease_reconcile",
            with(
                window,
                json!({"leaseEpoch": epoch, "decision": decision.as_str()}),
            ),
        )?;
        let status: LeaseStatus = serde_json::from_value(v)?;
        if status.attached {
            *self.lease.lock().unwrap() = Some((status.epoch, status.next_input_sequence));
        }
        Ok(status)
    }

    pub fn lease_status(&self, window: Option<&str>) -> Result<LeaseStatus> {
        Ok(serde_json::from_value(
            self.json("lease_status", base(window))?,
        )?)
    }
}

/// Tabs until `focused` answers true, within `stops` presses of `tab`.
fn walk_focus(
    stops: usize,
    mut focused: impl FnMut() -> Result<bool>,
    mut tab: impl FnMut() -> Result<()>,
) -> Result<bool> {
    for _ in 0..stops {
        if focused()? {
            return Ok(true);
        }
        tab()?;
    }
    focused()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_walk_checks_before_the_first_press_and_after_the_last() {
        for (target, stops, found, presses) in [(0, 2, true, 0), (2, 2, true, 2), (3, 2, false, 2)]
        {
            let pressed = std::cell::Cell::new(0);
            let reached = walk_focus(
                stops,
                || Ok(pressed.get() == target),
                || {
                    pressed.set(pressed.get() + 1);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(
                (reached, pressed.get()),
                (found, presses),
                "target {target}"
            );
        }
        assert!(walk_focus(1, || Ok(false), || err("no key")).is_err());
    }
}
