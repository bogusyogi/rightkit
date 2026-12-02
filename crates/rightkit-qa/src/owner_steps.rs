//! The scenario steps on the owner door of `rightkit-control` (ADR-0005).
//!
//! `ui_launch` with `door = "owner"` (or `[ui] door = "owner"`) starts the installed app through
//! `RunningApp` and keeps it in `Ctx::owner`; the `ui_*` steps then go through `OwnerApp`
//! instead of the in-app control service. A step addresses one of two surfaces with `target`:
//! the app's webview (absent, or `"webview"`) or a native window the app declared with
//! `native_window` or `native_window_in` (`target = "<label>"`).
//!
//! * Webview: `selector` (CSS), `text` (the exact text of an element) or `role` (with `name`);
//!   the control resolves it in the page. Input goes through the control's pointer and key
//!   orders.
//! * Native window: `selector` is the element's AutomationId, `text` its exact name or value,
//!   `role` its UI Automation role (with `name`). Reads use the control's native `ax`; input uses
//!   its `native_input` order.
//!
//! A selector may end in attribute filters, `name[attr=value]`. On a webview they become CSS
//! attribute selectors (the value is quoted for you). On a native window `name` is the
//! AutomationId (empty for any) and `attr` is a `key=value` line of the element's UI Automation
//! HelpText; `name`, `role` and `value` answer when the HelpText has no such key.
//!
//! `ui_dom` and `ui_ax` return the same element shape on both surfaces: `id`, `text`, `visible`,
//! `box` (`x`, `y`, `width`, `height`), `attrs` and `state` (`checked`, `disabled`, `value`,
//! `open`, `focused`). The owner door has no order that runs script, so the script steps are
//! refused on it.
use crate::a11y;
use crate::check::parse_box;
use crate::control::{token, Mode, WINDOW_LABEL_ENV};
use crate::media;
use crate::owner::{
    AxReply, Button, ChordReply, ClickOpts, DomMatch, Locator, Modifier, NativeAction,
    NativeButton, NativePoint, OwnerApp, WaitSpec, WaitState, WaitTarget, USER_ACTIVE_PREFIX,
};
use crate::owner_launch::{installed_binary, OwnerLaunch, QuitReport, RunningApp};
use crate::scenario::{dur, ensure_capture_allowed, pb, pf, pf_or, ps, ps_opt, pv, Ctx};
use crate::util::{err, Error, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// An app started through the owner door, with what its stop is judged by.
pub struct OwnerRun {
    pub app: RunningApp,
    pub mode: Mode,
    pub focus: bool,
}

/// Steps that run script in the page. The owner door has no order for them.
const SCRIPT_KINDS: &[&str] = &[
    "ui_eval",
    "ui_wait_eval",
    "ui_contrast",
    "ui_focus_ring",
    "ui_batch",
    "ui_measure_paint",
    "ui_assert_pane",
    "ui_resolve_frame",
    "ui_eval_in_frame",
    "ui_auth_probe",
];

/// Whether a `ui_*` step kind is served on the owner door (or refused there with a reason).
pub fn handles(kind: &str) -> bool {
    SCRIPT_KINDS.contains(&kind)
        || matches!(
            kind,
            "ui_click"
                | "ui_move"
                | "ui_drag"
                | "ui_wheel"
                | "ui_key"
                | "ui_type"
                | "ui_dom"
                | "ui_ax"
                | "ui_assert_ax"
                | "ui_screenshot"
                | "ui_wait"
                | "ui_command"
                | "ui_timing"
        )
}

/// Which door a `ui_launch` uses: the step's `door`, else `[ui] door`.
pub fn door_is_owner(ctx: &Ctx, p: &Map<String, Value>) -> Result<bool> {
    let door = ps_opt(p, "door").unwrap_or_else(|| ctx.cfg.ui.door.clone());
    match door.as_str() {
        "owner" => Ok(true),
        "service" => Ok(false),
        other => err(format!("door must be `service` or `owner`, not `{other}`")),
    }
}

/// What the in-app control service cannot do: a step that needs the owner door.
pub fn refuse_without_owner(kind: &str, p: &Map<String, Value>) -> Result<()> {
    if matches!(kind, "ui_wait" | "ui_timing") {
        return err(format!("{kind} needs the owner door (door = \"owner\")"));
    }
    if let Some(label) = native_label(p) {
        return err(format!(
            "target `{label}` is a native window; it needs the owner door (door = \"owner\")"
        ));
    }
    let selects = matches!(kind, "ui_dom" | "ui_click" | "ui_move");
    if selects && (pv(p, "text").is_some() || pv(p, "role").is_some()) {
        return err(format!(
            "{kind} with `text` or `role` needs the owner door (door = \"owner\")"
        ));
    }
    Ok(())
}

/// Start the installed app through the owner door and keep it in `ctx.owner`. `env` is the
/// launch environment `ui_launch_env` built; the token file, the window label and the QA switches
/// are taken out of it, because the owner launch sets those itself.
pub fn launch(
    ctx: &mut Ctx,
    p: &Map<String, Value>,
    env: Vec<(String, String)>,
    mode: Mode,
    focus: bool,
) -> Result<Value> {
    let cfg = ctx.cfg;
    let binary = match (ps_opt(p, "binary"), ctx.ui_binary.clone()) {
        (Some(b), _) => cfg.app_root.join(b),
        (None, Some(b)) => b,
        (None, None) => installed_binary(cfg)?,
    };
    let named = token::named_for_launch(&ctx.ws.env, &env)?;
    let label = env
        .iter()
        .rev()
        .find(|(k, _)| k == WINDOW_LABEL_ENV)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let env: Vec<(String, String)> = env
        .into_iter()
        .filter(|(k, _)| k != token::ENV_AUTH_FILE && k != WINDOW_LABEL_ENV)
        .collect();
    let run_dir = ctx
        .ws
        .home
        .join(".rightkit-qa")
        .join(format!("owner-{:02}", ctx.step_no()));
    let mut spec = OwnerLaunch::new(&cfg.app, binary, run_dir)
        .hidden(mode == Mode::Hidden)
        .focus(focus)
        .env(env, cfg.ui.env_keys.clone());
    spec.product_dirs = cfg.installed_product_dirs();
    spec.window_label = label;
    spec.startup_timeout = Duration::from_secs(cfg.ui.startup_timeout_s.unwrap_or(90));
    if let Some(snapshot) = &cfg.snapshot {
        spec = spec.helpers(
            snapshot
                .process_names
                .iter()
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty()),
        );
    }
    if let Some(file) = named {
        spec = spec.token_file(file);
    }
    if let Some(selector) = ps_opt(p, "ready") {
        spec = spec.ready(Locator::css(css_of(&selector)));
    }
    let app = RunningApp::launch(spec, ctx.tracker)?;
    let health = app.health(None)?;
    let log = app.log_path().to_path_buf();
    let out = json!({
        "pid": app.pid(),
        "service": app.service(),
        "door": "owner",
        "focus": focus,
        "mode": format!("{mode:?}").to_lowercase(),
        "health": {
            "ok": true,
            "app": health.app,
            "version": health.version,
            "ownerSession": health.owner_session,
        },
        "log": log.to_string_lossy(),
    });
    ctx.owner = Some(OwnerRun { app, mode, focus });
    ctx.artifact("app.log", log);
    Ok(out)
}

