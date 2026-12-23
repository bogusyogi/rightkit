use crate::service::input::{Button, KeyEv, Mouse, MouseEv};
use rightkit_automation::json::str_field;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{Runtime, WebviewWindow};
#[cfg(not(any(feature = "wv2-0_38", feature = "wv2-0_39")))]
compile_error!("rightkit-control's Windows control service needs one of `wv2-0_38` (Tauri 2.11) or `wv2-0_39` (Tauri 2.12+); neither is a default feature");
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
#[cfg(all(feature = "wv2-0_38", not(feature = "wv2-0_39")))]
use ::{webview2_com_038 as webview2_com, windows::core::HSTRING};
#[cfg(feature = "wv2-0_39")]
use ::{webview2_com_039 as webview2_com, windows_062::core::HSTRING};

const CDP_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const TIMED_OUT: &str = "devtools call timed out";

const STAGE_QUEUED: u8 = 0;
const STAGE_ISSUED: u8 = 1;
const STAGE_DONE: u8 = 2;

fn cdp_once<R: Runtime>(
    win: &WebviewWindow<R>,
    method: &str,
    params: String,
    timeout: Duration,
    stage: Arc<AtomicU8>,
) -> Result<String, String> {
    let (tx, rx) = channel::<Result<String, String>>();
    let method_owned = method.to_string();
    let stage_ui = stage.clone();
    // SAFETY: runs on the WebView2 UI thread with the controller the webview owns; the handler and strings are owned values that live for the call.
    win.with_webview(move |pv| unsafe {
        stage_ui.store(STAGE_ISSUED, Ordering::SeqCst);
        let core = match pv.controller().CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
                return;
            }
        };
        let tx2 = tx.clone();
        let stage_done = stage_ui.clone();
        let handler =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |res, json| {
                stage_done.store(STAGE_DONE, Ordering::SeqCst);
                let _ = tx2.send(res.map(|_| json).map_err(|e| e.to_string()));
                Ok(())
            }));
        if let Err(e) = core.CallDevToolsProtocolMethod(
            &HSTRING::from(method_owned),
            &HSTRING::from(params),
            &handler,
        ) {
            let _ = tx.send(Err(e.to_string()));
        }
    })
    .map_err(|e| e.to_string())?;
    match rx.recv_timeout(timeout) {
        Ok(r) => r,
        Err(_) => Err(TIMED_OUT.to_string()),
    }
}

fn cdp<R: Runtime>(win: &WebviewWindow<R>, method: &str, params: String) -> Result<String, String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::SeqCst);
    let stage = Arc::new(AtomicU8::new(STAGE_QUEUED));
    match cdp_once(win, method, params, CDP_TIMEOUT, stage.clone()) {
        Err(e) if e == TIMED_OUT => {
            let why = match stage.load(Ordering::SeqCst) {
                STAGE_QUEUED => format!(
                    "{method}: the UI thread never ran the call within {}s (the main thread is blocked or not dispatching)",
                    CDP_TIMEOUT.as_secs()
                ),
                _ => {
                    let probe = cdp_once(
                        win,
                        "Browser.getVersion",
                        "{}".into(),
                        PROBE_TIMEOUT,
                        Arc::new(AtomicU8::new(STAGE_QUEUED)),
                    );
                    if probe.as_ref().err().map(|e| e.as_str()) == Some(TIMED_OUT) {
                        format!(
                            "{method} was issued but neither it nor a browser-level probe completed (devtools channel or browser process unresponsive)"
                        )
                    } else {
                        format!(
                            "{method} was issued and the browser process still answers, but the page did not complete it within {}s (renderer main thread busy or blocked, a modal script dialog, or a paused debugger)",
                            CDP_TIMEOUT.as_secs()
                        )
                    }
                }
            };
            Err(format!("{TIMED_OUT}: {why}"))
        }
        other => other,
    }
}

