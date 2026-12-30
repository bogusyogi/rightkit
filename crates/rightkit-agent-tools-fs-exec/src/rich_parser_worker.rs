//! Facade: the implementation is `rightkit_agent_tools_fs::rich_parser_worker`, launched here
//! through the shell's sandbox adapter.

use crate::tool_trait::ToolResult;
use serde_json::Value;
use std::path::Path;

pub use rightkit_agent_tools_fs::rich_parser_worker::*;

/// Parse supported rich files in a separate process. Unsupported extensions
/// return `None`, preserving the text reader fallback.
pub async fn read_rich_file(
    path: &Path,
    args: &Value,
    workspace_root: &Path,
) -> Option<ToolResult> {
    let adapter = (crate::file_tool_host::FILE_TOOL_HOST.launch_adapter)();
    read_rich_file_with(adapter, path, args, workspace_root).await
}
