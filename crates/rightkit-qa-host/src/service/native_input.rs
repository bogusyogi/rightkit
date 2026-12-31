use super::native_window::{open, Finder, NativeTarget, Opened};
use rightkit_automation::Limits;
use rightkit_daemon::ServiceError;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::thread::sleep;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
    KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, LASTINPUTINFO,
    MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
    MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetCursorPos, SetForegroundWindow, GWL_STYLE, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WS_CAPTION,
};

const PACE: Duration = Duration::from_millis(40);
const MAX_TYPE_UNITS: usize = 4096;
const MK_LBUTTON: usize = 0x0001;
const MK_RBUTTON: usize = 0x0002;
const MK_MBUTTON: usize = 0x0010;
const MIN_IDLE_MS: u64 = 30_000;
const DEFAULT_SETTLE_MS: u64 = 250;
const MAX_SETTLE_MS: u64 = 2000;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LWIN: u16 = 0x5B;

const MECH_CLICK: &str = "PostMessage WM_MOUSEMOVE, then WM_LBUTTONDOWN and WM_LBUTTONUP (WM_MBUTTON* for middle, WM_RBUTTON* for right) to the window's HWND (client coordinates in lParam); no SendInput, the user's cursor and focus are untouched";
const MECH_CLICK_SYSTEM: &str = "SendInput (system mouse input) of the button press at the point, only after the user has been idle for 30 s and no full-screen app is in front; the foreground window and the cursor are restored afterwards";
const MECH_MOVE: &str = "PostMessage WM_MOUSEMOVE to the window's HWND (client coordinates in lParam); no SendInput, the user's cursor and focus are untouched";
const MECH_KEY: &str = "PostMessage WM_KEYDOWN then WM_KEYUP to the window's HWND; no SendInput, the user's focus is untouched";
const MECH_CHORD: &str = "SendInput (system keyboard input) of the modifiers and key in one call, only after the user has been idle for 30 s and no full-screen app is in front; the foreground window and the cursor are restored afterwards";
const MECH_TYPE: &str = "PostMessage WM_CHAR, one per UTF-16 unit, to the window's HWND; no SendInput, the user's focus is untouched";

// Boxed: ServiceError is large (clippy result_large_err).
fn bad(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("bad_request", message))
}

fn failed(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("control_error", message))
}

enum Where {
    Element(String),
    Point(f64, f64),
}

struct Key {
    vk: u16,
    extended: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Left,
    Middle,
    Right,
}

impl Button {
    fn name(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Middle => "middle",
            Button::Right => "right",
        }
    }

    fn posted(self) -> (u32, u32, usize) {
        match self {
            Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON),
            Button::Middle => (WM_MBUTTONDOWN, WM_MBUTTONUP, MK_MBUTTON),
            Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON),
        }
    }

    fn system(self) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) {
        match self {
            Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        }
    }
}

struct Click {
    at: Where,
    button: Button,
    system: bool,
}

enum Request {
    Click(Click),
    Move(Where),
    Key(Key),
    Type(Vec<u16>),
    Chord(Chord),
}

struct Chord {
    modifiers: Vec<u16>,
    key: Key,
    spec: String,
    settle: Duration,
}

fn parse_where(params: &Value, action: &str) -> Result<Where, Box<ServiceError>> {
    match params.get("target") {
        Some(Value::String(id)) if !id.is_empty() => Ok(Where::Element(id.clone())),
        Some(Value::Object(o)) => match (
            o.get("x").and_then(Value::as_f64),
            o.get("y").and_then(Value::as_f64),
        ) {
            (Some(x), Some(y)) => Ok(Where::Point(x, y)),
            _ => Err(bad("target {x, y} needs numeric 'x' and 'y'")),
        },
        _ => Err(bad(format!(
            "{action} needs 'target': an automation id or {{x, y}}"
        ))),
    }
}

