//! Crash recovery for plan application (`plan_intent`).
//!
//! These are unit-level tests by design. A termination between the timeline save
//! and the ledger receipts is hard to provoke without fault injection, so no
//! end-to-end run can reach it. `apply_plan_faulted` takes a `FailPoint` and
//! returns at that exact point with no cleanup, leaving the disk as a killed
//! process would. Each test then reopens the project and calls apply again.
//!
//! Approved unit tests: Adrian, 2026-11-03, "Go with your recco for cur" (exception 2: no
//! end-to-end run can terminate the process at those points; relayed by the Orchestrator).

use chrono::{TimeZone, Utc};
use rightkit_edit_plan::ledger::{Actor, Ledger};
use rightkit_edit_plan::plan::*;
use rightkit_edit_plan::plan_intent::{list_intents, recover_plans, IntentStatus, Recovery};
use rightkit_edit_plan::{LedgerError, Profile};
use rightkit_timeline::{Action, Fps, SourceId, SourceInfo, Ticks, VideoClip, VideoStreamInfo};
use rightkit_video_project::{Access, Project};

const PLAN_ID: &str = "crash-plan";

const PROFILE: Profile = Profile {
    plan_schema: "test.edit-plan.v1",
    intent_schema: "test.plan-intent.v1",
    lock_label: "test ledger",
    rollback_reason: "rolled back",
    batch_reason: "one revision",
};

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 6, 1, 0, 0).unwrap()
}

fn sid() -> SourceId {
    SourceId::new("a".repeat(64)).unwrap()
}

fn clip(id: &str, from: i64, to: i64) -> VideoClip {
    VideoClip {
        id: id.into(),
        source: sid(),
        source_in: Ticks::from_millis(from * 1000),
        source_out: Ticks::from_millis(to * 1000),
    }
}

fn setup() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    Project::init(dir.path(), Some("p"), Fps::new(30, 1).unwrap()).unwrap();
    let mut p = Project::open(dir.path(), Access::Write).unwrap();
    p.edit(Action::RegisterSource {
        source: SourceInfo {
            id: sid(),
            duration: Ticks::from_millis(60_000),
            video: Some(VideoStreamInfo {
                width: 1920,
                height: 1080,
                duration: None,
            }),
            has_audio: true,
        },
    })
    .unwrap();
    p.edit(Action::AddVideoTrack {
        track_id: "v1".into(),
    })
    .unwrap();
    (dir, p)
}

fn insert(index: usize, c: VideoClip) -> PlanOp {
    PlanOp {
        kind: OpKind::Action {
            action: Action::InsertClip {
                track_id: "v1".into(),
                index,
                clip: c,
            },
        },
        rationale: None,
        evidence: vec![],
    }
}

/// A two-op plan with a fixed id, so receipt keys are predictable.
fn two_op_plan(p: &Project) -> EditPlan {
    EditPlan {
        schema: PROFILE.plan_schema.into(),
        plan_id: Some(PLAN_ID.into()),
        base_revision_hash: p.store.head_hash(),
        rebase: RebasePolicy::Reject,
        ops: vec![insert(0, clip("c1", 0, 5)), insert(1, clip("c2", 10, 15))],
        rationale: "tighten the intro".into(),
        actor: Actor::agent("legion"),
    }
}

/// Closes a project handle the way a dying process would: no further writes.
fn crash(p: Project) -> std::path::PathBuf {
    let dir = p.dir.clone();
    drop(p);
    dir
}

/// Asserts the plan's receipt set is exactly `ops` receipts in op order, the
/// intent is complete, and the ledger chain verifies.
fn assert_complete(p: &Project, ops: usize) {
    let ledger = Ledger::for_project(p, PROFILE.lock_label);
    let chain = ledger.verify().unwrap();
    assert!(chain.ok, "ledger chain broken: {:?}", chain.broken_at);
    let keys: Vec<String> = ledger
        .replay()
        .unwrap()
        .into_iter()
        .filter_map(|v| v.entry.client_request_id)
        .collect();
    let expected: Vec<String> = (0..ops).map(|i| format!("{PLAN_ID}#{i}")).collect();
    assert_eq!(keys, expected, "receipt set must be complete and unique");
    let intents = list_intents(&PROFILE, &p.dir).unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].status, IntentStatus::Complete);
}

#[test]
fn termination_after_save_before_any_receipt_applies_exactly_once() {
    // Unit-level by design: see the module docs.
    let (_d, mut p) = setup();
    let base_cursor = p.store.cursor();
    let pl = two_op_plan(&p);

    let crashed = apply_plan_faulted(
        &PROFILE,
        &mut p,
        &pl,
        false,
        now(),
        Some(FailPoint::AfterTimelineSave),
    );
    assert!(crashed.is_err());
    let dir = crash(p);

    // The timeline landed; no receipt did; the intent is still pending.
    let mut p = Project::open(&dir, Access::Write).unwrap();
    assert_eq!(p.store.cursor(), base_cursor + 2);
    assert_eq!(
        Ledger::for_project(&p, PROFILE.lock_label)
            .replay()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        list_intents(&PROFILE, &p.dir).unwrap()[0].status,
        IntentStatus::Pending
    );

    // Explicit recovery finishes the two receipts from the expected head.
    let settled = recover_plans(&PROFILE, &p).unwrap();
    assert_eq!(
        settled,
        vec![Recovery::Completed {
            plan_id: PLAN_ID.into(),
            receipts_written: 2,
        }]
    );

    // Applying again reports the plan as already applied, with no second edit.
    let out = apply_plan(&PROFILE, &mut p, &pl, false, now()).unwrap();
    assert_eq!(out.status, PlanStatus::AlreadyApplied);
    assert_eq!(
        p.store.cursor(),
        base_cursor + 2,
        "exactly one applied edit"
    );
    assert_complete(&p, 2);
}

