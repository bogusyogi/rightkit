//! The staged run model. A run is named by its catalogue request id. Stages after creator intake are catalogue, media,
//! transcript, labels, correlation and playbook. Every stage has an input hash: the hash of its upstream stage's
//! output hash and the stored data it consumes. The stage request id is `req.<stage>.<input hash>`; the catalogue stage
//! keeps the request id that names the run.
//!
//! A stage record is written once per input hash and never changed. `acquisition.stage_run` skips a stage whose record
//! exists, so an unchanged stage does no work. A changed input changes that stage's hash and, through the upstream
//! output hash, every later stage's, and nothing before it. Each stage is its own transaction, so a stop between
//! stages leaves the finished stages recorded, and the next run continues at the first missing one.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{bad, parse_input, require_channel};
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::correlate::correlate_in;
use crate::ids::{hash16, scope_json};
use crate::labels::labels_of;
use crate::playbook::playbook_in;
use crate::protocol::{AcqStageRunInput, AcqStageStatusInput};
use crate::store::{AcqTxn, AcquisitionStore, Permitted, StageRow};
use crate::vocab::{ACQ_MIN_SAMPLE, ACQ_STAGES};
use crate::Engine;

/// One planned stage: its input and output hashes, or why it is blocked.
struct Planned {
    stage: &'static str,
    request_id: String,
    input_hash: String,
    output_hash: String,
    rows: usize,
    blocked: Option<String>,
}

/// The stages of one run and the items they cover.
struct Plan {
    stages: Vec<Planned>,
    items: Vec<(String, String)>,
    catalogue_status: String,
    catalogue_errors: Vec<Value>,
}

fn blocked_stage(stage: &'static str, why: &str) -> Planned {
    Planned {
        stage,
        request_id: String::new(),
        input_hash: String::new(),
        output_hash: String::new(),
        rows: 0,
        blocked: Some(why.to_string()),
    }
}

fn stage_index(name: &str, what: &str) -> Result<usize, Fail> {
    ACQ_STAGES
        .iter()
        .position(|s| *s == name)
        .ok_or_else(|| bad(format!("{what} must be one of {ACQ_STAGES:?}")))
}

/// The stages of one run with their current input hashes, computed from stored data only. Stops at the first stage
/// whose input does not exist yet (that stage is `blocked`; later stages are not listed).
fn build_plan(
    tx: &dyn AcqTxn,
    scope: &Scope,
    run_id: &str,
    niche: Option<&str>,
    minimum: i64,
) -> Result<Plan, Fail> {
    if tx.request_get(scope, run_id)?.is_none() {
        return Err((
            "not_found",
            format!("no acquisition request {run_id} in this scope"),
        ));
    }
    let mut stages = Vec::new();
    let Some(cat) = tx.catalogue_get(run_id)? else {
        stages.push(blocked_stage(
            "catalogue",
            "no catalogue result is imported for this request",
        ));
        return Ok(Plan {
            stages,
            items: Vec::new(),
            catalogue_status: "missing".to_string(),
            catalogue_errors: Vec::new(),
        });
    };
    let catalogue_errors: Vec<Value> = serde_json::from_str(&cat.errors_json).unwrap_or_default();
    stages.push(Planned {
        stage: "catalogue",
        request_id: run_id.to_string(),
        input_hash: hash16(&json!({ "run": run_id, "catalogue": cat.result_hash })),
        output_hash: cat.result_hash.clone(),
        rows: 0,
        blocked: None,
    });
    let items: Vec<(String, String)> = tx
        .request_items(scope, run_id)?
        .into_iter()
        .filter(|i| i.status == "ok")
        .map(|i| (i.platform, i.item_id))
        .collect();
    let mut upstream = cat.result_hash.clone();
    for stage in ["media", "transcript", "labels", "correlation", "playbook"] {
        let mut data: Vec<Value> = Vec::new();
        for (platform, item) in &items {
            match stage {
                "media" => {
                    for hash in tx.media_hashes(scope, platform, item)? {
                        data.push(json!([item, hash]));
                    }
                }
                "transcript" => {
                    if let Some(t) = tx.transcript_get(scope, platform, item)? {
                        data.push(json!([item, t.transcript_id, t.media_blake3]));
                    }
                }
                "labels" => {
                    if let Some(labels) = labels_of(tx, scope, platform, item)? {
                        data.push(json!([item, hash16(&labels)]));
                    }
                }
                "correlation" => {
                    if labels_of(tx, scope, platform, item)?.is_some() {
                        if let Some(p) =
                            tx.plays_of(scope, platform, item, Permitted::Correlation)?
                        {
                            data.push(json!([item, p.plays, p.method]));
                        }
                    }
                }
                _ => {
                    if labels_of(tx, scope, platform, item)?.is_some() {
                        if let Some(p) = tx.plays_of(scope, platform, item, Permitted::Median)? {
                            data.push(json!([item, p.plays, p.method]));
                        }
                    }
                }
            }
        }
        let empty_ok = stage == "correlation" || stage == "playbook";
        if data.is_empty() && !empty_ok {
            let blocked_name: &'static str = match stage {
                "media" => "media",
                "transcript" => "transcript",
                _ => "labels",
            };
            stages.push(blocked_stage(
                blocked_name,
                &format!("no {stage} records are stored for this catalogue's items"),
            ));
            break;
        }
        let rows = data.len();
        let mut data = json!(data);
        if stage == "playbook" {
            let Some(niche) = niche.filter(|n| !n.trim().is_empty()) else {
                stages.push(blocked_stage(
                    "playbook",
                    "a niche is required to run the playbook stage",
                ));
                break;
            };
            data = json!({ "niche": niche, "minimum": minimum, "sample": data });
        }
        let input = json!({
            "stage": stage,
            "scope": scope_json(scope),
            "run": run_id,
            "upstream": upstream,
            "data": data,
        });
        let input_hash = hash16(&input);
        let output_hash = if stage == "playbook" {
            hash16(&json!({ "stage": stage, "input": input_hash }))
        } else {
            hash16(&json!({ "stage": stage, "data": data }))
        };
        stages.push(Planned {
            stage,
            request_id: format!("req.{stage}.{input_hash}"),
            input_hash,
            output_hash: output_hash.clone(),
            rows,
            blocked: None,
        });
        upstream = output_hash;
    }
    Ok(Plan {
        stages,
        items,
        catalogue_status: cat.status,
        catalogue_errors,
    })
}

