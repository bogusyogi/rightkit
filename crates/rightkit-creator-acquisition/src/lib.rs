//! `rightkit-creator-acquisition`: the creator acquisition chain as store-free rules.
//!
//! Nothing here calls a catalogue service or a platform. A catalogue result is imported, not fetched. What the crate
//! owns:
//!
//! - **Approval and request**: one approved live run per creator, item count and window. A request without a matching
//!   approval is refused, and cookies other than `none` are refused.
//! - **Catalogue import**: a validated result, replayed by hash; counter provenance is stored per counter, and the
//!   permitted flags come from the method.
//! - **Reference media**: media records are analysis only. [`refuse_reference_media`] is the one check that publish
//!   and calendar paths call; it refuses any stored reference record. Retention prune deletes raw files after 30 days
//!   and writes a receipt.
//! - **Transcripts and labels**: word timing in seconds via `rightkit_transcript::check_seconds_timing`; eight labels,
//!   each grounded in an exact quote inside its span.
//! - **Correlation and playbook**: one correlation row per item from a permitted plays counter; per-niche medians that
//!   need at least [`ACQ_MIN_SAMPLE`] items.
//! - **Staged run**: six stages with input hashes; a stage with a stored record does no work.
//!
//! Storage is a port: the host implements [`AcquisitionStore`] and [`AcqTxn`] and keeps the schema and the SQL. Ids
//! are stored, so [`ids`] keeps the canonical text byte for byte.

pub mod ids;
pub mod protocol;
pub mod store;
pub mod util;
pub mod vocab;

mod approval;
mod catalogue;
mod correlate;
mod labels;
mod media;
mod playbook;
mod stages;
mod transcript;

use std::path::Path;

use serde_json::Value;

pub use ids::{analysis_root, hash16, ANALYSIS_DIR};
pub use media::{refuse_reference_media, MEDIA_NOT_LICENSED};
pub use rightkit_social_publish::Fail;
pub use store::{AcqTxn, AcquisitionStore, MediaRef, Permitted, Plays};
pub use vocab::{
    ACQ_COUNTER_NAMES, ACQ_LABEL_KEYS, ACQ_MEDIA_TARGETS, ACQ_METHOD_EXPORT, ACQ_METHOD_OFFICIAL,
    ACQ_METHOD_PUBLIC, ACQ_MIN_SAMPLE, ACQ_PLATFORMS, ACQ_RETENTION_DAYS, ACQ_STAGES,
};

/// Methods that write.
pub const WRITE_METHODS: &[&str] = &[
    "acquisition.approve",
    "acquisition.request",
    "acquisition.import",
    "acquisition.media_import",
    "acquisition.transcript_import",
    "acquisition.label_put",
    "acquisition.correlate",
    "acquisition.playbook",
    "acquisition.prune",
    "acquisition.stage_run",
];

/// Every method this crate routes.
pub const METHODS: &[&str] = &[
    "acquisition.approve",
    "acquisition.request",
    "acquisition.import",
    "acquisition.media_import",
    "acquisition.transcript_import",
    "acquisition.label_put",
    "acquisition.correlate",
    "acquisition.playbook",
    "acquisition.playbook_get",
    "acquisition.prune",
    "acquisition.media_use",
    "acquisition.visual_extract",
    "acquisition.stage_run",
    "acquisition.stage_status",
];

/// The host's identity for the records a stage run writes: the engine name and version, stored in each stage's
/// detail record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Engine<'a> {
    pub name: &'a str,
    pub version: &'a str,
}

/// Routes one `acquisition.*` method. `store_root` is the host's store directory; the analysis media folder is
/// `<store_root>/analysis-media` (see [`ANALYSIS_DIR`]). An unknown method is `unknown_method`.
pub fn dispatch<S: AcquisitionStore>(
    store: &mut S,
    store_root: &Path,
    engine: Engine<'_>,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    match method {
        "acquisition.approve" => approval::approve(store, input),
        "acquisition.request" => approval::request(store, input),
        "acquisition.import" => catalogue::import(store, input),
        "acquisition.media_import" => media::media_import(store, store_root, input),
        "acquisition.transcript_import" => transcript::transcript_import(store, input),
        "acquisition.label_put" => labels::label_put(store, input),
        "acquisition.correlate" => correlate::correlate(store, input),
        "acquisition.playbook" => playbook::playbook(store, input),
        "acquisition.playbook_get" => playbook::playbook_get(store, input),
        "acquisition.prune" => media::prune(store, store_root, input),
        "acquisition.media_use" => media::media_use(store, input),
        "acquisition.visual_extract" => media::visual_extract(store, input),
        "acquisition.stage_run" => stages::stage_run(store, engine, input),
        "acquisition.stage_status" => stages::stage_status(store, input),
        other => Err(("unknown_method", format!("unknown method: {other}"))),
    }
}