/// Quit the app and judge the stop: the process and its endpoint gone, no helper process left,
/// and, for a hidden launch that did not ask for focus, the window never in front.
pub fn stop(run: OwnerRun) -> Result<(QuitReport, Vec<String>)> {
    let OwnerRun {
        mut app,
        mode,
        focus,
    } = run;
    let report = app.quit()?;
    let problems = stop_problems(mode, focus, &report);
    Ok((report, problems))
}

fn stop_problems(mode: Mode, focus: bool, r: &QuitReport) -> Vec<String> {
    let mut out = Vec::new();
    if !r.process_gone || !r.endpoint_closed {
        out.push(format!(
            "UI app pid {} not fully stopped (process_gone={}, endpoint_closed={})",
            r.pid, r.process_gone, r.endpoint_closed
        ));
    }
    if !r.helpers_running.is_empty() {
        out.push(format!(
            "helper processes still running after the app quit: {}",
            r.helpers_running.join(", ")
        ));
    }
    if mode == Mode::Hidden && !focus {
        match &r.focus {
            Some(f) if f.owned_never_frontmost => {}
            Some(f) => out.push(format!(
                "background proof failed: {} (states {:?}, owned frontmost pids {:?}, pid unreadable in {} sample(s))",
                f.owned_never_frontmost_failure.as_deref().unwrap_or("unknown"),
                f.frontmost_states,
                f.owned_frontmost_pids,
                f.frontmost_pid_unavailable_samples
            )),
            None => {
                out.push("background proof failed: no focus watch ran for a hidden launch".into())
            }
        }
    }
    out
}

/// The `ui_stop` step on the owner door.
pub fn ui_stop(run: OwnerRun) -> Result<Value> {
    let (r, problems) = stop(run)?;
    if !problems.is_empty() {
        return err(problems.join("; "));
    }
    let focus = r.focus.as_ref();
    let failure = focus.and_then(|f| f.owned_never_frontmost_failure.clone());
    Ok(json!({
        "pid": r.pid,
        "endpoint_closed": r.endpoint_closed,
        "process_gone": r.process_gone,
        "helpers_running": r.helpers_running,
        "frontmost_unchanged": focus.map(|f| f.frontmost_unchanged),
        "owned_never_frontmost": focus.map(|f| f.owned_never_frontmost),
        "owned_frontmost_pids": focus.map(|f| f.owned_frontmost_pids.clone()),
        "frontmost_pid_unavailable_samples": focus.map(|f| f.frontmost_pid_unavailable_samples),
        "owned_never_frontmost_failure": failure,
    }))
}

