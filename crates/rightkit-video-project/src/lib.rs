//! Video project layer for Right Suite video apps.
//!
//! - [`project`]: directory layout, canonical `project.json`/`timeline.json`, init/open/show.
//! - [`lock`]: cross-process exclusive project lock with stale-owner recovery.
//! - [`fsutil`]: atomic file writes.
//! - [`tools`]: ffmpeg/ffprobe resolution from the engine bundle only.
//! - [`probe`]: typed ffprobe JSON boundary.
//! - [`source`]: source registration (copy or reference, BLAKE3, probe, timeline action).
//! - [`ingest`]: robust multi-file import of raw recordings (deep probe, CFR proxy when needed).
//! - [`worker`]: FFmpeg execution with progress, cancellation and timeout.
//! - [`loudness`]: two-pass loudnorm measurement for final renders.
//! - [`reframe_track`]: portable crop-path smoothing (anchor points in, typed path out).
//! - [`render`]: render orchestration (source reverification, encoder choice, partial rename).
//! - `batch` (feature `engine-commands`): durable delivery, resume, finishing pins, and covers.
//! - `engine` (feature `engine-commands`): the support layer engine command modules share (JSON and
//!   transcript files, analysis layout, clip ranges, flat settings files, project font, media tools).
//! - `channel_recipe` (feature `channel-recipe`): the typed checks of a channel recipe body and of a project's recipe.
//! - `recipe_library` (feature `channel-recipe`): the saved, versioned `recipes.*` library.
//! - `recipe` (features `engine-commands` and `channel-recipe`): the resumable `recipe.run` pass.
//! - `cmd` (feature `engine-commands`): `projects.create`, `slot.fill`, `storage.status` and
//!   `storage.clear` handlers.

pub mod audio_sync;
#[cfg(feature = "engine-commands")]
pub mod batch;
#[cfg(any(test, feature = "engine-commands"))]
mod batch_rules;
#[cfg(feature = "channel-recipe")]
pub mod channel_recipe;
#[cfg(feature = "engine-commands")]
pub mod cmd;
#[cfg(feature = "engine-commands")]
pub mod engine;
pub mod error;
pub mod fsutil;
pub mod ingest;
pub mod lock;
pub mod loudness;
pub mod probe;
pub mod project;
#[cfg(all(feature = "engine-commands", feature = "channel-recipe"))]
pub mod recipe;
#[cfg(feature = "channel-recipe")]
pub mod recipe_library;
pub mod reframe_track;
pub mod render;
pub mod reuse;
pub mod source;
pub mod still;
pub mod tools;
pub mod worker;

pub use error::ProjectError;
pub use lock::ProjectLock;
pub use project::{
    Access, EditOutcome, InitStatus, Project, ProjectMeta, SourceMode, SourceRecord,
};
pub use tools::MediaTools;