fn parse_key(name: &str) -> Result<Key, Box<ServiceError>> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.chars().count() > 1 && lower.contains('+') {
        return Err(bad(
            "'key' takes one key: a posted message cannot set modifier state; use action 'chord'",
        ));
    }
    let plain = |vk: u16| Key {
        vk,
        extended: false,
    };
    let extended = |vk: u16| Key { vk, extended: true };
    let key = match lower.as_str() {
        "enter" | "return" => plain(0x0D),
        "escape" | "esc" => plain(0x1B),
        "tab" => plain(0x09),
        "space" => plain(0x20),
        "backspace" => plain(0x08),
        "delete" | "del" => extended(0x2E),
        "insert" => extended(0x2D),
        "left" => extended(0x25),
        "up" => extended(0x26),
        "right" => extended(0x27),
        "down" => extended(0x28),
        "pageup" => extended(0x21),
        "pagedown" => extended(0x22),
        "end" => extended(0x23),
        "home" => extended(0x24),
        other => {
            let fkey = other
                .strip_prefix('f')
                .and_then(|n| n.parse::<u16>().ok())
                .filter(|n| (1..=12).contains(n));
            let mut chars = other.chars();
            match (fkey, chars.next(), chars.next()) {
                (Some(n), _, _) => plain(0x6F + n),
                (None, Some(c), None) if c.is_ascii_alphanumeric() => {
                    plain(c.to_ascii_uppercase() as u16)
                }
                _ => return Err(bad(format!("unknown key '{name}'"))),
            }
        }
    };
    Ok(key)
}

fn parse_chord(params: &Value) -> Result<Chord, Box<ServiceError>> {
    let spec = params
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("chord needs 'key', such as \"alt+space\""))?;
    if params.get("requires_idle").and_then(Value::as_bool) != Some(true) {
        return Err(bad(
            "chord sends system input and needs 'requires_idle': true",
        ));
    }
    let lower = spec.trim().to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    let (last, mods) = match parts.split_last() {
        Some((last, mods)) if !mods.is_empty() => (*last, mods),
        _ => return Err(bad("a chord is modifiers and a key, such as \"alt+space\"")),
    };
    let mut modifiers: Vec<u16> = Vec::new();
    for m in mods {
        let vk = match *m {
            "ctrl" | "control" => VK_CONTROL,
            "alt" => VK_MENU,
            "shift" => VK_SHIFT,
            "win" | "meta" | "cmd" | "super" => VK_LWIN,
            other => return Err(bad(format!("unknown modifier '{other}' in '{spec}'"))),
        };
        if !modifiers.contains(&vk) {
            modifiers.push(vk);
        }
    }
    let settle_ms = params
        .get("settle_ms")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_SETTLE_MS)
        .min(MAX_SETTLE_MS);
    Ok(Chord {
        modifiers,
        key: parse_key(last)?,
        spec: lower,
        settle: Duration::from_millis(settle_ms),
    })
}

fn parse_click(params: &Value) -> Result<Click, Box<ServiceError>> {
    let button = match params.get("button") {
        None | Some(Value::Null) => Button::Left,
        Some(Value::String(b)) => match b.trim().to_ascii_lowercase().as_str() {
            "left" => Button::Left,
            "middle" => Button::Middle,
            "right" => Button::Right,
            other => {
                return Err(bad(format!(
                    "unknown button '{other}': left, middle or right"
                )))
            }
        },
        Some(_) => return Err(bad("'button' is left, middle or right")),
    };
    let system = match params.get("requires_idle") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad("'requires_idle' is true or false")),
    };
    Ok(Click {
        at: parse_where(params, "click")?,
        button,
        system,
    })
}

