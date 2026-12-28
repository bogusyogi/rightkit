use super::file_drop;
use super::input::{locate_then_send, Elapsed};
use super::native_input;
use super::native_window::{self, NativeTarget};
use super::orders::{self, png_reply, Out, ViewportCtx};
use super::page::Page;
use super::position;
use super::session::{self, Opened};
use super::token;
use super::viewport::{PlacementGate, ViewportCfg, PLACEMENT_EVENT};
use rightkit_automation::control::admission::{
    CancelToken, EffectGate, EffectKind, EffectRequest, ExecError, SettleOutcome,
};
use rightkit_automation::control::lease::{
    ControlSession, InputError, InputLease, InputOutcome, LeaseError, LeaseSnapshot,
    UnacknowledgedInputDecision,
};
use rightkit_daemon::{
    host, Allowlist, CallContext, Emit, Handler, HostExpectation, ServiceConfig, ServiceError,
};
use rightkit_roots::Suite;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Listener, Runtime};

const QA_APP: &str = "right-qa";
const MAX_BATCH_STEPS: usize = 256;

const OWNER_METHODS: &[&str] = &[
    "click",
    "move",
    "drag",
    "pointer",
    "wheel",
    "key",
    "type",
    "dom",
    "wait",
    "ax",
    "timing",
    "storage",
    "storage_clear",
    "caret",
    "errors",
    "script_policy",
    "screenshot",
    "native_input",
    "set_viewport",
    "set_position",
    "drop_file",
    "focus",
    "batch",
    "lease_acquire",
    "lease_release",
    "lease_reconcile",
    "lease_status",
];

/// Orders that change the app's stored data or run a check in its page: only an app's dev entry
/// session takes them, where the data is the session's own and is put back afterwards.
const DEV_SESSION_METHODS: &[&str] = &["storage_clear", "script_policy"];

fn dev_session_only(method: &str, in_dev_session: bool) -> Result<(), Box<ServiceError>> {
    if in_dev_session || !DEV_SESSION_METHODS.contains(&method) {
        return Ok(());
    }
    Err(Box::new(ServiceError::new(
        "not_allowed",
        format!("{method} is only for an app's dev entry session"),
    )))
}

fn owner_orders() -> impl Iterator<Item = &'static str> {
    OWNER_METHODS
        .iter()
        .copied()
        .chain(std::iter::once("health"))
}

pub(super) struct DevRead {
    pub name: &'static str,
    pub read: fn(&Value) -> Option<Value>,
}

fn admitted_read(order: Option<DevRead>, dev: bool) -> Option<DevRead> {
    order.filter(|o| dev && !o.name.is_empty() && !owner_orders().any(|m| m == o.name))
}

struct OwnerDoor {
    dev_read: Option<DevRead>,
    tester: Option<&'static HostExpectation>,
    token: String,
    default_label: String,
    shots: PathBuf,
    shot_seq: AtomicU64,
    lease: Arc<InputLease>,
    gate: Arc<EffectGate>,
    viewport: ViewportCtx,
    allow: Allowlist,
    natives: Arc<Vec<NativeTarget>>,
    storage_keys: &'static [&'static str],
}

/// The key of a `storage` order, when the app named it readable ([`super::Control::readable_storage_keys`]).
// The internal functions below return a boxed ServiceError (large: clippy result_large_err);
// `Handler::call` unboxes it.
fn readable_storage_key<'a>(
    readable: &[&str],
    params: &'a Value,
) -> Result<&'a str, Box<ServiceError>> {
    let key = params
        .get("key")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| ServiceError::new("bad_request", "storage needs a non-empty 'key'"))?;
    if !readable.contains(&key) {
        return Err(Box::new(ServiceError::new(
            "not_allowed",
            format!("'{key}' is not a storage key this app names readable (Control::readable_storage_keys)"),
        )));
    }
    Ok(key)
}

/// Where one order goes, and the clock it started on.
struct Target<'a, R: Runtime> {
    win: Option<&'a Page<R>>,
    label: &'a str,
    native: Option<&'a str>,
    elapsed: Elapsed<'a>,
}

struct OwnerService<R: Runtime> {
    app: &'static str,
    version: String,
    handle: AppHandle<R>,
    owner: OwnerDoor,
}

fn configured_window_label(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_string)
}

fn created_window_labels<'a>(windows: impl IntoIterator<Item = (&'a str, bool)>) -> Vec<&'a str> {
    windows
        .into_iter()
        .filter(|&(_, create)| create)
        .map(|(label, _)| label)
        .collect()
}

