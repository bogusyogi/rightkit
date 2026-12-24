//! Plan commands: `plan.check`, `plan.apply` (dry-run aware), `plan.history`,
//! `plan.rollback`, and [`apply_actions`] over the host's edit path.
//!
//! Validation, the base check, revision grouping, ledger receipts and
//! idempotency belong to [`apply_plan`]. These open the project and read the
//! ledger back.
//!
//! Params:
//! * `plan.check {dir, plan, expect_cursor?}`: validates against the current head;
//!   result `status = "dry_run"`, nothing written.
//! * `plan.apply {dir, plan, expect_cursor?, dry_run?}`: applies the ops as one
//!   revision group and records one ledger receipt per op. A base that is not the
//!   current head is rejected (`base_conflict`), never rebased.
//! * `plan.history {dir}`: applied plans from the ledger, with rollback status.
//! * `plan.rollback {dir, plan | plan_id, dry_run?}`: undoes the plan's revision
//!   group in one call and records a rollback receipt.
//!
//! The plan id is `plan.plan_id` when given, else the content hash of the document
//! as submitted. Retries and rollbacks must submit the same document.

use std::path::{Path, PathBuf};

use chrono::Utc;
use rightkit_timeline::{Action, Timeline};
use rightkit_video_project::{Access, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::LedgerError;
use crate::ledger::{
    Actor, DecisionInput, DecisionKind, Evidence, Ledger, LedgerEntry, LedgerView, Verdict,
};
use crate::plan::{apply_plan, undo_group, EditPlan, RebasePolicy, RevisionGroup, RevisionRef};
use crate::Profile;

/// Method names [`handle_method`] answers.
pub const METHODS: &[&str] = &["plan.check", "plan.apply", "plan.history", "plan.rollback"];

/// A failed `plan.*` method: the stable machine code and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl CommandError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    fn bad(message: impl Into<String>) -> Self {
        Self::new("bad_input", message)
    }
}

impl From<ProjectError> for CommandError {
    fn from(e: ProjectError) -> Self {
        Self::new(e.code(), e.to_string())
    }
}

impl From<LedgerError> for CommandError {
    fn from(e: LedgerError) -> Self {
        match e {
            LedgerError::PlanRejected(issues) => {
                let code = issues
                    .first()
                    .map_or("plan_rejected", |i| i.code.as_str())
                    .to_string();
                let message = issues
                    .iter()
                    .map(|i| match i.op {
                        Some(n) => format!("op {n}: {}", i.message),
                        None => i.message.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                Self::new(&code, message)
            }
            other => Self::new(other.code(), other.to_string()),
        }
    }
}

enum Request {
    Apply {
        dir: PathBuf,
        plan: Box<EditPlan>,
        expect_cursor: Option<usize>,
        dry_run: bool,
    },
    History {
        dir: PathBuf,
    },
    Rollback {
        dir: PathBuf,
        plan_id: String,
        actor: Option<Actor>,
        dry_run: bool,
    },
}

fn parse_plan(v: &Value) -> Result<EditPlan, CommandError> {
    serde_json::from_value(v.clone())
        .map_err(|e| CommandError::bad(format!("invalid edit plan: {e}")))
}

fn parse_request(method: &str, params: &Value) -> Result<Request, CommandError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct P {
        dir: Option<PathBuf>,
        plan: Option<Value>,
        plan_id: Option<String>,
        expect_cursor: Option<usize>,
        dry_run: Option<bool>,
    }
    let p: P = serde_json::from_value(if params.is_null() {
        json!({})
    } else {
        params.clone()
    })
    .map_err(|e| CommandError::bad(format!("invalid params: {e}")))?;
    let dir = p
        .dir
        .clone()
        .ok_or_else(|| CommandError::bad("missing param: dir"))?;
    let dry_run = p.dry_run.unwrap_or(false);
    let plan = match &p.plan {
        Some(v) => Some(parse_plan(v)?),
        None => None,
    };
    let need_plan =
        |plan: Option<EditPlan>| plan.ok_or_else(|| CommandError::bad("missing param: plan"));
    Ok(match method {
        // `plan.check` never writes, whatever `dry_run` says.
        "plan.check" => Request::Apply {
            dir,
            plan: Box::new(need_plan(plan)?),
            expect_cursor: p.expect_cursor,
            dry_run: true,
        },
        "plan.apply" => Request::Apply {
            dir,
            plan: Box::new(need_plan(plan)?),
            expect_cursor: p.expect_cursor,
            dry_run,
        },
        "plan.history" => Request::History { dir },
        "plan.rollback" => match (plan, p.plan_id) {
            (Some(plan), _) => Request::Rollback {
                dir,
                plan_id: plan.effective_id(),
                actor: Some(plan.actor),
                dry_run,
            },
            (None, Some(id)) if !id.trim().is_empty() => Request::Rollback {
                dir,
                plan_id: id,
                actor: None,
                dry_run,
            },
            _ => return Err(CommandError::bad("plan.rollback needs plan or plan_id")),
        },
        other => return Err(CommandError::bad(format!("unknown method {other}"))),
    })
}

fn access(dry_run: bool) -> Access {
    if dry_run {
        Access::Read
    } else {
        Access::Write
    }
}

/// `(plan_id, op index)` for an op receipt keyed `"{plan_id}#{index}"`.
fn plan_key(e: &LedgerEntry) -> Option<(&str, usize)> {
    let key = e.client_request_id.as_deref()?;
    if key.starts_with("rollback:") {
        return None;
    }
    let (id, index) = key.rsplit_once('#')?;
    Some((id, index.parse().ok()?))
}

fn rollback_key(plan_id: &str) -> String {
    format!("rollback:{plan_id}")
}

fn rollback_receipt<'a>(views: &'a [LedgerView], plan_id: &str) -> Option<&'a LedgerView> {
    let key = rollback_key(plan_id);
    views
        .iter()
        .find(|v| v.entry.client_request_id.as_deref() == Some(key.as_str()))
}

