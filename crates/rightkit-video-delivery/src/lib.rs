//! Content-brief delivery: `brief.check` and `brief.run`. A brief is a `content-brief` document;
//! the result of a run is a `delivery-envelope` document per delivered render. Both contracts are
//! parsed and validated by `rightkit-contracts`; this crate maps a brief onto the app's engine
//! handlers (render, QA, captions, thumbnail), reached through [`DeliveryHost`], and describes
//! what they produced.
//!
//! Params:
//! * `brief.check {input, dir?}`: validates the brief and replies with the render plan; writes
//!   nothing. With `dir` it also reports `needs_edit`.
//! * `brief.run {dir, input, dry_run?, job?, timeout_secs?}`: renders the project's existing edit
//!   once per (render preset, QA preset) group, runs QA on each render, exports SRT captions when
//!   exactly one timeline source has a transcript, extracts a thumbnail, and writes a delivery
//!   envelope only for a render whose QA passed and whose brief's `review.mode` allows it: a
//!   `manual` brief ends with `eyes_approval_required`. An export manifest is written for every
//!   render, pass or fail. A project with sources but no edit gets one first: `recipe.run` runs for the
//!   brief's formats (job `<job>-edit`), and a failure there (framing approval, no speech model)
//!   ends the run with that message. Without sources it is refused. With several groups, `job` is
//!   suffixed `-1`, `-2`, ... per group so each render can be cancelled through `render.cancel`.
//!
//! Outputs live under `<dir>/exports/`:
//! * `manifests/<id>.envelope.json` and `manifests/<id>.manifest.json`;
//! * `thumbnails/<id>.<ext>`: a copy of the extracted frame, because the thumbnail cache may evict
//!   the original and the envelope addresses the file by hash.
//!
//! `<id>` is the envelope id with `:` replaced by `_`, so it is a valid file name on every
//! platform.

mod envelope;
mod plan;
mod run;

use std::path::{Path, PathBuf};

pub use rightkit_contracts::types::delivery_envelope::Engine;
pub use rightkit_review::render_qa::QaTools;
pub use rightkit_video_project::batch::BatchError;
use serde::Deserialize;
use serde_json::{json, Value};

pub use plan::PLATFORM_PRESETS;

/// Method names handled here.
pub const METHODS: &[&str] = &["brief.check", "brief.run"];

/// What the app supplies: its platforms, its engine identity and every word a person reads.
pub struct DeliveryConfig {
    /// `(brief platform id, render preset, QA preset)`; [`PLATFORM_PRESETS`] is the usual table.
    pub platforms: &'static [(&'static str, &'static str, &'static str)],
    pub engine: Engine,
    pub engine_version: &'static str,
    /// `schema` of the export manifest.
    pub manifest_schema: &'static str,
    pub thumbnail_width: u32,
    /// Why a deliverable other than video is skipped.
    pub not_produced: &'static str,
    /// Why a platform outside `platforms` is skipped.
    pub unknown_platform: &'static str,
    /// The refusal when no platform of the brief is in `platforms`.
    pub no_platform: &'static str,
    /// The thumbnail's alt text, from the project's name.
    pub thumbnail_alt: fn(&str) -> String,
}

/// The app's side of a delivery: its own engine handlers.
pub trait DeliveryHost {
    /// Runs one engine method and returns its reply. Called with `project.show`, `source.list`,
    /// `recipe.run`, `render`, `qa.run`, `captions.export` and `media.thumbnail`.
    fn call(
        &self,
        method: &str,
        params: &Value,
        progress: &mut dyn FnMut(&Value),
    ) -> Result<Value, BatchError>;

    /// The QA tools over the app's bundled ffmpeg and ffprobe.
    fn qa_tools(&self) -> Result<QaTools, BatchError>;
}

fn internal(message: impl Into<String>) -> BatchError {
    BatchError::new("internal", message)
}

fn io(context: impl Into<String>, e: std::io::Error) -> BatchError {
    BatchError::new("io_error", format!("{}: {e}", context.into()))
}

fn dispatch(
    config: &DeliveryConfig,
    method: &str,
    params: &Value,
    host: &dyn DeliveryHost,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Result<Value, BatchError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct P {
        dir: Option<PathBuf>,
        input: Option<PathBuf>,
        dry_run: Option<bool>,
        job: Option<String>,
        timeout_secs: Option<u64>,
    }
    let p: P = serde_json::from_value(if params.is_null() {
        json!({})
    } else {
        params.clone()
    })
    .map_err(|e| BatchError::bad(format!("invalid params: {e}")))?;
    let input = p
        .input
        .ok_or_else(|| BatchError::bad("missing param: input"))?;
    match method {
        "brief.check" => run::check(config, &input, p.dir.as_deref(), host, progress),
        "brief.run" => {
            let dir = p.dir.ok_or_else(|| BatchError::bad("missing param: dir"))?;
            run::run(
                config,
                run::Request {
                    dir: Path::new(&dir),
                    input: &input,
                    job: p.job.as_deref(),
                    timeout_secs: p.timeout_secs,
                    dry_run: dry_run || p.dry_run.unwrap_or(false),
                },
                host,
                progress,
            )
        }
        other => Err(BatchError::bad(format!("unknown method {other}"))),
    }
}

/// Serve entry: `Some(result)` when `method` belongs to this crate. Step events
/// (`{"event":"brief.step",..}`) and the handlers' own progress go to `progress`.
pub fn handle_method(
    config: &DeliveryConfig,
    method: &str,
    params: &Value,
    host: &dyn DeliveryHost,
    dry_run: bool,
    progress: &mut dyn FnMut(&Value),
) -> Option<Result<Value, BatchError>> {
    METHODS
        .contains(&method)
        .then(|| dispatch(config, method, params, host, dry_run, progress))
}
