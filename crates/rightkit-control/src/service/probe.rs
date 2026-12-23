use super::native;
use rightkit_daemon::ServiceError;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::{Runtime, WebviewWindow};

pub const SECRET_SELECTORS: &str = "input[type=password],input[autocomplete*=password],input[autocomplete=one-time-code],[data-rk-secret]";

pub const MAX_WAIT_MS: u64 = 600_000;
pub const MAX_TEXT_BYTES: usize = 65_536;

const WAIT_SLICE_MS: u64 = 5_000;
const PAGE_PROBE_JS: &str = include_str!("../page_probe.js");

// Boxed: ServiceError is large (clippy result_large_err).
fn control_error(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("control_error", message))
}

fn compile(request: &Value) -> String {
    let literal = serde_json::to_string(&request.to_string()).unwrap_or_else(|_| "\"{}\"".into());
    format!("{}(JSON.parse({literal}))", PAGE_PROBE_JS.trim_end())
}

fn parse(raw: &str) -> Result<Value, Box<ServiceError>> {
    if raw.trim().is_empty() {
        return Err(control_error("the page returned no value"));
    }
    let value: Value =
        serde_json::from_str(raw).map_err(|e| control_error(format!("probe reply: {e}")))?;
    if value["error"].is_object() {
        let code = value["error"]["code"].as_str().unwrap_or("probe_error");
        let message = value["error"]["message"].as_str().unwrap_or("probe failed");
        return Err(Box::new(ServiceError::new(code, message)));
    }
    Ok(value)
}

pub fn script(mut request: Value) -> String {
    request["secret"] = json!(SECRET_SELECTORS);
    compile(&request)
}

pub fn run<R: Runtime>(win: &WebviewWindow<R>, request: Value) -> Result<Value, Box<ServiceError>> {
    let raw = native::eval(win, &script(request)).map_err(control_error)?;
    parse(&raw)
}

/// `run` for an order with a deadline: on macOS the page gets `wait`, elsewhere as `run`.
pub fn run_within<R: Runtime>(
    win: &WebviewWindow<R>,
    request: Value,
    wait: Duration,
) -> Result<Value, Box<ServiceError>> {
    #[cfg(target_os = "macos")]
    {
        let raw = native::eval_with_timeout(win, &script(request), wait).map_err(control_error)?;
        parse(&raw)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = wait;
        run(win, request)
    }
}

pub fn wait<R: Runtime>(
    win: &WebviewWindow<R>,
    mut request: Value,
    timeout_ms: u64,
) -> Result<Value, Box<ServiceError>> {
    request["secret"] = json!(SECRET_SELECTORS);
    request["op"] = json!("wait");
    let start = Instant::now();
    let elapsed = || start.elapsed().as_millis() as u64;
    loop {
        let slice = timeout_ms.saturating_sub(elapsed()).clamp(1, WAIT_SLICE_MS);
        request["sliceMs"] = json!(slice);
        let error = match native::wait_slice(
            win,
            &compile(&request),
            Duration::from_millis(slice + 3_000),
        ) {
            Ok(raw) => {
                let reply = parse(&raw)?;
                if reply["done"] == json!(true) {
                    return Ok(json!({
                        "ok": true,
                        "matched": true,
                        "which": reply["which"],
                        "elapsedMs": elapsed(),
                    }));
                }
                reply["error"].clone()
            }
            Err(e) => json!(e),
        };
        if elapsed() >= timeout_ms {
            return Ok(json!({
                "ok": true,
                "matched": false,
                "which": -1,
                "error": error,
                "elapsedMs": elapsed(),
            }));
        }
    }
}

/// The page's answer to run-time code and to a script from another address (`page_probe.js`).
pub fn script_policy<R: Runtime>(win: &WebviewWindow<R>) -> Result<Value, Box<ServiceError>> {
    const DECIDE_MS: u64 = 15_000;
    let request = json!({"op": "script_policy", "sliceMs": DECIDE_MS});
    let wait = Duration::from_millis(DECIDE_MS + 3_000);
    let raw = native::wait_slice(win, &compile(&request), wait).map_err(control_error)?;
    parse(&raw)
}

pub fn truncate_text(text: &mut String) -> bool {
    if text.len() <= MAX_TEXT_BYTES {
        return false;
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

pub fn cap_matches(reply: &mut Value) {
    let Some(matches) = reply.get_mut("matches").and_then(Value::as_array_mut) else {
        return;
    };
    for m in matches {
        let Some(text) = m.get("text").and_then(Value::as_str) else {
            continue;
        };
        let mut owned = text.to_string();
        if truncate_text(&mut owned) {
            m["text"] = json!(owned);
            m["truncated"] = json!(true);
        }
    }
}

/// WebView2 discards presses and keys, but not mouse moves, until a new page has painted, and still
/// reports them as sent. Waits for the first paint; a page this old accepts input without one.
#[cfg(windows)]
pub fn await_first_paint<R: Runtime>(win: &WebviewWindow<R>) -> Result<(), Box<ServiceError>> {
    const ACCEPTS_INPUT: &str = "String(performance.now() > 1500 || \
        (document.readyState !== 'loading' && performance.getEntriesByType('paint').length > 0))";
    let deadline = Instant::now() + Duration::from_secs(3);
    while native::eval(win, ACCEPTS_INPUT).map_err(control_error)? != "true" {
        if Instant::now() >= deadline {
            return Err(control_error(
                "the page has not painted, so no input was sent".to_string(),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::SECRET_SELECTORS;

    #[test]
    fn secret_selectors_cover_credentials() {
        for s in ["input[type=password]", "one-time-code", "data-rk-secret"] {
            assert!(SECRET_SELECTORS.contains(s), "{s}");
        }
    }
}