fn parse(params: &Value) -> Result<Request, Box<ServiceError>> {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("native_input needs 'action': click, move, key, type or chord"))?;
    match action {
        "click" => Ok(Request::Click(parse_click(params)?)),
        "move" => Ok(Request::Move(parse_where(params, action)?)),
        "key" => {
            let name = params
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("key needs 'key'"))?;
            Ok(Request::Key(parse_key(name)?))
        }
        "chord" => Ok(Request::Chord(parse_chord(params)?)),
        "type" => {
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| bad("type needs non-empty 'text'"))?;
            let units: Vec<u16> = text.encode_utf16().collect();
            if units.len() > MAX_TYPE_UNITS {
                return Err(bad(format!(
                    "type takes at most {MAX_TYPE_UNITS} UTF-16 units"
                )));
            }
            Ok(Request::Type(units))
        }
        other => Err(bad(format!("unknown action '{other}'"))),
    }
}

fn post(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> Result<(), Box<ServiceError>> {
    // SAFETY: PostMessageW only queues a message for the window; the handle is a plain value and no pointer crosses the call.
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam)) }
        .map_err(|e| failed(format!("PostMessage {message:#x} was refused: {e}")))
}

type Bounds = (f64, f64, f64, f64);

fn guard(o: &Opened, label: &str) -> Result<(HWND, Bounds), Box<ServiceError>> {
    let hwnd = HWND(o.window as usize as *mut c_void);
    let mut pid = 0u32;
    // SAFETY: a query on a window handle value; `pid` is a live local the call writes to.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread == 0 || pid as i32 != o.pid {
        return Err(Box::new(ServiceError::new(
            "window_not_owned",
            format!("window '{label}' does not belong to the registered process"),
        )));
    }
    // SAFETY: queries on a window handle value; no pointers.
    let shown = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    let info = o
        .automation
        .windows(false)
        .into_iter()
        .find(|w| w.window_id == o.window);
    match info {
        Some(w) if shown && w.on_screen => {
            let b = w.bounds;
            Ok((hwnd, (b.x, b.y, b.w, b.h)))
        }
        _ => Err(Box::new(ServiceError::retryable(
            "window_not_visible",
            format!("native window '{label}' is not visible"),
        ))),
    }
}

fn screen_point(
    o: &Opened,
    at: &Where,
    bounds: Bounds,
) -> Result<(f64, f64, Option<String>), Box<ServiceError>> {
    let (x, y, id) = match at {
        Where::Point(x, y) => (*x, *y, None),
        Where::Element(id) => {
            let snap = o
                .automation
                .snapshot(
                    o.target.clone(),
                    Limits {
                        max_depth: 40,
                        max_nodes: 6000,
                    },
                )
                .map_err(|e| failed(e.to_string()))?;
            let node = snap
                .root
                .find(&|n| n.identifier.as_deref() == Some(id.as_str()))
                .ok_or_else(|| {
                    ServiceError::new("no_such_element", format!("no element with id '{id}'"))
                })?;
            let frame = node
                .frame
                .as_ref()
                .filter(|f| f.w > 0.0 && f.h > 0.0)
                .ok_or_else(|| {
                    ServiceError::new("no_such_element", format!("element '{id}' has no frame"))
                })?;
            let (cx, cy) = frame.center();
            (cx, cy, Some(id.clone()))
        }
    };
    let (bx, by, bw, bh) = bounds;
    if x < bx || y < by || x >= bx + bw || y >= by + bh {
        return Err(bad(format!(
            "point ({x}, {y}) is outside the window; input acts only on that window"
        )));
    }
    Ok((x, y, id))
}

fn client_lparam(hwnd: HWND, sx: f64, sy: f64) -> Result<(isize, i32, i32), Box<ServiceError>> {
    let mut p = POINT {
        x: sx.round() as i32,
        y: sy.round() as i32,
    };
    // SAFETY: converts a point for a window handle value; `p` is a live local the call updates.
    if !unsafe { ScreenToClient(hwnd, &mut p) }.as_bool() {
        return Err(failed("ScreenToClient failed for the window"));
    }
    let fits = |v: i32| i16::try_from(v).is_ok();
    if !fits(p.x) || !fits(p.y) {
        return Err(bad("point is outside the 16-bit client range"));
    }
    let packed = (u32::from(p.y as i16 as u16) << 16) | u32::from(p.x as i16 as u16);
    Ok((packed as i32 as isize, p.x, p.y))
}

