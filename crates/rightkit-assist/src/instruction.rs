//! Standing instructions and occurrences.
//!
//! An instruction is the owner's rule: a trigger, a condition, an action, a revision. It is inert until the
//! owner approves it, and an approval covers one revision: any edit bumps the revision and voids it. Nothing in
//! this crate creates an approval from a mail, a fact or a model's output; the host builds an
//! [`OwnerApproval`] only from the owner's own typed or spoken words, a setting, or an approval prompt.
//! Built-in instructions ship switched off and unapproved.
//!
//! A firing is an occurrence. Its key is a digest of the instruction, its revision and the trigger, so the same
//! firing twice is one occurrence. A firing while another occurrence of the same instruction is still open is
//! queued once or skipped, never overlapped. The host runs each occurrence as a `rightkit-job-queue` task.
//!
//! Two ids serve two jobs. The occurrence key above is the id of one instruction's firing. The claim id
//! ([`mail_claim_id`], [`schedule_claim_id`]) is the task contract's id of the event itself, so two computers
//! claiming one mail or one schedule minute write the same claim record.
//!
//! A standing instruction is the engine rule a contract [`Responsibility`] names: its trigger carries the
//! instruction's id and revision ([`StandingInstruction::responsibility_trigger`]). The responsibility's life
//! (proposed, active, paused, retired, with each occurrence's outcome) is kept in a [`ResponsibilityLedger`],
//! held by the host beside the assist state.

use crate::digest;
use crate::facts::{FactBody, Provenance};
use crate::signal::{Signal, Source};
use crate::sort::Category;
use rightkit_agent_task_contract::{
    mail_occurrence_id, schedule_occurrence_id, EngineTrigger, IntentSource, Responsibility,
    ResponsibilityError, ResponsibilityState, ResponsibilityTrigger,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Trigger {
    /// A mail signal, optionally of one category and from one sender pattern (an address or `@domain`).
    Mail {
        #[serde(default)]
        category: Option<Category>,
        #[serde(default)]
        sender: Option<String>,
    },
    /// A schedule from `rightkit-scheduler`, by its id. The trigger key carries the minute.
    Schedule { schedule_id: String },
    /// A check that produced a finding.
    Check { check_id: String },
}

/// The fact kinds a condition can require.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    Booking,
    Party,
    Commitment,
    Money,
    Event,
    Bill,
}

