//! Membrane durable-memory and context operations.
//!
//! One-shot commands run in-process against the stores and never load the embedding model. The
//! resident (`membrane serve`) answers the same questions through the `op_*` functions below, so
//! both paths share one implementation. `membrane memory <command>` forwards to the
//! durable-memory command set defined here.

use std::path::PathBuf;

mod commands;
pub use commands::{cortex_db_path, state_root};
use std::time::{Duration, UNIX_EPOCH};
