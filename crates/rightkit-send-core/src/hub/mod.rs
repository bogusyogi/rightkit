//! A desktop surface's side of a sharing service that runs in another process: the service writes
//! its state to a JSON file and reads command files back. [`state`] reads it, [`files`] moves the
//! bytes, [`cards`] decides which card is up, for how long and what each answer does, [`surface`]
//! runs the loop around it and [`text`] words sizes and ages. None of it opens a socket, so it
//! builds without the `transport` feature.

/// The file a service writes its state to, and the folder it reads commands from.
#[doc(hidden)]
pub const STATE_FILE: &str = "share-state.json";
#[doc(hidden)]
pub const COMMANDS_DIR: &str = "share-commands";

pub mod cards;
pub mod files;
pub mod state;
pub mod surface;
pub mod text;
