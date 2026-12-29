// Background shell execution (Claude-Code `run_in_background` + `BashOutput` +
// `KillShell`).
//
// `shell` with `run_in_background: true` spawns a long-running command (dev
// server, test watcher, build) and returns immediately with a `shell_id`. The
// process keeps running across tool calls; output is buffered. `get_shell_output`
// returns whatever is new since the last poll, plus the run status, and
// `kill_shell` terminates it. The registry lives on the engine and is shared
// into every tool's `ToolContext`, so the ids stay valid for the whole session.

use crate::context::ToolContext;
use crate::lock_recover::lock_recover;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_engine_runtime_resources::BoundedOutput;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(not(windows))]
use tokio::io::AsyncWrite;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
mod process_model;
#[allow(unused_imports)]
pub use process_model::*;
mod typed_line;
#[allow(unused_imports)]
pub use typed_line::*;
mod spawn;
#[allow(unused_imports)]
pub use spawn::*;
mod managed_channel;
#[allow(unused_imports)]
pub use managed_channel::*;
mod foreground_tools;
#[allow(unused_imports)]
pub use foreground_tools::*;