fn key_lparam(key: &Key, up: bool) -> isize {
    // SAFETY: a pure table lookup on a virtual-key code; no pointers.
    let scan = unsafe { MapVirtualKeyW(u32::from(key.vk), MAPVK_VK_TO_VSC) };
    let mut l = 1u32 | (scan << 16);
    if key.extended {
        l |= 1 << 24;
    }
    if up {
        l |= (1 << 30) | (1 << 31);
    }
    l as i32 as isize
}

pub fn run(t: &NativeTarget, params: &Value) -> Result<Value, Box<ServiceError>> {
    match t.find {
        Finder::Other(_) => {}
        Finder::HiddenPng(_) if !super::session::current().is_some_and(|s| s.hidden) => {}
        Finder::HiddenPng(_) => {
            return Err(bad(format!(
                "native input is refused for hidden window '{}' in a hidden owner session",
                t.label
            )));
        }
        Finder::Panel(find) if super::session::current().is_some_and(|s| s.hidden) => {
            return super::panel_input::run(t, find, params);
        }
        Finder::Own(_) | Finder::Panel(_) => {
            return Err(bad(format!(
                "native input is only for windows registered with native_window_in; '{}' is not",
                t.label
            )));
        }
    }
    let request = parse(params)?;
    let o = open(t)?;
    let (hwnd, bounds) = guard(&o, t.label)?;
    match request {
        Request::Chord(chord) => send_chord(t, &chord),
        Request::Click(click) => {
            let (sx, sy, id) = screen_point(&o, &click.at, bounds)?;
            let (l, cx, cy) = client_lparam(hwnd, sx, sy)?;
            if click.system {
                let mut v = send_click(t, &click, sx, sy)?;
                if v["ok"] == json!(true) {
                    v["screen"] = json!({"x": sx, "y": sy});
                    v["client"] = json!({"x": cx, "y": cy});
                    if let Some(id) = id {
                        v["element"] = json!(id);
                    }
                }
                return Ok(v);
            }
            let (down, up, mk) = click.button.posted();
            post(hwnd, WM_MOUSEMOVE, 0, l)?;
            sleep(PACE);
            post(hwnd, down, mk, l)?;
            sleep(PACE);
            post(hwnd, up, 0, l)?;
            let mut v = reply(t, "click", MECH_CLICK, id, Some((sx, sy, cx, cy)));
            v["button"] = json!(click.button.name());
            Ok(v)
        }
        Request::Move(at) => {
            let (sx, sy, id) = screen_point(&o, &at, bounds)?;
            let (l, cx, cy) = client_lparam(hwnd, sx, sy)?;
            post(hwnd, WM_MOUSEMOVE, 0, l)?;
            Ok(reply(t, "move", MECH_MOVE, id, Some((sx, sy, cx, cy))))
        }
        Request::Key(key) => {
            post(
                hwnd,
                WM_KEYDOWN,
                usize::from(key.vk),
                key_lparam(&key, false),
            )?;
            sleep(PACE);
            post(hwnd, WM_KEYUP, usize::from(key.vk), key_lparam(&key, true))?;
            Ok(reply(t, "key", MECH_KEY, None, None))
        }
        Request::Type(units) => {
            for unit in &units {
                post(hwnd, WM_CHAR, usize::from(*unit), 1)?;
            }
            Ok(reply(t, "type", MECH_TYPE, None, None))
        }
    }
}

fn idle_ms() -> Result<u64, Box<ServiceError>> {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a live local with `cbSize` set; the call only writes to it.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return Err(failed("GetLastInputInfo failed"));
    }
    // SAFETY: a pure clock read; no pointers.
    let now = unsafe { GetTickCount() };
    Ok(u64::from(now.wrapping_sub(info.dwTime)))
}

