# rightkit-agent-mcp
Agent-side MCP client layer: configured servers, shared transports, OAuth sign-in, the stdio trust gate and server mode.

Apps use it as `rightkit_mcp::agent_mcp` with the `agent_mcp` feature of `rightkit-mcp`.

## Features
| Feature | Default | Effect |
|---|---|---|
| `advanced-http` | off | Turns on the HTTP extension transport of `rightkit-mcp-core`. |
| `agent_mcp-os-keyring` | off | OAuth sign-in with tokens in the OS credential store. |
| `agent_mcp-host-env` | off | Host environment reads in `rightkit-agent-config`. |
