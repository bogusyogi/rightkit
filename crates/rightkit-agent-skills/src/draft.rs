//! Skill drafts: saved from a finished task's receipts, reviewed by the owner, versioned and
//! enabled per agent.
//!
//! A skill grants nothing. A draft lists the tools its steps call, and enabling a version reports
//! which of them the agent has not been separately given ([`EnableReport::missing`]); it never
//! adds one. Every call a step makes still passes the gateway's own checks, with the skill's
//! pinned tool list only narrowing them (`rightkit-agent-gateway`'s `access::admit_skill_tool`).
//!
//! * [`SkillDraft::from_receipts`] builds a draft from verified receipts only. A receipt that is
//!   not a success is refused, so a draft is never a claim of success the record does not show.
//! * [`SkillLibrary::review`] is an owner action. It turns the draft into an immutable
//!   [`SkillVersion`] with a digest over its steps and tools; a changed skill is a new draft and
//!   a new review.
//! * [`SkillLibrary::enable`] is an owner action, per agent and per version, pinned to the digest.
//!   [`SkillLibrary::resolve`] recomputes the digest before a version is used.

use rightkit_fs::digest::sha256_bytes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Most steps a draft may carry.
pub const MAX_DRAFT_STEPS: usize = 64;

/// How a recorded step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptOutcome {
    Succeeded,
    Failed,
    Uncertain,
}

/// One receipt of a finished task: a tool call the task's journal recorded. It carries no
/// argument values and no result content, only a digest of the result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub task_id: String,
    pub receipt_id: String,
    pub tool: String,
    pub outcome: ReceiptOutcome,
    pub result_digest: String,
    /// True when the person was asked before the call acted.
    pub asked: bool,
}

/// One step of a skill: the tool it calls and the receipt it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillStep {
    pub tool: String,
    pub evidence: String,
    /// The step asks the person again each time the skill runs.
    pub approval_checkpoint: bool,
}

/// A skill saved from a task, not yet reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDraft {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub source_task: String,
    pub steps: Vec<SkillStep>,
}

/// A reviewed, immutable skill version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillVersion {
    pub skill: String,
    pub version: u32,
    pub name: String,
    pub owner: String,
    pub source_task: String,
    pub steps: Vec<SkillStep>,
    /// The tools its steps call. A list of what it needs, not a grant.
    pub tools: BTreeSet<String>,
    pub digest: String,
}

/// A version enabled for one agent, pinned to its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enablement {
    pub skill: String,
    pub version: u32,
    pub digest: String,
}

/// What enabling a version found: the tools it needs that the agent has not been given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnableReport {
    pub enablement: Enablement,
    /// Needed tools the agent's own tool list lacks. Each is asked for separately and is refused
    /// at the gateway until the owner grants it; enabling did not add it.
    pub missing: Vec<String>,
}

/// Who is acting. Only the owner confirms a review or an enablement; a model may propose drafts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    Owner,
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DraftError {
    #[error("{0}")]
    Invalid(String),
    #[error("receipt `{0}` is not a success, so it cannot make a step")]
    UnverifiedReceipt(String),
    #[error("receipts come from more than one task")]
    MixedTasks,
    #[error("only the owner may do this")]
    NotOwner,
    #[error("a draft for `{0}` is already waiting for review")]
    DraftPending(String),
    #[error("no draft for `{0}`")]
    NoDraft(String),
    #[error("no version {1} of `{0}`")]
    NoVersion(String, u32),
    #[error("`{0}` is not enabled for this agent")]
    NotEnabled(String),
    #[error("the stored version of `{0}` no longer matches its pinned digest")]
    DigestMismatch(String),
}

fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{00AD}'
                | '\u{061C}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

fn visible_len(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(hidden)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
}

impl SkillDraft {
    /// Build a draft from the receipts of one finished task. Every receipt must be a success
    /// and from the same task; the steps keep the receipts' order.
    pub fn from_receipts(
        id: &str,
        name: &str,
        owner: &str,
        receipts: &[Receipt],
    ) -> Result<Self, DraftError> {
        if !valid_id(id) {
            return Err(DraftError::Invalid(
                "skill id must be 1 to 128 characters of letters, digits, . _ - :".into(),
            ));
        }
        if !visible_len(name, 80) {
            return Err(DraftError::Invalid(
                "skill name must be 1 to 80 visible characters".into(),
            ));
        }
        if !valid_id(owner) {
            return Err(DraftError::Invalid("owner must be a valid id".into()));
        }
        let Some(first) = receipts.first() else {
            return Err(DraftError::Invalid(
                "a draft needs at least one receipt".into(),
            ));
        };
        if receipts.len() > MAX_DRAFT_STEPS {
            return Err(DraftError::Invalid(format!(
                "a draft has at most {MAX_DRAFT_STEPS} steps"
            )));
        }
        let mut steps = Vec::with_capacity(receipts.len());
        for r in receipts {
            if r.task_id != first.task_id {
                return Err(DraftError::MixedTasks);
            }
            if r.outcome != ReceiptOutcome::Succeeded {
                return Err(DraftError::UnverifiedReceipt(r.receipt_id.clone()));
            }
            if !visible_len(&r.tool, 128) || !visible_len(&r.receipt_id, 128) {
                return Err(DraftError::Invalid(
                    "a receipt names its tool and its id in visible characters".into(),
                ));
            }
            steps.push(SkillStep {
                tool: r.tool.clone(),
                evidence: r.receipt_id.clone(),
                approval_checkpoint: r.asked,
            });
        }
        Ok(Self {
            id: id.to_string(),
            name: name.trim().to_string(),
            owner: owner.to_string(),
            source_task: first.task_id.clone(),
            steps,
        })
    }
}

