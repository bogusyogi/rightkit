//! The ports this crate needs from its host: the trigger tables (rules, proposals, pacing), the text gate, the channel
//! check and a read-only view of the private-reply ledger. The host keeps the tables, the SQL and the transaction; the
//! rules are here.
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::WriteTxn;

use crate::protocol::TriggerProposal;
use crate::Fail;

/// A stored rule as the host holds it. `trigger_kind` and `action_kind` are the stored words; the crate decodes them.
/// `action_text` is empty for a `repost`.
#[derive(Debug, Clone)]
pub struct RuleRow {
    pub scope: Scope,
    pub rule_id: String,
    pub platform: String,
    pub trigger_kind: String,
    pub keyword: String,
    pub action_kind: String,
    pub action_text: String,
    pub created_at: String,
    pub updated_at: String,
}

/// An open comment event of the account that holds no proposal for the rule yet. `received_at` and `event_id` form
/// the paging cursor of [`TriggerStore::open_comments`].
#[derive(Debug, Clone)]
pub struct CommentRow {
    pub event_id: String,
    pub sender: Option<String>,
    pub recipient: Option<String>,
    pub text: Option<String>,
    pub event_time: Option<String>,
    pub received_at: String,
}

/// A stored proposal. `proposal.evidence` is `Null`; the crate decodes `evidence_json` into it.
#[derive(Debug, Clone)]
pub struct ProposalRow {
    pub proposal: TriggerProposal,
    pub evidence_json: String,
}

/// A proposal to store as `pending`, with `claimed_at` unset and `outcome_detail` empty. `created_at` and `updated_at`
/// are both `stamp`.
#[derive(Debug, Clone)]
pub struct NewProposal<'a> {
    pub proposal_id: &'a str,
    pub scope: &'a Scope,
    pub rule_id: &'a str,
    pub platform: &'a str,
    pub trigger_kind: &'a str,
    pub action_kind: &'a str,
    pub subject_kind: &'a str,
    pub subject_id: &'a str,
    pub subject_time: Option<&'a str>,
    pub text: &'a str,
    pub evidence_json: &'a str,
    pub stamp: &'a str,
}

/// A person's decision on a `pending` proposal: sets `state`, `decided_by`, `decided_at`, `decision_reason`,
/// `claimed_at` (set only on approval) and `updated_at` = `stamp`, only while the row is `pending`.
#[derive(Debug, Clone)]
pub struct Decision<'a> {
    pub scope: &'a Scope,
    pub proposal_id: &'a str,
    pub state: &'a str,
    pub by: &'a str,
    pub stamp: &'a str,
    pub reason: Option<&'a str>,
    pub claimed_at: Option<&'a str>,
}

/// The outcome of an `approved` proposal: sets `state`, `outcome_detail` and `updated_at` = `stamp`, only while the row
/// is `approved`.
#[derive(Debug, Clone)]
pub struct Outcome<'a> {
    pub scope: &'a Scope,
    pub proposal_id: &'a str,
    pub state: &'a str,
    pub detail: &'a str,
    pub stamp: &'a str,
}

/// The host's trigger tables. Every method runs inside [`WriteTxn::write_txn`] when the crate calls it from
/// `in_txn`, so the host must route them through that transaction. Scope checks are the crate's, through
/// [`rightkit_social_publish::util::require_channel`] (the [`WriteTxn`] supertrait).
pub trait TriggerStore: WriteTxn {
    /// Every rule of the account, oldest first by `created_at` then `rule_id`.
    fn rule_rows(&self, scope: &Scope) -> Result<Vec<RuleRow>, Fail>;
    /// When the rule was created, if it exists.
    fn rule_created_at(&self, scope: &Scope, rule_id: &str) -> Result<Option<String>, Fail>;
    /// How many rules the account holds.
    fn rule_count(&self, scope: &Scope) -> Result<i64, Fail>;
    /// Creates the rule with `created_at` = `updated_at` = the row's stamp; on an existing rule id replaces platform,
    /// trigger kind, keyword, action kind, action text and `updated_at`, and keeps `created_at`.
    fn upsert_rule(&self, rule: &RuleRow) -> Result<(), Fail>;
    /// Deletes a rule; `false` when there was none.
    fn delete_rule(&self, scope: &Scope, rule_id: &str) -> Result<bool, Fail>;
    /// Sets the account's hourly approval limit.
    fn put_rate(&self, scope: &Scope, per_hour: u32, stamp: &str) -> Result<(), Fail>;
    /// The account's stored hourly approval limit, if set.
    fn rate(&self, scope: &Scope) -> Result<Option<i64>, Fail>;
    /// Open comment events of the account on `platform` with no proposal for `rule_id`, newest received first (by
    /// `received_at` then `event_id`, both descending). With `after` set, only rows strictly older than that cursor.
    /// At most `limit` rows.
    fn open_comments(
        &self,
        scope: &Scope,
        platform: &str,
        rule_id: &str,
        after: Option<(&str, &str)>,
        limit: i64,
    ) -> Result<Vec<CommentRow>, Fail>;
    /// Stores one proposal; `false` (nothing written) when its id already exists.
    fn insert_proposal(&self, proposal: &NewProposal<'_>) -> Result<bool, Fail>;
    /// One proposal of the account, if it exists.
    fn load_proposal(&self, scope: &Scope, proposal_id: &str) -> Result<Option<ProposalRow>, Fail>;
    /// The account's proposals of `state` (all states when `None`), oldest first by `created_at` then `proposal_id`.
    fn list_proposals(
        &self,
        scope: &Scope,
        state: Option<&str>,
        limit: i64,
    ) -> Result<Vec<ProposalRow>, Fail>;
    /// The count of proposals of the account claimed after `since`, and the oldest of those claim times.
    fn claims_since(&self, scope: &Scope, since: &str) -> Result<(i64, Option<String>), Fail>;
    /// Whether another `dm` proposal of the account for this platform and subject is `approved` or `executed`.
    fn dm_claimed(
        &self,
        scope: &Scope,
        platform: &str,
        subject_id: &str,
        except_proposal_id: &str,
    ) -> Result<bool, Fail>;
    /// Applies a decision; returns how many rows changed (0 or 1).
    fn set_decision(&self, decision: &Decision<'_>) -> Result<usize, Fail>;
    /// Applies an outcome; returns how many rows changed (0 or 1).
    fn set_outcome(&self, outcome: &Outcome<'_>) -> Result<usize, Fail>;
}

/// The private-reply ledger of the DM automation, read only: the host implements it over `dm_outcomes` and
/// `dm_opt_outs`. This crate never writes it.
pub trait PrivateReplyLedger {
    /// The outcome stored for a comment event (`sending`, `sent`, `unknown`, `refused`, ...), if a private reply was
    /// ever attempted for it.
    fn outcome_of(&self, event_id: &str) -> Result<Option<String>, Fail>;
    /// Whether this sender opted out of private replies for the account.
    fn opted_out(&self, scope: &Scope, sender: &str) -> Result<bool, Fail>;
}

/// The text gate of the scope, consulted for the text of a rule or a proposal. Nothing is recorded.
pub trait TextGate {
    /// The gate's disposition of `text` as the text of `subject_id`; `Ok(None)` when it gave none. Only `pass`
    /// accepts; any other value, or none, refuses.
    fn disposition(
        &self,
        scope: &Scope,
        subject_id: &str,
        text: &str,
        now: &str,
    ) -> Result<Option<String>, Fail>;
}