fn declared_window_label(configured: Option<&str>, declared: &[&str]) -> String {
    if let Some(label) = configured {
        return label.to_string();
    }
    if declared.contains(&"main") {
        return "main".to_string();
    }
    declared.first().copied().unwrap_or("main").to_string()
}

fn gate_params(params: &Value) -> String {
    let mut p = params.clone();
    if let Some(text) = p.get("text").and_then(Value::as_str) {
        let chars = text.chars().count();
        p["text"] = json!({ "chars": chars });
    }
    p.to_string()
}

fn effect_kind(method: &str) -> Option<EffectKind> {
    match method {
        "click" | "move" | "drag" | "pointer" | "wheel" | "key" | "type" | "native_input"
        | "drop_file" => Some(EffectKind::Input),
        "wait" => Some(EffectKind::Script),
        "screenshot" => Some(EffectKind::Capture),
        "set_viewport" | "set_position" | "focus" => Some(EffectKind::Command),
        _ => None,
    }
}

fn u64_param(params: &Value, key: &str) -> Result<u64, Box<ServiceError>> {
    params.get(key).and_then(Value::as_u64).ok_or_else(|| {
        Box::new(ServiceError::new(
            "lease_required",
            format!("input requires integer '{key}'"),
        ))
    })
}

fn with_ack(mut value: Value, epoch: u64, sequence: u64, duplicate: bool) -> Value {
    if let Value::Object(map) = &mut value {
        map.insert("leaseEpoch".into(), json!(epoch));
        map.insert("ackedInputSequence".into(), json!(sequence));
        map.insert("duplicate".into(), json!(duplicate));
    }
    value
}

fn snapshot_json(s: LeaseSnapshot) -> Value {
    json!({
        "ok": true,
        "leaseEpoch": s.epoch,
        "attached": s.attached,
        "nextInputSequence": s.next_input_sequence,
        "ackedInputSequence": s.acked_input_sequence,
        "unacknowledgedInput": s.unacknowledged_input.map(|(a, b)| json!([a, b])),
    })
}

fn lease_method(
    lease: &InputLease,
    method: &str,
    params: &Value,
) -> Result<Value, Box<ServiceError>> {
    let decision = |k: &str| match params.get(k).and_then(Value::as_str) {
        Some("delivered") => Ok(Some(UnacknowledgedInputDecision::ReconcileAsDelivered)),
        Some("lost") => Ok(Some(UnacknowledgedInputDecision::ReconcileAsLost)),
        None => Ok(None),
        Some(other) => Err(Box::new(ServiceError::new(
            "bad_request",
            format!("unknown decision '{other}'"),
        ))),
    };
    let lease_err = |e: LeaseError| {
        Box::new(ServiceError::new(
            format!("lease_{}", e.label()),
            e.to_string(),
        ))
    };
    match method {
        "lease_status" => Ok(snapshot_json(lease.snapshot())),
        "lease_acquire" => {
            let grant = match decision("reconcile")? {
                Some(d) => lease.try_acquire_reconciling(d).map_err(lease_err)?,
                None => lease.acquire().map_err(lease_err)?,
            };
            Ok(
                json!({"ok": true, "leaseEpoch": grant.epoch, "nextInputSequence": grant.next_input_sequence, "fencedEpoch": grant.fenced_epoch}),
            )
        }
        "lease_release" => lease
            .release(u64_param(params, "leaseEpoch")?)
            .map(snapshot_json)
            .map_err(lease_err),
        "lease_reconcile" => {
            let d = decision("decision")?
                .ok_or_else(|| ServiceError::new("bad_request", "missing 'decision'"))?;
            lease
                .reconcile(u64_param(params, "leaseEpoch")?, d)
                .map(snapshot_json)
                .map_err(lease_err)
        }
        _ => Err(Box::new(ServiceError::new(
            "bad_request",
            format!("unknown method {method}"),
        ))),
    }
}

fn native_label<'a>(method: &str, params: &'a Value) -> Option<&'a str> {
    if method == "native_input" {
        return params
            .get("label")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty());
    }
    if !matches!(method, "ax" | "screenshot") {
        return None;
    }
    params
        .get("target")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && *t != "webview")
}

fn inline_requested(params: &Value) -> bool {
    params.get("inline").and_then(Value::as_bool) == Some(true)
}

