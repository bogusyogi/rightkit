//! Proposing, approving and removing standing instructions from a client's JSON params, what an
//! approval covers, and the per-rule files a host keeps beside the records.
//!
//! An approval of a recipe covers exactly the tools the recipe had when the owner approved it. The
//! host says which tools a recipe has.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rightkit_agent_engine_attention::inbox::{InboxState, NewInboxItem, RaiseOutcome};
use serde_json::{json, Value};

#[cfg(feature = "journal")]
use rightkit_agent_task_contract::intent::EngineTrigger;

use crate::instruction::{
    Action, ApprovalSource, Condition, OwnerApproval, StandingInstruction, Trigger,
};
use crate::methods::{RULE_APPROVE, RULE_DISABLE, RULE_LIST, RULE_PROPOSE, RULE_REMOVE};
use crate::owner_api::{bad, ApiError, ApiResult};
use crate::rule_runner::{self, BriefMemory, RunStart, MAX_RULES};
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
        self.read_log_only().unwrap_or_default()
    }

    /// True for every rule while the list is damaged: a rule must not act for real by mistake.
    pub fn is_log_only(&self, instruction_id: &str) -> bool {
        self.read_log_only()
            .is_none_or(|list| list.contains_key(instruction_id))
    }

    /// `None` when the list is there but cannot be read.
    fn read_log_only(&self) -> Option<BTreeMap<String, u32>> {
        match std::fs::read(self.dir.join(LOG_ONLY_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(BTreeMap::new()),
            Err(_) => None,
        }
    }

    fn set_log_only(&self, id: &str, revision: Option<u32>) {
        // Writing over a damaged list would drop its other entries.
        let Some(mut map) = self.read_log_only() else {
            (self.warn)("rules.log_only_damaged", LOG_ONLY_FILE.to_string());
            return;
        };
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

    #[test]
    fn a_damaged_log_only_list_holds_every_rule_back() {
        let files = files("damaged-log-only");
        std::fs::create_dir_all(&files.dir).unwrap();
        std::fs::write(files.dir.join(LOG_ONLY_FILE), b"{ not json").unwrap();
        assert!(files.is_log_only("r1"));
    }
}

// ---- the checks a host runs before a notice or a run --------------------------------------

/// Raises `item` through `raise` unless the standing instruction that made it is stale or
/// approved to be logged only; a held item is reported as suppressed.
pub fn raise_unless_held<H: rule_runner::RuleHost>(
    host: &H,
    files: &RuleFiles,
    tools: impl Fn(&str) -> Vec<String>,
    item: NewInboxItem,
    raise: impl FnOnce(NewInboxItem) -> Result<RaiseOutcome, String>,
) -> Result<RaiseOutcome, String> {
    if let Some(instruction) = item.check_id.strip_prefix("instruction.") {
        let held = holdback(&host.store(), files, instruction, tools)?;
        if let Some(held) = held {
            match held {
                Holdback::Stale => {
                    host.info("rules.notice_stale", json!({ "instruction": instruction }));
                }
                Holdback::LogOnly => host.info(
                    "rules.would_notify",
                    json!({ "instruction": instruction, "item": item.id }),
                ),
            }
            return Ok(RaiseOutcome::Suppressed {
                id: item.id,
                state: InboxState::Dismissed,
            });
        }
    }
    raise(item)
}

/// True when this instruction runs `brief_recipe` and `change_key` says nothing it could report
/// changed since its last run.
pub fn brief_skips_run<H: rule_runner::RuleHost>(
    host: &H,
    files: &RuleFiles,
    brief_recipe: &str,
    instruction: &StandingInstruction,
    change_key: impl FnOnce() -> Option<String>,
) -> bool {
    let Action::RunRecipe { recipe, .. } = &instruction.action else {
        return false;
    };
    if recipe != brief_recipe {
        return false;
    }
    let Some(now_key) = change_key() else {
        return false;
    };
    let unchanged = rule_runner::brief_unchanged(files, &instruction.id, &now_key);
    if unchanged {
        host.info(
            "rules.brief_unchanged",
            json!({ "instruction": instruction.id }),
        );
    }
    unchanged
}

/// Where a host submits a standing instruction's run. Errors are the host's error codes.
pub trait RunQueue {
    type Run;
    /// `scheduled` is true for a schedule trigger, false for a mail or check signal.
    fn build(
        &self,
        scheduled: bool,
        instruction: &StandingInstruction,
        key: &str,
        recipe: &str,
    ) -> Result<Self::Run, String>;
    fn submit(&self, run: &Self::Run) -> Result<(), String>;
}

/// [`rule_runner::RuleHost::start_run`] with its checks in order: the approval still holds, the
/// rule is not log-only, there is a queue, the run builds, the occurrence is marked running.
pub fn start_checked_run<H: rule_runner::RuleHost, Q: RunQueue>(
    host: &H,
    files: &RuleFiles,
    tools: impl Fn(&str) -> Vec<String>,
    queue: Option<&Q>,
    instruction: &StandingInstruction,
    key: &str,
    mark_running: &mut dyn FnMut() -> bool,
) -> RunStart {
    let Action::RunRecipe { recipe, .. } = &instruction.action else {
        return RunStart::Skipped;
    };
    let instruction_id = instruction.id.as_str();
    let current = still_current(&host.store(), instruction, tools).unwrap_or_else(|error| {
        host.warn("rules.liveness_unread", json!({ "message": error }));
        false
    });
    if !current {
        host.info(
            "rules.run_stale",
            json!({ "instruction": instruction_id, "revision": instruction.revision }),
        );
        return RunStart::Skipped;
    }
    if files.is_log_only(instruction_id) {
        host.info(
            "rules.would_run",
            json!({ "instruction": instruction_id, "recipe": recipe }),
        );
        return RunStart::Skipped;
    }
    let Some(queue) = queue else {
        host.info("rules.no_journal", json!({}));
        return RunStart::Skipped;
    };
    let scheduled = matches!(instruction.trigger, Trigger::Schedule { .. });
    let run = match queue.build(scheduled, instruction, key, recipe) {
        Ok(run) => run,
        Err(code) => {
            host.warn("rules.run_not_built", json!({ "code": code }));
            return RunStart::Skipped;
        }
    };
    if !mark_running() {
        return RunStart::Skipped;
    }
    match queue.submit(&run) {
        Ok(()) => {
            host.info(
                "rules.run_started",
                json!({ "instruction": instruction_id }),
            );
            RunStart::Started
        }
        Err(code) => {
            host.warn("rules.run_refused", json!({ "code": code }));
            RunStart::Skipped
        }
    }
}

// ---- what a rule may do, in the host's words ----------------------------------------------

/// Something a recipe's tools let its rule do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    ReadMail,
    ReadInbox,
    SaveDrafts,
    FileMail,
}

