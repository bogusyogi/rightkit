# rightkit-agent-server-services

Daemon resource adapters for compaction, learning, notifications and workspace state.

The concrete daemon uses these adapters without depending on its HTTP handlers. Store formats, host policy and filesystem-watch registrations are shared with the routes.

Licensed under MIT or Apache-2.0.
