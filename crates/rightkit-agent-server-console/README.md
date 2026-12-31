# rightkit-agent-server-console

Interactive and headless agent sessions, execution hosts and inline MCP.

Owns interactive and one-shot agent execution. Both modes use the same session and cancellation lifecycle. The inline MCP bridge shares that execution host. The parent server selects the command, starts the daemon and composes the HTTP services.

Licensed under MIT or Apache-2.0.