#[derive(Serialize)]
struct DigestInput<'a> {
    skill: &'a str,
    version: u32,
    steps: &'a [SkillStep],
    tools: &'a BTreeSet<String>,
}

impl SkillVersion {
    fn compute_digest(&self) -> String {
        let input = DigestInput {
            skill: &self.skill,
            version: self.version,
            steps: &self.steps,
            tools: &self.tools,
        };
        sha256_bytes(serde_json::to_string(&input).unwrap_or_default().as_bytes())
    }
}

/// The account's skill library: pending drafts, immutable reviewed versions and what each agent
/// has enabled. The host stores it (it serialises) and applies each change through its own
/// audited, idempotent path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillLibrary {
    drafts: BTreeMap<String, SkillDraft>,
    versions: BTreeMap<String, Vec<SkillVersion>>,
    enabled: BTreeMap<String, BTreeMap<String, Enablement>>,
}

impl SkillLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep a draft for review. One draft per skill id waits at a time.
    pub fn save_draft(&mut self, draft: SkillDraft) -> Result<(), DraftError> {
        if self.drafts.contains_key(&draft.id) {
            return Err(DraftError::DraftPending(draft.id));
        }
        self.drafts.insert(draft.id.clone(), draft);
        Ok(())
    }

    pub fn draft(&self, id: &str) -> Option<&SkillDraft> {
        self.drafts.get(id)
    }

    /// The owner reviews the draft and it becomes the next immutable version. The draft is gone
    /// after it.
    pub fn review(&mut self, actor: Actor, id: &str) -> Result<SkillVersion, DraftError> {
        if actor != Actor::Owner {
            return Err(DraftError::NotOwner);
        }
        let draft = self
            .drafts
            .remove(id)
            .ok_or_else(|| DraftError::NoDraft(id.to_string()))?;
        let list = self.versions.entry(draft.id.clone()).or_default();
        let mut version = SkillVersion {
            skill: draft.id,
            version: list.last().map_or(1, |v| v.version + 1),
            name: draft.name,
            owner: draft.owner,
            source_task: draft.source_task,
            tools: draft.steps.iter().map(|s| s.tool.clone()).collect(),
            steps: draft.steps,
            digest: String::new(),
        };
        version.digest = version.compute_digest();
        list.push(version.clone());
        Ok(version)
    }

    pub fn version(&self, skill: &str, version: u32) -> Option<&SkillVersion> {
        self.versions
            .get(skill)?
            .iter()
            .find(|v| v.version == version)
    }

    pub fn latest(&self, skill: &str) -> Option<&SkillVersion> {
        self.versions.get(skill)?.last()
    }

    /// The owner enables one version for one agent, pinned to its digest. `granted` is the agent's
    /// own tool list; the report names what the version needs beyond it. A newer version is never
    /// picked up: the owner enables it, after reviewing it, as a new call.
    pub fn enable(
        &mut self,
        actor: Actor,
        agent: &str,
        skill: &str,
        version: u32,
        granted: &BTreeSet<String>,
    ) -> Result<EnableReport, DraftError> {
        if actor != Actor::Owner {
            return Err(DraftError::NotOwner);
        }
        if !valid_id(agent) {
            return Err(DraftError::Invalid("agent id must be a valid id".into()));
        }
        let v = self
            .version(skill, version)
            .ok_or_else(|| DraftError::NoVersion(skill.to_string(), version))?;
        let enablement = Enablement {
            skill: v.skill.clone(),
            version: v.version,
            digest: v.digest.clone(),
        };
        let missing = v.tools.difference(granted).cloned().collect();
        self.enabled
            .entry(agent.to_string())
            .or_default()
            .insert(skill.to_string(), enablement.clone());
        Ok(EnableReport {
            enablement,
            missing,
        })
    }

    /// The owner disables a skill for one agent. Idempotent.
    pub fn disable(&mut self, actor: Actor, agent: &str, skill: &str) -> Result<(), DraftError> {
        if actor != Actor::Owner {
            return Err(DraftError::NotOwner);
        }
        if let Some(skills) = self.enabled.get_mut(agent) {
            skills.remove(skill);
            if skills.is_empty() {
                self.enabled.remove(agent);
            }
        }
        Ok(())
    }

    /// What the agent has enabled, by skill id.
    pub fn enabled_for(&self, agent: &str) -> Vec<&Enablement> {
        self.enabled
            .get(agent)
            .map(|m| m.values().collect())
            .unwrap_or_default()
    }

    /// The version the agent has enabled, for a run. Refused when it is not enabled, or when the
    /// stored version no longer matches the digest pinned at enablement.
    pub fn resolve(&self, agent: &str, skill: &str) -> Result<&SkillVersion, DraftError> {
        let pinned = self
            .enabled
            .get(agent)
            .and_then(|m| m.get(skill))
            .ok_or_else(|| DraftError::NotEnabled(skill.to_string()))?;
        let v = self
            .version(skill, pinned.version)
            .ok_or_else(|| DraftError::NoVersion(skill.to_string(), pinned.version))?;
        if v.digest != pinned.digest || v.compute_digest() != pinned.digest {
            return Err(DraftError::DigestMismatch(skill.to_string()));
        }
        Ok(v)
    }
}
