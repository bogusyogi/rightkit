use super::file_drop;
use super::input::{
    key_char, keys_settled, mouse_settled, pace_ms, pointer_button, pointer_flags, pointer_phase,
    Button, Elapsed, KeyEv, Mouse, MouseEv,
};
use super::native;
use super::page::Page;
use super::position::{self, Area, PositionWindow};
use super::probe::{self, MAX_WAIT_MS, SECRET_SELECTORS};
use super::viewport::{self, PlacementGate, ViewportCfg, ViewportWindow};
use rightkit_automation::json::base64_encode;
use rightkit_automation::keys::appkit as keys;
use rightkit_daemon::ServiceError;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::Duration;
use tauri::{Manager, Runtime};

#[derive(Clone)]
pub struct ViewportCtx {
    pub placement: Arc<PlacementGate>,
    pub cfg: ViewportCfg,
}

pub enum Out {
    Json(Value),
    Png(Vec<u8>, u64),
}

pub fn png_reply(png: &[u8], masked: u64) -> Value {
    json!({
        "ok": true,
        "bytes": png.len(),
        "masked": masked,
        "encoding": "base64",
        "data": base64_encode(png),
    })
}

// Internal order errors are boxed: ServiceError is large (clippy result_large_err); the owner
// door's Handler::call unboxes them.
fn failed(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("control_error", message))
}

#[cfg(target_os = "macos")]
fn refused((code, message): super::mac_chord::Refusal) -> Box<ServiceError> {
    Box::new(ServiceError::new(code, message))
}

fn bad(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("bad_request", message))
}

fn ok() -> Result<Out, Box<ServiceError>> {
    Ok(Out::Json(json!({"ok": true})))
}

struct NativeWindow<'a, R: Runtime>(&'a Page<R>);

impl<R: Runtime> ViewportWindow for NativeWindow<'_, R> {
    fn apply(&self, width: u32, height: u32) -> Result<(), String> {
        native::apply_viewport(self.0, width, height)
    }
    fn read(&self, timeout: Duration) -> Result<(f64, f64), String> {
        native::read_viewport(self.0, timeout)
    }
    fn requires_exact_size(&self) -> Result<bool, String> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            native::requires_exact_size(self.0)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Ok(false)
        }
    }
}

impl<R: Runtime> PositionWindow for NativeWindow<'_, R> {
    fn blocked(&self) -> Result<Option<&'static str>, String> {
        let win = self.0;
        Ok(if win.is_fullscreen().map_err(|e| e.to_string())? {
            Some("fullscreen")
        } else if win.is_maximized().map_err(|e| e.to_string())? {
            Some("maximised")
        } else if win.is_minimized().map_err(|e| e.to_string())? {
            Some("minimised")
        } else {
            None
        })
    }
    fn monitors(&self) -> Result<Vec<Area>, String> {
        let monitors = self.0.available_monitors().map_err(|e| e.to_string())?;
        Ok(monitors
            .iter()
            .map(|m| {
                let (scale, area) = (m.scale_factor(), m.work_area());
                Area {
                    x: f64::from(area.position.x) / scale,
                    y: f64::from(area.position.y) / scale,
                    width: f64::from(area.size.width) / scale,
                    height: f64::from(area.size.height) / scale,
                    scale,
                }
            })
            .collect())
    }
    fn width(&self) -> Result<f64, String> {
        let scale = self.0.scale_factor().map_err(|e| e.to_string())?;
        let size = self.0.outer_size().map_err(|e| e.to_string())?;
        Ok(f64::from(size.width) / scale)
    }
    fn apply(&self, x: f64, y: f64, scale: f64) -> Result<(), String> {
        // Windows places in physical pixels of the target monitor; elsewhere the window system
        // takes logical points, and a physical value would be scaled by the monitor being left.
        #[cfg(windows)]
        let to = tauri::Position::Physical(tauri::PhysicalPosition::new(
            (x * scale).round() as i32,
            (y * scale).round() as i32,
        ));
        #[cfg(not(windows))]
        let to = {
            let _ = scale;
            tauri::Position::Logical(tauri::LogicalPosition::new(x, y))
        };
        self.0.set_position(to).map_err(|e| e.to_string())
    }
    fn read(&self) -> Result<(f64, f64), String> {
        let scale = self.0.scale_factor().map_err(|e| e.to_string())?;
        let at = self.0.outer_position().map_err(|e| e.to_string())?;
        Ok((f64::from(at.x) / scale, f64::from(at.y) / scale))
    }
}

