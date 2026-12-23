//! Helpers that desktop journeys share: the failure wrapper with its evidence, clicks at a selector's
//! point with a retry budget, frame-aware page-script builders, file polls and byte checks, the OS
//! clipboard, and ZIP fixtures. Selectors, copy, expectations and verdicts stay in the app; they come
//! in as arguments here. The page scripts are function bodies returning JSON-serialisable values, run
//! through `Control::eval` / `Control::wait_eval`.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::control::Control;
use crate::harness::Scenario;
use crate::workspace::QaWorkspace;

/// How one journey reports a failure: its label, an optional JS function body whose JSON string
/// result is printed as the page state, and the environment variable that turns failure screenshots
/// on when it is set to `1` (the screenshots are audit evidence only).
pub struct Fail {
    pub label: &'static str,
    pub state_js: Option<&'static str>,
    pub visual_env: &'static str,
}

impl Fail {
    /// Fails the scenario with the page's recent errors, the app log tail and the failure evidence
    /// file. `_ws` is kept so that journeys call it with the same arguments they always have.
    pub fn fail(
        &self,
        ctl: &Control,
        _ws: &QaWorkspace,
        sc: &Scenario,
        what: &str,
        detail: &str,
    ) -> ! {
        let visual = std::env::var(self.visual_env)
            .map(|v| v == "1")
            .unwrap_or(false);
        // `failure_evidence` writes `<dir>/FAIL-failure.json` (url, page errors, log tail, screenshot
        // path) and returns its path; the PNG is only written in a visual run.
        let evidence = match ctl.failure_evidence(sc.dir(), "FAIL", visual) {
            Ok(path) => {
                let shot = sc.dir().join("FAIL-failure.png");
                if shot.is_file() {
                    sc.keep("failure", &shot);
                }
                std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| format!("unreadable {}: {e}", path.display()))
            }
            Err(e) => format!("failure evidence unavailable: {}", e.0),
        };
        let state = match self.state_js {
            Some(js) => format!(
                "\nstate: {}",
                ctl.eval(js).map(|v| v.to_string()).unwrap_or_default()
            ),
            None => String::new(),
        };
        panic!(
            "{} scenario failed at: {what}\n{detail}{state}\n{}",
            self.label, evidence
        );
    }
}

/// JS (a function body) returning the viewport centre of the first `selector` match whose `attr`
/// value, separators normalised to `/`, ends with `suffix`. The match is scrolled into view first; it
/// returns null while the element is missing or not fully inside the viewport.
pub fn point_of_js(selector: &str, attr: &str, suffix: &str) -> String {
    format!(
        "return (() => {{ const el = [...document.querySelectorAll({sel})].find((n) => (n.getAttribute({attr}) ?? '').replace(/\\\\/g, '/').endsWith({suffix})); \
         if (!el) return null; el.scrollIntoView({{block: 'center', inline: 'nearest'}}); const r = el.getBoundingClientRect(); \
         if (r.width <= 0 || r.height <= 0 || r.top < 0 || r.bottom > innerHeight) return null; return [r.left + r.width / 2, r.top + r.height / 2]; }})()",
        sel = json!(selector),
        attr = json!(attr),
        suffix = json!(suffix),
    )
}

/// Clicks the element `point_js` finds and waits until `done_js` is truthy. The first click into a
/// hidden WebView2 can be spent on activating the surface, and a row can shift while the sidebar is
/// still scrolling to the revealed file, so the point is re-read and the click repeated (never more
/// than three real clicks) until the state is reached.
pub fn click_until(
    f: &Fail,
    ctl: &Control,
    ws: &QaWorkspace,
    sc: &Scenario,
    what: &str,
    point_js: &str,
    done_js: &str,
) {
    for _ in 0..3 {
        if ctl.eval(done_js).unwrap_or(serde_json::Value::Null) == json!(true) {
            return;
        }
        let point = ctl
            .wait_eval(point_js, Duration::from_secs(20))
            .unwrap_or_else(|e| f.fail(ctl, ws, sc, &format!("locate {what}"), &e.0));
        let (x, y) = (
            point[0].as_f64().unwrap_or(0.0),
            point[1].as_f64().unwrap_or(0.0),
        );
        ctl.click(x, y, "left", 1)
            .unwrap_or_else(|e| f.fail(ctl, ws, sc, &format!("click {what}"), &e.0));
        if ctl.wait_eval(done_js, Duration::from_secs(8)).is_ok() {
            return;
        }
    }
    f.fail(ctl, ws, sc, what, "state never reached after three clicks");
}

/// JS (function body): the parent-viewport centre of `selector` inside the `frame` iframe, or null.
pub fn frame_point_js(frame: &str, selector: &str) -> String {
    format!(
        "return (() => {{ try {{ const f = document.querySelector({frame}); \
         const el = f?.contentDocument?.querySelector({sel}); if (!el) return null; \
         const fr = f.getBoundingClientRect(); const r = el.getBoundingClientRect(); \
         if (r.width <= 0 || r.height <= 0) return null; \
         return [fr.left + r.left + r.width / 2, fr.top + r.top + r.height / 2]; }} \
         catch (e) {{ return null; }} }})()",
        frame = json!(frame),
        sel = json!(selector),
    )
}