/// The order without its token. No order is routed before this, `health` included.
fn admitted(expected: &str, params: &Value) -> Result<Value, Box<ServiceError>> {
    token::authorize(expected, params)
        .map_err(|r| ServiceError::new(token::REFUSED_CODE, r.message()))?;
    Ok(token::without_token(params))
}

impl<R: Runtime> Handler for OwnerService<R> {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        if !self.owner.allow.permits(cx.app(), method) {
            return Err(ServiceError::new(
                "request_not_allowed",
                format!("app '{}' may not call {method}", cx.app()),
            ));
        }
        session::verify_caller(self.app, self.owner.tester, cx)
            .map_err(|reason| ServiceError::new(token::REFUSED_CODE, reason))?;
        let params = admitted(&self.owner.token, params).map_err(|e| *e)?;
        if method == "health" {
            return Ok(self.health());
        }
        if let Some(order) = self.owner.dev_read.as_ref().filter(|o| o.name == method) {
            return (order.read)(&params)
                .ok_or_else(|| ServiceError::new("read_refused", "observation unavailable"));
        }
        self.dispatch(&self.owner, cx, method, &params)
            .map_err(|e| *e)
    }
}

impl<R: Runtime> OwnerService<R> {
    fn health(&self) -> Value {
        json!({
            "ok": true,
            "app": self.app,
            "version": self.version,
            "ownerSession": true,
            "protocol": crate::PROTOCOL,
        })
    }

    fn window(&self, label: &str) -> Result<Page<R>, Box<ServiceError>> {
        Page::find(&self.handle, label).ok_or_else(|| {
            Box::new(ServiceError::retryable(
                "window_not_found",
                format!("webview window '{label}' not created yet"),
            ))
        })
    }

    fn dispatch(
        &self,
        owner: &OwnerDoor,
        cx: &CallContext,
        method: &str,
        params: &Value,
    ) -> Result<Value, Box<ServiceError>> {
        dev_session_only(method, owner.tester.is_some())?;
        if method == "batch" {
            return self.batch(owner, cx, params);
        }
        if method.starts_with("lease_") {
            return lease_method(&owner.lease, method, params);
        }
        if method == "set_viewport" {
            orders::viewport_size(params).map_err(|e| ServiceError::new("bad_request", e))?;
        }
        if method == "set_position" {
            position::position_of(params).map_err(|e| ServiceError::new("bad_request", e))?;
        }
        if method == "drop_file" {
            file_drop::dropped_file(params).map_err(|e| ServiceError::new("bad_request", e))?;
        }
        let native = native_label(method, params);
        let label = match params.get("window").and_then(Value::as_str) {
            Some(l) if !l.trim().is_empty() => l.trim().to_string(),
            _ => owner.default_label.clone(),
        };
        let win = match native {
            Some(_) => None,
            None => Some(self.window(&label)?),
        };
        let start = Instant::now();
        let elapsed = move || start.elapsed();
        locate_then_send(
            &elapsed,
            |wait| match (&win, method) {
                (Some(w), "click" | "drop_file") => {
                    orders::resolve_click(w, params, wait).map(Cow::Owned)
                }
                _ => Ok(Cow::Borrowed(params)),
            },
            |resolved, elapsed| {
                let target = Target {
                    win: win.as_ref(),
                    label: &label,
                    native,
                    elapsed,
                };
                self.admit(owner, method, resolved.as_ref(), &target)
            },
        )
    }

