# rightkit-mcp-core
MCP client (stdio and streamable HTTP), server host, connection pools and the workspace trust gate.

Apps depend on `rightkit-mcp`, which re-exports this crate. Depend on this crate only to build a layer under that facade, such as `rightkit-agent-mcp`.

## Features
| Feature | Default | Effect |
|---|---|---|
| `advanced-http` | off | Streamable HTTP with extensions and legacy SSE (tokio runtime). |
| `exact-json-ids` | off | Echoes JSON-RPC ids with their exact numeric spelling. |