/// JS (function body): the parent-viewport centre of `selector`, looked up in the parent document
/// first and then in the `frame` iframe document, or null.
pub fn any_point_js(frame: &str, selector: &str) -> String {
    format!(
        "return (() => {{ try {{ const el = document.querySelector({sel}); \
         if (el) {{ const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; }} \
         const f = document.querySelector({frame}); const inner = f?.contentDocument?.querySelector({sel}); if (!inner) return null; \
         const fr = f.getBoundingClientRect(); const r = inner.getBoundingClientRect(); \
         return [fr.left + r.left + r.width / 2, fr.top + r.top + r.height / 2]; }} \
         catch (e) {{ return null; }} }})()",
        sel = json!(selector),
        frame = json!(frame),
    )
}

/// JS (function body): truthy while `selector` exists in the parent document or the `frame` iframe.
pub fn any_exists_js(frame: &str, selector: &str) -> String {
    format!(
        "return (() => {{ try {{ return !!document.querySelector({sel}) || !!document.querySelector({frame})?.contentDocument?.querySelector({sel}); }} catch (e) {{ return false; }} }})()",
        sel = json!(selector),
        frame = json!(frame),
    )
}

/// JS (function body): sets the value of the `selector` input (parent document first, then the
/// `frame` iframe) through the native setter and fires `input`, so React's onChange runs as for a user
/// edit. Returns false when no element matches.
pub fn set_any_input_js(frame: &str, selector: &str, value: &str) -> String {
    format!(
        "return (() => {{ try {{ const el = document.querySelector({sel}) ?? document.querySelector({frame})?.contentDocument?.querySelector({sel}); \
         if (!el) return false; const w = el.ownerDocument.defaultView; \
         Object.getOwnPropertyDescriptor(w.HTMLInputElement.prototype, 'value').set.call(el, {val}); \
         el.dispatchEvent(new w.Event('input', {{bubbles: true}})); return true; }} catch (e) {{ return false; }} }})()",
        sel = json!(selector),
        frame = json!(frame),
        val = json!(value),
    )
}

/// An element of the page, or of the document inside the iframe `frame`.
#[derive(Clone, Copy, Debug)]
pub struct FrameElement<'a> {
    pub frame: &'a str,
    pub selector: &'a str,
}

/// Clicks the point [`any_point_js`] finds for `target` until `done` is truthy, at most three
/// clicks, as [`click_until`] does.
pub fn click_any_until(
    f: &Fail,
    ctl: &Control,
    ws: &QaWorkspace,
    sc: &Scenario,
    what: &str,
    target: FrameElement<'_>,
    done: &str,
) {
    for _ in 0..3 {
        let point = ctl
            .wait_eval(
                &any_point_js(target.frame, target.selector),
                Duration::from_secs(20),
            )
            .unwrap_or_else(|e| f.fail(ctl, ws, sc, &format!("locate {what}"), &e.0));
        ctl.click(
            point[0].as_f64().unwrap_or(0.0),
            point[1].as_f64().unwrap_or(0.0),
            "left",
            1,
        )
        .unwrap_or_else(|e| f.fail(ctl, ws, sc, &format!("click {what}"), &e.0));
        if ctl.wait_eval(done, Duration::from_secs(8)).is_ok() {
            return;
        }
    }
    f.fail(ctl, ws, sc, what, "state never reached after three clicks");
}

/// What a file must come to hold: the step's name and the text a failure shows.
#[derive(Clone, Copy, Debug)]
pub struct FileGoal<'a> {
    pub what: &'a str,
    pub expected: &'a str,
}

/// Polls the file until `ready` accepts its text (60 s deadline) and returns the text. On timeout the
/// failure shows `goal.expected` and the file as it is.
pub fn wait_file(
    f: &Fail,
    ctl: &Control,
    ws: &QaWorkspace,
    sc: &Scenario,
    path: &Path,
    goal: FileGoal<'_>,
    ready: impl Fn(&str) -> bool,
) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if ready(text.as_str()) {
            return text;
        }
        if Instant::now() > deadline {
            f.fail(
                ctl,
                ws,
                sc,
                goal.what,
                &format!("expected: {}\nactual file:\n{text}", goal.expected),
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// `Ok` when the file at `path` holds exactly `expected`; otherwise the detail to report: the file's
/// bytes, or the read error.
pub fn check_unchanged(path: &Path, expected: &str) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("re-read {}: {e}", path.display()))?;
    if bytes == expected.as_bytes() {
        Ok(())
    } else {
        Err(format!("{bytes:?}"))
    }
}

/// Fails the scenario with `what` unless the file at `path` still holds exactly `expected`.
pub fn assert_file_unchanged(
    f: &Fail,
    ctl: &Control,
    ws: &QaWorkspace,
    sc: &Scenario,
    path: &Path,
    expected: &str,
    what: &str,
) {
    if let Err(detail) = check_unchanged(path, expected) {
        f.fail(ctl, ws, sc, what, &detail);
    }
}