impl Ctx<'_> {
    /// The token file the owner-door launch was handed, for the journey receipt.
    pub fn owner_token_file(&self) -> Option<PathBuf> {
        self.owner
            .as_ref()
            .map(|r| r.app.token_file().to_path_buf())
    }

    /// Whether a token-less order to the running owner door was refused; `None` without one.
    pub fn owner_token_less_refused(&self) -> Option<bool> {
        self.owner
            .as_ref()
            .map(|r| r.app.probe_token_required().is_ok())
    }

    /// Save the failure capture of the app's webview to `path`.
    pub fn owner_failure_shot(&self, path: &Path) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|r| r.app.screenshot_to(path, None, None).is_ok())
    }
}

fn owner_of<'c>(ctx: &'c Ctx) -> Result<&'c OwnerApp> {
    ctx.owner.as_ref().map(|r| r.app.owner()).ok_or_else(|| {
        Error("no UI app launched through the owner door; add a ui_launch step first".into())
    })
}

/// Run one `ui_*` step on the owner door.
pub fn exec(ctx: &mut Ctx, kind: &str, p: &Map<String, Value>) -> Result<Value> {
    if SCRIPT_KINDS.contains(&kind) {
        return err(format!(
            "{kind} runs script in the page; the owner door has no order for that (use door = \"service\")"
        ));
    }
    if kind == "ui_screenshot" {
        return screenshot(ctx, p);
    }
    let app = owner_of(ctx)?;
    let window = ps_opt(p, "window");
    let window = window.as_deref();
    match kind {
        "ui_click" => click(app, p, window),
        "ui_move" => move_to(app, p, window),
        "ui_drag" => drag(app, p, window),
        "ui_wheel" => wheel(app, p, window),
        "ui_key" => key(app, p, window),
        "ui_type" => type_text(app, p, window),
        "ui_dom" => dom(app, p, window),
        "ui_ax" => ax(app, p, window),
        "ui_assert_ax" => {
            let q = a11y::AxQuery::from_params(p)?;
            a11y::ax_assert(&ax_elements(app, p, window)?, &q)
        }
        "ui_wait" => wait(app, p, window),
        "ui_command" => command(app, p, window),
        "ui_timing" => app.timing(window),
        other => err(format!("{other} is not a step of the owner door")),
    }
}

// ------------------------------------------------------------------ selectors

/// A selector split into its name and the `[key=value]` filters that end it.
struct Selector {
    name: String,
    filters: Vec<(String, String)>,
}

fn parse_selector(s: &str) -> Selector {
    for (i, c) in s.char_indices() {
        if c != '[' {
            continue;
        }
        if let Some(filters) = parse_filters(&s[i..]) {
            return Selector {
                name: s[..i].to_string(),
                filters,
            };
        }
    }
    Selector {
        name: s.to_string(),
        filters: Vec::new(),
    }
}

/// `[key=value][key="value"]...` and nothing else, or `None`. A key is letters, digits, `_`, `-`,
/// `.` and `:`, so a CSS operator (`^=`, `*=`, `~=`) is not a filter.
fn parse_filters(mut rest: &str) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    while !rest.is_empty() {
        let body = rest.strip_prefix('[')?;
        let eq = body.find('=')?;
        let key = &body[..eq];
        let first = key.chars().next()?;
        let key_ok = key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'));
        if !(first.is_ascii_alphabetic() || first == '_') || !key_ok {
            return None;
        }
        let after = &body[eq + 1..];
        let (value, tail) = match after.chars().next()? {
            quote @ ('"' | '\'') => {
                let inner = &after[1..];
                let end = inner.find(quote)?;
                (&inner[..end], inner[end + 1..].strip_prefix(']')?)
            }
            _ => {
                let end = after.find(']')?;
                (after[..end].trim(), &after[end + 1..])
            }
        };
        out.push((key.to_string(), value.to_string()));
        rest = tail;
    }
    (!out.is_empty()).then_some(out)
}

/// The CSS a webview selector means: its attribute filters as quoted attribute selectors, the
/// rest untouched. A selector with no filter is returned as written.
fn css_of(selector: &str) -> String {
    let sel = parse_selector(selector);
    if sel.filters.is_empty() {
        return selector.to_string();
    }
    let mut css = sel.name;
    for (key, value) in &sel.filters {
        let quoted = value.replace('\\', "\\\\").replace('"', "\\\"");
        css.push_str(&format!("[{key}=\"{quoted}\"]"));
    }
    css
}

/// What a step points at.
enum Pick {
    Selector(String),
    Text(String),
    Role(String, Option<String>),
}

impl Pick {
    fn describe(&self) -> String {
        match self {
            Pick::Selector(s) => format!("selector `{s}`"),
            Pick::Text(t) => format!("text `{t}`"),
            Pick::Role(r, Some(n)) => format!("role {r} named `{n}`"),
            Pick::Role(r, None) => format!("role {r}"),
        }
    }
}

