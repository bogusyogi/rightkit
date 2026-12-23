//! A tester's session on an app through `right-ctl qa`. It only looks and acts as a person would:
//! it reads what the page shows, clicks, types, waits and takes screenshots. The caller names the
//! app, the `right-ctl` program, the app executable and the evidence folder; every selector, word
//! and journey comes from the caller.
//!
//! Opening a session launches the app with `right-ctl qa open --exe`; dropping it closes the app
//! with `right-ctl qa close`, and a failed close panics unless the thread is already panicking.

use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

/// What a session needs from its caller. Every path must be absolute and must exist.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// The app's id for `right-ctl qa --app`.
    pub app: String,
    /// The `right-ctl` executable.
    pub right_ctl: PathBuf,
    /// The app executable that `right-ctl qa open --exe` launches.
    pub app_exe: PathBuf,
    /// The folder that receives one sub-folder per journey, holding its screenshots.
    pub evidence_root: PathBuf,
}

fn right_ctl(
    config: &SessionConfig,
    verb: &str,
    extra: &[&str],
    steps: &Value,
) -> Result<Value, String> {
    let mut child = rightkit_child_process::command_std(&config.right_ctl)
        .args(["qa", verb, "--app", config.app.as_str()])
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("right-ctl: {e}"))?;
    let mut stdin = child.stdin.take().expect("right-ctl stdin");
    if verb == "do" {
        stdin
            .write_all(steps.to_string().as_bytes())
            .map_err(|e| format!("right-ctl stdin: {e}"))?;
    }
    drop(stdin);
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("right-ctl qa {verb}: {}", error.trim()));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("right-ctl qa {verb}: {e}"))
}

/// One tester session. Opening it launches the app on its data; dropping it closes the app and
/// checks that the close succeeded.
pub struct Session {
    config: SessionConfig,
    evidence: PathBuf,
}

impl Session {
    /// Opens a session for `journey`: its evidence folder is `evidence_root/journey`.
    pub fn open(config: &SessionConfig, journey: &str) -> Self {
        let evidence = config.evidence_root.join(journey);
        std::fs::create_dir_all(&evidence).expect("evidence folder");
        let app = config.app_exe.to_str().expect("a UTF-8 path");
        let session = Self {
            config: config.clone(),
            evidence,
        };
        right_ctl(config, "open", &["--exe", app], &Value::Null)
            .unwrap_or_else(|e| panic!("{e}"));
        session
    }

    fn order(&self, method: &str, params: Value) -> Value {
        let replies = right_ctl(
            &self.config,
            "do",
            &[],
            &json!([{ "method": method, "params": params }]),
        )
        .unwrap_or_else(|e| panic!("{method}: {e}"));
        let reply = &replies[0];
        assert_eq!(reply["ok"], true, "{method} {params}: {reply}");
        reply["result"].clone()
    }

    /// Waits until `selector` is `state` ("visible", "absent", "enabled" and so on).
    pub fn wait(&self, selector: &str, state: &str, limit: Duration) {
        self.until(json!({ "selector": selector, "state": state }), limit);
    }

    /// Waits until the field `selector` holds exactly `text`.
    pub fn wait_value(&self, selector: &str, text: &str, limit: Duration) {
        let condition = json!({ "selector": selector, "state": "value", "equals": text });
        self.until(condition, limit);
    }

    fn until(&self, mut condition: Value, limit: Duration) {
        let limit_ms = u64::try_from(limit.as_millis()).expect("a short wait");
        condition["timeoutMs"] = json!(limit_ms.min(50_000));
        // One order may take a minute at most, so a longer wait is several.
        for _ in 0..=limit_ms / 50_000 {
            if self.order("wait", condition.clone())["matched"] == true {
                return;
            }
        }
        self.screenshot("timed-out");
        panic!("not true within {limit:?}: {condition}");
    }

    pub fn click(&self, selector: &str) {
        self.wait(selector, "visible", Duration::from_secs(30));
        self.order("click", json!({ "selector": selector }));
    }

    /// Clicks the one element that shows exactly `text`.
    pub fn click_text(&self, text: &str) {
        self.order("click", json!({ "text": text }));
    }

    /// Types `text` into the field and waits until it is all there: the order returns once the
    /// keys are posted, before the page has them.
    pub fn type_into(&self, selector: &str, text: &str) {
        self.click(selector);
        self.order("type", json!({ "text": text }));
        self.wait_value(selector, text, Duration::from_secs(20));
    }

    /// The text of every element `selector` names, as the page shows it.
    pub fn texts(&self, selector: &str) -> Vec<String> {
        let reply = self.order("dom", json!({ "selector": selector, "all": true }));
        let matches = reply["matches"].as_array().expect("matches");
        matches
            .iter()
            .map(|m| m["text"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// Saves what the window shows, for the person who judges the run.
    pub fn screenshot(&self, name: &str) {
        let reply = self.order("screenshot", json!({}));
        let taken = reply["path"].as_str().expect("screenshot path");
        let picture = std::fs::read(taken).expect("screenshot file");
        rightkit_fs::atomic_write(&self.evidence.join(format!("{name}.png")), &picture)
            .expect("evidence file");
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        match right_ctl(&self.config, "close", &[], &Value::Null) {
            Ok(report) => eprintln!("closed: {report}"),
            Err(error) if std::thread::panicking() => eprintln!("NOT RESTORED: {error}"),
            Err(error) => panic!("NOT RESTORED: {error}"),
        }
    }
}
