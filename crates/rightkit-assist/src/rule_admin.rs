//! Proposing, approving and removing standing instructions from a client's JSON params, what an
//! approval covers, and the per-rule files a host keeps beside the records.
//!
//! An approval of a recipe covers exactly the tools the recipe had when the owner approved it. The
//! host says which tools a recipe has.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::instruction::{
    Action, ApprovalSource, Condition, OwnerApproval, StandingInstruction, Trigger,
};
use crate::owner_api::{bad, ApiError, ApiResult};
use crate::rule_runner::{self, BriefMemory, MAX_RULES};
use crate::state::AssistStore;

const NOTIFY_SCOPE: &str = "notify";
const RUN_SCOPE: &str = "tools:";
const LOG_ONLY_FILE: &str = "rules-log-only.json";

/// The scope an owner approval of `action` records.
pub fn authority(action: &Action, tools: impl Fn(&str) -> Vec<String>) -> String {
    match action {
        Action::Notify { .. } => NOTIFY_SCOPE.to_string(),
        Action::RunRecipe { recipe, .. } => format!("{RUN_SCOPE}{}", tools(recipe).join(",")),
    }
}

/// Whether the instruction is approved for everything it would do now.
pub fn covered(instruction: &StandingInstruction, tools: impl Fn(&str) -> Vec<String>) -> bool {
    let Some(approval) = &instruction.approval else {
        return false;
    };
    match &instruction.action {
        Action::Notify { .. } => true,
        Action::RunRecipe { recipe, .. } => {
            approval.scope.strip_prefix(RUN_SCOPE).is_some_and(|held| {
                tools(recipe)
                    .iter()
                    .all(|tool| held.split(',').any(|approved| approved == tool))
            })
        }
    }
}

/// Why a rule that matched does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holdback {
    /// Removed, changed, switched off or no longer covered by its approval.
    Stale,
    /// Approved to be logged only.
    LogOnly,
}

/// The files beside the records: which rules are log-only, and each brief's last change key.
pub struct RuleFiles {
    dir: PathBuf,
    warn: fn(&str, String),
}

impl RuleFiles {
    /// `warn` takes an event name and a message when a file cannot be written.
    pub fn new(dir: PathBuf, warn: fn(&str, String)) -> RuleFiles {
        RuleFiles { dir, warn }
    }

