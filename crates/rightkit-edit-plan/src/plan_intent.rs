//! Durable transaction intents for edit-plan application.
//!
//! Applying a plan writes two things that cannot be made atomic together: the
//! timeline (`timeline.json`) and the decision ledger (one receipt per op). So
//! every application persists an intent first, at
//! `feedback/plan-intents/<blake3(plan_id)>.json`:
//!
//! 1. Before the timeline save, the intent is written with `status: pending`. It
//!    records the plan id, the plan content hash, the base head (the timeline
//!    hash before the plan), the expected resulting head, the timestamp, and the
//!    complete list of receipts (ledger inputs) the plan will write.
//! 2. After the save, each receipt is appended to the ledger. Appends are
//!    idempotent per `client_request_id`, so writing a receipt twice is harmless.
//! 3. The intent is rewritten with `status: complete`.
//!
//! A plan counts as applied only when its intent is complete AND every expected
//! receipt exists. A partial receipt set is never read as applied.
//!
//! Intents go through `rightkit_fs::atomic_write`, the same write
//! path as the timeline and project metadata.
//!
//! Schema (the host's `Profile::intent_schema`):
//!
//! ```text
//! { "schema", "plan_id", "plan_hash", "base_revision_hash", "expected_head_hash",
//!   "ts" (RFC 3339 UTC, used for every receipt written from this intent),
//!   "receipts": [DecisionInput, ...] (op order; client_request_id = "{plan_id}#{index}"),
//!   "status": "pending" | "complete" }
//! ```
//!
//! Recovery decision table ([`recover_plans`]), evaluated per unfinished intent
//! (`pending`, or any receipt missing) against the current project head:
//!
//! | project head                        | receipts present | action                                              |
//! |-------------------------------------|------------------|-----------------------------------------------------|
//! | equals `expected_head_hash`         | any              | append the missing receipts, mark `complete`         |
//! | equals `base_revision_hash`, pending| none             | nothing landed: discard the intent                   |
//! | anything else                       | any              | typed error naming the plan; nothing changed for it  |

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rightkit_fs::{atomic_write_with, AtomicOptions};
use rightkit_video_project::{Project, ProjectError};
use serde::{Deserialize, Serialize};

use crate::error::LedgerError;
use crate::ledger::{DecisionInput, Ledger, LedgerEntry};
use crate::Profile;

/// Directory under the project root holding one intent file per plan id.
const INTENT_DIR: &str = "feedback/plan-intents";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentStatus {
    /// Written before the timeline save; not yet known to be finished.
    Pending,
    /// Timeline saved and every receipt written.
    Complete,
}

/// A durable record of one plan application. See the module docs for the protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanIntent {
    pub schema: String,
    pub plan_id: String,
    pub plan_hash: String,
    /// Timeline head before the plan was applied.
    pub base_revision_hash: String,
    /// Timeline head the plan produces.
    pub expected_head_hash: String,
    /// RFC 3339 UTC, second precision; stamped on every receipt written from this intent.
    pub ts: String,
    /// Every receipt the application writes, in op order.
    pub receipts: Vec<DecisionInput>,
    pub status: IntentStatus,
}

/// What [`recover_plans`] did for one unfinished application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Recovery {
    /// The timeline had reached the planned head; missing receipts were written and the
    /// intent marked complete.
    Completed {
        plan_id: String,
        receipts_written: usize,
    },
    /// Nothing landed (the head was still the base); the intent was removed.
    Discarded { plan_id: String },
}

/// Ledger `client_request_id` of the receipt for op `index` of plan `plan_id`.
pub(crate) fn receipt_key(plan_id: &str, index: usize) -> String {
    format!("{plan_id}#{index}")
}

/// Where the intent for `plan_id` lives under `project_dir`.
fn intent_path(project_dir: &Path, plan_id: &str) -> PathBuf {
    project_dir.join(INTENT_DIR).join(format!(
        "{}.json",
        rightkit_fs::digest::blake3_bytes(plan_id.as_bytes())
    ))
}

fn plan_error(plan_id: &str, detail: impl Into<String>) -> LedgerError {
    LedgerError::PlanRecovery {
        plan_id: plan_id.into(),
        detail: detail.into(),
    }
}