fn full_screen_in_front() -> bool {
    // SAFETY: a query with no arguments; it returns a plain state value.
    if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
        if state == QUNS_BUSY
            || state == QUNS_RUNNING_D3D_FULL_SCREEN
            || state == QUNS_PRESENTATION_MODE
        {
            return true;
        }
    }
    // SAFETY: queries that return window handle values; no pointers.
    let (fg, shell, desktop) =
        unsafe { (GetForegroundWindow(), GetShellWindow(), GetDesktopWindow()) };
    if fg.0.is_null() || fg == shell || fg == desktop {
        return false;
    }
    let mut r = RECT::default();
    // SAFETY: `r` is a live local the call writes to.
    if unsafe { GetWindowRect(fg, &mut r) }.is_err() {
        return true;
    }
    // SAFETY: a query on a window handle value; no pointers.
    let monitor = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `mi` is a live local with `cbSize` set; the call only writes to it.
    if !unsafe { GetMonitorInfoW(monitor, &mut mi) }.as_bool() {
        return true;
    }
    let m = mi.rcMonitor;
    let covers = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
    // SAFETY: a query on a window handle value; no pointers.
    let style = unsafe { GetWindowLongPtrW(fg, GWL_STYLE) } as u32;
    covers && style & WS_CAPTION.0 != WS_CAPTION.0
}

fn key_input(vk: u16, extended: bool, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> u32 {
    // SAFETY: `inputs` is a live slice of fully initialised INPUT structs and the size passed is
    // that of one INPUT.
    unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) }
}