    fn admit(
        &self,
        owner: &OwnerDoor,
        method: &str,
        params: &Value,
        target: &Target<R>,
    ) -> Result<Value, Box<ServiceError>> {
        let Some(kind) = effect_kind(method) else {
            return self.execute(owner, method, params, target);
        };
        let gate_label = target.native.unwrap_or(target.label);
        let request = EffectRequest::new(kind, method, gate_label).with_params(gate_params(params));
        let cancel = CancelToken::new();
        let exec = |_: &CancelToken| {
            self.execute(owner, method, params, target).map_err(|e| {
                ExecError::Failed(if e.code == "control_error" {
                    e.message
                } else {
                    format!("{}: {}", e.code, e.message)
                })
            })
        };
        if matches!(kind, EffectKind::Input) && owner.lease.snapshot().attached {
            let epoch = u64_param(params, "leaseEpoch")?;
            let seq = u64_param(params, "inputSequence")?;
            let session = ControlSession::new(owner.lease.clone(), owner.gate.clone());
            return match session.input(epoch, seq, request, &cancel, exec) {
                Ok(InputOutcome::Applied { ack, value }) => {
                    Ok(with_ack(value, ack.epoch, ack.sequence, false))
                }
                Ok(InputOutcome::Duplicate { ack }) => {
                    Ok(with_ack(json!({"ok": true}), ack.epoch, ack.sequence, true))
                }
                Err(InputError::Lease(e)) => Err(Box::new(ServiceError::new(
                    format!("lease_{}", e.label()),
                    e.to_string(),
                ))),
                Err(InputError::NotDelivered { reason }) => Err(Box::new(ServiceError::new(
                    if reason.starts_with("denied") {
                        "denied"
                    } else {
                        "not_delivered"
                    },
                    reason,
                ))),
                Err(e @ InputError::Ambiguous { .. }) => Err(Box::new(ServiceError::new(
                    "input_unacknowledged",
                    e.to_string(),
                ))),
            };
        }
        let effect = owner.gate.admit(request, &cancel, exec);
        let st = &effect.settlement;
        match st.outcome {
            SettleOutcome::Ok => Ok(effect.value.unwrap_or(Value::Null)),
            SettleOutcome::Denied => Err(Box::new(ServiceError::new(
                "denied",
                st.reason.clone().unwrap_or_default(),
            ))),
            SettleOutcome::Cancelled => Err(Box::new(ServiceError::new(
                "cancelled",
                st.reason.clone().unwrap_or_default(),
            ))),
            SettleOutcome::Failed => Err(Box::new(ServiceError::new(
                "control_error",
                st.reason.clone().unwrap_or_default(),
            ))),
        }
    }

    fn execute(
        &self,
        owner: &OwnerDoor,
        method: &str,
        params: &Value,
        target: &Target<R>,
    ) -> Result<Value, Box<ServiceError>> {
        let &Target {
            win,
            label,
            native,
            elapsed,
        } = target;
        let out = match (native, win) {
            (Some(target), _) => {
                let t = native_window::lookup(&owner.natives, target)?;
                if method == "ax" {
                    return native_window::ax(t);
                }
                if method == "native_input" {
                    return native_input::run(t, params);
                }
                let n = owner.shot_seq.fetch_add(1, Ordering::SeqCst);
                let scratch = owner.shots.join(format!("native-{n}.png"));
                let (png, masked) = native_window::screenshot(t, &scratch)?;
                Out::Png(png, masked)
            }
            (None, Some(win)) if method == "storage" => {
                let key = readable_storage_key(owner.storage_keys, params)?;
                Out::Json(super::probe::run(
                    win,
                    json!({"op": "storage", "key": key}),
                )?)
            }
            (None, Some(win)) if method == "storage_clear" => {
                Out::Json(super::probe::run(win, json!({"op": "storage_clear"}))?)
            }
            (None, Some(win)) => {
                orders::route(method, params, win, label, &owner.viewport, elapsed)?
            }
            (None, None) => {
                return Err(Box::new(ServiceError::retryable(
                    "window_not_found",
                    "webview window not created yet",
                )))
            }
        };
        match out {
            Out::Json(v) => Ok(v),
            Out::Png(png, masked) if inline_requested(params) => Ok(png_reply(&png, masked)),
            Out::Png(png, masked) => {
                let n = owner.shot_seq.fetch_add(1, Ordering::SeqCst);
                let path = owner.shots.join(format!("shot-{n}.png"));
                std::fs::write(&path, &png).map_err(|e| ServiceError::new("io", e.to_string()))?;
                Ok(
                    json!({"ok": true, "path": path.to_string_lossy(), "bytes": png.len(), "masked": masked}),
                )
            }
        }
    }

