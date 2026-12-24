//! Driving a launched app's page as its journeys do: polled waits, Tauri commands, shell engine
//! calls and form controls found by their label. All are methods of [`Control`]; names, labels and
//! method names come from the caller.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::control::Control;
use crate::page::{needle, ACCESSIBLE_LOCATOR_SCRIPT, FINISH_ANIMATIONS_JS};
use crate::util::{err, Error, Result};

/// Invocation slots in the page, so a late reply never answers a later call.
static CALL: AtomicU64 = AtomicU64::new(0);

/// How long a shell engine call gets to answer.
const ENGINE_REPLY: Duration = Duration::from_secs(600);

impl Control {
    /// Poll a JS function body until it returns something truthy. The error names the body and what
    /// the page shows instead. A failed evaluation (a page mid-reload) is retried.
    /// `finish_hidden_animations` is [`Control::eval_with`]'s.
    pub fn poll_js(
        &self,
        body: &str,
        timeout: Duration,
        finish_hidden_animations: bool,
    ) -> Result<Value> {
        self.poll_shown(body, body, timeout, finish_hidden_animations)
    }

    /// [`Control::eval`] with the `QA` locator ([`ACCESSIBLE_LOCATOR_SCRIPT`]) in scope.
    pub fn eval_located(&self, body: &str) -> Result<Value> {
        self.eval(&format!("{ACCESSIBLE_LOCATOR_SCRIPT}\n{body}"))
    }

    /// [`Control::poll_js`] with the `QA` locator in scope and every animation finished before each
    /// check ([`FINISH_ANIMATIONS_JS`]).
    pub fn wait_located(&self, body: &str, timeout: Duration) -> Result<Value> {
        let script = format!("{ACCESSIBLE_LOCATOR_SCRIPT}\n{FINISH_ANIMATIONS_JS}\n{body}");
        self.poll_shown(&script, body, timeout, false)
    }

