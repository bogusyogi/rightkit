//! Reading MCP server configuration files.

use std::path::Path as FsPath;

pub fn read_mcp_config_file(
    path: &FsPath,
) -> Result<rightkit_mcp::agent_mcp::McpConfigFile, String> {
    if !path.exists() {
        return Ok(rightkit_mcp::agent_mcp::McpConfigFile::default());
    }
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str::<rightkit_mcp::agent_mcp::McpConfigFile>(&raw).map_err(|e| e.to_string())
}