    fn batch(
        &self,
        owner: &OwnerDoor,
        cx: &CallContext,
        params: &Value,
    ) -> Result<Value, Box<ServiceError>> {
        let steps = params
            .get("steps")
            .and_then(Value::as_array)
            .ok_or_else(|| ServiceError::new("bad_request", "batch needs a 'steps' array"))?;
        if steps.len() > MAX_BATCH_STEPS {
            return Err(Box::new(ServiceError::new(
                "bad_request",
                format!("batch has {} steps; at most {MAX_BATCH_STEPS}", steps.len()),
            )));
        }
        let mut plan = Vec::with_capacity(steps.len());
        for (i, step) in steps.iter().enumerate() {
            let m = step.get("method").and_then(Value::as_str).ok_or_else(|| {
                ServiceError::new("bad_request", format!("step {i}: missing 'method'"))
            })?;
            if m == "batch" {
                return Err(Box::new(ServiceError::new(
                    "bad_request",
                    format!("step {i}: batch cannot nest"),
                )));
            }
            if m != "health" && !OWNER_METHODS.contains(&m) {
                return Err(Box::new(ServiceError::new(
                    "request_not_allowed",
                    format!("step {i}: {m} is not an owner order"),
                )));
            }
            if !owner.allow.permits(cx.app(), m) {
                return Err(Box::new(ServiceError::new(
                    "request_not_allowed",
                    format!("step {i}: app '{}' may not call {m}", cx.app()),
                )));
            }
            let mut p = step.get("params").cloned().unwrap_or_else(|| json!({}));
            if m == "screenshot" && p.get("inline").is_none() {
                p["inline"] = json!(true);
            }
            plan.push((m.to_string(), p));
        }
        let (mut results, mut step_ms) = (
            Vec::with_capacity(plan.len()),
            Vec::with_capacity(plan.len()),
        );
        for (i, (m, p)) in plan.iter().enumerate() {
            let t = Instant::now();
            let reply = if m == "health" {
                Ok(self.health())
            } else {
                self.dispatch(owner, cx, m, p)
            };
            match reply {
                Ok(v) => {
                    results.push(v);
                    step_ms.push(t.elapsed().as_millis() as u64);
                }
                Err(e) => {
                    return Ok(json!({
                        "ok": false,
                        "completed": i,
                        "failedStep": i,
                        "failedMethod": m,
                        "errorCode": e.code,
                        "error": format!("step {i} ({m}): {}: {}", e.code, e.message),
                        "results": results,
                        "stepMs": step_ms,
                    }));
                }
            }
        }
        Ok(json!({"ok": true, "completed": results.len(), "results": results, "stepMs": step_ms}))
    }
}

/// What the owner door needs beyond the app and its session: native targets, the viewport
/// placement gate and the storage keys the app names readable.
pub struct OwnerParts {
    pub(super) dev_read: Option<DevRead>,
    pub natives: Arc<Vec<NativeTarget>>,
    pub placement: Arc<PlacementGate>,
    pub storage_keys: &'static [&'static str],
}

