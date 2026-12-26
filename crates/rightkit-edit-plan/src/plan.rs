//! Agent edit plans.
//!
//! An agent (or any other process) controls the live timeline through one JSON
//! document: the revision hash it planned against, an ordered list of ops
//! (typed timeline actions, or named decisions), a rationale and an actor. Then:
//!
//! 1. the whole plan is validated before anything is applied (base revision,
//!    every op applied to a scratch copy of the timeline);
//! 2. a plan whose base is not the current head is rejected (`base_conflict`);
//! 3. all ops are applied as one contiguous revision group and saved once;
//! 4. one ledger entry per op is appended (accepted, with the plan and resulting
//!    revision as evidence).
//!
//! `dry_run` returns the same validation plus a structural diff and changes
//! nothing. Named ops that only record a decision (`approve_reframe`,
//! `set_caption_style`, ...) add no action; ops that would cut or title need
//! typed actions and are reported as `unsupported_op`.
//!
//! The result carries everything a live UI needs to refresh: head hashes
//! before/after, the new cursor and the revision group.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rightkit_timeline::{Action, Fps, TimelineStore};
use rightkit_video_project::{Project, ProjectError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diff::{timeline_diff, DiffEntry};
use crate::error::{LedgerError, PlanIssue};
use crate::ledger::{Actor, DecisionInput, DecisionKind, Evidence, Ledger, LedgerEntry, Verdict};
use crate::plan_intent::{
    plan_state, receipt_key, recover_plans, write_intent, IntentStatus, PlanIntent, PlanState,
};
use crate::Profile;

/// Part of the stored document, so part of its content hash. Either value asks
/// for the same thing: a plan lands only on the head it was made against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RebasePolicy {
    #[default]
    Safe,
    Reject,
}

/// What an op does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OpKind {
    /// One typed timeline action.
    Action { action: Action },
    /// A decision by name.
    Named {
        name: String,
        #[serde(default)]
        args: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanOp {
    #[serde(flatten)]
    pub kind: OpKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditPlan {
    pub schema: String,
    /// Retry key. Defaults to a hash of the plan content, so resubmitting an
    /// identical plan is idempotent.
    #[serde(default)]
    pub plan_id: Option<String>,
    /// `Project::store.head_hash()` the plan was made against.
    pub base_revision_hash: String,
    #[serde(default)]
    pub rebase: RebasePolicy,
    pub ops: Vec<PlanOp>,
    pub rationale: String,
    pub actor: Actor,
}

impl EditPlan {
    /// BLAKE3 hex of the plan's compact JSON (with `plan_id` left as given).
    pub fn content_hash(&self) -> String {
        rightkit_fs::digest::blake3_bytes(&serde_json::to_vec(self).expect("plan serializes"))
    }

    /// The explicit id, else `plan-` plus 16 hex of the content hash.
    pub fn effective_id(&self) -> String {
        match &self.plan_id {
            Some(id) if !id.trim().is_empty() => id.clone(),
            _ => {
                let mut bare = self.clone();
                bare.plan_id = None;
                format!("plan-{}", &bare.content_hash()[..16])
            }
        }
    }
}

/// A named op: ledger kind, required args, and whether it changes the timeline
/// (otherwise it is recorded as a decision only).
struct NamedOpSpec {
    name: &'static str,
    kind: DecisionKind,
    required_args: &'static [&'static str],
    timeline: bool,
    /// Ledger `params` axis taken from this op's first required arg, if any.
    axis: Option<&'static str>,
}

const NAMED_OPS: &[NamedOpSpec] = &[
    NamedOpSpec {
        name: "apply_cut_preset",
        kind: DecisionKind::Cut,
        required_args: &["preset"],
        timeline: true,
        axis: Some("cut_preset"),
    },
    NamedOpSpec {
        name: "remove_words",
        kind: DecisionKind::Cut,
        required_args: &["from_word", "to_word"],
        timeline: true,
        axis: None,
    },
    NamedOpSpec {
        name: "remove_retake",
        kind: DecisionKind::Retake,
        required_args: &["retake_id"],
        timeline: true,
        axis: None,
    },
    NamedOpSpec {
        name: "add_title",
        kind: DecisionKind::Other,
        required_args: &["title"],
        timeline: true,
        axis: None,
    },
    NamedOpSpec {
        name: "set_caption_style",
        kind: DecisionKind::Caption,
        required_args: &["style"],
        timeline: false,
        axis: Some("caption_style"),
    },
    NamedOpSpec {
        name: "approve_reframe",
        kind: DecisionKind::Reframe,
        required_args: &["plan_hash"],
        timeline: false,
        axis: None,
    },
    NamedOpSpec {
        name: "set_colour",
        kind: DecisionKind::Colour,
        required_args: &["lut", "intensity"],
        timeline: false,
        axis: Some("lut_intensity"),
    },
    NamedOpSpec {
        name: "set_audio",
        kind: DecisionKind::Audio,
        required_args: &["duck_db"],
        timeline: false,
        axis: Some("duck_db"),
    },
];

fn named_spec(name: &str) -> Option<&'static NamedOpSpec> {
    NAMED_OPS.iter().find(|s| s.name == name)
}