/// CDP puts a drop straight into the page. A window whose drops go to Tauri's own handler would
/// never see one that way, so only a window declared with `dragDropEnabled: false` takes it.
fn drop_order<R: Runtime>(
    win: &Page<R>,
    params: &Value,
    label: &str,
) -> Result<Out, Box<ServiceError>> {
    let path = file_drop::dropped_file(params).map_err(bad)?;
    let dom_drops = win
        .config()
        .app
        .windows
        .iter()
        .any(|w| w.label == label && !w.drag_drop_enabled);
    if !dom_drops {
        return Err(bad(format!(
            "drop_file needs window '{label}' declared with dragDropEnabled false"
        )));
    }
    let at = |k: &str| {
        params
            .get(k)
            .and_then(Value::as_f64)
            .ok_or_else(|| bad(format!("missing number '{k}'")))
    };
    let (x, y) = (at("x")?, at("y")?);
    #[cfg(windows)]
    {
        native::drop_file(win, &path, x, y).map_err(failed)?;
        ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (path, x, y);
        Err(failed(
            "drop_file is only implemented on Windows: macOS and Linux have no engine drag input",
        ))
    }
}

pub fn viewport_size(params: &Value) -> Result<(u32, u32), String> {
    let dimension = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_u64)
            .filter(|n| (1..=16384).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| format!("'{key}' must be an integer in 1..=16384 CSS pixels"))
    };
    Ok((dimension("width")?, dimension("height")?))
}

fn bounded_ms(params: &Value, key: &str, default: u64, min: u64, max: u64) -> Result<u64, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| (min..=max).contains(n))
            .ok_or_else(|| format!("'{key}' must be an integer in {min}..={max}")),
    }
}

pub fn locator_of(params: &Value) -> Option<Value> {
    let mut m = Map::new();
    for key in ["selector", "role", "text"] {
        if let Some(v) = params.get(key).filter(|v| !v.is_null()) {
            m.insert(key.into(), v.clone());
        }
    }
    (!m.is_empty()).then_some(Value::Object(m))
}

pub fn resolve_click<R: Runtime>(
    win: &Page<R>,
    params: &Value,
    wait: Duration,
) -> Result<Value, Box<ServiceError>> {
    let Some(locator) = locator_of(params) else {
        return Ok(params.clone());
    };
    if params.get("x").is_some() || params.get("y").is_some() {
        return Err(bad(
            "click takes x and y, or a selector, role or text, not both",
        ));
    }
    let request = json!({"op": "locate", "locator": locator});
    let reply = probe::run_within(win, request, wait)?;
    match reply["count"].as_u64().unwrap_or(0) {
        0 => {
            return Err(Box::new(ServiceError::new(
                "no_match",
                "nothing matches the locator",
            )))
        }
        1 => {}
        n => {
            return Err(Box::new(ServiceError::new(
                "ambiguous",
                format!("{n} elements match the locator; a click needs exactly one"),
            )))
        }
    }
    let (cx, cy) = (
        reply["center"]["x"].as_f64().unwrap_or(f64::NAN),
        reply["center"]["y"].as_f64().unwrap_or(f64::NAN),
    );
    let (vw, vh) = (
        reply["viewport"]["width"].as_f64().unwrap_or(0.0),
        reply["viewport"]["height"].as_f64().unwrap_or(0.0),
    );
    let inside = cx.is_finite() && cy.is_finite() && cx >= 0.0 && cy >= 0.0 && cx < vw && cy < vh;
    if reply["visible"] != json!(true) || !inside {
        return Err(Box::new(ServiceError::new(
            "not_visible",
            "the single match has no visible centre inside the viewport",
        )));
    }
    let mut resolved = params.clone();
    resolved["x"] = json!(cx);
    resolved["y"] = json!(cy);
    Ok(resolved)
}

