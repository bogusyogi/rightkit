// Dynamic MCP tools — let the agent discover and call tools exposed by
// configured MCP servers (Claude-Code dynamic MCP parity).
//
// - `list_mcp_tools` → `manager.discover_all()` rendered as a list.
// - `mcp_call` → `manager.invoke(qualified_name, args, Some(session_id))`.
// - `McpDirectTool` (direct.rs) → one server tool in the model's own tool list, called through
//   `mcp_call`'s path.
// - `list_mcp_sources` → `manager.connection_states()` classified by `rightkit_mcp::session_status`;
//   reads held state only, never starts a server or lists or calls a tool.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_mcp::agent_mcp::{parse_qualified_name, McpManager};
use serde_json::{json, Value};
// A tool of a server configured with `expose = "direct"`: it is in the model's tool list under
// its qualified name (`mcp__<server>__<tool>`), with the server's own input schema, instead of
// behind `tool_search` and `mcp_call`. It calls through `mcp_call`'s own path, so the channel
// and mutating-tool policy, the untrusted-output wrapper and the schema hint on a failed call
// are the ones every MCP call gets.

use rightkit_mcp::agent_mcp::McpToolDef;
mod tools;
#[allow(unused_imports)]
pub use tools::*;
mod direct;
#[allow(unused_imports)]
pub use direct::*;
