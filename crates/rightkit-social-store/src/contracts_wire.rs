//! Payload shapes of the content-pipeline contract commands: `contract.check`, outgoing
//! content briefs (`brief_out.*`) and the delivery envelopes that answer them (`delivery.*`). Validation is
//! the RightKit `rightkit-contracts` crate's; these shapes only carry its results. Stored records keep the
//! document as written, so a reader sees exactly what the crate accepted.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use rightkit_social_publish::protocol::Scope;

/// `contract.check` input. `contract` is `content-brief` or `delivery-envelope`. Checks only: nothing is stored
/// and no scope is needed. A missing `document` is `bad_input`.
#[derive(Debug, Clone, Deserialize)]
pub struct ContractCheckInput {
    pub contract: String,
    #[serde(default)]
    pub document: Option<Value>,
}

/// `contract.check` output. A refused document is a result, not a command error: `ok` is false and
/// `stage_failed` names the first stage that refused (`contract`, `version`, `schema`, `semantic` or `typed`).
/// `version` is the document's `contractVersion` as written, or null when it has none. `errors` holds the
/// crate's messages: one per schema error (`path: message`), otherwise one message for the refusal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractCheckOutput {
    pub ok: bool,
    pub contract: String,
    pub version: Option<String>,
    pub stage_failed: Option<String>,
    pub errors: Vec<String>,
}

/// One outgoing content brief, as stored. `state` is `issued` until an envelope is accepted, `partial` while
/// envelopes are stored but the engine's latest result was `partial`, and `delivered` once a final envelope set is
/// accepted. `document` is the brief exactly as the crate accepted it. `deliveries` lists every envelope stored for
/// the brief (one per deliverable key), by accept time then envelope id; empty while `issued`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefOutRecord {
    pub scope: Scope,
    pub request_id: String,
    pub brief_id: String,
    pub revision: i64,
    pub state: String,
    pub document: Value,
    #[serde(default)]
    pub deliveries: Vec<DeliveryRecord>,
    pub created_at: String,
    pub updated_at: String,
}

/// `brief_out.put` input. Validates `document` as a content brief and stores it under `request_id`. `now` is
/// the stamp for `created_at` and `updated_at`.
#[derive(Debug, Clone, Deserialize)]
pub struct BriefOutPutInput {
    pub scope: Scope,
    pub request_id: String,
    pub document: Value,
    pub now: String,
}

/// `brief_out.put` output. `unchanged` is true when the same request id already held an identical document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefOutPutOutput {
    pub record: BriefOutRecord,
    pub unchanged: bool,
}

/// `brief_out.get` input: one outgoing brief by its request id.
#[derive(Debug, Clone, Deserialize)]
pub struct BriefOutGetInput {
    pub scope: Scope,
    pub request_id: String,
}

/// `brief_out.list` input: every outgoing brief in one scope.
#[derive(Debug, Clone, Deserialize)]
pub struct BriefOutListInput {
    pub scope: Scope,
}

/// `brief_out.list` output, ordered by request id ascending.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BriefOutListOutput {
    pub scope: Scope,
    pub briefs: Vec<BriefOutRecord>,
}

/// One accepted delivery envelope, as stored. Keyed by its own `envelope_id`; `request_id` names the outgoing
/// brief it answers. `brief_id` and `brief_revision` are copied from the envelope. `deliverable` is the row key the
/// editor engine gave the envelope (CutRight's `preset`, GenRight's `deliverable`); a brief holds at most one
/// envelope per key. It is the empty string for an envelope accepted without a key, which includes every envelope
/// stored before schema v23.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryRecord {
    pub scope: Scope,
    pub envelope_id: String,
    pub request_id: String,
    pub brief_id: String,
    pub brief_revision: i64,
    pub deliverable: String,
    pub document: Value,
    pub accepted_at: String,
}

/// `delivery.accept` input. `request_id` names the outgoing brief, because the envelope schema has no request
/// field: the envelope's `briefId` and `briefRevision` must match that stored brief. `now` stamps `accepted_at`.
/// `deliverable` is the envelope's key within the brief (default: the empty string); the same request and key hold
/// one envelope. `final` (default true) says whether this envelope completes the delivery: true moves the brief to
/// `delivered`, false moves an `issued` brief to `partial`.
#[derive(Debug, Clone, Deserialize)]
pub struct DeliveryAcceptInput {
    pub scope: Scope,
    pub request_id: String,
    pub document: Value,
    pub now: String,
    #[serde(default)]
    pub deliverable: Option<String>,
    #[serde(default, rename = "final")]
    pub final_: Option<bool>,
    /// The media hashes (`blake3:` and 64 lower-case hex digits) the caller has verified against the media bytes
    /// themselves, for example from a completed daemon upload. When given, every media hash the envelope names must
    /// be one of them, else `media_hash_mismatch`. The engine opens no media file and holds no BLAKE3 code, so
    /// the comparison is against what the caller proved.
    #[serde(default)]
    pub media_hashes: Option<Vec<String>>,
}

/// `delivery.accept` output. `recorded` is false when the same envelope was already accepted; the stored
/// delivery is returned unchanged. `brief` is the outgoing brief after the call, with all its envelopes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryAcceptOutput {
    pub delivery: DeliveryRecord,
    pub brief: BriefOutRecord,
    pub recorded: bool,
}

/// `delivery.get` input: one delivery envelope by its own id.
#[derive(Debug, Clone, Deserialize)]
pub struct DeliveryGetInput {
    pub scope: Scope,
    pub envelope_id: String,
}

/// `delivery.list` input: every accepted delivery in one scope.
#[derive(Debug, Clone, Deserialize)]
pub struct DeliveryListInput {
    pub scope: Scope,
}

/// `delivery.list` output, ordered by accept time then envelope id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryListOutput {
    pub scope: Scope,
    pub deliveries: Vec<DeliveryRecord>,
}

/// `delivery.outbound` input: one stored envelope, prepared for the daemon.
#[derive(Debug, Clone, Deserialize)]
pub struct DeliveryOutboundInput {
    pub scope: Scope,
    pub envelope_id: String,
}

/// The bytes a device sends to the daemon for one envelope: the envelope document as compact JSON text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundObject {
    pub text: String,
    pub size: u64,
    /// Hex SHA-256 of `text`, for the receiver to compare.
    pub sha256: String,
}

/// `delivery.outbound` output. The device uploads `object` through the daemon's `upload.init`, `upload.chunk` and
/// `upload.complete` routes (scopes venture and channel). `media_hashes` are the media the envelope names, which
/// travel as their own content-addressed objects.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryOutboundOutput {
    pub scope: Scope,
    pub envelope_id: String,
    pub request_id: String,
    pub deliverable: String,
    pub route: String,
    pub object: OutboundObject,
    pub media_hashes: Vec<String>,
}