/// What every stage of one `acquisition.stage_run` call shares.
#[derive(Clone, Copy)]
struct RunContext<'a> {
    engine: Engine<'a>,
    scope: &'a Scope,
    run_id: &'a str,
    niche: Option<&'a str>,
    minimum: i64,
    now: &'a str,
}

/// Does the work of one stage whose record is missing. Returns the stage status and its detail record.
fn exec_stage<S: AcquisitionStore>(
    store: &mut S,
    run: RunContext<'_>,
    plan: &Plan,
    p: &Planned,
) -> Result<(&'static str, Value), Fail> {
    let RunContext {
        engine,
        scope,
        run_id,
        niche,
        minimum,
        now,
    } = run;
    let mut status: &'static str = "ok";
    let mut errors: Vec<Value> = Vec::new();
    let mut work = json!({ "rows": p.rows });
    match p.stage {
        "catalogue" => {
            if plan.catalogue_status == "partial" {
                status = "partial";
                errors = plan.catalogue_errors.clone();
            }
            work = json!({ "items": plan.items.len(), "catalogueStatus": plan.catalogue_status });
        }
        "correlation" => {
            let (mut written, mut excluded) = (0_i64, Vec::new());
            for (platform, item) in &plan.items {
                let has_labels = store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<bool, Fail> {
                    Ok(labels_of(tx, scope, platform, item)?.is_some())
                })?;
                if !has_labels {
                    continue;
                }
                let out = store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
                    correlate_in(tx, scope, platform, item, now)
                });
                match out {
                    Ok(_) => written += 1,
                    Err((code, _))
                        if ["source_forbidden", "no_counter", "no_labels"].contains(&code) =>
                    {
                        excluded.push(json!({ "itemId": item, "reason": code }));
                    }
                    Err(e) => return Err(e),
                }
            }
            work = json!({ "rows": written, "excluded": excluded });
        }
        "playbook" => {
            let out = store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
                playbook_in(
                    tx,
                    scope,
                    run_id,
                    niche.unwrap_or_default(),
                    Some(minimum),
                    false,
                    now,
                )
            })?;
            work = json!({
                "playbookId": out["playbook_id"],
                "playbookStatus": out["status"],
                "sampleSize": out["sampleSize"],
            });
        }
        _ => {}
    }
    let detail = json!({
        "scope": scope_json(scope),
        "engine": { "name": engine.name, "version": engine.version },
        "requestedAt": now,
        "startedAt": now,
        "finishedAt": now,
        "errors": errors,
        "work": work,
    });
    Ok((status, detail))
}