fn pick_of(p: &Map<String, Value>) -> Result<Option<Pick>> {
    match (ps_opt(p, "selector"), ps_opt(p, "text"), ps_opt(p, "role")) {
        (None, None, None) => Ok(None),
        (Some(s), None, None) => Ok(Some(Pick::Selector(s))),
        (None, Some(t), None) => Ok(Some(Pick::Text(t))),
        (None, None, Some(r)) => Ok(Some(Pick::Role(r, ps_opt(p, "name")))),
        _ => err("name one of selector, text or role"),
    }
}

/// The element a `ui_key` or `ui_type` names: `selector` only, because `text` is what is typed.
fn selector_pick(p: &Map<String, Value>) -> Option<Pick> {
    ps_opt(p, "selector").map(Pick::Selector)
}

fn web_locator(pick: &Pick) -> Locator {
    match pick {
        Pick::Selector(s) => Locator::css(css_of(s)),
        Pick::Text(t) => Locator::text(t.clone()),
        Pick::Role(r, n) => Locator::role(r.clone(), n.as_deref()),
    }
}

/// The native window a step targets, or `None` for the webview.
fn native_label(p: &Map<String, Value>) -> Option<String> {
    ps_opt(p, "target")
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t != "webview")
}

// ------------------------------------------------------------------- elements

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The `key=value` lines of a UI Automation HelpText.
fn parse_help(help: &str) -> Map<String, Value> {
    let mut attrs = Map::new();
    for line in help.lines() {
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                attrs.insert(key.to_string(), json!(value.trim_end_matches('\r')));
            }
        }
    }
    attrs
}

fn flag(attrs: &Map<String, Value>, key: &str) -> Value {
    match attrs.get(key).and_then(Value::as_str) {
        Some("true") => json!(true),
        Some("false") => json!(false),
        _ => Value::Null,
    }
}

fn native_element(node: &Value, window_visible: bool) -> Value {
    let field = |k: &str| node.get(k).and_then(Value::as_str).unwrap_or_default();
    let (name, value) = (field("name"), node.get("value").and_then(Value::as_str));
    let attrs = parse_help(field("description"));
    let boxed = node.get("frame").and_then(parse_box);
    let enabled = !matches!(node.get("enabled"), Some(Value::Bool(false)));
    let visible = window_visible && boxed.is_some_and(|(_, _, w, h)| w > 0.0 && h > 0.0);
    let text = if name.is_empty() {
        value.unwrap_or_default()
    } else {
        name
    };
    json!({
        "id": field("identifier"),
        "node": node.get("id").cloned().unwrap_or(Value::Null),
        "role": field("role"),
        "name": name,
        "text": text,
        "value": value,
        "visible": visible,
        "enabled": enabled,
        "disabled": !enabled,
        "box": boxed.map(|(x, y, w, h)| json!({"x": x, "y": y, "width": w, "height": h})),
        "rect": boxed.map(|(x, y, w, h)| json!([x, y, w, h])),
        "state": {
            "checked": flag(&attrs, "checked"),
            "disabled": !enabled,
            "value": value,
            "open": Value::Null,
            "focused": flag(&attrs, "focused"),
        },
        "attrs": attrs,
        "truncated": false,
    })
}

fn flatten(node: &Value, window_visible: bool, out: &mut Vec<Value>) {
    out.push(native_element(node, window_visible));
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            flatten(child, window_visible, out);
        }
    }
}

/// The elements of a native window in document order.
fn native_elements(reply: &AxReply) -> Vec<Value> {
    let mut out = Vec::new();
    if !reply.tree.is_null() {
        flatten(&reply.tree, reply.visible.unwrap_or(false), &mut out);
    }
    out
}

fn web_dom_element(m: &DomMatch) -> Value {
    let mut element = json!({
        "id": m.attr("id").unwrap_or_default(),
        "text": m.text,
        "visible": m.visible,
        "box": m.bounds,
        "attrs": m.attrs,
        "state": {
            "checked": m.state.checked,
            "disabled": m.state.disabled,
            "value": m.state.value,
            "open": m.state.open,
            "focused": m.state.focused,
        },
        "truncated": m.truncated,
    });
    if !m.style.is_null() {
        element["style"] = m.style.clone();
    }
    element
}

fn web_ax_element(n: &Value) -> Value {
    let field = |k: &str| n.get(k).and_then(Value::as_str).unwrap_or_default();
    let rect: Vec<f64> = n
        .get("rect")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    let boxed = (rect.len() == 4).then(|| (rect[0], rect[1], rect[2], rect[3]));
    let visible = boxed.is_some_and(|(_, _, w, h)| w > 0.0 && h > 0.0);
    let disabled = matches!(n.get("disabled"), Some(Value::Bool(true)));
    let checked = n.get("checked").and_then(Value::as_bool);
    json!({
        "id": "",
        "role": field("role"),
        "name": field("name"),
        "text": field("name"),
        "value": Value::Null,
        "visible": visible,
        "enabled": !disabled,
        "disabled": disabled,
        "checked": checked,
        "box": boxed.map(|(x, y, w, h)| json!({"x": x, "y": y, "width": w, "height": h})),
        "rect": rect,
        "state": {
            "checked": checked,
            "disabled": disabled,
            "value": Value::Null,
            "open": Value::Null,
            "focused": Value::Null,
        },
        "attrs": {},
        "truncated": false,
    })
}