const WAIT_STATES: &[&str] = &[
    "present",
    "absent",
    "visible",
    "hidden",
    "checked",
    "enabled",
    "open",
    "value",
    "text",
    "attribute",
];

fn wait_order<R: Runtime>(win: &Page<R>, params: &Value) -> Result<Out, Box<ServiceError>> {
    let state = params
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("present");
    if !WAIT_STATES.contains(&state) {
        return Err(bad(format!("unknown wait state '{state}'")));
    }
    let timeout = bounded_ms(params, "timeoutMs", 10_000, 1, MAX_WAIT_MS).map_err(bad)?;
    let interval = bounded_ms(params, "intervalMs", 20, 1, 5_000).map_err(bad)?;
    let mut request = Map::new();
    request.insert("state".into(), json!(state));
    request.insert("intervalMs".into(), json!(interval));
    request.insert(
        "finishAnimations".into(),
        json!(
            params
                .get("finishHiddenAnimations")
                .and_then(Value::as_bool)
                == Some(true)
        ),
    );
    if let Some(frame) = frame_of(params)? {
        request.insert("frame".into(), frame);
    }
    for key in ["equals", "name", "nonEmpty"] {
        if let Some(v) = params.get(key) {
            request.insert(key.into(), v.clone());
        }
    }
    match (params.get("anyOf"), locator_of(params)) {
        (Some(any), None) if any.is_array() => {
            request.insert("anyOf".into(), any.clone());
        }
        (None, Some(locator)) => {
            request.insert("locator".into(), locator);
        }
        _ => {
            return Err(bad(
                "wait takes one of selector, role, text or anyOf (a list of locators)",
            ))
        }
    }
    Ok(Out::Json(probe::wait(
        win,
        Value::Object(request),
        timeout,
    )?))
}

const STYLE_PROPERTIES: &[&str] = &[
    "outline-style",
    "outline-width",
    "outline-color",
    "color",
    "background-color",
    "box-shadow",
    "opacity",
    "visibility",
    "display",
    "font-size",
    "line-height",
    "transition-duration",
];

fn style_request(params: &Value) -> Result<Option<Vec<String>>, Box<ServiceError>> {
    let Some(styles) = params.get("styles").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let list = styles
        .as_array()
        .ok_or_else(|| bad("'styles' must be a list of CSS property names"))?;
    let mut names = Vec::with_capacity(list.len());
    for item in list {
        let name = item
            .as_str()
            .filter(|n| STYLE_PROPERTIES.contains(n))
            .ok_or_else(|| {
                bad(format!(
                    "'styles' takes only: {}",
                    STYLE_PROPERTIES.join(", ")
                ))
            })?;
        names.push(name.to_string());
    }
    Ok(Some(names))
}

/// The selector of the frame whose document the locators search; absent, they search the page.
fn frame_of(params: &Value) -> Result<Option<Value>, Box<ServiceError>> {
    match params.get("frame") {
        None | Some(Value::Null) => Ok(None),
        Some(frame) if frame.is_string() => Ok(Some(frame.clone())),
        Some(_) => Err(bad("'frame' must be the CSS selector of a frame")),
    }
}

fn caret_order<R: Runtime>(win: &Page<R>, params: &Value) -> Result<Out, Box<ServiceError>> {
    let locator =
        locator_of(params).ok_or_else(|| bad("caret takes one of selector, role or text"))?;
    let mut request = json!({"op": "caret", "locator": locator});
    if let Some(frame) = frame_of(params)? {
        request["frame"] = frame;
    }
    Ok(Out::Json(probe::run(win, request)?))
}