fn validate_intent(profile: &Profile, intent: &PlanIntent) -> Result<(), LedgerError> {
    if intent.schema != profile.intent_schema {
        return Err(plan_error(
            &intent.plan_id,
            format!(
                "intent schema is {:?}, expected {}",
                intent.schema, profile.intent_schema
            ),
        ));
    }
    if intent.receipts.is_empty() {
        return Err(plan_error(&intent.plan_id, "intent lists no receipts"));
    }
    for (i, r) in intent.receipts.iter().enumerate() {
        if r.client_request_id.as_deref() != Some(receipt_key(&intent.plan_id, i).as_str()) {
            return Err(plan_error(
                &intent.plan_id,
                format!(
                    "receipt {i} does not carry the key {}",
                    receipt_key(&intent.plan_id, i)
                ),
            ));
        }
    }
    Ok(())
}

fn read_intent_file(profile: &Profile, path: &Path) -> Result<PlanIntent, LedgerError> {
    let bytes =
        fs::read(path).map_err(|e| LedgerError::io(format!("reading {}", path.display()), e))?;
    let intent: PlanIntent = serde_json::from_slice(&bytes).map_err(|e| {
        plan_error(
            &path.display().to_string(),
            format!("intent file is not valid: {e}"),
        )
    })?;
    validate_intent(profile, &intent)?;
    Ok(intent)
}

/// The intent for `plan_id`, if one exists.
fn read_intent(
    profile: &Profile,
    project_dir: &Path,
    plan_id: &str,
) -> Result<Option<PlanIntent>, LedgerError> {
    let path = intent_path(project_dir, plan_id);
    if !path.is_file() {
        return Ok(None);
    }
    let intent = read_intent_file(profile, &path)?;
    if intent.plan_id != plan_id {
        return Err(plan_error(plan_id, "intent file names a different plan"));
    }
    Ok(Some(intent))
}

fn is_intent_file_name(name: &str) -> bool {
    // `<64 hex>.json`; rightkit temp files (`.rktmp-` marker) never match.
    name.len() == 69
        && name.ends_with(".json")
        && name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
}

/// Every intent in the project, sorted by plan id.
pub fn list_intents(profile: &Profile, project_dir: &Path) -> Result<Vec<PlanIntent>, LedgerError> {
    let dir = project_dir.join(INTENT_DIR);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let listing =
        fs::read_dir(&dir).map_err(|e| LedgerError::io(format!("listing {}", dir.display()), e))?;
    let mut out = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|e| LedgerError::io(format!("listing {}", dir.display()), e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_intent_file_name(&name) {
            continue;
        }
        let intent = read_intent_file(profile, &entry.path())?;
        if intent_path(project_dir, &intent.plan_id) != entry.path() {
            return Err(plan_error(
                &intent.plan_id,
                format!("intent file {name} does not match its plan id"),
            ));
        }
        out.push(intent);
    }
    out.sort_by(|a, b| a.plan_id.cmp(&b.plan_id));
    Ok(out)
}

/// Writes an intent atomically (creating the intent directory if needed).
pub(crate) fn write_intent(project_dir: &Path, intent: &PlanIntent) -> Result<(), LedgerError> {
    let path = intent_path(project_dir, &intent.plan_id);
    let mut bytes = serde_json::to_vec_pretty(intent).expect("intent serializes");
    bytes.push(b'\n');
    atomic_write_with(
        &path,
        AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(&bytes),
    )
    .map_err(|e| LedgerError::io(format!("writing {}", path.display()), e.into()))?;
    Ok(())
}

fn remove_intent(project_dir: &Path, plan_id: &str) -> Result<(), LedgerError> {
    let path = intent_path(project_dir, plan_id);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(LedgerError::io(format!("removing {}", path.display()), e)),
    }
}

/// Receipts for ops `0..count` of `plan_id`, by op index; `None` where the ledger lacks one.
pub(crate) fn expected_receipts(
    ledger: &Ledger,
    plan_id: &str,
    count: usize,
) -> Result<Vec<Option<LedgerEntry>>, LedgerError> {
    let mut by_key: HashMap<String, LedgerEntry> = HashMap::new();
    for view in ledger.replay()? {
        if let Some(key) = view.entry.client_request_id.clone() {
            by_key.insert(key, view.entry);
        }
    }
    Ok((0..count)
        .map(|i| by_key.get(&receipt_key(plan_id, i)).cloned())
        .collect())
}

/// Applied state of one plan, read without writing.
pub(crate) enum PlanState {
    /// Nothing landed: no intent and no receipts.
    Fresh,
    /// Applied: every receipt exists, in op order.
    Applied(Vec<LedgerEntry>),
}

