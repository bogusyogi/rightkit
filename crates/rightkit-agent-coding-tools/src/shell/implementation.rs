// `shell` — execute a shell command in the workspace.

use crate::context::ToolContext;
use crate::sandbox::SandboxConfig;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_policy::{PermissionDecision, PermissionEngine, ShellDialect};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
mod host_options;
#[allow(unused_imports)]
pub use host_options::*;
mod tools;
#[allow(unused_imports)]
pub use tools::*;
mod execution_helpers;
#[allow(unused_imports)]
pub use execution_helpers::*;
mod result_sandbox;
#[allow(unused_imports)]
pub use result_sandbox::*;
mod terminal_stream;
#[allow(unused_imports)]
pub use terminal_stream::*;
mod change_diff;
#[allow(unused_imports)]
pub use change_diff::*;
#[cfg(unix)]
#[path = "parent_death.rs"]
pub mod parent_death;

static ANCHOR_CHILDREN_TO_PARENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Chooses whether children launched through [`NativeCommandSandboxAdapter`], the shell tool,
/// `process_launch::LocalProcessLaunchAdapter` die with this process. A managed PTY child has its
/// group tied to this process (no parent-death signal of its own).
/// `false` (the default) leaves them as they always were: a child that is still running when the
/// host exits is not signalled. `true` makes every such child die with the host: on Linux the
/// kernel SIGKILLs it when the host process exits (`PR_SET_PDEATHSIG`, with every spawn made from
/// one process-lifetime thread) and its whole process group is tied to the host by a watchdog; on
/// macOS the watchdog alone ties the group (see `parent_death`); other platforms are unchanged.
/// A child that cannot be tied is killed and its launch fails. Call once at start-up; returns
/// `false` (and changes nothing) when a choice was already made.
pub fn set_anchor_children_to_parent(anchor: bool) -> bool {
    ANCHOR_CHILDREN_TO_PARENT.set(anchor).is_ok()
}

/// Whether children are anchored to this process (see [`set_anchor_children_to_parent`]).
pub fn anchor_children_to_parent() -> bool {
    ANCHOR_CHILDREN_TO_PARENT.get().copied().unwrap_or(false)
}