fn dom_order<R: Runtime>(win: &Page<R>, params: &Value) -> Result<Out, Box<ServiceError>> {
    let locator =
        locator_of(params).ok_or_else(|| bad("dom takes one of selector, role or text"))?;
    let all = params.get("all").and_then(Value::as_bool) == Some(true);
    let mut request = json!({"op": "dom", "locator": locator, "all": all});
    if let Some(frame) = frame_of(params)? {
        request["frame"] = frame;
    }
    if let Some(styles) = style_request(params)? {
        request["styles"] = json!(styles);
    }
    let mut reply = probe::run(win, request)?;
    probe::cap_matches(&mut reply);
    Ok(Out::Json(reply))
}

pub fn webview_ax<R: Runtime>(win: &Page<R>) -> Result<Value, Box<ServiceError>> {
    let mut reply = probe::run(win, json!({"op": "ax"}))?;
    reply["target"] = json!("webview");
    reply["visible"] = json!(win.is_visible().unwrap_or(false));
    reply["frame"] = match (win.outer_position(), win.outer_size()) {
        (Ok(p), Ok(s)) => json!({"x": p.x, "y": p.y, "width": s.width, "height": s.height}),
        _ => Value::Null,
    };
    Ok(reply)
}

fn screenshot_order<R: Runtime>(win: &Page<R>, params: &Value) -> Result<Out, Box<ServiceError>> {
    let extra: Vec<String> = params
        .get("mask")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let selectors = [SECRET_SELECTORS.to_string()]
        .into_iter()
        .chain(extra)
        .collect::<Vec<_>>()
        .join(",");
    let hide = probe::script(json!({"op": "mask_hide", "selectors": selectors}));
    let restore = probe::script(json!({"op": "mask_restore"}));
    let (png, masked) = native::screenshot_masked(win, &hide, &restore).map_err(failed)?;
    Ok(Out::Png(png, masked))
}

/// Keycode, modifier flags and characters of a `key` order.
fn key_press(spec: &str) -> Option<(u16, u64, String)> {
    let (code, flags) = keys::chord(spec)?;
    let last = match spec.rsplit('+').next().unwrap_or("") {
        "" => "+",
        l => l,
    };
    let mut ch = if flags & (keys::FLAG_CMD | keys::FLAG_CTRL) == 0 {
        key_char(last)
    } else {
        String::new()
    };
    if ch.is_empty() {
        if let Some(c) = keys::named_char(last) {
            ch = c.to_string();
        } else if last.chars().count() == 1 {
            ch = last.to_string();
        }
    }
    // macOS: navigation and F-keys are AppKit function characters plus the
    // Function (and, for arrows, NumericPad) flag, with or without modifiers.
    #[cfg(target_os = "macos")]
    let (flags, ch) = match keys::function_char(last) {
        Some((c, extra)) => (flags | extra, c.to_string()),
        None => (flags, ch),
    };
    Some((code, flags, ch))
}

