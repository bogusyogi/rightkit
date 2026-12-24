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
//! - `channel_recipe` (feature `channel-recipe`): the typed check of a channel recipe body.
//! - [`finishing`]: which finishing settings are in force, and the filters they turn into.
//! - `doctor_rows` (feature `doctor-rows`): the data folder, resource, ffmpeg and HDR rows of `doctor`.
//! - `cmd` (feature `engine-commands`): `projects.create`, `slot.fill`, `storage.status` and
//!   `storage.clear` handlers.

pub mod audio_sync;
#[cfg(feature = "engine-commands")]
pub mod batch;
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
pub mod lock;
pub mod loudness;
pub mod place;
pub mod probe;
pub mod project;
pub mod reframe_track;
pub mod relink;
pub mod render;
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