/// The OS clipboard as text: `pbpaste` on macOS, `Get-Clipboard` on Windows. Empty when the read fails.
#[cfg(target_os = "macos")]
pub fn read_clipboard() -> String {
    crate::desktop_mac::read_clipboard()
}

/// Puts `value` on the OS clipboard: `pbcopy` on macOS, `Set-Clipboard` on Windows.
#[cfg(target_os = "macos")]
pub fn write_clipboard(value: &str) -> Result<(), String> {
    crate::desktop_mac::copy_clipboard(value)
}

#[cfg(windows)]
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs a PowerShell command with no console window, bounded by [`CLIPBOARD_TIMEOUT`].
#[cfg(windows)]
fn powershell(script: &str, env: &[(&str, &str)]) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(0x0800_0000);
    for (key, value) in env {
        cmd.env(key, value);
    }
    crate::process::output_bounded(&mut cmd, CLIPBOARD_TIMEOUT)
        .map_err(|e| format!("powershell: {e}"))?
        .ok_or_else(|| "powershell timed out".to_string())
}

#[cfg(windows)]
pub fn read_clipboard() -> String {
    match powershell("Get-Clipboard -Raw", &[]) {
        Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
        Err(_) => String::new(),
    }
}

#[cfg(windows)]
pub fn write_clipboard(value: &str) -> Result<(), String> {
    // The value travels in an environment variable, so no quoting of the script is needed.
    let out = powershell(
        "Set-Clipboard -Value $env:QA_CLIPBOARD_VALUE",
        &[("QA_CLIPBOARD_VALUE", value)],
    )?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("Set-Clipboard exited with {}", out.status))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn read_clipboard() -> String {
    panic!("the journey clipboard helpers cover macOS and Windows only")
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn write_clipboard(_value: &str) -> Result<(), String> {
    panic!("the journey clipboard helpers cover macOS and Windows only")
}

/// A ZIP of STORED (method 0) entries in the order given; a name ending in `/` with no bytes is a
/// directory entry. Same rules and limits as `rightkit_fs::zip::stored_zip_bytes`.
pub fn stored_zip(entries: &[(&str, &[u8])]) -> std::io::Result<Vec<u8>> {
    rightkit_fs::zip::stored_zip_bytes(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rightkit-qa-journey-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("file.bin");
        std::fs::write(&path, bytes).expect("write temp file");
        path
    }

    #[test]
    fn unchanged_file_passes_and_a_changed_one_reports_its_bytes() {
        let path = temp_file("unchanged", b"<p>x</p>");
        assert_eq!(check_unchanged(&path, "<p>x</p>"), Ok(()));
        let detail = check_unchanged(&path, "<p>y</p>").expect_err("changed bytes refused");
        assert!(detail.starts_with('['), "bytes are listed: {detail}");
    }

    #[test]
    fn a_missing_file_is_a_failure_not_a_pass() {
        let path = std::env::temp_dir().join("rightkit-qa-journey-no-such-file.bin");
        let _ = std::fs::remove_file(&path);
        let detail = check_unchanged(&path, "").expect_err("missing file refused");
        assert!(detail.starts_with("re-read "), "read error named: {detail}");
    }

    #[test]
    fn point_script_names_the_selector_attribute_and_suffix() {
        let js = point_of_js("aside [data-row]", "data-path", "/docs/a \"b\".md");
        assert!(js.contains("\"aside [data-row]\""));
        assert!(js.contains("\"data-path\""));
        // The suffix is JSON-escaped, so a quote cannot end the script's string early.
        assert!(js.contains("\"/docs/a \\\"b\\\".md\""));
        assert!(js.contains("replace(/\\\\/g, '/')"));
    }

    #[test]
    fn frame_scripts_use_the_given_frame_and_selector() {
        let frame = "iframe[title=\"Preview\"]";
        for js in [
            frame_point_js(frame, "#target"),
            any_point_js(frame, "#target"),
            any_exists_js(frame, "#target"),
            set_any_input_js(frame, "#target", "v\"1"),
        ] {
            assert!(
                js.contains("querySelector(\"#target\")"),
                "selector in {js}"
            );
            assert!(
                js.contains("querySelector(\"iframe[title=\\\"Preview\\\"]\")"),
                "frame in {js}"
            );
        }
        assert!(set_any_input_js(frame, "#t", "v\"1").contains("\"v\\\"1\""));
    }

    #[test]
    fn stored_zip_round_trips_its_entries_and_refuses_a_directory_with_bytes() {
        let bytes = stored_zip(&[("a/", &b""[..]), ("a/b.txt", &b"hello"[..])]).expect("zip");
        let path = temp_file("zip", &bytes);
        let entries = rightkit_fs::zip::read_zip(&path).expect("read back");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].0, "a/b.txt");
        assert_eq!(entries[1].1, b"hello");
        assert!(stored_zip(&[("dir/", &b"not empty"[..])]).is_err());
    }
}