    fn poll_shown(
        &self,
        script: &str,
        shown: &str,
        timeout: Duration,
        finish_hidden_animations: bool,
    ) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(v) = self.eval_with(script, finish_hidden_animations) {
                if !matches!(v, Value::Null | Value::Bool(false)) && v != json!(0) && v != json!("")
                {
                    return Ok(v);
                }
            }
            if Instant::now() > deadline {
                let seen = self
                    .eval("return location.href + ' | ' + (document.body?.innerText || '').slice(0, 400)")
                    .unwrap_or_else(|e| json!(format!("<eval failed: {e}>")));
                return err(format!(
                    "timed out after {timeout:?} waiting for: {shown}\npage: {seen}"
                ));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Run a Tauri command from the webview the way the UI does (`__TAURI_INTERNALS__.invoke`). The
    /// outer error is a command that never answered within `within`; the inner `Err` is the
    /// command's refusal, as its text or as the JSON of a structured error.
    pub fn invoke_command(
        &self,
        command: &str,
        args: &Value,
        within: Duration,
    ) -> Result<std::result::Result<Value, String>> {
        let id = CALL.fetch_add(1, Ordering::SeqCst);
        self.eval(&format!(
            "window.__qaInvoke = window.__qaInvoke || {{}}; window.__TAURI_INTERNALS__.invoke({}, {args}).then(\
             (value) => {{ window.__qaInvoke[{id}] = {{ ok: true, value }}; }}, \
             (error) => {{ window.__qaInvoke[{id}] = {{ ok: false, error: typeof error === 'string' ? error : JSON.stringify(error) }}; }}); return true;",
            Value::String(command.into()),
        ))?;
        let outcome = self.poll_js(
            &format!("return (window.__qaInvoke || {{}})[{id}] || null"),
            within,
            false,
        )?;
        Ok(if outcome["ok"] == json!(true) {
            Ok(outcome["value"].clone())
        } else {
            Err(outcome["error"].as_str().unwrap_or("").to_string())
        })
    }

    /// One call to the app's engine through the shell's `rk_shell_engine_call_tagged` command, the
    /// path the UI uses. A call refused because the engine was not up yet (nothing ran) is made
    /// again until `start_wait` has passed; any other refusal is the error.
    pub fn engine_call(&self, method: &str, params: &Value, start_wait: Duration) -> Result<Value> {
        let args = json!({ "method": method, "params": params, "tag": null });
        let deadline = Instant::now() + start_wait;
        loop {
            match self.invoke_command("rk_shell_engine_call_tagged", &args, ENGINE_REPLY)? {
                Ok(value) => return Ok(value),
                Err(error) if engine_not_up(&error) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(error) => return err(format!("engine call {method} failed: {error}")),
            }
        }
    }

    /// Real click into the field labelled `label` (a [`needle`]: label element, aria-label or
    /// placeholder), then set its value the way typing would (input and change events).
    pub fn fill_field(&self, label: &Value, text: &str, timeout: Duration) -> Result<()> {
        let selector = self.click_labelled(label, timeout)?;
        self.eval_located(&format!(
            "const e = document.querySelector({s}); const proto = e.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
             Object.getOwnPropertyDescriptor(proto, 'value').set.call(e, {t});
             e.dispatchEvent(new Event('input', {{bubbles: true}})); e.dispatchEvent(new Event('change', {{bubbles: true}})); return true;",
            s = Value::String(selector),
            t = Value::String(text.into())
        ))?;
        Ok(())
    }

    /// Choose an option of the `<select>` labelled `label`, by value or visible text.
    pub fn select_field(&self, label: &Value, option: &str, timeout: Duration) -> Result<()> {
        let selector = self.tag_labelled(label, timeout)?;
        let chosen = self.eval_located(&format!(
            "const e = document.querySelector({s}); const o = Array.from(e.options).find(o => o.value === {v} || o.text.trim() === {v});
             if (!o) return false; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(e, o.value);
             e.dispatchEvent(new Event('change', {{bubbles: true}})); return true;",
            s = Value::String(selector),
            v = Value::String(option.into())
        ))?;
        if chosen != json!(true) {
            return err(format!("no option {option:?} in {label}"));
        }
        Ok(())
    }

    /// The value of the control labelled `label`: a checkbox or switch's checked state, else its
    /// value; null when there is no such control.
    pub fn field_value(&self, label: &Value) -> Result<Value> {
        self.eval_located(&format!(
            "const e = {}; return e ? (e.type === 'checkbox' || e.getAttribute('role') === 'switch' ? (e.checked ?? e.getAttribute('aria-checked') === 'true') : e.value) : null",
            field_expr(label)
        ))
    }

    /// Real click on the control labelled `label` (checkbox, switch, radio).
    pub fn click_field(&self, label: &Value, timeout: Duration) -> Result<()> {
        self.click_labelled(label, timeout).map(|_| ())
    }

    fn tag_labelled(&self, label: &Value, timeout: Duration) -> Result<String> {
        let tagged = self.wait_located(
            &format!(
                "const e = {}; return e ? QA.tag(e) : null",
                field_expr(label)
            ),
            timeout,
        )?;
        tagged
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error(format!("no control labelled {label}")))
    }

    fn click_labelled(&self, label: &Value, timeout: Duration) -> Result<String> {
        let selector = self.tag_labelled(label, timeout)?;
        self.click_settled(&selector, "field", &[], timeout)?;
        Ok(selector)
    }
}

/// The visible form control labelled `label`: its accessible name first, then its placeholder.
fn field_expr(label: &Value) -> String {
    format!(
        "(() => {{ const want = {w}; const m = (t) => want instanceof RegExp ? want.test(t) : t.trim() === want;
           const all = Array.from(document.querySelectorAll('input,select,textarea,[role=switch],[role=checkbox],[role=radio],[role=slider]')).filter(QA.visible);
           return all.find(e => m(QA.name(e))) || all.find(e => m(e.getAttribute('placeholder') || '')) || null; }})()",
        w = needle(label)
    )
}

/// A shell refusal made before the engine could run the call: the supervisor (not the engine) says
/// it is not ready or not started.
fn engine_not_up(error: &str) -> bool {
    serde_json::from_str::<Value>(error).is_ok_and(|e| {
        e["origin"] == "supervisor"
            && matches!(e["code"].as_str(), Some("not_ready" | "engine_not_running"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_supervisor_start_up_refusal_is_retried() {
        assert!(engine_not_up(
            r#"{"code":"not_ready","message":"m","origin":"supervisor"}"#
        ));
        assert!(!engine_not_up(
            r#"{"code":"not_ready","message":"m","origin":"engine"}"#
        ));
        assert!(!engine_not_up(
            r#"{"code":"down","message":"m","origin":"supervisor"}"#
        ));
        assert!(!engine_not_up("starting"));
    }
}