    pub fn log_only(&self) -> BTreeMap<String, u32> {
        std::fs::read(self.dir.join(LOG_ONLY_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn is_log_only(&self, instruction_id: &str) -> bool {
        self.log_only().contains_key(instruction_id)
    }

    fn set_log_only(&self, id: &str, revision: Option<u32>) {
        let mut map = self.log_only();
        let changed = match revision {
            Some(revision) => map.insert(id.to_string(), revision) != Some(revision),
            None => map.remove(id).is_some(),
        };
        if !changed {
            return;
        }
        if let Err(error) = rightkit_fs::ensure_private_dir(&self.dir) {
            (self.warn)("rules.log_only_dir_failed", error.to_string());
            return;
        }
        let bytes = match serde_json::to_vec(&map) {
            Ok(bytes) => bytes,
            Err(error) => {
                (self.warn)("rules.log_only_encode_failed", error.to_string());
                return;
            }
        };
        if let Err(error) = rightkit_fs::atomic_write_private(&self.dir.join(LOG_ONLY_FILE), &bytes)
        {
            (self.warn)("rules.log_only_write_failed", error.to_string());
        }
    }

    fn brief_key_path(&self, instruction_id: &str) -> PathBuf {
        self.dir.join(format!("brief-key-{instruction_id}.txt"))
    }
}

impl BriefMemory for RuleFiles {
    fn last_key(&self, instruction_id: &str) -> Option<String> {
        std::fs::read_to_string(self.brief_key_path(instruction_id)).ok()
    }

    fn record_key(&self, instruction_id: &str, key: &str) {
        if let Err(error) = rightkit_fs::ensure_private_dir(&self.dir) {
            (self.warn)("rules.brief_key_dir_failed", error.to_string());
        }
        let path = self.brief_key_path(instruction_id);
        if let Err(error) = rightkit_fs::atomic_write_private(&path, key.as_bytes()) {
            (self.warn)("rules.brief_key_write_failed", error.to_string());
        }
    }
}

/// Whether a matched rule is held back. A removed or unapproved rule is `Stale`.
pub fn holdback<S: AssistStore>(
    store: &S,
    files: &RuleFiles,
    instruction_id: &str,
    tools: impl Fn(&str) -> Vec<String>,
) -> Result<Option<Holdback>, String> {
    let current = store
        .snapshot()?
        .instructions
        .get(instruction_id)
        .is_some_and(|stored| stored.is_active() && covered(stored, tools));
    Ok(if !current {
        Some(Holdback::Stale)
    } else if files.is_log_only(instruction_id) {
        Some(Holdback::LogOnly)
    } else {
        None
    })
}

/// Whether the stored rule is still the given revision, active and covered.
pub fn still_current<S: AssistStore>(
    store: &S,
    instruction: &StandingInstruction,
    tools: impl Fn(&str) -> Vec<String>,
) -> Result<bool, String> {
    Ok(store
        .snapshot()?
        .instructions
        .get(&instruction.id)
        .is_some_and(|stored| {
            stored.revision == instruction.revision && stored.is_active() && covered(stored, tools)
        }))
}

fn rule_id(params: &Value) -> ApiResult<String> {
    match params.get("id").and_then(Value::as_str) {
        Some(id) if rule_runner::plain_id(id) => Ok(id.to_string()),
        Some(_) => Err(bad("param `id` is not a plain id")),
        None => Err(bad("missing param `id`")),
    }
}

fn not_found() -> ApiError {
    ApiError::Refused {
        code: "not_found",
        message: "no rule has that id".to_string(),
    }
}

/// `rules`, `occurrences` and `logOnly`. `examples` is the host's wording for what a rule may do.
pub fn list<S: AssistStore>(
    store: &S,
    files: &RuleFiles,
    tools: impl Fn(&str) -> Vec<String>,
    examples: impl Fn(&Action) -> Value,
) -> ApiResult<Value> {
    let state = store.snapshot().map_err(ApiError::Storage)?;
    let rules: Vec<Value> = state
        .instructions
        .values()
        .map(|instruction| {
            let mut rule = rule_runner::instruction_json(instruction);
            if !covered(instruction, &tools) {
                rule["active"] = Value::Bool(false);
            }
            rule["examples"] = examples(&instruction.action);
            rule
        })
        .collect();
    let occurrences: Vec<Value> = state
        .occurrences
        .values()
        .map(|o| {
            json!({
                "key": o.key,
                "instruction": o.instruction_id,
                "revision": o.revision,
                "state": serde_json::to_value(o.state).unwrap_or(Value::Null),
                "createdAt": o.created_at,
            })
        })
        .collect();
    let log_only: Vec<String> = files.log_only().into_keys().collect();
    Ok(json!({ "rules": rules, "occurrences": occurrences, "logOnly": log_only }))
}

/// Stores a new rule, or a new revision of one; either way it waits for approval.
pub fn propose<S: AssistStore>(
    store: &S,
    params: &Value,
    known_recipe: impl Fn(&str) -> bool,
) -> ApiResult<Value> {
    let id = rule_id(params)?;
    let trigger: Trigger =
        serde_json::from_value(params.get("trigger").cloned().unwrap_or(Value::Null))
            .map_err(|_| bad("`trigger` is not a trigger (schedule, mail or check)"))?;
    let action: Action =
        serde_json::from_value(params.get("action").cloned().unwrap_or(Value::Null))
            .map_err(|_| bad("`action` is not an action (notify or run_recipe)"))?;
    let condition: Condition = match params.get("condition") {
        None | Some(Value::Null) => Condition::default(),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| bad("`condition` is not a condition"))?,
    };
    rule_runner::checked_trigger(&trigger).map_err(ApiError::BadInput)?;
    rule_runner::checked_action(&action, known_recipe).map_err(ApiError::BadInput)?;
    store
        .update(|state| {
            if !state.instructions.contains_key(&id) && state.instructions.len() >= MAX_RULES {
                return Err(ApiError::Refused {
                    code: "too_many_rules",
                    message: "remove a rule before proposing another".to_string(),
                });
            }
            match state.instructions.get_mut(&id) {
                Some(existing) => existing.revise(trigger, condition, action),
                None => state.put_instruction(StandingInstruction::propose(
                    &id, trigger, condition, action, false,
                )),
            }
            Ok(state
                .instructions
                .get(&id)
                .map(rule_runner::instruction_json)
                .unwrap_or(Value::Null))
        })
        .map_err(ApiError::Storage)?
}

/// The owner's approval of the revision they were shown. Call it only for the owner's own
/// interface; `reference` names it.
pub fn approve<S: AssistStore>(
    store: &S,
    files: &RuleFiles,
    params: &Value,
    now: i64,
    reference: &str,
    tools: impl Fn(&str) -> Vec<String>,
) -> ApiResult<Value> {
    let id = rule_id(params)?;
    let revision = params
        .get("revision")
        .and_then(Value::as_u64)
        .and_then(|r| u32::try_from(r).ok())
        .ok_or_else(|| bad("`revision` is the revision shown to the owner"))?;
    let scope = store
        .snapshot()
        .map_err(ApiError::Storage)?
        .instructions
        .get(&id)
        .map(|instruction| authority(&instruction.action, tools))
        .ok_or_else(not_found)?;
    let approval = OwnerApproval {
        source: ApprovalSource::ApprovalPrompt,
        revision,
        approved_at: now,
        reference: reference.to_string(),
        content_digest: String::new(),
        scope,
    };
    let log_only = params
        .get("logOnly")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    store
        .update(|state| state.approve_instruction(&id, approval))
        .map_err(ApiError::Storage)?
        .map_err(|why| ApiError::Refused {
            code: "approval_refused",
            message: why,
        })?;
    files.set_log_only(&id, log_only.then_some(revision));
    Ok(json!({ "id": id, "revision": revision, "enabled": true, "logOnly": log_only }))
}

pub fn disable<S: AssistStore>(store: &S, params: &Value) -> ApiResult<Value> {
    let id = rule_id(params)?;
    let found = store
        .update(|state| {
            state
                .instructions
                .get_mut(&id)
                .map(|i| i.enabled = false)
                .is_some()
        })
        .map_err(ApiError::Storage)?;
    if !found {
        return Err(not_found());
    }
    Ok(json!({ "id": id, "enabled": false }))
}

pub fn remove<S: AssistStore>(store: &S, files: &RuleFiles, params: &Value) -> ApiResult<Value> {
    let id = rule_id(params)?;
    let removed = store
        .update(|state| state.instructions.remove(&id).is_some())
        .map_err(ApiError::Storage)?;
    files.set_log_only(&id, None);
    Ok(json!({ "id": id, "removed": removed }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::MemoryAssistStore;

    fn files(name: &str) -> RuleFiles {
        let dir = std::env::temp_dir().join(format!("rule-admin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        RuleFiles::new(dir, |_, _| {})
    }

    fn one(_: &str) -> Vec<String> {
        vec!["read".to_string()]
    }

    fn two(_: &str) -> Vec<String> {
        vec!["read".to_string(), "write".to_string()]
    }

    #[test]
    fn a_recipe_that_gains_a_tool_is_no_longer_covered() {
        let store = MemoryAssistStore::default();
        let files = files("gain");
        let rule = json!({
            "id": "r1",
            "trigger": { "type": "schedule", "schedule_id": "s1" },
            "action": { "type": "run_recipe", "recipe": "brief" },
        });
        let proposed = propose(&store, &rule, |_| true);
        assert!(proposed.is_ok());
        let params = json!({ "id": "r1", "revision": 1 });
        assert!(approve(&store, &files, &params, 10, "test", one).is_ok());
        assert_eq!(holdback(&store, &files, "r1", one), Ok(None));
        assert_eq!(
            holdback(&store, &files, "r1", two),
            Ok(Some(Holdback::Stale))
        );
    }

    #[test]
    fn a_log_only_approval_holds_the_rule_back() {
        let store = MemoryAssistStore::default();
        let files = files("log");
        let rule = json!({
            "id": "r1",
            "trigger": { "type": "schedule", "schedule_id": "s1" },
            "action": { "type": "notify", "text": "hello" },
        });
        assert!(propose(&store, &rule, |_| true).is_ok());
        let params = json!({ "id": "r1", "revision": 1, "logOnly": true });
        assert!(approve(&store, &files, &params, 10, "test", one).is_ok());
        assert_eq!(
            holdback(&store, &files, "r1", one),
            Ok(Some(Holdback::LogOnly))
        );
        assert!(remove(&store, &files, &json!({ "id": "r1" })).is_ok());
        assert!(!files.is_log_only("r1"));
    }
}