/// What a rule holding `tools` may do, in the order it is told to the owner.
pub fn capabilities(tools: &[String]) -> Vec<Capability> {
    [
        ("google_mail_read", Capability::ReadMail),
        ("inbox_list", Capability::ReadInbox),
        ("google_mail_draft", Capability::SaveDrafts),
        ("google_mail_archive", Capability::FileMail),
    ]
    .into_iter()
    .filter(|(name, _)| tools.iter().any(|tool| tool == name))
    .map(|(_, capability)| capability)
    .collect()
}

/// The host's sentences for [`examples`].
pub struct ExampleWords {
    pub notify_allow: &'static str,
    pub notify_ask: &'static str,
    /// Put before the list of what a recipe may do.
    pub run_allow: &'static str,
    pub run_ask: &'static str,
    pub capability: fn(Capability) -> &'static str,
    pub deny: &'static str,
}

/// The `allow`, `ask` and `deny` sentences of a rule with `action`, from the tools its recipe has.
pub fn examples(
    action: &Action,
    tools: impl Fn(&str) -> Vec<String>,
    words: &ExampleWords,
) -> Value {
    let (allow, ask) = match action {
        Action::Notify { .. } => (words.notify_allow.to_string(), words.notify_ask),
        Action::RunRecipe { recipe, .. } => {
            let can: Vec<&str> = capabilities(&tools(recipe))
                .into_iter()
                .map(words.capability)
                .collect();
            (
                format!("{}{}.", words.run_allow, can.join(", ")),
                words.run_ask,
            )
        }
    };
    json!({ "allow": allow, "ask": ask, "deny": words.deny })
}

