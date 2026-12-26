//! The transport is `rightkit_agents::vendor_mcp_pipe`; this names what answers behind it.

use rightkit_agents::vendor_mcp_pipe::VendorMcpHandler;
pub(crate) use rightkit_agents::vendor_mcp_pipe::{proxy_stdio, VendorMcpPipe};

impl VendorMcpHandler for crate::mcp_server::McpStdioServer {
    fn pipe_app(&self) -> &str {
        crate::host_identity::app()
    }

    async fn handle_request(&mut self, request: serde_json::Value) -> Option<serde_json::Value> {
        // The inherent method of the same name.
        crate::mcp_server::McpStdioServer::handle_request(self, request).await
    }
}
