//! A desktop host's calls to the engine: the resident's status and build operations, bounded CLI
//! calls, and the status, log, freshness, note, review and receipt views built from them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_child_process::{run_with_stdin, RunOptions, RunOutput};
use rightkit_context_client::{ClientError, ResidentClient};
use rightkit_context_protocol::{EmbedArgs, EmbedDataV1, EmbedRole, ResidentOp};
use rightkit_daemon::tool_handover::last_plain_line;
use serde_json::{json, Value};

const RESIDENT_UNAVAILABLE: &str = "membrane_resident_unavailable";
pub const OVER_SNAPSHOT_LIMIT: &str = "over_snapshot_limit";

/// The host's words for [`HostClient::status`].
#[derive(Clone, Copy)]
pub struct StatusWords {
    pub not_installed: &'static str,
    pub stopped: &'static str,
}

#[derive(Clone, Copy)]
pub struct ViewLimits {
    pub default_lines: usize,
    pub max_lines: usize,
    pub tail_bytes: u64,
    pub line_chars: usize,
    pub default_notes: usize,
    pub max_notes: usize,
    pub title_chars: usize,
    pub max_receipts: usize,
    pub recent_receipts: usize,
    pub cli_deadline: Duration,
    pub cli_cap: usize,
}

/// What became of a resident build.
pub enum Build {
    Built,
    OverLimit(String),
    RetryLater(String),
    Failed(String),
}

/// Ask the resident that `binary` serves under `state` to build `root`.
pub fn resident_build(
    binary: &Path,
    state: Option<PathBuf>,
    root: &Path,
    deadline: Duration,
) -> Build {
    let Some(state) = state else {
        return Build::RetryLater("no state folder".into());
    };
    let suite = match rightkit_daemon::Suite::at(state) {
        Ok(suite) => suite,
        Err(error) => return Build::Failed(error.to_string()),
    };
    let args = json!({"query": ["build"], "cwd": root.to_string_lossy(), "sizeCheck": true});
    let answer = ResidentClient::connect_to(suite, binary.to_path_buf(), deadline, deadline)
        .and_then(|client| client.call(ResidentOp::Blueprint, args));
    let Err(error) = answer else {
        return Build::Built;
    };
    let message = error.message().to_string();
    match &error {
        ClientError::Refused { code, .. } if code == OVER_SNAPSHOT_LIMIT => {
            Build::OverLimit(message)
        }
        ClientError::Refused {
            code, retryable, ..
        } if code != RESIDENT_UNAVAILABLE && !retryable => Build::Failed(message),
        ClientError::Protocol { .. } => Build::Failed(message),
        _ => Build::RetryLater(message),
    }
}

/// Runs the engine once within `options`; the error says why it gave no exit status.
pub(crate) fn run_bounded(
    binary: &Path,
    args: &[String],
    stdin: &[u8],
    options: &RunOptions,
) -> Result<RunOutput, String> {
    let done = run_with_stdin(binary, args, stdin, options)
        .map_err(|e| format!("Membrane could not be started: {e}"))?;
    if done.timed_out {
        return Err("Membrane did not answer in time".into());
    }
    Ok(done)
}

/// One host's view of the engine, made for each call.
pub struct HostClient {
    pub binary: Option<PathBuf>,
    /// The engine's state folder.
    pub state: Option<PathBuf>,
    /// Removes secrets from text shown to a person.
    pub redact: fn(&str) -> String,
    pub limits: ViewLimits,
}

fn unavailable(extra: Value, reason: String) -> Value {
    let mut out = extra;
    out["available"] = json!(false);
    out["reason"] = json!(reason);
    out
}

fn first_str<'a>(row: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|k| row.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
}