/// The idle and full-screen guards of every system-input action: `Err(reply)` is the
/// `user_active` answer to return without sending anything, `Ok(idle)` is the idle time to report.
fn idle_guard() -> Result<Result<u64, Value>, Box<ServiceError>> {
    let idle = idle_ms()?;
    if idle < MIN_IDLE_MS {
        return Ok(Err(user_active(idle, "idle")));
    }
    if full_screen_in_front() {
        return Ok(Err(user_active(idle, "fullscreen")));
    }
    Ok(Ok(idle))
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// A click as system input at screen point (`sx`, `sy`): the cursor is moved there, the button is
/// pressed and released, then the cursor and the foreground window are put back.
fn send_click(
    t: &NativeTarget,
    click: &Click,
    sx: f64,
    sy: f64,
) -> Result<Value, Box<ServiceError>> {
    let idle = match idle_guard()? {
        Ok(idle) => idle,
        Err(refused) => return Ok(refused),
    };
    // SAFETY: a query that returns a window handle value; no pointers.
    let prev_fg = unsafe { GetForegroundWindow() };
    let mut prev_cursor = POINT::default();
    // SAFETY: `prev_cursor` is a live local the call writes to.
    let cursor_known = unsafe { GetCursorPos(&mut prev_cursor) }.is_ok();
    // SAFETY: plain integer arguments; no pointers.
    if unsafe { SetCursorPos(sx.round() as i32, sy.round() as i32) }.is_err() {
        return Err(failed("SetCursorPos was refused"));
    }
    sleep(PACE);
    let (down, up) = click.button.system();
    let inputs = [mouse_input(down), mouse_input(up)];
    let sent = send(&inputs);
    if sent as usize != inputs.len() {
        send(&[mouse_input(up)]);
        restore(prev_fg, prev_cursor, cursor_known, true);
        return Err(failed(format!(
            "SendInput accepted {sent} of {} events for the {} click; the button was released",
            inputs.len(),
            click.button.name()
        )));
    }
    sleep(Duration::from_millis(DEFAULT_SETTLE_MS));
    let (foreground, cursor) = restore(prev_fg, prev_cursor, cursor_known, true);
    Ok(json!({
        "ok": true,
        "label": t.label,
        "action": "click",
        "button": click.button.name(),
        "mechanism": MECH_CLICK_SYSTEM,
        "idle_ms": idle,
        "restored": {"foreground": foreground, "cursor": cursor},
    }))
}

/// Put the cursor and the foreground window back; returns `(foreground, cursor)` as restored.
/// With `force_cursor` the cursor is set back even when it did not move.
fn restore(
    prev_fg: HWND,
    prev_cursor: POINT,
    cursor_known: bool,
    force_cursor: bool,
) -> (bool, bool) {
    let mut cursor_restored = false;
    if cursor_known {
        let mut now = POINT::default();
        // SAFETY: `now` is a live local the call writes to.
        let moved = unsafe { GetCursorPos(&mut now) }.is_ok()
            && (force_cursor || now.x != prev_cursor.x || now.y != prev_cursor.y);
        // SAFETY: plain integer arguments; no pointers.
        cursor_restored = moved && unsafe { SetCursorPos(prev_cursor.x, prev_cursor.y) }.is_ok();
    }
    let mut foreground_restored = false;
    // SAFETY: queries and a focus request on window handle values; no pointers.
    unsafe {
        if !prev_fg.0.is_null()
            && IsWindow(Some(prev_fg)).as_bool()
            && GetForegroundWindow() != prev_fg
        {
            foreground_restored = SetForegroundWindow(prev_fg).as_bool();
        }
    }
    (foreground_restored, cursor_restored)
}

fn send_chord(t: &NativeTarget, chord: &Chord) -> Result<Value, Box<ServiceError>> {
    let idle = match idle_guard()? {
        Ok(idle) => idle,
        Err(refused) => return Ok(refused),
    };
    // SAFETY: a query that returns a window handle value; no pointers.
    let prev_fg = unsafe { GetForegroundWindow() };
    let mut prev_cursor = POINT::default();
    // SAFETY: `prev_cursor` is a live local the call writes to.
    let cursor_known = unsafe { GetCursorPos(&mut prev_cursor) }.is_ok();

    let mut inputs: Vec<INPUT> = Vec::new();
    for vk in &chord.modifiers {
        inputs.push(key_input(*vk, false, false));
    }
    inputs.push(key_input(chord.key.vk, chord.key.extended, false));
    inputs.push(key_input(chord.key.vk, chord.key.extended, true));
    for vk in chord.modifiers.iter().rev() {
        inputs.push(key_input(*vk, false, true));
    }
    let sent = send(&inputs);
    if sent as usize != inputs.len() {
        let mut releases: Vec<INPUT> = vec![key_input(chord.key.vk, chord.key.extended, true)];
        releases.extend(chord.modifiers.iter().map(|vk| key_input(*vk, false, true)));
        send(&releases);
        return Err(failed(format!(
            "SendInput accepted {sent} of {} events for '{}'; the keys were released",
            inputs.len(),
            chord.spec
        )));
    }
    sleep(chord.settle);

    let (foreground_restored, cursor_restored) = restore(prev_fg, prev_cursor, cursor_known, false);
    Ok(json!({
        "ok": true,
        "label": t.label,
        "action": "chord",
        "mechanism": MECH_CHORD,
        "key": chord.spec,
        "idle_ms": idle,
        "restored": {"foreground": foreground_restored, "cursor": cursor_restored},
    }))
}

fn user_active(idle: u64, reason: &str) -> Value {
    json!({
        "ok": false,
        "code": "user_active",
        "idle_ms": idle,
        "reason": reason,
        "required_idle_ms": MIN_IDLE_MS,
    })
}

fn reply(
    t: &NativeTarget,
    action: &str,
    mechanism: &str,
    element: Option<String>,
    at: Option<(f64, f64, i32, i32)>,
) -> Value {
    let mut v = json!({
        "ok": true,
        "label": t.label,
        "action": action,
        "mechanism": mechanism,
    });
    if let Some(id) = element {
        v["element"] = json!(id);
    }
    if let Some((sx, sy, cx, cy)) = at {
        v["screen"] = json!({"x": sx, "y": sy});
        v["client"] = json!({"x": cx, "y": cy});
    }
    v
}