// ---- the rule methods ---------------------------------------------------------------------

/// The reference recorded for an approval taken through [`call`].
const OWNER_REFERENCE: &str = "owner-ui";

/// What [`call`] asks of the host.
pub trait MethodHost {
    type Store: AssistStore;
    fn store(&self) -> Self::Store;
    fn files(&self) -> RuleFiles;
    fn now(&self) -> i64;
    fn known_recipe(&self, recipe: &str) -> bool;
    fn tools(&self, recipe: &str) -> Vec<String>;
    /// [`examples`] with the host's words.
    fn examples(&self, action: &Action) -> Value;
    /// Runs a removal so that it is recorded for the owner's other computers.
    fn deleting(&self, remove: impl FnOnce() -> ApiResult<Value>) -> ApiResult<Value>;
    fn info(&self, event: &str, fields: Value);
}

/// The `rule.*` methods by name. Every removal goes through [`MethodHost::deleting`]. Admit the
/// caller first: `rule.approve` is the owner's own interface's ([`crate::methods::owner_ui_only`]).
pub fn call<H: MethodHost>(host: &H, method: &str, params: &Value) -> ApiResult<Value> {
    match method {
        RULE_LIST => list(
            &host.store(),
            &host.files(),
            |recipe| host.tools(recipe),
            |action| host.examples(action),
        ),
        RULE_PROPOSE => {
            let described = propose(&host.store(), params, |recipe| host.known_recipe(recipe))?;
            host.info("rules.proposed", json!({ "id": params["id"] }));
            Ok(described)
        }
        RULE_APPROVE => {
            let reply = approve(
                &host.store(),
                &host.files(),
                params,
                host.now(),
                OWNER_REFERENCE,
                |recipe| host.tools(recipe),
            )?;
            host.info(
                "rules.approved",
                json!({ "id": reply["id"], "revision": reply["revision"], "logOnly": reply["logOnly"] }),
            );
            Ok(reply)
        }
        RULE_DISABLE => disable(&host.store(), params),
        RULE_REMOVE => host.deleting(|| remove(&host.store(), &host.files(), params)),
        other => Err(ApiError::Refused {
            code: "unknown_method",
            message: format!("unknown method: {other}"),
        }),
    }
}

/// [`call`] with its refusals as job errors. A storage failure is told to `warn` and refused as
/// `rules_unavailable`, without its detail.
#[cfg(feature = "journal")]
pub fn call_job<H: MethodHost>(
    host: &H,
    method: &str,
    params: &Value,
    warn: impl FnOnce(&str, Value),
) -> rightkit_job_queue::JobResult<Value> {
    call(host, method, params).map_err(|error| job_error(error, warn))
}

#[cfg(feature = "journal")]
fn job_error(error: ApiError, warn: impl FnOnce(&str, Value)) -> rightkit_job_queue::JobError {
    use rightkit_job_queue::JobError;
    match error {
        ApiError::BadInput(message) => JobError::bad_input(message),
        ApiError::Refused { code, message } => JobError::new(code, message),
        ApiError::Storage(message) => {
            warn("rules.store_failed", json!({ "message": message }));
            JobError::new(
                "rules_unavailable",
                "the rules could not be read or written",
            )
        }
    }
}

/// A [`RunQueue`] over the task journal. `body` is the host's submit body for a run.
#[cfg(feature = "journal")]
pub struct JournalQueue<'a> {
    pub journal: &'a rightkit_agent_task_journal::Journal,
    pub body: fn(EngineTrigger, &str, u64, &str, &str) -> rightkit_job_queue::JobResult<Value>,
}