fn cdp_many<R: Runtime>(
    win: &WebviewWindow<R>,
    calls: Vec<(String, String)>,
) -> Result<(), String> {
    if calls.is_empty() {
        return Ok(());
    }
    let n = calls.len();
    let (tx, rx) = channel::<(usize, Result<(), String>)>();
    // SAFETY: runs on the WebView2 or window UI thread; the controller, window handle and out-pointers are live locals or values owned by the webview for the duration of each call.
    win.with_webview(move |pv| unsafe {
        let core = match pv.controller().CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send((0, Err(e.to_string())));
                return;
            }
        };
        for (i, (method, params)) in calls.into_iter().enumerate() {
            let tx2 = tx.clone();
            let handler =
                CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |res, _| {
                    let _ = tx2.send((i, res.map_err(|e| e.to_string())));
                    Ok(())
                }));
            if let Err(e) = core.CallDevToolsProtocolMethod(
                &HSTRING::from(method),
                &HSTRING::from(params),
                &handler,
            ) {
                let _ = tx.send((i, Err(e.to_string())));
            }
        }
    })
    .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + CDP_TIMEOUT + Duration::from_millis(50 * n as u64);
    let mut first_err: Option<(usize, String)> = None;
    let mut seen = 0;
    while seen < n {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok((i, r)) => {
                seen += 1;
                if let Err(e) = r {
                    if first_err.as_ref().is_none_or(|(j, _)| i < *j) {
                        first_err = Some((i, e));
                    }
                }
            }
            Err(_) => {
                return Err(format!(
                    "devtools call timed out: {seen} of {n} batched calls completed"
                ))
            }
        }
    }
    first_err.map_or(Ok(()), |(_, e)| Err(e))
}

fn cdp_mods(flags: u64) -> u32 {
    use rightkit_automation::keys::appkit::*;
    (if flags & FLAG_ALT != 0 { 1 } else { 0 })
        | (if flags & FLAG_CTRL != 0 { 2 } else { 0 })
        | (if flags & FLAG_CMD != 0 { 4 } else { 0 })
        | (if flags & FLAG_SHIFT != 0 { 8 } else { 0 })
}

fn mouse_params(e: &MouseEv) -> String {
    let (kind, button, x, y, clicks, flags) = (e.kind, e.button, e.x, e.y, e.clicks, e.flags);

    let modifiers = [
        (rightkit_automation::keys::appkit::FLAG_ALT, 1),
        (rightkit_automation::keys::appkit::FLAG_CTRL, 2),
        (rightkit_automation::keys::appkit::FLAG_CMD, 4),
        (rightkit_automation::keys::appkit::FLAG_SHIFT, 8),
    ]
    .iter()
    .filter(|(f, _)| flags & f != 0)
    .map(|(_, m)| m)
    .sum::<u32>();
    let (b, mask) = match button {
        Button::Left => ("left", 1),
        Button::Right => ("right", 2),
    };
    let (ty, button, buttons) = match kind {
        Mouse::Down => ("mousePressed", b, mask),
        Mouse::Up => ("mouseReleased", b, 0),
        Mouse::Move => ("mouseMoved", "none", 0),
        Mouse::Drag => ("mouseMoved", b, mask),
    };
    format!(
        r#"{{"type":"{ty}","x":{x},"y":{y},"button":"{button}","buttons":{buttons},"clickCount":{clicks},"modifiers":{modifiers}}}"#
    )
}

/// Drops one file at a CSS point through the browser engine's own drag input, so the page gets
/// trusted `dragenter`, `dragover` and `drop` events carrying the real file.
pub fn drop_file<R: Runtime>(
    win: &WebviewWindow<R>,
    path: &std::path::Path,
    x: f64,
    y: f64,
) -> Result<(), String> {
    let path = path.to_str().ok_or("the file path is not valid Unicode")?;
    for kind in ["dragEnter", "dragOver", "drop"] {
        let params = serde_json::json!({
            "type": kind,
            "x": x,
            "y": y,
            // dragOperationsMask 1 is "copy".
            "data": {"items": [], "files": [path], "dragOperationsMask": 1},
        });
        cdp(win, "Input.dispatchDragEvent", params.to_string())?;
    }
    Ok(())
}