pub fn route<R: Runtime>(
    method: &str,
    params: &Value,
    win: &Page<R>,
    label: &str,
    vp: &ViewportCtx,
    elapsed: Elapsed,
) -> Result<Out, Box<ServiceError>> {
    let num = |k: &str| {
        params
            .get(k)
            .and_then(Value::as_f64)
            .ok_or_else(|| failed(format!("missing number '{k}'")))
    };
    let opt_num = |k: &str| params.get(k).and_then(Value::as_f64);
    let pace = || pace_ms(params).map_err(failed);
    let flags = || pointer_flags(params).map_err(failed);
    let button = || pointer_button(params).map_err(failed);
    #[cfg(windows)]
    if matches!(
        method,
        "click" | "pointer" | "drag" | "wheel" | "key" | "type" | "drop_file"
    ) {
        probe::await_first_paint(win)?;
    }
    match method {
        "set_viewport" => {
            let (width, height) = viewport_size(params).map_err(failed)?;
            let mut cfg = vp.cfg;
            if let Some(ms) = params.get("settleMs") {
                let ms = ms
                    .as_u64()
                    .filter(|n| (1..=viewport::MAX_SETTLE.as_millis() as u64).contains(n))
                    .ok_or_else(|| failed("'settleMs' must be an integer in 1..=10000"))?;
                cfg.settle = Duration::from_millis(ms);
            }
            let outcome = viewport::set_viewport(
                &NativeWindow(win),
                &vp.placement,
                label,
                width,
                height,
                &cfg,
            )
            .map_err(failed)?;
            Ok(Out::Json(outcome.to_json()))
        }
        "set_position" => {
            let (x, y) = position::position_of(params).map_err(failed)?;
            let outcome =
                position::set_position(&NativeWindow(win), &vp.placement, label, x, y, &vp.cfg)
                    .map_err(failed)?;
            Ok(Out::Json(outcome.to_json()))
        }
        "drop_file" => drop_order(win, params, label),
        "focus" => {
            let how = native::focus_window(win).map_err(failed)?;
            Ok(Out::Json(json!({"ok": true, "focused": true, "how": how})))
        }
        "move" => {
            let ev = MouseEv {
                kind: Mouse::Move,
                button: Button::Left,
                x: num("x")?,
                y: num("y")?,
                clicks: 0,
                flags: flags()?,
            };
            Ok(Out::Json(
                mouse_settled(win, &[ev], pace()?, elapsed).map_err(failed)?,
            ))
        }
        "pointer" => {
            let phase = pointer_phase(params).map_err(failed)?;
            let ev = MouseEv {
                kind: phase,
                button: button()?,
                x: num("x")?,
                y: num("y")?,
                clicks: if phase == Mouse::Move { 0 } else { 1 },
                flags: flags()?,
            };
            Ok(Out::Json(
                mouse_settled(win, &[ev], pace()?, elapsed).map_err(failed)?,
            ))
        }
        "click" => {
            let (x, y) = (num("x")?, num("y")?);
            let btn = button()?;
            let count = opt_num("count").unwrap_or(1.0).max(1.0) as i64;
            let flags = flags()?;
            let ev = |kind, button, clicks| MouseEv {
                kind,
                button,
                x,
                y,
                clicks,
                flags,
            };
            let mut evs = vec![ev(Mouse::Move, Button::Left, 0)];
            for c in 1..=count {
                evs.push(ev(Mouse::Down, btn, c));
                evs.push(ev(Mouse::Up, btn, c));
            }
            Ok(Out::Json(
                mouse_settled(win, &evs, pace()?, elapsed).map_err(failed)?,
            ))
        }
        "drag" => {
            let (x1, y1, x2, y2) = (num("x1")?, num("y1")?, num("x2")?, num("y2")?);
            let steps = opt_num("steps").unwrap_or(12.0).clamp(1.0, 200.0) as u32;
            let btn = button()?;
            let flags = flags()?;
            let ev = |kind, button, x, y| MouseEv {
                kind,
                button,
                x,
                y,
                clicks: if kind == Mouse::Move { 0 } else { 1 },
                flags,
            };
            let mut evs = vec![
                ev(Mouse::Move, Button::Left, x1, y1),
                ev(Mouse::Down, btn, x1, y1),
            ];
            for i in 1..=steps {
                let t = i as f64 / steps as f64;
                evs.push(ev(Mouse::Drag, btn, x1 + (x2 - x1) * t, y1 + (y2 - y1) * t));
            }
            evs.push(ev(Mouse::Up, btn, x2, y2));
            Ok(Out::Json(
                mouse_settled(win, &evs, pace()?, elapsed).map_err(failed)?,
            ))
        }
        "wheel" => {
            let (x, y) = (num("x")?, num("y")?);
            let (dx, dy) = (opt_num("dx").unwrap_or(0.0), opt_num("dy").unwrap_or(0.0));
            native::wheel(win, x, y, dx, dy).map_err(failed)?;
            ok()
        }
        "key" => {
            let spec = params
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| failed("missing 'key'"))?;
            let (code, flags, ch) =
                key_press(spec).ok_or_else(|| failed(format!("unknown key '{spec}'")))?;
            #[cfg(target_os = "macos")]
            let chars = ch.to_lowercase();
            let evs = [
                KeyEv::Key {
                    down: true,
                    code,
                    chars: ch.clone(),
                    flags,
                },
                KeyEv::Key {
                    down: false,
                    code,
                    chars: ch,
                    flags,
                },
            ];
            #[cfg(target_os = "macos")]
            if let Some(edit) = super::mac_chord::edit_of(flags, &chars) {
                let clipboard = params.get("clipboard").and_then(Value::as_bool) == Some(true);
                super::mac_chord::allowed(edit, clipboard).map_err(refused)?;
                super::mac_chord::press(win, &evs, edit, pace()?).map_err(refused)?;
                return ok();
            }
            keys_settled(win, &evs, pace()?).map_err(failed)?;
            ok()
        }
        "type" => {
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| failed("missing 'text'"))?;
            let evs: Vec<KeyEv> = text.chars().flat_map(super::input::type_events).collect();
            keys_settled(win, &evs, pace()?).map_err(failed)?;
            ok()
        }
        "wait" => wait_order(win, params),
        "dom" => dom_order(win, params),
        "caret" => caret_order(win, params),
        "errors" => Ok(Out::Json(probe::run(win, json!({"op": "errors"}))?)),
        "script_policy" => Ok(Out::Json(probe::script_policy(win)?)),
        "timing" => Ok(Out::Json(probe::run(win, json!({"op": "timing"}))?)),
        "ax" => Ok(Out::Json(webview_ax(win)?)),
        "screenshot" => screenshot_order(win, params),
        _ => Err(failed(format!("unknown method {method}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::viewport_size;
    use serde_json::{json, Value};

    #[cfg(target_os = "macos")]
    #[test]
    fn navigation_and_function_keys_carry_appkit_characters() {
        use super::{key_press, keys};
        let arrow = keys::FLAG_FUNCTION | keys::FLAG_NUMPAD;
        for (spec, c, flags) in [
            ("up", "\u{F700}", arrow),
            ("Down", "\u{F701}", arrow),
            ("left", "\u{F702}", arrow),
            ("cmd+right", "\u{F703}", arrow | keys::FLAG_CMD),
            ("forwarddelete", "\u{F728}", keys::FLAG_FUNCTION),
            ("home", "\u{F729}", keys::FLAG_FUNCTION),
            (
                "shift+end",
                "\u{F72B}",
                keys::FLAG_FUNCTION | keys::FLAG_SHIFT,
            ),
            ("pageup", "\u{F72C}", keys::FLAG_FUNCTION),
            ("pagedown", "\u{F72D}", keys::FLAG_FUNCTION),
            ("f1", "\u{F704}", keys::FLAG_FUNCTION),
            ("f12", "\u{F70F}", keys::FLAG_FUNCTION),
        ] {
            let (_, got_flags, got) = key_press(spec).unwrap();
            assert_eq!((got.as_str(), got_flags), (c, flags), "{spec}");
        }
        assert_eq!(key_press("enter").unwrap().2, "\r");
        assert_eq!(key_press("f").unwrap().2, "f");
    }

    #[test]
    fn viewport_dimensions_are_bounded_integers() {
        assert_eq!(
            viewport_size(&json!({"width":1440,"height":1000})).unwrap(),
            (1440, 1000)
        );
        for value in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!(16385),
            json!("1440"),
            Value::Null,
        ] {
            assert!(viewport_size(&json!({"width":value,"height":1000})).is_err());
            assert!(viewport_size(&json!({"width":1440,"height":value})).is_err());
        }
        assert!(viewport_size(&json!({"width":1440})).is_err());
    }
}