/// A scheduled rule runs on the schedule trigger, any other on a signal.
#[cfg(feature = "journal")]
fn run_trigger(scheduled: bool) -> EngineTrigger {
    if scheduled {
        EngineTrigger::Schedule
    } else {
        EngineTrigger::Signal
    }
}

#[cfg(feature = "journal")]
impl RunQueue for JournalQueue<'_> {
    type Run = Value;

    fn build(
        &self,
        scheduled: bool,
        instruction: &StandingInstruction,
        key: &str,
        recipe: &str,
    ) -> Result<Value, String> {
        (self.body)(
            run_trigger(scheduled),
            &instruction.id,
            u64::from(instruction.revision),
            key,
            recipe,
        )
        .map_err(|error| error.code.to_string())
    }

    fn submit(&self, run: &Value) -> Result<(), String> {
        self.journal
            .submit(run)
            .map(drop)
            .map_err(|error| error.code.to_string())
    }
}

#[cfg(test)]
mod method_tests {
    use super::*;
    use crate::state::{AssistState, MemoryAssistStore};
    use std::cell::RefCell;
    use std::sync::Arc;

    #[derive(Clone, Default)]
    struct Shared(Arc<MemoryAssistStore>);

    impl AssistStore for Shared {
        fn update<R>(&self, f: impl FnOnce(&mut AssistState) -> R) -> Result<R, String> {
            self.0.update(f)
        }
    }

    struct Host {
        store: Shared,
        dir: PathBuf,
        seen: RefCell<Vec<String>>,
    }

    impl MethodHost for Host {
        type Store = Shared;
        fn store(&self) -> Shared {
            self.store.clone()
        }
        fn files(&self) -> RuleFiles {
            RuleFiles::new(self.dir.clone(), |_, _| {})
        }
        fn now(&self) -> i64 {
            10
        }
        fn known_recipe(&self, recipe: &str) -> bool {
            recipe == "brief"
        }
        fn tools(&self, _: &str) -> Vec<String> {
            vec!["inbox_list".to_string()]
        }
        fn examples(&self, action: &Action) -> Value {
            examples(action, |recipe| self.tools(recipe), &WORDS)
        }
        fn deleting(&self, remove: impl FnOnce() -> ApiResult<Value>) -> ApiResult<Value> {
            self.seen.borrow_mut().push("deleting".to_string());
            let removed = remove();
            self.seen.borrow_mut().push("deleted".to_string());
            removed
        }
        fn info(&self, event: &str, _: Value) {
            self.seen.borrow_mut().push(event.to_string());
        }
    }

    const WORDS: ExampleWords = ExampleWords {
        notify_allow: "notice",
        notify_ask: "ask first",
        run_allow: "may: ",
        run_ask: "ask for more",
        capability: |capability| match capability {
            Capability::ReadMail => "mail",
            Capability::ReadInbox => "inbox",
            Capability::SaveDrafts => "drafts",
            Capability::FileMail => "file",
        },
        deny: "never",
    };

