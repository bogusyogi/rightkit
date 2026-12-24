//! Request and response shapes of the channel and proof commands.

use rightkit_social_publish::protocol::Scope;
use serde::{Deserialize, Serialize};

/// Proof statuses the store holds: the channel-memory status machine, exactly as that crate names them.
/// Import only ever stores `collected`; `approved`, `withdrawn` and `superseded` come from applying history.
pub const PROOF_STATUSES: [&str; 4] = ["collected", "approved", "withdrawn", "superseded"];

/// `channel.import` input: a channel directory (see [`crate::ChannelFiles`]).
#[derive(Debug, Clone, Deserialize)]
pub struct ImportInput {
    pub dir: String,
}

/// `proof.apply_history` input: a directory holding the scope file and a history file. `file` names another
/// history file in the same directory.
#[derive(Debug, Clone, Deserialize)]
pub struct ApplyHistoryInput {
    pub dir: String,
    #[serde(default)]
    pub file: Option<String>,
}

/// `proof.list` input. `status` is optional and must be one of [`PROOF_STATUSES`].
#[derive(Debug, Clone, Deserialize)]
pub struct ProofListInput {
    pub scope: Scope,
    #[serde(default)]
    pub status: Option<String>,
}

/// Proof counts per stored status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCounts {
    pub collected: u64,
    pub approved: u64,
    pub withdrawn: u64,
    pub superseded: u64,
}

/// One interview answer the crate refused. The answer is not stored. `reason` is the crate's reason code
/// (`E_...`) when it has one; `parse` and `schema` mean the record did not fit its typed model or JSON Schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rejection {
    pub answer_id: String,
    pub reason: String,
    pub detail: String,
}

/// `channel.import` output. `rejected` lists the refused answers in file order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportOutput {
    pub scope: Scope,
    pub proofs: StatusCounts,
    pub rejected: Vec<Rejection>,
}

/// `proof.apply_history` output when every entry was applied or already in effect.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryOutput {
    pub scope: Scope,
    /// Entries that wrote a new revision.
    pub applied: u64,
    /// Entries whose proof already had the target status (a re-run).
    pub unchanged: u64,
    pub proofs: StatusCounts,
}

/// One stored channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelRow {
    pub scope: Scope,
    pub brand_code: String,
    pub monetised: bool,
    pub asset_rights: String,
}

/// `channel.list` output, sorted by venture, channel, account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelListOutput {
    pub channels: Vec<ChannelRow>,
}

/// One stored proof.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofRow {
    pub venture: String,
    pub channel: String,
    pub account: String,
    pub answer_id: String,
    pub proof_id: String,
    pub status: String,
    pub subject: String,
    /// The exact decimal, as text (never a float).
    pub value: String,
    pub units: String,
    pub origin: String,
    pub observed_from: String,
    pub observed_to: String,
    pub source_excerpt: String,
    pub superseded_by: Option<String>,
    pub withdrawal_note: Option<String>,
}

/// `proof.list` output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofListOutput {
    pub scope: Scope,
    pub proofs: Vec<ProofRow>,
}
