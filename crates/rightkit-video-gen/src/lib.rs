//! Generated media in a video project, for a host engine.
//!
//! - [`generate()`]: submit one request, wait, import, place.
//! - [`assemble()`]: a shot list with narration and titles into a timeline, resumable.
//! - [`recover()`]: finish what a restart interrupted; list and cancel requests.
//! - [`regenerate()`]: one shot of a generated source, in place.
//! - [`import_generated_manifest`]: a shot manifest into clips.
//! - [`assets_list`], [`assets_place`], [`assets_relink`], [`cover_silence`]: the imported library.
//! - [`find_music`], [`place_music`]: an imported asset as the music bed.
//! - [`handle_method`]: the wire methods over all of the above.
//!
//! The host describes itself once with a [`Host`]. Only [`generate()`], [`assemble()`],
//! [`regenerate()`] and [`recover()`] can submit a paid request, and [`recover()`] only one that was
//! journaled and never answered, or one `retry_failed` names.
//!
//! Events are JSON objects with an `event` field.

mod assemble;
mod command;
mod error;
mod generate;
mod generated;
mod host;
mod library;
mod recover;
mod regenerate;
mod status;

pub use assemble::{
    assemble, assemble_job, assemble_status, cancel, AssembleInput, AssembleReq, Narration,
    RenderCall, Shot, TitleSpec,
};
pub use command::{handle_method, Hooks};
pub use error::{Error, Result, WireError};
pub use generate::{generate, generate_job, GenerateInput, GenerateReq, RequestedKind};
pub use generated::import_generated_manifest;
pub use host::{Defaults, Host, Sink};
pub use library::{
    assets_list, assets_place, assets_relink, cover_silence, find_music, place_music,
    source_silences,
};
pub use recover::{cancel_request, jobs, recover};
pub use regenerate::regenerate;
pub use rightkit_video_project::place::Tracks;
pub use status::{locate_engine, locate_saved_engine, models, status};
