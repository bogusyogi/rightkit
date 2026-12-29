use crate::scope::normalize_scope;
use crate::store::{ExternalOutcome, ExternalRecord};
use crate::{CheckpointV1, MemDb, MemoryStore};
use clap::{Parser, Subcommand};
pub use rightkit_context_ledger::cli::*;
use rightkit_db::rusqlite;
use rightkit_fs::digest::{sha256_bytes, Sha256Hasher};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

mod commands;
pub use commands::emit_stdout_fragment;
pub use commands::{emit_stdout, read_request_stdin};
pub use installation_commands::execute_adapt_command;
pub use installation_commands::run_native_adapt_mine;
use std::time::{Duration, UNIX_EPOCH};
