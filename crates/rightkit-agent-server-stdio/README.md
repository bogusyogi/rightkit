# rightkit-agent-server-stdio

Agent Client Protocol and headless JSON-RPC over standard input and output.

Owns the ACP and RPC transports and their request and event framing. The host selects the adapter and supplies connection options. The inline MCP server remains with the console because it shares a live execution host.

Licensed under MIT or Apache-2.0.