/// Classifies `plan_id` (with `op_count` ops in the plan) from its intent and receipts.
///
/// - Intent or receipts of another document (`plan_hash`): refused as a conflict of the id.
/// - Intent present: applied only if complete and every receipt exists; otherwise a
///   typed error (recovery is the only thing that may finish it).
/// - No intent: fresh if no receipts; applied if the full receipt set exists (plans
///   applied before intents existed); otherwise a partial set, which is an error.
pub(crate) fn plan_state(
    profile: &Profile,
    project_dir: &Path,
    ledger: &Ledger,
    plan_id: &str,
    plan_hash: &str,
    op_count: usize,
) -> Result<PlanState, LedgerError> {
    match read_intent(profile, project_dir, plan_id)? {
        Some(intent) => {
            if intent.plan_hash != plan_hash {
                return Err(LedgerError::PlanIdConflict(plan_id.to_string()));
            }
            let count = intent.receipts.len();
            let receipts = expected_receipts(ledger, plan_id, count)?;
            let present = receipts.iter().filter(|r| r.is_some()).count();
            if intent.status == IntentStatus::Complete && present == count {
                return Ok(PlanState::Applied(receipts.into_iter().flatten().collect()));
            }
            Err(plan_error(
                plan_id,
                format!(
                    "application is unfinished ({present} of {count} receipts, intent {:?}); \
                     apply without dry run to recover it",
                    intent.status
                ),
            ))
        }
        None => {
            let receipts = expected_receipts(ledger, plan_id, op_count)?;
            let present = receipts.iter().filter(|r| r.is_some()).count();
            if present == 0 {
                Ok(PlanState::Fresh)
            } else if op_count > 0 && present == op_count {
                let applied: Vec<LedgerEntry> = receipts.into_iter().flatten().collect();
                let other = applied.iter().any(|entry| {
                    entry.evidence.iter().any(|e| {
                        e.kind == "edit_plan"
                            && e.blake3.as_deref().is_some_and(|hash| hash != plan_hash)
                    })
                });
                if other {
                    return Err(LedgerError::PlanIdConflict(plan_id.to_string()));
                }
                Ok(PlanState::Applied(applied))
            } else {
                Err(plan_error(
                    plan_id,
                    format!(
                        "{present} of {op_count} receipts exist and no transaction intent does; \
                         the application is partial and cannot be trusted"
                    ),
                ))
            }
        }
    }
}

fn parse_ts(intent: &PlanIntent) -> Result<DateTime<Utc>, LedgerError> {
    DateTime::parse_from_rfc3339(&intent.ts)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| plan_error(&intent.plan_id, format!("intent timestamp is invalid: {e}")))
}

/// Settles every unfinished plan application in the project against the project head
/// (see the decision table in the module docs). Writes ledger receipts and intent
/// files, so it needs a project opened for writing. Stops at the first plan it cannot
/// settle and returns its typed error; plans settled before that stay settled.
pub fn recover_plans(profile: &Profile, project: &Project) -> Result<Vec<Recovery>, LedgerError> {
    if !project.is_writable() {
        return Err(LedgerError::Project(ProjectError::BadInput(
            "project was opened read-only".into(),
        )));
    }
    let ledger = Ledger::for_project(project, profile.lock_label);
    let head = project.store.head_hash();
    let mut out = Vec::new();
    for intent in list_intents(profile, &project.dir)? {
        let count = intent.receipts.len();
        let receipts = expected_receipts(&ledger, &intent.plan_id, count)?;
        let present = receipts.iter().filter(|r| r.is_some()).count();
        if intent.status == IntentStatus::Complete && present == count {
            continue;
        }
        if head == intent.expected_head_hash {
            let at = parse_ts(&intent)?;
            let mut written = 0;
            for (input, have) in intent.receipts.iter().zip(&receipts) {
                if have.is_none() {
                    ledger.append(input.clone(), at)?;
                    written += 1;
                }
            }
            let mut done = intent.clone();
            done.status = IntentStatus::Complete;
            write_intent(&project.dir, &done)?;
            out.push(Recovery::Completed {
                plan_id: intent.plan_id.clone(),
                receipts_written: written,
            });
        } else if head == intent.base_revision_hash
            && present == 0
            && intent.status == IntentStatus::Pending
        {
            remove_intent(&project.dir, &intent.plan_id)?;
            out.push(Recovery::Discarded {
                plan_id: intent.plan_id.clone(),
            });
        } else {
            return Err(plan_error(
                &intent.plan_id,
                format!(
                    "project head {head} is neither the planned base {} nor the expected result {}, \
                     and {present} of {count} receipts exist; left unchanged for manual resolution",
                    intent.base_revision_hash, intent.expected_head_hash
                ),
            ));
        }
    }
    Ok(out)
}