#[test]
fn termination_after_first_of_two_receipts_completes_without_duplicates() {
    // Unit-level by design: see the module docs.
    let (_d, mut p) = setup();
    let base_cursor = p.store.cursor();
    let pl = two_op_plan(&p);

    let crashed = apply_plan_faulted(
        &PROFILE,
        &mut p,
        &pl,
        false,
        now(),
        Some(FailPoint::AfterReceipts(1)),
    );
    assert!(crashed.is_err());
    let dir = crash(p);

    let mut p = Project::open(&dir, Access::Write).unwrap();
    assert_eq!(
        Ledger::for_project(&p, PROFILE.lock_label)
            .replay()
            .unwrap()
            .len(),
        1,
        "partial receipt set on disk"
    );

    // The next apply finishes the missing receipt and does not rewrite the first.
    let out = apply_plan(&PROFILE, &mut p, &pl, false, now()).unwrap();
    assert_eq!(out.status, PlanStatus::AlreadyApplied);
    assert_eq!(
        p.store.cursor(),
        base_cursor + 2,
        "exactly one applied edit"
    );
    assert_complete(&p, 2);
}

#[test]
fn partial_receipts_are_never_reported_as_applied() {
    // Unit-level by design: see the module docs.
    let (_d, mut p) = setup();
    let pl = two_op_plan(&p);

    let _ = apply_plan_faulted(
        &PROFILE,
        &mut p,
        &pl,
        false,
        now(),
        Some(FailPoint::AfterReceipts(1)),
    );
    let dir = crash(p);

    // A dry run must not report the partial set as applied, and must not write.
    let mut p = Project::open(&dir, Access::Write).unwrap();
    let err = apply_plan(&PROFILE, &mut p, &pl, true, now()).unwrap_err();
    match &err {
        LedgerError::PlanRecovery { plan_id, .. } => assert_eq!(plan_id, PLAN_ID),
        other => panic!("expected a recovery error naming the plan, got {other:?}"),
    }
    assert_eq!(err.code(), "plan_recovery_required");
    assert_eq!(
        Ledger::for_project(&p, PROFILE.lock_label)
            .replay()
            .unwrap()
            .len(),
        1,
        "dry run wrote nothing"
    );
    assert_eq!(
        list_intents(&PROFILE, &p.dir).unwrap()[0].status,
        IntentStatus::Pending
    );
}

#[test]
fn termination_after_intent_before_save_discards_and_applies_once() {
    // Unit-level by design: see the module docs.
    let (_d, mut p) = setup();
    let base_cursor = p.store.cursor();
    let pl = two_op_plan(&p);

    let _ = apply_plan_faulted(
        &PROFILE,
        &mut p,
        &pl,
        false,
        now(),
        Some(FailPoint::AfterIntent),
    );
    let dir = crash(p);

    // Nothing landed: the head is still the base, so recovery discards the intent.
    let mut p = Project::open(&dir, Access::Write).unwrap();
    assert_eq!(p.store.cursor(), base_cursor);
    let settled = recover_plans(&PROFILE, &p).unwrap();
    assert_eq!(
        settled,
        vec![Recovery::Discarded {
            plan_id: PLAN_ID.into(),
        }]
    );
    assert!(list_intents(&PROFILE, &p.dir).unwrap().is_empty());

    // The plan now applies normally, exactly once.
    let out = apply_plan(&PROFILE, &mut p, &pl, false, now()).unwrap();
    assert_eq!(out.status, PlanStatus::Applied);
    assert_eq!(p.store.cursor(), base_cursor + 2);
    assert_complete(&p, 2);
}

#[test]
fn unexplained_head_is_a_typed_error_and_changes_nothing() {
    // Unit-level by design: see the module docs.
    let (_d, mut p) = setup();
    let pl = two_op_plan(&p);

    let _ = apply_plan_faulted(
        &PROFILE,
        &mut p,
        &pl,
        false,
        now(),
        Some(FailPoint::AfterIntent),
    );
    let dir = crash(p);

    // Someone edited the timeline after the crash: the head is neither base nor expected.
    let mut p = Project::open(&dir, Access::Write).unwrap();
    p.edit(Action::AddVideoTrack {
        track_id: "v2".into(),
    })
    .unwrap();

    let err = apply_plan(&PROFILE, &mut p, &pl, false, now()).unwrap_err();
    match &err {
        LedgerError::PlanRecovery { plan_id, .. } => assert_eq!(plan_id, PLAN_ID),
        other => panic!("expected a recovery error naming the plan, got {other:?}"),
    }
    assert_eq!(
        Ledger::for_project(&p, PROFILE.lock_label)
            .replay()
            .unwrap()
            .len(),
        0,
        "no receipt written"
    );
    assert_eq!(
        list_intents(&PROFILE, &p.dir).unwrap()[0].status,
        IntentStatus::Pending
    );
}
