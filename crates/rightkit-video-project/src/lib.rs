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
//! - [`relink`]: verify every registered source by BLAKE3, and repoint one only at identical bytes.
//! - [`reframe_track`]: portable crop-path smoothing (anchor points in, typed path out).
//! - [`render`]: render orchestration (source reverification, encoder choice, partial rename).
//! - `batch` (feature `engine-commands`): durable delivery, resume, finishing pins, and covers.
//! - `engine` (feature `engine-commands`): the support layer engine command modules share (JSON and
//!   transcript files, analysis layout, clip ranges, flat settings files, project font, media tools).
//! - `captions` (feature `engine-commands`): the cue track, caption commands, style library and placement.
//! - [`finishing`]: which finishing settings are in force, and the filters they turn into.
//! - `doctor_rows` (feature `doctor-rows`): the data folder, resource, ffmpeg and HDR rows of `doctor`.
//! - `channel_recipe` (feature `channel-recipe`): the typed checks of a channel recipe body and of a project's recipe.
//! - `recipe_library` (feature `channel-recipe`): the saved, versioned `recipes.*` library.
//! - `recipe` (features `engine-commands` and `channel-recipe`): the resumable `recipe.run` pass.
//! - `cmd` (feature `engine-commands`): `projects.create`, `slot.fill`, `storage.status`,
//!   `storage.clear`, `settings.get`, `settings.set`, `export.fcpxml`, `export.otio` and
//!   `transcript.show` handlers.
//! - `waveform` (feature `engine-commands`): the audio envelope and `media.waveform` peaks.
//! - `transcribe` (feature `transcribe`): the `transcribe` command over `rightkit-transcribe`.

pub mod audio_sync;
#[cfg(feature = "engine-commands")]
pub mod batch;
#[cfg(any(test, feature = "engine-commands"))]
mod batch_rules;
pub mod bundle;
#[cfg(feature = "engine-commands")]
pub mod captions;
#[cfg(feature = "channel-recipe")]
pub mod channel_recipe;
#[cfg(feature = "engine-commands")]
pub mod cmd;
#[cfg(feature = "doctor-rows")]
pub mod doctor_rows;
#[cfg(feature = "engine-commands")]
pub mod engine;
pub mod error;
pub mod finishing;
pub mod fsutil;
pub mod ingest;
pub mod keeplist;
pub mod lock;
pub mod loudness;
pub mod place;
pub mod probe;
pub mod project;
#[cfg(all(feature = "engine-commands", feature = "channel-recipe"))]
pub mod recipe;
#[cfg(feature = "channel-recipe")]
pub mod recipe_library;
pub mod reframe_track;
pub mod relink;
pub mod render;
pub mod reuse;
pub mod source;
pub mod still;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod tools;
#[cfg(feature = "transcribe")]
pub mod transcribe;
#[cfg(feature = "engine-commands")]
pub mod waveform;
pub mod worker;

pub use error::ProjectError;
pub use lock::ProjectLock;
pub use project::{
    Access, EditOutcome, InitStatus, Project, ProjectMeta, SourceMode, SourceRecord,
};
pub use tools::MediaTools;