/// The revision group a plan produced, from its op receipts. Each receipt records
/// the last revision of its op, which is the only one when every op yields at
/// most one revision (true for typed actions, the only ops that make any).
fn group_of(entries: &[&LedgerView]) -> RevisionGroup {
    let mut revisions: Vec<RevisionRef> = entries
        .iter()
        .flat_map(|v| v.entry.evidence.iter())
        .filter(|e| e.kind == "revision")
        .filter_map(|e| {
            Some(RevisionRef {
                seq: e.reference.strip_prefix("seq:")?.parse().ok()?,
                result_blake3: e.blake3.clone()?,
            })
        })
        .collect();
    revisions.sort_by_key(|r| r.seq);
    RevisionGroup {
        first_seq: revisions.first().map(|r| r.seq),
        last_seq: revisions.last().map(|r| r.seq),
        revisions,
    }
}

/// Refuses a plan that was rolled back, and checks `expect_cursor` for a plan
/// that has not landed yet (a retry of a landed plan reports `already_applied`).
fn guard(
    profile: &Profile,
    project: &Project,
    plan_id: &str,
    expect_cursor: Option<usize>,
) -> Result<(), CommandError> {
    let views = Ledger::for_project(project, profile.lock_label).replay()?;
    if rollback_receipt(&views, plan_id).is_some() {
        return Err(CommandError::new(
            "plan_rolled_back",
            format!("plan {plan_id} was rolled back; submit a changed plan to apply again"),
        ));
    }
    let landed = views
        .iter()
        .any(|v| plan_key(&v.entry).is_some_and(|(p, _)| p == plan_id));
    if !landed {
        if let Some(expected) = expect_cursor {
            let actual = project.cursor();
            if actual != expected {
                return Err(CommandError::new(
                    "cursor_mismatch",
                    format!("expected revision cursor {expected}, project is at {actual}"),
                ));
            }
        }
    }
    Ok(())
}

fn apply_request(
    profile: &Profile,
    dir: &Path,
    plan: &EditPlan,
    expect_cursor: Option<usize>,
    dry_run: bool,
) -> Result<Value, CommandError> {
    // Receipts hash the document with its id pinned and `rebase` set to
    // `reject`, as ledgers already on disk do. The id is taken first, from the
    // document as submitted, so `plan.rollback` computes the same one.
    let plan_id = plan.effective_id();
    let mut run = plan.clone();
    run.plan_id = Some(plan_id.clone());
    run.rebase = RebasePolicy::Reject;

    let mut project = Project::open(dir, access(dry_run))?;
    guard(profile, &project, &plan_id, expect_cursor)?;
    // A dry run applies in memory only: report the revision that is on disk.
    let persisted = project.revision_summary();
    let outcome = apply_plan(profile, &mut project, &run, dry_run, Utc::now())?;
    let mut out = serde_json::to_value(&outcome).expect("plan outcome serializes");
    out["dry_run"] = json!(dry_run);
    out["revision"] = if dry_run {
        persisted
    } else {
        project.revision_summary()
    };
    Ok(out)
}

