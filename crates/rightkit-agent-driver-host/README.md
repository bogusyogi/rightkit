# rightkit-agent-driver-host

Lower layer of [`rightkit-agents`](../rightkit-agents): the vendor-neutral agent event model, the Claude Code `stream-json` and Codex `app-server` protocol clients, vendor CLI discovery and the driver host core (launch specs, stream parsing, host identity, CLI runtime types, qualification, recovery and the adapter registry).

Apps depend on `rightkit-agents`, which re-exports everything here under its existing paths.

## Features

- `claude`: Claude Code protocol client and saved sessions.
- `codex`: Codex app-server client.
- `driver_host`: the driver host core (implies both).