    fn host(name: &str) -> Host {
        let dir = std::env::temp_dir().join(format!("rule-methods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Host {
            store: Shared::default(),
            dir,
            seen: RefCell::default(),
        }
    }

    #[test]
    fn a_rule_is_proposed_approved_listed_and_removed_inside_the_deletion_step() {
        let host = host("flow");
        let rule = json!({
            "id": "r1",
            "trigger": { "type": "schedule", "schedule_id": "s1" },
            "action": { "type": "run_recipe", "recipe": "brief" },
        });
        assert!(call(&host, RULE_PROPOSE, &rule).is_ok());
        assert!(call(&host, RULE_APPROVE, &json!({ "id": "r1", "revision": 1 })).is_ok());
        let listed = call(&host, RULE_LIST, &json!({})).expect("listed");
        assert_eq!(
            listed["rules"][0]["examples"],
            json!({ "allow": "may: inbox.", "ask": "ask for more", "deny": "never" })
        );
        assert!(call(&host, RULE_REMOVE, &json!({ "id": "r1" })).is_ok());
        assert_eq!(
            *host.seen.borrow(),
            ["rules.proposed", "rules.approved", "deleting", "deleted"]
        );
    }

    #[test]
    fn an_unknown_rule_method_is_refused() {
        let refused = call(&host("unknown"), "rule.erase", &json!({}));
        assert!(matches!(
            refused,
            Err(ApiError::Refused {
                code: "unknown_method",
                ..
            })
        ));
    }

    #[test]
    fn capabilities_follow_the_tools_in_a_fixed_order() {
        let tools: Vec<String> = ["google_mail_archive", "other", "google_mail_read"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            capabilities(&tools),
            [Capability::ReadMail, Capability::FileMail]
        );
    }

    #[cfg(feature = "journal")]
    #[test]
    fn only_a_scheduled_rule_runs_on_the_schedule_trigger() {
        assert_eq!(run_trigger(true), EngineTrigger::Schedule);
        assert_eq!(run_trigger(false), EngineTrigger::Signal);
    }

    #[cfg(feature = "journal")]
    impl crate::rule_runner::RuleHost for Host {
        type Store = Shared;
        fn store(&self) -> Shared {
            self.store.clone()
        }
        fn now(&self) -> i64 {
            10
        }
        fn raise_notice(
            &self,
            item: rightkit_agent_engine_attention::inbox::NewInboxItem,
        ) -> Result<rightkit_agent_engine_attention::inbox::RaiseOutcome, String> {
            self.seen.borrow_mut().push(format!("notice:{}", item.id));
            Ok(rightkit_agent_engine_attention::inbox::RaiseOutcome::Created { id: item.id })
        }
        fn notice_raised(&self, _: &str) {}
        fn start_run(
            &self,
            _: &crate::instruction::StandingInstruction,
            _: &str,
            _: &mut dyn FnMut() -> bool,
        ) -> crate::rule_runner::RunStart {
            crate::rule_runner::RunStart::Skipped
        }
        fn warn(&self, event: &str, _: Value) {
            self.seen.borrow_mut().push(event.to_string());
        }
    }

    #[cfg(feature = "journal")]
    #[test]
    fn the_same_schedule_on_two_days_raises_two_notices() {
        let host = host("two-days");
        let rule = json!({
            "id": "r1",
            "trigger": { "type": "schedule", "schedule_id": "morning-brief" },
            "action": { "type": "notify", "text": "hello" },
        });
        assert!(call(&host, RULE_PROPOSE, &rule).is_ok());
        assert!(call(&host, RULE_APPROVE, &json!({ "id": "r1", "revision": 1 })).is_ok());
        let first = 1_796_000_000;
        crate::rule_runner::fire_schedule(&host, "morning-brief", first);
        crate::rule_runner::fire_schedule(&host, "morning-brief", first + 24 * 60 * 60);
        let seen = host.seen.borrow();
        let notices: Vec<&String> = seen.iter().filter(|e| e.starts_with("notice:")).collect();
        assert_eq!(notices.len(), 2, "{seen:?}");
        assert_ne!(notices[0], notices[1]);
    }
}

#[cfg(all(test, feature = "journal"))]
mod job_error_tests {
    use super::*;

    #[test]
    fn a_storage_failure_is_logged_and_refused_without_its_detail() {
        let mut logged = None;
        let error = job_error(ApiError::Storage("disk path".into()), |event, fields| {
            logged = Some((event.to_string(), fields));
        });
        assert_eq!(error.code, "rules_unavailable");
        assert!(!error.message.contains("disk path"));
        let (event, fields) = logged.expect("logged");
        assert_eq!(event, "rules.store_failed");
        assert_eq!(fields["message"], "disk path");
        let refused = ApiError::Refused {
            code: "not_found",
            message: "no".into(),
        };
        assert_eq!(
            job_error(refused, |_, _| panic!("logged")).code,
            "not_found"
        );
    }
}
