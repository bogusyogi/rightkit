//! Input shapes for the acquisition methods (contract: docs/contracts/p3-acquisition-gates.md in PostRight).
//! Field names and camel-case renames are the wire contract and match the PostRight protocol exactly.

use rightkit_social_publish::protocol::Scope;
use serde::Deserialize;
use serde_json::Value;

/// A creator reference: platform, handle and an https profile URL.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqCreator {
    pub platform: String,
    pub handle: String,
    #[serde(rename = "profileUrl")]
    pub profile_url: String,
}

/// A date window `YYYY-MM-DD` to `YYYY-MM-DD`.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqWindow {
    pub from: String,
    pub to: String,
}

/// `acquisition.approve`: explicit approval of one live run: creator, item count and date window.
/// `approval_ref` names where the approval was given; both `approved_by` and `approval_ref` are required.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqApproveInput {
    pub scope: Scope,
    pub creator: AcqCreator,
    pub window: AcqWindow,
    #[serde(rename = "maxItems")]
    pub max_items: i64,
    pub approved_by: String,
    pub approval_ref: String,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.request`: stage 1. Refused without a recorded approval that matches creator, window and item count.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqRequestInput {
    pub scope: Scope,
    pub creator: AcqCreator,
    pub window: AcqWindow,
    #[serde(rename = "maxItems")]
    pub max_items: i64,
    /// `none` or `public_page_text`.
    pub counters: String,
    #[serde(default)]
    pub approval_id: Option<String>,
    /// Only `none` is accepted: no cookies from any signed-in profile.
    #[serde(default)]
    pub cookies: Option<String>,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.import`: a catalogue result for a stored request. Fixture or live.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqImportInput {
    pub scope: Scope,
    pub request_id: String,
    pub result: Value,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.media_import`: media records of one platform's media response.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqMediaImportInput {
    pub scope: Scope,
    pub platform: String,
    pub media: Vec<Value>,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.transcript_import`: one result of a transcript batch for an item.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqTranscriptImportInput {
    pub scope: Scope,
    pub platform: String,
    pub item_id: String,
    pub media_blake3: String,
    pub result: Value,
}

/// `acquisition.label_put`: the eight labels of one item, each grounded in a transcript quote.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqLabelPutInput {
    pub scope: Scope,
    pub platform: String,
    pub item_id: String,
    pub labels: Value,
    pub labeler: Value,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.correlate`: write the correlation row of one item. Refused unless its plays counter is permitted.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqCorrelateInput {
    pub scope: Scope,
    pub platform: String,
    pub item_id: String,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.playbook`: build the playbook of one catalogue request. Medians only at `minimum_sample` items or more.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqPlaybookInput {
    pub scope: Scope,
    pub request_id: String,
    pub niche: String,
    #[serde(default)]
    pub minimum_sample: Option<i64>,
    /// When true, a sample below the minimum is the error `insufficient_sample` and nothing is written.
    #[serde(default)]
    pub require_medians: bool,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.playbook_get`.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqPlaybookGetInput {
    pub scope: Scope,
    pub playbook_id: String,
}

/// `acquisition.prune`: delete raw media whose retention passed. `now` is the clock.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqPruneInput {
    pub scope: Scope,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.media_use`: offer a media record to a brief, GenRight, an export or a publish payload.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqMediaUseInput {
    pub scope: Scope,
    pub media_id: String,
    /// `brief`, `genright`, `cutright`, `export` or `publish`.
    pub target: String,
}

/// `acquisition.visual_extract`: reference stills (the capability is blocked).
#[derive(Debug, Clone, Deserialize)]
pub struct AcqVisualInput {
    pub scope: Scope,
    #[serde(default)]
    pub stills: Vec<String>,
}

/// `acquisition.stage_run`: run the stages of one catalogue request in order, up to `stage` (default all). A stage
/// whose input hash matches a stored record does no work; a changed input re-runs that stage and everything after it.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqStageRunInput {
    pub scope: Scope,
    /// The catalogue request id (`req.catalogue.<16 hex>`) that names the run.
    pub request_id: String,
    /// Run up to and including this stage. Default: `playbook`.
    #[serde(default)]
    pub stage: Option<String>,
    /// Playbook niche; required when the run reaches the playbook stage. Part of the playbook stage input.
    #[serde(default)]
    pub niche: Option<String>,
    #[serde(default)]
    pub minimum_sample: Option<i64>,
    /// Continue past a `partial` catalogue (default false: the run stops at the catalogue until it is complete).
    #[serde(default)]
    pub allow_partial: bool,
    /// Stop cleanly after this stage completes. A stand-in for a process kill between stages, for fixtures.
    #[serde(default)]
    pub halt_after: Option<String>,
    #[serde(default)]
    pub now: Option<String>,
}

/// `acquisition.stage_status`: per stage, the current input hash, request id and whether a stored record covers it.
#[derive(Debug, Clone, Deserialize)]
pub struct AcqStageStatusInput {
    pub scope: Scope,
    pub request_id: String,
    #[serde(default)]
    pub niche: Option<String>,
    #[serde(default)]
    pub minimum_sample: Option<i64>,
}