/// The value of `key` on an element: its attributes first, then `name`, `role`, `value`, `text`.
fn attr_of(el: &Value, key: &str) -> Option<String> {
    let own = el.get("attrs").and_then(|a| a.get(key));
    let builtin = matches!(key, "name" | "role" | "value" | "text");
    let found = match own {
        Some(v) => Some(v),
        None if builtin => el.get(key),
        None => None,
    };
    found.and_then(Value::as_str).map(str::to_string)
}

fn native_matches(el: &Value, pick: &Pick) -> bool {
    let field = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or_default();
    match pick {
        Pick::Text(t) => {
            let want = collapse(t);
            collapse(field("name")) == want || collapse(field("value")) == want
        }
        Pick::Role(role, name) => {
            field("role").eq_ignore_ascii_case(role.trim())
                && name
                    .as_deref()
                    .is_none_or(|n| collapse(field("name")) == collapse(n))
        }
        Pick::Selector(s) => {
            let sel = parse_selector(s);
            (sel.name.is_empty() || field("id") == sel.name)
                && sel
                    .filters
                    .iter()
                    .all(|(k, v)| attr_of(el, k).as_deref() == Some(v.as_str()))
        }
    }
}

/// Every element of the surface a step reads: the native window `label` names, or the webview.
fn ax_elements(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Vec<Value>> {
    let label = native_label(p);
    let reply = app.ax(label.as_deref(), window)?;
    Ok(match label {
        Some(_) => native_elements(&reply),
        None => reply.nodes.iter().map(web_ax_element).collect(),
    })
}

// ---------------------------------------------------------------------- reads

fn style_names(p: &Map<String, Value>) -> Result<Vec<String>> {
    let Some(v) = pv(p, "styles") else {
        return Ok(Vec::new());
    };
    v.as_array()
        .and_then(|list| {
            list.iter()
                .map(|n| n.as_str().map(String::from))
                .collect::<Option<Vec<String>>>()
        })
        .ok_or_else(|| Error("ui_dom `styles` must be a list of CSS property names".into()))
}

fn dom(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    let pick =
        pick_of(p)?.ok_or_else(|| Error("ui_dom needs `selector`, `text` or `role`".into()))?;
    let all = pb(p, "all");
    match native_label(p) {
        None => {
            let styles = style_names(p)?;
            let names: Vec<&str> = styles.iter().map(String::as_str).collect();
            let reply = app.dom_styled(&web_locator(&pick), all, &names, window)?;
            let elements: Vec<Value> = reply.matches.iter().map(web_dom_element).collect();
            Ok(json!({"target": "webview", "count": reply.count, "elements": elements}))
        }
        Some(label) => {
            if pv(p, "styles").is_some() {
                return err(
                    "ui_dom `styles` reads the webview's computed style; a native window has none",
                );
            }
            let reply = app.ax(Some(&label), None)?;
            let hits: Vec<Value> = native_elements(&reply)
                .into_iter()
                .filter(|e| native_matches(e, &pick))
                .collect();
            let count = hits.len();
            let shown = if all { count } else { 1 };
            let elements: Vec<Value> = hits.into_iter().take(shown).collect();
            Ok(json!({"target": label, "count": count, "elements": elements}))
        }
    }
}

fn ax(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    let label = native_label(p);
    let reply = app.ax(label.as_deref(), window)?;
    let elements: Vec<Value> = match label {
        Some(_) => native_elements(&reply),
        None => reply.nodes.iter().map(web_ax_element).collect(),
    };
    Ok(json!({
        "target": reply.target.clone().unwrap_or_else(|| "webview".into()),
        "visible": reply.visible,
        "frame": reply.frame,
        "truncated": reply.truncated,
        "count": elements.len(),
        "elements": elements,
        "nodes": elements,
    }))
}

fn wait_state(s: &str) -> Result<WaitState> {
    Ok(match s {
        "present" => WaitState::Present,
        "absent" => WaitState::Absent,
        "visible" => WaitState::Visible,
        "hidden" => WaitState::Hidden,
        "checked" => WaitState::Checked,
        "enabled" => WaitState::Enabled,
        "open" => WaitState::Open,
        "value" => WaitState::Value,
        "text" => WaitState::Text,
        "attribute" => WaitState::Attribute,
        other => return err(format!("unknown wait state `{other}`")),
    })
}

/// Wait in the page for an element to reach a state: `selector`, `text` or `role`; `state`
/// (default `present`); `equals`, `attribute` (the name, for `state = "attribute"`), `non_empty`,
/// `timeout_s` (default 10), `poll_ms`, `finish_animations`. A native window has no wait order:
/// poll it with `until_timeout_s` on a `ui_dom`.
fn wait(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    if native_label(p).is_some() {
        return err("ui_wait is for the webview; poll a native window with until_timeout_s");
    }
    let pick =
        pick_of(p)?.ok_or_else(|| Error("ui_wait needs `selector`, `text` or `role`".into()))?;
    let state = wait_state(&ps_opt(p, "state").unwrap_or_else(|| "present".into()))?;
    let mut spec = WaitSpec::new(WaitTarget::One(web_locator(&pick)), state).timeout(dur(
        p,
        "timeout_s",
        10.0,
    ));
    spec.equals = pv(p, "equals").cloned();
    spec.name = ps_opt(p, "attribute");
    spec.non_empty = pb(p, "non_empty");
    if let Some(ms) = pv(p, "poll_ms").and_then(Value::as_u64) {
        spec = spec.interval(Duration::from_millis(ms));
    }
    if pb(p, "finish_animations") {
        spec = spec.finishing_hidden_animations();
    }
    let reply = app.wait_for(&spec, window)?;
    Ok(json!({"matched": true, "which": reply.which, "elapsed_ms": reply.elapsed_ms}))
}

fn screenshot(ctx: &mut Ctx, p: &Map<String, Value>) -> Result<Value> {
    ensure_capture_allowed(ctx.kind, &ctx.scenario, "ui_screenshot")?;
    let name = ps_opt(p, "name").unwrap_or_else(|| format!("shot-{:02}", ctx.step_no()));
    let path = ctx.log_dir.join(format!("{name}.png"));
    let label = native_label(p);
    let listed = pv(p, "mask").and_then(Value::as_array);
    let mask: Vec<&str> = listed
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let window = ps_opt(p, "window");
    let png = owner_of(ctx)?.screenshot(label.as_deref(), &mask, window.as_deref())?;
    let size = media::png_size_bytes(&png, &path)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, &png)?;
    if pv(p, "evidence").and_then(Value::as_bool) != Some(false) {
        ctx.artifact(&format!("{name}.png"), path.clone());
    }
    Ok(json!({"path": path.to_string_lossy(), "size": size, "target": label}))
}

