//! Turns a finished engine run into an outcome. The engine's result is the last JSON object line of stdout. Every
//! non-null envelope the result names is read (bounded, contained in the project) and handed to the host's accept step
//! as one batch: all or none. Engine status `done` is outcome `delivered`, `partial` is outcome `partial`.
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use rightkit_contracts::EYES_APPROVAL_REQUIRED;
use rightkit_social_publish::Fail;
use serde_json::Value;

use crate::child::{Ended, Execution};
use crate::commands::Dispatch;
use crate::port::BatchEnvelope;
use crate::protocol::DispatchRunInput;
use crate::{DEFAULT_DELIVERABLE, ENVELOPE_CAP, OUTPUT_CAP};

/// The last line of stdout that is a JSON object: the engine prints exactly one.
pub fn parse_result(stdout: &[u8]) -> Option<Value> {
    String::from_utf8_lossy(stdout)
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find_map(|l| {
            serde_json::from_str::<Value>(l)
                .ok()
                .filter(Value::is_object)
        })
}

/// `rel` must stay inside `project`: relative, plain components only, and still inside after symlinks resolve.
fn resolve_inside(project: &Path, rel: &str) -> Result<PathBuf, String> {
    rightkit_fs::contain(project, rel).map_err(|e| match e {
        rightkit_fs::ContainError::InvalidRelative => {
            format!("the envelope path {rel:?} is not a plain relative path")
        }
        rightkit_fs::ContainError::Escapes => {
            format!("the envelope path {rel:?} leaves the project")
        }
        other => format!("the envelope file {rel:?} cannot be read: {other}"),
    })
}

/// The deliverable key of one result row: the engine names it `preset` or `deliverable`. A row with neither has the
/// default (empty) key.
fn row_key(row: &Value) -> String {
    ["preset", "deliverable"]
        .iter()
        .find_map(|name| row.get(*name).and_then(Value::as_str))
        .unwrap_or(DEFAULT_DELIVERABLE)
        .to_string()
}

