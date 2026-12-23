//! A desktop surface's side of a sharing service that runs in another process: the service writes
//! its state to a JSON file and reads command files back. [`state`] reads it, [`files`] moves the
//! bytes, and [`cards`] decides which card is up, for how long and what each answer does. None of
//! it opens a socket, so it builds without the `transport` feature.

pub mod cards;
pub mod files;
pub mod state;