impl FactKind {
    pub fn of(body: &FactBody) -> FactKind {
        match body {
            FactBody::Booking(_) => FactKind::Booking,
            FactBody::Party(_) => FactKind::Party,
            FactBody::Commitment(_) => FactKind::Commitment,
            FactBody::Money(_) => FactKind::Money,
            FactBody::Event(_) => FactKind::Event,
            FactBody::Bill(_) => FactKind::Bill,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    /// Every fact the signal produced must be at least this trusted. `None` means any.
    #[serde(default)]
    pub provenance_at_least: Option<Provenance>,
    /// The signal must have produced a fact of this kind.
    #[serde(default)]
    pub requires_fact: Option<FactKind>,
}

/// What a firing asks for. It names a recipe and typed parameters the owner wrote; it carries no text from
/// a mail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Raise an Inbox item with the owner's own wording.
    Notify { text: String },
    /// Start one bounded run of a named recipe (`rightkit-agent-recipes`) with the owner's parameters.
    RunRecipe {
        recipe: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
    },
}

/// How the owner's approval arrived. The host sets this from its own channels; never from outside text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalSource {
    OwnerWords,
    Setting,
    ApprovalPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerApproval {
    pub source: ApprovalSource,
    /// The revision approved.
    pub revision: u32,
    pub approved_at: i64,
    /// A host reference to the proof (a chat turn id, an approval id).
    pub reference: String,
    /// The digest of the rule's content that was approved ([`StandingInstruction::content_digest`]), so an approval
    /// applies to that content and nothing else, wherever the rule travels (R11 A13). Empty on an approval written
    /// before 0.1.2; such an approval still activates the rule on the computer that holds it, but never travels.
    #[serde(default)]
    pub content_digest: String,
    /// What the approval covers, in the host's words (for example the owner's own mail, or one account).
    #[serde(default)]
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StandingInstruction {
    pub id: String,
    pub revision: u32,
    pub trigger: Trigger,
    #[serde(default)]
    pub condition: Condition,
    pub action: Action,
    /// A built-in instruction ships with the product, switched off.
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub approval: Option<OwnerApproval>,
}

impl StandingInstruction {
    /// A new instruction: revision 1, switched off, unapproved.
    pub fn propose(
        id: &str,
        trigger: Trigger,
        condition: Condition,
        action: Action,
        builtin: bool,
    ) -> Self {
        StandingInstruction {
            id: id.to_string(),
            revision: 1,
            trigger,
            condition,
            action,
            builtin,
            enabled: false,
            approval: None,
        }
    }

    /// The digest of what the rule does: its id, revision, trigger, condition and action. Whether it is switched
    /// on, built in or approved is not part of it.
    pub fn content_digest(&self) -> String {
        let part = |value: serde_json::Result<String>| value.unwrap_or_default();
        digest::digest(&[
            "rightkit.standing-instruction/1",
            &self.id,
            &self.revision.to_string(),
            &part(serde_json::to_string(&self.trigger)),
            &part(serde_json::to_string(&self.condition)),
            &part(serde_json::to_string(&self.action)),
        ])
    }

    /// Whether the approval held names this exact content. An approval with no digest (written before 0.1.2)
    /// counts only for its revision.
    pub fn approval_matches(&self) -> bool {
        self.approval.as_ref().is_some_and(|a| {
            a.revision == self.revision
                && (a.content_digest.is_empty() || a.content_digest == self.content_digest())
        })
    }

    /// Inert until the owner approved this revision's content and switched it on.
    pub fn is_active(&self) -> bool {
        self.enabled && self.approval_matches()
    }

    /// Record the owner's approval of the current revision. An approval for another revision, or naming other
    /// content, is refused; an approval with no digest is stamped with this content's digest.
    pub fn approve(&mut self, mut approval: OwnerApproval) -> Result<(), String> {
        if approval.revision != self.revision {
            return Err("the approval is for a different revision".to_string());
        }
        let content = self.content_digest();
        if approval.content_digest.is_empty() {
            approval.content_digest = content;
        } else if approval.content_digest != content {
            return Err("the approval is for different content".to_string());
        }
        self.approval = Some(approval);
        Ok(())
    }

    /// Change what the instruction does. The revision goes up and the approval is void until the owner
    /// approves again.
    pub fn revise(&mut self, trigger: Trigger, condition: Condition, action: Action) {
        self.revision = self.revision.saturating_add(1);
        self.trigger = trigger;
        self.condition = condition;
        self.action = action;
        self.approval = None;
    }

    /// The intent source of a run this instruction's firing starts: an engine source naming this rule at this
    /// revision and the occurrence key, so the same firing twice is one task. A schedule trigger is
    /// [`EngineTrigger::Schedule`]; a mail or a check's finding is [`EngineTrigger::Signal`].
    pub fn engine_source(&self, occurrence_key: &str) -> IntentSource {
        IntentSource::Engine {
            trigger: match self.trigger {
                Trigger::Schedule { .. } => EngineTrigger::Schedule,
                Trigger::Mail { .. } | Trigger::Check { .. } => EngineTrigger::Signal,
            },
            rule_id: self.id.clone(),
            rule_revision: u64::from(self.revision),
            occurrence_key: occurrence_key.to_string(),
        }
    }

    /// The trigger a [`Responsibility`] carries to name this instruction: its id at its current revision.
    pub fn responsibility_trigger(&self) -> ResponsibilityTrigger {
        let rule_id = self.id.clone();
        let rule_revision = u64::from(self.revision);
        match self.trigger {
            Trigger::Schedule { .. } => ResponsibilityTrigger::Schedule {
                rule_id,
                rule_revision,
            },
            Trigger::Mail { .. } | Trigger::Check { .. } => ResponsibilityTrigger::Signal {
                rule_id,
                rule_revision,
            },
        }
    }

    /// Whether this instruction's trigger matches a mail signal, given the sender's address.
    pub fn matches_mail(&self, signal: &Signal, sender_address: &str) -> bool {
        if signal.source != Source::Mail {
            return false;
        }
        match &self.trigger {
            Trigger::Mail { category, sender } => {
                if let Some(want) = category {
                    if signal.category != Some(*want) {
                        return false;
                    }
                }
                if let Some(pattern) = sender {
                    // Anyone can write a From line.
                    if signal.sender_failed {
                        return false;
                    }
                    let pattern = pattern.trim().to_ascii_lowercase();
                    let address = sender_address.trim().to_ascii_lowercase();
                    let hit = if let Some(domain) = pattern.strip_prefix('@') {
                        address
                            .rsplit_once('@')
                            .map(|(_, d)| d == domain || d.ends_with(&format!(".{domain}")))
                            .unwrap_or(false)
                    } else {
                        address == pattern
                    };
                    if !hit {
                        return false;
                    }
                }
                true
            }
            _ => false,
        }
    }
}

/// What to do with a rule that arrived from another of the owner's computers ([`merge_synced`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncedRule {
    /// Store this rule in place of the local one (or as new).
    Take(StandingInstruction),
    /// Keep the local rule as it is.
    Keep,
    /// The two computers hold the same revision with different content. Keep the local rule and raise the
    /// conflict to the owner; neither side activates the other's content.
    Conflict {
        local_digest: String,
        incoming_digest: String,
    },
}

/// Merge a rule from another computer (R11 A13): an approval travels with the content it names and is applied
/// by digest, never by revision alone.
///
/// * A built-in rule never syncs.
/// * A higher revision replaces the local rule. Its approval is kept only when it names that revision and
///   carries the digest of exactly that content; otherwise it arrives unapproved.
/// * The same revision with the same content keeps the local rule, and takes the incoming approval when the
///   local rule has none that matches and the incoming one names this content.
/// * The same revision with different content is a conflict.
/// * A lower revision is ignored.
pub fn merge_synced(
    local: Option<&StandingInstruction>,
    mut incoming: StandingInstruction,
) -> SyncedRule {
    if incoming.builtin {
        return SyncedRule::Keep;
    }
    let incoming_digest = incoming.content_digest();
    let carried = |rule: &StandingInstruction| {
        rule.approval.as_ref().is_some_and(|a| {
            a.revision == rule.revision
                && !a.content_digest.is_empty()
                && a.content_digest == incoming_digest
        })
    };
    match local {
        Some(local) if local.builtin => SyncedRule::Keep,
        Some(local) if incoming.revision < local.revision => SyncedRule::Keep,
        Some(local) if incoming.revision == local.revision => {
            let local_digest = local.content_digest();
            if local_digest != incoming_digest {
                return SyncedRule::Conflict {
                    local_digest,
                    incoming_digest,
                };
            }
            if !local.approval_matches() && carried(&incoming) {
                let mut taken = local.clone();
                taken.approval = incoming.approval;
                SyncedRule::Take(taken)
            } else {
                SyncedRule::Keep
            }
        }
        _ => {
            if !carried(&incoming) {
                incoming.approval = None;
            }
            SyncedRule::Take(incoming)
        }
    }
}

/// The occurrence key: a digest of the instruction, its revision and the trigger.
pub fn occurrence_key(instruction_id: &str, revision: u32, trigger_key: &str) -> String {
    digest::digest(&[
        "occurrence",
        instruction_id,
        &revision.to_string(),
        trigger_key,
    ])
}

/// The trigger key for a mail signal.
pub fn mail_trigger_key(signal: &Signal) -> String {
    format!("mail:{}", signal.dedupe_key)
}

/// The trigger key for a schedule firing: the schedule and the minute, so a minute fires at most once.
pub fn schedule_trigger_key(schedule_id: &str, unix_seconds: i64) -> String {
    format!("schedule:{}@{}", schedule_id, unix_seconds.div_euclid(60))
}

/// The claim id of one mail: the task contract's `mail:<message id>`. Two computers claiming the same mail
/// write the same record.
pub fn mail_claim_id(message_id: &str) -> String {
    mail_occurrence_id(message_id)
}

/// The claim id of one schedule minute: the task contract's `schedule:<schedule id>:<minute>`. A time before
/// the epoch counts as the epoch.
pub fn schedule_claim_id(schedule_id: &str, unix_seconds: i64) -> String {
    let seconds = u64::try_from(unix_seconds).unwrap_or(0);
    schedule_occurrence_id(schedule_id, seconds.saturating_mul(1000))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceState {
    /// Waiting behind a running occurrence of the same instruction. At most one waits.
    Queued,
    /// Ready for the host to run.
    Ready,
    Running,
    Done,
    /// The effect may or may not have happened and nothing proved which.
    Uncertain,
    Skipped,
}

impl OccurrenceState {
    /// Still holding the instruction's lane.
    pub fn is_open(self) -> bool {
        matches!(
            self,
            OccurrenceState::Queued | OccurrenceState::Ready | OccurrenceState::Running
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub key: String,
    pub instruction_id: String,
    pub revision: u32,
    pub trigger_key: String,
    pub created_at: i64,
    pub state: OccurrenceState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FireOutcome {
    /// New occurrence, ready to run.
    Ready(Occurrence),
    /// New occurrence, waiting behind the one that runs.
    Queued(Occurrence),
    /// The same firing was already recorded.
    Duplicate(String),
    /// A run is open and one is already waiting: this firing is dropped.
    Skipped(String),
    /// The instruction is not approved, not switched on, or its approval is for an older revision.
    Inert,
}

/// Fire an instruction on a trigger. Pure over the occurrence map; the caller persists it.
pub fn fire(
    instruction: &StandingInstruction,
    trigger_key: &str,
    now: i64,
    occurrences: &mut BTreeMap<String, Occurrence>,
) -> FireOutcome {
    if !instruction.is_active() {
        return FireOutcome::Inert;
    }
    let key = occurrence_key(&instruction.id, instruction.revision, trigger_key);
    if occurrences.contains_key(&key) {
        return FireOutcome::Duplicate(key);
    }
    let open: Vec<&Occurrence> = occurrences
        .values()
        .filter(|o| o.instruction_id == instruction.id && o.state.is_open())
        .collect();
    let running = open
        .iter()
        .any(|o| matches!(o.state, OccurrenceState::Running | OccurrenceState::Ready));
    let waiting = open.iter().any(|o| o.state == OccurrenceState::Queued);
    let state = if running {
        if waiting {
            return FireOutcome::Skipped(key);
        }
        OccurrenceState::Queued
    } else {
        OccurrenceState::Ready
    };
    let occurrence = Occurrence {
        key: key.clone(),
        instruction_id: instruction.id.clone(),
        revision: instruction.revision,
        trigger_key: trigger_key.to_string(),
        created_at: now,
        state,
    };
    occurrences.insert(key, occurrence.clone());
    if state == OccurrenceState::Queued {
        FireOutcome::Queued(occurrence)
    } else {
        FireOutcome::Ready(occurrence)
    }
}

/// When an occurrence finishes, the host marks it, and the queued one (if any) becomes ready.
pub fn finish(
    occurrences: &mut BTreeMap<String, Occurrence>,
    key: &str,
    outcome: OccurrenceState,
) -> Option<String> {
    let instruction_id = {
        let occurrence = occurrences.get_mut(key)?;
        if outcome.is_open() {
            return None;
        }
        occurrence.state = outcome;
        occurrence.instruction_id.clone()
    };
    let still_running = occurrences.values().any(|o| {
        o.instruction_id == instruction_id
            && matches!(o.state, OccurrenceState::Running | OccurrenceState::Ready)
    });
    if still_running {
        return None;
    }
    let next = occurrences
        .values()
        .filter(|o| o.instruction_id == instruction_id && o.state == OccurrenceState::Queued)
        .min_by_key(|o| o.created_at)
        .map(|o| o.key.clone())?;
    if let Some(o) = occurrences.get_mut(&next) {
        o.state = OccurrenceState::Ready;
    }
    Some(next)
}

// ---- a responsibility's life ----------------------------------------------------------------------------------

/// How one occurrence of a responsibility ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityOutcome {
    pub responsibility_id: String,
    /// The responsibility's revision when the outcome was recorded.
    pub revision: u64,
    pub occurrence_key: String,
    /// A finished state (`done`, `uncertain` or `skipped`), never an open one.
    pub state: OccurrenceState,
    pub recorded_at_ms: u64,
}

/// Why the ledger refused a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerError {
    /// The record is not valid, or the move is not in the contract's table.
    Invalid(ResponsibilityError),
    /// A responsibility with this id is already held.
    Exists,
    /// A new responsibility starts proposed.
    NotProposed,
    /// No responsibility with this id.
    Unknown,
}

impl From<ResponsibilityError> for LedgerError {
    fn from(error: ResponsibilityError) -> Self {
        LedgerError::Invalid(error)
    }
}

/// The standing duties the owner holds and what each occurrence came to. Serde-serialisable; the host keeps it
/// beside [`crate::state::AssistState`] and writes it back after each change, under the same lock.
///
/// The ledger decides when a duty may start ([`ResponsibilityLedger::may_start`]); it runs nothing. To stop a
/// mail trigger the host also switches the instruction off (`enabled = false`) when it pauses or cancels the
/// responsibility: that is what keeps [`crate::pipeline`] from firing it. A schedule trigger stops when the host
/// holds the schedule (`rightkit-scheduler`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsibilityLedger {
    /// Keyed by responsibility id.
    #[serde(default)]
    pub responsibilities: BTreeMap<String, Responsibility>,
    /// In the order recorded.
    #[serde(default)]
    pub outcomes: Vec<ResponsibilityOutcome>,
}

impl ResponsibilityLedger {
    /// Holds a new responsibility. It must be valid and proposed; the owner accepts it by moving it to active.
    pub fn create(&mut self, responsibility: Responsibility) -> Result<(), LedgerError> {
        responsibility.validate()?;
        if responsibility.state != ResponsibilityState::Proposed {
            return Err(LedgerError::NotProposed);
        }
        if self
            .responsibilities
            .contains_key(&responsibility.responsibility_id)
        {
            return Err(LedgerError::Exists);
        }
        self.responsibilities
            .insert(responsibility.responsibility_id.clone(), responsibility);
        Ok(())
    }

    /// Moves a responsibility along the contract's table. The revision rises.
    pub fn set_state(
        &mut self,
        id: &str,
        to: ResponsibilityState,
        now_ms: u64,
    ) -> Result<(), LedgerError> {
        let held = self
            .responsibilities
            .get_mut(id)
            .ok_or(LedgerError::Unknown)?;
        held.transition(to, now_ms)?;
        Ok(())
    }

    /// The owner accepted it: proposed or paused to active.
    pub fn activate(&mut self, id: &str, now_ms: u64) -> Result<(), LedgerError> {
        self.set_state(id, ResponsibilityState::Active, now_ms)
    }

    /// Held by the owner or by a budget stop: nothing starts.
    pub fn pause(&mut self, id: &str, now_ms: u64) -> Result<(), LedgerError> {
        self.set_state(id, ResponsibilityState::Paused, now_ms)
    }

    /// Cancelled by the owner. Final. (The contract's word for it is `retired`.)
    pub fn cancel(&mut self, id: &str, now_ms: u64) -> Result<(), LedgerError> {
        self.set_state(id, ResponsibilityState::Retired, now_ms)
    }

    /// Whether the responsibility `id` may start a run for `instruction` at the person's local minute of day: it
    /// is active, outside quiet hours, and names this instruction at its current revision (a revised
    /// instruction needs its responsibility made again, as its approval is void).
    pub fn may_start(
        &self,
        id: &str,
        instruction: &StandingInstruction,
        local_minute: u16,
    ) -> bool {
        self.responsibilities.get(id).is_some_and(|held| {
            held.trigger == instruction.responsibility_trigger() && held.may_start(local_minute)
        })
    }

    /// Records how an occurrence ended. Only a finished state is recorded, and one occurrence is recorded once.
    /// False when nothing was written.
    pub fn record_outcome(
        &mut self,
        id: &str,
        occurrence_key: &str,
        state: OccurrenceState,
        now_ms: u64,
    ) -> bool {
        if state.is_open() {
            return false;
        }
        let Some(held) = self.responsibilities.get(id) else {
            return false;
        };
        if self
            .outcomes
            .iter()
            .any(|o| o.responsibility_id == id && o.occurrence_key == occurrence_key)
        {
            return false;
        }
        let revision = held.revision;
        self.outcomes.push(ResponsibilityOutcome {
            responsibility_id: id.to_string(),
            revision,
            occurrence_key: occurrence_key.to_string(),
            state,
            recorded_at_ms: now_ms,
        });
        true
    }

    /// The outcomes of one responsibility, oldest first.
    pub fn outcomes_of<'a>(
        &'a self,
        id: &'a str,
    ) -> impl Iterator<Item = &'a ResponsibilityOutcome> + 'a {
        self.outcomes
            .iter()
            .filter(move |o| o.responsibility_id == id)
    }
}