// ---------------------------------------------------------------------- input

fn click_opts(p: &Map<String, Value>) -> Result<ClickOpts> {
    let button = match ps_opt(p, "button").as_deref() {
        None | Some("left") => Button::Left,
        Some("right") => Button::Right,
        Some(other) => return err(format!("button must be `left` or `right`, not `{other}`")),
    };
    let mut modifiers = Vec::new();
    let listed = pv(p, "modifiers").and_then(Value::as_array);
    for m in listed.into_iter().flatten() {
        modifiers.push(match m.as_str() {
            Some("shift") => Modifier::Shift,
            Some("cmd") => Modifier::Cmd,
            Some("alt") => Modifier::Alt,
            Some("ctrl") => Modifier::Ctrl,
            _ => return err(format!("modifier must be shift, cmd, alt or ctrl, not {m}")),
        });
    }
    Ok(ClickOpts {
        button,
        count: pf_or(p, "count", 1.0) as u32,
        modifiers,
    })
}

fn no_index(p: &Map<String, Value>) -> Result<()> {
    if pv(p, "index").is_some() {
        return err("`index` is for native windows; narrow the webview selector");
    }
    Ok(())
}

fn index_of(p: &Map<String, Value>) -> Result<Option<usize>> {
    let Some(v) = pv(p, "index") else {
        return Ok(None);
    };
    match v.as_u64() {
        Some(n) => Ok(Some(n as usize)),
        None => err(format!("`index` must be a whole number, got {v}")),
    }
}

/// The one element of `hits` a step means: the only one, or the `index`-th.
fn choose<'a>(
    hits: &[&'a Value],
    index: Option<usize>,
    pick: &Pick,
    label: &str,
) -> Result<&'a Value> {
    let what = pick.describe();
    if hits.is_empty() {
        return err(format!(
            "{what} matched no element of native window `{label}`"
        ));
    }
    match index {
        Some(i) => match hits.get(i) {
            Some(el) => Ok(*el),
            None => err(format!(
                "index {i} is past the {} matches of {what}",
                hits.len()
            )),
        },
        None if hits.len() == 1 => Ok(hits[0]),
        None => err(format!(
            "{what} matched {} elements of native window `{label}`; add `index` or narrow it",
            hits.len()
        )),
    }
}

/// The centre of the one element a webview step points at, or its `x` and `y`.
fn web_point(
    app: &OwnerApp,
    p: &Map<String, Value>,
    window: Option<&str>,
    fallback: Option<(f64, f64)>,
) -> Result<(f64, f64)> {
    no_index(p)?;
    match pick_of(p)? {
        Some(pick) => {
            let found = app.dom_one(&web_locator(&pick), window)?;
            found
                .center()
                .ok_or_else(|| Error(format!("{} has no visible box", pick.describe())))
        }
        None => match fallback {
            Some((dx, dy)) => Ok((pf_or(p, "x", dx), pf_or(p, "y", dy))),
            None => Ok((pf(p, "x")?, pf(p, "y")?)),
        },
    }
}

