//! Payload shapes for engagement-triggered actions: a rule names a trigger (a comment keyword) and an action (a public
//! reply, a private reply, a repost), per account. A metric trigger is not carried: it needs a decimal comparison,
//! which is blocked-publish on bogusyogi/rightkit#1498. A rule never acts. `trigger.evaluate` turns what the store
//! already holds (inbox comment events) into PROPOSALS, once each; a person approves a proposal
//! (`trigger.proposal_decide`), the approval is paced per account, and only then does the daemon act and record the
//! outcome (`trigger.proposal_record`). Event ids, comment text and sender ids come from verified payloads and are
//! untrusted data.
use rightkit_social_publish::protocol::Scope;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use rightkit_social_inbox::protocol::{DM_PLATFORMS, DM_WINDOW_SECS, INBOX_PLATFORMS};
pub use rightkit_social_publish::protocol::PLATFORMS;

/// Trigger kinds a rule may hold.
pub const TRIGGER_KINDS: [&str; 1] = ["comment_keyword"];

/// Action kinds a rule may hold.
pub const ACTION_KINDS: [&str; 3] = ["reply", "dm", "repost"];

/// Platforms whose comments can be answered with a public reply. Proposed, unverified against the platform docs.
pub const REPLY_PLATFORMS: [&str; 3] = ["instagram", "facebook", "threads"];

/// Platforms that can repost (share or boost) a post of the account. Proposed, unverified against the platform docs.
pub const REPOST_PLATFORMS: [&str; 4] = ["threads", "x", "mastodon", "bluesky"];

/// States a proposal moves through: `pending`, then `approved` or `rejected` (a person decides), then `executed` or
/// `failed` (the daemon records the outcome of an approved proposal).
pub const TRIGGER_PROPOSAL_STATES: [&str; 5] =
    ["pending", "approved", "rejected", "executed", "failed"];

/// Approvals one account may claim in any rolling hour unless `trigger.rate_put` says otherwise. Proposed, unverified.
pub const DEFAULT_APPROVALS_PER_HOUR: u32 = 20;

/// What fires a rule. `comment_keyword`: an open inbox comment event of the account and platform whose text holds the
/// keyword as whole words, in order (case-insensitive), from someone other than the account itself. It fires once per
/// comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerSpec {
    CommentKeyword { keyword: String },
}

/// What a rule proposes. `reply` and `dm` carry the text (it passes the scope's text gate when the rule is stored and
/// again when a proposal is approved); `repost` carries none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionSpec {
    Reply { text: String },
    Dm { text: String },
    Repost,
}

/// `trigger.rule_put` input: create or replace one rule. `subject_id` of the text gate check is the rule id.
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerRulePutInput {
    pub scope: Scope,
    pub rule_id: String,
    pub platform: String,
    pub trigger: TriggerSpec,
    pub action: ActionSpec,
    #[serde(default)]
    pub now: Option<String>,
}

/// One stored rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerRule {
    pub scope: Scope,
    pub rule_id: String,
    pub platform: String,
    pub trigger: TriggerSpec,
    pub action: ActionSpec,
    pub created_at: String,
    pub updated_at: String,
}

/// `trigger.rule_put` output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerRulePutOutput {
    pub rule: TriggerRule,
    pub created: bool,
}

/// `trigger.rule_list` input.
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerRuleListInput {
    pub scope: Scope,
}

/// `trigger.rule_list` output, ordered by creation time then id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerRuleListOutput {
    pub scope: Scope,
    pub rules: Vec<TriggerRule>,
}

/// `trigger.rule_delete` input. Proposals already made keep their snapshot of the rule.
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerRuleDeleteInput {
    pub scope: Scope,
    pub rule_id: String,
}

/// `trigger.rate_put` input: approvals one account may claim in any rolling hour (1 to 10000).
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerRatePutInput {
    pub scope: Scope,
    pub per_hour: u32,
    #[serde(default)]
    pub now: Option<String>,
}

/// `trigger.evaluate` input. `limit` bounds the MATCHING comments proposed per rule in one call (1 to 500, default
/// 200): comments that do not hold the keyword, and comments that already have a proposal for the rule, do not count
/// against it, so repeated calls move through a long backlog.
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerEvaluateInput {
    pub scope: Scope,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub now: Option<String>,
}

/// One proposal. `subject_kind` is `inbox_event` (the comment). `text` is the rule's text as it was when the proposal
/// was made. `evidence` is what fired the rule (the comment).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerProposal {
    pub scope: Scope,
    pub proposal_id: String,
    pub rule_id: String,
    pub platform: String,
    pub trigger_kind: String,
    pub action_kind: String,
    pub subject_kind: String,
    pub subject_id: String,
    /// The comment's own time, or the post's publish time, as stored; null when unknown.
    pub subject_time: Option<String>,
    pub text: String,
    pub evidence: Value,
    pub state: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<String>,
    pub decision_reason: Option<String>,
    pub outcome_detail: String,
    pub created_at: String,
    pub updated_at: String,
}

/// `trigger.proposal_list` input. `state` is one of [`TRIGGER_PROPOSAL_STATES`]; `limit` is 1 to 200 (default 50).
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerProposalListInput {
    pub scope: Scope,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `trigger.proposal_list` output, oldest first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerProposalListOutput {
    pub scope: Scope,
    pub proposals: Vec<TriggerProposal>,
}

/// `trigger.proposal_decide` input. `decision` is `approve` or `reject`. `by` must be `adrian`: only a person decides.
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerProposalDecideInput {
    pub scope: Scope,
    pub proposal_id: String,
    pub decision: String,
    pub by: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub now: Option<String>,
}

/// `trigger.proposal_record` input: the outcome of acting on an APPROVED proposal. `outcome` is `executed` or
/// `failed`. `by` is `adrian` or `daemon`; a skill may not record an outcome.
#[derive(Debug, Clone, Deserialize)]
pub struct TriggerProposalRecordInput {
    pub scope: Scope,
    pub proposal_id: String,
    pub outcome: String,
    pub by: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub now: Option<String>,
}