// ----------------------------------------------------------------- validation

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResolvedOp {
    pub index: usize,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Validated {
    pub plan_id: String,
    pub ops: Vec<ResolvedOp>,
    pub head_before: String,
    pub head_after: String,
    pub diff: Vec<DiffEntry>,
    pub diff_truncated: bool,
}

fn issue(op: Option<usize>, code: &str, message: impl Into<String>) -> PlanIssue {
    PlanIssue {
        op,
        code: code.into(),
        message: message.into(),
    }
}

/// Whether `base` is an earlier state of this timeline: an applied revision or
/// the empty timeline.
fn is_earlier_state(store: &TimelineStore, base: &str) -> bool {
    store.revisions()[..store.cursor()]
        .iter()
        .any(|r| r.result_blake3 == base)
        || TimelineStore::new(store_fps(store)).head_hash() == base
}

fn store_fps(store: &TimelineStore) -> Fps {
    store.timeline().fps
}

/// Validates a whole plan against `store` without changing it.
pub fn validate_plan(
    profile: &Profile,
    store: &TimelineStore,
    plan: &EditPlan,
) -> Result<Validated, Vec<PlanIssue>> {
    let mut issues = Vec::new();
    if plan.schema != profile.plan_schema {
        issues.push(issue(
            None,
            "bad_schema",
            format!("schema must be {}", profile.plan_schema),
        ));
    }
    if plan.ops.is_empty() {
        issues.push(issue(None, "empty_plan", "plan has no ops"));
    }
    if plan.rationale.trim().is_empty() {
        issues.push(issue(None, "missing_rationale", "plan rationale is empty"));
    }
    if plan.actor.id.trim().is_empty() {
        issues.push(issue(None, "missing_actor", "plan actor id is empty"));
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    let head_before = store.head_hash();
    if plan.base_revision_hash != head_before {
        let (code, message) = if is_earlier_state(store, &plan.base_revision_hash) {
            (
                "base_conflict",
                "project changed since base_revision_hash and rebase is 'reject'",
            )
        } else {
            (
                "base_unknown",
                "base_revision_hash is not the current head or any applied revision",
            )
        };
        return Err(vec![issue(None, code, message)]);
    }

    // Apply every op to a scratch copy; record per-op actions.
    let mut scratch = store.clone();
    let mut resolved = Vec::new();
    for (i, op) in plan.ops.iter().enumerate() {
        let actions: Vec<Action> = match &op.kind {
            OpKind::Action { action } => vec![action.clone()],
            OpKind::Named { name, args } => {
                let Some(spec) = named_spec(name) else {
                    issues.push(issue(Some(i), "unknown_op", format!("unknown op {name}")));
                    continue;
                };
                let missing: Vec<&str> = spec
                    .required_args
                    .iter()
                    .filter(|a| args.get(**a).is_none_or(Value::is_null))
                    .copied()
                    .collect();
                if !missing.is_empty() {
                    issues.push(issue(
                        Some(i),
                        "missing_args",
                        format!("{name} needs args: {}", missing.join(", ")),
                    ));
                    continue;
                }
                if spec.timeline {
                    issues.push(issue(
                        Some(i),
                        "unsupported_op",
                        format!("op {name} is not available in this engine yet"),
                    ));
                    continue;
                }
                Vec::new()
            }
        };
        for a in &actions {
            if let Err(e) = scratch.apply(a.clone()) {
                issues.push(issue(Some(i), "edit_rejected", e.to_string()));
                break;
            }
        }
        resolved.push(ResolvedOp { index: i, actions });
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    let (diff, diff_truncated) = timeline_diff(store, &scratch);
    Ok(Validated {
        plan_id: plan.effective_id(),
        ops: resolved,
        head_before,
        head_after: scratch.head_hash(),
        diff,
        diff_truncated,
    })
}

// ---------------------------------------------------------------------- apply

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevisionRef {
    pub seq: u64,
    pub result_blake3: String,
}

/// The contiguous revisions one plan produced (empty when it changed nothing).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevisionGroup {
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    pub revisions: Vec<RevisionRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    /// Validated only (`dry_run`); nothing changed.
    DryRun,
    Applied,
    /// This plan id was applied before; nothing changed.
    AlreadyApplied,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanOutcome {
    pub schema: &'static str,
    pub status: PlanStatus,
    pub plan_id: String,
    /// `current` for a plan validated in this call; `None` for a retry.
    pub base: Option<&'static str>,
    pub head_before: String,
    pub head_after: String,
    pub cursor_after: usize,
    pub group: RevisionGroup,
    pub ops: Vec<ResolvedOp>,
    pub diff: Vec<DiffEntry>,
    pub diff_truncated: bool,
    /// Ledger ids written, one per op, in op order.
    pub ledger_ids: Vec<String>,
}

fn op_decision(
    plan: &EditPlan,
    plan_hash: &str,
    plan_id: &str,
    index: usize,
    group_rev: Option<&RevisionRef>,
    head_after: &str,
) -> DecisionInput {
    let op = &plan.ops[index];
    let (kind, params, label) = match &op.kind {
        OpKind::Action { action } => {
            use Action::*;
            let kind = match action {
                InsertClip { .. } | RemoveClip { .. } | TrimClip { .. } | MoveClip { .. } => {
                    DecisionKind::Cut
                }
                AddAudioClip { .. }
                | RemoveAudioClip { .. }
                | MoveAudioClip { .. }
                | TrimAudioClip { .. }
                | SetGain { .. }
                | LinkNarration { .. }
                | UnlinkNarration { .. }
                | SetUnder { .. } => DecisionKind::Audio,
                AddTitle { .. }
                | RemoveTitle { .. }
                | MoveTitle { .. }
                | TrimTitle { .. }
                | EditTitle { .. } => DecisionKind::Caption,
                _ => DecisionKind::Other,
            };
            let ty = serde_json::to_value(action)
                .ok()
                .and_then(|v| v["type"].as_str().map(str::to_string))
                .unwrap_or_default();
            (kind, BTreeMap::new(), ty)
        }
        OpKind::Named { name, args } => {
            let spec = named_spec(name).expect("validated");
            let mut params = BTreeMap::new();
            if let Some(axis) = spec.axis {
                let value = match (spec.name, axis) {
                    ("set_colour", _) => &args["intensity"],
                    (_, _) => &args[spec.required_args[0]],
                };
                params.insert(
                    axis.to_string(),
                    value
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| value.to_string()),
                );
            }
            (spec.kind, params, name.clone())
        }
    };
    let mut evidence = op.evidence.clone();
    evidence.push(Evidence {
        kind: "edit_plan".into(),
        reference: plan_id.into(),
        blake3: Some(plan_hash.into()),
        note: Some(plan.rationale.clone()),
    });
    if let Some(r) = group_rev {
        evidence.push(Evidence {
            kind: "revision".into(),
            reference: format!("seq:{}", r.seq),
            blake3: Some(r.result_blake3.clone()),
            note: None,
        });
    }
    DecisionInput {
        kind,
        verdict: Verdict::Accepted,
        subject: format!("plan:{plan_id}:{index}:{label}"),
        reason: op
            .rationale
            .clone()
            .unwrap_or_else(|| plan.rationale.clone()),
        note: None,
        evidence,
        actor: plan.actor.clone(),
        timeline_revision: Some(head_after.to_string()),
        format: None,
        params,
        client_request_id: Some(receipt_key(plan_id, index)),
    }
}

/// Validates and (unless `dry_run`) applies a plan to an open project as one
/// revision group, saving the timeline once and recording one ledger entry per
/// op. Needs a project opened for writing unless `dry_run`.
///
/// Transactional: before the timeline save the full receipt list is persisted as
/// a [`PlanIntent`]; after the save every receipt is written and the intent is
/// marked complete. A plan counts as applied only when its intent is complete and
/// every receipt exists. Unfinished applications are finished or discarded by
/// [`recover_plans`] first (see `plan_intent`), whenever this call may write.
///
/// Idempotent: a plan already applied returns `AlreadyApplied`.
pub fn apply_plan(
    profile: &Profile,
    project: &mut Project,
    plan: &EditPlan,
    dry_run: bool,
    now: DateTime<Utc>,
) -> Result<PlanOutcome, LedgerError> {
    apply_plan_faulted(profile, project, plan, dry_run, now, None)
}

/// Points at which a simulated termination can stop [`apply_plan_faulted`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailPoint {
    /// The intent is durable; the timeline is not yet saved.
    AfterIntent,
    /// The timeline is saved; no receipt is written.
    AfterTimelineSave,
    /// The first `n` receipts are written (`n >= 1`); the rest are missing.
    AfterReceipts(usize),
    /// Every receipt is written; the intent is still pending.
    BeforeIntentComplete,
}

fn inject(fail: Option<FailPoint>, at: FailPoint) -> Result<(), LedgerError> {
    if fail == Some(at) {
        Err(LedgerError::BadInput(format!(
            "injected termination at {at:?}"
        )))
    } else {
        Ok(())
    }
}

/// [`apply_plan`] with a fault point, for crash-recovery tests.
///
/// Unit-level by design: a termination between the timeline save and the receipts
/// is hard to provoke without fault injection, so no end-to-end run reaches it. An
/// injected fault returns at that exact point with no cleanup, leaving the disk as a
/// killed process would. Production code calls [`apply_plan`] (`fail = None`).
#[doc(hidden)]
pub fn apply_plan_faulted(
    profile: &Profile,
    project: &mut Project,
    plan: &EditPlan,
    dry_run: bool,
    now: DateTime<Utc>,
    fail: Option<FailPoint>,
) -> Result<PlanOutcome, LedgerError> {
    let plan_id = plan.effective_id();
    let head_before = project.store.head_hash();
    let ledger = Ledger::for_project(project, profile.lock_label);

    // Finish or discard transactions a previous run left behind. Dry runs and
    // read-only projects never write, so they only classify.
    if !dry_run && project.is_writable() {
        recover_plans(profile, project)?;
    }

    // Retry of a plan that already landed in full.
    let state = plan_state(
        profile,
        &project.dir,
        &ledger,
        &plan_id,
        &plan.content_hash(),
        plan.ops.len(),
    )?;
    if let PlanState::Applied(prior) = state {
        return Ok(already_applied(
            profile,
            plan_id,
            head_before,
            project.store.cursor(),
            prior,
        ));
    }

    let v = validate_plan(profile, &project.store, plan).map_err(LedgerError::PlanRejected)?;
    if dry_run {
        return Ok(PlanOutcome {
            schema: profile.plan_schema,
            status: PlanStatus::DryRun,
            plan_id,
            base: Some("current"),
            head_before,
            head_after: v.head_after,
            cursor_after: project.store.cursor(),
            group: RevisionGroup {
                first_seq: None,
                last_seq: None,
                revisions: vec![],
            },
            ops: v.ops,
            diff: v.diff,
            diff_truncated: v.diff_truncated,
            ledger_ids: vec![],
        });
    }
    if !project.is_writable() {
        return Err(LedgerError::Project(ProjectError::BadInput(
            "project was opened read-only".into(),
        )));
    }

    // Apply in memory; validation makes failure here a bug, but never leave a partial group.
    let cursor_start = project.store.cursor();
    let mut per_op: Vec<Vec<RevisionRef>> = Vec::new();
    for op in &v.ops {
        let mut recorded = Vec::new();
        for a in &op.actions {
            match project.store.apply(a.clone()) {
                Ok(rightkit_timeline::ApplyOutcome::Recorded(seq)) => {
                    let result_blake3 = project.store.revisions()[seq as usize - 1]
                        .result_blake3
                        .clone();
                    recorded.push(RevisionRef { seq, result_blake3 });
                }
                Ok(rightkit_timeline::ApplyOutcome::NoChange) => {}
                Err(e) => {
                    while project.store.cursor() > cursor_start {
                        let _ = project.store.undo();
                    }
                    return Err(LedgerError::PlanRejected(vec![issue(
                        Some(op.index),
                        "edit_rejected",
                        e.to_string(),
                    )]));
                }
            }
        }
        per_op.push(recorded);
    }

    // Persist the intent with the full receipt list, then save the timeline.
    let head_after = project.store.head_hash();
    let revisions: Vec<RevisionRef> = per_op.iter().flatten().cloned().collect();
    let plan_hash = plan.content_hash();
    let receipts: Vec<DecisionInput> = per_op
        .iter()
        .enumerate()
        .map(|(i, recorded)| {
            op_decision(plan, &plan_hash, &plan_id, i, recorded.last(), &head_after)
        })
        .collect();
    let mut intent = PlanIntent {
        schema: profile.intent_schema.into(),
        plan_id: plan_id.clone(),
        plan_hash: plan_hash.clone(),
        base_revision_hash: head_before.clone(),
        expected_head_hash: head_after.clone(),
        ts: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        receipts,
        status: IntentStatus::Pending,
    };
    write_intent(&project.dir, &intent)?;
    inject(fail, FailPoint::AfterIntent)?;
    project.save_timeline()?;
    inject(fail, FailPoint::AfterTimelineSave)?;

    // Receipts, then mark the transaction complete.
    let mut ledger_ids = Vec::new();
    for (i, input) in intent.receipts.iter().enumerate() {
        ledger_ids.push(ledger.append(input.clone(), now)?.id);
        inject(fail, FailPoint::AfterReceipts(i + 1))?;
    }
    inject(fail, FailPoint::BeforeIntentComplete)?;
    intent.status = IntentStatus::Complete;
    write_intent(&project.dir, &intent)?;

    Ok(PlanOutcome {
        schema: profile.plan_schema,
        status: PlanStatus::Applied,
        plan_id,
        base: Some("current"),
        head_before,
        head_after,
        cursor_after: project.store.cursor(),
        group: RevisionGroup {
            first_seq: revisions.first().map(|r| r.seq),
            last_seq: revisions.last().map(|r| r.seq),
            revisions,
        },
        ops: v.ops,
        diff: v.diff,
        diff_truncated: v.diff_truncated,
        ledger_ids,
    })
}

/// Outcome for a plan whose receipts all exist: nothing changed in this call.
fn already_applied(
    profile: &Profile,
    plan_id: String,
    head: String,
    cursor_after: usize,
    prior: Vec<LedgerEntry>,
) -> PlanOutcome {
    let revisions: Vec<RevisionRef> = prior
        .iter()
        .flat_map(|e| e.evidence.iter())
        .filter(|e| e.kind == "revision")
        .filter_map(|e| {
            Some(RevisionRef {
                seq: e.reference.strip_prefix("seq:")?.parse().ok()?,
                result_blake3: e.blake3.clone()?,
            })
        })
        .collect();
    PlanOutcome {
        schema: profile.plan_schema,
        status: PlanStatus::AlreadyApplied,
        plan_id,
        base: None,
        head_before: head.clone(),
        head_after: head,
        cursor_after,
        group: RevisionGroup {
            first_seq: revisions.first().map(|r| r.seq),
            last_seq: revisions.last().map(|r| r.seq),
            revisions,
        },
        ops: vec![],
        diff: vec![],
        diff_truncated: false,
        ledger_ids: prior.iter().map(|e| e.id.clone()).collect(),
    }
}

/// Why `group` is not the newest thing in the project, if it is not. Equal revision numbers are not
/// enough: an undo followed by other edits uses the same numbers again, so each result hash is compared.
pub(crate) fn group_buried(project: &Project, group: &RevisionGroup) -> Option<String> {
    let last = group.last_seq?;
    let cursor = project.store.cursor();
    if cursor != last as usize {
        return Some(format!("project is at revision {cursor}, not {last}"));
    }
    let log = project.store.revisions();
    let replaced = group.revisions.iter().find(|r| {
        (r.seq as usize)
            .checked_sub(1)
            .and_then(|i| log.get(i))
            .is_none_or(|now| now.result_blake3 != r.result_blake3)
    })?;
    Some(format!(
        "revision {} is no longer the plan's: it was undone and edited over",
        replaced.seq
    ))
}

/// Undoes a whole revision group (the plan's revisions) in one call, refusing
/// when later revisions sit on top of it or have replaced it.
pub(crate) fn undo_group(
    project: &mut Project,
    group: &RevisionGroup,
) -> Result<usize, LedgerError> {
    let (Some(first), Some(last)) = (group.first_seq, group.last_seq) else {
        return Ok(0);
    };
    if let Some(why) = group_buried(project, group) {
        return Err(LedgerError::BadInput(format!(
            "cannot undo group {first}..{last}: {why}"
        )));
    }
    let n = (last - first + 1) as usize;
    for _ in 0..n {
        project.undo(None)?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_timeline::{SourceId, SourceInfo, Ticks};
    use rightkit_video_project::Access;

    const PROFILE: Profile = Profile {
        plan_schema: "test.edit-plan.v1",
        intent_schema: "test.plan-intent.v1",
        lock_label: "test ledger",
        rollback_reason: "rolled back",
        batch_reason: "one revision",
    };

    fn add_track(p: &mut Project, id: &str) {
        p.edit(Action::AddVideoTrack {
            track_id: id.into(),
        })
        .unwrap();
    }

    #[test]
    fn a_group_undone_and_edited_over_is_not_undone_again() {
        let dir = tempfile::tempdir().unwrap();
        Project::init(dir.path(), Some("p"), Fps::new(30, 1).unwrap()).unwrap();
        let mut p = Project::open(dir.path(), Access::Write).unwrap();
        p.edit(Action::RegisterSource {
            source: SourceInfo {
                id: SourceId::new("a".repeat(64)).unwrap(),
                duration: Ticks::from_millis(1_000),
                video: None,
                has_audio: true,
            },
        })
        .unwrap();
        let op = |id: &str| PlanOp {
            kind: OpKind::Action {
                action: Action::AddVideoTrack {
                    track_id: id.into(),
                },
            },
            rationale: None,
            evidence: vec![],
        };
        let plan = EditPlan {
            schema: PROFILE.plan_schema.into(),
            plan_id: Some("p1".into()),
            base_revision_hash: p.store.head_hash(),
            rebase: RebasePolicy::Reject,
            ops: vec![op("v1"), op("v2")],
            rationale: "two tracks".into(),
            actor: Actor::agent("test"),
        };
        let group = apply_plan(&PROFILE, &mut p, &plan, false, Utc::now())
            .unwrap()
            .group;

        // The user undoes the plan and makes as many edits of their own.
        p.undo(None).unwrap();
        p.undo(None).unwrap();
        add_track(&mut p, "mine1");
        add_track(&mut p, "mine2");
        let head = p.store.head_hash();

        assert!(undo_group(&mut p, &group).is_err());
        assert_eq!(p.store.head_hash(), head);
    }

    #[test]
    fn a_landed_plan_id_does_not_answer_for_another_document() {
        let dir = tempfile::tempdir().unwrap();
        Project::init(dir.path(), Some("p"), Fps::new(30, 1).unwrap()).unwrap();
        let mut p = Project::open(dir.path(), Access::Write).unwrap();
        let op = |id: &str| PlanOp {
            kind: OpKind::Action {
                action: Action::AddVideoTrack {
                    track_id: id.into(),
                },
            },
            rationale: None,
            evidence: vec![],
        };
        let mut plan = EditPlan {
            schema: PROFILE.plan_schema.into(),
            plan_id: Some("p1".into()),
            base_revision_hash: p.store.head_hash(),
            rebase: RebasePolicy::Reject,
            ops: vec![op("v1"), op("v2")],
            rationale: "two tracks".into(),
            actor: Actor::agent("test"),
        };
        apply_plan(&PROFILE, &mut p, &plan, false, Utc::now()).unwrap();
        let head = p.store.head_hash();

        plan.ops = vec![op("v3")];
        let Err(refused) = apply_plan(&PROFILE, &mut p, &plan, false, Utc::now()) else {
            panic!("another document under a landed id was accepted");
        };
        assert_eq!(refused.code(), "plan_id_conflict");
        assert_eq!(p.store.head_hash(), head);
    }
}
