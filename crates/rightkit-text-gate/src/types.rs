//! Policy, claim and result shapes, and what the host supplies. Field names are the stored and wire names.

use std::collections::{BTreeMap, BTreeSet};

use rightkit_db::rusqlite::Connection;
use rightkit_review::ApprovedProof;
use rightkit_social_publish::protocol::Scope;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::GateError;

/// The product's names. The rule set prefix and both rule ids are stored in verdict records, so a host with
/// records keeps the values it has used.
#[derive(Debug, Clone, Copy)]
pub struct GateNames {
    /// Rule set ids are `<prefix>/<venture>/<channel>/<account>`, `<prefix>.validate` and `<prefix>.claim`.
    pub rule_set_prefix: &'static str,
    /// Rule id of the claim citation rule. Not in the `det.` namespace.
    pub citation_rule: &'static str,
    /// Rule id of the unannotated number rule. Not in the `det.` namespace.
    pub number_rule: &'static str,
    /// The claim units that mean a percentage, compared exactly. A percentage in a text is covered only by a
    /// claim with one of these units, and such a claim covers only a percentage.
    pub percent_units: &'static [&'static str],
    /// The host's command that stores a policy, named in the `policy_missing` message.
    pub put_policy_command: &'static str,
}

/// A proof as the host's store holds it. Only status `approved` can support a claim; any other status
/// blocks and is named in the reason. `approved.valid_from..valid_until` is the proof's observed window.
#[derive(Debug, Clone)]
pub struct CitedProof {
    pub status: String,
    pub approved: ApprovedProof,
}

/// The host tables the gate reads. Both calls get the gate's own connection, so they see its transaction.
pub trait GateHost {
    /// Errs (`foreign_scope`) unless the scope is exactly a stored channel.
    fn require_scope(&self, conn: &Connection, scope: &Scope) -> Result<(), GateError>;

    /// The proofs of this scope among `ids`, by id. An id that is not there is left out.
    fn cited_proofs(
        &self,
        conn: &Connection,
        scope: &Scope,
        ids: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, CitedProof>, GateError>;
}

/// Which style rules treat an inconclusive or unverified finding as a block. A failed finding always
/// blocks. The claim rules have no flag: they are always required. Every flag defaults to true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GateRequired {
    pub banned_phrase: bool,
    pub dash_density: bool,
    pub semicolon_density: bool,
    pub sentence_length_variance: bool,
    pub tricolon_frequency: bool,
    pub stock_opener: bool,
}

impl Default for GateRequired {
    fn default() -> Self {
        GateRequired {
            banned_phrase: true,
            dash_density: true,
            semicolon_density: true,
            sentence_length_variance: true,
            tricolon_frequency: true,
            stock_opener: true,
        }
    }
}

/// The policy content of one revision. Every threshold is in thousandths: `1500` means 1.5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatePolicyBody {
    /// Banned phrases, hooks included (case-insensitive, whole word). Must not be empty.
    pub banned_phrases: Vec<String>,
    /// Stock openers of one to three words, matched against the first words of each sentence. Must not be empty.
    pub stock_openers: Vec<String>,
    /// A style rule is inconclusive below this many words. At least 1.
    pub min_words: u32,
    /// Dashes (U+2014, U+2013) per 100 words, at most, in thousandths.
    pub dash_max_per_100_words_milli: i64,
    /// Semicolons per 100 words, at most, in thousandths.
    pub semicolon_max_per_100_words_milli: i64,
    /// Population variance of words per sentence, at least, in thousandths.
    pub variance_min_milli: i64,
    /// The variance rule is inconclusive below this many sentences. At least 1.
    pub variance_min_sentences: u32,
    /// Tricolon sentences per 100 sentences, at most, in thousandths.
    pub tricolon_max_per_100_sentences_milli: i64,
    /// The tricolon rule is inconclusive below this many sentences. At least 1.
    pub tricolon_min_sentences: u32,
    #[serde(default)]
    pub required: GateRequired,
}

/// One stored policy revision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatePolicy {
    pub scope: Scope,
    pub revision: i64,
    pub policy: GatePolicyBody,
    pub created_at: String,
}

/// What [`crate::put_policy`] did. `created` is false when the body equals the latest revision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatePolicyPutOutput {
    pub policy: GatePolicy,
    pub created: bool,
}

/// One claim annotation: a number in the text, the proof it cites, and the fact it states.
/// `literal` is the number exactly as written (`96`, `2,300`, `96%`). `value`, `unit` and `subject` are
/// what the proof must state; `date` is the day (`YYYY-MM-DD`) the claim is made, which must fall inside
/// the proof's observed window. `start` and `end` are optional character offsets (Unicode scalar values,
/// end exclusive): with them the claim covers only the number at that span, without them every occurrence
/// of `literal`. A missing `proof_id` blocks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateClaim {
    pub literal: String,
    pub value: String,
    pub unit: String,
    pub subject: String,
    pub date: String,
    #[serde(default)]
    pub proof_id: Option<String>,
    #[serde(default)]
    pub start: Option<usize>,
    #[serde(default)]
    pub end: Option<usize>,
}

/// One rule's finding. `verdict` is `pass`, `fail`, `inconclusive`, `unverified`, `hold` or
/// `not_applicable`. `blocks` is true when this finding alone would block under its `required` flag.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateRuleResult {
    pub rule_id: String,
    pub required: bool,
    pub verdict: String,
    pub blocks: bool,
    pub reason: String,
}

/// The result of one check. `rules` is in the fixed order: banned phrase, dash density, semicolon density,
/// sentence-length variance, tricolon frequency, stock opener, claim proof, claim citation, unannotated
/// number.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateCheckOutput {
    pub scope: Scope,
    pub subject_id: String,
    /// `pass`, `hold` or `block`.
    pub disposition: String,
    pub policy_revision: i64,
    /// `sha256:` plus 64 hex digits over the text bytes.
    pub text_hash: String,
    pub rules: Vec<GateRuleResult>,
    /// Rule ids whose finding blocks, in rule order.
    pub blocking_rules: Vec<String>,
    /// Approved proofs of this scope that the claims cited, sorted.
    pub proof_ids_used: Vec<String>,
    pub recorded: bool,
    pub record_seq: Option<i64>,
}

/// One stored verdict record. `record` is the `rightkit-review` `VerdictRecord` JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateRecord {
    pub record_seq: i64,
    pub subject_id: String,
    pub text_hash: String,
    pub policy_revision: i64,
    pub disposition: String,
    pub checked_at: String,
    pub record: Value,
}
