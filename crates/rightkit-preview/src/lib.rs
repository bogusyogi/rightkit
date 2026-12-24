//! Embedded preview player for video projects.
//!
//! - Video: `rightkit_compose::native::FfmpegDecoder` (bundled ffmpeg to rawvideo) and
//!   `NativeCompositor` (wgpu offscreen) with RGBA readback per frame request.
//! - Audio: a feeder thread decodes the mix in bounded chunks into
//!   `rightkit_audio::playback::OutputSession`. When audio plays, its sample cursor is the
//!   master clock (A/V sync via `AvSync`); otherwise a wall `TimelineClock` drives frames.
//! - A plain media file plays through the same pipeline as a one-clip timeline, so source and
//!   export previews share decode and clock semantics.
//! - [`MediaGrants`]: which files the page may be given.
//! - `commands` (feature `tauri`): the Tauri commands over all of the above.

mod audio;
#[cfg(feature = "tauri")]
pub mod commands;
mod error;
mod finishing;
mod grants;
mod playback;
mod prefetch;
mod preview;
mod session;

pub use audio::set_gain;
pub use error::PreviewError;
pub use finishing::{parse_finishing, Finishing, SourceFinishing};
pub use grants::{Ask, MediaGrants};
pub use playback::Playback;
pub use preview::{ColourChains, OpenRequest, Preview, PreviewConfig};
pub use session::{open_file, open_project, open_project_with, Session};