/// What a native input step points at: the element named by `pick` (or `x` and `y`) and the
/// target to send. A plain AutomationId that names one element is sent as that id; anything else
/// (an attribute filter, a text, a role, an `index`) is resolved here and sent as the centre of
/// the element's box, in the screen coordinates the `ax` reply gives.
fn native_target(
    app: &OwnerApp,
    label: &str,
    p: &Map<String, Value>,
    pick: Option<Pick>,
) -> Result<(Option<NativePoint>, Value)> {
    let index = index_of(p)?;
    let Some(pick) = pick else {
        return match (pv(p, "x"), pv(p, "y")) {
            (None, None) => Ok((None, Value::Null)),
            _ => {
                let (x, y) = (pf(p, "x")?, pf(p, "y")?);
                Ok((Some(NativePoint::At(x, y)), json!({"x": x, "y": y})))
            }
        };
    };
    let reply = app.ax(Some(label), None)?;
    let elements = native_elements(&reply);
    let hits: Vec<&Value> = elements
        .iter()
        .filter(|e| native_matches(e, &pick))
        .collect();
    let el = choose(&hits, index, &pick, label)?;
    let id = el.get("id").and_then(Value::as_str).unwrap_or_default();
    let plain = matches!(&pick, Pick::Selector(s) if parse_selector(s).filters.is_empty());
    if plain && index.is_none() && !id.is_empty() {
        return Ok((Some(NativePoint::Id(id.to_string())), el.clone()));
    }
    let (x, y, w, h) = el
        .get("box")
        .and_then(parse_box)
        .filter(|(_, _, w, h)| *w > 0.0 && *h > 0.0)
        .ok_or_else(|| Error(format!("{} has no box on screen", pick.describe())))?;
    Ok((Some(NativePoint::At(x + w / 2.0, y + h / 2.0)), el.clone()))
}

fn native_input(
    app: &OwnerApp,
    label: &str,
    action: NativeAction,
    p: &Map<String, Value>,
    pick: Option<Pick>,
    text: Option<&str>,
    key: Option<&str>,
) -> Result<Value> {
    let (target, element) = native_target(app, label, p, pick)?;
    let reply = app.native_input(label, action, target.as_ref(), text, key)?;
    Ok(json!({"ok": true, "target": label, "element": element, "reply": reply}))
}

/// A click with a chosen button, or any click sent as system input (`requires_idle = true`, for a
/// target behind a low-level mouse hook). When the user is active nothing is sent and the step is
/// skipped, never passed: the error starts with [`USER_ACTIVE_PREFIX`].
fn native_click(
    app: &OwnerApp,
    label: &str,
    p: &Map<String, Value>,
    pick: Option<Pick>,
    button: NativeButton,
    system: bool,
) -> Result<Value> {
    let (target, element) = native_target(app, label, p, pick)?;
    let Some(target) = target else {
        return err("a native click needs `selector`, `text`, `role`, or `x` and `y`");
    };
    match app.native_click(label, &target, button, system)? {
        ChordReply::Sent(reply) => {
            Ok(json!({"ok": true, "target": label, "element": element, "reply": reply}))
        }
        ChordReply::UserActive { idle_ms, reason } => err(format!(
            "{USER_ACTIVE_PREFIX} ({reason}, idle {idle_ms} ms): {} click on {label} was not sent; the journey is not proven",
            button.as_str()
        )),
    }
}

fn click(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    if let Some(label) = native_label(p) {
        let button = match ps_opt(p, "button").as_deref() {
            None | Some("left") => NativeButton::Left,
            Some("middle") => NativeButton::Middle,
            Some("right") => NativeButton::Right,
            Some(other) => {
                return err(format!(
                    "button must be `left`, `middle` or `right`, not `{other}`"
                ));
            }
        };
        if pf_or(p, "count", 1.0) != 1.0 || pv(p, "modifiers").is_some() {
            return err("a native click is one click of one button: no count or modifiers");
        }
        let system = pv(p, "requires_idle").and_then(Value::as_bool) == Some(true);
        let pick = pick_of(p)?;
        if pick.is_none() && pv(p, "x").is_none() {
            return err("a native click needs `selector`, `text`, `role`, or `x` and `y`");
        }
        if button == NativeButton::Left && !system {
            return native_input(app, &label, NativeAction::Click, p, pick, None, None);
        }
        return native_click(app, &label, p, pick, button, system);
    }
    no_index(p)?;
    let opts = click_opts(p)?;
    match pick_of(p)? {
        Some(pick) => {
            app.click(&web_locator(&pick), &opts, window)?;
            Ok(json!({"ok": true, "target": "webview", "locator": pick.describe()}))
        }
        None => {
            let (x, y) = (pf(p, "x")?, pf(p, "y")?);
            app.click_at(x, y, &opts, window)?;
            Ok(json!({"ok": true, "target": "webview", "x": x, "y": y}))
        }
    }
}

