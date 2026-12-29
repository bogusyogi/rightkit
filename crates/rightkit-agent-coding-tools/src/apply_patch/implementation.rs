// `apply_patch` — apply a custom patch format to files.
//
// Custom patch format (NOT unified diff):
// ```text
// *** path/to/file
// --- old content line
// +++ new content line
// context line (no prefix) must match exactly
// ```

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use serde_json::{json, Value};
use std::path::PathBuf;
mod patching;
#[allow(unused_imports)]
pub use patching::*;
mod tool;
#[allow(unused_imports)]
pub use tool::*;