fn classify(
    state: &str,
    model: &Value,
    error: Option<&str>,
    words: StatusWords,
) -> (&'static str, String) {
    if let Some(reason) = state.strip_prefix("latched:") {
        return (
            "fault",
            format!(
                "Membrane is latched after repeated exits: {}",
                reason.trim()
            ),
        );
    }
    match state {
        "not installed" => return ("fault", words.not_installed.to_string()),
        "starting" => return ("temporary", "Membrane is starting".to_string()),
        "stopped" => return ("temporary", words.stopped.to_string()),
        _ => {}
    }
    if let Some(error) = error {
        let lower = error.to_lowercase();
        let transient = [
            "deadline",
            "timed out",
            "timeout",
            "busy",
            "unavailable",
            "did not answer",
        ]
        .iter()
        .any(|kind| lower.contains(kind));
        return if transient {
            (
                "temporary",
                format!("Membrane did not answer in time: {error}"),
            )
        } else {
            ("fault", format!("Membrane status request failed: {error}"))
        };
    }
    let Some(code) = model.get("state").and_then(Value::as_str) else {
        return ("ok", "Membrane reports no model state".to_string());
    };
    let reason = model
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or(code)
        .to_string();
    match code {
        "ready" | "not_shipped" | "off" | "not_requested" => ("ok", reason),
        "downloading" | "loading" | "fetch_failed" | "in_use" => ("temporary", reason),
        "verify_failed" | "runtime_missing" | "load_failed" => ("fault", reason),
        _ => (
            "fault",
            format!("unrecognised model state {code}: {reason}"),
        ),
    }
}

impl HostClient {
    fn health(&self) -> Result<Value, String> {
        let binary = self.binary.clone().ok_or("not installed")?;
        let state = self.state.clone().ok_or("no state folder")?;
        let suite = rightkit_daemon::Suite::at(state).map_err(|e| e.to_string())?;
        ResidentClient::connect_to(
            suite,
            binary,
            Duration::from_secs(2),
            Duration::from_secs(3),
        )
        .and_then(|client| client.call(ResidentOp::Status, json!({})))
        .map_err(|e| e.message().to_string())
    }

    /// Vectors for `texts` from the resident's one search model, with its pipeline id. `None`
    /// whenever it cannot answer at once: not running, loading, occupied or refusing. Loads an
    /// unloaded model for later calls, so call only while the user's own switch is on.
    pub fn embed(&self, texts: &[&str], query: bool) -> Option<(String, Vec<Vec<f32>>)> {
        let suite = rightkit_daemon::Suite::at(self.state.clone()?).ok()?;
        let client = ResidentClient::connect_to(
            suite,
            self.binary.clone()?,
            Duration::from_millis(500),
            Duration::from_secs(5),
        )
        .ok()?;
        let args = EmbedArgs {
            role: if query {
                EmbedRole::Query
            } else {
                EmbedRole::Document
            },
            texts: texts.iter().map(|text| (*text).to_owned()).collect(),
            load: true,
        };
        let data = client
            .call(ResidentOp::Embed, serde_json::to_value(args).ok()?)
            .ok()?;
        let data: EmbedDataV1 = serde_json::from_value(data).ok()?;
        Some((data.pipeline, data.vectors))
    }

    /// The supervisor's status word `state` with what the resident reports.
    pub fn status(&self, state: &str, words: StatusWords) -> Value {
        let latch = state.strip_prefix("latched:").map(|r| r.trim().to_string());
        let (health, error) = match self.health() {
            Ok(health) => (Some(health), None),
            Err(error) => (None, Some(error)),
        };
        let field = |key: &str| health.as_ref().and_then(|h| h.get(key)).cloned();
        let model = field("model").unwrap_or(Value::Null);
        let (class, reason) = classify(state, &model, error.as_deref(), words);
        let availability = json!({ "state": class, "reason": reason });
        json!({
            "state": state,
            "running": state == "running",
            "pid": field("pid").unwrap_or(Value::Null),
            "uptimeSecs": field("uptimeSecs").unwrap_or(Value::Null),
            "model": model,
            "availability": availability,
            "lastError": latch.clone().or_else(|| error.clone()),
            "health": if health.is_some() { "ok" } else { "unreachable" },
            "healthError": error,
        })
    }

    /// The last lines of the engine's log at `path`, redacted.
    pub fn logs(&self, path: Option<PathBuf>, lines: Option<usize>) -> Value {
        let want = lines
            .unwrap_or(self.limits.default_lines)
            .clamp(1, self.limits.max_lines);
        let missing = || json!({ "lines": [], "count": 0, "truncated": false, "available": false });
        let Some(path) = path else {
            return missing();
        };
        let Ok(file) = std::fs::File::open(&path) else {
            return missing();
        };
        let Ok((lines, truncated)) =
            rightkit_logs::read_last_lines(file, self.limits.tail_bytes, want, usize::MAX)
        else {
            return missing();
        };
        let rows: Vec<String> = lines
            .iter()
            .map(|line| self.redacted(line, self.limits.line_chars))
            .collect();
        json!({ "count": rows.len(), "lines": rows, "truncated": truncated, "available": true })
    }