fn move_to(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    if let Some(label) = native_label(p) {
        let pick = pick_of(p)?;
        if pick.is_none() && pv(p, "x").is_none() {
            return err("a native move needs `selector`, `text`, `role`, or `x` and `y`");
        }
        return native_input(app, &label, NativeAction::Move, p, pick, None, None);
    }
    let (x, y) = web_point(app, p, window, None)?;
    app.move_to(x, y, window)?;
    Ok(json!({"ok": true, "target": "webview", "x": x, "y": y}))
}

fn drag(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    if native_label(p).is_some() {
        return err("ui_drag drives the webview; a native window takes click, move, key and type");
    }
    let end = |key: &str, x: &str, y: &str| -> Result<(f64, f64)> {
        match ps_opt(p, key) {
            Some(selector) => {
                let found = app.dom_one(&Locator::css(css_of(&selector)), window)?;
                found
                    .center()
                    .ok_or_else(|| Error(format!("`{selector}` has no visible box")))
            }
            None => Ok((pf(p, x)?, pf(p, y)?)),
        }
    };
    let from = end("from_selector", "x1", "y1")?;
    let to = end("to_selector", "x2", "y2")?;
    app.drag(from, to, pf_or(p, "steps", 12.0) as u32, window)?;
    Ok(json!({"from": [from.0, from.1], "to": [to.0, to.1]}))
}

fn wheel(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    if native_label(p).is_some() {
        return err("ui_wheel drives the webview; a native window takes click, move, key and type");
    }
    let (x, y) = web_point(app, p, window, Some((100.0, 100.0)))?;
    app.wheel(x, y, pf_or(p, "dx", 0.0), pf_or(p, "dy", 0.0), window)?;
    Ok(json!({"ok": true, "target": "webview", "x": x, "y": y}))
}

/// A `ui_key` chord on a native window: real system input, sent by the control only while the
/// user is idle. When the user is active nothing is sent and the step is skipped, never passed:
/// the error starts with [`USER_ACTIVE_PREFIX`] and the journey stays not proven.
fn chord(app: &OwnerApp, label: &str, spec: &str, p: &Map<String, Value>) -> Result<Value> {
    if pv(p, "requires_idle").and_then(Value::as_bool) == Some(false) {
        return err("a native chord is system input and always runs with requires_idle = true");
    }
    if pv(p, "selector").is_some() {
        return err("a native chord goes to the system, not to an element: leave `selector` out");
    }
    match app.native_chord(label, spec)? {
        ChordReply::Sent(reply) => Ok(json!({"ok": true, "target": label, "reply": reply})),
        ChordReply::UserActive { idle_ms, reason } => err(format!(
            "{USER_ACTIVE_PREFIX} ({reason}, idle {idle_ms} ms): chord {spec} on {label} was not sent; the journey is not proven"
        )),
    }
}

fn key(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    let spec = ps(p, "key")?;
    match native_label(p) {
        Some(label) if spec.trim().chars().count() > 1 && spec.contains('+') => {
            chord(app, &label, &spec, p)
        }
        Some(label) => {
            let pick = selector_pick(p);
            let key = Some(spec.as_str());
            native_input(app, &label, NativeAction::Key, p, pick, None, key)
        }
        None => {
            app.key(&spec, window)?;
            Ok(json!({"ok": true, "target": "webview"}))
        }
    }
}

fn type_text(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    let text = ps(p, "text")?;
    match native_label(p) {
        Some(label) => {
            let pick = selector_pick(p);
            let typed = Some(text.as_str());
            native_input(app, &label, NativeAction::Type, p, pick, typed, None)
        }
        None => {
            if pv(p, "selector").is_some() {
                return err(
                    "ui_type types into the focused element of the webview; click it first",
                );
            }
            app.type_text(&text, window)?;
            Ok(json!({"ok": true, "target": "webview"}))
        }
    }
}

/// `ui_command` on the owner door: the two product orders the owner door has itself,
/// `set_viewport` (`args = { width, height }`) and `focus`. Any other product command goes to the
/// public door (`right-ctl`), which a scenario does not drive.
fn command(app: &OwnerApp, p: &Map<String, Value>, window: Option<&str>) -> Result<Value> {
    let name = ps(p, "name")?;
    match name.as_str() {
        "set_viewport" => {
            let args = pv(p, "args").cloned().unwrap_or(Value::Null);
            let side = |k: &str| {
                args.get(k)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| Error(format!("set_viewport needs args.{k}, a whole number")))
            };
            let (width, height) = app.set_viewport(side("width")?, side("height")?, window)?;
            Ok(json!({"innerWidth": width, "innerHeight": height}))
        }
        "focus" => app.focus(window),
        other => err(format!(
            "ui_command `{other}`: the owner door has only set_viewport and focus; product commands belong to the public door"
        )),
    }
}