/// One envelope file, read (bounded) and parsed.
fn read_envelope_file(project: &Path, rel: &str) -> Result<Value, String> {
    let path = resolve_inside(project, rel)?;
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|f| f.take(ENVELOPE_CAP as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("the envelope file {rel:?} cannot be read: {e}"))?;
    if bytes.len() > ENVELOPE_CAP {
        return Err(format!(
            "the envelope file {rel:?} is over {ENVELOPE_CAP} bytes"
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("the envelope file {rel:?} is not JSON: {e}"))
}

/// The `deliverables` rows of a result.
fn result_rows(result: &Value) -> Result<&Vec<Value>, String> {
    result
        .get("deliverables")
        .and_then(Value::as_array)
        .ok_or_else(|| "the engine result has no deliverables list".to_string())
}

/// Every non-null envelope the result names (one per deliverable row), read and parsed, in row order. A row whose
/// `envelope` is null or absent produced none.
fn read_envelopes(rows: &[Value], project: &Path) -> Result<Vec<BatchEnvelope>, String> {
    let mut found = Vec::new();
    for row in rows {
        let Some(rel) = row.get("envelope").and_then(Value::as_str) else {
            continue;
        };
        found.push(BatchEnvelope {
            deliverable: row_key(row),
            document: read_envelope_file(project, rel)?,
        });
    }
    Ok(found)
}

/// The result of judging one run.
pub struct Verdict {
    pub outcome: &'static str,
    pub message: Option<String>,
    pub engine_error: Option<Value>,
    /// The engine's own `status` (`done` or `partial`), when it printed a usable result.
    pub engine_status: Option<String>,
    /// The delivery records this call accepted, in the engine's row order.
    pub deliveries: Vec<Value>,
    /// The engine's `skipped` list, verbatim.
    pub skipped: Vec<Value>,
}

impl Verdict {
    fn new(outcome: &'static str, message: impl Into<String>) -> Verdict {
        Verdict {
            outcome,
            message: Some(message.into()),
            engine_error: None,
            engine_status: None,
            deliveries: Vec::new(),
            skipped: Vec::new(),
        }
    }
}

/// Turns a finished run into an outcome. Every non-null envelope of the result goes to the host's accept step (one
/// batch, all or none); a refusal there that is about the envelopes is `delivery_invalid`, anything else is returned as
/// the command's own error.
pub fn judge(
    ctx: &Dispatch<'_>,
    req: &DispatchRunInput,
    project: &Path,
    run: &Execution,
) -> Result<Verdict, Fail> {
    match &run.ended {
        Ended::SpawnFailed(message) => return Ok(Verdict::new("engine_missing", message.clone())),
        Ended::TimedOut => {
            return Ok(Verdict::new(
                "timed_out",
                format!("the engine did not finish within {} ms", run.elapsed_ms),
            ))
        }
        Ended::OutputCap => {
            return Ok(Verdict::new(
                "engine_failed",
                format!("the engine wrote more than {OUTPUT_CAP} bytes to stdout"),
            ))
        }
        Ended::WaitFailed(message) | Ended::NotStarted(message) => {
            return Ok(Verdict::new("engine_failed", message.clone()))
        }
        Ended::Exited => {}
    }
    let result = parse_result(&run.stdout);
    let engine_error = result
        .as_ref()
        .and_then(|r| r.get("error"))
        .filter(|e| !e.is_null())
        .cloned();
    let waits_for_person = engine_error
        .as_ref()
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .is_some_and(|code| code == EYES_APPROVAL_REQUIRED);
    if waits_for_person {
        // A waiting state, not a failure: nothing was delivered, the brief stays issued, and the same brief is run
        // again by a person after the approval. Never retried here.
        let message = format!(
            "waiting for approval in the {} app: a person must approve the assets there, then run this brief again",
            req.engine
        );
        return Ok(Verdict {
            engine_error,
            ..Verdict::new("awaiting_approval", message)
        });
    }
    if !run.success || engine_error.is_some() {
        let message = match run.exit_code {
            Some(code) => format!("the engine exited with code {code}"),
            None => "the engine ended without an exit code".to_string(),
        };
        return Ok(Verdict {
            engine_error,
            ..Verdict::new("engine_failed", message)
        });
    }
    let Some(result) = result else {
        return Ok(Verdict::new(
            "delivery_invalid",
            "the engine printed no JSON result",
        ));
    };
    let engine_status = result
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let skipped = result
        .get("skipped")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let seen = |mut verdict: Verdict| {
        verdict.engine_status = Some(engine_status.clone());
        verdict.skipped = skipped.clone();
        verdict
    };
    if engine_status != "done" && engine_status != "partial" {
        return Ok(seen(Verdict::new(
            "delivery_invalid",
            format!("the engine result status is {engine_status:?}; expected done or partial"),
        )));
    }
    let is_done = engine_status == "done";
    let rows = match result_rows(&result) {
        Ok(rows) => rows,
        Err(message) => return Ok(seen(Verdict::new("delivery_invalid", message))),
    };
    let envelopes = match read_envelopes(rows, project) {
        Ok(envelopes) => envelopes,
        Err(message) => return Ok(seen(Verdict::new("delivery_invalid", message))),
    };
    if envelopes.is_empty() {
        let statuses: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.get("status").and_then(Value::as_str))
            .collect();
        let statuses = statuses.join(", ");
        return Ok(seen(if is_done {
            Verdict::new(
                "delivery_invalid",
                format!("the engine reported done but delivered no envelope (deliverable statuses: {statuses})"),
            )
        } else {
            Verdict::new(
                "partial",
                format!("the engine finished partial and delivered no envelope (deliverable statuses: {statuses}); nothing was stored"),
            )
        }));
    }
    match ctx
        .host
        .accept_batch(&req.scope, &req.request_id, &envelopes, is_done, &req.now)
    {
        Ok(deliveries) => {
            let count = deliveries.len();
            let (outcome, message) = if is_done {
                (
                    "delivered",
                    format!(
                        "{count} envelope(s) accepted; the engine produced everything requested"
                    ),
                )
            } else {
                ("partial", format!("{count} envelope(s) accepted; the engine skipped or refused part of the request"))
            };
            Ok(seen(Verdict {
                deliveries,
                ..Verdict::new(outcome, message)
            }))
        }
        Err((code, message))
            if matches!(
                code,
                "contract_invalid" | "brief_mismatch" | "envelope_mismatch" | "already_delivered"
            ) =>
        {
            Ok(seen(Verdict::new(
                "delivery_invalid",
                format!("{code}: {message}"),
            )))
        }
        Err(other) => Err(other),
    }
}
