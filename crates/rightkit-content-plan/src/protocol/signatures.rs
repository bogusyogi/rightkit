//! Payload shapes for reusable caption signatures and account sets (desktop store). Both belong to one
//! channel scope. A signature is a caption ending that `signature.apply` appends to a caption; the finished
//! caption must pass the scope's text gate and the platform's sourced length rules before it is returned. An
//! account set is a named group of platforms of the owning scope (an account is keyed by scope and platform), for
//! one-click targeting: `account_set.targets` resolves the members to the stored accounts and their readiness.
//! Nothing here calls a platform or publishes.
use serde::{Deserialize, Serialize};

use rightkit_social_publish::protocol::Scope;

/// How a signature joins the caption it ends: `blank_line` (`\n\n`, the default), `newline` or `space`.
pub const SIGNATURE_SEPARATORS: [&str; 3] = ["blank_line", "newline", "space"];

/// `signature.put` input: create (`expected_revision` absent or 0) or replace (`expected_revision` must equal the
/// stored revision). `platform` absent means the signature fits every platform. `separator` absent means
/// `blank_line`. Identical content is a no-op that keeps the revision.
#[derive(Debug, Clone, Deserialize)]
pub struct SignaturePutInput {
    pub scope: Scope,
    pub signature_id: String,
    pub text: String,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub separator: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub now: Option<String>,
}

/// One stored caption signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptionSignature {
    pub scope: Scope,
    pub signature_id: String,
    pub platform: Option<String>,
    pub text: String,
    pub separator: String,
    pub revision: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// `signature.put` output. `unchanged` is true when nothing was written.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignaturePutOutput {
    pub signature: CaptionSignature,
    pub created: bool,
    pub unchanged: bool,
}

/// `signature.get` input.
#[derive(Debug, Clone, Deserialize)]
pub struct SignatureGetInput {
    pub scope: Scope,
    pub signature_id: String,
}

/// `signature.list` input. `platform` keeps the signatures that fit it (those for that platform and those for all).
#[derive(Debug, Clone, Deserialize)]
pub struct SignatureListInput {
    pub scope: Scope,
    #[serde(default)]
    pub platform: Option<String>,
}

/// `signature.list` output, ordered by signature id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureListOutput {
    pub scope: Scope,
    pub signatures: Vec<CaptionSignature>,
}

/// `signature.delete` input. `expected_revision`, when given, must equal the stored revision.
#[derive(Debug, Clone, Deserialize)]
pub struct SignatureDeleteInput {
    pub scope: Scope,
    pub signature_id: String,
    #[serde(default)]
    pub expected_revision: Option<i64>,
}

/// `signature.delete` and `account_set.delete` output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteOutput {
    pub scope: Scope,
    pub id: String,
    pub deleted: bool,
}

/// `signature.apply` input. `platform` is the platform the caption is for. `subject_id` keys the text gate check
/// (the entry or draft the caption belongs to). `policy_revision` picks a gate policy revision instead of the latest.
/// `now` only dates the platform rule lookup.
#[derive(Debug, Clone, Deserialize)]
pub struct SignatureApplyInput {
    pub scope: Scope,
    pub signature_id: String,
    pub platform: String,
    pub caption: String,
    pub subject_id: String,
    #[serde(default)]
    pub policy_revision: Option<i64>,
    #[serde(default)]
    pub now: Option<String>,
}

/// `signature.apply` output. `caption` is the caption with the signature appended (the input caption unchanged when
/// the signature is already its ending, `already_present` true). `characters` counts Unicode scalar values.
/// `disposition` is always `pass`: any other gate result is a refusal, never an output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureApplyOutput {
    pub scope: Scope,
    pub signature_id: String,
    pub signature_revision: i64,
    pub platform: String,
    pub caption: String,
    pub characters: i64,
    pub already_present: bool,
    pub disposition: String,
    pub policy_revision: i64,
    pub text_hash: String,
}

/// `account_set.put` input: create (`expected_revision` absent or 0) or replace (`expected_revision` must equal the
/// stored revision). `platforms` names one to ten distinct platforms of the account vocabulary.
#[derive(Debug, Clone, Deserialize)]
pub struct AccountSetPutInput {
    pub scope: Scope,
    pub set_id: String,
    pub name: String,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub now: Option<String>,
}

/// One stored account set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSet {
    pub scope: Scope,
    pub set_id: String,
    pub name: String,
    pub platforms: Vec<String>,
    pub revision: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// `account_set.put` output. `unchanged` is true when nothing was written.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSetPutOutput {
    pub set: AccountSet,
    pub created: bool,
    pub unchanged: bool,
}

/// `account_set.get` input.
#[derive(Debug, Clone, Deserialize)]
pub struct AccountSetGetInput {
    pub scope: Scope,
    pub set_id: String,
}

/// `account_set.list` input.
#[derive(Debug, Clone, Deserialize)]
pub struct AccountSetListInput {
    pub scope: Scope,
}

/// `account_set.list` output, ordered by set id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSetListOutput {
    pub scope: Scope,
    pub sets: Vec<AccountSet>,
}

/// `account_set.delete` input. `expected_revision`, when given, must equal the stored revision.
#[derive(Debug, Clone, Deserialize)]
pub struct AccountSetDeleteInput {
    pub scope: Scope,
    pub set_id: String,
    #[serde(default)]
    pub expected_revision: Option<i64>,
}

/// `account_set.targets` input. `now` dates the readiness check.
#[derive(Debug, Clone, Deserialize)]
pub struct AccountSetTargetsInput {
    pub scope: Scope,
    pub set_id: String,
    #[serde(default)]
    pub now: Option<String>,
}

/// One member of a set, resolved. A platform with no stored account is `connected` false with the blocker
/// `not_connected`; the set never hides it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSetTarget {
    pub platform: String,
    pub connected: bool,
    pub can_publish: bool,
    pub blockers: Vec<String>,
    pub handle: Option<String>,
}

/// `account_set.targets` output. `publishable` lists the members that can publish now, in set order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSetTargetsOutput {
    pub scope: Scope,
    pub set_id: String,
    pub revision: i64,
    pub targets: Vec<AccountSetTarget>,
    pub publishable: Vec<String>,
}