/// `acquisition.stage_run`: runs the stages of one run in order, up to `stage`, skipping any whose record exists.
/// A partial catalogue stops the run unless `allow_partial` is set. `halt_after` stops cleanly after a stage.
pub fn stage_run<S: AcquisitionStore>(
    store: &mut S,
    engine: Engine<'_>,
    input: Value,
) -> Result<Value, Fail> {
    let req: AcqStageRunInput = parse_input(input, "acquisition.stage_run")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| require_channel(tx, &req.scope))?;
    let now = time::format_instant(time::now_secs(req.now.as_deref())?);
    let upto = match req.stage.as_deref() {
        Some(s) => stage_index(s, "stage")?,
        None => ACQ_STAGES.len() - 1,
    };
    let halt = match req.halt_after.as_deref() {
        Some(s) => Some(stage_index(s, "halt_after")?),
        None => None,
    };
    let minimum = req.minimum_sample.unwrap_or(ACQ_MIN_SAMPLE);
    if minimum < ACQ_MIN_SAMPLE {
        return Err(bad(format!(
            "minimum_sample may not be below {ACQ_MIN_SAMPLE}"
        )));
    }
    let plan = store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Plan, Fail> {
        build_plan(
            tx,
            &req.scope,
            &req.request_id,
            req.niche.as_deref(),
            minimum,
        )
    })?;
    let (mut ran, mut skipped, mut log): (Vec<&'static str>, Vec<&'static str>, Vec<Value>) =
        (Vec::new(), Vec::new(), Vec::new());
    let (mut halted, mut stopped) = (false, Value::Null);
    let run = RunContext {
        engine,
        scope: &req.scope,
        run_id: &req.request_id,
        niche: req.niche.as_deref(),
        minimum,
        now: &now,
    };
    for (idx, p) in plan.stages.iter().enumerate() {
        if idx > upto {
            break;
        }
        if let Some(why) = &p.blocked {
            return Err((
                "stage_blocked",
                format!("{}: {why} (finished stages stay recorded)", p.stage),
            ));
        }
        let recorded = store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<bool, Fail> {
            tx.stage_recorded(&req.scope, &req.request_id, p.stage, &p.input_hash)
        })?;
        let action = if recorded {
            skipped.push(p.stage);
            "skipped"
        } else {
            let (status, detail) = exec_stage(store, run, &plan, p)?;
            let row = StageRow {
                run_id: req.request_id.clone(),
                stage: p.stage,
                request_id: p.request_id.clone(),
                input_hash: p.input_hash.clone(),
                output_hash: p.output_hash.clone(),
                status,
                detail_json: detail.to_string(),
                at: now.clone(),
            };
            store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<(), Fail> {
                tx.stage_insert(&req.scope, &row)
            })?;
            ran.push(p.stage);
            "ran"
        };
        log.push(json!({
            "stage": p.stage,
            "request_id": p.request_id,
            "input_hash": p.input_hash,
            "output_hash": p.output_hash,
            "action": action,
        }));
        if p.stage == "catalogue" && plan.catalogue_status == "partial" && !req.allow_partial {
            stopped = json!("catalogue_partial");
            break;
        }
        if halt == Some(idx) {
            halted = true;
            break;
        }
    }
    Ok(json!({
        "run_id": req.request_id,
        "ran": ran,
        "skipped": skipped,
        "ran_count": ran.len(),
        "skipped_count": skipped.len(),
        "halted": halted,
        "stopped": stopped,
        "stages": log,
        "external_calls": 0,
    }))
}

/// `acquisition.stage_status`: per stage, the current input hash, request id and whether a stored record covers it.
pub fn stage_status<S: AcquisitionStore>(store: &mut S, input: Value) -> Result<Value, Fail> {
    let req: AcqStageStatusInput = parse_input(input, "acquisition.stage_status")?;
    store.with_txn(&mut |tx: &dyn AcqTxn| -> Result<Value, Fail> {
        require_channel(tx, &req.scope)?;
        let minimum = req.minimum_sample.unwrap_or(ACQ_MIN_SAMPLE);
        let plan = build_plan(
            tx,
            &req.scope,
            &req.request_id,
            req.niche.as_deref(),
            minimum.max(ACQ_MIN_SAMPLE),
        )?;
        let mut out = Vec::new();
        for p in &plan.stages {
            if let Some(why) = &p.blocked {
                out.push(json!({ "stage": p.stage, "state": "blocked", "reason": why }));
                continue;
            }
            let records = tx.stage_count(&req.scope, &req.request_id, p.stage)?;
            let state = if tx.stage_recorded(&req.scope, &req.request_id, p.stage, &p.input_hash)? {
                "current"
            } else {
                "pending"
            };
            out.push(json!({
                "stage": p.stage,
                "state": state,
                "request_id": p.request_id,
                "input_hash": p.input_hash,
                "output_hash": p.output_hash,
                "records": records,
            }));
        }
        Ok(json!({ "run_id": req.request_id, "stages": out }))
    })
}