fn history(profile: &Profile, dir: &Path) -> Result<Value, CommandError> {
    let project = Project::open(dir, Access::Read)?;
    let ledger = Ledger::for_project(&project, profile.lock_label);
    let views = ledger.replay()?;

    let mut plans: Vec<(String, Vec<&LedgerView>)> = Vec::new();
    for v in &views {
        let Some((id, _)) = plan_key(&v.entry) else {
            continue;
        };
        match plans.iter_mut().find(|entry| entry.0 == id) {
            Some(entry) => entry.1.push(v),
            None => plans.push((id.to_string(), vec![v])),
        }
    }

    let rows: Vec<Value> = plans
        .iter()
        .map(|(id, entries)| {
            let first = &entries[0].entry;
            let receipt = rollback_receipt(&views, id);
            let group = group_of(entries);
            json!({
                "plan_id": id,
                "ops": entries.len(),
                "actor": first.actor,
                "ts": first.ts,
                "rationale": first
                    .evidence
                    .iter()
                    .find(|e| e.kind == "edit_plan")
                    .and_then(|e| e.note.clone()),
                "ledger_ids": entries.iter().map(|v| v.entry.id.clone()).collect::<Vec<_>>(),
                "revisions": group.revisions,
                "first_seq": group.first_seq,
                "last_seq": group.last_seq,
                "rolled_back": receipt.is_some(),
                "rollback_ledger_id": receipt.map(|v| v.entry.id.clone()),
            })
        })
        .collect();

    Ok(json!({
        "status": "ok",
        "count": rows.len(),
        "chain": ledger.verify()?,
        "plans": rows,
    }))
}

fn rollback(
    profile: &Profile,
    dir: &Path,
    plan_id: &str,
    actor: Option<Actor>,
    dry_run: bool,
) -> Result<Value, CommandError> {
    let mut project = Project::open(dir, access(dry_run))?;
    let views = Ledger::for_project(&project, profile.lock_label).replay()?;
    let entries: Vec<&LedgerView> = views
        .iter()
        .filter(|v| plan_key(&v.entry).is_some_and(|(p, _)| p == plan_id))
        .collect();
    if entries.is_empty() {
        return Err(CommandError::new(
            "plan_not_found",
            format!("no applied ledger entries for plan {plan_id}"),
        ));
    }
    if let Some(receipt) = rollback_receipt(&views, plan_id) {
        return Ok(json!({
            "status": "already_rolled_back",
            "plan_id": plan_id,
            "rollback_ledger_id": receipt.entry.id,
            "dry_run": dry_run,
            "revision": project.revision_summary(),
        }));
    }

    let group = group_of(&entries);
    // Same precondition `undo_group` enforces: only the newest revision group undoes.
    if let Some(last) = group.last_seq {
        let cursor = project.cursor();
        if cursor != last as usize {
            return Err(CommandError::bad(format!(
                "cannot undo plan {plan_id}: project is at revision {cursor}, not {last}"
            )));
        }
    }
    if dry_run {
        return Ok(json!({
            "status": "dry_run",
            "plan_id": plan_id,
            "would_undo_revisions": group.revisions.len(),
            "group": group,
            "dry_run": true,
            "revision": project.revision_summary(),
        }));
    }

    let undone = undo_group(&mut project, &group)?;
    let who = actor.unwrap_or_else(|| entries[0].entry.actor.clone());
    let range = match (group.first_seq, group.last_seq) {
        (Some(f), Some(l)) => format!("seq:{f}-{l}"),
        _ => "none".to_string(),
    };
    let receipt = Ledger::append_for_project(
        &project,
        profile.lock_label,
        DecisionInput {
            kind: DecisionKind::Other,
            verdict: Verdict::Rejected,
            subject: format!("plan:{plan_id}:rollback"),
            reason: profile.rollback_reason.into(),
            note: None,
            evidence: vec![
                Evidence {
                    kind: "edit_plan".into(),
                    reference: plan_id.into(),
                    blake3: None,
                    note: None,
                },
                Evidence {
                    kind: "revision_group".into(),
                    reference: range,
                    blake3: None,
                    note: None,
                },
            ],
            actor: who,
            timeline_revision: None,
            format: None,
            params: Default::default(),
            client_request_id: Some(rollback_key(plan_id)),
        },
        Utc::now(),
    )?;
    Ok(json!({
        "status": "rolled_back",
        "plan_id": plan_id,
        "undone_revisions": undone,
        "group": group,
        "ledger_id": receipt.id,
        "dry_run": false,
        "revision": project.revision_summary(),
    }))
}