pub fn host_owner<R: Runtime>(
    handle: &AppHandle<R>,
    suite: &Suite,
    app: &'static str,
    version: &str,
    opened: &'static Opened,
    parts: OwnerParts,
) -> Result<(), Box<dyn std::error::Error>> {
    let OwnerParts {
        dev_read,
        natives,
        placement,
        storage_keys,
    } = parts;
    let service = format!("control-{app}-owner");
    let gate_events = placement.clone();
    handle.listen(PLACEMENT_EVENT, move |event| {
        gate_events.on_event(event.payload());
    });
    let declared = created_window_labels(
        handle
            .config()
            .app
            .windows
            .iter()
            .map(|w| (w.label.as_str(), w.create)),
    );
    let default_label = declared_window_label(
        configured_window_label(opened.window_label.as_deref()).as_deref(),
        &declared,
    );
    let dev_read = admitted_read(dev_read, opened.tester.is_some());
    let orders = owner_orders().chain(dev_read.iter().map(|o| o.name));
    let allow = Allowlist::new().allow(QA_APP, orders);
    let door = OwnerDoor {
        dev_read,
        tester: opened.tester.as_ref(),
        token: opened.token.clone(),
        default_label,
        shots: suite.private_service_subdir(&service, "shots")?,
        shot_seq: AtomicU64::new(0),
        lease: Arc::new(InputLease::new(service.clone())),
        gate: Arc::new(EffectGate::allow_all()),
        viewport: ViewportCtx {
            placement,
            cfg: ViewportCfg::default(),
        },
        allow: allow.clone(),
        natives,
        storage_keys,
    };
    let svc = OwnerService {
        app,
        version: version.to_string(),
        handle: handle.clone(),
        owner: door,
    };
    let cfg = ServiceConfig::new(&service, &format!("control:{app}:owner"), 0, version, allow);
    let hosted = host(suite, cfg, Arc::new(svc))?;
    std::mem::forget(hosted);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        admitted, admitted_read, configured_window_label, created_window_labels,
        declared_window_label, effect_kind, readable_storage_key, DevRead, EffectKind,
        OWNER_METHODS,
    };
    use serde_json::json;

    #[test]
    fn the_service_refuses_an_order_without_this_runs_token() {
        let (run, other) = ("a".repeat(64), "b".repeat(64));
        for params in [json!({}), json!({ "rkAuth": other })] {
            assert_eq!(admitted(&run, &params).unwrap_err().code, "unauthorized");
        }
        let order = json!({ "x": 1, "rkAuth": run.clone() });
        assert_eq!(admitted(&run, &order).unwrap(), json!({"x": 1}));
    }

    const READABLE: &[&str] = &["settings.panel", "onboarding.done"];

    #[test]
    fn a_storage_order_may_read_a_key_the_app_names() {
        let params = json!({"key": "settings.panel"});
        let key = readable_storage_key(READABLE, &params).unwrap();
        assert_eq!(key, "settings.panel");
    }

    #[test]
    fn a_storage_order_for_a_key_the_app_did_not_name_is_not_allowed() {
        let e = readable_storage_key(READABLE, &json!({"key": "auth.token"})).unwrap_err();
        assert_eq!(e.code, "not_allowed");
        assert!(e.message.contains("auth.token"), "{}", e.message);
    }

    #[test]
    fn an_app_that_names_no_storage_key_reads_nothing() {
        let e = readable_storage_key(&[], &json!({"key": "settings.panel"})).unwrap_err();
        assert_eq!(e.code, "not_allowed");
    }

    #[test]
    fn a_storage_order_without_a_key_is_a_bad_request() {
        for params in [json!({}), json!({"key": ""}), json!({"key": 3})] {
            let e = readable_storage_key(READABLE, &params).unwrap_err();
            assert_eq!(e.code, "bad_request", "{params}");
        }
    }

    #[test]
    fn a_blank_window_label_counts_as_unset_and_the_name_is_trimmed() {
        assert_eq!(configured_window_label(Some(" b ")).as_deref(), Some("b"));
        assert_eq!(configured_window_label(Some("  ")), None);
        assert_eq!(configured_window_label(Some("")), None);
        assert_eq!(configured_window_label(None), None);
    }

    #[test]
    fn declared_window_is_the_label_when_nothing_names_one() {
        assert_eq!(declared_window_label(None, &["hub"]), "hub");
        assert_eq!(declared_window_label(None, &["hub", "main"]), "main");
        assert_eq!(declared_window_label(None, &["main", "hub"]), "main");
        assert_eq!(declared_window_label(None, &["hub", "settings"]), "hub");
        assert_eq!(declared_window_label(None, &[]), "main");
    }

    #[test]
    fn a_named_label_wins_over_the_declared_windows() {
        assert_eq!(declared_window_label(Some("tray"), &["hub"]), "tray");
        assert_eq!(
            declared_window_label(Some("tray"), &["main", "hub"]),
            "tray"
        );
        assert_eq!(declared_window_label(Some("tray"), &[]), "tray");
    }

    #[test]
    fn effectful_methods_are_classified() {
        for m in ["click", "move", "drag", "pointer", "wheel", "key", "type"] {
            assert_eq!(effect_kind(m), Some(EffectKind::Input), "{m}");
        }
        assert_eq!(effect_kind("wait"), Some(EffectKind::Script));
        assert_eq!(effect_kind("screenshot"), Some(EffectKind::Capture));
        assert_eq!(effect_kind("set_viewport"), Some(EffectKind::Command));
        assert_eq!(effect_kind("focus"), Some(EffectKind::Command));
        // a batch gates each step itself, so the batch is listed but is no effect of its own
        assert!(OWNER_METHODS.contains(&"batch"));
        assert_eq!(effect_kind("batch"), None);
        for m in ["health", "dom", "ax", "lease_status", "lease_acquire"] {
            assert_eq!(effect_kind(m), None, "{m}");
        }
    }

    #[test]
    fn declared_labels_leave_out_windows_the_config_does_not_create() {
        let declared = created_window_labels([
            ("main", false),
            ("hub", true),
            ("about", false),
            ("log", true),
        ]);
        assert_eq!(declared, ["hub", "log"]);
        // A config whose only `main` is not created binds the created window, not `main`.
        assert_eq!(declared_window_label(None, &declared), "hub");
        assert!(created_window_labels([("main", false)]).is_empty());
    }

    #[test]
    fn read_order_needs_dev_admission_and_cannot_replace_an_order() {
        let order = |name| {
            Some(DevRead {
                name,
                read: |_| None,
            })
        };
        assert!(admitted_read(None, true).is_none());
        assert!(admitted_read(order("observe"), false).is_none());
        assert!(admitted_read(order("health"), true).is_none());
        assert!(admitted_read(order("batch"), true).is_none());
        assert!(admitted_read(order("observe"), true).is_some());
    }
}