pub fn mouse<R: Runtime>(
    win: &WebviewWindow<R>,
    kind: Mouse,
    button: Button,
    x: f64,
    y: f64,
    clicks: i64,
    flags: u64,
) -> Result<(), String> {
    cdp(
        win,
        "Input.dispatchMouseEvent",
        mouse_params(&MouseEv {
            kind,
            button,
            x,
            y,
            clicks,
            flags,
        }),
    )
    .map(|_| ())
}

pub fn mouse_batch<R: Runtime>(win: &WebviewWindow<R>, evs: &[MouseEv]) -> Result<(), String> {
    cdp_many(
        win,
        evs.iter()
            .map(|e| ("Input.dispatchMouseEvent".to_string(), mouse_params(e)))
            .collect(),
    )
}

pub fn wheel<R: Runtime>(
    win: &WebviewWindow<R>,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
) -> Result<(), String> {
    cdp(
        win,
        "Input.dispatchMouseEvent",
        format!(r#"{{"type":"mouseWheel","x":{x},"y":{y},"deltaX":{dx},"deltaY":{dy}}}"#),
    )
    .map(|_| ())
}

fn char_vk(c: char) -> u32 {
    match c {
        'a'..='z' | 'A'..='Z' | '0'..='9' => c.to_ascii_uppercase() as u32,
        ';' | ':' => 186,
        '=' | '+' => 187,
        ',' | '<' => 188,
        '-' | '_' => 189,
        '.' | '>' => 190,
        '/' | '?' => 191,
        '`' | '~' => 192,
        '[' | '{' => 219,
        '\\' | '|' => 220,
        ']' | '}' => 221,
        '\'' | '"' => 222,
        '!' => 49,
        '@' => 50,
        '#' => 51,
        '$' => 52,
        '%' => 53,
        '^' => 54,
        '&' => 55,
        '*' => 56,
        '(' => 57,
        ')' => 48,
        _ => 0,
    }
}

fn vk(code: u16, chars: &str) -> u32 {
    match code {
        0x24 => 13,
        0x30 => 9,
        0x31 => 32,
        0x33 => 8,
        0x35 => 27,
        0x75 => 46,
        0x7B => 37,
        0x7E => 38,
        0x7C => 39,
        0x7D => 40,
        0x73 => 36,
        0x77 => 35,
        0x74 => 33,
        0x79 => 34,

        0x7A => 112,
        0x78 => 113,
        0x63 => 114,
        0x76 => 115,
        0x60 => 116,
        0x61 => 117,
        0x62 => 118,
        0x64 => 119,
        0x65 => 120,
        0x6D => 121,
        0x67 => 122,
        0x6F => 123,
        _ => rightkit_automation::keys::appkit::ansi_char(code)
            .map(char_vk)
            .filter(|v| *v != 0)
            .unwrap_or_else(|| chars.chars().next().map(char_vk).unwrap_or(0)),
    }
}

fn key_value(vk: u32, chars: &str) -> String {
    match vk {
        13 => "Enter".into(),
        9 => "Tab".into(),
        8 => "Backspace".into(),
        27 => "Escape".into(),
        37 => "ArrowLeft".into(),
        38 => "ArrowUp".into(),
        39 => "ArrowRight".into(),
        40 => "ArrowDown".into(),
        36 => "Home".into(),
        35 => "End".into(),
        33 => "PageUp".into(),
        34 => "PageDown".into(),
        _ => chars.to_string(),
    }
}

fn key_event_params(down: bool, code: u16, chars: &str, flags: u64) -> String {
    let vk = vk(code, chars);
    let mods = cdp_mods(flags);
    let producing = |c: char| !c.is_control() || c == '\r' || c == '\t';
    let text: String = if down && mods & 6 == 0 && chars.chars().all(producing) {
        chars.to_string()
    } else {
        String::new()
    };
    let ty = if !down {
        "keyUp"
    } else if text.is_empty() {
        "rawKeyDown"
    } else {
        "keyDown"
    };
    let mut v = serde_json::json!({
        "type": ty,
        "modifiers": mods,
        "windowsVirtualKeyCode": vk,
        "nativeVirtualKeyCode": vk,
        "key": key_value(vk, chars),
    });
    if !text.is_empty() {
        v["text"] = serde_json::Value::String(text.clone());
        v["unmodifiedText"] = serde_json::Value::String(text);
    }
    v.to_string()
}

pub fn keys<R: Runtime>(win: &WebviewWindow<R>, evs: &[KeyEv]) -> Result<(), String> {
    cdp_many(
        win,
        evs.iter()
            .map(|e| match e {
                KeyEv::Key {
                    down,
                    code,
                    chars,
                    flags,
                } => (
                    "Input.dispatchKeyEvent".to_string(),
                    key_event_params(*down, *code, chars, *flags),
                ),
                KeyEv::Text(t) => (
                    "Input.insertText".to_string(),
                    serde_json::json!({ "text": t }).to_string(),
                ),
            })
            .collect(),
    )
}

pub fn wait_slice<R: Runtime>(
    win: &WebviewWindow<R>,
    expr: &str,
    _timeout: Duration,
) -> Result<String, String> {
    let r = cdp(
        win,
        "Runtime.evaluate",
        // DevTools lets `eval` past the page's policy unless told not to, and `script_policy` asks
        // what the page itself may do.
        serde_json::json!({
            "expression": expr,
            "returnByValue": true,
            "awaitPromise": true,
            "allowUnsafeEvalBlockedByCSP": false,
        })
        .to_string(),
    )?;
    if r.contains("\"exceptionDetails\"") {
        return Err(format!(
            "wait script failed: {}",
            r.chars().take(300).collect::<String>()
        ));
    }
    Ok(str_field(&r, "value").unwrap_or_default())
}

pub fn screenshot_masked<R: Runtime>(
    win: &WebviewWindow<R>,
    hide_js: &str,
    restore_js: &str,
) -> Result<(Vec<u8>, u64), String> {
    let masked = eval(win, hide_js).and_then(|s| {
        s.trim()
            .trim_matches('"')
            .parse::<u64>()
            .map_err(|_| format!("masking script returned {s:?}"))
    });
    let png = match &masked {
        Ok(_) => Some(screenshot(win)),
        Err(_) => None,
    };
    let restored = eval(win, restore_js);
    match (masked, png, restored) {
        (Err(e), _, _) => Err(format!("screenshot masking failed ({e}); capture refused")),
        (Ok(_), _, Err(e)) => Err(format!("could not restore masked elements: {e}")),
        (Ok(_), Some(Err(e)), _) => Err(e),
        (Ok(n), Some(Ok(png)), Ok(_)) => Ok((png, n)),
        (Ok(_), None, _) => Err("capture never ran".to_string()),
    }
}

pub fn eval<R: Runtime>(win: &WebviewWindow<R>, js: &str) -> Result<String, String> {
    let r = cdp(
        win,
        "Runtime.evaluate",
        serde_json::json!({ "expression": js, "returnByValue": true }).to_string(),
    )?;
    Ok(str_field(&r, "value").unwrap_or_default())
}

pub fn focus_window<R: Runtime>(win: &WebviewWindow<R>) -> Result<String, String> {
    cdp(
        win,
        "Emulation.setFocusEmulationEnabled",
        serde_json::json!({ "enabled": true }).to_string(),
    )?;
    let (tx, rx) = channel::<Result<(), String>>();
    // SAFETY: runs on the WebView2 or window UI thread; the controller, window handle and out-pointers are live locals or values owned by the webview for the duration of each call.
    win.with_webview(move |pv| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
        let r = pv
            .controller()
            .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
            .map_err(|e| e.to_string());
        let _ = tx.send(r);
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "webview focus call timed out".to_string())??;
    Ok("focus emulation enabled, webview focused (no SetForegroundWindow)".into())
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[link(name = "user32")]
extern "system" {
    fn GetClientRect(hwnd: *mut std::ffi::c_void, rect: *mut Rect) -> i32;
    fn GetWindowRect(hwnd: *mut std::ffi::c_void, rect: *mut Rect) -> i32;
    fn SetWindowPos(
        hwnd: *mut std::ffi::c_void,
        after: *mut std::ffi::c_void,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
}

pub fn read_viewport<R: Runtime>(
    win: &WebviewWindow<R>,
    _: Duration,
) -> Result<(f64, f64), String> {
    let s = eval(win, "innerWidth + ',' + innerHeight")?;
    let (w, h) = s.split_once(',').ok_or("CSS viewport measurement failed")?;
    Ok((
        w.trim().parse().map_err(|_| "invalid CSS width")?,
        h.trim().parse().map_err(|_| "invalid CSS height")?,
    ))
}

pub fn apply_viewport<R: Runtime>(
    win: &WebviewWindow<R>,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let hwnd = win.hwnd().map_err(|e| e.to_string())?.0 as usize;
    let target = (width as f64, height as f64);
    let measure = || -> Result<(f64, f64), String> {
        let s = eval(win, "innerWidth + ',' + innerHeight")?;
        let (w, h) = s.split_once(',').ok_or("CSS viewport measurement failed")?;
        Ok((
            w.parse().map_err(|_| "invalid CSS width")?,
            h.parse().map_err(|_| "invalid CSS height")?,
        ))
    };
    let mut viewport = measure()?;
    if viewport == target {
        return Ok(());
    }
    for _ in 0..3 {
        if viewport.0 <= 0.0 || viewport.1 <= 0.0 {
            return Err("CSS viewport is empty".into());
        }
        let (tx, rx) = channel();
        // SAFETY: runs on the WebView2 or window UI thread; the controller, window handle and out-pointers are live locals or values owned by the webview for the duration of each call.
        win.run_on_main_thread(move || unsafe {
            let hwnd = hwnd as *mut std::ffi::c_void;
            let (mut client, mut frame) = (Rect::default(), Rect::default());
            let result = (|| {
                if GetClientRect(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut frame) == 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                let scale = (client.right - client.left) as f64 / viewport.0;
                let w = (frame.right - frame.left) as f64 + (target.0 - viewport.0) * scale;
                let h = (frame.bottom - frame.top) as f64 + (target.1 - viewport.1) * scale;
                if SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    w.round() as i32,
                    h.round() as i32,
                    0x0002 | 0x0004 | 0x0010 | 0x0200,
                ) == 0
                {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                Ok(())
            })();
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "window resize timed out")??;
        for _ in 0..40 {
            viewport = measure()?;
            if viewport == target {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

fn screenshot<R: Runtime>(win: &WebviewWindow<R>) -> Result<Vec<u8>, String> {
    let r = cdp(
        win,
        "Page.captureScreenshot",
        r#"{"format":"png","optimizeForSpeed":true}"#.into(),
    )?;
    let b64 = str_field(&r, "data").ok_or("no screenshot data")?;
    let mut out = Vec::with_capacity(b64.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in b64.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hostile inputs must round-trip through the CDP payload unchanged.
    #[test]
    fn key_payload_is_valid_json_for_hostile_text() {
        for t in [
            "\"",
            "\\",
            "a\"b\\c",
            "\n",
            "é",
            "日本",
            "\u{1f600}",
            "\u{7f}",
        ] {
            let v: serde_json::Value =
                serde_json::from_str(&key_event_params(true, 0xFF, t, 0)).expect("valid JSON");
            let text = v.get("text").and_then(|x| x.as_str());
            if t.chars().all(|c| !c.is_control()) {
                assert_eq!(text, Some(t), "{t:?}");
            } else {
                assert_eq!(text, None, "control text is not inserted: {t:?}");
            }
        }
        let enter: serde_json::Value =
            serde_json::from_str(&key_event_params(true, 0x24, "\r", 0)).unwrap();
        assert_eq!(enter["key"], "Enter");
        assert_eq!(enter["text"], "\r");
    }
}

#[cfg(test)]
mod vk_tests {
    use super::*;
    use rightkit_automation::keys::appkit::{chord, named};

    fn vk_of(spec: &str) -> u32 {
        let (code, _) = chord(spec).unwrap();
        let last = spec
            .rsplit('+')
            .next()
            .filter(|l| !l.is_empty())
            .unwrap_or("+");
        let ch = rightkit_automation::keys::appkit::named_char(last)
            .map(String::from)
            .or_else(|| (last.chars().count() == 1).then(|| last.to_string()))
            .unwrap_or_default();
        vk(code, &ch)
    }

    #[test]
    fn named_keys_map_to_windows_vk() {
        for (n, v) in [
            ("enter", 13),
            ("tab", 9),
            ("space", 32),
            ("backspace", 8),
            ("esc", 27),
            ("left", 37),
            ("up", 38),
            ("right", 39),
            ("down", 40),
            ("home", 36),
            ("end", 35),
            ("pageup", 33),
            ("pagedown", 34),
            ("forwarddelete", 46),
        ] {
            assert_eq!(vk(named(n).unwrap(), ""), v, "{n}");
        }
    }

    #[test]
    fn function_keys_map_to_vk_f1_through_f12() {
        for n in 1..=12u32 {
            assert_eq!(vk_of(&format!("f{n}")), 111 + n, "f{n}");
        }
    }

    #[test]
    fn digits_and_letters_use_ascii_vk() {
        for d in '0'..='9' {
            assert_eq!(vk_of(&format!("cmd+{d}")), d as u32, "{d}");
        }
        for l in 'a'..='z' {
            assert_eq!(
                vk_of(&format!("ctrl+{l}")),
                l.to_ascii_uppercase() as u32,
                "{l}"
            );
        }
    }

    #[test]
    fn punctuation_uses_oem_vk_not_colliding_ascii() {
        for (spec, v) in [
            ("cmd+;", 186),
            ("cmd+=", 187),
            ("cmd+,", 188),
            ("cmd+-", 189),
            ("cmd+.", 190),
            ("cmd+/", 191),
            ("cmd+`", 192),
            ("cmd+[", 219),
            ("cmd+\\", 220),
            ("cmd+]", 221),
            ("cmd+'", 222),
            ("cmd+comma", 188),
            ("cmd+period", 190),
            ("cmd+slash", 191),
            ("cmd+minus", 189),
            ("cmd+equal", 187),
        ] {
            assert_eq!(vk_of(spec), v, "{spec}");
        }
    }

    #[test]
    fn cmd_plus_is_shifted_oem_plus() {
        let (code, flags) = chord("cmd++").unwrap();
        assert_eq!(
            flags,
            rightkit_automation::keys::appkit::FLAG_CMD
                | rightkit_automation::keys::appkit::FLAG_SHIFT
        );
        assert_eq!(vk(code, "+"), 187);
        assert_eq!(cdp_mods(flags), 4 | 8);
    }

    #[test]
    fn typed_symbols_never_collide_with_navigation_vk() {
        // Unmapped-code typed characters fall back to the character's own VK.
        assert_eq!(vk(0xFF, "!"), 49);
        assert_eq!(vk(0xFF, "%"), 53);
        assert_eq!(vk(0xFF, "'"), 222);
        assert_eq!(vk(0xFF, "("), 57);
        assert_eq!(vk(0xFF, "é"), 0);
    }

    #[test]
    fn modifier_flags_map_to_cdp_modifiers() {
        use rightkit_automation::keys::appkit::*;
        assert_eq!(cdp_mods(FLAG_ALT), 1);
        assert_eq!(cdp_mods(FLAG_CTRL), 2);
        assert_eq!(cdp_mods(FLAG_CMD), 4);
        assert_eq!(cdp_mods(FLAG_SHIFT), 8);
        assert_eq!(cdp_mods(FLAG_ALT | FLAG_CTRL | FLAG_CMD | FLAG_SHIFT), 15);
        assert_eq!(cdp_mods(0), 0);
    }

    #[test]
    fn key_event_payload_is_valid_json_with_oem_vk() {
        let v: serde_json::Value = serde_json::from_str(&key_event_params(
            true,
            0x2B,
            ",",
            rightkit_automation::keys::appkit::FLAG_CMD,
        ))
        .unwrap();
        assert_eq!(v["windowsVirtualKeyCode"], 188);
        assert_eq!(v["modifiers"], 4);
        assert_eq!(v["key"], ",");
        assert!(v.get("text").is_none());
    }
}