fn execute(profile: &Profile, req: Request, dry_run: bool) -> Result<Value, CommandError> {
    match req {
        Request::Apply {
            dir,
            plan,
            expect_cursor,
            dry_run: requested,
        } => apply_request(profile, &dir, &plan, expect_cursor, dry_run || requested),
        Request::History { dir } => history(profile, &dir),
        Request::Rollback {
            dir,
            plan_id,
            actor,
            dry_run: requested,
        } => rollback(profile, &dir, &plan_id, actor, dry_run || requested),
    }
}

/// `Some(result)` when `method` is one of [`METHODS`].
pub fn handle_method(
    profile: &Profile,
    method: &str,
    params: &Value,
    dry_run: bool,
) -> Option<Result<Value, CommandError>> {
    METHODS
        .contains(&method)
        .then(|| parse_request(method, params).and_then(|req| execute(profile, req, dry_run)))
}

fn ledger_err(e: LedgerError) -> ProjectError {
    ProjectError::Corrupt(format!("ledger: {e}"))
}

fn bad(message: impl Into<String>) -> ProjectError {
    ProjectError::BadInput(message.into())
}

fn head_of(p: &Project) -> String {
    p.revision_summary()["head_hash"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// BLAKE3 of the timeline's canonical serde JSON (struct field order, no maps).
fn timeline_hash(tl: &Timeline) -> Result<String, ProjectError> {
    let bytes = serde_json::to_vec(tl)
        .map_err(|e| ProjectError::Corrupt(format!("timeline does not serialize: {e}")))?;
    Ok(rightkit_fs::digest::blake3_bytes(&bytes))
}

/// `{dir, plan, dry_run?}`: lands an agent edit plan as one revision and writes
/// one ledger receipt.
///
/// `plan` is `{actions: [Action, ...], base_cursor: n, base_head_hash?: "...",
/// actor?: {kind, id}}`. The plan hash is the BLAKE3 of the plan object's
/// canonical JSON (keys sorted), so resubmitting the same document is the same
/// plan.
///
/// * A base that is not the current revision is refused before any write:
///   a cursor drift is `cursor_mismatch`; a head-hash drift is `bad_input`
///   with `base_conflict` in the message. The plan is never rebased.
/// * The actions go through `edit`, the host's edit path, which receives
///   `{dir, actions, expect_cursor}`, honours this call's `dry_run`, and reports
///   `status: "recorded"`. It applies them as one `Action::Batch`, so they form
///   one revision and `undo` reverts them whole.
/// * The receipt is a ledger entry keyed `editplan:{plan_hash}`. It binds the
///   plan hash, base revision (`cursor` + `head_hash`), resulting revision and
///   timeline hash.
/// * A plan whose receipt exists and whose result is still the head reports
///   `already_applied` with that receipt and writes nothing. A plan whose
///   result is no longer the head (it was undone) is refused as
///   `plan_not_current`, so one plan never gets two receipts.
/// * `dry_run` validates the batch and projects the result in memory. It
///   writes nothing and reports the projected revision and timeline hash.
pub fn apply_actions(
    profile: &Profile,
    dir: &Path,
    params: &Value,
    dry_run: bool,
    edit: impl FnOnce(&Value) -> Result<Value, ProjectError>,
) -> Result<Value, ProjectError> {
    let plan = params
        .get("plan")
        .filter(|v| v.is_object())
        .ok_or_else(|| bad("missing param: plan (object)"))?;
    let actions = plan
        .get("actions")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| bad("plan.actions must be a non-empty array"))?;
    let base_cursor =
        plan.get("base_cursor")
            .and_then(Value::as_u64)
            .ok_or_else(|| bad("plan.base_cursor (integer) is required"))? as usize;
    let base_head = plan
        .get("base_head_hash")
        .and_then(Value::as_str)
        .map(str::to_string);
    let plan_bytes = serde_json::to_vec(plan)
        .map_err(|e| ProjectError::Corrupt(format!("plan does not serialize: {e}")))?;
    let plan_hash = rightkit_fs::digest::blake3_bytes(&plan_bytes);
    let receipt_key = format!("editplan:{plan_hash}");

    // Retry and stale-plan checks, read-only.
    let ro = Project::open(dir, Access::Read)?;
    let landed = Ledger::for_project(&ro, profile.lock_label)
        .replay()
        .map_err(ledger_err)?
        .into_iter()
        .find(|v| v.entry.client_request_id.as_deref() == Some(receipt_key.as_str()));
    let head_now = head_of(&ro);
    if let Some(v) = landed {
        let landed_head = v
            .entry
            .evidence
            .iter()
            .find(|e| e.kind == "result_revision")
            .and_then(|e| e.blake3.clone());
        if landed_head.as_deref() == Some(head_now.as_str()) {
            return Ok(json!({
                "status": "already_applied",
                "dry_run": dry_run,
                "plan_hash": plan_hash,
                "revision": ro.revision_summary(),
                "receipt": serde_json::to_value(&v.entry)
                    .map_err(|e| ProjectError::Corrupt(e.to_string()))?,
            }));
        }
        return Err(bad(format!(
            "plan_not_current: plan {plan_hash} landed earlier and the project has moved on; submit a changed plan"
        )));
    }
    let cursor_now = ro.cursor();
    if cursor_now != base_cursor {
        return Err(ProjectError::CursorMismatch {
            expected: base_cursor,
            actual: cursor_now,
        });
    }
    if let Some(h) = &base_head {
        if *h != head_now {
            return Err(bad(format!(
                "base_conflict: plan was made against head {h}, current head is {head_now}"
            )));
        }
    }
    let parsed: Vec<Action> = actions
        .iter()
        .map(|a| serde_json::from_value::<Action>(a.clone()))
        .collect::<Result<_, _>>()
        .map_err(|e| bad(format!("invalid action: {e}")))?;

    // One `Action::Batch`, one revision. The edit path's own `expect_cursor`
    // check repeats the base check under the write lock.
    let out = edit(&json!({
        "dir": dir.display().to_string(),
        "actions": actions,
        "expect_cursor": base_cursor,
    }))?;
    if out["status"] != "recorded" {
        return Err(bad(format!(
            "plan_not_recorded: the edit path reported {}",
            out["status"]
        )));
    }

    // Result state: the written project, or the in-memory projection for a dry run.
    let mut after = Project::open(dir, Access::Read)?;
    if dry_run {
        after.apply(Action::Batch { actions: parsed })?;
    }
    let result_cursor = after.cursor();
    let result_head = head_of(&after);
    let tl_hash = timeline_hash(after.timeline())?;
    let status = if dry_run { "dry_run" } else { "applied" };
    let mut result = json!({
        "status": status,
        "dry_run": dry_run,
        "plan_hash": plan_hash,
        "actions": actions.len(),
        "base_revision": {"cursor": base_cursor, "head_hash": head_now},
        "revision": after.revision_summary(),
        "timeline_hash": tl_hash,
        "receipt": null,
    });
    if dry_run {
        return Ok(result);
    }

    let actor = plan
        .get("actor")
        .and_then(|a| serde_json::from_value::<Actor>(a.clone()).ok())
        .unwrap_or_else(|| Actor::agent("editplan.apply"));
    let w = Project::open(dir, Access::Write)?;
    let entry = Ledger::append_for_project(
        &w,
        profile.lock_label,
        DecisionInput {
            kind: DecisionKind::Other,
            verdict: Verdict::Accepted,
            subject: format!("editplan:{plan_hash}"),
            reason: profile.batch_reason.into(),
            note: None,
            evidence: vec![
                Evidence {
                    kind: "edit_plan".into(),
                    reference: plan_hash.clone(),
                    blake3: Some(plan_hash.clone()),
                    note: None,
                },
                Evidence {
                    kind: "base_revision".into(),
                    reference: format!("cursor:{base_cursor}"),
                    blake3: Some(head_now),
                    note: None,
                },
                Evidence {
                    kind: "result_revision".into(),
                    reference: format!("cursor:{result_cursor}"),
                    blake3: Some(result_head),
                    note: None,
                },
                Evidence {
                    kind: "timeline".into(),
                    reference: "timeline".into(),
                    blake3: Some(tl_hash),
                    note: None,
                },
            ],
            actor,
            timeline_revision: None,
            format: None,
            params: Default::default(),
            client_request_id: Some(receipt_key),
        },
        Utc::now(),
    )
    .map_err(ledger_err)?;
    result["receipt"] =
        serde_json::to_value(&entry).map_err(|e| ProjectError::Corrupt(e.to_string()))?;
    Ok(result)
}
