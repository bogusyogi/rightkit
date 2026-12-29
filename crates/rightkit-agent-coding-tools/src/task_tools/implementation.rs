// Background task tools for durable agent-managed work.
//
// `todo_write` is the lightweight in-turn checklist. These `task_*` tools are
// for longer-lived records and shell-backed background work that an agent can
// create, list, poll, update, and stop.

#[cfg(feature = "host")]
use crate::background_shell::{GetShellOutputTool, KillShellTool};
use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_engine_protocol::{TaskNode, TaskState};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
mod create_tool;
#[allow(unused_imports)]
pub use create_tool::*;
mod other_tools;
#[allow(unused_imports)]
pub use other_tools::*;
mod storage_rendering;
#[allow(unused_imports)]
pub use storage_rendering::*;
