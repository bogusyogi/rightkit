//! Membrane durable-memory and context operations.
//!
//! One-shot commands run in-process against the stores and never load the embedding model. The
//! resident (`membrane serve`) answers the same questions through the `op_*` functions below, so
//! both paths share one implementation. `membrane memory <command>` forwards to the
//! durable-memory command set defined here.

use crate::scope::normalize_scope;
use crate::store::{ExternalOutcome, ExternalRecord};
use crate::{CheckpointV1, MemDb, MemoryStore};
use clap::Parser;
use clap::Subcommand;
use rightkit_db::rusqlite;
use rightkit_fs::digest::{sha256_bytes, Sha256Hasher};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::io::BufRead;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

mod commands;
pub use commands::{cortex_db_path, state_root};
pub use installation_commands::execute_adapt_command;
pub use installation_commands::run_native_adapt_mine;
use std::time::{Duration, UNIX_EPOCH};