    pub fn freshness(&self) -> Value {
        let health = match self.health() {
            Ok(health) => health,
            Err(error) => {
                return json!({
                    "projects": [], "watcherState": null, "coverage": null, "freshness": null,
                    "reason": format!("Membrane did not answer: {error}"),
                });
            }
        };
        let blueprint = health.get("blueprint").cloned().unwrap_or(Value::Null);
        let projects: Vec<Value> = blueprint
            .get("watcherIdentity")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        json!({
                            "root": row.get("root").cloned().unwrap_or(Value::Null),
                            "generationId": row.get("generationId").cloned().unwrap_or(Value::Null),
                            "complete": row.get("complete").cloned().unwrap_or(Value::Null),
                            "eventSequence": row.get("eventSequence").cloned().unwrap_or(Value::Null),
                            "lastEvent": row.get("lastEvent").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let reason = projects.is_empty().then(|| {
            match blueprint.get("watcherState").and_then(Value::as_str) {
                Some("not_configured") => "no repository is enrolled".to_string(),
                Some(other) => format!("the repository watcher reports {other}"),
                None => "the health report carries no repository freshness".to_string(),
            }
        });
        json!({
            "projects": projects,
            "watcherState": blueprint.get("watcherState").cloned().unwrap_or(Value::Null),
            "coverage": blueprint.get("watcherCoverage").cloned().unwrap_or(Value::Null),
            "coverageReport": blueprint.get("coverageReport").cloned().unwrap_or(Value::Null),
            "freshness": health.get("freshness").cloned().unwrap_or(Value::Null),
            "reason": reason,
        })
    }

    fn json_stdin(&self, args: &[&str], stdin: &[u8]) -> Result<Value, String> {
        let binary = self.binary.as_deref().ok_or("Membrane is not installed")?;
        let options = RunOptions::new(self.limits.cli_deadline)
            .stdout_cap(self.limits.cli_cap)
            .stderr_cap(64 * 1024);
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let done = run_bounded(binary, &args, stdin, &options)?;
        if !done.status.success() {
            return Err(match last_plain_line(&done.stderr.bytes, usize::MAX) {
                Some(line) => format!("Membrane refused: {}", self.redacted(&line, 300)),
                None => "Membrane did not return a usable answer".into(),
            });
        }
        if done.stdout.truncated {
            return Err("Membrane did not return a usable answer".into());
        }
        let text = String::from_utf8_lossy(&done.stdout.bytes);
        text.lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .find(|v| v.is_object() || v.is_array())
            .ok_or_else(|| "Membrane returned no JSON".to_string())
    }

    fn json(&self, args: &[&str]) -> Result<Value, String> {
        self.json_stdin(args, &[])
    }

    /// `text` without its secrets, then cut: a secret cut in half would not be recognised.
    fn redacted(&self, text: &str, chars: usize) -> String {
        (self.redact)(text).chars().take(chars).collect()
    }

    fn cut_redacted(&self, text: &str) -> String {
        self.redacted(text, self.limits.title_chars)
    }

    /// The newest remembered notes.
    pub fn memory(&self, limit: Option<usize>) -> Value {
        let want = limit
            .unwrap_or(self.limits.default_notes)
            .clamp(1, self.limits.max_notes);
        let empty = json!({ "count": 0, "notes": [] });
        let window = (want * 10).max(200).to_string();
        let doc = match self.json(&["memory", "list", "--json", "--limit", &window]) {
            Ok(doc) => doc,
            Err(reason) => return unavailable(empty, reason),
        };
        let items = doc
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let ts_of = |row: &Value| {
            [
                "updated_at",
                "updatedAt",
                "created_at",
                "createdAt",
                "ts_ms",
                "ts",
            ]
            .iter()
            .find_map(|k| row.get(*k).and_then(Value::as_i64))
        };
        let mut rows: Vec<(Option<i64>, &Value)> = items.iter().map(|r| (ts_of(r), r)).collect();
        rows.sort_by_key(|a| std::cmp::Reverse(a.0));
        let notes: Vec<Value> = rows
            .into_iter()
            .take(want)
            .map(|(ts, row)| {
                let title = first_str(row, &["title", "name"])
                    .map(str::to_string)
                    .or_else(|| {
                        first_str(row, &["text", "content", "body"])
                            .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
                            .map(str::to_string)
                    });
                json!({
                    "id": row.get("id").map_or(Value::Null, |v| match v.as_str() {
                        Some(s) => json!(self.cut_redacted(s)),
                        None => v.clone(),
                    }),
                    "ts": ts,
                    "title": title.map(|t| self.cut_redacted(&t)),
                    "repository": first_str(row, &["repository", "repo", "scope"])
                        .map(|s| self.cut_redacted(s)),
                })
            })
            .collect();
        json!({ "available": true, "reason": null, "count": notes.len(), "notes": notes })
    }

    pub fn review(&self) -> Value {
        match self.json(&["memory", "review-list"]) {
            Ok(doc) => doc,
            Err(reason) => unavailable(json!({ "total": 0, "items": [] }), reason),
        }
    }

    pub fn review_decide(
        &self,
        id: &str,
        decision: &str,
        reason: Option<&str>,
        corrected: Option<&str>,
        reviewed_line_sha256: Option<&str>,
    ) -> Result<Value, String> {
        let mut args = vec![
            "memory".to_string(),
            "review-decide".to_string(),
            format!("--id={id}"),
            format!("--decision={decision}"),
        ];
        if let Some(digest) = reviewed_line_sha256 {
            args.push(format!("--reviewed-line-sha256={digest}"));
        }
        if let Some(reason) = reason {
            args.push(format!("--reason={reason}"));
        }
        if corrected.is_some() {
            args.push("--corrected-stdin".to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.json_stdin(&refs, corrected.unwrap_or_default().as_bytes())
    }

    pub fn review_prepare(&self) -> Result<Value, String> {
        self.json(&["memory", "review-prepare"])
    }

    /// The revoked transcript sources the engine still has rows of; `None` when it cannot say.
    pub fn transcript_revocations_pending(&self) -> Option<Vec<String>> {
        let status = self.json(&["history", "status", "--json"]).ok()?;
        status.get("revocationsPending")?.as_array().map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect()
        })
    }

    /// Totals and the latest of the context receipts.
    pub fn receipts(&self) -> Value {
        let empty = json!({ "receipts": 0, "byState": {}, "byEvent": {}, "sessions": 0, "last": null, "recent": [] });
        let doc = match self.json(&["receipts", "list", "--json"]) {
            Ok(doc) => doc,
            Err(reason) => return unavailable(empty, reason),
        };
        let Some(all) = doc.as_array() else {
            return unavailable(empty, "Membrane returned no receipt list".into());
        };
        let rows = &all[all.len().saturating_sub(self.limits.max_receipts)..];
        let mut by_state = serde_json::Map::new();
        let mut by_event = serde_json::Map::new();
        let mut sessions = std::collections::HashSet::new();
        let bump = |map: &mut serde_json::Map<String, Value>, key: &str| {
            let n = map.get(key).and_then(Value::as_u64).unwrap_or(0) + 1;
            map.insert(key.to_string(), json!(n));
        };
        for row in rows {
            bump(
                &mut by_state,
                row.get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
            );
            bump(
                &mut by_event,
                row.get("event")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
            );
            if let Some(s) = row.get("session").and_then(Value::as_str) {
                sessions.insert(s.to_string());
            }
        }
        let last = rows
            .iter()
            .max_by_key(|r| r.get("ts").and_then(Value::as_i64).unwrap_or(0))
            .map(|r| {
                json!({
                    "event": r.get("event").cloned().unwrap_or(Value::Null),
                    "harness": r.get("harness").cloned().unwrap_or(Value::Null),
                    "state": r.get("state").cloned().unwrap_or(Value::Null),
                    "ts": r.get("ts").cloned().unwrap_or(Value::Null),
                })
            });
        let mut recent: Vec<&Value> = rows.iter().collect();
        recent.sort_by_key(|r| std::cmp::Reverse(r.get("ts").and_then(Value::as_i64).unwrap_or(0)));
        let recent: Vec<Value> = recent
            .into_iter()
            .take(self.limits.recent_receipts)
            .map(|r| {
                json!({
                    "event": r.get("event").cloned().unwrap_or(Value::Null),
                    "harness": r.get("harness").cloned().unwrap_or(Value::Null),
                    "session": r.get("session").cloned().unwrap_or(Value::Null),
                    "state": r.get("state").cloned().unwrap_or(Value::Null),
                    "ts": r.get("ts").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        json!({
            "available": true, "reason": null, "receipts": rows.len(),
            "byState": by_state, "byEvent": by_event, "sessions": sessions.len(), "last": last,
            "recent": recent,
        })
    }
}
